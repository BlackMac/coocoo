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
//! - A coordinator that ends its turn while agents still work for the order has not finished: its
//!   answer is reported as an intermediate one ([`Report::more`]).
//! - Each answer is judged for each order (a message with a report owed) by itself ([`Ended`]):
//!   **whoever sent an order is told the answers about it, and none about anything else. The order
//!   ends with the first answer after which nothing handed out for it is open any more**, however
//!   much the agent still does for others. What an answer is about is what the agent read before
//!   it ([`About`]): the order itself, or reports on work handed out while it worked on that order
//!   ([`Awaited::orders`]).
//! - When that is not known (work from before 0.27), the owner is told once that the agent is
//!   still at it, and at the end that it is over, without the text: `coocoo_output` shows it.
//!   Work of which it is not known what it is for keeps those orders open that came before it.
//! - Work for an order is always handed out after the order came, so orders never wait for each
//!   other in a circle, on however many hosts.
//! - What the agent added, changed or closed in “Needs you” for an order is named in the next answer
//!   about it ([`Entered`]), so that whoever sent the order does not add it once more.
//! - A notice (`coocoo_send` with `notice`) owes nothing.
//! - Agents on linked hosts report the same way through [`crate::mailbox`].
//! - Collecting the answer with `coocoo_wait` drops the report ([`Agents::report_collected`]).
//! - A message to an agent that is itself owed a report by the sender is the answer to that
//!   work and owes nothing back; reports themselves are no `coocoo_send` and owe nothing either,
//!   so nothing ping-pongs.
//! - Which reports and answers to them need nothing from the user is noted in the chat
//!   ([`State::judge_quiet`], `TimelineItem.quiet`): clients fold them. It changes nothing here.
//! - A turn that Coocoo has the agent go on with is one turn: while it restarts the session for a
//!   new secret ([`State::continues`]) nothing is reported, and the agent does not look finished.
//!   Nor is a turn over while omp waits for jobs of the agent, whose results wake it, or while a
//!   provider's limit pauses the agent ([`crate::quota`]): it reports once it went on, and what is
//!   due to it itself waits until then. The same goes for a turn that the model refused, of which the
//!   owner is told at once, as of a dialog ([`crate::refusal`]).
//! - During a restart's drain nothing is reported or delivered: paused agents report when they
//!   finish after the restart; [`Agents::reports_after_restart`] settles what ended unseen.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use coocoo_proto::util::{new_id, now_ms, truncate};
use coocoo_proto::{AgentRef, AgentRole, AgentStatus, FromAgent, FromAgentKind, ItemKind, Quiet, UiRequest};
use omp_rpc::PromptStatus;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Agents;
use crate::state::{Agent, Life, State, Turn};

/// How a waiting report ends: what the owner may do about it.
const WAITING_NEXT: &str = "Answer it yourself with coocoo_request_answer when the project's rules, your task or the conversation make the answer clear; pass it on to the user with coocoo_request_relay when it is their decision (a secret or a permission always is). If you do neither, it waits for the user in the agent's own chat. Its final answer is reported once it is done.";

/// Goes on the header of an intermediate report.
const GOES_ON: &str = "; agents still work on this for it or its own jobs still run, so its next answer about this is reported too";
/// Ends the last answer to an order when the agent goes on for others.
const ELSEWHERE: &str = "(Coocoo: this was the last answer about your message by itself, as nothing handed out for it is at work there any more. The agent still works for others, and you hear nothing of that. If it promised you more, it has to write to you with coocoo_send; if you miss something, ask it.)";
/// Instead of an answer that may be about something else.
const UNCLEAR: &str = "(Coocoo: it is still at it. Its latest answer may be about something else, so the text is left out here: coocoo_output shows it.)";
/// The end of an order without an answer that is known to be about it.
const OVER: &str = "(Coocoo: nothing handed out for your message is at work there any more, so no further report comes. Its latest answer may be about something else, so the text is left out here: coocoo_output shows it. If you miss something, ask it.)";

/// What a client gets of an agent's text at most, in bytes; the message itself is not cut.
pub(crate) const SHOWN_BYTES: usize = 100_000;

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
    /// How many answers came from a Coocoo up to 0.26, which does not tell apart what they are
    /// about.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unsorted: u32,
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

impl About {
    fn read_something(&self) -> bool {
        self.notice || self.other
    }
}

/// What the agent did with an entry of “Needs you” since its latest answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Entered {
    pub id: String,
    pub title: String,
    pub what: EntryChange,
    /// What it worked on then ([`State::orders`]).
    orders: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum EntryChange {
    Added,
    Changed,
    Closed,
}

/// What a report says about `entered`; `None`: nothing.
fn entered_text(entered: &[&Entered]) -> Option<String> {
    let mut parts = Vec::new();
    for (what, done) in [(EntryChange::Added, "added to"), (EntryChange::Changed, "changed in"), (EntryChange::Closed, "closed in")] {
        let list: Vec<String> = entered.iter().filter(|e| e.what == what).map(|e| format!("“{}” (id {})", title(&e.title), e.id)).collect();
        if !list.is_empty() {
            parts.push(format!("{} {} {done} “Needs you”: {}.", list.len(), if list.len() == 1 { "entry" } else { "entries" }, list.join(", ")));
        }
    }
    (!parts.is_empty()).then(|| format!("(Coocoo: {} The agent sees to that itself, and the user's answers go to it: add none of it again.)", parts.join(" ")))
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

/// Goes with an intermediate report for a Coocoo up to 0.26, which passes on only what has one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Trail {
    via: Vec<String>,
    waits: Vec<String>,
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
    /// What people see of `text`, where that has more for the agent (notes of Coocoo, how to answer
    /// a dialog).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown: Option<String>,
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
    /// Something handed out for the order is still open, or jobs of the agent's own run: the next
    /// answer about it is reported too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trails: Vec<Trail>,
    /// It has only the text of answers known to be about the order. Absent from a Coocoo up to
    /// 0.26, which reports every answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sorted: bool,
    /// The owner cannot act on what a [`Outcome::Waiting`] report asks: on a linked host only the
    /// Fleet Coordinator can, and only in coordinators' chats and where no coordinator is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub foreign: bool,
    /// A [`Outcome::Waiting`] report about no dialog: the agent's model refused to answer
    /// ([`crate::refusal`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refused: bool,
    /// [`Awaited::orders`] of what it answers; the owner's host notes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orders: Option<Vec<String>>,
}

/// Why the user's withdrawal of a waiting message ends what was owed for it.
pub(crate) const TAKEN_BACK: &str = "your message did not reach it: the user took it back before the agent read it";

/// An answer that is due, with all it takes to judge what it is to an order.
pub(crate) struct Ended {
    report: Report,
    /// The messages it had read and not answered finally ([`Awaited::watch`]).
    read: Vec<String>,
    /// The turn is over: it also concerns whatever else is owed and not on its way.
    pub last: bool,
    /// The orders it is about; `None`: not known.
    about: Option<Vec<String>>,
    /// A coordinator, which goes on with an order while others work for it. Any other agent
    /// answers all it has read.
    coordinator: bool,
    works: Vec<Work>,
    /// Requests of its agents that it passed on to the user, by agent.
    asked: Vec<(String, Value)>,
    entered: Vec<Entered>,
}

/// Something the agent will hear of.
struct Work {
    /// Empty: its own jobs, or reports on their way to it.
    agent_id: String,
    /// What it is for ([`Awaited::orders`]).
    orders: Option<Vec<String>>,
    since: i64,
}

/// What an agent owes for one message.
pub(crate) struct Order {
    pub watch: Option<String>,
    pub since: i64,
    /// When its owner was last told, or an answer was not about it (0: never).
    pub told: i64,
}

/// Whether an answer is about an order.
#[derive(Clone, Copy, PartialEq)]
enum Fit {
    Yes,
    No,
    Unclear,
}

/// What an answer means for one owner's orders.
pub(crate) struct Told {
    /// `None`: nothing to tell.
    pub report: Option<Report>,
    /// The orders the report is about.
    pub orders: Vec<Option<String>>,
    /// Those of them that end with it.
    pub ends: Vec<Option<String>>,
    /// All the answer was judged for.
    pub judged: Vec<Option<String>>,
}

impl Ended {
    fn fit(&self, watch: Option<&str>) -> Fit {
        match (&self.about, watch) {
            (Some(about), Some(watch)) if about.iter().any(|o| o == watch) => Fit::Yes,
            (Some(_), Some(watch)) if self.read.iter().any(|r| r == watch) => Fit::No,
            _ if !self.coordinator => Fit::Yes,
            _ => Fit::Unclear,
        }
    }

    /// Another answer about `order` is to come.
    fn open(&self, order: &Order) -> bool {
        self.works.iter().any(|work| match &work.orders {
            Some(orders) => order.watch.as_ref().is_some_and(|w| orders.contains(w)),
            None => work.since > order.since,
        })
    }

    /// What the owner of `orders`, all that the answer concerns, is told. `all`: nothing else is
    /// owed to it.
    fn told(&self, orders: &[Order], all: bool) -> Told {
        let mut told = Told { report: None, orders: Vec::new(), ends: Vec::new(), judged: orders.iter().map(|o| o.watch.clone()).collect() };
        let (mut more, mut fits) = (false, Vec::new());
        for order in orders {
            let (fit, open) = (self.fit(order.watch.as_deref()), self.open(order));
            if !open {
                told.ends.push(order.watch.clone());
            }
            if !open || fit == Fit::Yes || (fit == Fit::Unclear && order.told == 0) {
                told.orders.push(order.watch.clone());
                more |= open;
                fits.push(fit);
            }
        }
        if fits.is_empty() {
            return told;
        }
        let mut report = self.report.clone();
        report.more = more;
        if more {
            report.trails = vec![Trail { via: vec![report.agent_id.clone()], waits: Vec::new() }];
        }
        let mut notes: Vec<String> = Vec::new();
        if fits.contains(&Fit::Yes) {
            let for_these = |orders: &Vec<String>| told.orders.iter().flatten().any(|o| orders.contains(o));
            notes.extend(entered_text(&self.entered.iter().filter(|e| for_these(&e.orders)).collect::<Vec<_>>()));
            let asks = |agent: &String| self.works.iter().any(|w| w.agent_id == *agent && w.orders.as_ref().is_some_and(for_these));
            let asked: Vec<&Value> = self.asked.iter().filter(|(agent, _)| asks(agent)).map(|(_, request)| request).collect();
            if !asked.is_empty() {
                let asked = serde_json::to_string_pretty(&asked).unwrap_or_default();
                notes.push(format!("Requests of its agents that wait for the user in its chat:\n{asked}"));
            }
            if !more && all && self.coordinator && !self.works.is_empty() {
                notes.push(ELSEWHERE.to_owned());
            }
        } else {
            if !fits.contains(&Fit::Unclear) {
                // How a turn about something else ended is no matter of this owner's.
                (report.outcome, report.error) = (Outcome::Finished, None);
            }
            report.text = None;
            notes.push(if more { UNCLEAR } else { OVER }.to_owned());
        }
        if !notes.is_empty() {
            let answer = report.text.take().filter(|text| !text.trim().is_empty());
            report.shown = Some(answer.clone().unwrap_or_default());
            report.text = Some(answer.into_iter().chain(notes).collect::<Vec<_>>().join("\n\n"));
        }
        told.report = Some(report);
        told
    }
}

impl State {
    /// The reports to deliver now: only between turns, without an open dialog.
    fn take_due_reports(&mut self) -> Vec<Report> {
        let between_turns = !self.busy() && !self.continues && self.summary.paused.is_none() && self.summary.refused.is_none() && self.requests.is_empty() && matches!(self.life, Life::Live | Life::Hibernated | Life::Crashed);
        if self.deleted || !between_turns {
            return Vec::new();
        }
        let taken = std::mem::take(&mut self.reports);
        self.handing.extend((!taken.is_empty()).then(|| together(taken.iter().map(|r| &r.orders))));
        taken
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

    /// The orders the agent works on now; `None`: not known. Having read nothing since its latest
    /// answer, it goes on with what its own jobs were for.
    pub(crate) fn orders(&self) -> Option<Vec<String>> {
        let about = self.about.as_ref()?;
        if about.read_something() {
            return Some(about.orders.clone());
        }
        self.jobs.clone().filter(|jobs| !jobs.is_empty())
    }

    /// The agent did `what` with the entry `id` of “Needs you”: its next answer says so.
    pub(crate) fn enter(&mut self, id: &str, title: &str, what: EntryChange) {
        let Some(mut orders) = self.orders().filter(|orders| !orders.is_empty()) else { return };
        let before = self.entered.iter().position(|e| e.id == id).map(|at| self.entered.remove(at));
        let what = match before.as_ref().map(|e| e.what) {
            // Nobody heard of it.
            Some(EntryChange::Added) if what == EntryChange::Closed => return,
            Some(EntryChange::Added) => EntryChange::Added,
            _ => what,
        };
        orders.extend(before.into_iter().flat_map(|e| e.orders));
        self.entered.push(Entered { id: id.to_owned(), title: title.to_owned(), what, orders });
    }

    /// What reports of `agent_id` are about; `None`: not known.
    pub(crate) fn orders_for(&self, agent_id: &str) -> Option<Vec<String>> {
        let mut entries = self.awaiting.iter().filter(|a| a.agent_id == agent_id).peekable();
        entries.peek()?;
        together(entries.map(|a| &a.orders))
    }

    /// What reports on their way to this agent are for: taken from [`State::reports`], not read.
    fn on_their_way(&self) -> impl Iterator<Item = &Option<Vec<String>>> {
        self.handing.iter().chain(self.outbox.reports())
    }

    /// Reports for `orders` are in the outbox, or back in [`State::reports`].
    pub(crate) fn handed(&mut self, orders: &Option<Vec<String>>) {
        if let Some(at) = self.handing.iter().position(|o| o == orders) {
            self.handing.remove(at);
        }
    }

    /// What `agent_id` of this host owes this agent.
    fn owed_by(&self, agent_id: &str) -> Vec<Order> {
        let mine = self.awaiting.iter().filter(|a| a.agent_id == agent_id && a.host.is_none());
        mine.map(|a| Order { watch: a.watch.clone(), since: a.since, told: a.seen }).collect()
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
        let to_come = |order| self.awaiting.iter().any(|a| has(&a.orders, order)) || self.reports.iter().any(|r| has(&r.orders, order)) || self.on_their_way().any(|o| has(o, order));
        self.quiet_answer = match stretch {
            Some(Stretch { from: Some((from, since)), reports }) if !orders.is_empty() && orders.iter().all(to_come) => Some(Quiet { from, since, reports }),
            _ => None,
        };
    }

    /// The message `watch` is on its way to this agent, or read and not answered finally.
    fn tracks(&self, watch: &str) -> bool {
        self.outbox.holds(watch) || self.arriving.as_deref() == Some(watch) || self.working.iter().any(|w| w == watch)
    }

    /// The turn just ended (`stop`: how, since the last answer): what is due for it. `None` when
    /// the agent is not between turns, also as Coocoo is about to have it go on.
    pub(crate) fn turn_ended(&mut self, agent_id: &str, stop: Option<PromptStatus>) -> Option<Ended> {
        if self.summary.paused.is_some() || self.summary.refused.is_some() {
            return None;
        }
        if self.is_live() && !self.secret_restart.is_empty() {
            self.continues = true;
            (self.answered, self.stretch) = (None, None);
            self.sync();
            return None;
        }
        let outcome = self.outcome(stop);
        self.judge_quiet(outcome == Some(Outcome::Finished));
        let outcome = outcome?;
        self.answered = None;
        self.resuming = false;
        let report = self.report(agent_id, outcome, self.summary.error.clone());
        Some(self.ended(report, true, false))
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
        let report = self.report(agent_id, outcome, error);
        // The answer to a dialog from before a restart, or the restart for a secret, is to come.
        let background = background || !self.kept.is_empty() || !self.secret_restart.is_empty();
        let ended = self.ended(report, false, background);
        self.silent = true;
        (!ended.read.is_empty()).then_some(ended)
    }

    fn ended(&mut self, report: Report, last: bool, background: bool) -> Ended {
        let mut about = self.orders();
        if background {
            // They may be for whatever it had read up to now.
            self.jobs = together([&self.jobs, &about]);
        } else {
            // Their results are in this answer.
            let jobs = self.jobs.replace(Vec::new());
            if jobs.as_ref().is_none_or(|jobs| !jobs.is_empty()) {
                about = together([&jobs, &about]);
            }
        }
        self.about = Some(About::default());
        let mut ended = self.answer(report, last, about);
        self.entered.clear();
        if background {
            ended.works.push(Work { agent_id: String::new(), orders: self.jobs.clone(), since: i64::MAX });
        }
        ended
    }

    /// `report` about `about`, as things are now.
    fn answer(&self, report: Report, last: bool, about: Option<Vec<String>>) -> Ended {
        let coordinator = self.summary.role == Some(AgentRole::Coordinator);
        let (mut works, mut asked) = (Vec::new(), Vec::new());
        if coordinator {
            works.extend(self.awaiting.iter().map(|a| Work { agent_id: a.agent_id.clone(), orders: a.orders.clone(), since: a.since }));
            works.extend(self.reports.iter().map(|r| Work { agent_id: r.agent_id.clone(), orders: r.orders.clone(), since: r.at }));
            // It has yet to hear of them, though nobody works any more: another message came first.
            works.extend(self.on_their_way().map(|orders| Work { agent_id: String::new(), orders: orders.clone(), since: i64::MAX }));
            asked.extend(self.relays.iter().filter_map(|r| Some((r.relay.as_ref()?.agent_id.clone(), crate::relay::request_view(r, true)))));
        }
        Ended { report, read: self.working.clone(), last, about, coordinator, works, asked, entered: self.entered.clone() }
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

    /// The report of the answer the agent just gave.
    fn report(&self, agent_id: &str, outcome: Outcome, error: Option<String>) -> Report {
        Report {
            text: self.last_output.clone().filter(|_| !self.silent),
            error: error.filter(|_| outcome == Outcome::Error),
            ..Report::empty(agent_id, self.summary.title.clone(), outcome)
        }
    }

    /// A turn about `order` ended while nobody noticed (the daemon was down). Not for an agent a
    /// restart paused: it goes on; nor for a message it has not read: it gets it now.
    fn ended_unseen(&self, order: &Order) -> bool {
        let error = self.summary.status == AgentStatus::Error && order.told == 0;
        let ended = error || self.summary.last_activity_at >= order.since.max(order.told + 1);
        self.restart.is_none() && ended && !order.watch.as_ref().is_some_and(|w| self.outbox.holds(w))
    }
}

impl Report {
    pub(crate) fn new(agent: &Agent, outcome: Outcome) -> Self {
        Self::empty(&agent.id, agent.summary().title, outcome)
    }

    fn empty(agent_id: &str, title: String, outcome: Outcome) -> Self {
        Self {
            agent_id: agent_id.to_owned(),
            title,
            outcome,
            text: None,
            shown: None,
            error: None,
            quiet: false,
            at: now_ms(),
            request_id: None,
            host: None,
            more: false,
            trails: Vec::new(),
            sorted: true,
            foreign: false,
            refused: false,
            orders: None,
        }
    }

    /// The report as clients show it; `host` is this host's id.
    fn for_people(&self, host: &str) -> FromAgent {
        let kind = match self.outcome {
            Outcome::Finished => FromAgentKind::Finished,
            Outcome::Aborted => FromAgentKind::Aborted,
            Outcome::Error => FromAgentKind::Error,
            Outcome::Waiting => FromAgentKind::Waiting,
            Outcome::Closed => FromAgentKind::Closed,
        };
        let said = self.shown.as_deref().or(self.text.as_deref());
        let text = [self.error.as_deref(), said].into_iter().flatten().map(str::trim).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n\n");
        FromAgent {
            kind,
            agent_id: self.agent_id.clone(),
            host_id: self.host.as_deref().unwrap_or(host).to_owned(),
            title: self.title.clone(),
            lead: None,
            more: self.more,
            text: truncate(&text, SHOWN_BYTES),
        }
    }

    /// It is an answer, not about a dialog.
    pub(crate) fn is_answer(&self) -> bool {
        !matches!(self.outcome, Outcome::Waiting | Outcome::Closed)
    }
}

/// What several hand-outs or reports are about together; `None` when that is not known of one.
pub(crate) fn together<'a>(orders: impl IntoIterator<Item = &'a Option<Vec<String>>>) -> Option<Vec<String>> {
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
                Outcome::Finished if r.more => "ended a turn",
                Outcome::Finished => "finished its turn",
                Outcome::Aborted => "stopped: its turn was aborted",
                Outcome::Error => "ended with an error",
                Outcome::Waiting if r.refused => "was refused by its model and needs a decision",
                Outcome::Waiting => "is waiting for the user",
                Outcome::Closed => "the request you passed on to the user is closed",
            };
            let mut text = format!("[Report from agent “{}” (agentId {}, host {}) via Coocoo: {what}{}]", title(&r.title), r.agent_id, r.host.as_deref().unwrap_or(host), if r.more { GOES_ON } else { "" });
            if let Some(error) = &r.error {
                text.push_str(&format!("\n\nError: {}", theirs(error)));
            }
            match (r.outcome, &r.text) {
                (Outcome::Waiting, Some(request)) if r.request_id.is_some() && r.foreign => text.push_str(&format!(
                    "\n\n{}\n\nOnly the user answers this, in that agent's own chat (you cannot answer it or pass it on from here): tell them. Its final answer is reported once it is done.",
                    theirs(request)
                )),
                (Outcome::Waiting, Some(request)) if r.request_id.is_some() => text.push_str(&format!("\n\n{}\n\n{WAITING_NEXT}", theirs(request))),
                (Outcome::Waiting, Some(why)) if r.refused => text.push_str(&format!("\n\n{}\n\n{}", theirs(why), crate::refusal::FOR_AGENTS)),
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
        {
            let mut st = owner_agent.state.lock();
            let orders = st.orders();
            st.awaiting.push(Awaited { agent_id: target.to_owned(), since: now_ms(), quiet, host: None, watch: watch.map(str::to_owned), seen: 0, orders, unsorted: 0 });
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
        let (mut answers, changed) = {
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
            (answers, changed)
        };
        if changed {
            self.changed(&agent);
        }
        answers.retain(Report::is_answer);
        answers
    }

    /// `target` was archived or deleted: nobody waits for it any more.
    pub(crate) fn reports_target_gone(&self, target: &str) {
        self.mail_target_gone(target);
        for owner in self.owners_of(target) {
            {
                let mut st = owner.state.lock();
                st.awaiting.retain(|a| a.agent_id != target);
                st.sync_awaiting();
            }
            self.changed(&owner);
        }
    }

    /// Somebody is owed a report by `target`, here or on a linked host.
    pub(crate) fn owed(&self, target: &str) -> bool {
        !self.owners_of(target).is_empty() || self.watched(target)
    }

    /// Who sent `agent` the messages `orders` and waits for the answer, here or on a linked host.
    pub(crate) fn senders(&self, agent: &str, orders: &[String]) -> Vec<AgentRef> {
        let mine = |a: &Awaited| a.agent_id == agent && a.host.is_none() && a.watch.as_ref().is_some_and(|w| orders.contains(w));
        let here = self.owners_of(agent).into_iter().filter(|o| o.state.lock().awaiting.iter().any(mine));
        let mut senders: Vec<AgentRef> = here.map(|o| AgentRef { id: o.id.clone(), title: o.summary().title, host_id: None }).collect();
        senders.extend(self.watchers(agent, orders));
        senders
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
        for owner in self.tell(agent, ended, false) {
            self.deliver_reports(&owner);
        }
    }

    /// Queue an answer of `agent` for the owners of the orders it means something for; those on
    /// this host that got a report. `unseen`: only for what [`State::ended_unseen`].
    fn tell(&self, agent: &Arc<Agent>, ended: &Ended, unseen: bool) -> Vec<Arc<Agent>> {
        // Messages accepted since the answer are not concerned by it. Asked after the owner's
        // record of a message was found: by then the message is known here.
        let concerned = |order: &Order| {
            (!unseen || agent.state.lock().ended_unseen(order))
                && match &order.watch {
                    Some(watch) => ended.read.contains(watch) || (ended.last && !agent.state.lock().tracks(watch)),
                    None => ended.last,
                }
        };
        let mut open: Vec<String> = Vec::new();
        let mut judge = |mut orders: Vec<Order>| {
            let all = orders.len();
            open.extend(orders.iter().filter_map(|o| o.watch.clone()));
            orders.retain(concerned);
            let told = ended.told(&orders, all == orders.len());
            open.retain(|w| !told.ends.iter().flatten().any(|end| end == w));
            told
        };
        for watches in self.watches_by_owner(&agent.id) {
            let told = judge(watches);
            self.mail_told(&told);
        }
        let mut due = Vec::new();
        for owner in self.owners_of(&agent.id) {
            let owed = owner.state.lock().owed_by(&agent.id);
            let Told { report, orders, ends, judged } = judge(owed);
            if judged.is_empty() {
                continue;
            }
            let (reported, over) = {
                let mut st = owner.state.lock();
                let (mut quiet, mut about) = (true, Vec::new());
                for a in st.awaiting.iter_mut().filter(|a| a.agent_id == agent.id && a.host.is_none() && judged.contains(&a.watch)) {
                    // A restart does not take it for an unseen answer.
                    a.seen = now_ms();
                    if orders.contains(&a.watch) {
                        quiet &= a.quiet;
                        about.push(a.orders.clone());
                    }
                }
                // Else collected meanwhile.
                let report = report.filter(|_| !about.is_empty());
                let reported = report.is_some();
                st.reports.extend(report.map(|report| Report { quiet, orders: together(&about), ..report }));
                st.awaiting.retain(|a| a.agent_id != agent.id || a.host.is_some() || !ends.contains(&a.watch));
                st.sync_awaiting();
                (reported, reported && !st.awaiting.iter().any(|a| a.agent_id == agent.id))
            };
            if !ended.last {
                // After a crash nothing else would tell: the agent is in another turn by now.
                crate::write_meta(&owner);
            }
            if over {
                self.improver_handed_back(&owner.id, &agent.id);
            }
            self.changed(&owner);
            if reported {
                due.push(owner);
            }
        }
        let over = {
            let mut st = agent.state.lock();
            let before = st.working.len();
            st.working.retain(|w| !ended.read.contains(w) || open.contains(w));
            st.working.len() != before
        };
        if over {
            self.changed(agent);
        }
        due
    }

    /// Nothing will come of the message `watch` to `agent`: tell whoever sent it `why` (blocking).
    pub(crate) fn report_undone(&self, agent: &Arc<Agent>, watch: Option<String>, why: String) {
        let Some(watch) = watch else { return };
        let report = Report { error: Some(why), ..Report::new(agent, Outcome::Error) };
        let (read, about) = (vec![watch.clone()], Some(vec![watch]));
        self.hand_in(agent, &Ended { report, read, last: false, about, coordinator: false, works: Vec::new(), asked: Vec::new(), entered: Vec::new() });
    }

    /// `agent` opened `request` for the user: tell its owners, with what it asks when that is about
    /// their orders. While it waits it also does not get to a message it has not read yet.
    pub(crate) fn report_waiting(&self, agent: &Arc<Agent>, request: &UiRequest) {
        if self.draining.load(Ordering::Acquire) {
            return;
        }
        let owners = self.owners_of(&agent.id);
        let watches = self.watches_by_owner(&agent.id);
        if owners.is_empty() && watches.is_empty() {
            return;
        }
        let lead = crate::relay::lead_text(agent);
        let report = Report { request_id: Some(request.id.clone()), ..Report::new(agent, Outcome::Waiting) };
        self.report_standing(agent, report, |known, foreign| {
            let text = known.then(|| waiting_text(lead.as_deref(), request, !foreign));
            (text, known.then(|| crate::kept::shown(request)))
        });
    }

    /// `agent`'s model refused to answer, as `why` says: its owners learn that it needs a decision.
    /// Its answer is still to come.
    pub(crate) fn report_refused(&self, agent: &Arc<Agent>, why: &str) {
        if self.draining.load(Ordering::Acquire) {
            return;
        }
        let report = Report { refused: true, ..Report::new(agent, Outcome::Waiting) };
        self.report_standing(agent, report, |_, _| (Some(format!("Refused, needs a decision: {why}")), Some(why.to_owned())));
    }

    /// Tell the owners of `agent` that it stands still; `text` gives what the report says and what
    /// people see of it, by whether it is known to be about their orders and whether they can only
    /// tell the user.
    fn report_standing(&self, agent: &Arc<Agent>, report: Report, text: impl Fn(bool, bool) -> (Option<String>, Option<String>)) {
        let owners = self.owners_of(&agent.id);
        let watches = self.watches_by_owner(&agent.id);
        let request_id = report.request_id.clone();
        let now = {
            let st = agent.state.lock();
            st.answer(report, false, st.orders())
        };
        let for_owner = |orders: &[Order], foreign: bool| {
            let unread = |o: &Order| o.watch.as_ref().is_some_and(|w| !now.read.contains(w) && agent.state.lock().tracks(w));
            let fits: Vec<Fit> = orders.iter().map(|o| if unread(o) { Fit::Unclear } else { now.fit(o.watch.as_deref()) }).collect();
            let (text, shown) = text(fits.contains(&Fit::Yes), foreign);
            fits.iter().any(|fit| *fit != Fit::No).then(|| Report { text, shown, foreign, ..now.report.clone() })
        };
        let foreign = !self.fleet_may_act(&agent.summary());
        for orders in watches {
            let report = for_owner(&orders, foreign);
            let orders: Vec<Option<String>> = orders.into_iter().map(|o| o.watch).collect();
            if report.is_some() {
                self.mail_told(&Told { report, judged: orders.clone(), orders, ends: Vec::new() });
            }
        }
        let asking = agent.summary();
        for owner in owners {
            let owed = owner.state.lock().owed_by(&agent.id);
            let Some(report) = for_owner(&owed, !self.may_act_for(&owner.summary(), &asking)) else { continue };
            let told = {
                let mut st = owner.state.lock();
                let quiet = st.awaiting.iter().find(|a| a.agent_id == agent.id).map(|a| a.quiet);
                let known = st.reports.iter().any(|r| r.agent_id == agent.id && r.outcome == Outcome::Waiting && r.request_id == request_id);
                match quiet {
                    Some(quiet) if !known => {
                        let orders = st.orders_for(&agent.id);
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

    /// Take the reports due to `owner` now ([`State::handing`]) and the message that carries them. A waiting report
    /// whose dialog closed meanwhile is dropped.
    pub(crate) fn due_reports(&self, owner: &Arc<Agent>) -> Option<(Vec<Report>, String)> {
        if self.draining.load(Ordering::Acquire) {
            return None;
        }
        let taken = owner.state.lock().take_due_reports();
        if taken.is_empty() {
            return None;
        }
        let all = together(taken.iter().map(|r| &r.orders));
        let reports: Vec<Report> = taken
            .into_iter()
            .filter(|r| match (r.outcome, &r.request_id) {
                // Dropped by `remote_request_resolved` when it closes.
                (Outcome::Waiting, _) if r.host.is_some() => true,
                (Outcome::Waiting, Some(id)) => self.get(&r.agent_id).is_ok_and(|a| a.state.lock().dialogs().any(|q| q.id == *id)),
                (Outcome::Waiting, None) => self.summary(&r.agent_id).is_some_and(|s| s.status == AgentStatus::Waiting || s.refused.is_some()),
                _ => true,
            })
            .collect();
        {
            let mut st = owner.state.lock();
            st.handed(&all);
            if !reports.is_empty() {
                if st.busy() {
                    // A turn started meanwhile: they go out when it ends.
                    st.reports.splice(0..0, reports);
                    return None;
                }
                st.handing.push(together(reports.iter().map(|r| &r.orders)));
            }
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
        let orders = together(reports.iter().map(|r| &r.orders));
        let finished = if reports.iter().all(|r| r.outcome == Outcome::Finished) { reports.len() as u32 } else { 0 };
        let from = reports.iter().map(|r| r.for_people(self.host_id())).collect();
        self.handle().spawn(async move {
            if let Err(err) = me.prompt_report(&owner.id, message, Topic::Reports(orders.clone()), finished, from).await {
                tracing::warn!(agent = %owner.id, %err, "cannot deliver reports");
                {
                    let mut st = owner.state.lock();
                    st.handed(&orders);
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
        let there = |id: &str| self.get(id).is_ok_and(|a| a.state.lock().life != Life::Stopped);
        self.settle_watches(there);
        let all: Vec<Arc<Agent>> = self.agents.read().values().cloned().collect();
        for owner in &all {
            // Those of agents on linked hosts are settled there.
            let awaited: Vec<String> = owner.state.lock().awaiting.iter().filter(|a| a.host.is_none()).map(|a| a.agent_id.clone()).collect();
            let gone: Vec<String> = awaited.into_iter().filter(|id| !there(id)).collect();
            if !gone.is_empty() {
                let mut st = owner.state.lock();
                st.awaiting.retain(|a| a.host.is_some() || !gone.contains(&a.agent_id));
                st.sync_awaiting();
                drop(st);
                self.changed(owner);
            }
        }
        for agent in &all {
            let mut orders = self.watches_by_owner(&agent.id).into_iter().flatten().collect::<Vec<_>>();
            orders.extend(self.owners_of(&agent.id).iter().flat_map(|owner| owner.state.lock().owed_by(&agent.id)));
            let ended = {
                let mut st = agent.state.lock();
                if orders.iter().any(|o| st.ended_unseen(o)) { st.turn_ended(&agent.id, None) } else { None }
            };
            if let Some(ended) = ended {
                self.tell(agent, &ended, true);
            }
        }
        all.into_iter().filter(|a| !a.state.lock().reports.is_empty()).collect()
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

    /// Another message reaches a coordinator just before the report on work for an order, while that
    /// is being handed over or waits in the outbox: the order is over only with the answer to it.
    #[tokio::test]
    async fn a_report_on_its_way_keeps_its_order_open() {
        for handing in [true, false] {
            let root = temp();
            let agents = fleet(&root);
            let c = add(&agents, "c", Life::Live, busy);
            let d = add(&agents, "d", Life::Live, |st| {
                busy(st);
                st.summary.role = Some(AgentRole::Coordinator);
            });
            agents.await_report("c", "d", Some("1"));
            d.state.lock().has_read(Some("1".into()), false, None, 0);
            d.state.lock().working.push("1".into());
            add(&agents, "w", Life::Live, busy);
            agents.await_report("d", "w", Some("2"));
            finish(&d, "w is at it");
            agents.report_turn_end(&d, Some(PromptStatus::Completed));
            assert_eq!(texts(&c), ["w is at it"]);

            // The result is taken from what is due, but the user's message comes first.
            let orders = Some(vec!["1".to_owned()]);
            {
                let mut st = d.state.lock();
                st.awaiting.clear();
                if handing {
                    st.handing.push(orders.clone());
                } else {
                    let report = crate::state::PendingPrompt { goes_on: true, topic: Some(Topic::Reports(orders.clone())), ..crate::state::PendingPrompt::new("m".into(), None, crate::state::Delivery::FollowUp) };
                    st.outbox.push(report, false);
                }
                busy(&mut st);
                st.has_read(None, false, None, 0);
            }
            finish(&d, "for the user");
            agents.report_turn_end(&d, Some(PromptStatus::Completed));
            assert_eq!(texts(&c), ["w is at it"], "nothing about it yet");
            {
                let mut st = d.state.lock();
                st.handed(&orders);
                st.outbox.retain(|_| false);
                busy(&mut st);
                st.has_read(None, true, Some(Topic::Reports(orders)), 1);
            }
            finish(&d, "the result");
            agents.report_turn_end(&d, Some(PromptStatus::Completed));
            assert_eq!(texts(&c), ["w is at it", "the result"]);
            assert!(c.state.lock().awaiting.is_empty());
            let _ = std::fs::remove_dir_all(root);
        }
    }

    /// Jobs of its own may be for what it had read when they ran, and their results are in the
    /// answer after them.
    #[tokio::test]
    async fn jobs_of_its_own_keep_only_their_orders_open() {
        let root = temp();
        let agents = fleet(&root);
        let c = add(&agents, "c", Life::Live, busy);
        let w = add(&agents, "w", Life::Live, busy);
        agents.await_report("c", "w", Some("1"));
        let read = |watch: Option<&str>| w.state.lock().has_read(watch.map(str::to_owned), false, None, 0);
        let answers = |text: &str, background| {
            let ended = {
                let mut st = w.state.lock();
                (st.last_output, st.silent) = (Some(text.to_owned()), false);
                st.answered = Some((PromptStatus::Completed, None));
                st.answer_ended("w", background)
            };
            agents.hand_in(&w, &ended.unwrap());
        };
        read(Some("1"));
        answers("one", true);
        read(None);
        answers("for the user", true);
        assert_eq!(texts(&c), ["one"]);
        // It goes on by itself when a job is done.
        answers("one, more", true);
        read(None);
        answers("for the user, and the end of one", false);
        assert_eq!(texts(&c), ["one", "one, more", "for the user, and the end of one"]);
        assert!(c.state.lock().awaiting.is_empty() && w.state.lock().working.is_empty());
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
