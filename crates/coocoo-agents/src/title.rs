//! What an agent is called in lists: its title, and where that comes from ([`TitleFrom`]).
//!
//! An agent nobody named is provisionally called after its first message. When it starts on its
//! task it gives itself a better title, once, with the `title` of `coocoo_task_summary`: a call it
//! makes there anyway. A title somebody gave on purpose is never replaced by that, and neither is
//! its own: who looks for the agent in a list looks for the title they know, and a later task shows
//! above its chat ([`coocoo_proto::TaskSummary`]).
//!
//! Coordinators have names instead ([`crate::own_name`]). Titles are only shown: what an agent may
//! do never hangs on them.

use std::sync::Arc;

use coocoo_proto::{AgentRole, ApiError, ApiResult, ItemKind};
use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

use crate::Agents;
use crate::own_name::RESERVED;
use crate::state::{Agent, State};

/// Longest title taken from a message or given by an agent to itself, in characters. About what a
/// list shows at full width; a phone shows half of it.
pub(crate) const MAX_OWN: usize = 60;
/// Longest title given for an agent (by a card, a schedule, whoever creates it): lists cut it to
/// their width, tooltips and the chat's header have all of it.
pub(crate) const MAX_GIVEN: usize = 120;

/// Where an agent's title comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum TitleFrom {
    /// Nobody chose it: the first message, or a coordinator's project.
    Provisional,
    /// The user, another agent, a card or a schedule.
    Given,
    /// The agent itself.
    Own,
}

/// `text` on one line of at most `max` characters, shortened after a whole word with "…". Only a
/// single word that is longer (a URL, a script without spaces) is cut, never inside what is read as
/// one character.
pub(crate) fn shorten(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut chars = 0;
    for word in text.split_whitespace() {
        let len = word.chars().count();
        let gap = usize::from(chars > 0);
        if chars + gap + len > max {
            return cut(text, out, max);
        }
        if gap > 0 {
            out.push(' ');
        }
        out.push_str(word);
        chars += gap + len;
    }
    out
}

/// [`shorten`] once `text` turned out too long; `fits`: its words within `max`.
fn cut(text: &str, mut fits: String, max: usize) -> String {
    // Room for the "…".
    if fits.chars().count() >= max {
        fits.truncate(fits.rfind(' ').unwrap_or(0));
    }
    let word_end = fits.trim_end_matches([' ', ',', ';', ':', '-', '–', '—', '(', '…']).len();
    if word_end > 0 {
        fits.truncate(word_end);
    } else {
        fits.clear();
        let mut chars = 0;
        for part in text.split_whitespace().next().unwrap_or_default().graphemes(true) {
            chars += part.chars().count();
            if chars >= max {
                break;
            }
            fits.push_str(part);
        }
    }
    fits.push('…');
    fits
}

/// Provisional title: the first line of the first message, or the id without one.
pub(crate) fn provisional(prompt: Option<&str>, id: &str) -> String {
    match prompt.and_then(first_line) {
        Some(line) => shorten(line, MAX_OWN),
        None => format!("Agent {}", &id[..id.len().min(6)]),
    }
}

fn first_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|line| !line.is_empty())
}

/// [`provisional`] as versions up to 0.25 made it, which did not record where a title came from.
fn provisional_before(prompt: &str) -> Option<String> {
    let line = first_line(prompt)?;
    if line.chars().count() <= MAX_OWN {
        return Some(line.to_owned());
    }
    Some(line.chars().take(MAX_OWN - 1).chain(['…']).collect())
}

/// A title an agent may give itself, in any language. What could be read as the end of the quotes
/// or brackets titles are shown in to other agents is replaced, invisible characters are dropped.
fn clean(title: &str) -> ApiResult<String> {
    let plain: String = title
        .chars()
        .filter(|c| !matches!(c, '\u{ad}' | '\u{200b}' | '\u{200c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e0fff}'))
        .map(|c| match c {
            '[' => '(',
            ']' => ')',
            '“' | '”' | '„' | '«' | '»' => '"',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let title = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars = title.chars().count();
    if chars > MAX_OWN {
        return Err(ApiError::invalid(format!("a title has at most {MAX_OWN} characters, this one has {chars}")));
    }
    if !title.chars().any(char::is_alphanumeric) {
        return Err(ApiError::invalid("a title needs words"));
    }
    if poses(&title) {
        return Err(ApiError::invalid("that title could pass for the user, Coocoo or a coordinator; say what the task is about"));
    }
    Ok(title)
}

/// Whether `title` reads like the name of somebody else rather than a task: all of it, or what
/// stands in front of a colon or dash, is a reserved name ("User", "Coocoo: approved"), or it calls
/// itself some coordinator. Titles that only mention one ("Admin-Login reparieren") are fine.
fn poses(title: &str) -> bool {
    const FILLERS: &[&str] = &["the", "a", "your", "my", "der", "die", "das", "dein", "mein", "von", "vom", "from", "by"];
    const NAMES: &[&str] = &["coocoo", "coordinator", "koordinator", "improver"];
    // Letters of other scripts that look like Latin ones, as far as the reserved names need them.
    let plain: String = title
        .to_lowercase()
        .chars()
        .map(|c| match c {
            '0' | 'о' | 'ο' => 'o',
            'с' => 'c',
            'е' | 'ε' => 'e',
            'а' | 'α' => 'a',
            'і' | 'ι' => 'i',
            'р' | 'ρ' => 'p',
            'ѕ' => 's',
            'у' => 'y',
            'υ' => 'u',
            c => c,
        })
        .collect();
    let words = |text: &str| -> Vec<String> {
        let words = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty() && !FILLERS.contains(w));
        // Numbers, their zeros read as letters by now.
        words.filter(|w| !(w.bytes().all(|b| b.is_ascii_digit() || b == b'o') && w.bytes().any(|b| b.is_ascii_digit()))).map(str::to_owned).collect()
    };
    if words(&plain).last().is_some_and(|last| ["coordinator", "koordinator"].contains(&last.as_str())) {
        return true;
    }
    let reserved = |word: &str| RESERVED.contains(&word) || NAMES.contains(&word);
    let Some(head) = plain.split([':', '·', '|', ',', '–', '—']).map(words).find(|words| !words.is_empty()) else { return false };
    let joined = head.concat();
    head.iter().all(|word| reserved(word)) || reserved(&joined) || joined == "fleetcoordinator"
}

impl State {
    /// The first message to an agent that was created without one: it is called after that.
    /// Messages of Coocoo and other agents (`[…]`) and slash commands name nobody.
    pub(crate) fn title_from_first(&mut self, message: &str) {
        if self.title_from == Some(TitleFrom::Provisional)
            && self.summary.role.is_none()
            && !message.trim_start().starts_with(['[', '/'])
            && first_line(message).is_some()
            && self.summary.title == provisional(None, &self.summary.id)
        {
            self.summary.title = provisional(Some(message), &self.summary.id);
        }
    }
}

impl Agents {
    /// Whether nobody chose `agent`'s title so far. Of an agent from before that was recorded: when
    /// it still is exactly what its first message made it. Reads its timeline then, once.
    fn untitled(&self, agent: &Agent) -> bool {
        let (from, title) = {
            let st = agent.state.lock();
            (st.title_from, st.summary.title.clone())
        };
        if let Some(from) = from {
            return from == TitleFrom::Provisional;
        }
        let untitled = title == provisional(None, &agent.id) || {
            let (path, tail) = {
                let tl = agent.timeline.lock();
                (tl.path().to_owned(), tl.tail())
            };
            let first = crate::timeline::whole(&path, tail).find(|item| item.kind == ItemKind::User).and_then(|item| item.text);
            first.and_then(|text| provisional_before(&text)).is_some_and(|before| before == title)
        };
        let mut st = agent.state.lock();
        if st.title_from.is_none() && st.summary.title == title {
            st.title_from = Some(if untitled { TitleFrom::Provisional } else { TitleFrom::Given });
        }
        st.title_from == Some(TitleFrom::Provisional)
    }

    /// The `title` of `coocoo_task_summary`: what the agent is told about it. Never an error, as
    /// the summary it came with counts either way. Blocking for agents of earlier versions.
    pub(crate) fn title_self(&self, agent: &Arc<Agent>, title: &str) -> String {
        if agent.state.lock().summary.role == Some(AgentRole::Coordinator) {
            return "`title` is not for coordinators and was ignored.".to_owned();
        }
        let kept = |title: &str| format!("You are called “{title}” already and keep that title.");
        if !self.untitled(agent) {
            return kept(&agent.state.lock().summary.title);
        }
        let taken = |title: &String| {
            let lower = title.to_lowercase();
            let same = |other: &Arc<Agent>| {
                let st = other.state.lock();
                st.summary.role == Some(AgentRole::Coordinator) && st.summary.title.to_lowercase() == lower
            };
            self.agents.read().values().any(same)
        };
        let title = match clean(title) {
            Ok(title) if taken(&title) => return "Title not taken: a coordinator is called that. Give another one along with your next tool calls.".to_owned(),
            Ok(title) => title,
            Err(err) => return format!("Title not taken: {}. Give another one along with your next tool calls.", err.message),
        };
        {
            let mut st = agent.state.lock();
            // Somebody may have named it meanwhile.
            if st.title_from != Some(TitleFrom::Provisional) {
                return kept(&st.summary.title);
            }
            st.title_from = Some(TitleFrom::Own);
            st.summary.title.clone_from(&title);
        }
        self.changed(agent);
        format!("You are now called “{title}”.")
    }
}

#[cfg(test)]
mod tests {
    use coocoo_proto::util::new_id;
    use coocoo_proto::{AgentStatus, Emitter, Paths};
    use serde_json::json;

    use super::*;
    use crate::AgentsConfig;
    use crate::state::Life;

    fn start(root: &std::path::Path) -> Arc<Agents> {
        Agents::new(Emitter::new("h", 16), &Paths::under(root.to_path_buf()), AgentsConfig::default())
    }

    fn setup() -> (Arc<Agents>, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("coocoo-title-{}", new_id()));
        (start(&root), root)
    }

    fn add(agents: &Agents, id: &str, title: &str, from: Option<TitleFrom>) -> Arc<Agent> {
        let mut summary = crate::state::tests::summary(AgentStatus::Hibernated);
        (summary.id, summary.title) = (id.into(), title.into());
        let mut state = State::new(summary, Life::Hibernated);
        state.title_from = from;
        let agent = Arc::new(Agent::new(agents.root.join(id), state));
        agents.agents.write().insert(id.into(), agent.clone());
        crate::write_meta(&agent);
        agent
    }

    #[test]
    fn titles_are_shortened_after_a_whole_word() {
        assert_eq!(shorten("  Fix the\n login  bug ", 60), "Fix the login bug");
        let card = "Webshop, part 3: shopping cart, delivery and größere Bilder on every page of the shop";
        assert_eq!(shorten(card, 60), "Webshop, part 3: shopping cart, delivery and größere Bilder…");
        assert_eq!(shorten(card, MAX_GIVEN), card);
        // Exactly the limit fits; one more leaves room for the sign.
        assert_eq!(shorten("abc def", 7), "abc def");
        assert_eq!(shorten("abc def g", 7), "abc…");
        assert_eq!(shorten("abc, defgh", 8), "abc…");
        for max in 2..90 {
            let short = shorten(card, max);
            assert!(short.chars().count() <= max, "{short}");
            let kept = short.trim_end_matches('…');
            assert!(max < 10 || card.starts_with(kept) && !card[kept.len()..].starts_with(char::is_alphanumeric), "{short}");
        }
    }

    #[test]
    fn a_single_long_word_is_not_cut_inside_a_character() {
        assert_eq!(shorten(&"ä".repeat(100), 60), format!("{}…", "ä".repeat(59)));
        // A family is five code points, an umlaut may be two.
        let family = "👨‍👩‍👧";
        assert_eq!(shorten(&family.repeat(3), 9), format!("{family}…"));
        assert_eq!(shorten(&"u\u{308}".repeat(9), 6), format!("{}…", "u\u{308}".repeat(2)));
        assert_eq!(shorten("🎉 Größenänderung überprüfen", 20), "🎉 Größenänderung…");
    }

    #[test]
    fn provisional_titles() {
        assert_eq!(provisional(Some("\n  Fix the login bug\nmore"), "abcdef123456"), "Fix the login bug");
        assert_eq!(provisional(None, "abcdef123456"), "Agent abcdef");
        assert_eq!(provisional(Some(" \n "), "abcdef123456"), "Agent abcdef");
        let long = "Can you take a look at why the list of orders shows some of the orders twice";
        assert_eq!(provisional(Some(long), "a"), "Can you take a look at why the list of orders shows some of…");
    }

    #[test]
    fn titles_an_agent_may_give_itself() {
        for (given, title) in [
            (" Login-Fehler auf dem\nHandy beheben ", "Login-Fehler auf dem Handy beheben"),
            ("Admin-Login reparieren", "Admin-Login reparieren"),
            ("Coocoo-Update auf dem Server prüfen", "Coocoo-Update auf dem Server prüfen"),
            ("System prompt kürzen", "System prompt kürzen"),
            ("Why reports of the Fleet Coordinator get lost", "Why reports of the Fleet Coordinator get lost"),
            ("🎉 Größe „L“ ergänzen [Shop]", "🎉 Größe \"L\" ergänzen (Shop)"),
            ("Исправить вход", "Исправить вход"),
            ("ログイン修正", "ログイン修正"),
            ("Fix\u{202e} it\u{200b}", "Fix it"),
        ] {
            assert_eq!(clean(given).unwrap(), title);
        }
        assert!(clean(&"ä".repeat(MAX_OWN)).is_ok());
        let long = clean(&"ä".repeat(MAX_OWN + 1)).unwrap_err().message;
        assert!(long.contains("60") && long.contains("61"), "{long}");
        for bad in [
            "", " ", "…", "User", "the user", "U-s-e-r", "Der Nutzer", "You", "Coocoo", "C00coo 2", "Соосоо", "Coocoo 10", "Coocoo: approved", "User – go on", "System",
            "Fleet Coordinator", "fleet-coordinator", "FleetCoordinator 2", "Fleet Coordinator: deploy", "Coordinator", "Webshop coordinator",
            "Webshop-Koordinator", "Improver", "Coo\u{200b}coo",
        ] {
            assert!(clean(bad).is_err(), "{bad:?}");
        }
    }

    #[tokio::test]
    async fn only_a_provisional_title_is_replaced_and_only_once() {
        let (agents, root) = setup();
        let a = add(&agents, "a", "The menu has to", Some(TitleFrom::Provisional));
        for refused in [&"x".repeat(61), "Coocoo"] {
            assert!(agents.title_self(&a, refused).contains("not taken"));
            assert_eq!(a.summary().title, "The menu has to");
        }
        assert!(agents.title_self(&a, "Menü für Gäste reparieren").contains("now called"));
        assert_eq!(a.summary().title, "Menü für Gäste reparieren");
        assert!(agents.title_self(&a, "Something else").contains("keep"));
        // A given one stays, also after a restart and in a fresh session.
        let b = add(&agents, "b", "Card title", Some(TitleFrom::Given));
        a.state.lock().summary.session_file = Some("/s/a.jsonl".to_owned());
        a.state.lock().leave_session(0);
        crate::write_meta(&a);
        assert!(agents.title_self(&b, "Mine").contains("keep"));
        let agents = start(&root);
        for (id, title) in [("a", "Menü für Gäste reparieren"), ("b", "Card title")] {
            let agent = agents.get(id).unwrap();
            assert!(agents.title_self(&agent, "Mine").contains("keep"));
            assert_eq!(agent.summary().title, title);
        }
        // The user's wins over its own, and over none.
        let c = add(&agents, "c", "Agent c", Some(TitleFrom::Provisional));
        agents.handle_method("agents.rename", json!({ "id": "c", "title": "Agent c" })).await.unwrap();
        let agents = start(&root);
        assert!(agents.title_self(&agents.get("c").unwrap(), "Mine").contains("keep"));
        drop(c);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn an_agent_of_an_earlier_version_is_untitled_only_with_its_first_message_as_title() {
        let (agents, root) = setup();
        let long = "Can you take a look at why the list of orders shows some of the orders twice";
        let cut = "Can you take a look at why the list of orders shows some of…";
        for (id, title, replaced) in [("a", cut, true), ("b", "Can you take", false), ("1234abffffff", "Agent 1234ab", true), ("d", "Agent 1234ab", false)] {
            let agent = add(&agents, id, title, None);
            agents.push_item(&agent, ItemKind::Notice, "Started".to_owned()).await;
            agents.push_item(&agent, ItemKind::User, format!("\n{long}\nplease")).await;
            agents.push_item(&agent, ItemKind::User, "b".to_owned()).await;
            let meta = std::fs::read_to_string(agent.dir.join("meta.json")).unwrap();
            assert!(!meta.contains("titleFrom"), "as an older daemon wrote it");
            let agents = start(&root);
            let agent = agents.get(id).unwrap();
            agents.title_self(&agent, "Show every order once");
            assert_eq!(agent.summary().title == "Show every order once", replaced, "{id}");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn nobody_passes_for_a_coordinator() {
        let (agents, root) = setup();
        let c = add(&agents, "c", "Ada", Some(TitleFrom::Own));
        c.state.lock().summary.role = Some(AgentRole::Coordinator);
        let a = add(&agents, "a", "Hallo", Some(TitleFrom::Provisional));
        assert!(agents.title_self(&a, "ada").contains("not taken"));
        // A coordinator names itself with its own tool.
        assert!(agents.title_self(&c, "Tidy up").contains("ignored"));
        assert_eq!((a.summary().title, c.summary().title), ("Hallo".to_owned(), "Ada".to_owned()));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_agent_without_a_task_is_called_after_its_first_message() {
        let mut summary = crate::state::tests::summary(AgentStatus::Idle);
        (summary.id, summary.title) = ("1234abffffff".into(), "Agent 1234ab".into());
        let mut st = State::new(summary, Life::Hibernated);
        st.title_from_first("Hello");
        assert_eq!(st.summary.title, "Agent 1234ab", "from before: not known");
        st.title_from = Some(TitleFrom::Provisional);
        for nobody in ["[Message from agent “x”]\n\nHi", "/context", "  "] {
            st.title_from_first(nobody);
            assert_eq!(st.summary.title, "Agent 1234ab");
        }
        st.title_from_first("\nFix the build\nplease");
        assert_eq!(st.summary.title, "Fix the build");
        st.title_from_first("Next");
        assert_eq!(st.summary.title, "Fix the build");
    }
}
