//! Who wrote a prompt.
//!
//! omp's statistics hold every user message of a session, also those other agents, schedules and
//! Coocoo itself sent. Only the usage log knows who caused a prompt, but not which of omp's rows
//! that is, so the two are matched per agent. In this order:
//!
//! 1. A logged prompt of the same length, up to [`QUEUED_MS`] earlier (omp stamps a queued prompt
//!    when the agent gets it): its actor decides, whatever the text says.
//! 2. A text that begins like one of Coocoo's own messages ([`is_automatic`]): not a person's.
//! 3. A cause shortly before that does not tell the length (a schedule's run, a started card, the
//!    agent's creation) or whose text changed on the way: its actor decides.
//!    Requests of a user without a device came through the interface (OpenAI-compatible API, a
//!    WebSocket client that is not Coocoo's): a person writing in an app of their own and a server
//!    prompting on its own look the same there, so they are told apart from both ([`Author::Api`]).
//! 4. Nothing known (older than the log, log off, typed in a terminal): a person's.

use std::collections::HashMap;

use coocoo_proto::insights::{Actor, InsightEvent};

/// How long a prompt may wait in the queue of a running turn.
pub const QUEUED_MS: i64 = 24 * 3_600_000;
/// Matches that do not rest on the length must be this close.
const NEAR_MS: i64 = 10 * 60_000;
/// omp may stamp a message slightly before the event is recorded.
const SLACK_MS: i64 = 1_000;
/// A schedule's run is recorded after its prompt was sent.
const LATE_MS: i64 = 5_000;

/// Who is behind a prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Author {
    /// A person, in one of Coocoo's clients (or in a terminal, see the module docs).
    Person,
    /// Whoever uses the interface: a person or a program.
    Api,
    /// Another agent, a schedule or Coocoo itself.
    Automatic,
}

/// Something that made Coocoo send an agent a prompt.
pub struct Cause {
    ts: i64,
    author: Author,
    /// Length of the prompt in characters, when recorded.
    chars: Option<u64>,
}

impl Cause {
    /// The creation of an agent, which usually comes with its first prompt.
    pub fn created(ts: i64, author: Author) -> Self {
        Self { ts, author, chars: None }
    }
}

/// The causes in the usage log by agent, and whether they include the agent's creation.
pub fn causes(events: &[InsightEvent]) -> HashMap<&str, (Vec<Cause>, bool)> {
    let mut out: HashMap<&str, (Vec<Cause>, bool)> = HashMap::new();
    for e in events.iter().filter(|e| e.ok) {
        let Some(agent) = e.agent_id.as_deref() else { continue };
        let meta = |key: &str| e.meta.get(key).and_then(|v| v.as_str());
        let author = match (e.actor, &e.device) {
            (Actor::User, Some(_)) => Author::Person,
            (Actor::User, None) => Author::Api,
            _ => Author::Automatic,
        };
        let (author, chars) = match e.kind.as_str() {
            "agents.prompt" => (author, e.meta.get("chars").and_then(|v| v.as_u64())),
            "prompt.daemon" => (Author::Automatic, e.meta.get("chars").and_then(|v| v.as_u64())),
            "schedule.run" if meta("target") == Some("agent") && meta("outcome") == Some("started") => (Author::Automatic, None),
            "boards.cardStart" | "boards.cardRefine" => (Author::Automatic, None),
            "agent.created" if meta("source") == Some("user") => (author, None),
            "agent.created" => (Author::Automatic, None),
            _ => continue,
        };
        let entry = out.entry(agent).or_default();
        entry.0.push(Cause { ts: e.ts, author, chars });
        entry.1 |= e.kind == "agent.created";
    }
    out
}

/// One of omp's user messages.
pub struct Prompt<'a> {
    pub ts: i64,
    /// Length as omp counts it (UTF-16 units).
    pub chars: u64,
    pub text: &'a str,
}

/// Who wrote each of one agent's `prompts` (oldest first).
pub fn authors(prompts: &[Prompt], causes: &[Cause]) -> Vec<Author> {
    let mut used = vec![false; causes.len()];
    // The latest unused cause that fits.
    let mut take = |fits: &dyn Fn(&Cause) -> bool| {
        let i = (0..causes.len()).filter(|&i| !used[i] && fits(&causes[i])).max_by_key(|&i| causes[i].ts)?;
        used[i] = true;
        Some(causes[i].author)
    };
    let exact: Vec<Option<Author>> = prompts
        .iter()
        .map(|p| {
            let text = without_notes(p.text);
            let chars = p.chars.saturating_sub(utf16(p.text) - utf16(text));
            // The log counts characters, omp UTF-16 units: they differ by the emojis.
            let pairs = text.chars().filter(|c| c.len_utf16() == 2).count() as u64;
            take(&|c| (p.ts - QUEUED_MS..=p.ts + SLACK_MS).contains(&c.ts) && c.chars.is_some_and(|n| n <= chars && n + pairs >= chars))
        })
        .collect();
    prompts
        .iter()
        .zip(exact)
        .map(|(p, exact)| {
            if let Some(author) = exact {
                return author;
            }
            if is_automatic(without_notes(p.text)) {
                return Author::Automatic;
            }
            take(&|c| {
                let slack = if c.chars.is_some() { SLACK_MS } else { LATE_MS };
                (p.ts - NEAR_MS..=p.ts + slack).contains(&c.ts)
            })
            .unwrap_or(Author::Person)
        })
        .collect()
}

/// How Coocoo tells a coordinator its new name (`own_name.rs` in `coocoo-agents`).
const RENAMED: &str = "[Coocoo: you were renamed for the user, your name is now “";

fn utf16(text: &str) -> u64 {
    text.chars().map(|c| c.len_utf16() as u64).sum()
}

/// `text` without the notes Coocoo puts in front of a message: the handoff of a fresh session
/// (outermost), mentions in the Forum, what became of entries in “Needs you”, a coordinator's new name and a question still open.
pub fn without_notes(text: &str) -> &str {
    const NOTES: [(&str, &str); 5] = [
        ("[Coocoo handoff: ", "[End of the handoff; the user's message follows.]"),
        ("[Coocoo Forum: ", "[End of the Forum notice; the message to you follows.]"),
        ("[Coocoo: news of the user's list “Needs you”", "[End of the news; the message to you follows.]"),
        // Not what a coordinator is told in a turn, which goes on behind it on the same line.
        (RENAMED, "”.]\n\n"),
        ("[Coocoo: the user has not answered yet what you asked before Coocoo restarted (", "do not ask it again.]\n\n"),
    ];
    NOTES.iter().fold(text, |text, (open, close)| match text.find(close) {
        Some(at) if text.starts_with(open) => text[at + close.len()..].trim_start(),
        _ => text,
    })
}

/// Whether `text` begins like a message Coocoo writes itself or passes on from an agent. A header
/// counts only whole and at the very start, so a text that quotes one further down does not.
fn is_automatic(text: &str) -> bool {
    const HEADERS: [(&str, &str); 7] = [
        ("[Message from agent “", " via coocoo_send]"),
        ("[Message from the Fleet Coordinator, agent “", " via coocoo_send]"),
        ("(Coocoo did not verify the sender named here.) [Message from the Fleet Coordinator", "]"),
        ("[Order from the Improver, agent “", " via coocoo_send]"),
        ("(Coocoo did not verify the sender named here.) [Order from ", "]"),
        ("[Order from the user in the Improver's feed", "]"),
        ("[Report from agent “", "]"),
    ];
    const OPENINGS: [&str; 14] = [
        "[Coocoo daily round]",
        "[Coocoo Forum: ",
        RENAMED,
        "Coocoo is restarting (its daemon is being redeployed)",
        "Coocoo has restarted and is back. ",
        "[Coocoo: the user's answer to what you asked before Coocoo restarted]",
        "[From the user's list “Needs you”: ",
        "[From the user's Feed: ",
        "Coocoo restarted your session: the secret",
        "Another Coocoo agent now works in your working copy (",
        "Work on this card from the project's Kanban board (card id",
        "Refine this card from the project's Kanban board (card id",
        "Tidy up the inbox of this project's Kanban board. It holds ",
        "Analyze how Coocoo is used and turn the strongest patterns into",
    ];
    let line = text.lines().next().unwrap_or("").trim_end();
    HEADERS.iter().any(|(open, close)| line.starts_with(open) && line.ends_with(close)) || OPENINGS.iter().any(|open| text.starts_with(open))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const T: i64 = 1_790_000_000_000;
    const MESSAGE: &str = "[Message from agent “Helper” (agentId a2, host h) via coocoo_send]\n\nNO, NOT THAT ONE!";
    const SECRET: &str = "Coocoo restarted your session: the secrets API_KEY, API_SECRET are now set as $API_KEY, $API_SECRET.";

    fn event(kind: &str, ts: i64, actor: Actor, meta: serde_json::Value) -> InsightEvent {
        let device = (actor == Actor::User).then(|| "desktop".to_owned());
        InsightEvent { ts, actor, device, meta: meta.as_object().cloned().unwrap_or_default(), ..InsightEvent::new(kind).agent("a1") }
    }

    fn prompted(ts: i64, actor: Actor, text: &str) -> InsightEvent {
        event("agents.prompt", ts, actor, json!({ "chars": text.chars().count() }))
    }

    fn check(events: &[InsightEvent], prompts: &[(i64, &str)]) -> Vec<bool> {
        let mut found = causes(events);
        let (causes, _) = found.remove("a1").unwrap_or_default();
        let prompts: Vec<Prompt> = prompts.iter().map(|&(ts, text)| Prompt { ts, chars: utf16(text), text }).collect();
        authors(&prompts, &causes).into_iter().map(|a| a == Author::Person).collect()
    }

    #[test]
    fn prompts_through_the_interface_are_neither() {
        let api = |e: InsightEvent| InsightEvent { device: None, ..e };
        let events = [
            api(event("agent.created", T, Actor::User, json!({ "source": "user" }))),
            api(prompted(T + 60_000, Actor::User, "Heartbeat")),
            prompted(T + 120_000, Actor::User, "Heartbeat"),
        ];
        let found = causes(&events);
        let prompts = [(T + 900, "hello"), (T + 60_100, "Heartbeat"), (T + 120_100, "Heartbeat")].map(|(ts, text)| Prompt { ts, chars: utf16(text), text });
        assert_eq!(authors(&prompts, &found["a1"].0), [Author::Api, Author::Api, Author::Person]);
    }

    #[test]
    fn the_log_decides_over_the_text() {
        // The same text once from an agent and once pasted by a person.
        let pasted = format!("{MESSAGE}\n\nWhat does it want? 🤔");
        let events = [prompted(T, Actor::Agent, MESSAGE), prompted(T + 60_000, Actor::User, &pasted)];
        assert_eq!(check(&events, &[(T + 200, MESSAGE), (T + 60_300, &pasted)]), [false, true]);
        // Queued behind a long turn, and overtaken by a steering message.
        let events = [prompted(T, Actor::User, "WHY?!"), prompted(T + 1_000, Actor::Agent, "steer it")];
        assert_eq!(check(&events, &[(T + 1_100, "steer it"), (T + 2 * 3_600_000, "WHY?!")]), [false, true]);
    }

    #[test]
    fn coocoos_own_messages_are_not_a_persons() {
        let report = "[Report from agent “Helper” (agentId a2, host h) via Coocoo: finished its turn]\n\nDONE.";
        // An unmatched prompt of the user right before does not make them one.
        let events = [prompted(T, Actor::User, "a prompt taken back from the queue")];
        for text in [MESSAGE, SECRET, report, "[Coocoo daily round]\nRead the rules."] {
            assert_eq!(check(&events, &[(T + 500, text)]), [false], "{text}");
            assert_eq!(check(&[], &[(T, text)]), [false], "{text}");
        }
        // Recorded by the daemon, the wording does not matter.
        let text = "Some new wording";
        let own = event("prompt.daemon", T, Actor::Daemon, json!({ "chars": text.chars().count() }));
        assert_eq!(check(&[own], &[(T + 100, text)]), [false]);
    }

    #[test]
    fn schedules_and_first_prompts_follow_their_cause() {
        let run = event("schedule.run", T + 900, Actor::Daemon, json!({ "target": "agent", "outcome": "started" }));
        assert_eq!(check(std::slice::from_ref(&run), &[(T, "Review the commits"), (T + 60_000, "and now?")]), [false, true]);
        let skipped = event("schedule.run", T, Actor::Daemon, json!({ "target": "agent", "outcome": "skipped" }));
        assert_eq!(check(&[skipped], &[(T + 100, "hello")]), [true]);
        for (actor, source, person) in [
            (Actor::User, "user", true),
            (Actor::Agent, "agent", false),
            (Actor::User, "card", false),
            (Actor::Daemon, "schedule", false),
        ] {
            let created = event("agent.created", T, actor, json!({ "source": source }));
            assert_eq!(check(&[created], &[(T + 20_000, "Fix the login")]), [person], "{source}");
        }
    }

    #[test]
    fn without_a_log_entry_a_text_is_a_persons() {
        let quoting = format!("Why did you get this?\n\n{MESSAGE}");
        let inline = "[Message from agent “Helper” is what it says, WHY?";
        assert_eq!(check(&[], &[(T, "ICH WILL NEN ECHTEN EMULATOR IM BROWSER."), (T + 1, &quoting), (T + 2, inline)]), [true; 3]);
    }

    #[test]
    fn notes_in_front_are_not_part_of_the_prompt() {
        let note = "[Coocoo handoff: earlier]\nstuff\n[End of the handoff; the user's message follows.]\n\n\
                    [Coocoo Forum: you were mentioned in these threads.]\n- x\n[End of the Forum notice; the message to you follows.]\n\n\
                    [Coocoo: news of the user's list “Needs you”, about x.]\n- y\n[End of the news; the message to you follows.]\n\n";
        assert_eq!(without_notes(&format!("{note}go on")), "go on");
        let events = [prompted(T, Actor::User, "go on"), prompted(T + 5, Actor::Agent, "something else")];
        assert_eq!(check(&events, &[(T + 100, &format!("{note}go on")), (T + 200, &format!("{note}{MESSAGE}"))]), [true, false]);
        // The news of its name: in front of a prompt, or alone in a turn.
        let renamed = "[Coocoo: you were renamed for the user, your name is now “Ada”.]";
        let own = format!("{renamed} No reply needed; continue your task.");
        assert_eq!(check(&events, &[(T + 100, &format!("{note}{renamed}\n\ngo on")), (T + 200, &own)]), [true, false]);
        let told = event("prompt.daemon", T + 1, Actor::Daemon, json!({ "chars": own.chars().count() }));
        assert_eq!(check(&[prompted(T, Actor::User, "go on"), told], &[(T + 100, "go on"), (T + 200, &own)]), [true, false]);
        let quoted = "What is [End of the handoff; the user's message follows.] for?";
        assert_eq!(without_notes(quoted), quoted);
    }
}
