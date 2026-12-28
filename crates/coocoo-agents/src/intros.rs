//! Introductions of features, by name: each is shown to the user once, not once per device or host,
//! at most one in [`WEEK`], and none while they are switched off. Every host keeps this by itself and
//! tells the linked ones, an offline one with the next link.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use coocoo_proto::error::{ok, params};
use coocoo_proto::util::{now_ms, read_json, write_json_atomic};
use coocoo_proto::{ApiError, ApiResult, HostInfo};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Agents;

pub const IMPROVER: &str = "improver";
/// Of a project.
pub const COORDINATOR: &str = "coordinator";
/// More than there will ever be; names come from linked hosts too, also newer ones.
const MAX: usize = 100;
/// ms between two introductions.
const WEEK: i64 = 7 * 86_400_000;

/// What holds for all introductions; the later one of two hosts counts.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Rules {
    /// When one was last shown (Unix ms); not when a feature turned out to be in use.
    #[serde(skip_serializing_if = "Option::is_none")]
    last_shown: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    off: Option<Off>,
}

/// The user's switch, and when they last set it (Unix ms).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct Off {
    at: i64,
    value: bool,
}

/// `intro.tell`, both ways: the introductions the user needs no more, and the rules (an older host
/// knows none).
#[derive(Clone, Serialize, Deserialize)]
struct Told {
    seen: BTreeSet<String>,
    #[serde(flatten)]
    rules: Rules,
}

impl Told {
    /// Whether `other` has nothing to add.
    fn covers(&self, other: &Told) -> bool {
        other.seen.is_subset(&self.seen) && self.rules.last_shown >= other.rules.last_shown && self.rules.off >= other.rules.off
    }
}

#[derive(Clone, Default, PartialEq)]
struct Known {
    /// Name → when (Unix ms). In a file of its own, which older versions read too.
    seen: BTreeMap<String, i64>,
    rules: Rules,
}

impl Known {
    fn add<'a>(&mut self, names: impl IntoIterator<Item = &'a str>) {
        for name in names.into_iter().filter(|n| valid(n)) {
            if self.seen.len() < MAX {
                self.seen.entry(name.to_owned()).or_insert_with(now_ms);
            }
        }
    }
}

pub(crate) struct Intros {
    file: PathBuf,
    rules_file: PathBuf,
    known: parking_lot::Mutex<Known>,
    /// What the linked hosts knew when they were asked since they are online.
    told: parking_lot::Mutex<HashMap<String, Told>>,
}

fn valid(name: &str) -> bool {
    (1..=40).contains(&name.len()) && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn read<T: serde::de::DeserializeOwned>(file: &Path) -> Option<T> {
    read_json(file).unwrap_or_else(|err| {
        tracing::warn!(file = %file.display(), %err, "unreadable");
        None
    })
}

impl Intros {
    pub(crate) fn load(data_dir: &Path) -> Self {
        let (file, rules_file) = (data_dir.join("introductions.json"), data_dir.join("introduction-rules.json"));
        let seen: BTreeMap<String, i64> = read(&file).unwrap_or_default();
        let rules = read(&rules_file).unwrap_or_else(|| {
            // An earlier version kept only the names. Written at once: a name added from now on
            // may be that of a feature in use, which nobody was shown.
            let rules = Rules { last_shown: seen.values().max().copied(), off: None };
            if let Err(err) = write_json_atomic(&rules_file, &rules) {
                tracing::warn!(file = %rules_file.display(), %err, "could not be written");
            }
            rules
        });
        Self { file, rules_file, known: parking_lot::Mutex::new(Known { seen, rules }), told: parking_lot::Mutex::default() }
    }

    /// Change what is known and keep it; whether anything changed.
    fn change(&self, f: impl FnOnce(&mut Known)) -> ApiResult<bool> {
        let mut known = self.known.lock();
        let mut new = known.clone();
        f(&mut new);
        if new == *known {
            return Ok(false);
        }
        if new.rules != known.rules {
            write_json_atomic(&self.rules_file, &new.rules)?;
        }
        if new.seen != known.seen {
            write_json_atomic(&self.file, &new.seen)?;
        }
        *known = new;
        Ok(true)
    }

    /// Keep that the user needs no introduction of `name`; whether that is new.
    pub(crate) fn mark(&self, name: &str) -> ApiResult<bool> {
        self.change(|known| known.add([name]))
    }

    /// Whether none may be shown now, whatever it is about.
    fn rest(&self) -> bool {
        let known = self.known.lock();
        // A clock that was set back does not silence them for longer.
        known.rules.off.is_some_and(|o| o.value) || known.rules.last_shown.is_some_and(|at| (now_ms() - at).abs() < WEEK)
    }
}

impl Agents {
    /// Every introduction the user needs no more, as far as this host knows: also of what is or was
    /// in use.
    fn intros_seen(&self) -> BTreeSet<String> {
        let mut seen: BTreeSet<String> = self.intros.known.lock().seen.keys().cloned().collect();
        if self.improver_ever_on() {
            seen.insert(IMPROVER.to_owned());
        }
        if !seen.contains(COORDINATOR) && self.coordinator_in_use() {
            seen.insert(COORDINATOR.to_owned());
        }
        seen
    }

    /// Whether a project coordinator handed out work or was switched off, which is a decision too.
    fn coordinator_in_use(&self) -> bool {
        let mut on = HashSet::new();
        for c in self.coordinators.lock().iter().filter(|c| !self.is_improver_dir(&c.project_path)) {
            if !c.enabled {
                return true;
            }
            on.insert(c.agent_id.clone());
        }
        self.agents.read().values().any(|agent| agent.state.lock().summary.parent_id.as_ref().is_some_and(|id| on.contains(id)))
    }

    /// The project coordinators that are switched on, and whether each ever got a message.
    pub fn coordinators_on(&self) -> Vec<(String, bool)> {
        let on: Vec<String> = self.coordinators.lock().iter().filter(|c| c.enabled && !self.is_improver_dir(&c.project_path)).map(|c| c.agent_id.clone()).collect();
        on.into_iter().filter_map(|id| Some((self.get(&id).ok()?.state.lock().unused(), id))).map(|(unused, id)| (id, !unused)).collect()
    }

    fn intros_known(&self) -> Told {
        let seen = self.intros_seen();
        Told { seen, rules: self.intros.known.lock().rules.clone() }
    }

    pub fn intro_seen(&self, name: &str) -> bool {
        self.intros_seen().contains(name)
    }

    /// Whether no introduction may be shown now: switched off, or one was shown within a week.
    pub fn intros_rest(&self) -> bool {
        self.intros.rest()
    }

    /// Keep that the user has no need of `name`, here and on the linked hosts.
    pub fn intro_needless(self: &Arc<Self>, name: &str) {
        self.intros_changed(self.intros.mark(name));
    }

    fn intros_changed(self: &Arc<Self>, changed: ApiResult<bool>) {
        match changed {
            Ok(true) => {
                let me = self.clone();
                self.handle().spawn(async move {
                    let Ok((_, hosts)) = me.linked_hosts().await else { return };
                    for host in &hosts {
                        me.intros_tell(host).await;
                    }
                });
            }
            Ok(false) => {}
            Err(err) => tracing::warn!(%err, "could not keep what is known about introductions"),
        }
    }

    /// `intro.show`: the user's client shows it now; only the `first` one to ask does.
    pub fn intro_show(self: &Arc<Self>, name: &str) -> ApiResult<Value> {
        self.refuse_agent("showing an introduction")?;
        if !valid(name) {
            return Err(ApiError::invalid("`name`: 1 to 40 of a-z, 0-9 and -"));
        }
        // In use since it was due.
        if self.intro_seen(name) || self.intros.rest() {
            return Ok(json!({ "first": false }));
        }
        let mut first = false;
        self.intros.change(|known| {
            let shown = known.rules.last_shown;
            // Another device may have asked in between, for this one or another.
            first = !known.seen.contains_key(name) && shown.is_none_or(|at| (now_ms() - at).abs() >= WEEK);
            if first {
                known.add([name]);
                known.rules.last_shown = Some(now_ms());
            }
        })?;
        self.intros_changed(Ok(first));
        Ok(json!({ "first": first }))
    }

    /// `intro.settings`: the user's switch for all of them, on every linked host.
    pub fn intro_settings(self: &Arc<Self>, off: Option<bool>) -> ApiResult<Value> {
        if let Some(value) = off {
            self.refuse_agent("switching introductions on or off")?;
            let changed = self.intros.change(|known| {
                if known.rules.off.is_some_and(|o| o.value) != value {
                    let at = known.rules.off.map_or(0, |o| o.at + 1).max(now_ms());
                    known.rules.off = Some(Off { at, value });
                }
            })?;
            self.intros_changed(Ok(changed));
        }
        Ok(json!({ "off": self.intros.known.lock().rules.off.is_some_and(|o| o.value) }))
    }

    /// What a linked host knows counts here too.
    fn intros_learn(self: &Arc<Self>, theirs: Told) {
        self.intros_changed(self.intros.change(|known| {
            known.add(theirs.seen.iter().map(String::as_str));
            // By its clock, which may be ahead.
            known.rules.last_shown = known.rules.last_shown.max(theirs.rules.last_shown.map(|at| at.min(now_ms())));
            known.rules.off = known.rules.off.max(theirs.rules.off);
        }));
    }

    /// `intro.tell` of a linked host's daemon.
    pub fn intro_told(self: &Arc<Self>, p: Value) -> ApiResult<Value> {
        let peer = self.calling_peer()?;
        let theirs: Told = params(p)?;
        self.intros.told.lock().insert(peer, theirs.clone());
        self.intros_learn(theirs);
        ok(self.intros_known())
    }

    /// The link to `host` changed, or this host knows more: tell it, and learn what it knows. An
    /// older one knows neither.
    pub(crate) async fn intros_tell(self: &Arc<Self>, host: &HostInfo) {
        if !host.online {
            self.intros.told.lock().remove(&host.id);
            return;
        }
        let ours = self.intros_known();
        if self.intros.told.lock().get(&host.id).is_some_and(|theirs| theirs.covers(&ours)) {
            return;
        }
        let Ok(orch) = self.orch() else { return };
        let answer = orch.call(Some(host.id.clone()), "intro.tell".to_owned(), json!(ours)).await;
        let Ok(theirs) = answer.and_then(|a| serde_json::from_value::<Told>(a).map_err(ApiError::from)) else { return };
        self.intros.told.lock().insert(host.id.clone(), theirs.clone());
        self.intros_learn(theirs);
    }
}
