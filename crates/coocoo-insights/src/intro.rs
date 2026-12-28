//! What the Improver would say, from the user's own numbers: the example with which it is
//! introduced. Counted, not written by a model; [`example`] has the rules for when a number says
//! enough to be shown.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashSet};

use coocoo_proto::AgentSummary;
use coocoo_proto::insights::Actor;
use serde::{Deserialize, Serialize};

use crate::Insights;
use crate::tools::{Counts, ToolErrors};

const DAY: i64 = 86_400_000;
/// The example is about this many days.
pub const DAYS: i64 = 30;
/// The tools a user understands without knowing them. A shell command that "fails" often did what
/// it should.
const TOOLS: &[&str] = &["edit", "write", "read", "grep"];
const MIN_CALLS: u64 = 200;
/// Percentage points between two versions, and of calls that fail without a change.
const MIN_POINTS: f64 = 5.0;
const MIN_ANSWERS: usize = 20;
const LONG_WAIT: u64 = 15 * 60_000;
const MIN_LONG: usize = 3;
/// A host is not new any more after this many days, with work on this many.
const SETTLED: i64 = 7;
const WORKED: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rate {
    pub errors: u64,
    pub calls: u64,
}

impl Rate {
    fn add(&mut self, c: Counts) {
        self.errors += c.errors;
        self.calls += c.calls;
    }
    fn percent(self) -> f64 {
        self.errors as f64 * 100.0 / self.calls.max(1) as f64
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Example {
    /// Calls of a tool that failed; `before`: with the same model before an update of omp.
    Tool {
        tool: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<Rate>,
        now: Rate,
    },
    /// Questions that waited for the user's answer (ms).
    Waits { answered: usize, long: usize, median: u64, longest: u64 },
}

/// The numeric parts of a version, for its order.
fn order(version: &str) -> Option<Vec<u64>> {
    version.split(['.', '-', '+']).map_while(|p| p.parse().ok()).map(Some).collect::<Option<Vec<_>>>().filter(|v| !v.is_empty())
}

/// How surely two rates differ (two-proportion z).
fn sureness(a: Rate, b: Rate) -> f64 {
    let (n, m) = (a.calls as f64, b.calls as f64);
    let all = (a.errors + b.errors) as f64 / (n + m);
    (a.percent() - b.percent()).abs() / 100.0 / (all * (1.0 - all) * (1.0 / n + 1.0 / m)).sqrt().max(f64::EPSILON)
}

/// The first that says enough: a tool that fails clearly more or less often since an update of omp,
/// one that fails often, questions that waited long.
pub fn example(rows: &[ToolErrors], waits: &[u64]) -> Option<Example> {
    let known = |r: &&ToolErrors| TOOLS.contains(&r.tool.as_str()) && r.now.calls > 0;
    let mut models: BTreeMap<(&str, &str), BTreeMap<Vec<u64>, Rate>> = BTreeMap::new();
    let mut tools: BTreeMap<&str, Rate> = BTreeMap::new();
    let none = Rate { errors: 0, calls: 0 };
    for r in rows.iter().filter(known) {
        tools.entry(&r.tool).or_insert(none).add(r.now);
        if let Some(version) = order(&r.version) {
            models.entry((&r.tool, &r.model)).or_default().entry(version).or_insert(none).add(r.now);
        }
    }
    let sum = |rates: &mut dyn Iterator<Item = &Rate>| rates.fold(none, |a, b| Rate { errors: a.errors + b.errors, calls: a.calls + b.calls });
    let mut changes = Vec::new();
    for ((tool, _), versions) in &models {
        for at in versions.keys().skip(1) {
            let (before, now) = (sum(&mut versions.range(..at.clone()).map(|(_, r)| r)), sum(&mut versions.range(at.clone()..).map(|(_, r)| r)));
            let (b, n) = (before.percent(), now.percent());
            if before.calls.min(now.calls) >= MIN_CALLS && (b - n).abs() >= MIN_POINTS && b.max(n) >= 2.0 * b.min(n) {
                changes.push((sureness(before, now), *tool, before, now));
            }
        }
    }
    if let Some((_, tool, before, now)) = changes.into_iter().max_by(|a, b| a.0.total_cmp(&b.0)) {
        return Some(Example::Tool { tool: tool.to_owned(), before: Some(before), now });
    }
    let often = tools.into_iter().filter(|(_, r)| r.calls >= MIN_CALLS && r.percent() >= MIN_POINTS);
    if let Some((tool, now)) = often.max_by(|a, b| a.1.percent().total_cmp(&b.1.percent())) {
        return Some(Example::Tool { tool: tool.to_owned(), before: None, now });
    }
    let mut waits = waits.to_vec();
    waits.sort_unstable_by_key(|w| Reverse(*w));
    let long = waits.iter().take_while(|w| **w > LONG_WAIT).count();
    (waits.len() >= MIN_ANSWERS && long >= MIN_LONG).then(|| Example::Waits { answered: waits.len(), long, median: waits[waits.len() / 2], longest: waits[0] })
}

/// What introductions need of this host's history ([`Insights::intro`]).
#[derive(Default)]
pub struct Use {
    /// Coocoo is in use for a while: first agent, days with work.
    pub settled: bool,
    /// How long each question answered in the last [`DAYS`] days waited (ms).
    pub waits: Vec<u64>,
    /// Agents the user wrote to, whatever came of it.
    pub prompted: HashSet<String>,
    /// Agents nobody started by hand: a schedule did, or another agent.
    pub automatic: HashSet<String>,
}

impl Insights {
    /// Blocking.
    pub fn intro(&self, live: &[AgentSummary], now: i64) -> Use {
        let created = self.ledger.agents().into_iter().map(|a| a.created_at).chain(live.iter().map(|a| a.created_at));
        let mut at: Vec<i64> = created.collect();
        let first = at.iter().min().copied();
        at.extend(live.iter().map(|a| a.last_activity_at));
        let events = self.log.read_kinds(now - 90 * DAY, now + 1, Some(&["agents.prompt", "request.answer", "agent.created"]));
        at.extend(events.iter().filter(|e| e.kind != "agent.created").map(|e| e.ts));
        let days: HashSet<i64> = at.into_iter().map(|at| at.div_euclid(DAY)).collect();
        let settled = first.is_some_and(|first| first <= now - SETTLED * DAY) && days.len() >= WORKED;
        let waits = events.iter().filter(|e| e.kind == "request.answer" && e.ts >= now - DAYS * DAY).filter_map(|e| u64::try_from(e.ms?).ok()).collect();
        let (mut prompted, mut automatic) = (HashSet::new(), HashSet::new());
        for e in events {
            match (e.kind.as_str(), e.agent_id) {
                ("agents.prompt", Some(id)) if e.actor == Actor::User => prompted.insert(id),
                ("agent.created", Some(id)) if !matches!(e.meta.get("source").and_then(|s| s.as_str()), None | Some("user" | "card")) => automatic.insert(id),
                _ => continue,
            };
        }
        Use { settled, waits, prompted, automatic }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(tool: &str, model: &str, version: &str, errors: u64, calls: u64) -> ToolErrors {
        ToolErrors { tool: tool.into(), model: model.into(), version: version.into(), now: Counts { calls, errors, cancelled: 0 }, ..ToolErrors::default() }
    }

    #[test]
    fn a_change_counts_only_with_the_same_model_and_enough_calls() {
        let rows = [
            row("edit", "a", "19.1.1", 240, 1200),
            row("edit", "a", "19.8.10", 5, 220),
            row("edit", "a", "19.8.9", 3, 180),
            // Another model fails more often: no matter for the comparison.
            row("edit", "b", "19.8.10", 90, 190),
            row("bash", "a", "19.1.1", 900, 1000),
            row("bash", "a", "19.8.9", 0, 1000),
        ];
        let Some(Example::Tool { tool, before, now }) = example(&rows, &[]) else { panic!() };
        // 19.8.10 is later than 19.8.9.
        assert_eq!((tool.as_str(), before, now), ("edit", Some(Rate { errors: 240, calls: 1200 }), Rate { errors: 8, calls: 400 }));

        // Too few on one side, too small a change, two models: the rate as a whole, or nothing.
        let few = [row("edit", "a", "1.0", 60, 300), row("edit", "a", "2.0", 0, 199)];
        assert_eq!(example(&few, &[]), Some(Example::Tool { tool: "edit".into(), before: None, now: Rate { errors: 60, calls: 499 } }));
        assert_eq!(example(&[row("edit", "a", "1.0", 24, 600), row("edit", "a", "2.0", 0, 600)], &[]), None);
        assert_eq!(example(&[row("read", "a", "1.0", 24, 300), row("read", "b", "2.0", 0, 300)], &[]), None);
        assert_eq!(example(&[row("edit", "a", "unknown", 90, 199)], &[]), None);
        // Worse since an update is one too.
        let worse = [row("read", "a", "1.0", 0, 200), row("read", "a", "2.0", 20, 200)];
        assert!(matches!(example(&worse, &[]), Some(Example::Tool { before: Some(b), .. }) if b.errors == 0));
    }

    #[test]
    fn long_waits_are_the_second_choice() {
        let mut waits = vec![60_000; 18];
        waits.extend([LONG_WAIT, LONG_WAIT + 1, LONG_WAIT + 2]);
        assert_eq!(example(&[], &waits), None, "two are too few");
        waits.push(8 * 3_600_000);
        let found = example(&[row("edit", "a", "1.0", 1, 900)], &waits);
        assert_eq!(found, Some(Example::Waits { answered: 22, long: 3, median: 60_000, longest: 28_800_000 }));
        assert_eq!(example(&[], &[u64::MAX; 19]), None);
    }
}
