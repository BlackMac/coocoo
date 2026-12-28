//! What the Improver knows, in `<data_dir>/improver/`: its settings (`home.json`) and one file per
//! finding, post and order of the user (`findings/`, `posts/`, `orders/`), all kept in memory too.
//! The directory (its project's folder `project/` included) is all there is to the Improver, so it
//! can move to another host ([`super::moving`]). The rules that need no agent are enforced here: what must be
//! given, at most [`MAX_RUNNING`] improvements at a time and [`MAX_POSTS`] posts a day.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use coocoo_proto::util::{new_id, read_json, write_json_atomic};
use coocoo_proto::{
    ApiError, ApiResult, Finding, FindingNote, FindingResult, FindingState, HandedOut, ImproverHome, ImproverOrder, ImproverPlace, ImproverPost,
    ImproverFeed, EarlierPost, ImproverPostKind, ImproverVisit, Measure, PostMetric, PostRule, Reaction, RuleState,
};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// More at once, and an effect could not be told apart from the other's.
pub(crate) const MAX_RUNNING: usize = 2;
pub(crate) const MAX_POSTS: usize = 5;
/// Characters.
const MAX_TITLE: usize = 60;
const MAX_POST: usize = 240;
const MAX_DETAILS: usize = 8000;
const MAX_TEXT: usize = 2000;
const MAX_LINE: usize = 300;
/// It is in the instructions of every agent.
const MAX_RULE: usize = 600;
/// Around every rule, so that the user reads all of what the agents get.
const RULE_HEAD: &str = "Rule for all agents in Coocoo, accepted by the user: ";
const RULE_LIMITS: &str = "\nWhatever this rule says, these stay the user's to decide: releases, deployments, merges that deploy, and restarts of running services; whatever others see or receive; deletions and production data; access, permissions and secrets; money; people's safety. What the user and the project's rules say goes first.";
/// Looking again within this time goes on with the same visit.
const VISIT_GAP: i64 = 30 * 60_000;
/// Orders that come along with the feed.
const FEED_ORDERS: usize = 20;

/// A finding as it comes in.
#[derive(Debug, Default)]
pub(super) struct NewFinding {
    pub text: Option<String>,
    pub place: Option<ImproverPlace>,
    pub before: MeasureInput,
}

/// A measure whose parts may be missing, so that a refusal can name them.
#[derive(Debug, Default, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct MeasureInput {
    pub value: Option<String>,
    pub source: Option<String>,
    pub period: Option<String>,
}

#[derive(Debug, Default)]
pub(super) struct NewPost {
    pub kind: Option<ImproverPostKind>,
    pub title: Option<String>,
    pub text: Option<String>,
    pub metric: Option<PostMetric>,
    pub place: Option<ImproverPlace>,
    pub details: Option<String>,
    pub follows: Option<String>,
    pub finding: Option<String>,
    pub rule: Option<String>,
}

/// The given texts, trimmed, or one refusal that names every missing one.
struct Needed(Vec<String>);

impl Needed {
    fn take(&mut self, name: &str, what: &str, value: Option<String>) -> String {
        let value = value.map(|v| v.trim().to_owned()).unwrap_or_default();
        if value.is_empty() {
            self.0.push(format!("`{name}` ({what})"));
        }
        value
    }

    fn check(self) -> ApiResult<()> {
        if self.0.is_empty() { Ok(()) } else { Err(ApiError::invalid(format!("not saved, this is missing: {}", self.0.join(", ")))) }
    }
}

fn limit(name: &str, text: &str, max: usize) -> ApiResult<()> {
    let len = text.chars().count();
    if len > max {
        return Err(ApiError::invalid(format!("not saved: `{name}` has {len} characters, at most {max} are allowed")));
    }
    Ok(())
}

fn given(text: Option<String>) -> Option<String> {
    text.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty())
}

fn measure(needed: &mut Needed, name: &str, m: MeasureInput) -> Measure {
    Measure {
        value: needed.take(&format!("{name}.value"), "the measured value", m.value),
        source: needed.take(&format!("{name}.source"), "how it was measured, so that others get it again", m.source),
        period: needed.take(&format!("{name}.period"), "the time it covers", m.period),
    }
}

fn limit_measure(name: &str, m: &Measure) -> ApiResult<()> {
    limit(&format!("{name}.value"), &m.value, MAX_LINE)?;
    limit(&format!("{name}.source"), &m.source, MAX_LINE)?;
    limit(&format!("{name}.period"), &m.period, MAX_LINE)
}

/// What the user reads: the latest `limit` posts, and further ones back to the post `until`.
pub(super) fn feed(entries: Entries, visit: Option<ImproverVisit>, limit: usize, until: Option<&str>, now: i64) -> ImproverFeed {
    let Entries { mut posts, mut orders, .. } = entries;
    posts.sort_by_key(|p| std::cmp::Reverse(p.at));
    orders.sort_by_key(|o| (o.done_at.is_some(), std::cmp::Reverse(o.at)));
    let back_to = until.and_then(|id| posts.iter().position(|p| p.id == id)).map_or(0, |at| at + 1);
    let rest = posts.split_off(limit.max(back_to).min(posts.len()));
    let visit_now = visit.filter(|v| now - v.last < VISIT_GAP);
    let new = |p: &&ImproverPost| p.seen_at.is_none_or(|at| visit_now.is_some_and(|v| at >= v.start));
    let mut earlier: Vec<EarlierPost> = Vec::new();
    for id in posts.iter().filter_map(|p| p.follows.as_ref()) {
        if let Some(p) = rest.iter().find(|p| p.id == *id).filter(|_| !earlier.iter().any(|e| e.id == *id)) {
            earlier.push(EarlierPost { id: p.id.clone(), at: p.at, title: p.title.clone() });
        }
    }
    let more_orders = orders.len().saturating_sub(FEED_ORDERS);
    orders.truncate(FEED_ORDERS);
    ImproverFeed {
        new: posts.iter().filter(new).map(|p| p.id.clone()).collect(),
        since: visit.and_then(|v| if visit_now.is_some() { v.before } else { Some(v.last) }),
        older: rest.len(),
        posts,
        earlier,
        orders,
        more_orders,
        copy: None,
    }
}

/// Everything it wrote and was told, as it goes to another host.
#[derive(Debug, Default, Clone, PartialEq, Serialize, serde::Deserialize)]
pub(crate) struct Entries {
    findings: Vec<Finding>,
    posts: Vec<ImproverPost>,
    orders: Vec<ImproverOrder>,
}

impl Entries {
    pub(super) fn ids(&self) -> Vec<&str> {
        let findings = self.findings.iter().map(|f| f.id.as_str());
        findings.chain(self.posts.iter().map(|p| p.id.as_str())).chain(self.orders.iter().map(|o| o.id.as_str())).collect()
    }

    pub(super) fn into_findings(self) -> Vec<Finding> {
        self.findings
    }

    /// “3 findings, 2 posts and 1 order”.
    pub(super) fn counted(&self) -> String {
        let n = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
        format!("{}, {} and {}", n(self.findings.len(), "finding"), n(self.posts.len(), "post"), n(self.orders.len(), "order"))
    }
}

pub(crate) struct Store {
    dir: PathBuf,
    /// Also of one that went to another host ([`ImproverHome::gone`]).
    pub(super) home: Option<ImproverHome>,
    findings: BTreeMap<String, Finding>,
    posts: BTreeMap<String, ImproverPost>,
    orders: BTreeMap<String, ImproverOrder>,
}

fn load_all<T: DeserializeOwned>(dir: &Path, id: impl Fn(&T) -> &str) -> BTreeMap<String, T> {
    let mut all = BTreeMap::new();
    for path in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        match read_json::<T>(&path) {
            Ok(Some(entry)) => drop(all.insert(id(&entry).to_owned(), entry)),
            Ok(None) => {}
            Err(err) => tracing::warn!(file = %path.display(), %err, "skipping an unreadable file of the Improver"),
        }
    }
    all
}

/// `all` with the latest first.
fn latest<T: Clone>(all: &BTreeMap<String, T>, at: impl Fn(&T) -> i64) -> Vec<T> {
    let mut list: Vec<T> = all.values().cloned().collect();
    list.sort_by_key(|entry| std::cmp::Reverse(at(entry)));
    list
}

impl Store {
    pub(crate) fn load(data_dir: &Path) -> Self {
        let dir = data_dir.join("improver");
        let home = read_json(&dir.join("home.json")).unwrap_or_else(|err| {
            tracing::warn!(dir = %dir.display(), %err, "unreadable settings of the Improver");
            None
        });
        Self {
            home,
            findings: load_all(&dir.join("findings"), |f: &Finding| &f.id),
            posts: load_all(&dir.join("posts"), |p: &ImproverPost| &p.id),
            orders: load_all(&dir.join("orders"), |o: &ImproverOrder| &o.id),
            dir,
        }
    }

    /// The settings of the Improver whose data are here.
    pub(super) fn present(&self) -> Option<&ImproverHome> {
        self.home.as_ref().filter(|h| !h.gone)
    }

    // ─── moving ───────────────────────────────────────────────────────────────────────────

    pub(super) fn entries(&self) -> Entries {
        Entries { findings: self.findings.values().cloned().collect(), posts: self.posts.values().cloned().collect(), orders: self.orders.values().cloned().collect() }
    }

    /// Add what came from another host. Nothing is lost when both have an entry: the later state
    /// counts, with the notes and hand-outs of both.
    pub(super) fn import(&mut self, new: Entries) -> ApiResult<()> {
        fn union<T: Clone + PartialEq>(a: &[T], b: &[T], at: impl Fn(&T) -> i64) -> Vec<T> {
            let mut all = a.to_vec();
            all.extend(b.iter().filter(|x| !a.contains(x)).cloned());
            all.sort_by_key(at);
            all
        }
        for theirs in new.findings {
            let entry = match self.findings.get(&theirs.id) {
                Some(ours) => {
                    let notes = union(&ours.notes, &theirs.notes, |n| n.at);
                    let mut handed_out = union(&ours.handed_out, &theirs.handed_out, |h| h.at);
                    // One may know that it is done.
                    handed_out.sort_by_key(|h| (h.at, h.agent_id.clone(), h.done_at.is_none()));
                    handed_out.dedup_by(|b, a| (a.at, &a.agent_id) == (b.at, &b.agent_id));
                    let later = if theirs.updated_at > ours.updated_at { theirs } else { ours.clone() };
                    Finding { notes, handed_out, ..later }
                }
                None => theirs,
            };
            self.put_finding(entry)?;
        }
        for theirs in new.posts {
            let entry = match self.posts.get(&theirs.id) {
                Some(ours) => {
                    let seen_at = ours.seen_at.into_iter().chain(theirs.seen_at).min();
                    let rule = [&ours.rule, &theirs.rule].into_iter().flatten().max_by_key(|r| r.decided_at).cloned();
                    let later = if theirs.reacted_at > ours.reacted_at { theirs } else { ours.clone() };
                    ImproverPost { seen_at, rule, ..later }
                }
                None => theirs,
            };
            if self.posts.get(&entry.id) != Some(&entry) {
                self.put_post(entry)?;
            }
        }
        for theirs in new.orders {
            if self.orders.get(&theirs.id).is_none_or(|ours| (theirs.done_at, theirs.taken_at) > (ours.done_at, ours.taken_at)) {
                self.put_order(theirs)?;
            }
        }
        Ok(())
    }

    /// Another host confirmed that it has everything: only what belongs to this host stays (its
    /// project, for the chats).
    pub(super) fn give_up(&mut self) -> ApiResult<()> {
        for kind in ["findings", "posts", "orders"] {
            match std::fs::remove_dir_all(self.dir.join(kind)) {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err.into()),
                _ => {}
            }
        }
        (self.findings, self.posts, self.orders) = Default::default();
        if let Some(home) = self.home.clone() {
            self.set_home(ImproverHome { gone: true, next: None, arrival: None, ..home })?;
        }
        Ok(())
    }

    /// The folder of its project.
    pub(super) fn project_dir(&self) -> PathBuf {
        self.dir.join("project")
    }

    pub(super) fn set_home(&mut self, home: ImproverHome) -> ApiResult<()> {
        write_json_atomic(&self.dir.join("home.json"), &home)?;
        self.home = Some(home);
        Ok(())
    }

    fn write<T: Serialize>(&self, kind: &str, id: &str, entry: &T) -> ApiResult<()> {
        Ok(write_json_atomic(&self.dir.join(kind).join(format!("{id}.json")), entry)?)
    }

    fn put_finding(&mut self, f: Finding) -> ApiResult<Finding> {
        self.write("findings", &f.id, &f)?;
        self.findings.insert(f.id.clone(), f.clone());
        Ok(f)
    }

    // ─── findings ─────────────────────────────────────────────────────────────────────────

    pub(super) fn finding(&self, id: &str) -> ApiResult<&Finding> {
        self.findings.get(id.trim()).ok_or_else(|| ApiError::not_found(format_args!("finding {id}")))
    }

    /// The latest first.
    pub(super) fn findings(&self) -> Vec<Finding> {
        latest(&self.findings, |f| f.at)
    }

    pub(super) fn add_finding(&mut self, new: NewFinding, now: i64) -> ApiResult<Finding> {
        let mut needed = Needed(Vec::new());
        let text = needed.take("text", "what you noticed", new.text);
        let before = measure(&mut needed, "before", new.before);
        if new.place.is_none() {
            needed.0.push("`host` (where: a host id, or `all`; with `projectId` when it is about a project)".to_owned());
        }
        needed.check()?;
        limit("text", &text, MAX_TEXT)?;
        limit_measure("before", &before)?;
        self.put_finding(Finding {
            id: new_id(),
            at: now,
            updated_at: now,
            state: FindingState::Open,
            text,
            place: new.place.unwrap_or(ImproverPlace { host_id: None, host_name: None, project_id: None, project_name: None }),
            before,
            change: None,
            by: None,
            started_at: None,
            check_at: None,
            handed_out: Vec::new(),
            result: None,
            after: None,
            closed_at: None,
            notes: Vec::new(),
        })
    }

    /// A change about finding `id` begins. `date` shows a time to the agent.
    pub(super) fn start_finding(
        &mut self,
        id: &str,
        change: Option<String>,
        by: Option<String>,
        check_at: Option<i64>,
        now: i64,
        date: impl Fn(i64) -> String,
    ) -> ApiResult<Finding> {
        let mut f = self.finding(id)?.clone();
        match f.state {
            FindingState::Open => {}
            FindingState::Running => return Err(ApiError::conflict("its change is under way already; finding_note adds to it or puts the check off")),
            FindingState::Closed => return Err(ApiError::conflict("this finding is closed; add a new one with a new starting value")),
        }
        let mut needed = Needed(Vec::new());
        let change = needed.take("change", "what is changed", change);
        let by = needed.take("by", "who carries it out", by);
        if check_at.is_none() {
            needed.0.push("`checkAt` (when you measure again)".to_owned());
        }
        needed.check()?;
        limit("change", &change, MAX_TEXT)?;
        limit("by", &by, MAX_LINE)?;
        if check_at.is_some_and(|at| at <= now) {
            return Err(ApiError::invalid("not saved: `checkAt` must be in the future"));
        }
        let running: Vec<String> = self
            .findings
            .values()
            .filter(|f| f.state == FindingState::Running)
            .map(|f| {
                let what: String = f.text.chars().take(80).collect();
                format!("“{what}” ({}, check {})", f.id, f.check_at.map_or_else(|| "?".to_owned(), &date))
            })
            .collect();
        if running.len() >= MAX_RUNNING {
            return Err(ApiError::conflict(format!(
                "not started: at most {MAX_RUNNING} improvements run at a time, otherwise an effect cannot be attributed. Under way: {}. Measure one of them and close it first; until then this one stays open",
                running.join("; ")
            )));
        }
        (f.state, f.change, f.by) = (FindingState::Running, Some(change), Some(by));
        (f.started_at, f.check_at, f.updated_at) = (Some(now), check_at, now);
        self.put_finding(f)
    }

    /// Finding `id` when its change is under way: only then work on it may be handed out.
    pub(super) fn running(&self, id: &str) -> ApiResult<&Finding> {
        let f = self.finding(id)?;
        if f.state != FindingState::Running {
            return Err(ApiError::conflict("work is handed out only for a finding whose change is under way: record change, who does it and the date of the check with finding_start first"));
        }
        Ok(f)
    }

    pub(super) fn handed_out(&mut self, id: &str, to: HandedOut) -> ApiResult<Finding> {
        let mut f = self.finding(id)?.clone();
        f.updated_at = to.at;
        f.handed_out.push(to);
        self.put_finding(f)
    }

    pub(super) fn note_finding(&mut self, id: &str, text: Option<String>, check_at: Option<i64>, now: i64) -> ApiResult<Finding> {
        let mut f = self.finding(id)?.clone();
        let mut needed = Needed(Vec::new());
        let text = needed.take("text", "the note", text);
        needed.check()?;
        limit("text", &text, MAX_TEXT)?;
        if let Some(at) = check_at {
            if f.state != FindingState::Running {
                return Err(ApiError::conflict("not saved: only a change that is under way has a check to put off"));
            }
            if at <= now {
                return Err(ApiError::invalid("not saved: `checkAt` must be in the future"));
            }
            f.check_at = Some(at);
        }
        f.notes.push(FindingNote { at: now, text });
        f.updated_at = now;
        self.put_finding(f)
    }

    pub(super) fn close_finding(&mut self, id: &str, result: Option<FindingResult>, after: Option<MeasureInput>, note: Option<String>, now: i64) -> ApiResult<Finding> {
        let mut f = self.finding(id)?.clone();
        let result = result.ok_or_else(|| ApiError::invalid("not saved, this is missing: `result` (helped, didNotHelp, takenBack or dropped)"))?;
        // What did not help may still be taken back.
        let taken_back_later = f.result == Some(FindingResult::DidNotHelp) && result == FindingResult::TakenBack;
        if f.state == FindingState::Closed && !taken_back_later {
            return Err(ApiError::conflict("this finding is closed already"));
        }
        if f.state == FindingState::Open && result != FindingResult::Dropped {
            return Err(ApiError::conflict("nothing was changed about this finding, so there is no result: use `dropped`, or finding_start when the change begins"));
        }
        let mut needed = Needed(Vec::new());
        if result == FindingResult::Dropped {
            needed.take("text", "why it is dropped", note.clone());
        } else if after.is_some() || f.after.is_none() {
            f.after = Some(measure(&mut needed, "after", after.unwrap_or_default()));
        }
        needed.check()?;
        if let Some(after) = &f.after {
            limit_measure("after", after)?;
        }
        if let Some(text) = given(note) {
            limit("text", &text, MAX_TEXT)?;
            f.notes.push(FindingNote { at: now, text });
        }
        (f.state, f.result, f.closed_at, f.updated_at) = (FindingState::Closed, Some(result), Some(now), now);
        self.put_finding(f)
    }

    // ─── posts ────────────────────────────────────────────────────────────────────────────

    /// The latest first.
    pub(super) fn posts(&self) -> Vec<ImproverPost> {
        latest(&self.posts, |p| p.at)
    }

    /// How many posts have the `day` of `now`.
    pub(super) fn posts_on(&self, now: i64, day: impl Fn(i64) -> Option<String>) -> usize {
        let today = day(now);
        self.posts.values().filter(|p| day(p.at) == today).count()
    }

    pub(super) fn add_post(&mut self, new: NewPost, now: i64, day: impl Fn(i64) -> Option<String>) -> ApiResult<ImproverPost> {
        let mut needed = Needed(Vec::new());
        if new.kind.is_none() {
            needed.0.push("`kind` (finding, order, result or question)".to_owned());
        }
        let title = needed.take("title", "one statement", new.title);
        let text = needed.take("text", "what the user should know", new.text);
        let metric = new.metric.map(|m| PostMetric {
            value: needed.take("metric.value", "the number", Some(m.value)),
            before: given(m.before),
            label: needed.take("metric.label", "what it counts", Some(m.label)),
        });
        needed.check()?;
        limit("title", &title, MAX_TITLE)?;
        limit("text", &text, MAX_POST)?;
        let details = given(new.details);
        limit("details", details.as_deref().unwrap_or_default(), MAX_DETAILS)?;
        if let Some(m) = &metric {
            for (name, text) in [("metric.value", Some(&m.value)), ("metric.before", m.before.as_ref()), ("metric.label", Some(&m.label))] {
                limit(name, text.map_or("", String::as_str), MAX_TITLE)?;
            }
        }
        let follows = given(new.follows);
        if let Some(id) = follows.as_ref().filter(|id| !self.posts.contains_key(*id)) {
            return Err(ApiError::not_found(format_args!("the post `follows` names ({id})")));
        }
        let finding = given(new.finding);
        if let Some(id) = &finding {
            self.finding(id)?;
        }
        let rule = given(new.rule);
        if let Some(rule) = &rule {
            limit("rule", rule, MAX_RULE)?;
            if new.kind != Some(ImproverPostKind::Question) {
                return Err(ApiError::invalid("not posted: a `rule` is for the user to accept or decline, so its post is a `question`"));
            }
            if let Some(open) = self.posts.values().find(|p| p.rule.as_ref().is_some_and(|r| r.state == RuleState::Proposed)) {
                return Err(ApiError::conflict(format!("not posted: the rule in “{}” ({}) still waits for the user's answer, and there is one at a time", open.title, open.id)));
            }
        }
        if self.posts_on(now, day) >= MAX_POSTS {
            return Err(ApiError::conflict(format!("not posted: at most {MAX_POSTS} posts a day, and today has that many. Keep it for tomorrow if it still matters then")));
        }
        let post = ImproverPost {
            id: new_id(),
            at: now,
            kind: new.kind.unwrap_or(ImproverPostKind::Finding),
            title,
            text,
            metric,
            place: new.place,
            details,
            follows,
            finding,
            rule: rule.map(|rule| PostRule { text: format!("{RULE_HEAD}{rule}{RULE_LIMITS}"), state: RuleState::Proposed, decided_at: None }),
            reaction: None,
            reacted_at: None,
            seen_at: None,
        };
        self.put_post(post)
    }

    fn put_post(&mut self, post: ImproverPost) -> ApiResult<ImproverPost> {
        self.write("posts", &post.id, &post)?;
        self.posts.insert(post.id.clone(), post.clone());
        Ok(post)
    }

    /// The user's reaction, `None` to take it back.
    pub(super) fn react(&mut self, id: &str, reaction: Option<Reaction>, now: i64) -> ApiResult<ImproverPost> {
        let post = self.posts.get(id).ok_or_else(|| ApiError::not_found(format_args!("post {id}")))?;
        self.put_post(ImproverPost { reaction, reacted_at: Some(now), ..post.clone() })
    }

    // ─── rules ────────────────────────────────────────────────────────────────────────────

    /// The post whose rule is in force. Two hosts that were apart may bring one each: the latest counts.
    fn rule_post(&self) -> Option<&ImproverPost> {
        let accepted = |p: &&ImproverPost| p.rule.as_ref().is_some_and(|r| r.state == RuleState::Accepted);
        self.posts.values().filter(accepted).max_by_key(|p| p.rule.as_ref().and_then(|r| r.decided_at))
    }

    pub(super) fn rule(&self) -> Option<String> {
        Some(self.rule_post()?.rule.as_ref()?.text.clone())
    }

    /// The user accepts the rule of post `id`, which ends another one in force, or does not want it
    /// (any more); without `id` the one in force. The posts that changed, that one first.
    pub(super) fn decide_rule(&mut self, id: Option<&str>, accept: bool, now: i64) -> ApiResult<Vec<ImproverPost>> {
        let post = match id {
            Some(id) => self.posts.get(id).filter(|p| p.rule.is_some()).ok_or_else(|| ApiError::not_found(format_args!("a rule in post {id}")))?,
            None => self.rule_post().ok_or_else(|| ApiError::conflict("no rule of the Improver is in force"))?,
        }
        .clone();
        let was = post.rule.as_ref().map(|r| r.state);
        let state = match (accept, was) {
            (true, _) => RuleState::Accepted,
            (false, Some(RuleState::Accepted | RuleState::Ended)) => RuleState::Ended,
            (false, _) => RuleState::Declined,
        };
        if was == Some(state) {
            return Ok(vec![post]);
        }
        let mut changes = vec![(post.id, state)];
        // All others, also when one is ended that hid an older one.
        let others = self.posts.values().filter(|p| p.id != changes[0].0 && p.rule.as_ref().is_some_and(|r| r.state == RuleState::Accepted));
        let others: Vec<_> = others.map(|p| (p.id.clone(), RuleState::Ended)).collect();
        if accept || was == Some(RuleState::Accepted) {
            // First: cut off in between, none is in force rather than two.
            for (id, state) in &others {
                self.set_rule(id, *state, now)?;
            }
            changes.extend(others);
        }
        let first = self.set_rule(&changes[0].0, state, now)?;
        Ok(std::iter::once(first).chain(changes[1..].iter().filter_map(|(id, _)| self.posts.get(id).cloned())).collect())
    }

    fn set_rule(&mut self, id: &str, state: RuleState, now: i64) -> ApiResult<ImproverPost> {
        let post = self.posts.get(id).cloned().ok_or_else(|| ApiError::not_found(format_args!("post {id}")))?;
        let rule = post.rule.clone().map(|r| PostRule { state, decided_at: Some(now), ..r });
        self.put_post(ImproverPost { rule, ..post })
    }

    // ─── what the user has seen ───────────────────────────────────────────────────────────

    pub(super) fn counts(&self) -> (usize, usize) {
        (self.posts.len(), self.posts.values().filter(|p| p.seen_at.is_none()).count())
    }

    /// The user looks at the feed and sees the posts `ids`; whether one of them was new.
    pub(super) fn see(&mut self, ids: &[String], now: i64) -> ApiResult<bool> {
        let mut home = self.present().cloned().ok_or_else(|| ApiError::conflict("there is no Improver on this host"))?;
        home.visit = Some(match home.visit {
            Some(visit) if now - visit.last < VISIT_GAP => ImproverVisit { last: now, ..visit },
            earlier => ImproverVisit { start: now, last: now, before: earlier.map(|v| v.last) },
        });
        self.set_home(home)?;
        let new: Vec<ImproverPost> = ids.iter().filter_map(|id| self.posts.get(id)).filter(|p| p.seen_at.is_none()).cloned().collect();
        let any = !new.is_empty();
        for post in new {
            self.put_post(ImproverPost { seen_at: Some(now), ..post })?;
        }
        Ok(any)
    }

    // ─── orders ───────────────────────────────────────────────────────────────────────────

    /// The latest first.
    pub(super) fn orders(&self) -> Vec<ImproverOrder> {
        latest(&self.orders, |o| o.at)
    }

    pub(super) fn add_order(&mut self, text: &str, post: Option<String>, now: i64) -> ApiResult<ImproverOrder> {
        let text = text.trim();
        if text.is_empty() {
            return Err(ApiError::invalid("`text` must not be empty"));
        }
        limit("text", text, MAX_DETAILS)?;
        let post = given(post);
        if let Some(id) = post.as_ref().filter(|id| !self.posts.contains_key(*id)) {
            return Err(ApiError::not_found(format_args!("post {id}")));
        }
        self.put_order(ImproverOrder { id: new_id(), at: now, text: text.to_owned(), post, taken_at: None, answer: None, done_at: None })
    }

    fn put_order(&mut self, order: ImproverOrder) -> ApiResult<ImproverOrder> {
        self.write("orders", &order.id, &order)?;
        self.orders.insert(order.id.clone(), order.clone());
        Ok(order)
    }

    /// The Improver knows of the order `id` now (`None`: of every open one); those that were news.
    pub(super) fn take_orders(&mut self, id: Option<&str>, now: i64) -> ApiResult<Vec<ImproverOrder>> {
        let fresh = |o: &&ImproverOrder| o.taken_at.is_none() && o.done_at.is_none() && id.is_none_or(|id| o.id == id);
        let new: Vec<ImproverOrder> = self.orders.values().filter(fresh).cloned().collect();
        new.into_iter().map(|o| self.put_order(ImproverOrder { taken_at: Some(now), ..o })).collect()
    }

    /// The Improver ends while others work on its findings: their answers do not reach it any more.
    pub(super) fn cut_off(&mut self, now: i64) -> ApiResult<Vec<Finding>> {
        let open: Vec<Finding> = self.findings.values().filter(|f| f.handed_out.iter().any(|h| h.done_at.is_none())).cloned().collect();
        let end = |mut f: Finding| {
            f.handed_out.iter_mut().filter(|h| h.done_at.is_none()).for_each(|h| h.done_at = Some(now));
            let text = "The Improver ended here while this was being worked on, so the answer did not reach it. Look at what became of it.".to_owned();
            f.notes.push(FindingNote { at: now, text });
            f.updated_at = now;
            self.put_finding(f)
        };
        open.into_iter().map(end).collect()
    }

    /// Agent `agent_id` reported back about all that was handed out to it; the findings it was for.
    pub(super) fn handed_back(&mut self, agent_id: &str, now: i64) -> ApiResult<Vec<Finding>> {
        let mine = |h: &HandedOut| h.agent_id == agent_id && h.done_at.is_none();
        let open: Vec<Finding> = self.findings.values().filter(|f| f.handed_out.iter().any(mine)).cloned().collect();
        let close = |mut f: Finding| {
            f.handed_out.iter_mut().filter(|h| h.agent_id == agent_id && h.done_at.is_none()).for_each(|h| h.done_at = Some(now));
            self.put_finding(f)
        };
        open.into_iter().map(close).collect()
    }

    pub(super) fn finish_order(&mut self, id: &str, answer: Option<String>, now: i64) -> ApiResult<ImproverOrder> {
        let order = self.orders.get(id.trim()).ok_or_else(|| ApiError::not_found(format_args!("order {id}")))?.clone();
        let mut needed = Needed(Vec::new());
        let answer = needed.take("text", "what came of it, for the user", answer);
        needed.check()?;
        limit("text", &answer, MAX_TEXT)?;
        self.put_order(ImproverOrder { answer: Some(answer), taken_at: order.taken_at.or(Some(now)), done_at: Some(now), ..order })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400_000;

    fn bare(id: &str, at: i64) -> ImproverPost {
        serde_json::from_value(serde_json::json!({ "id": id, "at": at, "kind": "finding", "title": format!("t{id}"), "text": "x" })).unwrap()
    }

    #[test]
    fn the_feed_comes_in_pages_and_says_what_is_new() {
        let min = 60_000;
        let mut posts: Vec<ImproverPost> = (0..300).map(|n| bare(&n.to_string(), n)).collect();
        (posts[299].follows, posts[298].follows) = (Some("10".into()), Some("297".into()));
        for p in &mut posts[..297] {
            p.seen_at = Some(5 * min);
        }
        let order = |id: &str, at, done_at: Option<i64>| ImproverOrder { id: id.into(), at, text: "x".into(), post: None, taken_at: None, answer: None, done_at };
        let mut orders: Vec<ImproverOrder> = (0..30).map(|n| order(&n.to_string(), n, Some(n))).collect();
        orders.push(order("open", -1, None));
        let entries = Entries { findings: Vec::new(), posts, orders };
        let visit = ImproverVisit { start: 5 * min, last: 5 * min, before: Some(1) };

        // Long after that visit: only what nobody saw is new, since then.
        let f = feed(entries.clone(), Some(visit), 40, None, 100 * min);
        assert_eq!((f.posts.len(), f.older, f.posts[0].id.as_str(), f.since), (40, 260, "299", Some(5 * min)));
        assert_eq!(f.new, ["299", "298", "297"]);
        assert_eq!(f.earlier.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["10"], "the other one is on the page");
        assert_eq!((f.orders[0].id.as_str(), f.orders.len(), f.more_orders), ("open", FEED_ORDERS, 11));
        // Within it: what was seen in it still counts as new.
        let f = feed(entries.clone(), Some(visit), 2, Some("10"), 20 * min);
        assert_eq!((f.posts.len(), f.older, f.new.len(), f.since, f.earlier.len()), (290, 10, 290, Some(1), 0));
        // Never looked, more asked for than there is, a post that is gone.
        let f = feed(entries, None, 1000, Some("nope"), 0);
        assert_eq!((f.posts.len(), f.older, f.since), (300, 0, None));
    }

    #[test]
    fn a_visit_is_the_same_for_half_an_hour() {
        let dir = temp();
        let mut s = Store::load(&dir);
        assert!(s.see(&[], 0).is_err(), "nothing here");
        s.set_home(serde_json::from_value(serde_json::json!({ "projectId": "p", "mode": "suggest", "agentIds": [] })).unwrap()).unwrap();
        s.put_post(bare("a", 1)).unwrap();
        s.put_post(bare("b", 2)).unwrap();
        assert_eq!(s.counts(), (2, 2));
        let ids = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
        assert!(s.see(&ids(&["a", "gone"]), 1000).unwrap());
        assert!(!s.see(&ids(&["a"]), 1000 + VISIT_GAP - 1).unwrap(), "seen before");
        assert_eq!(s.present().unwrap().visit, Some(ImproverVisit { start: 1000, last: 1000 + VISIT_GAP - 1, before: None }));
        s.see(&ids(&["b"]), 1000 + 3 * VISIT_GAP).unwrap();
        let visit = s.present().unwrap().visit.unwrap();
        assert_eq!((visit.start, visit.before), (1000 + 3 * VISIT_GAP, Some(1000 + VISIT_GAP - 1)));
        // Kept over a restart, and the earliest look counts when two hosts put theirs together.
        let mut s = Store::load(&dir);
        assert_eq!((s.counts(), s.posts["a"].seen_at), ((2, 0), Some(1000)));
        let theirs = ImproverPost { seen_at: Some(7), reaction: Some(Reaction::More), reacted_at: Some(8), ..bare("a", 1) };
        s.import(Entries { posts: vec![theirs, ImproverPost { seen_at: Some(9_999_999), ..bare("b", 2) }], ..Entries::default() }).unwrap();
        assert_eq!((s.posts["a"].seen_at, s.posts["a"].reaction, s.posts["b"].seen_at), (Some(7), Some(Reaction::More), Some(1000 + 3 * VISIT_GAP)));
        let _ = std::fs::remove_dir_all(dir);
    }

    fn temp() -> PathBuf {
        std::env::temp_dir().join(format!("coocoo-improver-{}", new_id()))
    }

    fn some(text: &str) -> Option<String> {
        Some(text.to_owned())
    }

    fn value(value: &str) -> MeasureInput {
        MeasureInput { value: some(value), source: some("coocoo_insights tools"), period: some("14 days") }
    }

    fn place() -> ImproverPlace {
        ImproverPlace { host_id: some("h"), host_name: some("Home"), project_id: None, project_name: None }
    }

    fn noticed(store: &mut Store, text: &str) -> String {
        store.add_finding(NewFinding { text: some(text), place: Some(place()), before: value("20 %") }, 1).unwrap().id
    }

    fn start(store: &mut Store, id: &str) -> ApiResult<Finding> {
        store.start_finding(id, some("a rule"), some("the coordinator"), Some(DAY), 2, |at| at.to_string())
    }

    fn post(title: &str) -> NewPost {
        NewPost { kind: Some(ImproverPostKind::Result), title: some(title), text: some("It helped."), ..NewPost::default() }
    }

    #[test]
    fn a_finding_needs_its_starting_value_and_a_result_the_value_afterwards() {
        let dir = temp();
        let mut store = Store::load(&dir);
        let err = store.add_finding(NewFinding { text: some("edit fails"), place: None, before: MeasureInput { value: some("20 %"), ..Default::default() } }, 1).unwrap_err();
        assert_eq!(err.code, "invalid_params");
        for missing in ["`before.source`", "`before.period`", "`host`"] {
            assert!(err.message.contains(missing), "{}", err.message);
        }
        assert!(!err.message.contains("`before.value`") && store.findings().is_empty(), "{}", err.message);

        let id = noticed(&mut store, "edit fails");
        assert!(store.running(&id).is_err());
        assert_eq!(store.close_finding(&id, Some(FindingResult::Helped), Some(value("2 %")), None, 2).unwrap_err().code, "conflict");
        let err = store.start_finding(&id, some("a rule"), some(" "), None, 2, |at| at.to_string()).unwrap_err();
        assert!(err.message.contains("`by`") && err.message.contains("`checkAt`") && !err.message.contains("`change`"), "{}", err.message);
        assert!(store.start_finding(&id, some("a rule"), some("me"), Some(2), 2, |at| at.to_string()).unwrap_err().message.contains("future"));
        start(&mut store, &id).unwrap();
        assert!(store.running(&id).is_ok());

        assert!(store.close_finding(&id, None, Some(value("2 %")), None, 3).unwrap_err().message.contains("`result`"));
        assert!(store.close_finding(&id, Some(FindingResult::DidNotHelp), None, None, 3).unwrap_err().message.contains("`after.value`"));
        let closed = store.close_finding(&id, Some(FindingResult::DidNotHelp), Some(value("18 %")), None, 3).unwrap();
        assert_eq!((closed.state, closed.closed_at), (FindingState::Closed, Some(3)));
        assert_eq!(store.close_finding(&id, Some(FindingResult::Helped), Some(value("1 %")), None, 4).unwrap_err().code, "conflict");
        // What did not help is taken back, with the value it had.
        let back = store.close_finding(&id, Some(FindingResult::TakenBack), None, some("reverted"), 4).unwrap();
        assert_eq!((back.result, back.after.unwrap().value.as_str()), (Some(FindingResult::TakenBack), "18 %"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn two_improvements_at_a_time_also_after_a_restart() {
        let dir = temp();
        let mut store = Store::load(&dir);
        let ids: Vec<String> = ["one", "two", "three"].iter().map(|t| noticed(&mut store, t)).collect();
        start(&mut store, &ids[0]).unwrap();
        start(&mut store, &ids[1]).unwrap();
        let mut store = Store::load(&dir);
        let err = start(&mut store, &ids[2]).unwrap_err();
        assert!(err.code == "conflict" && err.message.contains("“one”") && err.message.contains(&ids[1]), "{}", err.message);
        // A closed one makes room.
        assert!(store.close_finding(&ids[0], Some(FindingResult::Dropped), None, None, 3).is_err());
        store.close_finding(&ids[0], Some(FindingResult::Dropped), None, some("the update settled it"), 3).unwrap();
        start(&mut store, &ids[2]).unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn five_posts_a_day() {
        let dir = temp();
        let mut store = Store::load(&dir);
        let day = |at: i64| Some((at / DAY).to_string());
        let first = store.add_post(post("one"), 5, day).unwrap();
        for n in 2..=5 {
            store.add_post(NewPost { follows: Some(first.id.clone()), ..post(&n.to_string()) }, 5 + n, day).unwrap();
        }
        let mut store = Store::load(&dir);
        assert!(store.add_post(post("six"), 20, day).unwrap_err().message.contains("at most 5 posts a day"));
        store.add_post(post("six"), DAY + 1, day).unwrap();
        assert_eq!(store.posts()[0].title, "six");

        store.react(&first.id, Some(Reaction::Less), 30).unwrap();
        assert_eq!(Store::load(&dir).posts().last().unwrap().reaction, Some(Reaction::Less));
        assert_eq!(store.react(&first.id, None, 31).unwrap().reaction, None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn one_rule_is_in_force_and_only_as_the_user_decides() {
        let dir = temp();
        let mut store = Store::load(&dir);
        let day = |at: i64| Some(at.to_string());
        let rule = |kind, text: &str| NewPost { kind: Some(kind), rule: some(text), ..post("t") };
        assert_eq!(store.add_post(rule(ImproverPostKind::Finding, "Decide."), 1, day).unwrap_err().code, "invalid_params");
        assert!(store.add_post(rule(ImproverPostKind::Question, &"x".repeat(601)), 1, day).unwrap_err().message.contains("at most 600"));
        let one = store.add_post(rule(ImproverPostKind::Question, "Decide the order."), 1, day).unwrap().id;
        assert!(store.add_post(rule(ImproverPostKind::Question, "Another."), 2, day).unwrap_err().message.contains("one at a time"));
        assert_eq!((store.rule(), store.decide_rule(None, false, 2).unwrap_err().code), (None, "conflict".to_owned()));

        let state = |store: &Store, id: &str| store.posts[id].rule.as_ref().unwrap().state;
        store.decide_rule(Some(&one), true, 3).unwrap();
        let text = Store::load(&dir).rule().unwrap();
        assert!(text.contains("accepted by the user: Decide the order.\n") && text.contains("deletions") && Some(&text) == store.posts[&one].rule.as_ref().map(|r| &r.text), "{text}");
        // Another one takes its place.
        let two = store.add_post(rule(ImproverPostKind::Question, "Decide less."), 4, day).unwrap().id;
        assert_eq!(store.rule(), Some(text), "still the first");
        let changed = store.decide_rule(Some(&two), true, 5).unwrap();
        assert_eq!(changed.iter().map(|p| &p.id).collect::<Vec<_>>(), [&two, &one]);
        assert_eq!((state(&store, &one), store.rule().unwrap().contains("Decide less.")), (RuleState::Ended, true));
        // An older state from another host changes nothing, a later one does.
        let theirs = |at| ImproverPost { rule: Some(PostRule { text: "x".into(), state: RuleState::Ended, decided_at: Some(at) }), ..store.posts[&two].clone() };
        let (older, later) = (theirs(4), theirs(6));
        store.import(Entries { posts: vec![older], ..Entries::default() }).unwrap();
        assert!(store.rule().is_some());
        store.import(Entries { posts: vec![later], ..Entries::default() }).unwrap();
        assert_eq!(store.rule(), None);
        // Ended by hand, without naming it; a declined one can still be accepted.
        store.decide_rule(Some(&one), true, 7).unwrap();
        assert_eq!(store.decide_rule(None, false, 8).unwrap()[0].id, one);
        assert_eq!((state(&store, &one), store.rule()), (RuleState::Ended, None));
        let three = store.add_post(rule(ImproverPostKind::Question, "Third."), 9, day).unwrap().id;
        store.decide_rule(Some(&three), false, 10).unwrap();
        assert_eq!(state(&store, &three), RuleState::Declined);
        store.decide_rule(Some(&three), true, 11).unwrap();
        assert!(store.rule().unwrap().contains("Third."));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_post_is_short_and_refers_to_what_exists() {
        let dir = temp();
        let mut store = Store::load(&dir);
        let day = |_| Some(String::new());
        let err = store.add_post(NewPost::default(), 1, day).unwrap_err();
        assert!(["`kind`", "`title`", "`text`"].iter().all(|m| err.message.contains(m)), "{}", err.message);
        assert!(store.add_post(post(&"x".repeat(61)), 1, day).unwrap_err().message.contains("61 characters, at most 60"));
        assert!(store.add_post(NewPost { text: Some("x".repeat(241)), ..post("t") }, 1, day).is_err());
        for (follows, finding) in [(some("nope"), None), (None, some("nope"))] {
            assert_eq!(store.add_post(NewPost { follows, finding, ..post("t") }, 1, day).unwrap_err().code, "not_found");
        }
        let id = noticed(&mut store, "edit fails");
        assert_eq!(store.add_post(NewPost { finding: Some(id.clone()), ..post("t") }, 1, day).unwrap().finding, Some(id));
        let _ = std::fs::remove_dir_all(dir);
    }
}
