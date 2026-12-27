//! Coordinators that hand work to each other in a circle, on one host and across two: the result
//! reaches everybody once, nobody is left waiting, and nothing goes round.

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

struct Links {
    hosts: Hosts,
    me: usize,
}

fn host(at: usize) -> String {
    format!("h{at}")
}

impl Orchestrator for Links {
    fn call(&self, to: Option<String>, method: String, p: Value) -> BoxFuture<'_, ApiResult<Value>> {
        Box::pin(async move {
            let at: usize = to.as_deref().and_then(|h| h[1..].parse().ok()).ok_or_else(|| ApiError::unknown_method(&method))?;
            let there = self.hosts.lock()[at].clone();
            PEER_HOST.scope(host(self.me), async { there.handle_method(&method, p).await }).await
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
    fn new(hosts: usize) -> Self {
        let dirs = (0..hosts).map(|_| std::env::temp_dir().join(format!("coocoo-circle-{}", new_id()))).collect();
        let mut net = Self { hosts: Hosts::default(), dirs, place: HashMap::new(), heard: HashMap::new(), turns: 0 };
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
            let _ = agents.orchestrator.set(Arc::new(Links { hosts: self.hosts.clone(), me }));
            agents
        };
        *self.hosts.lock() = self.dirs.iter().enumerate().map(start).collect();
    }

    /// `n` coordinators `c0`, `c1`, …, on the hosts in turn. The user asks `c0`, which hands work to
    /// the next, and so on, and the last one to an agent `w` of its own and to `c0`. Not `known`: as
    /// from a Coocoo up to 0.26 it was not noted what the work is for.
    async fn circle(n: usize, hosts: usize, known: bool) -> Self {
        let mut net = Self::new(hosts);
        for i in 0..n {
            net.add(&format!("c{i}"), i % hosts, Some(AgentRole::Coordinator));
        }
        net.add("w", (n - 1) % hosts, None);
        net.asked("c0");
        for i in 0..n - 1 {
            net.hand_out(&format!("c{i}"), &format!("c{}", i + 1)).await;
        }
        let last = format!("c{}", n - 1);
        net.hand_out(&last, "w").await;
        net.hand_out(&last, "c0").await;
        for i in (0..n).filter(|_| !known) {
            let agent = net.agent(&format!("c{i}"));
            let mut st = agent.state.lock();
            st.about = None;
            st.awaiting.iter_mut().for_each(|a| a.orders = None);
        }
        for i in 0..n {
            net.answers(&format!("c{i}"), &format!("NEWS-{i}"));
        }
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

    /// `owner` hands work to `target`, which reads it.
    async fn hand_out(&self, owner: &str, target: &str) {
        // Real ones take longer than a millisecond from one message to the next.
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        let (from, to) = (self.place[owner], self.place[target]);
        let (watch, there, agent) = (new_id(), self.on(target), self.agent(target));
        let peer = if from == to { None } else { Some(host(from)) };
        let watching = ORIGIN.scope(Origin::agent(owner), async { (there.watch(Some(&watch), &agent), there.answers_work(&agent)) });
        let (watched, topic) = match peer {
            Some(peer) => PEER_HOST.scope(peer, watching).await,
            None => watching.await,
        };
        if watched && from != to {
            self.on(owner).await_remote(owner, &host(to), target, &watch);
        }
        agent.state.lock().has_read(Some(watch), false, topic.filter(|_| !watched), 0);
    }

    /// `id` reads a message of the user.
    fn asked(&self, id: &str) {
        self.agent(id).state.lock().has_read(None, false, None, 0);
    }

    /// `id` ends its turn with `answer`.
    fn answers(&self, id: &str, answer: &str) {
        let agent = self.agent(id);
        {
            let mut st = agent.state.lock();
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
        let (reports, message) = self.on(id).due_reports(&agent).unwrap();
        {
            let mut st = agent.state.lock();
            st.outstanding = 1;
            let orders = together(reports.iter().map(|r| &r.orders));
            st.handed(&orders);
            st.has_read(None, true, Some(Topic::Reports(orders)), 0);
        }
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
                self.answers(&id, &answer);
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
async fn a_result_reaches_everybody_in_the_circle() {
    for (n, hosts) in CIRCLES {
        let mut net = Net::circle(n, hosts, true).await;
        net.settle().await;
        // The first answers have gone up to the user, and whoever asked `c0` has its answer.
        assert!((1..n).all(|i| net.heard("c0", &format!("NEWS-{i}"))), "{n} on {hosts}: {:?}", net.heard);
        assert!(n == 2 || net.heard(&format!("c{}", n - 1), "NEWS-0"), "{n} on {hosts}");
        assert_eq!(net.waiting().len(), n, "the agent still works, {n} on {hosts}");
        net.answers("w", "NEWS-9");
        assert_eq!(net.settle().await, n, "{n} on {hosts}");
        assert!((0..n).all(|i| net.heard(&format!("c{i}"), "NEWS-9")), "{n} on {hosts}: {:?}", net.heard);
        assert_eq!(net.waiting(), [""; 0], "{n} on {hosts}");
        net.asked("c1");
        net.answers("c1", "NEWS-10");
        assert_eq!(net.settle().await, 0, "nobody is owed anything any more");
    }
}

/// Handed out before 0.27: it ends all the same, without texts that may be about something else.
#[tokio::test]
async fn a_circle_from_before_comes_to_rest() {
    for (n, hosts) in CIRCLES {
        let mut net = Net::circle(n, hosts, false).await;
        net.settle().await;
        net.answers("w", "NEWS-9");
        net.settle().await;
        assert_eq!(net.waiting(), [""; 0], "{n} on {hosts}");
        assert!(net.heard(&format!("c{}", n - 1), "NEWS-9") && !net.heard("c0", "NEWS-9"), "{n} on {hosts}");
    }
}

/// Every intermediate answer about the order arrives, over several coordinators too, and nothing else.
#[tokio::test]
async fn intermediate_answers_go_up_a_chain() {
    let mut net = Net::new(2);
    for (id, at) in [("c0", 0), ("c1", 1), ("c2", 0)] {
        net.add(id, at, Some(AgentRole::Coordinator));
    }
    for id in ["v", "w", "u"] {
        net.add(id, 0, None);
    }
    net.asked("c0");
    for (owner, target) in [("c0", "c1"), ("c1", "c2"), ("c2", "v"), ("c2", "w")] {
        net.hand_out(owner, target).await;
    }
    for id in ["c0", "c1"] {
        net.answers(id, "ok");
    }
    net.answers("c2", "NEWS-1");
    net.settle().await;
    // The user has something else done there.
    net.asked("c2");
    net.hand_out("c2", "u").await;
    net.answers("c2", "NEWS-8");
    assert_eq!(net.settle().await, 0);
    for (id, news, turns, waiting) in [("v", "NEWS-2", 3, 3), ("w", "NEWS-3", 3, 1), ("u", "NEWS-7", 1, 0)] {
        net.answers(id, news);
        assert_eq!(net.settle().await, turns, "{news}");
        assert_eq!(net.heard("c0", news) && net.heard("c1", news), news != "NEWS-7", "{news}");
        assert_eq!(net.waiting().len(), waiting, "{news}");
    }
    assert!(net.heard("c0", "NEWS-1") && !net.heard("c1", "NEWS-8"));
}

/// Everything restarts after each number of turns, between two turns or in the middle of one.
#[tokio::test]
async fn a_restart_neither_loses_nor_repeats_news() {
    for (n, hosts) in [(3, 1), (3, 2)] {
        let mut whole = Net::circle(n, hosts, true).await;
        whole.settle().await;
        whole.answers("w", "NEWS-9");
        whole.settle().await;
        for after in 0..n {
            for within in [false, true] {
                let mut net = Net::circle(n, hosts, true).await;
                net.settle().await;
                net.answers("w", "NEWS-9");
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
                    net.answers(&id, &answer);
                }
                net.settle().await;
                let what = format!("{hosts} hosts, after {after}, within a turn: {within}");
                assert_eq!(net.heard, whole.heard, "{what}");
                assert_eq!(net.waiting(), [""; 0], "{what}");
            }
        }
    }
}

/// A coordinator on a host up to 0.26 reports every answer, whatever it is about.
#[tokio::test]
async fn an_older_host_brings_no_texts_about_other_topics() {
    for leftover in [false, true] {
        let mut net = Net::new(2);
        net.add("x", 0, Some(AgentRole::Coordinator));
        net.add("c", 1, Some(AgentRole::Coordinator));
        net.asked("x");
        net.hand_out("x", "c").await;
        let x = net.agent("x");
        if leftover {
            // Handed out by 0.26 here, too, and answered then.
            let mut st = x.state.lock();
            (st.awaiting[0].orders, st.awaiting[0].seen) = (None, 1);
        }
        let watch = vec![x.state.lock().awaiting[0].watch.clone()];
        for (n, more) in [(1, true), (2, true), (3, true), (4, false)] {
            let text = Some(format!("NEWS-{n}"));
            let report = Some(Report { text, more, sorted: false, ..Report::new(&net.agent("c"), Outcome::Finished) });
            let ends = if more { Vec::new() } else { watch.clone() };
            net.on("c").mail_told(&Told { report, orders: watch.clone(), ends, judged: watch.clone() });
            net.fetch().await;
        }
        let texts: Vec<String> = x.state.lock().reports.iter().map(|r| r.text.clone().unwrap_or_default()).collect();
        assert_eq!(texts.len(), if leftover { 2 } else { 3 }, "{texts:?}");
        assert_eq!(texts[0] == "NEWS-1", !leftover);
        assert!(texts[usize::from(!leftover)..].iter().all(|t| t.contains("coocoo_output shows it")), "{texts:?}");
        assert_eq!(net.waiting(), [""; 0]);
    }
}
