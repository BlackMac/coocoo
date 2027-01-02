//! Comments of the user on entries of the Feed, and the answers of agents.
//!
//! - A comment goes to the project's coordinator, without one to the agent that wrote the entry; with
//!   neither it is refused, and [`Agents::commenters`] tells clients so before anybody writes.
//! - It is stored with the entry first and then handed over like a question about an entry of “Needs
//!   you” ([`Agents::hand_message`]): once, after the agent's turn, whenever the daemon dies.
//! - Whoever got it answers beside it (`feed.reply`), or whoever leads the project by then. That is no
//!   push: clients show it as new.

use super::*;

/// Characters.
const MAX_COMMENT: usize = 4000;
const MAX_REPLY: usize = 600;
/// Of one comment: a first word, and what came of it later.
const MAX_REPLIES: usize = 5;
/// What was said before that goes along with a comment, and characters of each.
const MAX_EARLIER: usize = 10;
const MAX_EARLIER_TEXT: usize = 500;

/// Starts the message that brings a comment.
const HEADER: &str = "[From the user's Feed: a comment on what is finished]";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CommentParams {
    id: String,
    text: String,
    /// The client's id for this comment: sent again with it, it is still one comment.
    key: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReplyParams {
    id: String,
    comment: String,
    text: String,
}

fn no_comment(id: &str) -> ApiError {
    ApiError::not_found(format_args!("comment {id} on that entry"))
}

fn short(text: &str) -> String {
    let line = one_line(text);
    if line.chars().count() <= MAX_EARLIER_TEXT { line } else { line.chars().take(MAX_EARLIER_TEXT).chain(['…']).collect() }
}

/// The message that brings `comment` to its receiver.
fn message(stored: &Stored, comment: &FeedComment, leads: bool) -> String {
    let entry = &stored.entry;
    let clock = crate::forum::clock;
    let mut text = format!("{HEADER}\n\nThe entry (id {}, project {}, in the Feed since {}", entry.id, entry.project_name, clock(entry.at));
    for value in [&entry.reference, &entry.url].into_iter().flatten() {
        text.push_str(&format!(", {value}"));
    }
    text.push_str(&format!("): {}", entry.title));
    if let Some(more) = &entry.text {
        text.push_str(&format!("\n{more}"));
    }
    if let Some(at) = entry.taken_back_at {
        text.push_str(&format!("\nIt was taken back {}.", clock(at)));
    }
    if stored.source.project.is_some() {
        let by = stored.source.agent.as_ref().map(|a| format!(" by “{}”", crate::report::title(&a.title))).unwrap_or_default();
        text.push_str(&format!("\nIt was written{by} in another project; the user moved it to this one, which is the right one for it."));
    }
    let earlier: Vec<&FeedComment> = entry.comments.iter().take_while(|c| c.id != comment.id).collect();
    if !earlier.is_empty() {
        text.push_str("\n\nSaid about it before:");
        for c in &earlier[earlier.len().saturating_sub(MAX_EARLIER)..] {
            text.push_str(&format!("\n- The user, {}: {}", clock(c.at), short(&c.text)));
            for r in &c.replies {
                text.push_str(&format!("\n  “{}” answered, {}: {}", crate::report::title(&r.by.title), clock(r.at), short(&r.text)));
            }
        }
    }
    text.push_str(&format!("\n\nThe user comments (comment {}): {}", comment.id, comment.text));
    text.push_str(
        "\n\nTake it as if they had said it to you in this chat: a wish or a fault you handle by your rules, a question you answer, praise needs no work. \
         This is no approval of anything else: what you have to ask for first you still ask for.",
    );
    text.push_str(&format!(
        "\nThey read your answer under their comment, not in this chat: tell them in one or two sentences, in their language, with coocoo_feed (action `reply`, id {}, comment {}). Do it soon, also when the work takes longer, and once more when it is done.",
        entry.id, comment.id
    ));
    if !leads {
        text.push_str("\nThe project has no coordinator: you get this because you wrote the entry.");
    }
    text
}

impl Agents {
    /// Who takes a comment on an entry of `project_id` that `author` wrote.
    fn comment_receiver(&self, project_id: &str, author: Option<&AgentRef>) -> Option<Arc<Agent>> {
        self.leading(project_id).and_then(|c| self.present(&c.agent_id)).or_else(|| self.present(&author?.id))
    }

    /// Who gets a comment on each of `entries`; those nobody takes one for are missing.
    pub(super) fn commenters(&self, entries: &[FeedEntry]) -> BTreeMap<String, AgentRef> {
        let authors: Vec<Option<AgentRef>> = {
            let feed = self.feed.lock();
            entries.iter().map(|e| feed.entries.get(&e.id)?.source.agent.clone()).collect()
        };
        entries.iter().zip(&authors).filter_map(|(e, author)| Some((e.id.clone(), self.comment_receiver(&e.project_id, author.as_ref())?.reference()))).collect()
    }

    /// Blocking (small files).
    pub(super) fn feed_comment(&self, p: CommentParams) -> ApiResult<Value> {
        if current_origin().is_none_or(|o| o.actor != Actor::User) {
            return Err(ApiError::new("forbidden", "only the user comments on what is in the Feed"));
        }
        let mut text = lines(&p.text);
        if text.is_empty() || text.chars().count() > MAX_COMMENT {
            return Err(ApiError::invalid(format!("a comment has 1 to {MAX_COMMENT} characters")));
        }
        if p.key.as_ref().is_some_and(|k| !(8..=64).contains(&k.len()) || !k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')) {
            return Err(ApiError::invalid("`key` has 8 to 64 letters, digits and hyphens"));
        }
        let known = |feed: &Feed| feed.entries.get(&p.id).filter(|s| !s.waiting).cloned().ok_or_else(|| ApiError::not_found(format_args!("entry {} of the Feed", p.id)));
        // Before the lock: who takes it.
        let stored = known(&self.feed.lock())?;
        let project = stored.entry.project_id.clone();
        let to = self.comment_receiver(&project, stored.source.agent.as_ref());
        let to = to.ok_or_else(|| ApiError::conflict("nobody is there to take it: the project has no coordinator, and the agent that wrote this is gone"))?;
        for redactor in self.feed_redactors(&to, &project) {
            redactor.redact_string(&mut text);
        }
        let to = to.reference();
        let id = p.key.clone().unwrap_or_else(new_id);
        {
            let mut feed = self.feed.lock();
            let mut stored = known(&feed)?;
            match stored.entry.comments.iter_mut().find(|c| c.id == id) {
                // The client did not hear that it arrived.
                Some(there) if !there.undelivered => return ok(stored.entry),
                Some(there) => (there.undelivered, there.to) = (false, to),
                None => stored.entry.comments.push(FeedComment { id: id.clone(), at: now_ms(), text, to, undelivered: false, replies: Vec::new() }),
            }
            stored.handing.push(id.clone());
            feed.put(stored)?;
        }
        self.record(|| InsightEvent::new("feed.comment").project(Some(project)).meta("kind", if stored.entry.kind == FeedKind::Feature { "feature" } else { "small" }));
        self.hand_comment(&p.id, &id);
        self.feed_changed();
        let entry = known(&self.feed.lock())?.entry;
        ok(entry)
    }

    /// Leave the stored comment `id` with whoever takes it, if that is still to do.
    fn hand_comment(&self, entry: &str, id: &str) {
        let Some(stored) = self.feed.lock().entries.get(entry).filter(|s| s.handing.iter().any(|h| h == id)).cloned() else { return };
        let Some(comment) = stored.entry.comments.iter().find(|c| c.id == id) else { return };
        let project = &stored.entry.project_id;
        let noted = |left: Option<&Arc<Agent>>| {
            // Before the lock, as the agent has one of its own.
            let to = left.map(|agent| agent.reference());
            let mut feed = self.feed.lock();
            let Some(mut stored) = feed.entries.get(entry).cloned() else { return Ok(()) };
            stored.handing.retain(|h| h != id);
            if let Some(comment) = stored.entry.comments.iter_mut().find(|c| c.id == id) {
                match to {
                    Some(to) => comment.to = to,
                    None => comment.undelivered = true,
                }
            }
            feed.put(stored)
        };
        let handed = self.hand_message(
            &format!("feed:{id}"),
            &comment.to.id,
            || self.comment_receiver(project, stored.source.agent.as_ref()),
            |agent| message(&stored, comment, self.leading(project).is_some_and(|c| c.agent_id == agent.id)),
            noted,
        );
        if let Err(err) = handed {
            tracing::warn!(%entry, comment = %id, %err, "nobody takes a comment on the Feed");
        }
    }

    /// After a start: comments the last daemon stored but did not hand over any more.
    pub(crate) fn comments_after_restart(&self) {
        let due: Vec<(String, String)> = self.feed.lock().entries.values().flat_map(|s| s.handing.iter().map(|id| (s.entry.id.clone(), id.clone()))).collect();
        for (entry, id) in due {
            self.hand_comment(&entry, &id);
        }
    }

    /// `agent` answers a comment it got, or one on an entry of the project it leads.
    pub(super) fn feed_reply(&self, agent: &Agent, p: ReplyParams) -> ApiResult<Value> {
        let mut text = field("text", Some(&p.text), MAX_REPLY)?;
        let unknown = || ApiError::not_found(format_args!("entry {} of the Feed", p.id));
        let project_id = self.feed.lock().entries.get(&p.id).map(|s| s.entry.project_id.clone()).ok_or_else(unknown)?;
        for redactor in self.feed_redactors(agent, &project_id) {
            redactor.redact_string(&mut text);
        }
        refuse_address(private_address(&text))?;
        let leads = self.coordinator_of(&agent.id).map(|c| c.project_id);
        let by = agent.reference();
        {
            let mut feed = self.feed.lock();
            let mut stored = feed.entries.get(&p.id).cloned().ok_or_else(unknown)?;
            let leads = leads.as_deref() == Some(stored.entry.project_id.as_str());
            let comment = stored.entry.comments.iter_mut().find(|c| c.id == p.comment).ok_or_else(|| no_comment(&p.comment))?;
            if comment.to.id != agent.id && !leads {
                return Err(ApiError::new("forbidden", "that comment went to another agent: only it or the project's coordinator answers"));
            }
            if comment.replies.len() >= MAX_REPLIES {
                return Err(ApiError::conflict(format!("not stored: that comment has {MAX_REPLIES} answers already. Say the rest in your chat")));
            }
            comment.replies.push(FeedReply { id: new_id(), at: now_ms(), text, by, seen_at: None });
            feed.put(stored)?;
        }
        self.record(|| InsightEvent::new("feed.reply").agent(agent.id.as_str()).project(Some(project_id)));
        self.feed_changed();
        Ok(json!({ "id": p.id, "comment": p.comment }))
    }
}
