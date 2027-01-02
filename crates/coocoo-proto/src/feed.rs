//! The Feed (`feed.*`): what is finished in the projects of a host, told by the agents that did it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::AgentRef;

/// When finished work counts as there, per project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FeedRule {
    /// It is in the main branch, the remote's if there is one.
    Merged,
    /// A published GitHub release that is no pre-release has it.
    Released,
    /// It runs where it is used, which whoever delivers it checks and reports.
    Live,
    /// Its agent says so.
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FeedKind {
    /// Something new or clearly different: a post.
    Feature,
    /// A fix or polish: a line.
    Small,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedTable {
    pub head: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedImage {
    /// The key for `feed.image`.
    pub name: String,
    pub alt: String,
    pub width: u32,
    pub height: u32,
}

/// What the user said about an entry, for the project's coordinator. All texts are plain text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedComment {
    pub id: String,
    pub at: i64,
    pub text: String,
    /// Who got it: the project's coordinator, without one the agent that wrote the entry.
    pub to: AgentRef,
    /// Nobody was there to take it when it was to be delivered.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub undelivered: bool,
    /// The oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replies: Vec<FeedReply>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedReply {
    pub id: String,
    pub at: i64,
    pub text: String,
    pub by: AgentRef,
    /// The user saw it, on any device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_at: Option<i64>,
}

/// One finished thing. All texts but the comments are an agent's, plain text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedEntry {
    pub id: String,
    pub host_id: String,
    pub project_id: String,
    /// Kept with it: the project may be gone.
    pub project_name: String,
    pub kind: FeedKind,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<FeedTable>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<FeedImage>,
    /// Since when it is there (Unix ms); while it waits, since when it does.
    pub at: i64,
    /// By which rule it came.
    pub by: FeedRule,
    /// What shows it: `#12`, a version.
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The change itself, the same on every host: the address of its pull request, else the commit
    /// that brought it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<String>,
    /// The user saw it, on any device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken_back_at: Option<i64>,
    /// The oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<FeedComment>,
}

impl FeedEntry {
    /// Title, text and table.
    pub fn each_text(&mut self, change: impl FnMut(&mut String)) {
        let cells = self.table.iter_mut().flat_map(|t| t.head.iter_mut().chain(t.rows.iter_mut().flatten()));
        [&mut self.title].into_iter().chain(&mut self.text).chain(cells).for_each(change);
    }
}

/// Result of `feed.list`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedPage {
    /// What is there, the latest first: the first `limit`, and those with a reply that is new.
    pub entries: Vec<FeedEntry>,
    /// Entries not among them.
    pub older: usize,
    /// New in this visit: ids of entries and of replies.
    pub new: Vec<String>,
    /// Posts (not small changes) the user has not seen.
    pub unseen: usize,
    /// Replies to comments the user has not seen.
    #[serde(default)]
    pub replies: usize,
    /// Who gets a comment, by entry; an entry without one has nobody to take it. Hosts up to
    /// 0.31 send none of this and take no comments.
    #[serde(default)]
    pub to: BTreeMap<String, AgentRef>,
    /// Entries can be moved to another project (`feed.move`); hosts up to 0.33 cannot.
    #[serde(default)]
    pub moves: bool,
}

/// The rule of a project (`feed.projects`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedProject {
    pub project_id: String,
    pub rule: FeedRule,
    /// What Coocoo takes by itself, and why.
    pub suggested: FeedRule,
    pub why: String,
}

/// Where a change stands (`git.landed`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Landing {
    pub id: String,
    /// The commit that brought it into the main branch (`git.landed` with `target`: into that
    /// commit); absent: it is not in there, or was reverted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// It was in there and is not any more.
    pub reverted: bool,
    /// When its pull request was merged (Unix ms).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merged_at: Option<i64>,
    /// Its pull request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr: Option<String>,
    /// That was closed without a merge.
    pub dropped: bool,
    /// The first release that has it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release: Option<FeedRelease>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedRelease {
    pub version: String,
    pub url: String,
}

/// The user's latest visit to a feed (this one or the Improver's), on whatever device: looking at it again within half an hour
/// is the same one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedVisit {
    pub start: i64,
    pub last: i64,
    /// When the one before ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<i64>,
}

impl FeedVisit {
    const GAP: i64 = 30 * 60_000;

    /// The user looks now, after `latest`.
    pub fn look(latest: Option<Self>, now: i64) -> Self {
        match latest {
            Some(visit) if visit.is_on(now) => Self { last: now, ..visit },
            earlier => Self { start: now, last: now, before: earlier.map(|v| v.last) },
        }
    }

    pub fn is_on(&self, now: i64) -> bool {
        now - self.last < Self::GAP
    }

    /// Whether something is new to the user: they have not seen it, or first saw it in the visit
    /// that is going on.
    pub fn is_new(latest: Option<Self>, seen_at: Option<i64>, now: i64) -> bool {
        seen_at.is_none_or(|at| latest.is_some_and(|v| v.is_on(now) && at >= v.start))
    }
}
