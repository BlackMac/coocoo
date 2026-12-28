//! What belongs to the Improver (`improver.*`): its settings, findings, posts and the user's orders.
//! All of it is stored in one directory of the host it runs on. Ids are random and places name their
//! host, so nothing in it depends on which host that is.

use serde::{Deserialize, Serialize};

use crate::types::{FleetHost, FleetRole};

/// What the Improver may do about what it finds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ImproverMode {
    /// Only put cards into the inbox of the project concerned.
    #[default]
    Suggest,
    /// Also hand out what is small, reversible and tested.
    Arrange,
}

/// `<data_dir>/improver/home.json`: what stays when it is switched off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImproverHome {
    /// Its own project, made when it was first switched on. The times of its rounds are its
    /// coordinator's ([`crate::Coordinator`]).
    pub project_id: String,
    pub mode: ImproverMode,
    /// Every agent that was the Improver, the latest last (for its costs).
    pub agent_ids: Vec<String>,
    /// The latest round that started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<ImproverRound>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seat: Option<ImproverSeat>,
    /// Where the user wants it: [`AUTOMATIC`] or a host id; `None`: where it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// When it came to this host from another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_at: Option<i64>,
    /// The move that brought it, so that one told twice happens once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrival: Option<String>,
    /// The host it goes to as soon as its work is done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<ImproverNext>,
    /// When the user looks at its feed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visit: Option<ImproverVisit>,
    /// It went to another host, with all that belongs to it; its project and chats stay here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
}

/// The user's latest visit to the feed, on whatever device: looking at it again within half an hour
/// is the same one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImproverVisit {
    pub start: i64,
    pub last: i64,
    /// When the one before ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<i64>,
}

/// [`ImproverHome::host`] when Coocoo picks the host.
pub const AUTOMATIC: &str = "auto";

/// Which one of the hosts that had this Improver has it: the highest [`Self::rank`]. Everything
/// that starts it on a host raises `term`, so one that was out of reach meanwhile learns that it is
/// not the Improver any more.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImproverSeat {
    /// Of this Improver, from its first start; another one has another.
    pub line: String,
    pub term: u32,
}

impl ImproverSeat {
    /// Whether it, on `host`, goes before `other` on `other_host`. Never for two Improvers that
    /// have nothing to do with each other: those are the user's to settle.
    pub fn outranks(&self, host: &str, other: &ImproverSeat, other_host: &str) -> bool {
        self.line == other.line && (self.term, host) > (other.term, other_host)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImproverNext {
    pub host_id: String,
    pub host_name: String,
    /// One sentence.
    pub why: String,
    /// Settings that wait for the move, as the new host's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImproverRound {
    pub at: i64,
    /// `None` while it runs (or when it was cut off).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<i64>,
}

/// `improver.get`: the Improver this host follows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImproverState {
    /// With `mode`; `None`: switched off (or on a host this one does not know).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<FleetRole>,
    /// The linked hosts, on its own host.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<FleetHost>,
    /// On the host it runs on or ran on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<ImproverHome>,
    /// It is between two hosts, seen from the one it leaves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moving: Option<ImproverMove>,
    /// When this host got its copy of what belongs to an Improver elsewhere: it can take over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_at: Option<i64>,
    /// Posts it has here, and those the user has not seen on any device.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub posts: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unseen: usize,
}

#[allow(clippy::trivially_copy_pass_by_ref, reason = "serde hands a reference")]
fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImproverMove {
    pub host_id: String,
    pub host_name: String,
    pub state: ImproverMoveState,
    /// What keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ImproverMoveState {
    /// It works on until its current work is done.
    Waiting,
    /// It ended here and has not started there yet: it pauses.
    Paused,
    /// Another host took over; what this one has goes there.
    Returning,
}

/// `improver.hosts`: where the Improver can run.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImproverHosts {
    pub hosts: Vec<ImproverHost>,
    /// What [`AUTOMATIC`] comes to now; `None`: no host is available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automatic: Option<HostChoice>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImproverHost {
    pub host_id: String,
    pub name: String,
    /// Why it cannot run there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
    /// The measured values, in a few words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostChoice {
    pub host_id: String,
    pub host_name: String,
    /// One sentence with the measured values.
    pub why: String,
}

/// Where something was noticed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImproverPlace {
    /// `None`: every host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    /// Name at that time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
}

/// A measured value and how somebody else gets it again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Measure {
    pub value: String,
    pub source: String,
    /// The time it covers, e.g. `2026-12-11 to 2026-12-24`.
    pub period: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FindingState {
    /// Noticed and measured; nothing is being changed.
    Open,
    /// A change is under way or its effect is awaited: at most two at a time.
    Running,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FindingResult {
    Helped,
    DidNotHelp,
    TakenBack,
    /// Closed without a change of its own (settled by itself, a mistake, not worth it).
    Dropped,
}

/// Who got the work of a finding (`coocoo_send` or `coocoo_spawn` with it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandedOut {
    pub host_id: String,
    pub agent_id: String,
    pub at: i64,
    /// When its final report came.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FindingNote {
    pub at: i64,
    pub text: String,
}

/// Something the Improver noticed, what was changed about it and whether that helped (also the
/// payload of `improver.finding`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub id: String,
    pub at: i64,
    pub updated_at: i64,
    pub state: FindingState,
    /// What was noticed.
    pub text: String,
    pub place: ImproverPlace,
    /// The starting value.
    pub before: Measure,
    /// From `Running` on: what is changed, who carries it out and when to measure again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub handed_out: Vec<HandedOut>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<FindingResult>,
    /// The value afterwards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Measure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<FindingNote>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ImproverPostKind {
    Finding,
    Order,
    Result,
    Question,
}

/// The one number of a post.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PostMetric {
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    pub label: String,
}

/// The user's reaction to a post.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Reaction {
    More,
    Less,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RuleState {
    /// Waits for the user.
    Proposed,
    /// In force while the Improver is on; one at most.
    Accepted,
    Declined,
    /// It was in force until the user ended it or accepted another one.
    Ended,
}

/// A rule for all agents that the Improver proposes and only the user puts in force.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostRule {
    /// Word for word what the agents get.
    pub text: String,
    pub state: RuleState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<i64>,
}

/// A post of the Improver for the user (also the payload of `improver.post`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImproverPost {
    pub id: String,
    pub at: i64,
    pub kind: ImproverPostKind,
    pub title: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metric: Option<PostMetric>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<ImproverPlace>,
    /// Markdown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
    /// The earlier post this one continues.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follows: Option<String>,
    /// The finding it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<PostRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reaction: Option<Reaction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reacted_at: Option<i64>,
    /// When the user first saw it, on any device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_at: Option<i64>,
}

/// `improver.feed`: what the user reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImproverFeed {
    /// The latest first.
    pub posts: Vec<ImproverPost>,
    /// How many older ones there are.
    pub older: usize,
    /// Ids of posts that are new in this visit.
    pub new: Vec<String>,
    /// When the user looked last before that; `None`: never.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
    /// Earlier posts that some of `posts` go on with and that are not among them.
    pub earlier: Vec<EarlierPost>,
    /// The open ones first, each group with the latest first.
    pub orders: Vec<ImproverOrder>,
    /// Of all, how many are not in `orders`.
    pub more_orders: usize,
    /// From this host's copy of what is on another one, which cannot be changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<FeedCopy>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EarlierPost {
    pub id: String,
    pub at: i64,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedCopy {
    pub host_id: String,
    pub host_name: String,
    pub at: i64,
}

/// What the user asked the Improver for in its feed (also the payload of `improver.order`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImproverOrder {
    pub id: String,
    pub at: i64,
    pub text: String,
    /// The post it was written under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post: Option<String>,
    /// When it reached the Improver in its chat or on a round.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken_at: Option<i64>,
    /// What came of it; `None` while it is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_at: Option<i64>,
}

/// API-equivalent dollars of the Improver and the agents it started.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImproverCost {
    pub own: f64,
    pub agents: f64,
    /// How many agents that are.
    pub agent_count: usize,
}

/// `improver.costs`: what is known now. Adding it up may take a minute, which nobody waits for.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImproverCosts {
    /// When it was added up; `None`: not yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
    /// It is being added up; ask again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refreshing: bool,
    /// Of all agents on all hosts, since the caller's midnight and in 30 days; `None`: unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub today: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all30: Option<f64>,
    /// An estimate, in 30 days: what coordinators (`own`) and the agents they started then used
    /// from getting an order of the Improver until they reported back.
    pub orders: ImproverCost,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<ImproverRound>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_round: Option<ImproverCost>,
    pub days30: ImproverCost,
    /// Hosts whose part is missing or may be out of date, with the reason.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
}
