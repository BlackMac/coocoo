//! What a running `wait` (omp) or `coocoo_wait` (Coocoo) waits for, and since when.
//!
//! Why, the agent says itself: both take a `reason` (omp's `wait` through [`EXTENSION`]). omp sends a `tool_execution_update` with the running jobs as
//! soon as it blocks, and again when one of them changes. Services and replies owed by other
//! agents are not in there: they are followed here from the calls that started or sent them.
//! What is not known stays unknown (no targets) rather than guessed.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use coocoo_proto::util::{preview, truncate};
use coocoo_proto::{TimelineItem, ToolStatus, ToolWait, WaitKind, WaitTarget};
use serde_json::Value;

use crate::title::shorten;

/// omp's tool that blocks until a background job, a service or a reply is there.
pub(crate) const WAIT: &str = "wait";
const COOCOO_WAIT: &str = "coocoo_wait";
/// Waits for the same thing at most this far apart are one wait to the user (omp's `wait`
/// returns after a few seconds at first, and the agent calls it again).
const GAP_MS: i64 = 60_000;
/// Jobs whose full command is kept, oldest dropped first.
const MAX_COMMANDS: usize = 64;
const MAX_WAITED: usize = 256;
/// omp extension that gives `wait` its required `reason`.
pub(crate) const EXTENSION: &str = include_str!("wait_reason.js");
/// Longest reason shown, in bytes; the call's arguments have the whole one.
const MAX_REASON: usize = 240;
/// Longest label in the agent's summary, in bytes; the timeline item has the whole one.
const SUMMARY_LABEL: usize = 160;

/// How a job's omp widget stood at the last update: its `updatedAt` moves with the job's output
/// (while its state stays the same).
struct Widget {
    state: String,
    updated_at: i64,
    output_at: Option<i64>,
}

/// The call that started a background job.
#[derive(Clone)]
struct JobCommand {
    job: String,
    /// Whole: omp's labels are cut short.
    command: Option<String>,
    intent: Option<String>,
}

#[derive(Default)]
pub(crate) struct WaitTracker {
    /// Services the agent started that still run.
    services: BTreeMap<String, WaitTarget>,
    /// Agents it messaged in this run that have not written back.
    replies: BTreeSet<String>,
    /// The background jobs' commands, oldest first.
    commands: Vec<JobCommand>,
    widgets: HashMap<String, Widget>,
    /// Target → when the agent first waited for it, and until when it did so last.
    waited: HashMap<String, (i64, i64)>,
}

fn key(target: &WaitTarget) -> String {
    format!("{:?}:{}:{}", target.kind, target.host.as_deref().unwrap_or_default(), target.id)
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

/// The `reason` of a call that waits, else the intent omp's own `wait` may carry.
pub(crate) fn wait_reason(args: Option<&Value>, intent: Option<&str>) -> Option<String> {
    let reason = args.and_then(|args| text(args, "reason")).or(intent)?;
    Some(preview(reason, MAX_REASON)).filter(|reason| !reason.is_empty())
}

impl WaitTracker {
    /// A tool call starts at `ts`: what it waits for as far as known yet; `None` for tools that
    /// do not wait.
    pub fn started(&mut self, name: &str, args: Option<&Value>, ts: i64) -> Option<ToolWait> {
        let targets = match name {
            WAIT => {
                if self.services.is_empty() {
                    self.replies.iter().map(|id| WaitTarget::new(WaitKind::Reply, id.clone(), id.clone())).collect()
                } else {
                    self.services.values().cloned().collect()
                }
            }
            COOCOO_WAIT => {
                let id = text(args?, "agentId")?;
                let host = text(args?, "host").map(str::to_owned);
                vec![WaitTarget { host, ..WaitTarget::new(WaitKind::Agent, id.to_owned(), id.to_owned()) }]
            }
            _ => return None,
        };
        let since = if targets.is_empty() {
            self.waited.get("").filter(|(_, until)| until + GAP_MS >= ts).map_or(ts, |(since, _)| *since)
        } else {
            self.since(&targets, ts, ts)
        };
        Some(ToolWait { reason: None, since, targets })
    }

    /// An update of a `wait` that started at `ts`: only what still runs is awaited.
    pub fn updated(&mut self, wait: &mut ToolWait, result: &Value, ts: i64) {
        let Some(jobs) = jobs(result) else { return };
        let running = jobs.iter().filter(|job| text(job, "status") == Some("running"));
        let mut targets: Vec<WaitTarget> = running.filter_map(|job| self.target(job)).collect();
        for target in &mut targets {
            // Known from the subagent's own progress, which omp sends separately.
            if let Some(old) = wait.targets.iter().find(|t| t.kind == WaitKind::Subagent && key(t) == key(target)) {
                target.activity.clone_from(&old.activity);
                target.last_output_at = old.last_output_at;
            }
        }
        targets.extend(self.services.values().cloned());
        self.set(wait, targets, ts, ts);
    }

    /// The call ended at `now`. It keeps what it waited for, incl. what finished meanwhile.
    pub fn ended(&mut self, wait: &mut ToolWait, result: Option<&Value>, ts: i64, now: i64) {
        let mut targets: Vec<WaitTarget> = result.and_then(jobs).into_iter().flatten().filter_map(|job| self.target(job)).collect();
        if targets.is_empty() {
            targets = std::mem::take(&mut wait.targets);
        }
        for target in &mut targets {
            target.activity = None;
            target.last_output_at = None;
        }
        self.set(wait, targets, ts, now);
        if wait.targets.is_empty() {
            wait.since = self.first("", ts, now);
        }
    }

    fn set(&mut self, wait: &mut ToolWait, targets: Vec<WaitTarget>, ts: i64, until: i64) {
        if !targets.is_empty() {
            let since = self.since(&targets, ts, until);
            // The time never jumps back while a call runs because one of its jobs finished.
            wait.since = if wait.targets.is_empty() { since } else { since.min(wait.since) };
        }
        wait.targets = targets;
    }

    fn since(&mut self, targets: &[WaitTarget], ts: i64, until: i64) -> i64 {
        targets.iter().map(|t| self.first(&key(t), ts, until)).min().unwrap_or(ts)
    }

    /// When the waiting for `key` began that a call started at `ts` belongs to.
    fn first(&mut self, key: &str, ts: i64, until: i64) -> i64 {
        if self.waited.len() > MAX_WAITED {
            self.waited.retain(|_, (_, last)| *last + GAP_MS >= ts);
        }
        let entry = self.waited.entry(key.to_owned()).or_insert((ts, ts));
        if entry.1 + GAP_MS < ts {
            *entry = (ts, ts);
        }
        entry.1 = entry.1.max(until);
        entry.0
    }

    fn target(&mut self, job: &Value) -> Option<WaitTarget> {
        let id = text(job, "id")?;
        let kind = match text(job, "type") {
            Some("bash") => WaitKind::Command,
            Some("task") => WaitKind::Subagent,
            _ => WaitKind::Job,
        };
        // A subagent given more work runs as a new job (`Helper-2`) of the same agent.
        let name = if kind == WaitKind::Subagent { text(job, "agentUrlId").unwrap_or(id) } else { id };
        let mut target = WaitTarget::new(kind, name.to_owned(), text(job, "label").unwrap_or(name).to_owned());
        let started_by = self.commands.iter().rev().find(|c| c.job == id);
        // `…` marks the cut, also for the redaction of a secret that was cut in half.
        if let Some(head) = target.label.strip_suffix("...") {
            target.label = format!("{head}…");
            target.command = started_by.and_then(|c| c.command.clone());
        }
        // omp has a small model name jobs whose output it follows (`live`).
        let named = || job.get("widget").filter(|w| kind == WaitKind::Command && text(w, "state") == Some("live")).and_then(|w| text(w, "title"));
        target.title = started_by.and_then(|c| c.intent.clone()).or_else(|| named().map(str::to_owned));
        target.started_at = job.get("startedAtMs").and_then(Value::as_i64);
        if kind != WaitKind::Subagent {
            target.last_output_at = self.output_at(id, job);
        }
        Some(target)
    }

    fn output_at(&mut self, id: &str, job: &Value) -> Option<i64> {
        let widget = job.get("widget")?;
        let (state, updated_at) = (text(widget, "state")?, widget.get("updatedAt")?.as_i64()?);
        let old = self.widgets.remove(id);
        let output_at = match old {
            Some(old) if old.state == state && updated_at > old.updated_at => Some(updated_at),
            Some(old) => old.output_at,
            None => None,
        };
        if text(job, "status") == Some("running") {
            self.widgets.insert(id.to_owned(), Widget { state: state.to_owned(), updated_at, output_at });
        }
        output_at
    }

    /// A tool call that started at `ts` returned `result`: note the jobs and services it left
    /// running, and the messages it sent. `args` is its whole or truncated JSON.
    pub fn note_result(&mut self, name: &str, args: &str, intent: Option<&str>, result: &Value, ts: i64) {
        let Some(details) = result.get("details") else { return };
        if name == "bash" {
            let command = || {
                // Cut arguments are no valid JSON any more; then the label has to do.
                let args: Value = serde_json::from_str(args).ok()?;
                text(&args, "command").map(str::to_owned)
            };
            let async_job = details.get("async").and_then(|a| text(a, "jobId"));
            let children = details.get("backgroundJobs").and_then(Value::as_array).into_iter().flatten().filter_map(|j| text(j, "id"));
            let ids: Vec<&str> = async_job.into_iter().chain(children).collect();
            if !ids.is_empty() {
                let (command, intent) = (command(), intent.map(str::to_owned));
                self.commands.extend(ids.into_iter().map(|id| JobCommand { job: id.to_owned(), command: command.clone(), intent: intent.clone() }));
                let excess = self.commands.len().saturating_sub(MAX_COMMANDS);
                self.commands.drain(..excess);
            }
            if let Some(service) = details.get("service")
                && let Some(id) = text(service, "name")
            {
                self.service_state(id, text(service, "state"));
                if let Some(target) = self.services.get_mut(id) {
                    target.command = command();
                    target.started_at = Some(ts);
                }
            }
        }
        // `write proc://<id>/kill`
        if let Some(daemon) = details.pointer("/proc/daemon")
            && let Some(id) = text(daemon, "key")
            && self.services.contains_key(id)
        {
            self.service_state(id, text(daemon, "state"));
        }
        // `write agent://<id>`
        if let Some(message) = details.get("message")
            && text(message, "op") == Some("send")
        {
            for receipt in message.get("receipts").and_then(Value::as_array).into_iter().flatten() {
                if let Some(to) = text(receipt, "to")
                    && text(receipt, "outcome") != Some("failed")
                {
                    self.replies.insert(to.to_owned());
                }
            }
        }
    }

    fn service_state(&mut self, id: &str, state: Option<&str>) {
        if matches!(state, Some("starting" | "running" | "ready")) {
            self.services.entry(id.to_owned()).or_insert_with(|| WaitTarget::new(WaitKind::Service, id.to_owned(), id.to_owned()));
        } else {
            self.services.remove(id);
        }
    }

    /// omp told the agent that services ended (`launch-completion`).
    pub fn services_ended(&mut self, details: &Value) {
        for daemon in details.get("daemons").and_then(Value::as_array).into_iter().flatten() {
            if let Some(id) = text(daemon, "key") {
                self.services.remove(id);
            }
        }
    }

    pub fn reply_arrived(&mut self, details: &Value) {
        if let Some(from) = text(details, "from") {
            self.replies.remove(from);
        }
    }

    /// A run started: omp only counts messages sent in the current one.
    pub fn run_started(&mut self) {
        self.replies.clear();
    }
}

fn jobs(result: &Value) -> Option<&Vec<Value>> {
    let details = result.get("details").filter(|d| text(d, "op") == Some("wait"))?;
    details.get("jobs")?.as_array()
}

/// Put the titles of awaited agents of this host in place of their ids. `title` looks one up;
/// agents of other hosts keep the id (clients know those).
pub(crate) fn name_agents(item: &mut TimelineItem, local_host: &str, title: impl Fn(&str) -> Option<String>) {
    let Some(wait) = item.tool.as_mut().and_then(|t| t.wait.as_mut()) else { return };
    for target in wait.targets.iter_mut().filter(|t| t.kind == WaitKind::Agent) {
        if target.host.as_deref() == Some(local_host) {
            target.host = None;
        }
        if target.host.is_none()
            && let Some(title) = title(&target.id)
        {
            target.label = title;
        }
    }
}

/// The short form of a running wait for the agent's summary: what is awaited since when,
/// without what changes all the time. `item` must be redacted already.
pub(crate) fn brief(item: &TimelineItem) -> Option<ToolWait> {
    let tool = item.tool.as_ref().filter(|t| t.status == ToolStatus::Running)?;
    let wait = tool.wait.as_ref()?;
    let targets = wait
        .targets
        .iter()
        .map(|t| WaitTarget {
            host: t.host.clone(),
            title: t.title.as_deref().map(|title| preview(title, SUMMARY_LABEL)),
            started_at: t.started_at,
            ..WaitTarget::new(t.kind, truncate(&t.id, SUMMARY_LABEL), if t.kind == WaitKind::Agent { shorten(&t.label, SUMMARY_LABEL) } else { preview(&t.label, SUMMARY_LABEL) })
        })
        .collect();
    Some(ToolWait { reason: wait.reason.clone(), since: wait.since, targets })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn update(jobs: Value) -> Value {
        json!({ "details": { "op": "wait", "jobs": jobs } })
    }

    fn job(id: &str) -> Value {
        json!({ "id": id, "type": "bash", "label": id, "status": "running" })
    }

    /// A `wait` from `from` to `to` whose update lists `jobs`; returns since when it counts.
    fn wait(tracker: &mut WaitTracker, jobs: &[&str], from: i64, to: i64) -> i64 {
        let mut wait = tracker.started(WAIT, None, from).unwrap();
        let result = update(jobs.iter().map(|id| job(id)).collect());
        if !jobs.is_empty() {
            tracker.updated(&mut wait, &result, from);
        }
        let since = wait.since;
        tracker.ended(&mut wait, Some(&result), from, to);
        assert_eq!(wait.since, since);
        since
    }

    #[test]
    fn waits_in_a_row_for_the_same_thing_count_from_the_first() {
        let mut tracker = WaitTracker::default();
        assert_eq!(wait(&mut tracker, &["a"], 1_000, 6_000), 1_000);
        assert_eq!(wait(&mut tracker, &["a", "b"], 8_000, 900_000), 1_000);
        // `a` is done; `b` was awaited from the second call on.
        assert_eq!(wait(&mut tracker, &["b"], 905_000, 910_000), 8_000);
        assert_eq!(wait(&mut tracker, &["c"], 912_000, 913_000), 912_000, "something else");
        assert_eq!(wait(&mut tracker, &["b"], 910_000 + GAP_MS + 1, 980_000), 910_000 + GAP_MS + 1, "after other work");
        // Unknown ones follow each other just the same.
        assert_eq!(wait(&mut tracker, &[], 1_000_000, 1_005_000), 1_000_000);
        assert_eq!(wait(&mut tracker, &[], 1_006_000, 1_007_000), 1_000_000);
    }

    #[test]
    fn the_time_goes_on_when_the_reason_is_worded_anew() {
        let mut tracker = WaitTracker::default();
        let mut waits = [("test run", 1_000), ("the tests, then the merge", 8_000)].map(|(reason, from)| {
            let args = json!({ "reason": reason });
            let mut wait = tracker.started(WAIT, Some(&args), from).unwrap();
            wait.reason = wait_reason(Some(&args), None);
            tracker.updated(&mut wait, &update(json!([job("a")])), from);
            tracker.ended(&mut wait, None, from, from + 5_000);
            wait
        });
        assert_eq!(waits.each_ref().map(|w| w.since), [1_000, 1_000]);
        assert_eq!(waits.each_mut().map(|w| w.reason.take().unwrap()), ["test run", "the tests, then the merge"]);
        let mut agent = |reason: &str, from| {
            let args = json!({ "agentId": "x", "reason": reason });
            let mut wait = tracker.started(COOCOO_WAIT, Some(&args), from).unwrap();
            tracker.ended(&mut wait, None, from, from + 5_000);
            wait.since
        };
        assert_eq!((agent("its report", 20_000), agent("the report of x", 27_000)), (20_000, 20_000));
    }

    #[test]
    fn a_reason_is_one_short_line_or_none() {
        let reason = |value: &str| wait_reason(Some(&json!({ "reason": value })), None);
        assert_eq!(reason("  Testlauf,\n danach Merge ").as_deref(), Some("Testlauf, danach Merge"));
        assert_eq!(reason(" \n "), None);
        assert!(reason(&"ä".repeat(500)).unwrap().len() <= MAX_REASON + '…'.len_utf8());
        assert_eq!(wait_reason(Some(&json!({})), Some("Waiting for release run")).as_deref(), Some("Waiting for release run"));
        assert_eq!(wait_reason(None, None), None);
    }

    #[test]
    fn a_command_is_called_what_it_is_about_when_that_is_known() {
        let mut tracker = WaitTracker::default();
        let started = json!({ "details": { "async": { "jobId": "a" } } });
        tracker.note_result("bash", r#"{"command":"python3 x.py"}"#, Some("Checking links"), &started, 0);
        let mut b = job("b");
        b["widget"] = json!({ "title": "b", "state": "authoring", "updatedAt": 1 });
        let mut wait = tracker.started(WAIT, None, 0).unwrap();
        let mut titles = |b: &Value| {
            tracker.updated(&mut wait, &update(json!([job("a"), b])), 0);
            wait.targets.iter().map(|t| t.title.clone()).collect::<Vec<_>>()
        };
        assert_eq!(titles(&b), [Some("Checking links".into()), None]);
        b["widget"] = json!({ "title": "countdown · progress", "state": "live", "updatedAt": 2 });
        assert_eq!(titles(&b), [Some("Checking links".into()), Some("countdown · progress".into())]);
    }

    #[test]
    fn the_time_does_not_jump_back_when_a_job_finishes() {
        let mut tracker = WaitTracker::default();
        wait(&mut tracker, &["a"], 0, 5_000);
        let mut running = tracker.started(WAIT, None, 6_000).unwrap();
        tracker.updated(&mut running, &update(json!([job("a"), job("b")])), 6_000);
        tracker.updated(&mut running, &update(json!([job("b")])), 6_000);
        assert_eq!((running.since, running.targets.len()), (0, 1));
    }

    #[test]
    fn only_a_widget_that_moves_counts_as_output() {
        let mut tracker = WaitTracker::default();
        let mut wait = tracker.started(WAIT, None, 0).unwrap();
        let mut seen = |state: &str, at: i64| {
            let mut job = job("a");
            job["widget"] = json!({ "state": state, "updatedAt": at });
            tracker.updated(&mut wait, &update(json!([job])), 0);
            wait.targets[0].last_output_at
        };
        assert_eq!(seen("authoring", 10), None);
        assert_eq!(seen("live", 20), None, "omp only finished its title");
        assert_eq!(seen("live", 20), None);
        assert_eq!(seen("live", 30), Some(30));
        assert_eq!(seen("live", 30), Some(30));
    }
}
