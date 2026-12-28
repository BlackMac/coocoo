//! Host and per-process-tree resource sampling (`stats.watch`, `stats.get`); [`crate::load`] keeps the load
//! over time (`stats.history`).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use coocoo_proto::error::{ok, params};
use coocoo_proto::util::now_ms;
use coocoo_proto::{ApiError, ApiResult, ConnSink, HostStats, ProcStat, TopProgram, events};
use serde::Deserialize;
use serde_json::{Value, json};
use sysinfo::{MINIMUM_CPU_UPDATE_INTERVAL, Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use tokio::task::JoinHandle;

use crate::Stats;

const INTERVAL: Duration = Duration::from_secs(2);
/// A CPU baseline older than this is re-primed: usage would otherwise be a long-term average.
const STALE: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(crate) struct WatchState {
    conns: HashSet<u64>,
    task: Option<JoinHandle<()>>,
}

/// Lazily created `System`; dropped when nobody watches to keep the daemon small.
#[derive(Default)]
pub(crate) struct Sampler {
    sys: Option<System>,
    last: Option<Instant>,
}

impl Sampler {
    fn refresh(&mut self) -> &System {
        let sys = self.sys.get_or_insert_with(System::new);
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cpu().with_memory().without_tasks(),
        );
        self.last = Some(Instant::now());
        sys
    }
}

#[derive(Deserialize)]
struct WatchParams {
    enabled: bool,
}

impl Stats {
    pub(crate) async fn handle(self: &Arc<Self>, method: &str, p: Value, conn: &ConnSink) -> ApiResult<Value> {
        match method {
            "stats.watch" => {
                let p: WatchParams = params(p)?;
                self.set_watch(conn.id, p.enabled, Some(self));
                ok(json!({}))
            }
            "stats.get" => {
                let stats = self.sample().await?;
                if self.watch.lock().conns.is_empty() {
                    *self.sampler.lock() = Sampler::default();
                }
                ok(stats)
            }
            "stats.history" => ok(self.history.lock().sample()),
            _ => Err(ApiError::unknown_method(method)),
        }
    }

    /// Add/remove a watching connection; starts the sampling task on the first watcher and
    /// stops it (releasing the process table) when the last one leaves.
    pub(crate) fn set_watch(&self, conn_id: u64, enabled: bool, this: Option<&Arc<Self>>) {
        let mut watch = self.watch.lock();
        if enabled {
            watch.conns.insert(conn_id);
            if watch.task.is_none()
                && let Some(this) = this
            {
                watch.task = Some(tokio::spawn(watch_loop(Arc::downgrade(this))));
            }
        } else if watch.conns.remove(&conn_id) && watch.conns.is_empty() {
            if let Some(task) = watch.task.take() {
                task.abort();
            }
            *self.sampler.lock() = Sampler::default();
        }
    }

    /// One sample with a valid CPU baseline (primes and waits the minimum interval if needed).
    async fn sample(&self) -> ApiResult<HostStats> {
        let since = self.sampler.lock().last.map(|t| t.elapsed());
        match since {
            Some(elapsed) if elapsed <= STALE => {
                if let Some(rest) = MINIMUM_CPU_UPDATE_INTERVAL.checked_sub(elapsed) {
                    tokio::time::sleep(rest).await;
                }
            }
            _ => {
                let sampler = Arc::clone(&self.sampler);
                tokio::task::spawn_blocking(move || {
                    sampler.lock().refresh();
                })
                .await
                .map_err(ApiError::internal)?;
                tokio::time::sleep(MINIMUM_CPU_UPDATE_INTERVAL).await;
            }
        }
        let mut roots = (self.pids)();
        roots.push(("daemon".to_owned(), std::process::id()));
        let host_id = self.emitter.host_id().to_owned();
        let sampler = Arc::clone(&self.sampler);
        tokio::task::spawn_blocking(move || build(sampler.lock().refresh(), host_id, roots))
            .await
            .map_err(ApiError::internal)
    }
}

async fn watch_loop(stats: Weak<Stats>) {
    loop {
        let Some(this) = stats.upgrade() else { return };
        match this.sample().await {
            Ok(sample) => this.emitter.emit(events::HOST_STATS, &sample),
            Err(err) => tracing::debug!("stats sample failed: {err}"),
        }
        drop(this);
        tokio::time::sleep(INTERVAL).await;
    }
}

fn build(sys: &System, host_id: String, roots: Vec<(String, u32)>) -> HostStats {
    let mut children: HashMap<Pid, Vec<Pid>> = HashMap::new();
    for (pid, proc_) in sys.processes() {
        // Linux tasks (threads) share their process's memory; counting them would multiply RSS.
        if proc_.thread_kind().is_some() {
            continue;
        }
        if let Some(parent) = proc_.parent() {
            children.entry(parent).or_default().push(*pid);
        }
    }
    // Agents and browsers are children of the daemon; each tree is reported under its own key only.
    let root_pids: HashSet<Pid> = roots.iter().map(|(_, pid)| Pid::from_u32(*pid)).collect();
    // Whose process each one is.
    let mut owner: HashMap<Pid, String> = HashMap::new();
    let procs = roots
        .into_iter()
        .filter_map(|(key, pid)| {
            let root = Pid::from_u32(pid);
            sys.process(root)?;
            let (mut rss, mut cpu) = (0u64, 0f32);
            let mut seen = HashSet::new();
            let mut stack = vec![root];
            while let Some(pid) = stack.pop() {
                if !seen.insert(pid) || (pid != root && root_pids.contains(&pid)) {
                    continue;
                }
                owner.insert(pid, key.clone());
                if let Some(p) = sys.process(pid) {
                    rss += proportional_memory(pid.as_u32()).unwrap_or_else(|| p.memory());
                    cpu += p.cpu_usage();
                }
                if let Some(kids) = children.get(&pid) {
                    stack.extend_from_slice(kids);
                }
            }
            Some(ProcStat { key, pid, rss, cpu })
        })
        .collect();
    let top = top_programs(sys.processes().iter().filter(|(_, p)| p.thread_kind().is_none()).map(|(pid, p)| {
        (p.name().to_string_lossy().into_owned(), owner.get(pid).cloned(), p.cpu_usage())
    }));
    let load = System::load_average();
    HostStats {
        host_id,
        ts: now_ms(),
        cpu: sys.global_cpu_usage(),
        cpu_count: sys.cpus().len() as u32,
        mem_used: sys.used_memory(),
        mem_total: sys.total_memory(),
        load: [load.one, load.five, load.fifteen],
        procs,
        top,
    }
}

/// The programs that use the CPUs most, of processes as `(name, whose it is, CPU)`.
fn top_programs(processes: impl Iterator<Item = (String, Option<String>, f32)>) -> Vec<TopProgram> {
    const SHOWN: usize = 5;
    /// Percent of one core; what uses less loads nothing.
    const WORTH_NAMING: f32 = 10.0;
    let mut programs: HashMap<(String, Option<String>), (u32, f32)> = HashMap::new();
    for (name, key, cpu) in processes {
        let program = programs.entry((name, key)).or_default();
        program.0 += 1;
        program.1 += cpu;
    }
    let mut top: Vec<TopProgram> = programs
        .into_iter()
        .filter(|(_, (_, cpu))| *cpu >= WORTH_NAMING)
        .map(|((name, key), (count, cpu))| TopProgram { name, count, cpu, key })
        .collect();
    top.sort_by(|a, b| b.cpu.total_cmp(&a.cpu));
    top.truncate(SHOWN);
    top
}

/// Proportional set size in bytes (Linux): shared pages are split between the processes mapping
/// them. Summing RSS over a multi-process tree (Chromium: browser, GPU, network, renderers)
/// counts every shared library once per process and overstates usage roughly 3×.
#[cfg(target_os = "linux")]
fn proportional_memory(pid: u32) -> Option<u64> {
    let rollup = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).ok()?;
    let kib: u64 = rollup.lines().find_map(|l| l.strip_prefix("Pss:"))?.trim().trim_end_matches("kB").trim().parse().ok()?;
    Some(kib * 1024)
}

#[cfg(not(target_os = "linux"))]
fn proportional_memory(_pid: u32) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_are_added_up_by_name_and_owner() {
        let p = |name: &str, key: Option<&str>, cpu: f32| (name.to_owned(), key.map(str::to_owned), cpu);
        let quiet = (0..50).map(|_| p("idle", None, 0.1));
        let busy = [p("ffmpeg", Some("a1"), 900.0), p("git", None, 60.0), p("ffmpeg", Some("a1"), 800.0), p("ffmpeg", None, 50.0), p("git", None, 55.0)];
        let top = top_programs(quiet.chain(busy));
        let seen: Vec<_> = top.iter().map(|t| (t.name.as_str(), t.key.as_deref(), t.count, t.cpu)).collect();
        assert_eq!(seen, [("ffmpeg", Some("a1"), 2, 1700.0), ("git", None, 2, 115.0), ("ffmpeg", None, 1, 50.0)]);
    }
}
