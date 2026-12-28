use serde::{Deserialize, Serialize};

use crate::AgentRef;

/// Why a page runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PageKind {
    /// An agent put it there to be looked at.
    Preview,
    /// It belongs to a project and runs all the time.
    App,
}

/// From where the address of a page opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PageReach {
    /// Only on the host itself.
    Host,
    /// In its network.
    Home,
    Anywhere,
}

/// Something that runs on a host and can be looked at in a browser (`pages.*`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningPage {
    pub id: String,
    pub host_id: String,
    pub project_id: String,
    pub project_name: String,
    /// In plain words by its agent, else the title of the page.
    pub name: String,
    pub url: String,
    pub kind: PageKind,
    pub reach: PageReach,
    pub since: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentRef>,
    /// Runs for long although its agent is finished.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub forgotten: bool,
    /// When the picture of it was taken (`pages.image`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<i64>,
}
