//! Coordinators that wait for each other in a circle, on one host and across two: news goes round
//! once, everybody gets it, and the circle dissolves when nobody works any more.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use coocoo_proto::insights::{ORIGIN, Origin, PEER_HOST};
use coocoo_proto::orchestrator::BoxFuture;
use coocoo_proto::util::new_id;
use coocoo_proto::{AgentSummary, ApiError, ApiResult, Emitter, Orchestrator, Paths};
use parking_lot::Mutex;

use super::*;
use crate::AgentsConfig;
use crate::state::RestartMark;

/// Far more than any of these circles may take.
const ENDLESS: usize = 60;

type Hosts = Arc<Mutex<Vec<Arc<Agents>>>>;

/// The links between the hosts; one with an older Coocoo neither sends nor reads trails.
struct Links {
    hosts: Hosts,
    me: usize,
    old: Option<usize>,
}

fn host(at: usize) -> String {
    format!("h{at}")
}

impl Orchestrator for Links {
    fn call(&self, to: Option<String>, method: String, p: Value) -> BoxFuture<'_, ApiResult<Value>> {
        Box::pin(async move {
            let at: usize = to.as_deref().and_then(|h| h[1..].parse().ok()).ok_or_else(|| ApiError::unknown_method(&method))?;
            let there = self.hosts.lock()[at].clone();
            let mut got = PEER_HOST.scope(host(self.me), async { there.handle_method(&method, p).await }).await?;
            if self.old == Some(at) || self.old == Some(self.me) {
                for item in got["items"].as_array_mut().into_iter().flatten() {
                    item["body"]["report"].as_object_mut().unwrap().remove("trails");
                }
            }
            Ok(got)
        })
    }

    fn local_host_id(&self) -> String {
        host(self.me)
    }
}

/// Agents here never have a process: they look busy, so nothing is sent to them, and a turn is
/// what [`Net::turn`] makes of the reports that are due.
struct Net {
    hosts: Hosts,
    dirs: Vec<PathBuf>,
    old: Option<usize>,
    /// Which host an agent is on.
    place: HashMap<String, usize>,
    /// The news each agent got.
    heard: HashMap<String, HashSet<String>>,
    /// Turns started by reports.
    turns: usize,
}

impl Drop for Net {
    fn drop(&mut self) {
        self.stop();
        for dir in &self.dirs {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

impl Net {
    fn new(hosts: usize, old: Option<usize>) -> Self {
        let dirs = (0..hosts).map(|_| std::env::temp_dir().join(format!("coocoo-circle-{}", new_id()))).collect();
        let mut net = Self { hosts: Hosts::default(), dirs, old, place: HashMap::new(), heard: HashMap::new(), turns: 0 };
        net.start();
        net
    }

    /// No agent writes its state any more.
    fn stop(&self) {
        for agents in self.hosts.lock().iter() {
            agents.agents.read().values().for_each(|a| a.state.lock().deleted = true);
        }
    }

    /// (Re)start every host.
    fn start(&mut self) {
        let start = |(me, dir): (usize, &PathBuf)| {
            let agents = Agents::new(Emitter::new(host(me), 16), &Paths::under(dir.clone()), AgentsConfig::default());
            let _ = agents.orchestrator.set(Arc::new(Links { hosts: self.hosts.clone(), me, old: self.old }));
            agents
        };
        *self.hosts.lock() = self.dirs.iter().enumerate().map(start).collect();
    }

    /// `n` coordinators `c0`, `c1`, …, on the hosts in turn, each waiting for the next and the
    /// last for the first.
    async fn circle(n: usize, hosts: usize, old: Option<usize>) -> Self {
        let mut net = Self::new(hosts, old);
        for i in 0..n {
            net.add(&format!("c{i}"), i % hosts, Some(AgentRole::Coordinator));
        }
        // As if all had sent their messages at the same moment.
        let mut sent = Vec::new();
        for i in 0..n {
            sent.push(net.send(&format!("c{i}"), &format!("c{}", (i + 1) % n)).await);
        }
        sent.into_iter().for_each(|arrived| arrived());
        net
    }

    fn add(&mut self, id: &str, at: usize, role: Option<AgentRole>) {
        let mut summary: AgentSummary = crate::state::tests::summary(AgentStatus::Idle);
        (summary.id, summary.title, summary.project_id, summary.role) = (id.into(), format!("Agent {id}"), Some("p".into()), role);
        let agents = self.hosts.lock()[at].clone();
        let agent = Arc::new(Agent::new(agents.root.join(id), State::new(summary, Life::Live)));
        agent.state.lock().outstanding = 1;
        agents.agents.write().insert(id.into(), agent);
        self.place.insert(id.into(), at);
    }

    fn on(&self, id: &str) -> Arc<Agents> {
        self.hosts.lock()[self.place[id]].clone()
    }

    fn agent(&self, id: &str) -> Arc<Agent> {
        self.on(id).get(id).unwrap()
    }

    /// `owner` hands work to `target`; the owner notes it with the returned call.
    async fn send(&self, owner: &str, target: &str) -> Box<dyn FnOnce()> {
        let (agents, owner, target) = (self.on(owner), owner.to_owned(), target.to_owned());
        if self.place[&owner] == self.place[&target] {
            return Box::new(move || {
                let entry = Awaited { agent_id: target, since: now_ms(), quiet: false, host: None, watch: None, seen: 0, orders: None, worker: false };
                agents.get(&owner).unwrap().state.lock().awaiting.push(entry);
            });
        }
        let (from, to) = (host(self.place[&owner]), host(self.place[&target]));
        let watch = new_id();
        let there = (self.on(&target), self.agent(&target));
        assert!(PEER_HOST.scope(from, ORIGIN.scope(Origin::agent(&owner), async { there.0.watch(Some(&watch), &there.1) })).await);
        Box::new(move || agents.await_remote(&owner, &to, &target, &watch))
    }

    async fn hand_out(&self, owner: &str, target: &str) {
        let arrived = self.send(owner, target).await;
        arrived();
    }

    /// `id` ends a turn that had a cause of its own (a message, its work) with `answer`.
    fn answers(&self, id: &str, answer: &str) {
        self.agent(id).state.lock().news = None;
        self.end_turn(id, answer);
    }

    fn end_turn(&self, id: &str, answer: &str) {
        let agent = self.agent(id);
        {
            let mut st = agent.state.lock();
            if self.old == Some(self.place[id]) {
                st.news = None;
            }
            st.last_output = Some(answer.to_owned());
            st.summary.last_activity_at = now_ms();
            st.summary.status = AgentStatus::Idle;
        }
        self.on(id).report_turn_end(&agent, Some(PromptStatus::Completed));
    }

    /// Start a turn of `id` with its reports: the news in them, which its answer repeats.
    fn begin_turn(&mut self, id: &str) -> Option<String> {
        let agent = self.agent(id);
        if agent.state.lock().reports.is_empty() {
            return None;
        }
        agent.state.lock().outstanding = 0;
        let (_, message) = self.on(id).due_reports(&agent).unwrap();
        agent.state.lock().outstanding = 1;
        let news: Vec<String> = message.split_whitespace().filter(|w| w.starts_with("NEWS-")).map(str::to_owned).collect();
        self.heard.entry(id.to_owned()).or_default().extend(news.iter().cloned());
        self.turns += 1;
        Some(news.join(" "))
    }

    /// Fetch the mail, then the next agent with reports has a turn; `false` when none has.
    async fn turn(&mut self) -> bool {
        self.fetch().await;
        let mut ids: Vec<String> = self.place.keys().cloned().collect();
        ids.sort();
        for id in ids {
            if let Some(answer) = self.begin_turn(&id) {
                self.end_turn(&id, &answer);
                return true;
            }
        }
        false
    }

    async fn fetch(&self) {
        let hosts = self.hosts.lock().clone();
        for (at, agents) in hosts.iter().enumerate() {
            for other in (0..hosts.len()).filter(|o| *o != at) {
                agents.fetch_mail(&host(other)).await.unwrap();
            }
        }
    }

    /// Until nobody has anything to do; the turns that took.
    async fn settle(&mut self) -> usize {
        let before = self.turns;
        while self.turn().await {
            assert!(self.turns - before < ENDLESS, "the reports go round and round");
        }
        self.turns - before
    }

    /// Every host restarts.
    async fn restart(&mut self) {
        // The writes of earlier changes go first.
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        for id in self.place.keys() {
            let agent = self.agent(id);
            agent.state.lock().summary.status = AgentStatus::Hibernated;
            crate::write_meta(&agent);
        }
        self.stop();
        self.start();
        for id in self.place.keys() {
            let agent = self.agent(id);
            let mut st = agent.state.lock();
            (st.life, st.outstanding) = (Life::Live, 1);
        }
        let hosts = self.hosts.lock().clone();
        for agents in hosts {
            agents.settle_watches();
            agents.settle_reports();
        }
    }

    fn heard(&self, id: &str, news: &str) -> bool {
        self.heard.get(id).is_some_and(|h| h.contains(news))
    }

    fn waiting(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.place.keys().filter(|id| !self.agent(id).state.lock().awaiting.is_empty()).cloned().collect();
        ids.sort();
        ids
    }
}

/// Two, three and four coordinators, on one host and across two.
const CIRCLES: [(usize, usize); 6] = [(2, 1), (3, 1), (4, 1), (2, 2), (3, 2), (4, 2)];

#[tokio::test]
async fn a_circle_in_which_nobody_works_comes_to_rest() {
    for (n, hosts) in CIRCLES {
        let mut net = Net::circle(n, hosts, None).await;
        assert_eq!(net.waiting().len(), n);
        net.answers("c0", "NEWS-1");
        let turns = net.settle().await;
        for i in 1..n {
            assert!(net.heard(&format!("c{i}"), "NEWS-1"), "c{i} of {n} on {hosts}");
        }
        // Once round to c0, and once more with the final answers.
        assert_eq!(turns, 2 * n - 1, "{n} on {hosts}");
        assert_eq!(net.waiting(), [""; 0], "{n} on {hosts}");
        net.answers("c0", "NEWS-2");
        assert_eq!(net.settle().await, 0, "nobody is owed anything any more");
    }
}

#[tokio::test]
async fn a_result_reaches_everybody_in_the_circle() {
    for (n, hosts) in CIRCLES {
        let mut net = Net::circle(n, hosts, None).await;
        net.add("w", net.place["c1"], None);
        net.hand_out("c1", "w").await;
        // While the agent works, news still goes round, once.
        for news in ["NEWS-1", "NEWS-2"] {
            net.answers("c0", news);
            assert_eq!(net.settle().await, n, "{n} on {hosts}");
            assert!((1..n).all(|i| net.heard(&format!("c{i}"), news)));
            assert_eq!(net.waiting().len(), n, "the agent still works");
        }
        net.answers("w", "NEWS-3");
        net.settle().await;
        assert!((0..n).all(|i| net.heard(&format!("c{i}"), "NEWS-3")), "{n} on {hosts}: {:?}", net.heard);
        assert_eq!(net.waiting(), [""; 0], "{n} on {hosts}");
    }
}

/// Two pieces of news at the same time, and one who waits for the circle from outside.
#[tokio::test]
async fn results_that_meet_reach_everybody_and_whoever_asked() {
    for (n, hosts) in CIRCLES {
        let mut net = Net::circle(n, hosts, None).await;
        let last = format!("c{}", n - 1);
        for (id, near, role) in [("v", "c0", None), ("w", last.as_str(), None), ("x", "c0", Some(AgentRole::Coordinator))] {
            net.add(id, net.place[near], role);
        }
        net.hand_out("c0", "v").await;
        net.hand_out(&last, "w").await;
        net.hand_out("x", "c1").await;
        net.answers("v", "NEWS-1");
        net.turn().await;
        net.answers("w", "NEWS-2");
        net.settle().await;
        for id in (0..n).map(|i| format!("c{i}")).chain(["x".into()]) {
            assert!(net.heard(&id, "NEWS-1") && net.heard(&id, "NEWS-2"), "{id}, {n} on {hosts}: {:?}", net.heard);
        }
        assert_eq!(net.waiting(), [""; 0], "{n} on {hosts}");
    }
}

/// Without a circle every intermediate answer that rests on new work arrives, over several
/// coordinators too.
#[tokio::test]
async fn intermediate_answers_go_up_a_chain() {
    let mut net = Net::new(2, None);
    for (id, at) in [("c0", 0), ("c1", 1), ("c2", 0)] {
        net.add(id, at, Some(AgentRole::Coordinator));
    }
    net.add("v", 0, None);
    net.add("w", 0, None);
    for (owner, target) in [("c0", "c1"), ("c1", "c2"), ("c2", "v"), ("c2", "w")] {
        net.hand_out(owner, target).await;
    }
    for (id, news, turns, waiting) in [("c2", "NEWS-1", 2, 3), ("v", "NEWS-2", 3, 3), ("w", "NEWS-3", 3, 0)] {
        net.answers(id, news);
        assert_eq!(net.settle().await, turns, "{news}");
        assert!(net.heard("c0", news) && net.heard("c1", news), "{news}");
        assert_eq!(net.waiting().len(), waiting, "{news}");
    }
}

/// Everything restarts after each number of turns, between two turns or in the middle of one.
#[tokio::test]
async fn a_restart_neither_loses_nor_repeats_news() {
    for (n, hosts) in [(3, 1), (3, 2)] {
        for after in 0..2 * n {
            for within in [false, true] {
                let mut net = Net::circle(n, hosts, None).await;
                net.answers("c0", "NEWS-1");
                for _ in 0..after {
                    net.turn().await;
                }
                net.fetch().await;
                let mut due: Vec<String> = net.place.keys().filter(|id| !net.agent(id).state.lock().reports.is_empty()).cloned().collect();
                due.sort();
                let cut = if within { due.first().cloned() } else { None };
                let answer = cut.as_ref().map(|id| {
                    let answer = net.begin_turn(id).unwrap();
                    net.agent(id).state.lock().restart = Some(RestartMark::Paused);
                    answer
                });
                net.restart().await;
                if let (Some(id), Some(answer)) = (cut, answer) {
                    net.agent(&id).state.lock().restart = None;
                    net.end_turn(&id, &answer);
                }
                net.settle().await;
                let what = format!("{hosts} hosts, after {after}, within a turn: {within}");
                assert!((1..n).all(|i| net.heard(&format!("c{i}"), "NEWS-1")), "{what}: {:?}", net.heard);
                assert_eq!(net.turns, 2 * n - 1, "{what}");
                assert_eq!(net.waiting(), [""; 0], "{what}");
            }
        }
    }
}

/// An older Coocoo passes everything on and does not say what: the circle ends at the first
/// coordinator after it, and final answers still arrive.
#[tokio::test]
async fn an_older_host_cannot_keep_a_circle_going() {
    for n in 2..=4 {
        for old in 0..2 {
            let mut net = Net::circle(n, 2, Some(old)).await;
            net.add("w", net.place["c1"], None);
            net.hand_out("c1", "w").await;
            for i in 0..n {
                net.answers(&format!("c{i}"), &format!("NEWS-{i}"));
                net.settle().await;
                // Its answer goes to the one before it.
                assert!(net.heard(&format!("c{}", (i + n - 1) % n), &format!("NEWS-{i}")), "c{i} of {n}, old: {old}");
            }
            net.answers("w", "NEWS-9");
            net.settle().await;
            assert!(net.heard("c1", "NEWS-9") && net.heard("c0", "NEWS-9"), "{n}, old: {old}");
        }
    }
}
