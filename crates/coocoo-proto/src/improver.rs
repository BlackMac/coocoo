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
    pub reaction: Option<Reaction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reacted_at: Option<i64>,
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

/// `improver.costs`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImproverCosts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<ImproverRound>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_round: Option<ImproverCost>,
    pub days30: ImproverCost,
    /// Hosts whose part is missing or may be out of date, with the reason.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
}
