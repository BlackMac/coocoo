//! One message per limit: linked hosts that share a login run into the same one, and each says so
//! (`quota.updated`). Whoever turns that into notifications passes the events through here; the UI
//! has the same rules in `ui/src/lib/quotaNews.ts`.

use std::collections::{BTreeMap, HashMap};

use crate::QuotaEvent;

/// Ends that differ by less are the same (ms).
const SAME: i64 = 300_000;

#[derive(Default)]
pub struct QuotaNews {
    limits: HashMap<String, Told>,
    /// End of the window with little left, by provider and pool.
    low: HashMap<(String, Option<String>), i64>,
}

struct Told {
    until: i64,
    agents: BTreeMap<String, Vec<String>>,
}

impl Told {
    fn all(&self) -> Vec<String> {
        self.agents.values().flatten().cloned().collect()
    }
}

impl QuotaNews {
    /// What to say now that `host` said `event`, for all hosts, and whether the user has to notice
    /// it (else it replaces the message that is there). `None`: nothing.
    pub fn heard(&mut self, host: &str, mut event: QuotaEvent) -> Option<(QuotaEvent, bool)> {
        if event.low {
            let told = self.low.insert((event.provider.clone(), event.pool.clone()), event.until);
            return told.is_none_or(|until| (until - event.until).abs() >= SAME).then_some((event, true));
        }
        if event.over {
            if let Some(told) = self.limits.get_mut(&event.provider) {
                let agents = told.agents.remove(host);
                if !told.agents.is_empty() || agents.is_none() {
                    return None;
                }
                self.limits.remove(&event.provider);
            }
            return Some((event, false));
        }
        let agents = std::mem::take(&mut event.agents);
        match self.limits.get_mut(&event.provider) {
            Some(told) if (told.until - event.until).abs() < SAME => {
                if told.agents.get(host) == Some(&agents) {
                    return None;
                }
                told.agents.insert(host.to_owned(), agents);
                Some((QuotaEvent { agents: told.all(), until: told.until, ..event }, false))
            }
            _ => {
                let told = Told { until: event.until, agents: BTreeMap::from([(host.to_owned(), agents)]) };
                let all = told.all();
                self.limits.insert(event.provider.clone(), told);
                Some((QuotaEvent { agents: all, ..event }, true))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_with_the_same_limit_say_so_once() {
        let event = |until, agents: &[&str], over| QuotaEvent { provider: "p".into(), until, agents: agents.iter().map(|a| (*a).to_owned()).collect(), over, low: false, pool: None };
        let mut news = QuotaNews::default();
        let mut say = |host: &str, event| news.heard(host, event).map(|(e, loud)| (e.agents.join(" "), loud));
        assert_eq!(say("a", event(9_000_000, &["one"], false)), Some(("one".into(), true)));
        assert_eq!(say("b", event(9_001_000, &["two"], false)), Some(("one two".into(), false)));
        assert_eq!(say("b", event(9_001_000, &["two"], false)), None);
        assert_eq!(say("a", event(9_000_000, &["one"], true)), None, "`b` still waits");
        assert_eq!(say("b", event(9_000_000, &["two"], true)), Some(("two".into(), false)));
        // Not over after all.
        assert_eq!(say("a", event(12_000_000, &["one"], false)), Some(("one".into(), true)));
        assert_eq!(say("a", event(20_000_000, &["one"], false)), Some(("one".into(), true)));
    }

    #[test]
    fn little_left_is_said_once_for_all_hosts() {
        let event = |until, pool: Option<&str>| QuotaEvent { provider: "p".into(), until, agents: Vec::new(), over: false, low: true, pool: pool.map(str::to_owned) };
        let mut news = QuotaNews::default();
        let told: Vec<bool> = [("a", 9_000_000, None), ("b", 9_000_001, None), ("b", 9_000_000, Some("x")), ("a", 99_000_000, None)]
            .into_iter()
            .map(|(host, until, pool)| news.heard(host, event(until, pool)).is_some())
            .collect();
        assert_eq!(told, [true, false, true, true]);
    }
}
