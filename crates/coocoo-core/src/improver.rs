//! What the Improver costs (`improver.costs`), from the usage statistics of every linked host. What
//! coordinators spend on its orders cannot be told apart from their other work: an estimate, all they
//! used from getting an order until they reported back.
//!
//! `improver.example`: with what it is introduced, from the user's own numbers.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use coocoo_agents::intros::IMPROVER;
use coocoo_agents::{Spending, descends};
use coocoo_insights::intro::{self, DAYS};
use coocoo_insights::{AgentRow, HostSource, Query, UsageReport};
use coocoo_proto::error::params;
use coocoo_proto::util::now_ms;
use coocoo_proto::{ApiResult, ImproverCost, ImproverCosts, ImproverRound};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::App;

const DAY: i64 = 86_400_000;
const DAYS_30: i64 = 30 * DAY;
/// Numbers this young are not added up again.
const FRESH: i64 = 10 * 60_000;

/// The cost of the agents `roots` and, of those they started, the ones `wanted`.
fn cost(rows: &[AgentRow], roots: &[String], parents: &HashMap<&str, &str>, wanted: impl Fn(&AgentRow) -> bool) -> ImproverCost {
    let mut cost = ImproverCost::default();
    for row in rows {
        if roots.contains(&row.id) {
            cost.own += row.cost.total;
        } else if wanted(row) && descends(&row.id, roots, parents) {
            cost.agents += row.cost.total;
            cost.agent_count += 1;
        }
    }
    cost
}

fn missing(hosts: &[HostSource]) -> Vec<String> {
    hosts.iter().filter_map(|h| Some(format!("{}: {}", h.name, h.error.as_ref().or(h.stats_error.as_ref())?))).collect()
}

/// Spans of time, sorted, those that overlap as one.
fn merged(mut spans: Vec<(i64, i64)>) -> Vec<(i64, i64)> {
    spans.retain(|(from, to)| from < to);
    spans.sort_unstable();
    let mut all: Vec<(i64, i64)> = Vec::new();
    for (from, to) in spans {
        match all.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => all.push((from, to)),
        }
    }
    all
}

/// The numbers of the latest call, and whether newer ones are on their way.
#[derive(Default)]
pub(crate) struct Costs {
    /// Midnight of whoever asked.
    today: i64,
    known: Option<ImproverCosts>,
    running: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CostsParams {
    /// Unix ms of the caller's last midnight.
    today: Option<i64>,
}

#[derive(Clone, Serialize)]
struct Found {
    #[serde(flatten)]
    example: intro::Example,
    /// Names of the hosts it is about.
    hosts: Vec<String>,
    days: i64,
}

/// `improver.example`.
#[derive(Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Example {
    /// Absent: the numbers do not say enough, or are not counted yet (`pending`).
    #[serde(skip_serializing_if = "Option::is_none")]
    example: Option<Found>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pending: bool,
    #[serde(skip)]
    counted: bool,
}

impl App {
    /// `improver.costs`: what is known, at once; older than [`FRESH`] it is added up anew behind it.
    pub(crate) fn improver_costs(self: &Arc<Self>, p: Value) -> ApiResult<ImproverCosts> {
        let CostsParams { today } = params(if p.is_null() { json!({}) } else { p })?;
        let now = now_ms();
        let today = today.filter(|t| (now - DAY..=now).contains(t)).unwrap_or(now - now.rem_euclid(DAY));
        let mut costs = self.improver_costs.lock();
        let mut known = costs.known.clone().unwrap_or_default();
        if costs.today != today {
            known.today = None;
        }
        let fresh = costs.today == today && known.at.is_some_and(|at| now - at < FRESH);
        if !fresh && !costs.running {
            costs.running = true;
            let app = self.clone();
            tokio::spawn(async move {
                let added = app.add_up(today).await;
                *app.improver_costs.lock() = Costs { today, known: Some(added), running: false };
            });
        }
        known.refreshing = costs.running;
        Ok(known)
    }

    /// The last 30 days, and the last round: what it used while it ran, with all that the agents
    /// it started then used until now.
    async fn add_up(self: &Arc<Self>, today: i64) -> ImproverCosts {
        let now = now_ms();
        let query = |from: i64, to: i64| Query { from, to, tz_offset: 0, project: None, model: None, tool: None, hosts: None, local_only: false, compare: false };
        let month = self.usage(query(now - DAYS_30, now)).await;
        let day = self.usage(query(today, now)).await;
        // A host without omp's statistics answers with zeros.
        let total = |r: &UsageReport| r.hosts.iter().any(|h| h.ok && h.schema.is_some()).then_some(r.totals.cost.total);
        let mut costs = ImproverCosts { at: Some(now), today: total(&day), all30: total(&month), missing: missing(&month.hosts), ..ImproverCosts::default() };
        let Some(Spending { agent_ids: roots, round, moved_at, orders }) = self.agents.improver_spending() else { return costs };
        let known = self.agents.summaries();
        let parents: HashMap<&str, &str> = known
            .iter()
            .filter_map(|a| Some((a.id.as_str(), a.parent_id.as_deref()?)))
            .chain(month.agents.iter().filter_map(|a| Some((a.id.as_str(), a.parent_id.as_deref()?))))
            .collect();
        costs.days30 = cost(&month.agents, &roots, &parents, |_| true);
        costs.round = round.filter(|r| r.at > now - DAYS_30);
        if let Some(ImproverRound { at, ended_at }) = costs.round {
            let end = ended_at.unwrap_or(now);
            // It runs on this host, unless that round was before it came here.
            let hosts = moved_at.is_none_or(|moved| moved <= at).then(|| vec![self.host_id.clone()]);
            let during = self.usage(Query { hosts, ..query(at, end) }).await;
            let own = cost(&during.agents, &roots, &parents, |_| false).own;
            costs.last_round = Some(ImproverCost { own, ..cost(&month.agents, &roots, &parents, |a| (at..=end).contains(&a.created_at)) });
        }

        // Its own agents are counted above.
        let mut spans: BTreeMap<(String, String), Vec<(i64, i64)>> = BTreeMap::new();
        for o in orders.into_iter().filter(|o| !descends(&o.agent_id, &roots, &parents)) {
            spans.entry((o.host_id, o.agent_id)).or_default().push((o.from.max(now - DAYS_30), o.to.unwrap_or(now)));
        }
        let mut started: HashSet<&str> = HashSet::new();
        for ((host, agent), spans) in spans {
            let root = [agent];
            for (from, to) in merged(spans) {
                let during = self.usage(Query { hosts: Some(vec![host.clone()]), ..query(from, to) }).await;
                costs.orders.own += cost(&during.agents, &root, &parents, |_| false).own;
                for a in month.agents.iter().filter(|a| (from..=to).contains(&a.created_at) && descends(&a.id, &root, &parents) && !descends(&a.id, &roots, &parents)) {
                    if started.insert(&a.id) {
                        costs.orders.agents += a.cost.total;
                        costs.orders.agent_count += 1;
                    }
                }
            }
        }
        costs
    }

    /// `improver.example`: what is known, at once; the first call has it counted.
    pub(crate) fn improver_example(self: &Arc<Self>) -> Example {
        let mut known = self.improver_example.lock();
        if !known.counted && !known.pending {
            known.pending = true;
            let app = self.clone();
            tokio::spawn(async move {
                let example = app.find_example().await;
                *app.improver_example.lock() = Example { example, pending: false, counted: true };
            });
        }
        known.clone()
    }

    async fn find_example(self: &Arc<Self>) -> Option<Found> {
        let to = now_ms();
        let query = Query { from: to - DAYS * 86_400_000, to, tz_offset: 0, project: None, model: None, tool: None, hosts: None, local_only: false, compare: false };
        let (parts, tools) = tokio::join!(self.intro_parts(IMPROVER), self.tool_report(query));
        let waits: Vec<u64> = parts.known.iter().flat_map(|(_, p)| &p.waits).copied().collect();
        let example = intro::example(&tools.rows, &waits)?;
        let hosts = match &example {
            intro::Example::Tool { tool, .. } => {
                let has = |id: &str| tools.rows.iter().any(|r| r.host == id && r.tool == *tool && r.now.calls > 0);
                tools.hosts.into_iter().filter(|h| has(&h.host_id)).map(|h| h.name).collect()
            }
            intro::Example::Waits { .. } => parts.known.into_iter().filter(|(_, p)| !p.waits.is_empty()).map(|(host, _)| host.name).collect(),
        };
        Some(Found { example, hosts, days: DAYS })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, parent: Option<&str>, created_at: i64, total: f64) -> AgentRow {
        let mut row = AgentRow { id: id.into(), parent_id: parent.map(str::to_owned), created_at, ..AgentRow::default() };
        row.cost.total = total;
        row
    }

    #[test]
    fn time_is_counted_once() {
        assert_eq!(merged(vec![(5, 9), (1, 3), (8, 12), (3, 4), (20, 20)]), [(1, 4), (5, 12)]);
    }

    #[test]
    fn its_cost_includes_the_agents_it_started_and_theirs() {
        let rows = [
            row("old", None, 0, 1.0),
            row("i", None, 5, 2.0),
            row("a", Some("i"), 6, 4.0),
            row("b", Some("a"), 9, 8.0),
            row("coordinator", None, 0, 16.0),
            row("theirs", Some("coordinator"), 7, 32.0),
        ];
        let parents = rows.iter().filter_map(|r| Some((r.id.as_str(), r.parent_id.as_deref()?))).collect();
        let roots = ["old".to_owned(), "i".to_owned()];
        assert_eq!(cost(&rows, &roots, &parents, |_| true), ImproverCost { own: 3.0, agents: 12.0, agent_count: 2 });
        assert_eq!(cost(&rows, &roots, &parents, |r| r.created_at < 8), ImproverCost { own: 3.0, agents: 4.0, agent_count: 1 });
    }
}
