//! Reports back to an agent that handed out work, so it does not have to block in
//! `coocoo_wait`.
//!
//! An agent that manages others (a project's coordinator, a persona's assistant) and starts an
//! agent with `coocoo_spawn` or messages one with `coocoo_send` is owed a report
//! ([`Awaited`] in its `meta.json`). When that agent has answered, finished (idle) or failed
//! (error, also a crashed process), the report (id, title, outcome, full final answer) is queued at the owner ([`Report`], also in `meta.json`) and delivered as a message
//! like `coocoo_send`'s: an owner between turns starts a new turn with it, a busy one gets it
//! once its turn ends (several due reports go out as one message). An agent that opens a dialog
//! for the user is reported as waiting, once per dialog, with what it asks ([`crate::relay`]:
//! the owner may answer it or pass it on); a waiting report whose dialog closed before it went
//! out is dropped. Its final answer follows when it is done. A dialog the owner passed on to
//! the user reports how it ended.
//!
//! - An agent for which messages wait goes on with the next one as soon as it has answered: its
//!   turn does not end in between. So every message has a report of its own
//!   ([`Awaited::watch`]), and an answer belongs to the messages the agent read before it
//!   ([`State::working`]). It is reported when the turn ends, or when the agent reads the next
//!   message ([`State::answer_ended`]). Messages read during the same work share one answer. If
//!   the agent still has jobs of its own running then, that answer is an intermediate one.
//! - A message the agent never gets to read (dropped, taken back by the user) is reported as an
//!   error ([`Agents::report_undone`]).
//! - A coordinator that ends its turn while agents still work for it has not finished: its answer
//!   is reported as an intermediate one ([`Report::more`]), and so is every further one until
//!   nobody works for it any more.
//! - Coordinators may wait for each other in a circle, across hosts. Every intermediate report
//!   names the coordinators whose answers led to it ([`Trail`]), and one whose turn only brought
//!   its own news back passes nothing on: each piece of news goes round once. When it comes back
//!   and nobody in the circle waits for anyone outside it, nothing is left to wait for: the
//!   coordinator it came back to is owed nothing more ([`State::take_news`]), so its next answer
//!   is a final one, and so on around the circle.
//! - A notice (`coocoo_send` with `notice`) owes nothing.
//! - An intermediate answer is kept back from an order (a message with a report owed) it is not
//!   about ([`State::kept_back`]) and comes with the next report for that order ([`Held`]), so
//!   nothing is lost, also when it was about it after all. What an answer is about is what the
//!   agent read before it ([`About`]): the order itself, or reports of work handed out while it
//!   worked on that order ([`Awaited::orders`]). It is kept back only when it answers nothing but
//!   notices, or when an agent of this host that surely reports still works for the order.
//!   Otherwise, as when it is not known what the answer is about, it is reported.
//! - Agents on linked hosts report the same way through [`crate::mailbox`].
//! - Collecting the answer with `coocoo_wait` drops the report ([`Agents::report_collected`]).
//! - A message to an agent that is itself owed a report by the sender is the answer to that
//!   work and owes nothing back; reports themselves are no `coocoo_send` and owe nothing either,
//!   so nothing ping-pongs.
//! - Which reports and answers to them need nothing from the user is noted in the chat
//!   ([`State::judge_quiet`], `TimelineItem.quiet`): clients fold them. It changes nothing here.
//! - During a restart's drain nothing is reported or delivered: paused agents report when they
//!   finish after the restart; [`Agents::reports_after_restart`] settles what ended unseen.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use coocoo_proto::util::{new_id, now_ms};
use coocoo_proto::{AgentRole, AgentStatus, ItemKind, Quiet, UiRequest};
use omp_rpc::PromptStatus;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Agents;
use crate::state::{Agent, Life, State, Turn};

/// How a waiting report ends: what the owner may do about it.
const WAITING_NEXT: &str = "Answer it yourself with coocoo_request_answer when the project's rules, your task or the conversation make the answer clear; pass it on to the user with coocoo_request_relay when it is their decision (a secret or a permission always is). If you do neither, it waits for the user in the agent's own chat. Its final answer is reported once it is done.";

/// An agent the owner handed work to and is owed a report by.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Awaited {
    pub agent_id: String,
    /// When the work was handed out (Unix ms).
    pub since: i64,
    /// Handed out on the owner's daily round, when nobody watches.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    /// The agent's host, when it is a linked one ([`crate::mailbox`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// Id of the message, which goes with it on its way to the agent; on a linked host also of
    /// the watch there. `None`: from a Coocoo up to 0.25 on this host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch: Option<String>,
    /// The latest report that did not settle this: its `seq` on the linked host, or on this host
    /// when it was made (Unix ms).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub seen: i64,
    /// What the owner's turn was about when it handed this out ([`About::orders`]); `None`: not
    /// known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orders: Option<Vec<String>>,
    /// An agent of this host that is no coordinator: its report never depends on others.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worker: bool,
}

/// What a message is about that is neither the user's nor an agent's work or question.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Topic {
    /// An agent's `coocoo_send` with `notice`.
    Notice,
    /// Reports on work for these orders ([`Report::orders`]).
    Reports(Option<Vec<String>>),
}

/// What an agent has read since its latest answer.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct About {
    /// The messages with a report owed among it, and those that reports in it belong to
    /// ([`Awaited::watch`]). Any other message, as the user's, counts under an id of its own.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    orders: Vec<String>,
    /// Notices.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    notice: bool,
    /// Anything else.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    other: bool,
}

/// What an agent does and says about one message with reports, as long as all of it may be quiet
/// ([`State::judge_quiet`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Stretch {
    /// `seq` and `ts` of the message, once it is in the chat.
    pub from: Option<(u64, i64)>,
    reports: u32,
}

/// Whether a text may ask the user something: a question mark that ends a word. The wording only
/// ever keeps an answer open, it never folds one.
pub(crate) fn asks(text: &str) -> bool {
    text.char_indices().any(|(at, c)| match c {
        '?' => text[at + 1..].chars().next().is_none_or(|next| !next.is_alphanumeric()),
        '？' | '؟' => true,
        _ => false,
    })
}

/// An answer kept back from `orders`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Held {
    /// [`Report::at`] of the answer.
    at: i64,
    text: String,
    orders: Vec<String>,
}

pub(crate) fn is_zero<T: Default + PartialEq>(n: &T) -> bool {
    *n == T::default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Outcome {
    Finished,
    /// The turn was aborted (e.g. by the user).
    Aborted,
    Error,
    /// Blocked on a dialog for the user; the turn goes on.
    Waiting,
    /// A dialog the owner passed on to the user was closed ([`crate::relay`]).
    Closed,
}

/// The way of one piece of news (a result, a user's message, a question) through coordinators
/// that wait for each other.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Trail {
    /// The coordinators that passed it on, by agent id.
    via: Vec<String>,
    /// Whom they were waiting for when they did.
    waits: Vec<String>,
    /// One of them had further reports to work through.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    unread: bool,
}

/// A report due to the owner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Report {
    pub agent_id: String,
    pub title: String,
    pub outcome: Outcome,
    /// The final answer; for [`Outcome::Waiting`] what the dialog asks, for
    /// [`Outcome::Closed`] how it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    pub at: i64,
    /// The dialog a [`Outcome::Waiting`] or [`Outcome::Closed`] report is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// The agent's host, when it is a linked one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// Agents still work for the reporting coordinator, or jobs of its own run: its next answer
    /// is reported too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
    /// What an intermediate report passes on, never nothing. Empty from a Coocoo that does not
    /// say (0.25 and earlier): such a report is not passed on, as it may go round for ever.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trails: Vec<Trail>,
    /// The owner cannot act on what a [`Outcome::Waiting`] report asks: on a linked host only the
    /// Fleet Coordinator can, and only in coordinators' chats and where no coordinator is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub foreign: bool,
    /// [`Awaited::orders`] of what it answers; the owner's host notes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orders: Option<Vec<String>>,
}

/// Why the user's withdrawal of a waiting message ends what was owed for it.
pub(crate) const TAKEN_BACK: &str = "your message did not reach it: the user took it back before the agent read it";

/// An answer that is due.
pub(crate) struct Ended {
    pub report: Report,
    /// The messages it answers ([`Awaited::watch`]).
    pub read: Vec<String>,
    /// The turn is over: it also settles whatever else is owed and not on its way.
    pub last: bool,
    /// The messages it was kept back from.
    pub kept_back: Vec<String>,
}

impl State {
    /// The reports to deliver now: only between turns, without an open dialog.
    fn take_due_reports(&mut self) -> Vec<Report> {
        let between_turns = !self.busy() && self.requests.is_empty() && matches!(self.life, Life::Live | Life::Hibernated | Life::Crashed);
        if self.deleted || !between_turns {
            return Vec::new();
        }
        std::mem::take(&mut self.reports)
    }

    /// This agent (`id`) starts a turn with `reports`: note what news its answer will pass on.
    /// When its own news came back from a circle in which nobody works any more, `reports` are
    /// final and nothing is owed to it.
    fn take_news(&mut self, id: &str, reports: &mut [Report]) {
        if reports.iter().any(|r| !r.more) {
            self.news = None;
            return;
        }
        let mut news: Vec<Trail> = Vec::new();
        for trail in reports.iter_mut().flat_map(|r| std::mem::take(&mut r.trails)) {
            if !news.contains(&trail) {
                news.push(trail);
            }
        }
        let at = reports.iter().map(|r| r.at).max().unwrap_or_default();
        let at_rest = |t: &Trail| {
            let within = |id: &String| t.via.contains(id);
            // What was handed out since is not answered by these.
            let answered = self.awaiting.iter().all(|a| within(&a.agent_id) && a.since <= at);
            !t.unread && t.via.iter().any(|v| v == id) && t.waits.iter().all(within) && answered
        };
        if self.reports.is_empty() && news.iter().any(at_rest) {
            self.awaiting.clear();
            self.sync_awaiting();
            reports.iter_mut().for_each(|r| r.more = false);
            self.news = None;
        } else {
            self.news = Some(news);
        }
    }

    /// The trails of an intermediate answer: of the news behind its turn, all that did not pass
    /// through this agent before. `background`: jobs of its own still run.
    fn trails(&self, id: &str, background: bool) -> Vec<Trail> {
        let own = [Trail::default()];
        let news = self.news.as_deref().unwrap_or(&own);
        news.iter()
            .filter(|t| !t.via.iter().any(|v| v == id))
            .map(|t| {
                let mut trail = t.clone();
                trail.via.push(id.to_owned());
                for a in &self.awaiting {
                    if !trail.waits.contains(&a.agent_id) {
                        trail.waits.push(a.agent_id.clone());
                    }
                }
                trail.unread |= background || !self.reports.is_empty() || self.outbox.pending();
                trail
            })
            .collect()
    }

    /// The agent read a message ([`crate::state::PendingPrompt`]).
    pub(crate) fn has_read(&mut self, watch: Option<String>, goes_on: bool, topic: Option<Topic>, reports: u32) {
        let first = self.about.as_ref() == Some(&About::default());
        self.stretch = (first && reports > 0).then_some(Stretch { from: None, reports });
        self.working.extend(watch.clone());
        match (&mut self.about, topic) {
            (Some(about), Some(Topic::Notice)) => about.notice = true,
            (_, Some(Topic::Reports(None))) => self.about = None,
            (Some(about), Some(Topic::Reports(Some(orders)))) => {
                about.other = true;
                about.orders.extend(orders);
            }
            // The end of a restart: the turn goes on with what it was about.
            (Some(about), None) if !goes_on => {
                about.other = true;
                about.orders.push(watch.unwrap_or_else(new_id));
            }
            _ => {}
        }
    }

    /// The orders this turn is about; `None`: not known.
    pub(crate) fn orders(&self) -> Option<Vec<String>> {
        self.about.as_ref().filter(|a| a.notice || a.other).map(|a| a.orders.clone())
    }

    /// Whether an intermediate answer about `about` can wait for the next report for `order`: it
    /// is about something else, and that report comes.
    fn kept_back(&self, about: Option<&About>, order: &str) -> bool {
        let Some(about) = about else { return false };
        if !about.other {
            // Whoever sent a notice knows that no answer comes, and the agent was told.
            return about.notice;
        }
        let for_order = |orders: &Option<Vec<String>>| orders.as_ref().is_some_and(|o| o.iter().any(|o| o == order));
        !about.orders.iter().any(|o| o == order)
            && (self.awaiting.iter().any(|a| a.worker && for_order(&a.orders))
                || self.reports.iter().any(|r| r.is_answer() && !r.more && for_order(&r.orders)))
    }

    /// The agent gave its answer. It was quiet, needing nothing from the user, when it followed
    /// nothing but reports of finished work, nothing in between was for the user (whatever is
    /// takes [`State::stretch`] away: an error, a dialog, an entry of “Needs you”, a question),
    /// and for every message behind that work, the user's too, an agent is still at it: the
    /// answer to that message is yet to come.
    fn judge_quiet(&mut self, finished: bool) {
        let stretch = self.stretch.take().filter(|_| finished);
        let orders = self.about.as_ref().map_or(&[][..], |a| &a.orders);
        let has = |orders: &Option<Vec<String>>, order| orders.as_ref().is_some_and(|o| o.contains(order));
        let to_come = |order| self.awaiting.iter().any(|a| has(&a.orders, order)) || self.reports.iter().any(|r| has(&r.orders, order));
        self.quiet_answer = match stretch {
            Some(Stretch { from: Some((from, since)), reports }) if !orders.is_empty() && orders.iter().all(to_come) => Some(Quiet { from, since, reports }),
            _ => None,
        };
    }

    /// Take what was kept back from `watches`, without the answer of `at`, which goes out now.
    fn take_held(&mut self, watches: &[String], at: i64) -> Vec<String> {
        let mut texts = Vec::new();
        self.held.retain_mut(|held| {
            let before = held.orders.len();
            held.orders.retain(|o| !watches.contains(o));
            if held.orders.len() != before && held.at != at {
                texts.push(held.text.clone());
            }
            !held.orders.is_empty()
        });
        texts
    }

    /// The message `watch` is on its way to this agent, or read and not answered finally.
    fn tracks(&self, watch: &str) -> bool {
        self.outbox.holds(watch) || self.arriving.as_deref() == Some(watch) || self.working.iter().any(|w| w == watch)
    }

    /// The turn just ended (`stop`: how, since the last answer): what is due for it. `None` when
    /// the agent is not between turns or has nothing new to say ([`State::trails`]).
    pub(crate) fn turn_ended(&mut self, agent_id: &str, stop: Option<PromptStatus>) -> Option<Ended> {
        let outcome = self.outcome(stop);
        self.judge_quiet(outcome == Some(Outcome::Finished));
        let outcome = outcome?;
        self.answered = None;
        self.resuming = false;
        self.ended(self.report(agent_id, outcome, self.summary.error.clone(), false), true)
    }

    /// The agent is about to read the next message in a turn that goes on: the answer it gave
    /// before, if it had finished one and somebody waits for it. `background`: jobs of its own
    /// still run.
    pub(crate) fn answer_ended(&mut self, agent_id: &str, background: bool) -> Option<Ended> {
        let (status, error) = self.answered.take()?;
        let aborted = self.turn.as_mut().map(|turn| std::mem::replace(&mut turn.since_answer, PromptStatus::Completed)) == Some(PromptStatus::Aborted);
        let outcome = match status {
            PromptStatus::Error => Outcome::Error,
            PromptStatus::Aborted => Outcome::Aborted,
            PromptStatus::Completed if aborted => Outcome::Aborted,
            PromptStatus::Completed => Outcome::Finished,
        };
        self.judge_quiet(outcome == Outcome::Finished);
        let report = if self.working.is_empty() { None } else { self.report(agent_id, outcome, error, background) };
        let ended = self.ended(report, false);
        self.silent = true;
        ended
    }

    fn ended(&mut self, report: Option<Report>, last: bool) -> Option<Ended> {
        let about = self.about.replace(About::default());
        let report = report?;
        if !report.more {
            return Some(Ended { report, read: std::mem::take(&mut self.working), last, kept_back: Vec::new() });
        }
        let (kept_back, read): (Vec<String>, Vec<String>) = self.working.iter().cloned().partition(|w| self.kept_back(about.as_ref(), w));
        // Whoever is not in there any more was told otherwise.
        self.held.retain(|h| h.orders.iter().any(|o| self.working.contains(o)));
        if !kept_back.is_empty()
            && let Some(text) = self.last_output.clone().filter(|text| !self.silent && !text.trim().is_empty())
        {
            self.held.push(Held { at: report.at, text, orders: kept_back.clone() });
        }
        Some(Ended { report, read, last, kept_back })
    }

    /// How the turn ended; `None` when the agent is not between turns.
    fn outcome(&self, stop: Option<PromptStatus>) -> Option<Outcome> {
        match self.summary.status {
            AgentStatus::Error => Some(Outcome::Error),
            AgentStatus::Idle | AgentStatus::Hibernated if stop == Some(PromptStatus::Aborted) => Some(Outcome::Aborted),
            AgentStatus::Idle | AgentStatus::Hibernated => Some(Outcome::Finished),
            _ => None,
        }
    }

    /// The report of the answer the agent just gave; `None` when it has nothing new to say
    /// ([`State::trails`]).
    fn report(&self, agent_id: &str, outcome: Outcome, error: Option<String>, background: bool) -> Option<Report> {
        let waits = self.summary.role == Some(AgentRole::Coordinator) && (!self.awaiting.is_empty() || !self.reports.is_empty());
        let more = outcome == Outcome::Finished && (background || waits);
        let trails = if more { self.trails(agent_id, background) } else { Vec::new() };
        if more && trails.is_empty() {
            return None;
        }
        let mut text = self.last_output.clone().filter(|_| !self.silent);
        if self.summary.role == Some(AgentRole::Coordinator) && !self.relays.is_empty() {
            // What it passed on to the user, for a Fleet Coordinator to see.
            let open: Vec<Value> = self.relays.iter().map(|r| crate::relay::request_view(r, true)).collect();
            let text = text.get_or_insert_default();
            text.push_str("\n\nRequests of its agents that wait for the user in its chat:\n");
            text.push_str(&serde_json::to_string_pretty(&open).unwrap_or_default());
        }
        Some(Report {
            agent_id: agent_id.to_owned(),
            title: self.summary.title.clone(),
            outcome,
            text,
            error: error.filter(|_| outcome == Outcome::Error),
            quiet: false,
            at: now_ms(),
            request_id: None,
            host: None,
            more,
            trails,
            foreign: false,
            orders: None,
        })
    }

    /// The report of a turn that ended while nobody noticed (the daemon was down), about work
    /// handed out or last reported at `since` as the message `watch`. `None` for an agent a restart
    /// paused: it goes on; and for a message it has not read: it gets it now.
    pub(crate) fn unseen_report(&self, agent_id: &str, watch: Option<&str>, since: i64) -> Option<Report> {
        let ended = self.summary.status == AgentStatus::Error || self.summary.last_activity_at >= since;
        if self.restart.is_some() || !ended || watch.is_some_and(|w| self.outbox.holds(w)) {
            return None;
        }
        self.report(agent_id, self.outcome(None)?, self.summary.error.clone(), false)
    }
}

impl Report {
    fn new(agent: &Agent, outcome: Outcome) -> Self {
        Self {
            agent_id: agent.id.clone(),
            title: agent.summary().title,
            outcome,
            text: None,
            error: None,
            quiet: false,
            at: now_ms(),
            request_id: None,
            host: None,
            more: false,
            trails: Vec::new(),
            foreign: false,
            orders: None,
        }
    }

    /// It is an answer, not about a dialog.
    fn is_answer(&self) -> bool {
        !matches!(self.outcome, Outcome::Waiting | Outcome::Closed)
    }
}

/// `report` for an owner whose messages `watches` are: an answer brings along what was kept back
/// from them.
pub(crate) fn with_held(agent: &Agent, report: &Report, watches: &[String]) -> Report {
    let mut report = report.clone();
    if !report.is_answer() {
        return report;
    }
    let held = agent.state.lock().take_held(watches, report.at);
    if !held.is_empty() {
        let text = report.text.get_or_insert_default();
        text.push_str("\n\n[Meanwhile it also gave these answers, to others as far as Coocoo knows:]\n\n");
        text.push_str(&held.join("\n\n---\n\n"));
    }
    report
}

/// What several hand-outs or reports are about together; `None` when that is not known of one.
fn together<'a>(orders: impl IntoIterator<Item = &'a Option<Vec<String>>>) -> Option<Vec<String>> {
    let mut all: Vec<String> = Vec::new();
    for order in orders.into_iter().map(Option::as_ref).collect::<Option<Vec<_>>>()?.into_iter().flatten() {
        if !all.contains(order) {
            all.push(order.clone());
        }
    }
    Some(all)
}

/// An agent's title inside a header or another text for an agent: brackets and line breaks would
/// let it end the header or line.
pub(crate) fn title(text: &str) -> String {
    text.replace(|c: char| c.is_control() || matches!(c, '[' | ']' | '\u{2028}' | '\u{2029}'), " ")
}

/// `text` as a quotation, so nothing in it passes for a message or a header of Coocoo's.
fn quoted(text: &str) -> String {
    text.trim().lines().map(|line| if line.is_empty() { ">".to_owned() } else { format!("> {line}") }).collect::<Vec<_>>().join("\n")
}

/// The message that brings `reports` to their owner; `host` is this host's id. `quote`: what the
/// agents wrote is quoted line by line (for the Fleet Coordinator and the Improver, whose word counts elsewhere).
pub(crate) fn report_message(reports: &[Report], host: &str, quote: bool) -> String {
    let theirs = |text: &str| if quote { quoted(text) } else { text.trim().to_owned() };
    let parts: Vec<String> = reports
        .iter()
        .map(|r| {
            let what = match r.outcome {
                Outcome::Finished if r.more => "ended a turn; agents still work for it or its own jobs still run, so its next answer is reported too",
                Outcome::Finished => "finished its turn",
                Outcome::Aborted => "stopped: its turn was aborted",
                Outcome::Error => "ended with an error",
                Outcome::Waiting => "is waiting for the user",
                Outcome::Closed => "the request you passed on to the user is closed",
            };
            let mut text = format!("[Report from agent “{}” (agentId {}, host {}) via Coocoo: {what}]", title(&r.title), r.agent_id, r.host.as_deref().unwrap_or(host));
            if let Some(error) = &r.error {
                text.push_str(&format!("\n\nError: {}", theirs(error)));
            }
            match (r.outcome, &r.text) {
                (Outcome::Waiting, Some(request)) if r.request_id.is_some() && r.foreign => text.push_str(&format!(
                    "\n\n{}\n\nOnly the user answers this, in that agent's own chat (you cannot answer it or pass it on from here): tell them. Its final answer is reported once it is done.",
                    theirs(request)
                )),
                (Outcome::Waiting, Some(request)) if r.request_id.is_some() => text.push_str(&format!("\n\n{}\n\n{WAITING_NEXT}", theirs(request))),
                (Outcome::Closed, Some(how)) => text.push_str(&format!("\n\n{}", theirs(how))),
                (Outcome::Waiting, question) => {
                    if let Some(question) = question {
                        text.push_str(&format!("\n\nIt asks: {question}"));
                    }
                    text.push_str("\n\nThe user answers in its chat; its final answer is reported once it is done.");
                }
                (_, Some(answer)) if !answer.trim().is_empty() => text.push_str(&format!("\n\n{}", theirs(answer))),
                (Outcome::Finished | Outcome::Aborted, _) => text.push_str("\n\n(It gave no answer text.)"),
                _ => {}
            }
            if r.quiet {
                text.push_str("\n\n(You handed this out on your daily round: nobody is watching.)");
            }
            text
        })
        .collect();
    parts.join("\n\n")
}

/// What a waiting report says about `request`: the agent's text leading up to it (`lead`) and
/// the request itself.
fn waiting_text(lead: Option<&str>, request: &UiRequest, manager: bool) -> String {
    let mut text = String::new();
    if let Some(lead) = lead {
        text.push_str("Its last text before asking:\n");
        text.push_str(lead);
        text.push_str("\n\n");
    }
    text.push_str("The request:\n");
    text.push_str(&serde_json::to_string_pretty(&crate::relay::request_view(request, manager)).unwrap_or_default());
    text
}

impl Agents {
    /// `owner` hands work to `target` (both on this host) in the message `watch`: it is owed a
    /// report when `target` has answered. Returns `false` when nothing is owed: `target` is
    /// unknown, is `owner`, or is itself owed a report by `owner` (the message answers its work).
    pub(crate) fn await_report(&self, owner: &str, target: &str, watch: Option<&str>) -> bool {
        if !self.would_await(owner, target) {
            return false;
        }
        let Ok(owner_agent) = self.get(owner) else { return false };
        let quiet = self.on_round(owner);
        let worker = self.summary(target).is_some_and(|s| s.role != Some(AgentRole::Coordinator));
        {
            let mut st = owner_agent.state.lock();
            let orders = st.orders();
            st.awaiting.push(Awaited { agent_id: target.to_owned(), since: now_ms(), quiet, host: None, watch: watch.map(str::to_owned), seen: 0, orders, worker });
            st.sync_awaiting();
        }
        self.changed(&owner_agent);
        true
    }

    /// Whether handing work from `owner` to `target` owes `owner` a report
    /// ([`Agents::await_report`]).
    fn would_await(&self, owner: &str, target: &str) -> bool {
        owner != target
            && self.get(owner).is_ok()
            && self.get(target).is_ok_and(|t| !t.state.lock().awaiting.iter().any(|a| a.agent_id == owner))
    }

    /// The message `watch` to `target` did not go out.
    pub(crate) fn unawait(&self, target: &str, watch: &str) {
        for owner in self.owners_of(target) {
            let gone = {
                let mut st = owner.state.lock();
                let before = st.awaiting.len();
                st.awaiting.retain(|a| a.host.is_some() || a.watch.as_deref() != Some(watch));
                st.sync_awaiting();
                st.awaiting.len() != before
            };
            if gone {
                self.changed(&owner);
            }
        }
    }

    /// `owner` is owed a report by `target`.
    pub(crate) fn awaits(&self, owner: &str, target: &str) -> bool {
        self.get(owner).is_ok_and(|o| o.state.lock().awaiting.iter().any(|a| a.agent_id == target))
    }

    /// `target` has answered everything `owner` gave it, and `owner` has not got all of it yet.
    pub(crate) fn all_answered(&self, owner: &str, target: &str) -> bool {
        self.get(owner).is_ok_and(|o| {
            let st = o.state.lock();
            st.reports.iter().any(|r| r.agent_id == target && r.is_answer()) && !st.awaiting.iter().any(|a| a.agent_id == target)
        })
    }

    /// `owner` collects `target`'s answers with `coocoo_wait`: those it has not got yet, oldest
    /// first. No report of them any more.
    pub(crate) fn report_collected(&self, owner: &str, target: &str) -> Vec<Report> {
        let Ok(agent) = self.get(owner) else { return Vec::new() };
        let (mut answers, watches, changed) = {
            let mut st = agent.state.lock();
            let (collected, waiting): (Vec<Awaited>, Vec<Awaited>) = std::mem::take(&mut st.awaiting).into_iter().partition(|a| a.agent_id == target);
            st.awaiting = waiting;
            st.sync_awaiting();
            let (answers, others): (Vec<Report>, Vec<Report>) = std::mem::take(&mut st.reports).into_iter().partition(|r| r.agent_id == target);
            st.reports = others;
            let changed = !collected.is_empty() || !answers.is_empty();
            if changed {
                // The turn is about these now, too.
                let orders = together(collected.iter().map(|a| &a.orders).chain(answers.iter().map(|r| &r.orders)));
                st.has_read(None, true, Some(Topic::Reports(orders)), 0);
            }
            (answers, collected.into_iter().filter_map(|a| a.watch).collect::<Vec<_>>(), changed)
        };
        if changed {
            self.changed(&agent);
        }
        answers.retain(Report::is_answer);
        if let Ok(target) = self.get(target) {
            // What was kept back for the next report, which there is none of now.
            let held = target.state.lock().take_held(&watches, 0);
            answers.splice(0..0, held.into_iter().map(|text| Report { text: Some(text), ..Report::new(&target, Outcome::Finished) }));
        }
        answers
    }

    /// `target` was archived or deleted: nobody waits for it any more.
    pub(crate) fn reports_target_gone(&self, target: &str) {
        self.mail_target_gone(target);
        for owner in self.owners_of(target) {
            {
                let mut st = owner.state.lock();
                st.awaiting.retain(|a| a.agent_id != target);
                // No report brings along what was kept back because of it.
                st.about = None;
                st.sync_awaiting();
            }
            self.changed(&owner);
        }
    }

    /// Somebody is owed a report by `target`, here or on a linked host.
    pub(crate) fn owed(&self, target: &str) -> bool {
        !self.owners_of(target).is_empty() || !self.watches_of(target).is_empty()
    }

    /// Agents owed a report by `target`.
    fn owners_of(&self, target: &str) -> Vec<Arc<Agent>> {
        self.agents.read().values().filter(|a| a.state.lock().awaiting.iter().any(|w| w.agent_id == target)).cloned().collect()
    }

    /// `agent` finished its work (crash, failed start; `stop`: how its prompts ended, if it had
    /// any): report it to whoever is owed that, and deliver what is due to `agent` itself now
    /// that it is between turns.
    pub(crate) fn report_turn_end(&self, agent: &Arc<Agent>, stop: Option<PromptStatus>) {
        if self.draining.load(Ordering::Acquire) {
            return;
        }
        let ended = agent.state.lock().turn_ended(&agent.id, stop);
        self.report_turn_over(agent, ended);
    }

    /// `turn` of `agent` ended if it `finished`: what is due for it, taken from its state `st`
    /// before another turn can begin.
    pub(crate) fn turn_over(&self, agent: &Agent, st: &mut State, finished: bool, turn: Option<&Turn>) -> Option<Ended> {
        if !finished || self.draining.load(Ordering::Acquire) {
            // The turn a restart paused goes on afterwards.
            return None;
        }
        st.turn_ended(&agent.id, turn.map(|turn| turn.since_answer))
    }

    /// The second half of [`Agents::report_turn_end`].
    pub(crate) fn report_turn_over(&self, agent: &Arc<Agent>, ended: Option<Ended>) {
        if let Some(ended) = ended {
            self.hand_in(agent, &ended);
        }
        if self.draining.load(Ordering::Acquire) {
            return;
        }
        self.relay_turn_ended(agent);
        self.deliver_reports(agent);
    }

    /// Note at `agent`'s latest answer that it was `quiet`.
    pub(crate) fn note_quiet(&self, agent: &Agent, quiet: Option<Quiet>) {
        let Some(quiet) = quiet else { return };
        let item = {
            let mut timeline = agent.timeline.lock();
            // Without an answer in the chat there is nothing to note it at.
            let Some(mut item) = timeline.last(ItemKind::Assistant).filter(|i| i.seq > quiet.from).cloned() else { return };
            item.quiet = Some(quiet);
            if let Err(err) = timeline.upsert(&item) {
                tracing::warn!(agent = %agent.id, %err, "timeline write failed");
            }
            item
        };
        self.emit_item(&agent.id, item);
    }

    /// Queue an answer of `agent` at whoever it is owed to (blocking unless it is the last one).
    pub(crate) fn hand_in(&self, agent: &Arc<Agent>, ended: &Ended) {
        let Ended { report, read, last, kept_back } = ended;
        // Messages accepted since the answer are not answered by it. Asked after the owner's
        // record of a message was found: by then the message is known here.
        let concerned = |watch: Option<&str>| match watch {
            Some(watch) => read.iter().any(|r| r == watch) || (*last && !agent.state.lock().tracks(watch)),
            None => *last,
        };
        for watches in self.watches_by_owner(&agent.id) {
            let mut told = watches.clone();
            told.retain(|w| concerned(Some(w)));
            if !told.is_empty() {
                self.mail_report(&agent.id, &with_held(agent, report, &watches), &told);
            }
        }
        self.mail_kept_back(kept_back);
        for owner in self.owners_of(&agent.id) {
            let mine: Vec<Option<String>> =
                owner.state.lock().awaiting.iter().filter(|a| a.agent_id == agent.id && a.host.is_none()).map(|a| a.watch.clone()).collect();
            let mut settled = mine.clone();
            settled.retain(|w| concerned(w.as_deref()));
            let report = if settled.is_empty() { report.clone() } else { with_held(agent, report, &mine.into_iter().flatten().collect::<Vec<_>>()) };
            let open = {
                let mut st = owner.state.lock();
                let (mut owed, mut quiet, mut unseen) = (false, true, false);
                for a in st.awaiting.iter_mut().filter(|a| a.agent_id == agent.id && a.host.is_none()) {
                    if settled.contains(&a.watch) {
                        (owed, quiet) = (true, quiet && a.quiet);
                        a.seen = now_ms();
                    } else if a.watch.as_ref().is_some_and(|w| kept_back.contains(w)) {
                        // A restart does not take it for an unseen answer.
                        (a.seen, unseen) = (now_ms(), true);
                    }
                }
                if !owed {
                    // Collected meanwhile, or not about its messages.
                    drop(st);
                    if unseen {
                        self.changed(&owner);
                    }
                    continue;
                }
                let orders = together(st.awaiting.iter().filter(|a| a.agent_id == agent.id && settled.contains(&a.watch)).map(|a| &a.orders));
                if !report.more {
                    st.awaiting.retain(|a| a.agent_id != agent.id || !settled.contains(&a.watch));
                }
                st.sync_awaiting();
                st.reports.push(Report { quiet, orders, ..report });
                st.awaiting.iter().any(|a| a.agent_id == agent.id)
            };
            if !last {
                // After a crash nothing else would tell: the agent is in another turn by now.
                crate::write_meta(&owner);
            }
            if !open {
                self.improver_handed_back(&owner.id, &agent.id);
            }
            self.changed(&owner);
            self.deliver_reports(&owner);
        }
    }

    /// Nothing will come of the message `watch` to `agent`: tell whoever sent it `why` (blocking).
    pub(crate) fn report_undone(&self, agent: &Arc<Agent>, watch: Option<String>, why: String) {
        let Some(watch) = watch else { return };
        let report = Report { error: Some(why), ..Report::new(agent, Outcome::Error) };
        self.hand_in(agent, &Ended { report, read: vec![watch], last: false, kept_back: Vec::new() });
    }

    /// `agent` opened `request` for the user: tell its owners, with what it asks.
    pub(crate) fn report_waiting(&self, agent: &Arc<Agent>, request: &UiRequest) {
        if self.draining.load(Ordering::Acquire) {
            return;
        }
        let owners = self.owners_of(&agent.id);
        let watches = self.watches_of(&agent.id);
        if owners.is_empty() && watches.is_empty() {
            return;
        }
        let lead = crate::relay::lead_text(agent);
        let report = Report {
            text: Some(waiting_text(lead.as_deref(), request, true)),
            request_id: Some(request.id.clone()),
            ..Report::new(agent, Outcome::Waiting)
        };
        if !watches.is_empty() {
            let foreign = !self.fleet_may_act(&agent.summary());
            self.mail_report(&agent.id, &Report { text: Some(waiting_text(lead.as_deref(), request, !foreign)), foreign, ..report.clone() }, &watches);
        }
        let asking = agent.summary();
        for owner in owners {
            let foreign = !self.may_act_for(&owner.summary(), &asking);
            let report = if foreign { Report { text: Some(waiting_text(lead.as_deref(), request, false)), foreign, ..report.clone() } } else { report.clone() };
            let told = {
                let mut st = owner.state.lock();
                let quiet = st.awaiting.iter().find(|a| a.agent_id == agent.id).map(|a| a.quiet);
                let known = st.reports.iter().any(|r| r.agent_id == agent.id && r.request_id.as_deref() == Some(request.id.as_str()));
                match quiet {
                    Some(quiet) if !known => {
                        let orders = together(st.awaiting.iter().filter(|a| a.agent_id == agent.id).map(|a| &a.orders));
                        st.reports.push(Report { quiet, orders, ..report });
                        true
                    }
                    _ => false,
                }
            };
            if told {
                self.changed(&owner);
                self.deliver_reports(&owner);
            }
        }
    }

    /// Whether `owner` may answer or pass on what `asking` asks, which works for it.
    fn may_act_for(&self, owner: &coocoo_proto::AgentSummary, asking: &coocoo_proto::AgentSummary) -> bool {
        // A persona's assistant: whoever it started.
        owner.role != Some(AgentRole::Coordinator)
            || owner.project_id == asking.project_id
            || (self.is_fleet_coordinator(&owner.id) && self.fleet_may_act(asking))
            || self.improver_started(&owner.id, asking)
    }

    /// Take the reports due to `owner` now and the message that carries them. A waiting report
    /// whose dialog closed meanwhile is dropped.
    pub(crate) fn due_reports(&self, owner: &Arc<Agent>) -> Option<(Vec<Report>, String)> {
        if self.draining.load(Ordering::Acquire) {
            return None;
        }
        let taken = owner.state.lock().take_due_reports();
        if taken.is_empty() {
            return None;
        }
        let mut reports: Vec<Report> = taken
            .into_iter()
            .filter(|r| match (r.outcome, &r.request_id) {
                // Dropped by `remote_request_resolved` when it closes.
                (Outcome::Waiting, _) if r.host.is_some() => true,
                (Outcome::Waiting, Some(id)) => self.get(&r.agent_id).is_ok_and(|a| a.state.lock().dialogs().any(|q| q.id == *id)),
                (Outcome::Waiting, None) => self.summary(&r.agent_id).is_some_and(|s| s.status == AgentStatus::Waiting),
                _ => true,
            })
            .collect();
        if !reports.is_empty() {
            let mut st = owner.state.lock();
            if st.busy() {
                // A turn started meanwhile: they go out when it ends.
                st.reports.splice(0..0, reports);
                return None;
            }
            st.take_news(&owner.id, &mut reports);
        }
        self.changed(owner);
        if reports.is_empty() {
            return None;
        }
        let message = report_message(&reports, self.host_id(), self.is_fleet_coordinator(&owner.id) || self.is_improver(&owner.id));
        Some((reports, message))
    }

    /// Send `owner` its due reports when it is between turns (it starts a turn with them).
    /// Undelivered ones go back and wait for its next turn end or the next start.
    pub(crate) fn deliver_reports(&self, owner: &Arc<Agent>) {
        let Some((reports, message)) = self.due_reports(owner) else { return };
        let Some(me) = self.me.upgrade() else { return };
        let owner = owner.clone();
        let topic = Topic::Reports(together(reports.iter().map(|r| &r.orders)));
        let finished = if reports.iter().all(|r| r.outcome == Outcome::Finished) { reports.len() as u32 } else { 0 };
        self.handle().spawn(async move {
            if let Err(err) = me.prompt_report(&owner.id, message, topic, finished).await {
                tracing::warn!(agent = %owner.id, %err, "cannot deliver reports");
                {
                    let mut st = owner.state.lock();
                    if st.deleted || st.life == Life::Stopped {
                        return;
                    }
                    st.reports.splice(0..0, reports);
                }
                me.changed(&owner);
            }
        });
    }

    /// After a start, before [`Agents::resume_after_restart`] takes the restart marks: settle
    /// what is owed ([`Agents::settle_reports`]) and deliver what is due to agents that are not
    /// going to be resumed (those deliver at the end of their resumed turn).
    pub(crate) fn reports_after_restart(&self) {
        self.settle_watches();
        for owner in self.settle_reports() {
            if owner.state.lock().restart.is_none() {
                self.deliver_reports(&owner);
            }
        }
    }

    /// Turn what is owed by agents that ended unseen (the daemon died before it noted their turn
    /// end, or cut their turn off) into reports; drop what is owed by agents that are gone or
    /// archived. Agents a restart paused report once they finish. Returns the agents with
    /// reports due.
    fn settle_reports(&self) -> Vec<Arc<Agent>> {
        let all: Vec<Arc<Agent>> = self.agents.read().values().cloned().collect();
        let mut due = Vec::new();
        for owner in &all {
            let awaiting = owner.state.lock().awaiting.clone();
            let mut settled: Vec<(&Awaited, Option<Report>)> = Vec::new();
            // Those of agents on linked hosts are settled there.
            for entry in awaiting.iter().filter(|a| a.host.is_none()) {
                let Ok(target) = self.get(&entry.agent_id) else {
                    settled.push((entry, None));
                    continue;
                };
                let st = target.state.lock();
                if st.life == Life::Stopped {
                    settled.push((entry, None));
                } else if let Some(report) = st.unseen_report(&target.id, entry.watch.as_deref(), entry.since.max(entry.seen + 1)) {
                    settled.push((entry, Some(Report { quiet: entry.quiet, ..report })));
                }
            }
            for i in 0..settled.len() {
                let id = &settled[i].0.agent_id;
                if settled[..i].iter().any(|(e, _)| e.agent_id == *id) {
                    continue;
                }
                let mine: Vec<&Awaited> = settled.iter().filter(|(e, report)| e.agent_id == *id && report.is_some()).map(|(e, _)| *e).collect();
                let (Some(report), Ok(target)) = (&settled[i].1, self.get(id)) else { continue };
                let watches: Vec<String> = mine.iter().filter_map(|a| a.watch.clone()).collect();
                let orders = together(mine.iter().map(|a| &a.orders));
                settled[i].1 = Some(Report { orders, ..with_held(&target, report, &watches) });
            }
            let has_reports = {
                let mut st = owner.state.lock();
                let mut told: Vec<&str> = Vec::new();
                for (entry, report) in &settled {
                    let same = |a: &Awaited| a.agent_id == entry.agent_id && a.watch == entry.watch;
                    if report.as_ref().is_some_and(|r| r.more) {
                        st.awaiting.iter_mut().filter(|a| same(a)).for_each(|a| a.seen = now_ms());
                    } else {
                        st.awaiting.retain(|a| !same(a));
                    }
                    // One answer for all its messages.
                    if !told.contains(&entry.agent_id.as_str()) {
                        st.reports.extend(report.clone());
                        told.push(&entry.agent_id);
                    }
                }
                st.sync_awaiting();
                !st.reports.is_empty()
            };
            if !settled.is_empty() {
                self.changed(owner);
            }
            if has_reports {
                due.push(owner.clone());
            }
        }
        due
    }
}

#[cfg(test)]
mod circles;

#[cfg(test)]
mod tests {
    use coocoo_proto::{AgentSummary, Emitter, Paths};

    use super::*;
    use crate::AgentsConfig;
    use crate::state::RestartMark;

    fn fleet(root: &std::path::Path) -> Arc<Agents> {
        Agents::new(Emitter::new("h", 16), &Paths::under(root.to_path_buf()), AgentsConfig::default())
    }

    fn add(agents: &Agents, id: &str, life: Life, edit: impl FnOnce(&mut State)) -> Arc<Agent> {
        let mut summary: AgentSummary = crate::state::tests::summary(AgentStatus::Idle);
        (summary.id, summary.title, summary.project_id) = (id.into(), format!("Agent {id}"), Some("p".into()));
        let mut state = State::new(summary, life);
        edit(&mut state);
        state.sync();
        let agent = Arc::new(Agent::new(agents.root.join(id), state));
        agents.agents.write().insert(id.into(), agent.clone());
        agent
    }

    /// A live agent in a turn.
    fn busy(st: &mut State) {
        st.outstanding = 1;
    }

    fn finish(agent: &Agent, answer: &str) {
        let mut st = agent.state.lock();
        st.outstanding = 0;
        (st.last_output, st.silent) = (Some(answer.to_owned()), false);
        st.summary.last_activity_at = now_ms();
        st.sync();
    }

    fn temp() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("coocoo-report-{}", new_id()))
    }

    #[tokio::test]
    async fn a_finished_turn_is_reported_once_the_owner_is_between_turns() {
        let root = temp();
        let agents = fleet(&root);
        let c = add(&agents, "c", Life::Live, busy);
        let w = add(&agents, "w", Life::Live, busy);
        let v = add(&agents, "v", Life::Live, busy);
        assert!(agents.await_report("c", "w", None));
        assert!(agents.await_report("c", "v", None));
        finish(&w, "Implemented and committed.");
        agents.report_turn_end(&w, Some(PromptStatus::Completed));
        // The coordinator is in a turn: the report waits for its end.
        assert!(agents.due_reports(&c).is_none());
        assert_eq!(c.state.lock().reports.len(), 1);
        assert_eq!(c.state.lock().awaiting.len(), 1, "v still owes its report");
        finish(&v, "Released.");
        agents.report_turn_end(&v, Some(PromptStatus::Completed));
        c.state.lock().outstanding = 0;
        let (reports, message) = agents.due_reports(&c).unwrap();
        assert_eq!(reports.len(), 2, "both report, independently of each other");
        assert!(message.starts_with("[Report from agent “Agent w” (agentId w, host h) via Coocoo: finished its turn]\n\nImplemented and committed."));
        assert!(message.contains("(agentId v, host h) via Coocoo: finished its turn]\n\nReleased."));
        // Delivered once.
        assert!(agents.due_reports(&c).is_none());
        // A later turn of w reports nothing: the work was reported.
        agents.report_turn_end(&w, Some(PromptStatus::Completed));
        assert!(c.state.lock().reports.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    /// `awaiting` of the next `agent.updated` event of `owner` on `events`.
    async fn awaiting_event(events: &mut tokio::sync::broadcast::Receiver<Arc<coocoo_proto::bus::BusEvent>>, owner: &str) -> Vec<String> {
        let wait = async {
            loop {
                let event = events.recv().await.unwrap();
                if event.name != coocoo_proto::events::AGENT_UPDATED {
                    continue;
                }
                let envelope: serde_json::Value = serde_json::from_str(&event.json).unwrap();
                let summary: AgentSummary = serde_json::from_value(envelope["data"].clone()).unwrap();
                if summary.id == owner {
                    return summary.awaiting;
                }
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), wait).await.expect("an agent.updated event of the owner")
    }

    #[tokio::test]
    async fn the_summary_lists_who_works_for_the_owner_and_updates_follow_it() {
        let root = temp();
        let agents = fleet(&root);
        let mut events = agents.emitter.subscribe();
        let c = add(&agents, "c", Life::Live, |_| {});
        let w = add(&agents, "w", Life::Live, busy);
        for id in ["v", "u"] {
            add(&agents, id, Life::Live, busy);
        }
        assert!(c.summary().awaiting.is_empty());
        for target in ["w", "v", "u"] {
            agents.await_report("c", target, None);
        }
        assert_eq!(c.summary().awaiting, ["w", "v", "u"], "in hand-out order");
        assert_eq!(awaiting_event(&mut events, "c").await, ["w", "v", "u"]);
        // A report settles its agent.
        finish(&w, "done");
        agents.report_turn_end(&w, Some(PromptStatus::Completed));
        assert_eq!(c.summary().awaiting, ["v", "u"]);
        // So does coocoo_wait taking the answer, and the agent being archived or deleted.
        agents.report_collected("c", "v");
        assert_eq!(c.summary().awaiting, ["u"]);
        agents.reports_target_gone("u");
        assert!(c.summary().awaiting.is_empty());
        // Reported to the clients once the coalesced update goes out (reporting w starts the
        // owner's turn here, which fails without a process: the update is what counts).
        assert!(awaiting_event(&mut events, "c").await.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn an_error_is_reported_with_its_message() {
        let root = temp();
        let agents = fleet(&root);
        let c = add(&agents, "c", Life::Live, busy);
        let w = add(&agents, "w", Life::Live, busy);
        assert!(agents.await_report("c", "w", None));
        {
            let mut st = w.state.lock();
            st.take_process(Life::Crashed);
            st.summary.error = Some("omp exited unexpectedly".into());
            st.sync();
        }
        agents.report_turn_end(&w, None);
        c.state.lock().outstanding = 0;
        let (reports, message) = agents.due_reports(&c).unwrap();
        assert_eq!(reports[0].outcome, Outcome::Error);
        assert!(message.contains("via Coocoo: ended with an error]\n\nError: omp exited unexpectedly"), "{message}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn collecting_the_answer_with_coocoo_wait_drops_the_report() {
        let root = temp();
        let agents = fleet(&root);
        let c = add(&agents, "c", Life::Live, busy);
        let w = add(&agents, "w", Life::Live, busy);
        // The agent finished while the coordinator worked on, then it waited for it anyway.
        agents.await_report("c", "w", None);
        finish(&w, "done");
        agents.report_turn_end(&w, Some(PromptStatus::Completed));
        agents.report_collected("c", "w");
        assert!(c.state.lock().reports.is_empty());
        // It waited before the agent finished.
        w.state.lock().outstanding = 1;
        agents.await_report("c", "w", None);
        agents.report_collected("c", "w");
        finish(&w, "done again");
        agents.report_turn_end(&w, Some(PromptStatus::Completed));
        c.state.lock().outstanding = 0;
        assert!(agents.due_reports(&c).is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    /// The agent `w` reads the message `watch` (after `answer`, if it had finished one).
    fn reads(agents: &Agents, w: &Arc<Agent>, watch: &str, answer: Option<&str>, background: bool) {
        let ended = {
            let mut st = w.state.lock();
            if let Some(answer) = answer {
                (st.last_output, st.silent) = (Some(answer.to_owned()), false);
                st.answered = Some((PromptStatus::Completed, None));
            }
            let ended = st.answer_ended("w", background);
            st.working.push(watch.to_owned());
            ended
        };
        if let Some(ended) = ended {
            agents.hand_in(w, &ended);
        }
    }

    fn texts(owner: &Agent) -> Vec<String> {
        owner.state.lock().reports.iter().map(|r| r.text.clone().unwrap_or_default()).collect()
    }

    #[tokio::test]
    async fn an_answer_goes_to_the_messages_read_before_it() {
        let root = temp();
        let agents = fleet(&root);
        let (c, d) = (add(&agents, "c", Life::Live, busy), add(&agents, "d", Life::Live, busy));
        let w = add(&agents, "w", Life::Live, busy);
        for (owner, watch) in [("c", "1"), ("d", "2"), ("c", "3"), ("c", "4")] {
            assert!(agents.await_report(owner, "w", Some(watch)));
        }
        assert_eq!(c.summary().awaiting, ["w"], "named once");
        reads(&agents, &w, "1", None, false);
        // Read in the middle of the work: one answer for both.
        reads(&agents, &w, "2", None, false);
        assert!(texts(&c).is_empty() && texts(&d).is_empty());
        reads(&agents, &w, "3", Some("one and two"), false);
        assert_eq!((texts(&c), texts(&d)), (vec!["one and two".to_owned()], vec!["one and two".to_owned()]));
        assert!(d.state.lock().awaiting.is_empty() && !agents.all_answered("c", "w"));
        // `4` arrives between the end of the turn and its report.
        w.state.lock().arriving = Some("4".into());
        finish(&w, "three");
        agents.report_turn_end(&w, Some(PromptStatus::Completed));
        assert_eq!((texts(&c).len(), texts(&d).len()), (2, 1));
        assert_eq!(c.summary().awaiting, ["w"], "still owed the last one");
        reads(&agents, &w, "4", None, false);
        w.state.lock().arriving = None;
        // A turn that ends without a word does not repeat the last answer.
        w.state.lock().silent = true;
        agents.report_turn_end(&w, Some(PromptStatus::Completed));
        assert!(agents.all_answered("c", "w"));
        let collected: Vec<Option<String>> = agents.report_collected("c", "w").into_iter().map(|r| r.text).collect();
        assert_eq!(collected, [Some("one and two".into()), Some("three".into()), None]);
        assert!(texts(&c).is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    /// What was not read is not settled by a restart, but by its own answer.
    #[tokio::test]
    async fn a_restart_leaves_waiting_messages_owed() {
        let root = temp();
        let agents = fleet(&root);
        let c = add(&agents, "c", Life::Hibernated, |_| {});
        let w = add(&agents, "w", Life::Crashed, |st| st.working = vec!["1".into(), "2".into()]);
        let waiting = crate::state::PendingPrompt { watch: Some("3".into()), ..crate::state::PendingPrompt::new("m".into(), None, crate::state::Delivery::FollowUp) };
        w.state.lock().outbox.push(waiting, false);
        for watch in ["1", "2", "3"] {
            agents.await_report("c", "w", Some(watch));
        }
        agents.settle_reports();
        let st = c.state.lock();
        assert_eq!((st.reports.len(), st.awaiting.len()), (1, 1), "one error for the two it had read");
        assert_eq!(st.awaiting[0].watch.as_deref(), Some("3"));
        drop(st);
        let _ = std::fs::remove_dir_all(root);
    }

    /// News coming back to a coordinator does not end the wait for an agent whose jobs still run,
    /// nor for what was handed out since.
    #[tokio::test]
    async fn a_circle_is_not_at_rest_while_an_answer_is_to_come() {
        let root = temp();
        let agents = fleet(&root);
        for (background, handed_out_since, rest) in [(false, false, true), (true, false, false), (false, true, false)] {
            let c = add(&agents, "c", Life::Live, |st| st.summary.role = Some(AgentRole::Coordinator));
            let mut w = State::new(crate::state::tests::summary(AgentStatus::Idle), Life::Live);
            w.summary.role = Some(AgentRole::Coordinator);
            w.news = Some(vec![Trail { via: vec!["c".into()], waits: vec!["w".into()], unread: false }]);
            let owed = |id: &str, since| Awaited { agent_id: id.into(), since, quiet: false, host: None, watch: None, seen: 0, orders: None, worker: false };
            w.awaiting.push(owed("c", 1));
            let mut report = w.report("w", Outcome::Finished, None, background).unwrap();
            report.at = 10;
            let mut st = c.state.lock();
            st.awaiting.push(owed("w", 1));
            if handed_out_since {
                st.awaiting.push(owed("w", 11));
            }
            st.take_news("c", &mut [report]);
            assert_eq!(st.awaiting.is_empty(), rest, "background: {background}, since: {handed_out_since}");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn reports_do_not_ping_pong() {
        let root = temp();
        let agents = fleet(&root);
        let c = add(&agents, "c", Life::Live, busy);
        let w = add(&agents, "w", Life::Live, busy);
        assert!(agents.await_report("c", "w", None));
        // w answers the coordinator with coocoo_send: that is the answer, nothing is owed back.
        assert!(!agents.await_report("w", "c", None));
        assert!(!agents.await_report("c", "c", None));
        finish(&w, "done");
        agents.report_turn_end(&w, Some(PromptStatus::Completed));
        c.state.lock().outstanding = 0;
        assert_eq!(agents.due_reports(&c).unwrap().0.len(), 1);
        // The coordinator's turn on the report ends: nobody is owed anything for it.
        finish(&c, "Merged.");
        agents.report_turn_end(&c, Some(PromptStatus::Completed));
        assert!(w.state.lock().reports.is_empty() && w.state.lock().awaiting.is_empty());
        assert!(c.state.lock().reports.is_empty() && c.state.lock().awaiting.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn a_dialog_is_reported_once_and_the_answer_still_follows() {
        let root = temp();
        let agents = fleet(&root);
        let c = add(&agents, "c", Life::Live, busy);
        let w = add(&agents, "w", Life::Live, busy);
        agents.await_report("c", "w", None);
        let request = UiRequest {
            id: "r".into(),
            agent_id: "w".into(),
            method: "select".into(),
            payload: serde_json::json!({ "title": "Which database?", "options": ["SQLite", "Postgres"] }),
            created_at: 0,
            relay: None,
        };
        w.state.lock().add_request(request.clone());
        agents.report_waiting(&w, &request);
        agents.report_waiting(&w, &request);
        assert_eq!(c.state.lock().reports.len(), 1, "told once per dialog");
        c.state.lock().outstanding = 0;
        let (_, message) = agents.due_reports(&c).unwrap();
        assert!(message.contains("via Coocoo: is waiting for the user]\n\nThe request:\n"), "{message}");
        for part in ["\"requestId\": \"r\"", "\"title\": \"Which database?\"", "\"Postgres\"", "coocoo_request_answer", "coocoo_request_relay"] {
            assert!(message.contains(part), "{part}: {message}");
        }
        w.state.lock().resolve_request("r");
        c.state.lock().outstanding = 1;
        finish(&w, "SQLite it is.");
        agents.report_turn_end(&w, Some(PromptStatus::Completed));
        c.state.lock().outstanding = 0;
        let (_, message) = agents.due_reports(&c).unwrap();
        assert!(message.contains("finished its turn]\n\nSQLite it is."));
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn nothing_is_reported_for_the_turn_a_restart_pauses() {
        let root = temp();
        let agents = fleet(&root);
        let c = add(&agents, "c", Life::Live, busy);
        let w = add(&agents, "w", Life::Live, busy);
        agents.await_report("c", "w", None);
        agents.draining.store(true, Ordering::Release);
        finish(&w, "Paused at step 2.");
        agents.report_turn_end(&w, Some(PromptStatus::Completed));
        assert!(c.state.lock().reports.is_empty());
        assert_eq!(c.state.lock().awaiting.len(), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn what_is_owed_survives_a_restart_and_is_delivered_once() {
        let root = temp();
        {
            let agents = fleet(&root);
            let c = add(&agents, "c", Life::Live, busy);
            let paused = add(&agents, "paused", Life::Live, busy);
            let unseen = add(&agents, "unseen", Life::Live, busy);
            let cut = add(&agents, "cut", Life::Live, busy);
            let done = add(&agents, "done", Life::Live, busy);
            for target in ["paused", "unseen", "cut", "done"] {
                agents.await_report("c", target, None);
            }
            // `done` was reported, the daemon stopped before the coordinator's turn ended.
            finish(&done, "Done before the restart.");
            agents.report_turn_end(&done, Some(PromptStatus::Completed));
            // `unseen` finished, but the daemon died before it noted that.
            finish(&unseen, "Finished unseen.");
            // `paused` paused for the restart and is resumed afterwards.
            paused.state.lock().restart = Some(RestartMark::Paused);
            finish(&paused, "Paused.");
            // `cut`'s turn is cut off by the dying daemon: it stays `running` in meta.json.
            c.state.lock().restart = Some(RestartMark::Paused);
            // Let the coalesced writes of the changes above go first.
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            for agent in [&c, &paused, &unseen, &cut, &done] {
                crate::write_meta(agent);
            }
        }
        let agents = fleet(&root);
        let c = agents.get("c").unwrap();
        let due = agents.settle_reports();
        assert_eq!(due.len(), 1);
        let mut ids: Vec<(String, Outcome)> = c.state.lock().reports.iter().map(|r| (r.agent_id.clone(), r.outcome)).collect();
        ids.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            ids,
            [("cut".into(), Outcome::Error), ("done".into(), Outcome::Finished), ("unseen".into(), Outcome::Finished)]
        );
        let awaiting: Vec<String> = c.state.lock().awaiting.iter().map(|a| a.agent_id.clone()).collect();
        assert_eq!(awaiting, ["paused"]);
        assert_eq!(c.summary().awaiting, ["paused"], "the summary follows the record after a restart");
        // The coordinator is resumed after the restart: the reports go out at the end of that
        // turn, once.
        let (reports, _) = agents.due_reports(&c).unwrap();
        assert_eq!(reports.len(), 3);
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        crate::write_meta(&c);
        let agents = fleet(&root);
        let c = agents.get("c").unwrap();
        agents.settle_reports();
        assert!(c.state.lock().reports.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }
}
