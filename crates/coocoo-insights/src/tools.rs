//! `insights.tools`: how often tools were called and failed, by tool, model and omp version.
//!
//! The calls come from omp's statistics, over all sessions of this host. They have neither the omp
//! version nor the kind of an error; both stand only in the session files (`runtime.version`, since
//! omp 18.12.3). [`Facts`] reads them from there once, going on where it stopped, and keeps just
//! the versions with their start times and a class per failed call. No text, argument or path gets
//! into a report.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use coocoo_proto::util::{read_json, write_json_atomic};
use memchr::memmem;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::LocalContext;
use crate::ledger::LedgerAgent;
use crate::omp::{Db, Synced};
use crate::report::{HostSource, Query};
use crate::usage::Sessions;

/// Reading session files ends this long after the query came in, so that a linked host answers in
/// time; what is left waits for the next query.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(70);
/// No version or no text to go by.
const UNKNOWN: &str = "unknown";
const CANCELLED: &str = "cancelled";

// ─── Report ─────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    pub calls: u64,
    /// Without the cancelled ones.
    pub errors: u64,
    pub cancelled: u64,
}

impl Counts {
    fn add(&mut self, o: Counts) {
        self.calls += o.calls;
        self.errors += o.errors;
        self.cancelled += o.cancelled;
    }
}

/// One combination on one host.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolErrors {
    pub host: String,
    pub tool: String,
    /// omp version, or `unknown`.
    pub version: String,
    pub model: String,
    #[serde(flatten)]
    pub now: Counts,
    /// `errors` by class.
    pub classes: BTreeMap<String, u64>,
    /// The period of equal length before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev: Option<Counts>,
}

/// One tool over all hosts, and split by one property at a time.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolTotal {
    pub tool: String,
    #[serde(flatten)]
    pub now: Counts,
    pub classes: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev: Option<Counts>,
    pub hosts: BTreeMap<String, Split>,
    pub versions: BTreeMap<String, Split>,
    pub models: BTreeMap<String, Split>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Split {
    #[serde(flatten)]
    pub now: Counts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev: Option<Counts>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ToolReport {
    pub query: Option<Query>,
    pub hosts: Vec<HostSource>,
    /// Most calls first; filled by [`ToolReport::finish`].
    pub tools: Vec<ToolTotal>,
    /// Most calls first.
    pub rows: Vec<ToolErrors>,
}

fn add_prev(to: &mut Option<Counts>, prev: Option<Counts>) {
    if let Some(prev) = prev {
        to.get_or_insert_default().add(prev);
    }
}

impl ToolReport {
    /// Fold another host's partial report into this one.
    pub fn merge(&mut self, o: ToolReport) {
        self.hosts.extend(o.hosts);
        self.rows.extend(o.rows);
    }

    /// Sort and sum up once all partials are merged.
    pub fn finish(&mut self) {
        let order = |now: &Counts, prev: &Option<Counts>| std::cmp::Reverse((now.calls, prev.map_or(0, |p| p.calls)));
        self.rows.sort_by(|a, b| {
            let key = |r: &ToolErrors| order(&r.now, &r.prev);
            key(a).cmp(&key(b)).then_with(|| (&a.tool, &a.version, &a.model, &a.host).cmp(&(&b.tool, &b.version, &b.model, &b.host)))
        });
        let mut tools: BTreeMap<&str, ToolTotal> = BTreeMap::new();
        for r in &self.rows {
            let t = tools.entry(&r.tool).or_insert_with(|| ToolTotal { tool: r.tool.clone(), ..ToolTotal::default() });
            t.now.add(r.now);
            add_prev(&mut t.prev, r.prev);
            for (class, n) in &r.classes {
                *t.classes.entry(class.clone()).or_default() += n;
            }
            for (split, key) in [(&mut t.hosts, &r.host), (&mut t.versions, &r.version), (&mut t.models, &r.model)] {
                let part = split.entry(key.clone()).or_default();
                part.now.add(r.now);
                add_prev(&mut part.prev, r.prev);
            }
        }
        self.tools = tools.into_values().collect();
        self.tools.sort_by_key(|t| order(&t.now, &t.prev));
    }
}

pub struct Input<'a> {
    pub ctx: &'a LocalContext,
    pub ledger: &'a [LedgerAgent],
    pub db: Result<Db, String>,
    pub stats: &'a Path,
    pub facts: &'a Facts,
    pub deadline: Instant,
}

/// This host's part (not yet [`ToolReport::finish`]ed). Blocking.
pub fn collect(input: Input, q: &Query, synced: Synced) -> ToolReport {
    let host = &input.ctx.host_id;
    let mut source = HostSource {
        host_id: host.clone(),
        name: input.ctx.host_name.clone(),
        ok: true,
        synced_at: synced.at,
        stats_error: synced.error.map(|e| format!("{e}; the numbers may be outdated")),
        ..HostSource::default()
    };
    let from = if q.compare { q.prev_from() } else { q.from };
    let rows = input.db.and_then(|db| {
        source.schema = db.schema.clone();
        db.tool_results(from, q.to, q.tool.as_deref())
    });
    let mut rows = match rows {
        Ok(rows) => rows,
        Err(err) => {
            source.stats_error = Some(err.replace(&input.stats.display().to_string(), "~/.omp/stats.db"));
            return ToolReport { query: Some(q.clone()), hosts: vec![source], ..ToolReport::default() };
        }
    };
    if let Some(project) = &q.project {
        let sessions = project_sessions(project, input.ctx, input.ledger);
        rows.retain(|r| sessions.resolve(&r.session_file).is_some());
    }
    if let Some(model) = &q.model {
        rows.retain(|r| r.model == *model);
    }

    let files: HashSet<&str> = rows.iter().map(|r| r.session_file.as_str()).collect();
    let (facts, unread) = input.facts.read(&files, input.deadline);
    source.unread_sessions = (unread > 0).then_some(unread);

    let mut out: HashMap<(&str, &str, &str), ToolErrors> = HashMap::new();
    for r in &rows {
        let file = facts.get(r.session_file.as_str());
        let version = file.and_then(|f| f.version_at(r.ts)).unwrap_or(UNKNOWN);
        let e = out.entry((name(&r.tool, ""), version, name(&r.model, "./@+"))).or_insert_with_key(|k| ToolErrors {
            host: host.clone(),
            tool: k.0.to_owned(),
            version: k.1.to_owned(),
            model: k.2.to_owned(),
            prev: q.compare.then(Counts::default),
            ..ToolErrors::default()
        });
        let class = r.error.then(|| file.and_then(|f| f.errors.get(&r.call_id)).map_or(UNKNOWN, String::as_str));
        let cancelled = class == Some(CANCELLED);
        let one = Counts { calls: 1, errors: u64::from(r.error && !cancelled), cancelled: u64::from(cancelled) };
        if r.ts < q.from {
            add_prev(&mut e.prev, Some(one));
            continue;
        }
        e.now.add(one);
        if let Some(class) = class.filter(|_| !cancelled) {
            *e.classes.entry(class.to_owned()).or_default() += 1;
        }
    }
    let rows = out.into_values().collect();
    ToolReport { query: Some(q.clone()), hosts: vec![source], tools: Vec::new(), rows }
}

/// The sessions of the agents that belong (or, deleted, belonged) to `project`.
fn project_sessions(project: &str, ctx: &LocalContext, ledger: &[LedgerAgent]) -> Sessions {
    let live: HashMap<&str, Option<&str>> = ctx.agents.iter().map(|a| (a.id.as_str(), a.project_id.as_deref())).collect();
    let mut sessions = Sessions::default();
    for a in ledger {
        let now = live.get(a.id.as_str()).copied().flatten().or(a.project_id.as_deref());
        if now == Some(project) {
            a.session_files.iter().for_each(|f| sessions.add(0, f));
        }
    }
    for a in ctx.agents.iter().filter(|a| a.project_id.as_deref() == Some(project)) {
        a.session_file.iter().for_each(|f| sessions.add(0, f));
    }
    sessions
}

/// The name of a tool or (`extra` characters allowed) a model. A model can call a tool by any
/// text, which must not get out.
fn name<'a>(name: &'a str, extra: &str) -> &'a str {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_-:".contains(c) || extra.contains(c);
    if !name.is_empty() && name.len() <= 100 && !name.starts_with('/') && name.chars().all(plain) { name } else { "(invalid name)" }
}

// ─── Facts from the session files ───────────────────────────────────────────────────────────

/// What was read from the session files, kept in one file. It is loaded for a query only.
pub struct Facts {
    path: PathBuf,
    lock: Mutex<()>,
}

#[derive(Default, Serialize, Deserialize)]
pub struct FileFacts {
    /// Size and mtime (Unix ms) when it was last read.
    len: u64,
    mtime: i64,
    /// Read up to here (the end of a line).
    offset: u64,
    /// Hash of the bytes before `offset`: another one means that the file was rewritten.
    tail: u64,
    /// omp version of the messages from a time on (Unix ms); `None`: they do not say.
    versions: Vec<(i64, Option<String>)>,
    /// Tool call id → class of its error.
    errors: HashMap<String, String>,
}

impl FileFacts {
    fn version_at(&self, ts: i64) -> Option<&str> {
        self.versions.iter().rfind(|(from, _)| *from <= ts)?.1.as_deref()
    }
}

/// Changes with the format or the classes: older facts are read again.
const FACTS_VERSION: u32 = 1;

#[derive(Default, Serialize, Deserialize)]
struct Stored {
    version: u32,
    files: HashMap<String, FileFacts>,
}

impl Facts {
    pub fn new(path: PathBuf) -> Self {
        Self { path, lock: Mutex::new(()) }
    }

    /// The facts of `files` after reading what is new in them, and how many could not be read to
    /// their end before `deadline`. A file that is gone keeps the facts it had.
    fn read(&self, files: &HashSet<&str>, deadline: Instant) -> (HashMap<String, FileFacts>, u64) {
        let _lock = self.lock.lock();
        let mut stored = read_json::<Stored>(&self.path).ok().flatten().filter(|s| s.version == FACTS_VERSION).unwrap_or_default();
        stored.version = FACTS_VERSION;
        let (mut changed, mut unread) = (false, 0);
        for &file in files {
            let Ok(meta) = std::fs::metadata(file) else { continue };
            let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as i64);
            let known = stored.files.get(file);
            if known.is_some_and(|f| f.len == meta.len() && f.mtime == mtime) {
                continue;
            }
            if Instant::now() >= deadline {
                unread += 1;
                continue;
            }
            let facts = stored.files.entry(file.to_owned()).or_default();
            match facts.update(Path::new(file), deadline) {
                Ok(true) => (facts.len, facts.mtime) = (meta.len(), mtime),
                Ok(false) => unread += 1,
                Err(err) => {
                    tracing::debug!(%err, "cannot read a session file for the tool statistics");
                    unread += 1;
                }
            }
            changed = true;
        }
        if changed && let Err(err) = write_json_atomic(&self.path, &stored) {
            tracing::warn!(%err, "cannot keep the tool statistics");
        }
        (stored.files, unread)
    }
}

impl FileFacts {
    /// Read on from `offset`; `false` when `deadline` passed before the end.
    fn update(&mut self, path: &Path, deadline: Instant) -> std::io::Result<bool> {
        let mut file = File::open(path)?;
        if file.metadata()?.len() < self.offset || tail(&mut file, self.offset)? != self.tail {
            // Rewritten. The classes stay: omp may have replaced the texts of old results.
            (self.offset, self.tail) = (0, 0);
            self.versions.clear();
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut reader = BufReader::with_capacity(256 * 1024, file);
        let mut line = Vec::new();
        let done = loop {
            line.clear();
            line.shrink_to(1024 * 1024);
            reader.read_until(b'\n', &mut line)?;
            if line.last() != Some(&b'\n') {
                break true;
            }
            self.offset += line.len() as u64;
            self.line(&line);
            if Instant::now() >= deadline {
                break false;
            }
        };
        self.tail = tail(&mut reader.into_inner(), self.offset)?;
        Ok(done)
    }

    fn line(&mut self, line: &[u8]) {
        // Compact JSON in a fixed order: `type`, ids, `runtime`, then the message.
        if !line.starts_with(b"{\"type\":\"message\"") {
            return;
        }
        let head = &line[..line.len().min(1024)];
        let head = &head[..memmem::find(head, b"\"message\":{").unwrap_or(head.len())];
        const VERSION: &[u8] = b"\"runtime\":{\"version\":\"";
        let version = memmem::find(head, VERSION).and_then(|at| {
            let rest = &head[at + VERSION.len()..];
            let version = std::str::from_utf8(&rest[..memchr::memchr(b'"', rest)?]).ok()?;
            let plain = version.len() <= 40 && version.chars().all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c));
            plain.then_some(version)
        });
        let new_version = self.versions.last().is_none_or(|(_, last)| last.as_deref() != version);
        let failed = memmem::find(line, b"\"isError\":true").is_some();
        if !new_version && !failed {
            return;
        }
        let Ok(Entry { message }) = serde_json::from_slice::<Entry>(line) else { return };
        if new_version {
            self.versions.push((message.timestamp, version.map(str::to_owned)));
        }
        if let (true, Some(id)) = (message.is_error, message.tool_call_id) {
            let class = classify(&message.details, &message.content);
            if class != UNKNOWN || !self.errors.contains_key(&id) {
                self.errors.insert(id, class.to_owned());
            }
        }
    }
}

/// Hash of the last bytes before `offset` (FNV-1a).
fn tail(file: &mut File, offset: u64) -> std::io::Result<u64> {
    let from = offset.saturating_sub(256);
    file.seek(SeekFrom::Start(from))?;
    let mut bytes = Vec::with_capacity(256);
    file.take(offset - from).read_to_end(&mut bytes)?;
    Ok(if bytes.is_empty() { 0 } else { bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3)) })
}

#[derive(Deserialize)]
struct Entry {
    message: Message,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Message {
    timestamp: i64,
    #[serde(default)]
    tool_call_id: Option<String>,
    #[serde(default)]
    is_error: bool,
    #[serde(default)]
    details: serde_json::Value,
    #[serde(default)]
    content: Content,
}

#[derive(Default, Deserialize)]
#[serde(untagged)]
enum Content {
    Parts(Vec<Part>),
    Text(String),
    #[default]
    None,
}

#[derive(Deserialize)]
struct Part {
    #[serde(default)]
    text: Option<String>,
}

/// The class of a failed call. What omp says in `details` goes before its wording.
fn classify(details: &serde_json::Value, content: &Content) -> &'static str {
    // `edit` names the reason.
    if let Some(kind) = details["errorKind"].as_str() {
        return match kind {
            "unseen_lines" | "unknown_tag" | "stale_tag" | "other_file_tag" | "out_of_range" => "staleAnchor",
            "missing_tag" | "header_only" | "parse" | "ambiguous_boundary" => "invalidArguments",
            _ => "other",
        };
    }
    let text = match content {
        Content::Parts(parts) => parts.iter().find_map(|p| p.text.as_deref().filter(|t| !t.trim().is_empty())).unwrap_or(""),
        Content::Text(text) => text,
        Content::None => "",
    };
    let lines = || text.lines().map(str::trim).filter(|l| !l.is_empty());
    let (first, last) = (lines().next().unwrap_or(""), lines().next_back().unwrap_or(""));
    let either = |f: &dyn Fn(&str) -> bool| f(first) || f(last);
    // The exit code of a command, before anything the command itself printed.
    if details["exitCode"].is_number() {
        return "nonZeroExit";
    }
    let cancelled = |l: &str| {
        ["Operation aborted", "Command aborted", "[aborted]", "Ask tool was cancelled", "Ask interrupted", "KeyboardInterrupt: Execution interrupted", "Skipped due to", "RPC client disconnected"]
            .iter()
            .any(|p| l.starts_with(p))
    };
    if either(&cancelled) {
        return CANCELLED;
    }
    let has = |l: &str, words: &[&str]| {
        let l = l.to_ascii_lowercase();
        words.iter().any(|w| l.contains(w))
    };
    // `eval`: the agent's code threw.
    if details["cells"].as_array().is_some_and(|cells| cells.iter().any(|c| c["status"] == "error")) {
        return "codeError";
    }
    if first.is_empty() || first.starts_with("[shaken ") {
        return UNKNOWN;
    }
    if either(&|l| has(l, &["timed out", "timeout"])) {
        "timeout"
    } else if has(first, &["anchors to lines", "is not from this session", "changed between read and edit"]) {
        "staleAnchor"
    } else if has(first, &["validation failed", "invalid", "must be ", "must begin", "missing ", "unknown eval tool", "is not part of", "edit rejected"])
        || (first.starts_with("Tool ") && first.ends_with(" not found"))
    {
        "invalidArguments"
    } else if has(first, &["not found", "no such file", "does not exist", "unknown agent"]) {
        "notFound"
    } else if has(first, &["failed to fetch", "offline", "unreachable", "connection refused", "connection reset", "network"]) {
        "network"
    } else {
        "other"
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::io::Write;

    use serde_json::{Value, json};

    use super::*;

    const T: i64 = 1_798_000_000_000;
    const SECRET: &str = "s3cret";

    /// A stats.db and session files in a directory of their own.
    struct Fixture {
        dir: PathBuf,
        conn: rusqlite::Connection,
        facts: Facts,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Fixture {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("coocoo-tools-{}", coocoo_proto::util::new_id()));
            std::fs::create_dir_all(&dir).unwrap();
            let conn = rusqlite::Connection::open(dir.join("stats.db")).unwrap();
            conn.execute_batch(
                "CREATE TABLE messages (session_file, model, provider, agent_type, timestamp, duration, ttft, stop_reason, input_tokens, \
                 output_tokens, cache_read_tokens, cache_write_tokens, cost_input, cost_output, cost_cache_read, cost_cache_write, cost_total);
                 CREATE TABLE tool_calls (session_file, tool_call_id, tool_name, model, timestamp, is_error);
                 CREATE TABLE user_messages (session_file, timestamp, model, chars, yelling, profanity, anguish, negation, repetition, blame, prose);",
            )
            .unwrap();
            let facts = Facts::new(dir.join("facts.json"));
            Self { dir, conn, facts }
        }

        fn file(&self, session: &str) -> String {
            self.dir.join(format!("{session}.jsonl")).display().to_string()
        }

        fn line(&self, session: &str, line: &str) {
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(self.file(session)).unwrap();
            f.write_all(line.as_bytes()).unwrap();
        }

        /// A call of `tool` and its result: `error` is `(details, text)` of a failed one.
        fn call(&self, session: &str, n: i64, tool: &str, version: Option<&str>, error: Option<(Value, &str)>) {
            let ts = T + n * 1000;
            let runtime = version.map(|v| format!("\"runtime\":{{\"version\":\"{v}\"}},")).unwrap_or_default();
            let id = format!("call{n}");
            self.line(session, &format!("{{\"type\":\"message\",\"id\":\"a{n}\",{runtime}\"message\":{{\"role\":\"assistant\",\"content\":[],\"timestamp\":{ts}}}}}\n"));
            let failed = error.is_some();
            let (details, text) = error.unwrap_or((json!({}), "\"isError\":true is only text here"));
            let result = json!({ "role": "toolResult", "toolCallId": id, "toolName": tool, "content": [{ "type": "text", "text": text }], "details": details, "isError": failed, "timestamp": ts + 10 });
            self.line(session, &format!("{{\"type\":\"message\",\"id\":\"r{n}\",{runtime}\"message\":{result}}}\n"));
            self.conn.execute("INSERT INTO tool_calls VALUES (?1, ?2, ?3, 'model-x', ?4, ?5)", rusqlite::params![self.file(session), id, tool, ts, failed]).unwrap();
        }

        fn query_at(&self, q: Value, deadline: Instant, facts: &Facts) -> ToolReport {
            let mut query = json!({ "from": T, "to": T + 1_000_000, "compare": false });
            query.as_object_mut().unwrap().extend(q.as_object().unwrap().clone());
            let ctx = LocalContext { host_id: "h1".into(), host_name: "h1".into(), projects: Vec::new(), agents: Vec::new() };
            let ledger = [LedgerAgent {
                id: "a".into(),
                title: "A".into(),
                project_id: Some("p".into()),
                cwd: "/".into(),
                worktree: None,
                session_files: vec![self.file("s1")],
                parent_id: None,
                created_at: T,
                deleted_at: None,
            }];
            let stats = self.dir.join("stats.db");
            let input = Input { ctx: &ctx, ledger: &ledger, db: Db::open(&stats), stats: &stats, facts, deadline };
            let mut report = collect(input, &serde_json::from_value(query).unwrap(), Synced { at: Some(1), error: None });
            report.finish();
            report
        }

        fn query(&self, q: Value) -> ToolReport {
            self.query_at(q, Instant::now() + Duration::from_secs(60), &self.facts)
        }
    }

    fn splits(split: &BTreeMap<String, Split>) -> Vec<(&str, u64, u64, u64)> {
        split.iter().map(|(k, s)| (k.as_str(), s.now.calls, s.now.errors, s.now.cancelled)).collect()
    }

    fn classes(t: &ToolTotal) -> Vec<(&str, u64)> {
        t.classes.iter().map(|(k, n)| (k.as_str(), *n)).collect()
    }

    #[test]
    fn errors_have_a_class() {
        let text = |t: &str| Content::Parts(vec![Part { text: Some(t.to_owned()) }]);
        for (details, t, class) in [
            (json!({ "errorKind": "unseen_lines" }), "[shaken ~90 tokens]", "staleAnchor"),
            (json!({ "errorKind": "parse" }), "x", "invalidArguments"),
            (json!({ "errorKind": "brand_new" }), "x", "other"),
            (json!({ "exitCode": 1 }), "Command aborted by the script", "nonZeroExit"),
            (json!({}), "some output\n\nCommand aborted", CANCELLED),
            (json!({}), "Operation aborted", CANCELLED),
            (json!({}), "Ask tool was cancelled by the user", CANCELLED),
            (json!({ "cells": [{ "status": "error" }] }), "Traceback\nKeyboardInterrupt: Execution interrupted", CANCELLED),
            (json!({ "cells": [{ "status": "error" }] }), "Traceback\nValueError: not found", "codeError"),
            (json!({}), "partial\nCommand timed out after 300 seconds", "timeout"),
            (json!({}), "Path 'a' not found", "notFound"),
            (json!({}), "Tool nonsense not found", "invalidArguments"),
            (json!({}), "Validation failed for tool \"wait\":", "invalidArguments"),
            (json!({}), "Cannot search https://x: Failed to fetch URL (HTTP 404)", "network"),
            (json!({}), "Could not rasterize SVG", "other"),
            (json!({}), "[shaken ~90 tokens]", UNKNOWN),
        ] {
            assert_eq!(classify(&details, &text(t)), class, "{t}");
        }
        assert_eq!(classify(&Value::Null, &Content::None), UNKNOWN);
    }

    #[test]
    fn calls_split_by_version_and_nothing_else_gets_out() {
        let f = Fixture::new();
        let stale = || Some((json!({ "errorKind": "stale_tag", "diff": SECRET }), SECRET));
        f.call("s1", -5, "edit", Some("19.1.1"), stale());
        f.call("s1", 1, "edit", Some("19.1.1"), stale());
        f.call("s1", 2, "edit", Some("19.8.7"), None);
        f.call("s1", 3, "edit", Some("19.8.7"), Some((json!({}), "Operation aborted")));
        f.call("s2", 4, "edit", None, Some((json!({}), &format!("/home/{SECRET}/x went wrong"))));
        f.call("s2", 5, &format!("read /home/{SECRET}"), Some("19.8.7"), None);
        f.call("s2", 6, "bash", Some(&format!("../{SECRET}")), Some((json!({ "exitCode": 2 }), SECRET)));

        let r = f.query(json!({ "tool": "edit", "from": T, "to": T + 10_000, "compare": true }));
        assert_eq!(r.tools.len(), 1);
        let edit = &r.tools[0];
        assert_eq!((edit.now, edit.prev), (Counts { calls: 4, errors: 2, cancelled: 1 }, Some(Counts { calls: 1, errors: 1, cancelled: 0 })));
        assert_eq!(splits(&edit.versions), [("19.1.1", 1, 1, 0), ("19.8.7", 2, 0, 1), ("unknown", 1, 1, 0)]);
        assert_eq!(classes(edit), [("other", 1), ("staleAnchor", 1)]);
        assert_eq!(r.rows.iter().map(|r| r.now.calls).sum::<u64>(), 4);

        let all = f.query(json!({}));
        assert_eq!(all.tools.iter().map(|t| t.tool.as_str()).collect::<BTreeSet<_>>(), ["(invalid name)", "bash", "edit"].into());
        for text in [serde_json::to_string(&all).unwrap(), serde_json::to_string(&r).unwrap()] {
            assert!(!text.contains(SECRET) && !text.contains(&f.dir.display().to_string()), "{text}");
        }
        let kept = std::fs::read_to_string(f.dir.join("facts.json")).unwrap();
        assert!(!kept.contains(SECRET), "{kept}");

        // Only the sessions of the project's agents.
        let project = f.query(json!({ "project": "p" }));
        assert_eq!((project.tools.len(), project.tools[0].now.calls), (1, 3));
        assert!(f.query(json!({ "project": "other" })).tools.is_empty());
    }

    #[test]
    fn a_growing_file_is_read_on_also_after_a_restart() {
        let f = Fixture::new();
        f.call("s1", 1, "edit", Some("19.1.1"), Some((json!({ "errorKind": "parse" }), "")));
        // A line omp is still writing.
        f.line("s1", "{\"type\":\"message\",\"id\":\"");
        assert_eq!(splits(&f.query(json!({})).tools[0].versions), [("19.1.1", 1, 1, 0)]);
        let stored = || read_json::<Stored>(&f.dir.join("facts.json")).unwrap().unwrap();
        let read = stored().files[&f.file("s1")].offset;
        f.line("s1", "x\"}\n");
        f.call("s1", 2, "edit", Some("19.8.7"), Some((json!({ "errorKind": "stale_tag" }), "")));
        // The part read before is not read again: spoil a version there, keeping the length.
        let text = std::fs::read_to_string(f.file("s1")).unwrap();
        std::fs::write(f.file("s1"), text.replacen("19.1.1", "19.0.0", 1)).unwrap();

        let restarted = Facts::new(f.dir.join("facts.json"));
        let r = f.query_at(json!({}), Instant::now() + Duration::from_secs(60), &restarted);
        assert_eq!(splits(&r.tools[0].versions), [("19.1.1", 1, 1, 0), ("19.8.7", 1, 1, 0)]);
        assert_eq!(classes(&r.tools[0]), [("invalidArguments", 1), ("staleAnchor", 1)]);
        assert!(stored().files[&f.file("s1")].offset > read);
    }

    #[test]
    fn rewritten_and_removed_files() {
        let f = Fixture::new();
        f.call("s1", 1, "read", Some("19.1.1"), Some((json!({}), "Path 'a' not found")));
        f.call("s1", 2, "read", Some("19.1.1"), None);
        f.query(json!({}));
        // omp replaced an old result's text: the class it had stays.
        let text = std::fs::read_to_string(f.file("s1")).unwrap();
        std::fs::write(f.file("s1"), text.replace("Path 'a' not found", "[shaken ~9 tokens]").replace("\"id\":\"r2\"", "\"id\":\"rewritten\"")).unwrap();
        let r = f.query(json!({}));
        assert_eq!((classes(&r.tools[0]), splits(&r.tools[0].versions)), (vec![("notFound", 1)], vec![("19.1.1", 2, 1, 0)]));
        // The file is gone: what was read stays, what was not is unknown.
        std::fs::remove_file(f.file("s1")).unwrap();
        let r = f.query(json!({}));
        assert_eq!(splits(&r.tools[0].versions), [("19.1.1", 2, 1, 0)]);
        std::fs::remove_file(f.dir.join("facts.json")).unwrap();
        let r = f.query(json!({}));
        assert_eq!((classes(&r.tools[0]), splits(&r.tools[0].versions)), (vec![("unknown", 1)], vec![("unknown", 2, 1, 0)]));
    }

    #[test]
    fn what_there_is_no_time_for_waits_for_the_next_query() {
        let f = Fixture::new();
        f.call("s1", 1, "edit", Some("19.8.7"), None);
        let late = f.query_at(json!({}), Instant::now(), &f.facts);
        assert_eq!((late.hosts[0].unread_sessions, splits(&late.tools[0].versions)), (Some(1), vec![("unknown", 1, 0, 0)]));
        let next = f.query(json!({}));
        assert_eq!((next.hosts[0].unread_sessions, splits(&next.tools[0].versions)), (None, vec![("19.8.7", 1, 0, 0)]));
    }
}
