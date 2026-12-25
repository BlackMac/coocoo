//! `intro.*`: whether it is time to introduce a feature to the user, asked on every host. What was
//! shown is kept by `coocoo_agents`; what an introduction says is the feature's and the UI's.

use std::sync::Arc;
use std::time::Duration;

use coocoo_proto::error::{ok, params};
use coocoo_proto::util::now_ms;
use coocoo_proto::{ApiError, ApiResult};
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::App;

/// How long a linked host may take to say what it knows.
const ASK: Duration = Duration::from_secs(5);
/// Linked hosts have this long after a start until they count as offline.
const LINKING: Duration = Duration::from_secs(20);

/// `intro.part`: what one host knows.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IntroPart {
    /// It was introduced there, or needs no introduction.
    seen: bool,
    /// Coocoo is not new there.
    settled: bool,
    /// ms that questions waited for the user.
    pub waits: Vec<u64>,
}

/// `intro.due`.
#[derive(Default, Serialize)]
pub(crate) struct Due {
    due: bool,
    /// Ask again soon: a linked host may still come.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    wait: bool,
}

#[derive(Serialize, Deserialize)]
struct NameParams {
    name: String,
}

impl App {
    pub(crate) async fn intro_method(self: &Arc<Self>, method: &str, p: Value) -> ApiResult<Value> {
        if method == "intro.tell" {
            return self.agents.intro_told(p);
        }
        let NameParams { name } = params(p)?;
        match method {
            "intro.due" => ok(self.intro_due(&name).await),
            "intro.part" => ok(self.intro_part(&name).await?),
            "intro.show" => self.agents.intro_show(&name),
            _ => Err(ApiError::unknown_method(method)),
        }
    }

    async fn intro_part(self: &Arc<Self>, name: &str) -> ApiResult<IntroPart> {
        let (insights, agents) = (self.insights.clone(), self.agents.summaries());
        let (settled, waits) = tokio::task::spawn_blocking(move || insights.intro(&agents, now_ms())).await.map_err(ApiError::internal)?;
        Ok(IntroPart { seen: self.agents.intro_seen(name), settled, waits })
    }

    /// This host's part and those of the linked hosts that can say, with their names, and whether
    /// one is offline.
    pub(crate) async fn intro_parts(self: &Arc<Self>, name: &str) -> (Vec<(String, IntroPart)>, bool) {
        let peers = self.peers.read().clone();
        let offline = peers.iter().any(|p| !p.info().online);
        let ask = peers.into_iter().filter(|p| p.info().online).map(|peer| async move {
            let answer = tokio::time::timeout(ASK, peer.request("intro.part", json!({ "name": name }))).await.ok()?.ok()?;
            Some((peer.info().name, serde_json::from_str(answer.get()).ok()?))
        });
        let (mine, theirs) = tokio::join!(self.intro_part(name), join_all(ask));
        let host = self.config.lock().name.clone();
        (mine.ok().map(|part| (host, part)).into_iter().chain(theirs.into_iter().flatten()).collect(), offline)
    }

    async fn intro_due(self: &Arc<Self>, name: &str) -> Due {
        if self.agents.intro_seen(name) {
            return Due::default();
        }
        let (parts, offline) = self.intro_parts(name).await;
        if parts.iter().any(|(_, p)| p.seen) {
            if let Err(err) = self.agents.intro_shown(name) {
                tracing::warn!(%err, "could not keep that an introduction was shown");
            }
            return Due::default();
        }
        if offline && self.started.elapsed() < LINKING {
            return Due { due: false, wait: true };
        }
        Due { due: parts.iter().any(|(_, p)| p.settled), wait: false }
    }

}
