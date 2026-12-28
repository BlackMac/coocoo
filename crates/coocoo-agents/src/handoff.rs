//! The handoff note a fresh omp session starts with (`agents.prompt` with a fresh context): what
//! the chat covered so far, built from what Coocoo has already (the timeline, the todos, the
//! working tree), without a model call. On a large context with a cold prompt cache that call
//! would be the expensive request the fresh session avoids.
//!
//! The note goes out in front of the first prompt of the new session; [`strip`] takes it off
//! again where the message comes back as the user's (the chat shows it at the `contextCut`
//! item instead).

use std::borrow::Cow;
use std::path::Path;

use coocoo_proto::{DiffFile, ItemKind, TimelineItem, TodoPhase, ToolStatus};
use serde_json::Value;

/// First characters of every note.
const OPEN: &str = "[Coocoo handoff: ";
/// Last line of every note; never occurs inside one ([`clean`]).
const CLOSE: &str = "[End of the handoff; the user's message follows.]";
/// Tasks whose last answer is included.
const FULL_TASKS: usize = 3;
/// Characters kept of such an answer.
const ANSWER_CHARS: usize = 3000;
/// Older tasks listed with one line each (the newest ones).
const BRIEF_TASKS: usize = 20;
const LINE_CHARS: usize = 160;
/// The user's messages listed for such a task (the latest ones), and the characters kept of each.
const TASK_PROMPTS: usize = 4;
const PROMPT_CHARS: usize = 240;
const MAX_TODOS: usize = 30;
const MAX_CHANGES: usize = 40;

/// One task of the chat: from the message that started it to the last answer before the next.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Task {
    /// The agent's own summary of it (`coocoo_task_summary`).
    pub summary: Option<String>,
    /// The user's messages in it, oldest first.
    pub prompts: Vec<String>,
    /// The agent's last answer in it.
    pub answer: Option<String>,
}

impl Task {
    fn is_empty(&self) -> bool {
        self.summary.is_none() && self.prompts.is_empty() && self.answer.is_none()
    }

    /// What it was about, on one line.
    fn title(&self) -> String {
        let text = self.summary.as_deref().or(self.prompts.first().map(String::as_str)).unwrap_or("(untitled)");
        one_line(text, LINE_CHARS)
    }

    /// The messages worth listing below the title: all of them, except the one the title is.
    fn listed_prompts(&self) -> &[String] {
        if self.summary.is_some() { &self.prompts } else { self.prompts.get(1..).unwrap_or_default() }
    }
}

/// What a timeline item says about the tasks.
enum Step {
    Prompt(String),
    Answer(String),
    Summary(String),
}

/// The tasks in `items` (a timeline, oldest first): a new one starts with the user's message
/// before a `coocoo_task_summary` call of the agent; what came before the first such message is
/// a task of its own.
pub(crate) fn tasks(items: impl IntoIterator<Item = TimelineItem>) -> Vec<Task> {
    let steps: Vec<Step> = items
        .into_iter()
        .filter_map(|item| match item.kind {
            // A slash command is not part of the conversation.
            ItemKind::User => item.text.filter(|t| !t.trim().is_empty() && !t.trim_start().starts_with('/')).map(Step::Prompt),
            ItemKind::Assistant if !item.partial => item.text.filter(|t| !t.trim().is_empty()).map(Step::Answer),
            ItemKind::Tool => item.tool.as_ref().and_then(task_summary).map(Step::Summary),
            _ => None,
        })
        .collect();
    // Where each task starts.
    let mut starts = vec![0];
    let mut last_prompt = None;
    for (at, step) in steps.iter().enumerate() {
        match step {
            Step::Prompt(_) => last_prompt = Some(at),
            Step::Summary(_) => {
                let start = last_prompt.unwrap_or(at);
                if starts.last().is_some_and(|last| start > *last) {
                    starts.push(start);
                }
            }
            Step::Answer(_) => {}
        }
    }
    let mut steps = steps.into_iter().enumerate().peekable();
    let mut done = Vec::new();
    for end in starts.into_iter().skip(1).chain([usize::MAX]) {
        let mut task = Task::default();
        while let Some((_, step)) = steps.next_if(|(at, _)| *at < end) {
            match step {
                // A message sent again (the way back from a fresh start repeats it) counts once.
                Step::Prompt(text) if task.prompts.last() == Some(&text) => {}
                Step::Prompt(text) => task.prompts.push(text),
                Step::Answer(text) => task.answer = Some(text),
                Step::Summary(text) => task.summary = Some(text),
            }
        }
        if !task.is_empty() {
            done.push(task);
        }
    }
    done
}

/// The summary a finished `coocoo_task_summary` call set.
fn task_summary(tool: &coocoo_proto::ToolCall) -> Option<String> {
    if tool.name != "coocoo_task_summary" || tool.status != ToolStatus::Ok {
        return None;
    }
    let args: Value = serde_json::from_str(&tool.args).ok()?;
    args.get("summary")?.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
}

/// `text` on one line of at most `max` characters.
fn one_line(text: &str, max: usize) -> String {
    let mut line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > max {
        line = line.chars().take(max - 1).collect();
        line.push('…');
    }
    line
}

/// Text that goes into a note: it must not end the note early.
fn clean(text: &str) -> Cow<'_, str> {
    if text.contains(CLOSE) { Cow::Owned(text.replace(CLOSE, "[End of the handoff]")) } else { Cow::Borrowed(text) }
}

/// The id omp's `session://<id>` takes for a session file (`<time>_<id>.jsonl`).
fn session_id(file: &str) -> Option<&str> {
    let stem = Path::new(file).file_stem()?.to_str()?;
    stem.rsplit_once('_').map(|(_, id)| id).filter(|id| !id.is_empty())
}

/// What a fresh session is told about the chat so far.
pub(crate) struct Handoff<'a> {
    pub tasks: &'a [Task],
    pub todos: &'a [TodoPhase],
    /// Uncommitted changes in `cwd`; `None` when it is not a git repository.
    pub changes: Option<&'a [DiffFile]>,
    pub cwd: &'a str,
    /// The session the chat leaves.
    pub session_file: &'a str,
}

impl Handoff<'_> {
    pub(crate) fn render(&self) -> String {
        let mut out = format!(
            "{OPEN}this chat continues in a fresh session, so you do not see the earlier conversation. \
What it covered is below; treat it as background, the user's message after it is what to work on.]\n"
        );
        let full_from = self.tasks.len().saturating_sub(FULL_TASKS);
        let (older, recent) = self.tasks.split_at(full_from);
        if !older.is_empty() {
            out.push_str("\nEarlier tasks, oldest first:\n");
            let skipped = older.len().saturating_sub(BRIEF_TASKS);
            if skipped > 0 {
                out.push_str(&format!("- ({skipped} older ones left out)\n"));
            }
            for task in &older[skipped..] {
                out.push_str(&format!("- {}\n", clean(&task.title())));
            }
        }
        if !recent.is_empty() {
            out.push_str(if older.is_empty() { "\nTasks so far, with your last answer in each:\n" } else { "\nThe latest tasks, with your last answer in each:\n" });
            for task in recent {
                out.push_str(&format!("\n## {}\n", clean(&task.title())));
                let prompts = task.listed_prompts();
                if !prompts.is_empty() {
                    out.push_str("The user's messages in it:\n");
                    let skipped = prompts.len().saturating_sub(TASK_PROMPTS);
                    if skipped > 0 {
                        out.push_str(&format!("- ({skipped} earlier ones left out)\n"));
                    }
                    for prompt in &prompts[skipped..] {
                        out.push_str(&format!("- {}\n", clean(&one_line(prompt, PROMPT_CHARS))));
                    }
                    out.push_str("Your last answer:\n");
                }
                match &task.answer {
                    Some(answer) => {
                        let answer = answer.trim();
                        let cut: String = answer.chars().take(ANSWER_CHARS).collect();
                        out.push_str(&clean(&cut));
                        out.push('\n');
                        if cut.len() < answer.len() {
                            out.push_str("[… cut; the rest is in the earlier session]\n");
                        }
                    }
                    None => out.push_str("(no answer yet)\n"),
                }
            }
        }
        let open: Vec<(&str, &str)> = self
            .todos
            .iter()
            .flat_map(|phase| phase.tasks.iter())
            .filter(|t| matches!(t.status.as_str(), "pending" | "in_progress"))
            .map(|t| (t.status.as_str(), t.content.as_str()))
            .collect();
        if !open.is_empty() {
            out.push_str("\nOpen todos of the earlier session (its todo list is gone):\n");
            for (status, content) in open.iter().take(MAX_TODOS) {
                let mark = if *status == "in_progress" { " (in progress)" } else { "" };
                out.push_str(&format!("- {}{mark}\n", clean(&one_line(content, LINE_CHARS))));
            }
            if open.len() > MAX_TODOS {
                out.push_str(&format!("- … and {} more\n", open.len() - MAX_TODOS));
            }
        }
        if let Some(changes) = self.changes.filter(|c| !c.is_empty()) {
            out.push_str(&format!("\nUncommitted changes in {}:\n", self.cwd));
            for file in changes.iter().take(MAX_CHANGES) {
                out.push_str(&format!("{} {} (+{} −{})\n", file.status, clean(&file.path), file.additions, file.deletions));
            }
            if changes.len() > MAX_CHANGES {
                out.push_str(&format!("… and {} more files\n", changes.len() - MAX_CHANGES));
            }
        }
        out.push_str("\nThe earlier conversation is ");
        match session_id(self.session_file) {
            Some(id) => out.push_str(&format!("at `session://{id}` (file `{}`)", self.session_file)),
            None => out.push_str(&format!("in the file `{}`", self.session_file)),
        }
        out.push_str(". Look a detail up there only when you need it, with a narrow read or a search; do not load it whole.\n\n");
        out.push_str(CLOSE);
        out
    }
}

/// `note` with the information that the project moved to another folder since.
pub(crate) fn moved(note: &str, from: &str, to: &str) -> String {
    let body = note.strip_suffix(CLOSE).unwrap_or(note);
    format!(
        "{body}The project's folder changed from {from} to {to}: work in {to}, your current directory. Relative paths and \
statements about the project directory in the earlier conversation refer to {from}.\n\n{CLOSE}"
    )
}

/// The note of an agent that goes on with what another one did ([`crate::improver`]).
pub(crate) fn successor(about: &str, last_answer: Option<&str>) -> String {
    let said = last_answer.map(|text| format!("\n\nIts last answer:\n{}", clean(&coocoo_proto::util::truncate(text, ANSWER_CHARS)))).unwrap_or_default();
    format!("{OPEN}{}{said}\n{CLOSE}", clean(about))
}

/// The first prompt of a fresh session: the note, then the user's message.
pub(crate) fn wrap(note: &str, message: &str) -> String {
    format!("{note}\n\n{message}")
}

/// `text` without a leading handoff note.
pub(crate) fn strip(text: &str) -> &str {
    if !text.starts_with(OPEN) {
        return text;
    }
    match text.find(CLOSE) {
        Some(at) => text[at + CLOSE.len()..].trim_start_matches('\n'),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use coocoo_proto::{TodoTask, ToolCall};

    use super::*;

    fn item(seq: u64, kind: ItemKind, text: &str) -> TimelineItem {
        TimelineItem { seq, id: seq.to_string(), ts: seq as i64, kind, text: Some(text.to_owned()), tool: None, partial: false, images: Vec::new(), from: Vec::new(), quiet: None }
    }

    fn summary_call(seq: u64, summary: &str, status: ToolStatus) -> TimelineItem {
        let tool = ToolCall {
            name: "coocoo_task_summary".into(),
            intent: None,
            args: serde_json::json!({ "summary": summary }).to_string(),
            status,
            output: None,
            duration_ms: None,
            subagents: Vec::new(),
            wait: None,
        };
        TimelineItem { tool: Some(tool), text: None, ..item(seq, ItemKind::Tool, "") }
    }

    fn task(summary: Option<&str>, prompts: &[&str], answer: Option<&str>) -> Task {
        Task { summary: summary.map(Into::into), prompts: prompts.iter().map(|p| (*p).to_owned()).collect(), answer: answer.map(Into::into) }
    }

    #[test]
    fn a_task_runs_from_its_first_message_to_the_last_answer_before_the_next() {
        let items = vec![
            item(1, ItemKind::User, "fix the login"),
            summary_call(2, "Fix the login bug", ToolStatus::Ok),
            item(3, ItemKind::Assistant, "looking"),
            item(4, ItemKind::Assistant, "fixed it"),
            // A follow-up in the same task.
            item(5, ItemKind::User, "and the logout?"),
            item(6, ItemKind::Assistant, "logout too"),
            item(7, ItemKind::User, "now the docs"),
            // Said before the summary call: part of the new task already.
            item(8, ItemKind::Assistant, "on it"),
            // A failed call names nothing.
            summary_call(9, "ignored", ToolStatus::Error),
            summary_call(10, "Write the docs", ToolStatus::Ok),
            item(11, ItemKind::Assistant, "docs written"),
            // Renamed without a new message: still the same task.
            summary_call(12, "Write and publish the docs", ToolStatus::Ok),
            // Neither a slash command nor a repeated message adds to it.
            item(13, ItemKind::User, "/context"),
            item(14, ItemKind::Command, "Context: 42% used"),
            item(15, ItemKind::User, "publish them"),
            item(16, ItemKind::Assistant, "published (says the fresh session)"),
            item(17, ItemKind::Notice, "Back to the full context: the earlier session continues"),
            item(18, ItemKind::User, "publish them"),
            item(19, ItemKind::Assistant, "published"),
        ];
        assert_eq!(
            tasks(items),
            [
                task(Some("Fix the login bug"), &["fix the login", "and the logout?"], Some("logout too")),
                task(Some("Write and publish the docs"), &["now the docs", "publish them"], Some("published")),
            ]
        );
    }

    #[test]
    fn what_came_before_the_first_summary_is_a_task_named_by_its_first_message() {
        let mut streaming = item(3, ItemKind::Assistant, "half an ans");
        streaming.partial = true;
        let chat = vec![item(1, ItemKind::User, "hello\nthere"), item(2, ItemKind::Assistant, "hi"), streaming, item(4, ItemKind::Notice, "Hibernated")];
        let untitled = tasks(chat.clone());
        assert_eq!(untitled, [task(None, &["hello\nthere"], Some("hi"))]);
        assert_eq!(untitled[0].title(), "hello there");
        assert!(tasks(Vec::new()).is_empty());

        let mut later = chat;
        later.extend([item(5, ItemKind::User, "build it"), summary_call(6, "Build", ToolStatus::Ok)]);
        assert_eq!(tasks(later), [task(None, &["hello\nthere"], Some("hi")), task(Some("Build"), &["build it"], None)]);
    }

    fn handoff<'a>(tasks: &'a [Task], todos: &'a [TodoPhase], changes: Option<&'a [DiffFile]>) -> Handoff<'a> {
        Handoff { tasks, todos, changes, cwd: "/repo", session_file: "/s/2026-12-21T08-12-12-914Z_01a297a8-82f2.jsonl" }
    }

    #[test]
    fn the_latest_tasks_come_with_their_answer_and_older_ones_on_one_line() {
        let tasks: Vec<Task> = (1..=30).map(|n| task(Some(&format!("Task {n}")), &[], Some(&format!("answer {n}")))).collect();
        let note = handoff(&tasks, &[], None).render();
        // 27 older tasks: the newest 20 of them are listed, 7 are counted.
        assert!(note.contains("- (7 older ones left out)\n- Task 8\n"), "{note}");
        assert!(note.contains("- Task 27\n") && !note.contains("- Task 28\n"));
        assert!(!note.contains("answer 27"));
        for n in 28..=30 {
            assert!(note.contains(&format!("\n## Task {n}\nanswer {n}\n")), "{note}");
        }
        assert!(note.contains("`session://01a297a8-82f2`"));
        assert!(note.starts_with(OPEN) && note.ends_with(CLOSE));
    }

    #[test]
    fn long_answers_are_cut_and_open_todos_and_changes_are_listed() {
        let long = "ä".repeat(ANSWER_CHARS + 50);
        let many: Vec<String> = (1..=6).map(|n| format!("message {n}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        let tasks = [task(None, &["first prompt"], Some(&long)), task(Some("Second"), &many, None)];
        let todo = |content: &str, status: &str| TodoTask { content: content.into(), status: status.into() };
        let todos = [TodoPhase { name: "P".into(), tasks: vec![todo("done one", "completed"), todo("doing one", "in_progress"), todo("open one", "pending"), todo("dropped", "abandoned")] }];
        let changes = [DiffFile { path: "src/a.rs".into(), old_path: None, status: "M".into(), additions: 3, deletions: 1, binary: false, patch: "@@ secret patch".into() }];
        let note = handoff(&tasks, &todos, Some(&changes)).render();
        assert!(note.contains(&format!("## first prompt\n{}\n[… cut; the rest is in the earlier session]\n", "ä".repeat(ANSWER_CHARS))));
        // A task named by its only message does not repeat it; a summarized one lists the
        // latest messages.
        assert!(note.contains("## Second\nThe user's messages in it:\n- (2 earlier ones left out)\n- message 3\n- message 4\n- message 5\n- message 6\nYour last answer:\n(no answer yet)\n"), "{note}");
        assert!(note.contains("- doing one (in progress)\n- open one\n"));
        assert!(!note.contains("done one") && !note.contains("dropped"));
        assert!(note.contains("Uncommitted changes in /repo:\nM src/a.rs (+3 −1)\n"));
        assert!(!note.contains("secret patch"), "patches stay out");
        // Without a git repository and todos those sections are left out.
        let bare = handoff(&tasks, &[], None).render();
        assert!(!bare.contains("Uncommitted") && !bare.contains("Open todos"));
    }

    #[test]
    fn strip_returns_the_users_message() {
        let tasks = [task(Some("T"), &[], Some(&format!("an answer quoting the marker {CLOSE} in its text")))];
        let note = handoff(&tasks, &[], None).render();
        assert_eq!(note.matches(CLOSE).count(), 1, "quoted markers are defused");
        assert_eq!(strip(&wrap(&note, "do the next thing\n\nplease")), "do the next thing\n\nplease");
        let note = moved(&note, "/old", "/new");
        assert!(note.contains("changed from /old to /new"));
        assert_eq!(strip(&wrap(&note, "go on")), "go on");
        // Anything else stays as it is, also a message that only mentions the markers.
        assert_eq!(strip("plain message"), "plain message");
        let mention = format!("why does it say {OPEN}…{CLOSE} here?");
        assert_eq!(strip(&mention), mention);
    }
}
