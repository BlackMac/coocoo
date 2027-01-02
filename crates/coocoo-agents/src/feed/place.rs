//! Which project an entry of the Feed belongs to.
//!
//! - A new entry goes to the project in whose folder its agent works, a linked worktree included, and
//!   not to the one the agent is listed under when that is another: the work, its commit and the rule
//!   are of that folder ([`closest`]).
//! - The user moves an entry that is shown to another project of this host (`feed.move`). It counts there
//!   from then on, comments too. What is known of its commit stays with the repository it was made in,
//!   and so do the rights to change it: [`Stored::made_in`].

use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct MoveParams {
    id: String,
    project_id: String,
}

/// An agent of this host that writes in the Feed.
pub(super) struct Writer {
    id: String,
    /// The project it is listed under.
    pub listed: String,
    /// The one its work belongs to.
    pub project: String,
}

impl Writer {
    pub fn wrote(&self, stored: &Stored) -> bool {
        stored.source.agent.as_ref().is_some_and(|a| a.id == self.id)
    }
}

/// Of those with a folder around the agent's, the project whose folder is the closest; `None`: none has.
fn closest<'a>(me: &coocoo_proto::AgentSummary, projects: &'a [Project]) -> Option<&'a str> {
    // Links, and on macOS the case of letters, name one folder in several ways.
    let real = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let cwd = real(Path::new(&me.cwd));
    // A project that is somebody's whole home would claim everything they do.
    let home = std::env::var_os("HOME").map(PathBuf::from);
    // How deep the folder lies, and between several at the same place what speaks for one of them.
    let mut best: Option<((usize, u8), &str)> = None;
    let mut take = |root: &Path, weight: u8, id: &'a str| {
        let rank = (root.components().count(), weight);
        if cwd.starts_with(root) && best.is_none_or(|(b, _)| rank > b) {
            best = Some((rank, id));
        }
    };
    for p in projects {
        let listed = me.project_id.as_deref() == Some(p.id.as_str());
        let folder = real(Path::new(&p.path));
        if !home.as_ref().is_some_and(|h| h.starts_with(&folder)) {
            take(&folder, 2 + u8::from(listed), &p.id);
        }
        if listed && let Some(worktree) = &me.worktree {
            take(&real(Path::new(&worktree.path)), 4, &p.id);
        }
        // A project may be a folder inside its repository: then it is the same folder in the copies. One
        // that is a linked worktree itself has no claim to the others.
        let trees = p.git.iter().flat_map(|g| &g.worktrees);
        let inside = trees.clone().filter(|w| w.is_main).find_map(|w| folder.strip_prefix(real(Path::new(&w.path))).ok().map(Path::to_path_buf));
        let linked: Vec<PathBuf> = trees.filter(|w| !w.is_main).map(|w| real(Path::new(&w.path))).collect();
        if let Some(inside) = inside.filter(|_| !linked.iter().any(|w| folder.starts_with(w))) {
            for worktree in linked {
                take(&worktree.join(&inside), u8::from(listed), &p.id);
            }
        }
    }
    best.map(|(_, id)| id)
}

impl Agents {
    pub(super) async fn writer(&self, agent: &Agent) -> ApiResult<Writer> {
        let me = agent.summary();
        let listed = me.project_id.clone().ok_or_else(|| ApiError::invalid("not stored: you belong to no project, and the Feed is about projects"))?;
        let projects: Vec<Project> = serde_json::from_value(self.orch()?.call(None, "projects.list".to_owned(), json!({})).await?)?;
        let project = closest(&me, &projects).filter(|id| !self.is_improver_project(id)).map_or_else(|| listed.clone(), str::to_owned);
        Ok(Writer { id: me.id, listed, project })
    }

    /// The user puts an entry that is shown under another project of this host.
    pub(super) async fn feed_move(&self, p: MoveParams) -> ApiResult<Value> {
        if current_origin().is_none_or(|o| o.actor != Actor::User) {
            return Err(ApiError::new("forbidden", "only the user moves what is in the Feed"));
        }
        let project = self.project(&p.project_id).await?;
        if self.is_improver_project(&project.id) {
            return Err(ApiError::invalid("the Improver's own project has no entries in the Feed"));
        }
        let redactor = self.project_redactor(Some(&project.id));
        let entry = {
            let mut feed = self.feed.lock();
            let mut stored = feed.entries.get(&p.id).filter(|s| !s.waiting).cloned().ok_or_else(|| ApiError::not_found(format_args!("entry {} of the Feed", p.id)))?;
            if stored.entry.project_id == project.id {
                return ok(stored.entry);
            }
            let made_in = stored.made_in().to_owned();
            stored.source.project = (made_in != project.id).then_some(made_in);
            stored.entry.project_id = project.id.clone();
            stored.entry.project_name = project.name;
            // Its coordinator gets the entry with a comment: no values of this project's secrets either.
            stored.entry.each_text(|text| {
                redactor.redact_string(text);
            });
            feed.put(stored.clone())?;
            stored.entry
        };
        self.record(|| InsightEvent::new("feed.move").project(Some(project.id)));
        self.feed_changed();
        ok(entry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(id: &str, path: &str, worktrees: &[(&str, bool)]) -> Project {
        let trees: Vec<Value> = worktrees.iter().map(|(path, main)| json!({ "path": path, "branch": null, "head": null, "isMain": main })).collect();
        let git = (!trees.is_empty()).then(|| json!({ "ahead": 0, "behind": 0, "changed": 0, "worktrees": trees }));
        serde_json::from_value(json!({ "id": id, "hostId": "h", "name": id, "path": path, "addedAt": 0, "git": git })).unwrap()
    }

    fn found(listed: &str, cwd: &str, worktree: Option<&str>, projects: &[Project]) -> Option<String> {
        let mut me = crate::state::tests::summary(coocoo_proto::AgentStatus::Idle);
        me.project_id = Some(listed.to_owned());
        me.cwd = cwd.to_owned();
        me.worktree = worktree.map(|path| coocoo_proto::WorktreeRef { path: path.to_owned(), branch: "b".into(), base: "main".into() });
        closest(&me, projects).map(str::to_owned)
    }

    #[test]
    fn the_closest_folder_counts() {
        let shop = [("/x/shop", true), ("/w/shop-1", false)];
        let all = [project("home", "/x", &[]), project("shop", "/x/shop", &shop), project("app", "/x/shop/app", &shop), project("garden", "/x/garden", &[])];
        let of = |listed: &str, cwd: &str| found(listed, cwd, None, &all);
        assert_eq!(of("garden", "/x/shop/src").as_deref(), Some("shop"));
        assert_eq!(of("garden", "/w/shop-1").as_deref(), Some("shop"), "its worktree");
        assert_eq!(of("shop", "/x/shop/app/src").as_deref(), Some("app"), "one inside the other");
        assert_eq!(of("shop", "/w/shop-1/app").as_deref(), Some("app"), "also in a worktree");
        assert_eq!(of("garden", "/x/other").as_deref(), Some("home"));
        assert_eq!(of("garden", "/x/shop-old").as_deref(), Some("home"), "not by the beginning of a name");
        assert_eq!(of("garden", "/elsewhere"), None);
        // The worktree Coocoo made for it is at the top of the repository, where `shop` has one too.
        assert_eq!(found("app", "/w/shop-1", Some("/w/shop-1"), &all).as_deref(), Some("app"));
        // Made a moment ago, git was not asked again yet.
        assert_eq!(found("garden", "/x/shop/.w/2", Some("/x/shop/.w/2"), &all).as_deref(), Some("garden"));
    }

    #[test]
    fn a_project_that_is_a_linked_worktree_has_only_that() {
        let trees = [("/x/shop", true), ("/w/beta", false), ("/w/shop-1", false)];
        let all = [project("beta", "/w/beta", &trees), project("shop", "/x/shop", &trees)];
        for (cwd, whose) in [("/w/beta", "beta"), ("/w/shop-1", "shop"), ("/x/shop", "shop")] {
            assert_eq!(found("other", cwd, None, &all).as_deref(), Some(whose), "{cwd}");
        }
    }
}
