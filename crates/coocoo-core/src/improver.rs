//! What the Improver costs (`improver.costs`), from the usage statistics of every linked host.

use std::collections::HashMap;
use std::sync::Arc;

use coocoo_agents::descends;
use coocoo_insights::{AgentRow, HostSource, Query};
use coocoo_proto::util::now_ms;
use coocoo_proto::{ApiResult, ImproverCost, ImproverCosts, ImproverRound};

use crate::app::App;

const DAYS_30: i64 = 30 * 86_400_000;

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

impl App {
    /// The last 30 days, and the last round: what it used while it ran, with all that the agents
    /// it started then used until now.
    pub(crate) async fn improver_costs(self: &Arc<Self>) -> ApiResult<ImproverCosts> {
        let Some(home) = self.agents.improver_state().home else { return Ok(ImproverCosts::default()) };
        let now = now_ms();
        let query = |from: i64, to: i64| Query { from, to, tz_offset: 0, project: None, model: None, tool: None, hosts: None, local_only: false, compare: false };
        let month = self.usage(query(now - DAYS_30, now)).await;
        let known = self.agents.summaries();
        let parents: HashMap<&str, &str> = known
            .iter()
            .filter_map(|a| Some((a.id.as_str(), a.parent_id.as_deref()?)))
            .chain(month.agents.iter().filter_map(|a| Some((a.id.as_str(), a.parent_id.as_deref()?))))
            .collect();
        let roots = &home.agent_ids;
        let round = home.round.filter(|r| r.at > now - DAYS_30);
        let last_round = match round {
            Some(ImproverRound { at, ended_at }) => {
                let end = ended_at.unwrap_or(now);
                // It runs on this host, unless that round was before it came here.
                let hosts = home.moved_at.is_none_or(|moved| moved <= at).then(|| vec![self.host_id.clone()]);
                let during = self.usage(Query { hosts, ..query(at, end) }).await;
                let own = cost(&during.agents, roots, &parents, |_| false).own;
                Some(ImproverCost { own, ..cost(&month.agents, roots, &parents, |a| (at..=end).contains(&a.created_at)) })
            }
            None => None,
        };
        Ok(ImproverCosts { round, last_round, days30: cost(&month.agents, roots, &parents, |_| true), missing: missing(&month.hosts) })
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
