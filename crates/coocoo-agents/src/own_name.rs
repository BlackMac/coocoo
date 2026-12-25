//! A coordinator's name for itself (`coocoo_rename_self`): its agent's title, there is no second
//! name. It picks one once; a name somebody gave it, the user above all, then stays until the
//! user asks for another ([`State::title_from`]). Until then it is called after its project
//! ([`unnamed`]). The name is only shown: what an agent may do hangs on its role, never on what it
//! is called.

use std::sync::Arc;

use coocoo_proto::{AgentRole, ApiError, ApiResult, Project};

use crate::Agents;
use crate::state::{Agent, Life, State};
use crate::title::TitleFrom;

/// What versions up to 0.25 called every coordinator without a name.
pub(crate) const TITLE_BEFORE: &str = "Coordinator";

/// Longest name a coordinator gives itself, in characters.
const MAX_NAME: usize = 40;
/// Words that make a name pass for somebody else (the user, their admin, the Fleet Coordinator);
/// for all but the Improver also its own ([`Agents::rename_self`]).
pub(crate) const RESERVED: &[&str] = &["user", "nutzer", "benutzer", "human", "mensch", "you", "owner", "admin", "administrator", "system", "fleet", "flotte"];

/// Title of a coordinator without a name of its own: it follows the project's name. Never tells who
/// is one: the role does.
pub(crate) fn unnamed(project: &str) -> String {
    format!("{project} coordinator")
}

/// A name a coordinator may give itself: one short line of Latin letters, digits and a few signs.
/// Other scripts are left out because their look-alikes would get past the check for misleading
/// names; the user can still give any name.
pub(crate) fn clean_name(name: &str) -> ApiResult<String> {
    let name = name.trim();
    let latin = |c: char| c.is_alphabetic() && c <= '\u{24f}';
    if let Some(bad) = name.chars().find(|c| !(latin(*c) || c.is_ascii_digit() || " -'’.".contains(*c))) {
        return Err(ApiError::invalid(format!("a name is one line of Latin letters, digits, spaces, `-`, `'` and `.`; {bad:?} is not allowed (the user can give you any other name in the UI)")));
    }
    if !name.chars().any(latin) {
        return Err(ApiError::invalid("a name needs at least one letter"));
    }
    let name = name.split(' ').filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ");
    if name.chars().count() > MAX_NAME {
        return Err(ApiError::invalid(format!("a name has at most {MAX_NAME} characters")));
    }
    let plain = name.to_lowercase().replace('0', "o");
    let joined: String = plain.chars().filter(|c| c.is_alphanumeric()).collect();
    let reserved = |word: &str| RESERVED.contains(&word);
    if joined.contains("coocoo") || joined.contains("fleetcoord") || reserved(&joined) || plain.split(|c: char| !c.is_alphanumeric()).any(reserved) {
        return Err(ApiError::invalid("that name could pass for the user, Coocoo or the Fleet Coordinator; pick another one"));
    }
    Ok(name)
}

/// The statistics know these texts too (`prompts.rs` in `coocoo-insights`).
const NOTE_OPEN: &str = "[Coocoo: you were renamed for the user, your name is now “";
const NOTE_CLOSE: &str = "”.]";

fn name_note(title: &str) -> String {
    format!("{NOTE_OPEN}{}{NOTE_CLOSE}", crate::report::title(title))
}

/// `message` with the news of its name in front ([`strip`] takes it off for the chat).
pub(crate) fn wrap(title: &str, message: &str) -> String {
    format!("{}\n\n{message}", name_note(title))
}

/// `text` without a leading note about the name.
pub(crate) fn strip(text: &str) -> &str {
    let rest = text.strip_prefix(NOTE_OPEN).and_then(|rest| rest.split_once(&format!("{NOTE_CLOSE}\n\n")));
    rest.map_or(text, |(_, message)| message)
}

impl State {
    /// Whether this coordinator has a name already: one that was given (also if that is the title
    /// it was created with), or, from before Coocoo recorded that, any other title.
    fn has_name(&self) -> bool {
        match self.title_from {
            Some(from) => from != TitleFrom::Provisional,
            None => self.summary.title != if self.summary.improver { crate::improver::PROJECT_NAME } else { TITLE_BEFORE },
        }
    }
}

impl Agents {
    /// What a coordinator's starting process is told about its name.
    pub(crate) fn name_prompt(&self, agent: &Agent) -> String {
        let st = agent.state.lock();
        if st.has_name() {
            format!("Your name is “{}”: keep it unless the user wants another one.", crate::report::title(&st.summary.title))
        } else {
            "You have no name of your own yet: in your next turn you may pick one for yourself, once, with coocoo_rename_self, and then keep it unless the user wants another one.".to_owned()
        }
    }

    /// Call the coordinator `agent` after `project` while it has no name of its own. The Improver
    /// keeps its own title.
    pub(crate) fn name_after_project(&self, agent: &Arc<Agent>, project: &Project) {
        if self.is_improver_home(&project.id) {
            return;
        }
        {
            let mut st = agent.state.lock();
            let title = unnamed(&project.name);
            if st.summary.role != Some(AgentRole::Coordinator) || st.has_name() || st.summary.title == title {
                return;
            }
            st.title_from = Some(TitleFrom::Provisional);
            st.summary.title = title;
        }
        self.changed(agent);
    }

    /// At startup: the coordinators without a name, which earlier versions all called the same.
    pub(crate) fn name_coordinators(self: &Arc<Self>) {
        let me = self.clone();
        self.handle().spawn(async move {
            let list: Vec<_> = me.coordinators.lock().iter().map(|c| (c.project_id.clone(), c.agent_id.clone())).collect();
            for (project_id, agent_id) in list {
                if let (Ok(project), Ok(agent)) = (me.project(&project_id).await, me.get(&agent_id)) {
                    me.name_after_project(&agent, &project);
                }
            }
        });
    }

    /// The project was changed (`projects.update`): its coordinator, while it has no name of its
    /// own, and the roles of the whole fleet say what it is called now.
    pub fn project_changed(self: &Arc<Self>, project: &Project) -> ApiResult<()> {
        if let Some(agent) = self.coordinator_agent(&project.id).and_then(|id| self.get(&id).ok()) {
            self.name_after_project(&agent, project);
        }
        self.fleet_project_renamed(&project.id, &project.name)
    }

    /// `agents.rename`: the user (or the Fleet Coordinator for them) names the agent.
    pub(crate) async fn rename(&self, agent: &Arc<Agent>, title: &str) {
        {
            let mut st = agent.state.lock();
            st.title_from = Some(TitleFrom::Given);
            let changed = std::mem::replace(&mut st.summary.title, title.to_owned()) != title;
            // Its conversation knows the old name: it is told in the turn it is in, else in front
            // of its next prompt. A new session reads the name in its instructions.
            if changed && st.summary.role == Some(AgentRole::Coordinator) && st.summary.session_file.is_some() {
                if st.streaming {
                    let note = name_note(title);
                    st.notices.push(format!("{note} No reply needed; continue your task."));
                } else {
                    st.renamed = true;
                }
            }
        }
        self.changed(agent);
        self.deliver_notices(agent);
        // At once: a shutdown writes only agents with a process, and a given name must not get lost.
        let persisted = agent.clone();
        let _ = tokio::task::spawn_blocking(move || crate::write_meta(&persisted)).await;
    }

    /// `coocoo_rename_self`: the coordinator `caller` names itself. `asked`: the user wants it to
    /// have another name than the one it has.
    pub(crate) fn rename_self(&self, caller: &str, name: &str, asked: bool) -> ApiResult<String> {
        if self.coordinator_of(caller).is_none() {
            return Err(ApiError::invalid("only a project's coordinator can name itself"));
        }
        let name = clean_name(name)?;
        let joined: String = name.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
        if joined.contains("improver") && !self.is_improver(caller) {
            return Err(ApiError::invalid("that name could pass for the Improver, another agent; pick another one"));
        }
        let same = |agent: &Arc<Agent>| {
            let st = agent.state.lock();
            agent.id != caller && st.life != Life::Stopped && st.summary.role == Some(AgentRole::Coordinator) && st.summary.title.to_lowercase() == name.to_lowercase()
        };
        if !asked && self.agents.read().values().any(same) {
            return Err(ApiError::conflict(format!("another coordinator on this host is called “{name}” already; pick another name")));
        }
        let agent = self.get(caller)?;
        let before = {
            let mut st = agent.state.lock();
            if st.has_name() {
                let kept = |why: &str| Err(ApiError::conflict(format!("you have a name already, “{}”, and keep it{why}", st.summary.title)));
                if !asked {
                    return kept(": call this again with `userAsked: true` only if the user asked for another one");
                }
                if self.on_round(caller) {
                    return kept(" on your daily round: nobody is there who could ask for another one");
                }
            }
            (st.title_from, st.renamed) = (Some(TitleFrom::Own), false);
            std::mem::replace(&mut st.summary.title, name.clone())
        };
        self.changed(&agent);
        Ok(format!("Your name is now “{name}” (before: “{before}”). It is shown wherever you appear and stays in later sessions."))
    }
}

#[cfg(test)]
mod tests {
    use coocoo_proto::util::new_id;
    use coocoo_proto::{AgentStatus, Coordinator, Emitter, Paths};
    use serde_json::json;

    use super::*;
    use crate::AgentsConfig;

    fn start(root: &std::path::Path) -> Arc<Agents> {
        Agents::new(Emitter::new("h", 16), &Paths::under(root.to_path_buf()), AgentsConfig::default())
    }

    fn add(agents: &Agents, id: &str, title: &str, role: Option<AgentRole>) -> Arc<Agent> {
        let mut summary = crate::state::tests::summary(AgentStatus::Hibernated);
        (summary.id, summary.title, summary.project_id, summary.role) = (id.into(), title.into(), Some(id.into()), role);
        let agent = Arc::new(Agent::new(agents.root.join(id), State::new(summary, Life::Hibernated)));
        agents.agents.write().insert(id.into(), agent.clone());
        if role.is_some() {
            let c: Coordinator = serde_json::from_value(json!({
                "projectId": id, "agentId": id, "enabled": true, "time": "07:30", "timezone": "UTC", "maxAgents": 3, "createdAt": 0, "updatedAt": 0,
            }))
            .unwrap();
            agents.edit_coordinators(|list| Ok(((), { list.push(c); vec![id.to_owned()] }))).unwrap();
        }
        agent
    }

    fn setup() -> (Arc<Agents>, Arc<Agent>, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("coocoo-own-name-{}", new_id()));
        let agents = start(&root);
        let c = add(&agents, "c", TITLE_BEFORE, Some(AgentRole::Coordinator));
        (agents, c, root)
    }

    #[test]
    fn misleading_and_malformed_names_are_refused() {
        for (given, name) in [(" Ada ", "Ada"), ("Zoë  O'Neil-2", "Zoë O'Neil-2"), ("Krauser", "Krauser"), ("Łukasz", "Łukasz")] {
            assert_eq!(clean_name(given).unwrap(), name);
        }
        assert!(clean_name(&"x".repeat(MAX_NAME)).is_ok());
        let long = "x".repeat(MAX_NAME + 1);
        for bad in [
            "", "  ", "...", "42", &long, "Ada\nBob", "Ada\tBob", "Ada\u{7}", "Ada\u{202e}", "Ada\u{200b}", "Ada] [Report", "Ada” (agentId x", "Сосоо", // the last one Cyrillic
            "User", "the user", "U-s-e-r", "You", "Coocoo", "COOCOO 2", "Coo coo", "C00coo", "Fleet Coordinator", "fleet-coordinator", "Fleetcoordinator", "FLEET",
        ] {
            assert!(clean_name(bad).is_err(), "{bad:?}");
        }
    }

    #[tokio::test]
    async fn a_coordinator_names_itself_once() {
        let (agents, c, root) = setup();
        assert!(agents.name_prompt(&c).contains("no name of your own"));
        assert!(agents.rename_self("c", "Coocoo", true).is_err());
        assert_eq!(c.summary().title, TITLE_BEFORE);
        agents.rename_self("c", " Ada ", false).unwrap();
        assert_eq!(c.summary().title, "Ada");
        assert!(agents.name_prompt(&c).contains("Your name is “Ada”"));
        assert!(agents.rename_self("c", "Bob", false).unwrap_err().message.contains("“Ada”"));
        // The user wants another one; on a round nobody is there to say so.
        agents.rounds.lock().insert("c".into());
        assert!(agents.rename_self("c", "Bob", true).is_err());
        agents.rounds.lock().remove("c");
        agents.rename_self("c", "Bob", true).unwrap();
        assert_eq!(c.summary().title, "Bob");
        // A second one looks for a name of its own.
        add(&agents, "d", TITLE_BEFORE, Some(AgentRole::Coordinator));
        assert!(agents.rename_self("d", "bob", false).unwrap_err().message.contains("another coordinator"));
        agents.rename_self("d", "Cleo", false).unwrap();
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn an_agent_without_the_role_cannot_name_itself() {
        let (agents, c, root) = setup();
        // Its title does not make it one.
        let w = add(&agents, "w", TITLE_BEFORE, None);
        assert!(agents.rename_self("w", "Ada", true).is_err());
        assert_eq!(w.summary().title, TITLE_BEFORE);
        agents.coordinators.lock()[0].enabled = false;
        assert!(agents.rename_self("c", "Ada", true).is_err(), "switched off");
        assert_eq!(c.summary().title, TITLE_BEFORE);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn a_name_the_user_gave_stays_also_after_a_restart() {
        // Also when the user went back to the title it was created with.
        for given in ["Grace", TITLE_BEFORE] {
            let (agents, c, root) = setup();
            agents.handle_method("agents.rename", json!({ "id": "c", "title": given })).await.unwrap();
            assert!(agents.rename_self("c", "Ada", false).is_err() && c.summary().title == given);
            let agents = start(&root);
            let c = agents.get("c").unwrap();
            assert!(agents.name_prompt(&c).contains(&format!("Your name is “{given}”")));
            assert!(agents.rename_self("c", "Ada", false).is_err());
            assert_eq!(c.summary().title, given);
            agents.rename_self("c", "Ada", true).unwrap();
            assert_eq!(c.summary().title, "Ada");
            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[tokio::test]
    async fn its_conversation_learns_that_it_was_renamed() {
        let (agents, c, root) = setup();
        let rename = |title: &'static str| agents.handle_method("agents.rename", json!({ "id": "c", "title": title }));
        rename("Grace").await.unwrap();
        assert!(!c.state.lock().renamed, "no conversation yet: its instructions say the name");
        c.state.lock().summary.session_file = Some("/s/a.jsonl".to_owned());
        rename("Grace").await.unwrap();
        assert!(!c.state.lock().renamed, "nothing new");
        rename("Ada").await.unwrap();
        assert!(start(&root).get("c").unwrap().state.lock().renamed, "also after a restart");
        c.state.lock().leave_session(0);
        assert!(!c.state.lock().renamed);
        for title in ["Ada", "A”.]\n\nB"] {
            let told = wrap(title, "go on\n\nplease");
            assert!(told.contains("your name is now “A"));
            assert_eq!(strip(&told), "go on\n\nplease");
        }
        assert_eq!(strip("plain"), "plain");
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn a_fresh_session_keeps_the_name_and_is_told_it() {
        let (agents, c, root) = setup();
        agents.rename_self("c", "Ada", false).unwrap();
        c.state.lock().summary.session_file = Some("/s/a.jsonl".to_owned());
        agents.push_item(&c, coocoo_proto::ItemKind::User, "Release it".to_owned()).await;
        agents.start_fresh(&c, "Next", None, "day", true).await.unwrap();
        assert!(c.summary().session_file.is_none() && c.state.lock().past_sessions.len() == 1, "a fresh session");
        assert_eq!(c.summary().title, "Ada");
        assert!(agents.name_prompt(&c).contains("Your name is “Ada”"));
        let _ = std::fs::remove_dir_all(root);
    }

    fn project(id: &str, name: &str) -> Project {
        serde_json::from_value(json!({ "id": id, "hostId": "h", "name": name, "path": "/p", "addedAt": 0 })).unwrap()
    }

    #[tokio::test]
    async fn without_a_name_it_is_called_after_its_project() {
        let (agents, c, root) = setup();
        agents.project_changed(&project("c", "Webshop")).unwrap();
        assert_eq!(c.summary().title, "Webshop coordinator");
        agents.project_changed(&project("c", "Volt")).unwrap();
        assert_eq!(c.summary().title, "Volt coordinator");
        assert!(agents.name_prompt(&c).contains("no name of your own"));
        // Also after a restart it may still pick one, which the project's name does not touch.
        crate::write_meta(&c);
        let agents = start(&root);
        agents.project_changed(&project("c", "Watt")).unwrap();
        let c = agents.get("c").unwrap();
        assert_eq!(c.summary().title, "Watt coordinator");
        agents.rename_self("c", "Ada", false).unwrap();
        agents.project_changed(&project("c", "Ohm")).unwrap();
        assert_eq!(c.summary().title, "Ada");
        // A worker of that title is none, and one of an earlier version that was named 0.25's way has a name.
        let w = add(&agents, "w", TITLE_BEFORE, None);
        agents.name_after_project(&w, &project("w", "Shop"));
        assert_eq!(w.summary().title, TITLE_BEFORE);
        crate::write_meta(&c);
        let file = c.dir.join("meta.json");
        let mut old: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        old.as_object_mut().unwrap().remove("titleFrom");
        (old["named"], old["summary"]["title"]) = (json!(true), json!(TITLE_BEFORE));
        std::fs::write(&file, old.to_string()).unwrap();
        let agents = start(&root);
        agents.project_changed(&project("c", "Ohm")).unwrap();
        assert_eq!(agents.get("c").unwrap().summary().title, TITLE_BEFORE);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn records_from_before_names_still_load() {
        for (title, named) in [("Grace", true), (TITLE_BEFORE, false)] {
            let (agents, c, root) = setup();
            c.state.lock().summary.title = title.to_owned();
            crate::write_meta(&c);
            drop(agents);
            let file = c.dir.join("meta.json");
            let old: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
            assert!(old.get("named").is_none() && old.get("titleFrom").is_none(), "as an older daemon wrote it");
            let agents = start(&root);
            assert_eq!(agents.get("c").unwrap().state.lock().has_name(), named);
            assert_eq!(agents.rename_self("c", "Ada", false).is_ok(), !named);
            let _ = std::fs::remove_dir_all(root);
        }
    }
}
