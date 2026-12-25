//! How loaded this host was over the last days (`stats.history`), for whoever has to pick a host.
//! Always recorded, so that the values are there when they are asked for; it costs next to nothing:
//! every [`EVERY`] the load average and the memory (no list of processes), averaged per hour in
//! `<data_dir>/load.json`, which is written once an hour and holds [`KEEP`] hours at most (about
//! 25 KB).

use std::path::PathBuf;
use std::sync::Weak;
use std::time::Duration;

use coocoo_proto::util::{now_ms, read_json, write_json_atomic};
use coocoo_proto::{LoadHistory, LoadHour};
use sysinfo::System;

use crate::Stats;

const EVERY: Duration = Duration::from_secs(300);
const KEEP: usize = 14 * 24;

pub(crate) struct Recorder {
    file: PathBuf,
    history: LoadHistory,
    sys: System,
}

impl Recorder {
    pub(crate) fn load(file: PathBuf) -> Self {
        let mut history: LoadHistory = read_json(&file)
            .unwrap_or_else(|err| {
                tracing::warn!(file = %file.display(), %err, "unreadable load history");
                None
            })
            .unwrap_or_default();
        history.cpu_count = std::thread::available_parallelism().map_or(1, |n| n.get() as u32);
        Self { file, history, sys: System::new() }
    }

    /// Take a sample; all there is.
    pub(crate) fn sample(&mut self) -> LoadHistory {
        self.sys.refresh_memory();
        self.history.mem_total = self.sys.total_memory();
        let free = match self.sys.available_memory() {
            0 => self.sys.total_memory().saturating_sub(self.sys.used_memory()),
            free => free,
        };
        if self.add(now_ms() / 3_600_000, System::load_average().five, free)
            && let Err(err) = write_json_atomic(&self.file, &self.history)
        {
            tracing::warn!(file = %self.file.display(), %err, "could not save the load history");
        }
        self.history.clone()
    }

    /// Whether an hour began.
    fn add(&mut self, hour: i64, load: f64, mem_free: u64) -> bool {
        let hours = &mut self.history.hours;
        // A clock that was put back must not leave hours of the future.
        hours.retain(|h| h.hour <= hour);
        if let Some(last) = hours.last_mut().filter(|h| h.hour == hour) {
            let n = f64::from(last.samples);
            last.load += (load - last.load) / (n + 1.0);
            last.mem_free = (last.mem_free as f64 + (mem_free as f64 - last.mem_free as f64) / (n + 1.0)) as u64;
            last.samples += 1;
            return false;
        }
        hours.push(LoadHour { hour, samples: 1, load, mem_free });
        let extra = hours.len().saturating_sub(KEEP);
        hours.drain(..extra);
        true
    }
}

pub(crate) async fn record(stats: Weak<Stats>) {
    while let Some(this) = stats.upgrade() {
        this.history.lock().sample();
        drop(this);
        tokio::time::sleep(EVERY).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hours_are_averaged_and_bounded() {
        let mut r = Recorder::load(PathBuf::from("/nonexistent/load.json"));
        assert!(r.add(10, 1.0, 100), "a new hour is written");
        assert!(!r.add(10, 3.0, 300));
        assert!(!r.add(10, 5.0, 200));
        assert_eq!(r.history.hours, [LoadHour { hour: 10, samples: 3, load: 3.0, mem_free: 200 }]);
        assert!(r.add(16, 1.0, 1), "hours it was off have no entry");
        assert_eq!(r.history.hours.len(), 2);
        assert!(r.add(12, 1.0, 1));
        assert_eq!(r.history.hours.iter().map(|h| h.hour).collect::<Vec<_>>(), [10, 12]);
        for hour in 20..2000 {
            r.add(hour, 1.0, 1);
        }
        assert_eq!((r.history.hours.len(), r.history.hours[0].hour), (KEEP, 2000 - KEEP as i64));
    }
}
