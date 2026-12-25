//! Introductions of features, by name: each is shown to the user once, not once per device or host.
//! Every host keeps the names by itself and tells the linked ones, an offline one with the next link.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use coocoo_proto::error::{ok, params};
use coocoo_proto::util::{now_ms, read_json, write_json_atomic};
use coocoo_proto::{ApiError, ApiResult, HostInfo};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Agents;

pub const IMPROVER: &str = "improver";
/// More than there will ever be; names come from linked hosts too, also newer ones.
const MAX: usize = 100;

/// `intro.tell`, both ways: the introductions that were shown.
#[derive(Serialize, Deserialize)]
struct Told {
    seen: BTreeSet<String>,
}

pub(crate) struct Intros {
    file: PathBuf,
    /// Name → when (Unix ms).
    seen: parking_lot::Mutex<BTreeMap<String, i64>>,
    /// What the linked hosts knew when they were asked since they are online.
    told: parking_lot::Mutex<HashMap<String, BTreeSet<String>>>,
}

fn valid(name: &str) -> bool {
    (1..=40).contains(&name.len()) && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

impl Intros {
    pub(crate) fn load(data_dir: &Path) -> Self {
        let file = data_dir.join("introductions.json");
        let seen = read_json(&file).unwrap_or_else(|err| {
            tracing::warn!(file = %file.display(), %err, "unreadable");
            None
        });
        Self { seen: parking_lot::Mutex::new(seen.unwrap_or_default()), told: parking_lot::Mutex::default(), file }
    }

    /// Keep that `names` were shown; those that were not yet.
    pub(crate) fn mark<'a>(&self, names: impl IntoIterator<Item = &'a str>) -> ApiResult<usize> {
        let mut seen = self.seen.lock();
        let mut all = seen.clone();
        for name in names.into_iter().filter(|n| valid(n)) {
            if all.len() < MAX {
                all.entry(name.to_owned()).or_insert_with(now_ms);
            }
        }
        let new = all.len() - seen.len();
        if new > 0 {
            write_json_atomic(&self.file, &all)?;
            *seen = all;
        }
        Ok(new)
    }
}

impl Agents {
    /// Every introduction the user needs no more, as far as this host knows. The Improver's not
    /// either once it is or was on.
    fn intros_seen(&self) -> BTreeSet<String> {
        let mut seen: BTreeSet<String> = self.intros.seen.lock().keys().cloned().collect();
        if self.improver_ever_on() {
            seen.insert(IMPROVER.to_owned());
        }
        seen
    }

    pub fn intro_seen(&self, name: &str) -> bool {
        self.intros_seen().contains(name)
    }

    /// Keep that `name` is shown from now on, here and on the linked hosts. `false`: it was before.
    pub fn intro_shown(self: &Arc<Self>, name: &str) -> ApiResult<bool> {
        let before = self.intro_seen(name);
        self.intros_mark(&BTreeSet::from([name.to_owned()]))?;
        Ok(!before)
    }

    fn intros_mark(self: &Arc<Self>, names: &BTreeSet<String>) -> ApiResult<()> {
        if self.intros.mark(names.iter().map(String::as_str))? > 0 {
            let me = self.clone();
            self.handle().spawn(async move {
                let Ok((_, hosts)) = me.linked_hosts().await else { return };
                for host in &hosts {
                    me.intros_tell(host).await;
                }
            });
        }
        Ok(())
    }

    /// `intro.show`: the user's client shows it now; only the `first` one to ask does.
    pub fn intro_show(self: &Arc<Self>, name: &str) -> ApiResult<Value> {
        self.refuse_agent("showing an introduction")?;
        if !valid(name) {
            return Err(ApiError::invalid("`name`: 1 to 40 of a-z, 0-9 and -"));
        }
        Ok(json!({ "first": self.intro_shown(name)? }))
    }

    /// `intro.tell` of a linked host's daemon.
    pub fn intro_told(self: &Arc<Self>, p: Value) -> ApiResult<Value> {
        let peer = self.calling_peer()?;
        let Told { seen } = params(p)?;
        self.intros.told.lock().insert(peer, seen.clone());
        self.intros_mark(&seen)?;
        ok(Told { seen: self.intros_seen() })
    }

    /// The link to `host` changed, or this host knows more: tell it, and learn what it knows. An
    /// older one knows neither.
    pub(crate) async fn intros_tell(self: &Arc<Self>, host: &HostInfo) {
        if !host.online {
            self.intros.told.lock().remove(&host.id);
            return;
        }
        let seen = self.intros_seen();
        if self.intros.told.lock().get(&host.id).is_some_and(|theirs| seen.is_subset(theirs)) {
            return;
        }
        let Ok(orch) = self.orch() else { return };
        let answer = orch.call(Some(host.id.clone()), "intro.tell".to_owned(), json!(Told { seen })).await;
        let Ok(Told { seen }) = answer.and_then(|a| serde_json::from_value(a).map_err(ApiError::from)) else { return };
        self.intros.told.lock().insert(host.id.clone(), seen.clone());
        if let Err(err) = self.intros_mark(&seen) {
            tracing::warn!(%err, "could not keep which introductions were shown");
        }
    }
}
