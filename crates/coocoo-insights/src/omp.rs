//! omp's statistics database (`~/.omp/stats.db`), read-only.
//!
//! omp fills it lazily from its session files, so a query first runs `omp stats --summary`
//! (at most once per [`SYNC_EVERY`], only when asked). omp saves what it read in batches,
//! and on a busy host the first one can take most of a minute: a run stopped before it saved
//! nothing. So a query waits at most [`SYNC_WAIT`], but the run goes on in the background. Only the columns Coocoo needs are read; a
//! database without them is reported as an unknown schema instead of guessed at.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use rusqlite::{Connection, OpenFlags, params};
use tokio::sync::watch;

const SYNC_EVERY: Duration = Duration::from_secs(60);
/// How long a query waits for a run before it answers with what the database holds.
const SYNC_WAIT: Duration = Duration::from_secs(60);
/// A run that takes longer hangs and is killed.
const SYNC_LIMIT: Duration = Duration::from_secs(30 * 60);

/// Columns read per table; checked before every query.
const NEEDED: &[(&str, &[&str])] = &[
    (
        "messages",
        &[
            "session_file",
            "model",
            "provider",
            "agent_type",
            "timestamp",
            "duration",
            "ttft",
            "stop_reason",
            "input_tokens",
            "output_tokens",
            "cache_read_tokens",
            "cache_write_tokens",
            "cost_input",
            "cost_output",
            "cost_cache_read",
            "cost_cache_write",
            "cost_total",
        ],
    ),
    ("tool_calls", &["session_file", "tool_name", "model", "timestamp", "is_error"]),
    (
        "user_messages",
        &["session_file", "timestamp", "model", "chars", "yelling", "profanity", "anguish", "negation", "repetition", "blame", "prose"],
    ),
];

pub struct OmpStats {
    pub path: PathBuf,
    omp: PathBuf,
    wait: Duration,
    limit: Duration,
    sync: Mutex<SyncState>,
}

#[derive(Default)]
struct SyncState {
    /// The last finished run: when it ended (monotonic + wall clock) and its error.
    last: Option<(Instant, i64, Option<String>)>,
    /// The run in progress; its result follows on the channel.
    running: Option<watch::Receiver<Option<Finished>>>,
}

/// End of a run (wall clock) and its error.
type Finished = (i64, Option<String>);

/// Result of a sync attempt.
pub struct Synced {
    pub at: Option<i64>,
    pub error: Option<String>,
}

impl OmpStats {
    pub fn new(omp: PathBuf) -> Self {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        Self { path: home.join(".omp").join("stats.db"), omp, wait: SYNC_WAIT, limit: SYNC_LIMIT, sync: Mutex::default() }
    }

    /// Bring the database up to date unless that happened in the last minute. Concurrent callers
    /// share one run, also one that an earlier caller stopped waiting for.
    pub async fn sync(self: &Arc<Self>, force: bool) -> Synced {
        let (mut running, before) = {
            let mut st = self.sync.lock();
            let before = st.last.as_ref().map(|(_, wall, _)| *wall);
            if st.running.is_none()
                && !force
                && let Some((at, wall, error)) = &st.last
                && at.elapsed() < SYNC_EVERY
            {
                return Synced { at: Some(*wall), error: error.clone() };
            }
            (st.running.get_or_insert_with(|| self.start()).clone(), before)
        };
        // Bound first: the borrow of the channel's value must not outlive the match.
        let waited = tokio::time::timeout(self.wait, running.wait_for(Option::is_some)).await.map(|r| r.ok().and_then(|v| v.clone()));
        match waited {
            Ok(Some((wall, error))) => Synced { at: Some(wall), error },
            Ok(None) => Synced { at: before, error: Some("`omp stats` was interrupted".to_owned()) },
            Err(_) => Synced {
                at: before,
                error: Some(format!("`omp stats` is still running after {} s and goes on in the background", self.wait.as_secs())),
            },
        }
    }

    /// Start a run in a task of its own, so it does not end with the query that asked for it.
    fn start(self: &Arc<Self>) -> watch::Receiver<Option<Finished>> {
        let (tx, rx) = watch::channel(None);
        let me = self.clone();
        tokio::spawn(async move {
            let error = me.run().await;
            let wall = coocoo_proto::util::now_ms();
            {
                let mut st = me.sync.lock();
                st.last = Some((Instant::now(), wall, error.clone()));
                st.running = None;
            }
            let _ = tx.send(Some((wall, error)));
        });
        rx
    }

    /// One `omp stats --summary`; its error, if any.
    async fn run(&self) -> Option<String> {
        let mut cmd = tokio::process::Command::new(&self.omp);
        cmd.args(["stats", "--summary"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        match tokio::time::timeout(self.limit, cmd.output()).await {
            Ok(Ok(out)) if out.status.success() => None,
            Ok(Ok(out)) => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                Some(format!("`omp stats` failed: {}", stderr.lines().last().unwrap_or("").trim()))
            }
            Ok(Err(err)) => Some(format!("cannot run `{}`: {err}", self.omp.display())),
            Err(_) => Some(format!("`omp stats` was stopped after {} min", self.limit.as_secs() / 60)),
        }
    }

    /// Open the database read-only and check its schema.
    pub fn open(&self) -> Result<Db, String> {
        Db::open(&self.path)
    }
}

/// One assistant response.
pub struct MessageRow {
    pub session_file: String,
    pub model: String,
    pub provider: String,
    pub agent_type: String,
    pub ts: i64,
    /// ms (omp stores fractional milliseconds).
    pub duration: Option<f64>,
    pub ttft: Option<f64>,
    pub stop_reason: String,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub cost_input: f64,
    pub cost_output: f64,
    pub cost_cache_read: f64,
    pub cost_cache_write: f64,
    pub cost_total: f64,
}

pub struct ToolCallRow {
    pub session_file: String,
    pub name: String,
    pub model: String,
    pub ts: i64,
    pub error: bool,
}

/// A tool call with the id its result has in the session file.
pub struct ToolResultRow {
    pub session_file: String,
    pub call_id: String,
    pub tool: String,
    pub model: String,
    pub ts: i64,
    pub error: bool,
}

pub struct UserRow {
    pub session_file: String,
    pub ts: i64,
    pub model: Option<String>,
    pub signals: crate::report::Signals,
    /// Length in UTF-16 units.
    pub chars: u64,
    pub text: String,
}

pub struct Db {
    conn: Connection,
    /// `meta.rollup_version`.
    pub schema: Option<String>,
}

impl Db {
    pub(crate) fn open(path: &Path) -> Result<Db, String> {
        if !path.exists() {
            return Err(format!("{} does not exist (omp has not recorded any usage on this host)", path.display()));
        }
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        let _ = conn.busy_timeout(Duration::from_secs(10));
        let schema: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key = 'rollup_version'", [], |r| r.get(0))
            .ok();
        for (table, columns) in NEEDED {
            let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})")).map_err(|e| e.to_string())?;
            let have: Vec<String> = stmt.query_map([], |r| r.get::<_, String>(1)).map_err(|e| e.to_string())?.flatten().collect();
            if let Some(missing) = columns.iter().find(|c| !have.iter().any(|h| h == *c)) {
                return Err(format!(
                    "unknown stats.db schema (rollup_version {}): {table}.{missing} is missing — Coocoo needs an update for this omp version",
                    schema.as_deref().unwrap_or("?")
                ));
            }
        }
        Ok(Db { conn, schema })
    }

    pub fn messages(&self, from: i64, to: i64, mut keep: impl FnMut(&str) -> bool) -> Result<Vec<MessageRow>, String> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT session_file, model, provider, agent_type, timestamp, duration, ttft, stop_reason, \
                 input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, \
                 cost_input, cost_output, cost_cache_read, cost_cache_write, cost_total \
                 FROM messages WHERE timestamp >= ?1 AND timestamp < ?2",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query(params![from, to]).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let session_file: String = r.get(0).map_err(|e| e.to_string())?;
            if !keep(&session_file) {
                continue;
            }
            let num = |i: usize| -> u64 { r.get::<_, Option<i64>>(i).ok().flatten().unwrap_or(0).max(0) as u64 };
            let cost = |i: usize| -> f64 { r.get::<_, Option<f64>>(i).ok().flatten().unwrap_or(0.0) };
            out.push(MessageRow {
                session_file,
                model: r.get(1).unwrap_or_default(),
                provider: r.get(2).unwrap_or_default(),
                agent_type: r.get(3).unwrap_or_default(),
                ts: r.get(4).unwrap_or_default(),
                duration: r.get::<_, Option<f64>>(5).ok().flatten(),
                ttft: r.get::<_, Option<f64>>(6).ok().flatten(),
                stop_reason: r.get(7).unwrap_or_default(),
                input: num(8),
                output: num(9),
                cache_read: num(10),
                cache_write: num(11),
                cost_input: cost(12),
                cost_output: cost(13),
                cost_cache_read: cost(14),
                cost_cache_write: cost(15),
                cost_total: cost(16),
            });
        }
        Ok(out)
    }

    pub fn tool_calls(&self, from: i64, to: i64, mut keep: impl FnMut(&str) -> bool) -> Result<Vec<ToolCallRow>, String> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT session_file, tool_name, model, timestamp, is_error FROM tool_calls WHERE timestamp >= ?1 AND timestamp < ?2")
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query(params![from, to]).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let session_file: String = r.get(0).map_err(|e| e.to_string())?;
            if !keep(&session_file) {
                continue;
            }
            out.push(ToolCallRow {
                session_file,
                name: r.get(1).unwrap_or_default(),
                model: r.get(2).unwrap_or_default(),
                ts: r.get(3).unwrap_or_default(),
                error: r.get::<_, Option<i64>>(4).ok().flatten().unwrap_or(0) != 0,
            });
        }
        Ok(out)
    }

    /// Calls of `tool` (of every tool without one), from every session on this host.
    pub fn tool_results(&self, from: i64, to: i64, tool: Option<&str>) -> Result<Vec<ToolResultRow>, String> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT session_file, tool_call_id, tool_name, model, timestamp, is_error FROM tool_calls \
                 WHERE timestamp >= ?1 AND timestamp < ?2 AND (?3 IS NULL OR tool_name = ?3)",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![from, to, tool], |r| {
                Ok(ToolResultRow {
                    session_file: r.get(0)?,
                    call_id: r.get(1)?,
                    tool: r.get(2)?,
                    model: r.get(3)?,
                    ts: r.get(4)?,
                    error: r.get::<_, Option<i64>>(5)?.unwrap_or(0) != 0,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    pub fn user_messages(&self, from: i64, to: i64, mut keep: impl FnMut(&str) -> bool) -> Result<Vec<UserRow>, String> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT session_file, timestamp, model, yelling, profanity, anguish, negation, repetition, blame, chars, prose \
                 FROM user_messages WHERE timestamp >= ?1 AND timestamp < ?2 ORDER BY timestamp",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query(params![from, to]).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let session_file: String = r.get(0).map_err(|e| e.to_string())?;
            if !keep(&session_file) {
                continue;
            }
            let n = |i: usize| -> u64 { r.get::<_, Option<i64>>(i).ok().flatten().unwrap_or(0).max(0) as u64 };
            out.push(UserRow {
                session_file,
                ts: r.get(1).unwrap_or_default(),
                model: r.get(2).ok().flatten(),
                signals: crate::report::Signals { yelling: n(3), profanity: n(4), anguish: n(5), negation: n(6), repetition: n(7), blame: n(8) },
                chars: n(9),
                text: r.get(10).unwrap_or_default(),
            });
        }
        Ok(out)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A fake omp that notes its start and, after `secs`, its end in files next to it.
    fn fake(secs: f32, wait: Duration, limit: Duration) -> (PathBuf, Arc<OmpStats>) {
        let dir = std::env::temp_dir().join(format!("coocoo-omp-{}", coocoo_proto::util::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let omp = dir.join("omp");
        let d = dir.display();
        // Copied by another process: while this one has a program open for writing, a child that a
        // parallel test forks holds it open too, and starting it fails with "Text file busy".
        std::fs::write(dir.join("script"), format!("#!/bin/sh\necho x >> {d}/started\nsleep {secs}\necho x >> {d}/ended\n")).unwrap();
        let copied = std::process::Command::new("install").args(["-m", "755"]).arg(dir.join("script")).arg(&omp).status().unwrap();
        assert!(copied.success());
        (dir.clone(), Arc::new(OmpStats { path: dir.join("stats.db"), omp, wait, limit, sync: Mutex::default() }))
    }

    fn count(dir: &Path, name: &str) -> usize {
        std::fs::read_to_string(dir.join(name)).map_or(0, |s| s.lines().count())
    }

    #[tokio::test]
    async fn a_slow_run_goes_on_and_is_shared() {
        let (dir, stats) = fake(1.5, Duration::from_millis(300), Duration::from_secs(60));
        let first = stats.sync(false).await;
        assert!(first.at.is_none() && first.error.unwrap().contains("goes on in the background"));
        // A query that is dropped while it waits does not end the run either.
        let _ = tokio::time::timeout(Duration::from_millis(50), stats.sync(true)).await;
        let running = stats.sync.lock().running.clone();
        running.unwrap().wait_for(Option::is_some).await.unwrap();
        assert_eq!((count(&dir, "started"), count(&dir, "ended")), (1, 1));
        let done = stats.sync(false).await;
        assert!(done.at.is_some() && done.error.is_none());
        assert_eq!(count(&dir, "started"), 1, "fresh enough");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn a_hanging_run_is_cut_off_and_the_next_one_starts_anew() {
        // Long enough for the shell to start on a busy host.
        let (dir, stats) = fake(30.0, Duration::from_secs(20), Duration::from_secs(2));
        for force in [false, true] {
            let error = stats.sync(force).await.error.unwrap();
            assert!(error.contains("was stopped"), "{error}");
        }
        assert_eq!((count(&dir, "started"), count(&dir, "ended")), (2, 0));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
