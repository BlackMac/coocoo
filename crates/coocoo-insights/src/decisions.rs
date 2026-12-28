//! Questions the user only nods through: how often a reply to an agent's question or
//! recommendation does nothing but agree, how often that was about something that stays the
//! user's in any case, and how often the user takes back what an agent did without asking.
//! Counted from the agents' timelines without a model; the word lists are rough and know a few
//! languages, so whoever draws conclusions reads the [`Case`]s first.
//!
//! - **Chat**: a person's message ([`crate::prompts`]) after an agent's final answer that asks or
//!   recommends something ([`asks`]). It only agrees when every word of it is in [`AGREE`] or
//!   [`FILLER`]. What agents pass on to each other is no person's message, so a question that went
//!   through a coordinator counts once, where the user answered it.
//! - **Dialogs**: `ask` forms the user submitted. It only agrees when every field has the value the
//!   form came with. Forms omp submitted by itself after `ask.timeout` say so and do not count, nor
//!   do answers another agent gave for the user. A copy in a coordinator's chat is no form of its own.
//! - **“Needs you”**: decisions answered there, from the usage log, which holds only whether the
//!   recommended option was taken.
//! - **Taken back**: a person's message after a final answer that asked nothing, with one of
//!   [`TAKE_BACK`].

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use coocoo_proto::insights::InsightEvent;
use coocoo_proto::{ItemKind, TimelineItem, ToolStatus};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ledger::LedgerAgent;
use crate::prompts::{Author, Prompt, authors, causes, without_notes};
use crate::reconstruct::{items, kind_at};
use crate::report::{HostSource, Query};

/// A longer reply says more than yes.
const MAX_WORDS: usize = 12;
/// Characters at the end of an answer in which a question or recommendation counts.
const TAIL: usize = 600;
/// Characters of a [`Case`].
const QUESTION: usize = 300;
const REPLY: usize = 160;
/// Cases of each kind, per host and in all.
const CASES: usize = 40;

/// Words of agreement. A reply needs one.
const AGREE: &[&str] = &[
    // German
    "ja", "jo", "jep", "jupp", "jawohl", "genau", "klar", "einverstanden", "passt", "mach", "machs", "machen", "gerne", "gern", "perfekt", "los", "weiter", "richtig", "stimmt", "gut", "freigegeben",
    // English
    "yes", "yep", "yeah", "yup", "sure", "ok", "okay", "agreed", "approved", "right", "correct", "exactly", "absolutely", "definitely", "fine", "good", "great", "perfect", "go", "proceed", "continue", "lgtm", "do",
    // French, Spanish, Italian, Portuguese, Dutch
    "oui", "ouais", "daccord", "parfait", "vas", "vasy", "fais", "sí", "si", "vale", "claro", "adelante", "perfecto", "hazlo", "dale", "sì", "certo", "procedi", "vai", "perfetto", "daccordo", "bene", "bien", "sim", "pode", "perfeito", "akkoord", "graag", "prima", "goed", "doe",
    // Others
    "tak", "evet", "да", "ок", "давай", "хорошо", "はい", "了解", "好", "好的", "可以", "네",
];
/// Words that change nothing about an agreement.
const FILLER: &[&str] = &[
    "bitte", "mal", "das", "es", "so", "dann", "wie", "du", "sagst", "meinst", "denkst", "vorschlägst", "empfiehlst", "vorgeschlagen", "empfohlen", "beschrieben", "deine", "deiner", "empfehlung", "vorschlag",
    "beides", "beide", "beidem", "alles", "überall", "zu", "danke", "super", "einfach", "leg", "ist", "in", "ordnung", "und", "auch", "ich", "bin", "alle",
    "please", "ahead", "it", "that", "thats", "this", "as", "you", "suggest", "suggested", "say", "said", "propose", "proposed", "recommend", "recommended", "with", "your", "recommendation", "suggestion", "proposal",
    "sounds", "looks", "is", "thanks", "thank", "then", "both", "all", "for", "me", "and", "the", "of", "course", "on",
    "comme", "tu", "dis", "proposes", "ça", "sil", "te", "plaît", "plait", "merci", "y", "por", "favor", "como", "dices", "propones", "gracias", "está", "très", "va", "come", "dici", "proponi", "grazie", "per", "favore", "pure",
    "faz", "obrigado", "obrigada", "maar", "zoals", "je", "zegt", "voorstelt", "dat", "het",
];
/// Beginnings of words with which an agent recommends something.
const RECOMMEND: &[&str] = &["empfehl", "empfiehl", "empfohlen", "vorschlag", "vorschläg", "recommend", "suggest", "propos", "recomend", "recomiend", "raccomand", "aanbevel", "aanbevol"];

/// What stays the user's to decide, by the beginnings of the words that speak of it; with a space
/// at the end only the whole word.
const GUARDED: &[(&str, &[&str])] = &[
    ("release", &["release", "deploy", "rollout", "ausroll", "ausgeroll", "merg", "gemerg", "freigab", "neustart", "restart", "neu starten", "redémarr", "reinici", "riavvi", "install"]),
    ("publish", &["publish", "veröffentlich", "publier", "publicar", "pubblic", "mail", "email", "newsletter", "posten ", "gepostet ", "tweet", "kunden", "customer"]),
    ("delete", &["lösch", "gelösch", "delet", "remov", "entfern", "drop ", "wipe", "overwrit", "überschreib", "supprim", "elimin", "borrar", "cancell", "verwijder", "reset", "force "]),
    ("money", &["kost", "cost", "preis", "price", "pricing", "bezahl", "zahlung", "pay ", "paid ", "payment", "kauf", "buy ", "purchas", "abo ", "abos ", "abonn", "subscri", "budget", "guthaben", "coût", "paie", "pago", "dollar", "euro ", "euros "]),
    ("access", &["passw", "secret", "geheim", "credential", "zugang", "zugäng", "zugriff", "berechtig", "rechte ", "rechten ", "permission", "access ", "login", "schlüssel", "root ", "sudo", "admin"]),
    ("production", &["produktion", "produktiv", "production", "prod ", "live ", "backup", "migrat", "migrier"]),
    ("safety", &["sicherheit", "security", "safety", "notruf", "notfall", "notlage", "emergency", "alarm", "elektr", "electri", "medizin", "medical", "seguridad", "sicurezza", "sécurité"]),
];

/// How somebody takes back what was done without asking.
const TAKE_BACK: &[&str] = &[
    "rückgängig", "mach das zurück", "machs zurück", "nimm das zurück", "nimm es zurück", "setz das zurück", "wieder zurück", "ohne zu fragen", "nicht gefragt", "hättest fragen", "hättest du fragen", "vorher fragen", "eigenmächtig",
    "wollte ich nicht", "wollte ich gar nicht", "wollte ich so nicht", "undo", "revert", "roll back", "roll it back", "roll that back", "rollback", "take that back", "without asking", "didnt ask", "should have asked", "ask me first", "ask first", "not what i asked", "didnt want that",
    "annule", "reviens en arrière", "sans demander", "deshaz", "deshacer", "revierte", "sin preguntar", "annulla", "senza chiedere", "desfaz", "sem perguntar", "terugdraai", "zonder te vragen",
];

/// Answers to questions of one kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answers {
    pub answers: u64,
    /// Those that only agree.
    pub agreed: u64,
    /// Of `agreed`, those that seem to be about what stays the user's ([`GUARDED`]).
    #[serde(default)]
    pub guarded: u64,
}

impl Answers {
    fn count(&mut self, agreed: bool, guarded: bool) {
        self.answers += 1;
        self.agreed += u64::from(agreed);
        self.guarded += u64::from(agreed && guarded);
    }

    fn add(&mut self, o: Answers) {
        self.answers += o.answers;
        self.agreed += o.agreed;
        self.guarded += o.guarded;
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Counts {
    pub chat: Answers,
    pub dialog: Answers,
    /// `guarded` is unknown here and 0.
    pub needs_you: Answers,
    /// Submitted by omp when nobody answered in time.
    pub timed_out: u64,
    /// Dialogs too long for the timeline, or of an omp before 19 (without a form).
    pub unread_dialogs: u64,
    /// A person's messages after an answer that asked nothing.
    pub after_work: u64,
    /// Of those, the ones that take something back.
    pub taken_back: u64,
    /// Agreements by what they are about ([`GUARDED`]); one may be about several.
    pub topics: BTreeMap<String, u64>,
}

impl Counts {
    fn add(&mut self, o: &Counts) {
        self.chat.add(o.chat);
        self.dialog.add(o.dialog);
        self.needs_you.add(o.needs_you);
        self.timed_out += o.timed_out;
        self.unread_dialogs += o.unread_dialogs;
        self.after_work += o.after_work;
        self.taken_back += o.taken_back;
        for (topic, n) in &o.topics {
            *self.topics.entry(topic.clone()).or_default() += n;
        }
    }
}

/// One of those counted, to be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Case {
    pub host_id: String,
    pub agent_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub ts: i64,
    /// `chat` or `dialog`.
    pub channel: String,
    /// The end of what the agent wrote, or the form's text.
    pub agent: String,
    pub user: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DecisionReport {
    pub query: Option<Query>,
    pub hosts: Vec<HostSource>,
    pub now: Counts,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prev: Option<Counts>,
    /// Agreements about nothing guarded, the latest first: what agents could perhaps decide.
    pub open_cases: Vec<Case>,
    pub taken_back_cases: Vec<Case>,
}

impl DecisionReport {
    /// Fold another host's part into this one.
    pub fn merge(&mut self, o: DecisionReport) {
        self.hosts.extend(o.hosts);
        self.now.add(&o.now);
        if let Some(prev) = &o.prev {
            self.prev.get_or_insert_default().add(prev);
        }
        self.open_cases.extend(o.open_cases);
        self.taken_back_cases.extend(o.taken_back_cases);
    }

    /// Once all parts are merged.
    pub fn finish(&mut self) {
        for cases in [&mut self.open_cases, &mut self.taken_back_cases] {
            cases.sort_by_key(|c| std::cmp::Reverse(c.ts));
            cases.truncate(CASES);
        }
    }
}

pub struct Input<'a> {
    pub host: HostSource,
    /// `<data_dir>/agents`: `<id>/timeline.jsonl` per agent that still exists.
    pub agents_dir: &'a Path,
    pub ledger: &'a [LedgerAgent],
    /// From [`crate::prompts::QUEUED_MS`] before the period on.
    pub events: &'a [InsightEvent],
}

/// This host's part. Blocking.
pub fn collect(input: Input, q: &Query) -> DecisionReport {
    let from = if q.compare { q.prev_from() } else { q.from };
    let mut report = DecisionReport { query: Some(q.clone()), prev: q.compare.then(Counts::default), ..DecisionReport::default() };
    let mut found = causes(input.events);
    for agent in input.ledger.iter().filter(|a| a.deleted_at.is_none() && q.project.as_ref().is_none_or(|p| a.project_id.as_ref() == Some(p))) {
        let path = input.agents_dir.join(&agent.id).join("timeline.jsonl");
        // Nothing was written in the period.
        if !std::fs::metadata(&path).and_then(|m| m.modified()).is_ok_and(|t| t.duration_since(std::time::UNIX_EPOCH).is_ok_and(|d| d.as_millis() as i64 >= from)) {
            continue;
        }
        let (caused, _) = found.remove(agent.id.as_str()).unwrap_or_default();
        for moment in moments(&path, &caused) {
            if !(from..q.to).contains(&moment.ts) {
                continue;
            }
            let now = moment.ts >= q.from;
            let Some(counts) = (if now { Some(&mut report.now) } else { report.prev.as_mut() }) else { continue };
            let case = |channel: &str| Case {
                host_id: input.host.host_id.clone(),
                agent_id: agent.id.clone(),
                project_id: agent.project_id.clone(),
                ts: moment.ts,
                channel: channel.to_owned(),
                agent: tail(&moment.agent, QUESTION).to_owned(),
                user: moment.user.chars().take(REPLY).collect(),
            };
            match moment.what {
                What::Answer { dialog, agreed } => {
                    let topics = if agreed { guarded(&moment.agent, &moment.user) } else { Vec::new() };
                    let answers = if dialog { &mut counts.dialog } else { &mut counts.chat };
                    answers.count(agreed, !topics.is_empty());
                    for topic in &topics {
                        *counts.topics.entry((*topic).to_owned()).or_default() += 1;
                    }
                    if now && agreed && topics.is_empty() {
                        report.open_cases.push(case(if dialog { "dialog" } else { "chat" }));
                    }
                }
                What::AfterWork { taken_back } => {
                    counts.after_work += 1;
                    if taken_back {
                        counts.taken_back += 1;
                        if now {
                            report.taken_back_cases.push(case("chat"));
                        }
                    }
                }
                What::TimedOut => counts.timed_out += 1,
                What::Unread => counts.unread_dialogs += 1,
            }
        }
    }
    let needs = input.events.iter().filter(|e| e.kind == "needs.answer" && (from..q.to).contains(&e.ts));
    for e in needs.filter(|e| q.project.as_ref().is_none_or(|p| e.project_id.as_ref() == Some(p))) {
        let Some(agreed) = e.meta.get("recommended").and_then(Value::as_bool) else { continue };
        if let Some(counts) = if e.ts >= q.from { Some(&mut report.now) } else { report.prev.as_mut() } {
            counts.needs_you.count(agreed, false);
        }
    }
    report.hosts.push(input.host);
    // Not more than are shown need to travel.
    report.finish();
    report
}

struct Moment {
    ts: i64,
    what: What,
    agent: String,
    user: String,
}

enum What {
    Answer { dialog: bool, agreed: bool },
    AfterWork { taken_back: bool },
    TimedOut,
    Unread,
}

/// What the user decided in one agent's chat, oldest first.
fn moments(path: &Path, caused: &[crate::prompts::Cause]) -> Vec<Moment> {
    // Other tools' calls only say that a turn went on; they are the bulk and not parsed.
    let mut calls: HashSet<u64> = HashSet::new();
    let items = items(path, |line| {
        let Some(at) = kind_at(line) else { return false };
        let kind = &line[at..];
        if kind.starts_with(b"tool\"") {
            let ask = kind.starts_with(b"tool\",\"tool\":{\"name\":\"ask\"");
            if !ask && let Some(seq) = seq(line) {
                calls.insert(seq);
            }
            return ask;
        }
        [&b"user\""[..], b"assistant\"", b"notice\""].iter().any(|k| kind.starts_with(k))
    });
    let mut calls: Vec<u64> = calls.into_iter().collect();
    calls.sort_unstable();
    let went_on = |from: u64, to: u64| calls.get(calls.partition_point(|&s| s <= from)).is_some_and(|&s| s < to);

    let prompts: Vec<Prompt> = items
        .iter()
        .filter(|i| i.kind == ItemKind::User)
        .map(|i| {
            let text = i.text.as_deref().unwrap_or_default();
            Prompt { ts: i.ts, chars: text.encode_utf16().count() as u64, text }
        })
        .collect();
    let mut wrote = authors(&prompts, caused).into_iter();
    let mut out: Vec<Moment> = Vec::new();
    // The agent's latest answer nobody replied to yet.
    let mut said: Option<&TimelineItem> = None;
    // The latest dialog in `out`.
    let mut dialog = None;
    for item in &items {
        let text = item.text.as_deref().unwrap_or_default().trim();
        match item.kind {
            // One about agents' reports that needs nothing from the user leaves an earlier question open.
            ItemKind::Assistant if !text.is_empty() && item.quiet.is_none() => said = Some(item),
            ItemKind::User => {
                if wrote.next() != Some(Author::Person) {
                    continue;
                }
                // In the middle of a turn it is no reply to a final answer.
                let Some(before) = said.take().filter(|a| !went_on(a.seq, item.seq)) else { continue };
                let agent = before.text.as_deref().unwrap_or_default().trim().to_owned();
                let user = without_notes(text).to_owned();
                let what = if asks(&agent) { What::Answer { dialog: false, agreed: agrees(&user) } } else { What::AfterWork { taken_back: takes_back(&user) } };
                out.push(Moment { ts: item.ts, what, agent, user });
            }
            ItemKind::Notice if text.starts_with("Answered by ") && !text.starts_with("Answered by the user ") && text.contains(" for the user: ") => {
                // Another agent decided that one.
                if let Some(at) = dialog.take() {
                    out.remove(at);
                }
            }
            ItemKind::Tool => {
                let Some(call) = item.tool.as_ref().filter(|t| t.status == ToolStatus::Ok) else { continue };
                let ts = item.ts.saturating_add(call.duration_ms.and_then(|ms| i64::try_from(ms).ok()).unwrap_or_default());
                let output = call.output.as_deref().unwrap_or_default();
                let (what, agent, user) = submitted(&call.args, output);
                dialog = Some(out.len());
                out.push(Moment { ts, what, agent, user });
            }
            _ => {}
        }
    }
    out
}

/// `seq` of a timeline line, which begins with it.
fn seq(line: &[u8]) -> Option<u64> {
    let rest = line.strip_prefix(b"{\"seq\":")?;
    std::str::from_utf8(&rest[..rest.iter().position(|b| !b.is_ascii_digit())?]).ok()?.parse().ok()
}

/// The last `max` characters of `text`.
fn tail(text: &str, max: usize) -> &str {
    text.char_indices().rev().nth(max.saturating_sub(1)).map_or(text, |(at, _)| &text[at..])
}

/// Lower-case words, without the apostrophes in them.
fn words(text: &str) -> Vec<String> {
    let text: String = text.to_lowercase().chars().filter(|c| !matches!(c, '\'' | '’')).collect();
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_owned).collect()
}

/// Whether an agent's answer ends with a question or a recommendation.
fn asks(text: &str) -> bool {
    let end = tail(text, TAIL);
    let question = end.char_indices().any(|(at, c)| match c {
        // Not the one in an address.
        '?' => end[at + 1..].chars().next().is_none_or(|next| !next.is_alphanumeric()),
        '？' | '؟' => true,
        _ => false,
    });
    question || words(end).iter().any(|w| RECOMMEND.iter().any(|r| w.starts_with(r)))
}

/// Whether a reply does nothing but agree. “1 ja, 2 ja” does; “ja, 2” picks something.
fn agrees(text: &str) -> bool {
    const SIGNS: [char; 4] = ['👍', '👌', '✅', '🆗'];
    if text.contains(['?', '？', '؟']) {
        return false;
    }
    let words = words(text);
    if words.len() > MAX_WORDS {
        return false;
    }
    let agree = |w: &String| AGREE.contains(&w.as_str());
    let known = |(at, w): (usize, &String)| {
        agree(w) || FILLER.contains(&w.as_str()) || (w.bytes().all(|b| b.is_ascii_digit()) && words.get(at + 1).is_some_and(agree))
    };
    words.iter().enumerate().all(known) && (words.iter().any(agree) || text.contains(SIGNS))
}

fn takes_back(text: &str) -> bool {
    // Between spaces, so that a phrase begins with a word.
    let text = format!(" {}", words(text).join(" "));
    TAKE_BACK.iter().any(|phrase| text.contains(&format!(" {phrase}")))
}

/// What of [`GUARDED`] the question or the reply speaks of.
fn guarded(agent: &str, user: &str) -> Vec<&'static str> {
    let text = format!("{}\n{user}", tail(agent, TAIL));
    let words = format!(" {} ", words(&text).join(" "));
    let about = |(topic, stems): &(&'static str, &[&str])| {
        let money = *topic == "money" && text.contains(['$', '€', '£']);
        (money || stems.iter().any(|stem| words.contains(&format!(" {stem}")))).then_some(*topic)
    };
    GUARDED.iter().filter_map(about).collect()
}

// ─── dialogs ──────────────────────────────────────────────────────────────────────────────

/// What became of an `ask` call, with the form's text and the answer.
fn submitted(args: &str, output: &str) -> (What, String, String) {
    let unread = || (What::Unread, String::new(), String::new());
    let Some(html) = serde_json::from_str::<Value>(args).ok().and_then(|a| a["html"].as_str().map(str::to_owned)) else { return unread() };
    let (form, text) = form(&html);
    if output.starts_with("No answer before the timeout") {
        return (What::TimedOut, text, String::new());
    }
    let Some(answer) = output.strip_prefix("User answers:") else { return unread() };
    let mut rest = serde_json::Deserializer::from_str(answer).into_iter::<serde_json::Map<String, Value>>();
    let Some(Ok(data)) = rest.next() else { return unread() };
    // Notes on options follow the data: the user had something to say.
    let noted = !answer[rest.byte_offset()..].trim().is_empty();
    // A form without a preselection recommends nothing.
    let recommends = form.values().any(|f| f.choice && f.preset.is_some());
    let kept = |(name, field): (&String, &Field)| data.get(name).is_none_or(Value::is_null) && field.empty() || data.get(name) == field.preset.as_ref();
    let agreed = !noted && recommends && form.iter().all(kept) && data.keys().all(|name| form.contains_key(name));
    (What::Answer { dialog: true, agreed }, text, Value::Object(data).to_string())
}

/// A named control of a form, or the group of those with its name.
#[derive(Debug, Default)]
struct Field {
    /// Something to pick from (not a text).
    choice: bool,
    /// The value it is submitted with untouched, as omp returns it.
    preset: Option<Value>,
}

impl Field {
    fn empty(&self) -> bool {
        match &self.preset {
            None => true,
            Some(Value::String(s)) => s.is_empty(),
            Some(Value::Array(a)) => a.is_empty(),
            Some(_) => false,
        }
    }
}

/// The named fields of an `ask` form and its text. A small reader for what omp's forms are made of.
fn form(html: &str) -> (HashMap<String, Field>, String) {
    let mut fields: HashMap<String, Field> = HashMap::new();
    let mut boxes: HashMap<String, (usize, Vec<Value>)> = HashMap::new();
    let mut text = String::new();
    // The open `<select>`: name, multiple, its first option.
    let mut select: Option<(String, bool, Option<Value>)> = None;
    // The open `<option>` without a value, or `<textarea>`: its text is the value.
    let mut within: Option<(Option<String>, bool, usize)> = None;
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        text.push_str(&rest[..open]);
        let Some((tag, attrs, after)) = tag(&rest[open..]) else {
            text.push('<');
            rest = &rest[open + 1..];
            continue;
        };
        rest = after;
        let attr = |name: &str| attrs.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone());
        if matches!(tag.as_str(), "option" | "/option" | "/select" | "/textarea")
            && let Some((name, picked, from)) = within.take()
        {
            let value = Value::String(decoded(text[from..].trim()));
            match (&name, &mut select) {
                (Some(name), _) => drop(fields.insert(name.clone(), Field { choice: false, preset: Some(value) })),
                (None, Some(open)) => pick(&mut fields, open, value, picked),
                _ => {}
            }
        }
        match tag.as_str() {
            "input" => {
                let Some(name) = attr("name") else { continue };
                let kind = attr("type").unwrap_or_default().to_lowercase();
                let (value, checked) = (attr("value"), attr("checked").is_some());
                match kind.as_str() {
                    "radio" => {
                        let field = fields.entry(name).or_insert(Field { choice: true, preset: None });
                        if checked {
                            field.preset = Some(Value::String(value.unwrap_or_else(|| "on".to_owned())));
                        }
                    }
                    "checkbox" => {
                        let (n, on) = boxes.entry(name).or_default();
                        *n += 1;
                        if checked {
                            on.push(value.map_or(Value::Bool(true), Value::String));
                        }
                    }
                    "number" | "range" => {
                        let preset = value.map(|v| v.parse::<serde_json::Number>().map_or(Value::String(v), Value::Number));
                        fields.insert(name, Field { choice: false, preset });
                    }
                    _ => drop(fields.insert(name, Field { choice: false, preset: value.map(Value::String) })),
                }
            }
            "select" => {
                if let Some(name) = attr("name") {
                    let multiple = attr("multiple").is_some();
                    fields.insert(name.clone(), Field { choice: true, preset: multiple.then(|| Value::Array(Vec::new())) });
                    select = Some((name, multiple, None));
                }
            }
            "/select" => {
                // Without a selected one the first counts, which recommends nothing by itself.
                if let Some((name, false, Some(first))) = select.take()
                    && let Some(field) = fields.get_mut(&name).filter(|f| f.preset.is_none())
                {
                    *field = Field { choice: false, preset: Some(first) };
                }
            }
            "option" => match (attr("value"), &mut select) {
                (Some(value), Some(open)) => pick(&mut fields, open, Value::String(value), attr("selected").is_some()),
                (None, Some(_)) => within = Some((None, attr("selected").is_some(), text.len())),
                _ => {}
            },
            "textarea" => within = attr("name").map(|name| (Some(name), false, text.len())),
            // A card asks for a verdict and has none before.
            "card" => {
                if let Some(name) = attr("name") {
                    fields.insert(name, Field { choice: true, preset: None });
                }
            }
            _ => {}
        }
        text.push(' ');
    }
    text.push_str(rest);
    for (name, (n, on)) in boxes {
        // One alone is not submitted while it is off.
        let preset = if n > 1 { Some(Value::Array(on)) } else { on.into_iter().next() };
        fields.insert(name, Field { choice: true, preset });
    }
    (fields, decoded(&text).split_whitespace().collect::<Vec<_>>().join(" "))
}

fn pick(fields: &mut HashMap<String, Field>, (name, multiple, first): &mut (String, bool, Option<Value>), value: Value, selected: bool) {
    first.get_or_insert_with(|| value.clone());
    if let Some(field) = fields.get_mut(name).filter(|_| selected) {
        match &mut field.preset {
            Some(Value::Array(on)) if *multiple => on.push(value),
            preset => *preset = Some(value),
        }
    }
}

type Tag<'a> = (String, Vec<(String, String)>, &'a str);

/// The tag `html` begins with: its lower-case name (`/name`: its end), attributes and what follows.
fn tag(html: &str) -> Option<Tag<'_>> {
    let rest = html.strip_prefix('<')?;
    let end = rest.char_indices().find(|&(at, c)| !(c.is_ascii_alphanumeric() || (at == 0 && c == '/')))?.0;
    let name = rest[..end].to_lowercase();
    if name.is_empty() || name == "/" {
        return None;
    }
    let mut rest = &rest[end..];
    let mut attrs = Vec::new();
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
        if let Some(after) = rest.strip_prefix('>') {
            return Some((name, attrs, after));
        }
        let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '=' | '>' | '/')).filter(|&end| end > 0)?;
        let key = rest[..end].to_lowercase();
        rest = rest[end..].trim_start();
        let mut value = "";
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            (value, rest) = match after.chars().next()? {
                quote @ ('"' | '\'') => after[1..].split_once(quote)?,
                _ => after.split_at(after.find(|c: char| c.is_whitespace() || c == '>')?),
            };
        }
        attrs.push((key, decoded(value)));
    }
}

fn decoded(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#39;", "'"), ("&nbsp;", " "), ("&amp;", "&")].iter().fold(text.to_owned(), |text, (from, to)| text.replace(from, to))
}

#[cfg(test)]
mod tests {
    use coocoo_proto::insights::Actor;
    use serde_json::json;

    use super::*;

    const T: i64 = 1_798_000_000_000;
    const DAY: i64 = 86_400_000;

    #[test]
    fn only_agreement_counts_as_agreement() {
        for yes in [
            "ja", "Ja, mach wie du sagst", "Ok 👍", "👍", "1 ja, 2 ja", "Passt so, danke!", "mach es bitte so, wie du empfiehlst", "Yes please, go ahead", "that's fine", "do as you suggest",
            "Oui, vas-y", "d'accord", "Sí, por favor", "Va bene", "Да", "好的", "zu beidem ja",
        ] {
            assert!(agrees(yes), "{yes}");
        }
        for no in [
            "", "nein", "mach das nicht", "ja, aber erst morgen", "ja, 2", "2", "no", "don't do it", "ok?", "ja und die Farbe blau", "danke", "so", "Do not merge", "mach B", "ja ja ja ja ja ja ja ja ja ja ja ja ja",
        ] {
            assert!(!agrees(no), "{no}");
        }
    }

    #[test]
    fn what_stays_the_users_is_set_apart() {
        for (text, topics) in [
            ("Soll ich die alten Zeilen löschen?", &["delete"][..]),
            ("Shall I merge and deploy it to production?", &["release", "production"]),
            ("Soll ich das Abo für 12 € buchen?", &["money"]),
            ("Darf der Dienst Zugriff auf das Postfach haben?", &["access"]),
            ("Soll ich dafür eine Karte anlegen?", &[]),
            // Words that only begin or go on alike.
            ("Shall I tell you more about the dropdown of the product, or the payload?", &[]),
            ("Soll ich die Rechtecke in Oliver.svelte aufteilen?", &[]),
        ] {
            assert_eq!(guarded(text, "ja"), topics, "{text}");
        }
        assert!(takes_back("Mach das bitte rückgängig") && takes_back("Please revert that.") && takes_back("You didn't ask me") && !takes_back("Thanks, next: the login"));
    }

    fn answered(html: &str, answer: Value) -> (bool, String) {
        let (what, text, _) = submitted(&json!({ "html": html }).to_string(), &format!("User answers:\n{}", serde_json::to_string_pretty(&answer).unwrap()));
        match what {
            What::Answer { dialog: true, agreed } => (agreed, text),
            _ => panic!("not an answer: {html}"),
        }
    }

    #[test]
    fn a_form_left_as_it_came_agrees() {
        let html = "<form><p>Sessions &amp; more, a < b</p><fieldset><legend>Store</legend>\
            <label><input type=\"radio\" name=\"store\" value=\"sqlite\" checked> SQLite</label><label><input type='radio' name=store value='redis'/> Redis</label></fieldset>\
            <input type=\"checkbox\" name=\"on\" value=\"a\" checked><input type=\"checkbox\" name=\"on\" value=\"b\"><input type=\"checkbox\" name=\"alone\">\
            <select name=\"size\"><option>small<option selected>large</select><input type=\"number\" name=\"days\" value=\"30\"><textarea name=\"note\"></textarea></form>";
        let same = json!({ "store": "sqlite", "on": ["a"], "size": "large", "days": 30, "note": "" });
        let (agreed, text) = answered(html, same.clone());
        assert!(agreed);
        assert!(text.starts_with("Sessions & more, a < b Store SQLite Redis"), "{text}");
        for (name, other) in [("store", json!("redis")), ("store", json!("MySQL")), ("on", json!(["a", "b"])), ("alone", json!(true)), ("size", json!("small")), ("days", json!(7)), ("note", json!("but quick"))] {
            let mut data = same.clone();
            data[name] = other;
            assert!(!answered(html, data).0, "{name}");
        }
        // Nothing is recommended: no preselection, a card, only a text.
        for (html, data) in [
            ("<input type=radio name=a value=x><input type=radio name=a value=y>", json!({})),
            ("<booldeck><card name=\"a\"><p>Fix?</p></card></booldeck>", json!({ "a": true })),
            ("<input name=a value=x>", json!({ "a": "x" })),
            ("<select name=a><option value=x>X</option><option value=y>Y</option></select>", json!({ "a": "x" })),
        ] {
            assert!(!answered(html, data).0, "{html}");
        }
        let args = json!({ "html": html }).to_string();
        let noted = format!("User answers:\n{same}\n\nOption notes:\nstore: only for now");
        assert!(matches!(submitted(&args, &noted).0, What::Answer { agreed: false, .. }));
        assert!(matches!(submitted(&args, &format!("No answer before the timeout; submitted the form's current values:\n{same}")).0, What::TimedOut));
        assert!(matches!(submitted(&args[..200], "User answers:\n{}").0, What::Unread));
        assert!(matches!(submitted("{\"questions\":[]}", "User selected: x").0, What::Unread));
        // Broken markup ends somewhere.
        for broken in ["<", "<input name=\"a", "<input =x>", "<select name=a><option", "</", "<é>"] {
            form(broken);
        }
    }

    /// Agent `a` of project `p` with these timeline lines.
    fn report(lines: &[Value], events: &[InsightEvent], q: Value) -> DecisionReport {
        let dir = std::env::temp_dir().join(format!("coocoo-decisions-{}", coocoo_proto::util::new_id()));
        std::fs::create_dir_all(dir.join("a")).unwrap();
        let text: String = lines
            .iter()
            .enumerate()
            .map(|(n, line)| {
                let mut item = json!({ "seq": n + 1, "id": (n + 1).to_string(), "ts": T + n as i64 * 1000 });
                item.as_object_mut().unwrap().extend(line.as_object().unwrap().clone());
                let item: TimelineItem = serde_json::from_value(item).unwrap();
                format!("{}\n", serde_json::to_string(&item).unwrap())
            })
            .collect();
        std::fs::write(dir.join("a/timeline.jsonl"), text).unwrap();
        let ledger = [LedgerAgent { id: "a".into(), title: "A".into(), project_id: Some("p".into()), cwd: "/".into(), worktree: None, session_files: Vec::new(), parent_id: None, created_at: T, deleted_at: None }];
        let mut query = json!({ "from": T, "to": T + DAY });
        query.as_object_mut().unwrap().extend(q.as_object().unwrap().clone());
        let host = HostSource { host_id: "h".into(), name: "h".into(), ok: true, ..HostSource::default() };
        let report = collect(Input { host, agents_dir: &dir, ledger: &ledger, events }, &serde_json::from_value(query).unwrap());
        let _ = std::fs::remove_dir_all(dir);
        report
    }

    fn says(text: &str) -> Value {
        json!({ "kind": "assistant", "text": text })
    }

    fn user(text: &str) -> Value {
        json!({ "kind": "user", "text": text })
    }

    fn tool(name: &str, args: Value, output: &str) -> Value {
        json!({ "kind": "tool", "tool": { "name": name, "args": args.to_string(), "status": "ok", "output": output, "durationMs": 5 } })
    }

    #[test]
    fn replies_count_once_and_only_a_persons() {
        let r = report(
            &[
                user("Fix the login"),
                says("Done. Shall I add a card for the rest?"),
                user("ja"),
                says("Soll ich es veröffentlichen?"),
                // Passed on by an agent: not the user's answer; theirs comes after it.
                user("[Message from agent “C” (agentId c, host h) via coocoo_send]\n\nja"),
                user("ja, mach"),
                says("Which color?"),
                user("Blue"),
                says("Shall I look further?"),
                tool("bash", json!({ "command": "ls" }), "x"),
                user("ok"),
                says("Everything is renamed."),
                user("Undo that, I did not want it"),
                says("Reverted."),
                user("ok"),
                user("ok"),
            ],
            &[],
            json!({}),
        );
        assert_eq!(r.now.chat, Answers { answers: 3, agreed: 2, guarded: 1 });
        assert_eq!((r.now.after_work, r.now.taken_back), (2, 1));
        assert_eq!(r.now.topics, BTreeMap::from([("publish".to_owned(), 1)]));
        assert_eq!(r.open_cases.iter().map(|c| (c.agent.as_str(), c.user.as_str())).collect::<Vec<_>>(), [("Done. Shall I add a card for the rest?", "ja")]);
        assert_eq!(r.taken_back_cases[0].agent, "Everything is renamed.");
        assert_eq!(r.prev, Some(Counts::default()));
    }

    #[test]
    fn an_open_question_outlives_a_quiet_report() {
        let r = report(
            &[
                says("Shall I split it?"),
                user("[Report from agent “C” (agentId c, host h) via Coocoo: finished its turn]\n\nDone."),
                json!({ "kind": "assistant", "text": "C is done.", "quiet": { "from": 2, "since": T, "reports": 1 } }),
                user("yes"),
            ],
            &[],
            json!({}),
        );
        assert_eq!(r.now.chat, Answers { answers: 1, agreed: 1, guarded: 0 });
    }

    #[test]
    fn dialogs_need_the_users_own_answer() {
        let html = json!({ "html": "<form><p>Split it?</p><input type=radio name=a value=y checked> Yes <input type=radio name=a value=n> No</form>" });
        let r = report(
            &[
                tool("ask", html.clone(), "User answers:\n{\"a\":\"y\"}"),
                tool("ask", html.clone(), "User answers:\n{\"a\":\"n\"}"),
                tool("ask", html.clone(), "No answer before the timeout; submitted the form's current values:\n{\"a\":\"y\"}"),
                tool("ask", html.clone(), "User answers:\n{\"a\":\"y\"}"),
                json!({ "kind": "notice", "text": "Answered by “Coordinator” for the user: a: y" }),
                tool("ask", html, "User answers:\n{\"a\":\"y\"}"),
                json!({ "kind": "notice", "text": "Answered by the user in the chat of “Coordinator”: a: y" }),
            ],
            &[],
            json!({}),
        );
        assert_eq!((r.now.dialog, r.now.timed_out), (Answers { answers: 3, agreed: 2, guarded: 0 }, 1));
        assert_eq!((r.open_cases[0].channel.as_str(), r.open_cases[0].agent.as_str()), ("dialog", "Split it? Yes No"));
    }

    #[test]
    fn periods_projects_and_the_list() {
        let lines = [says("Shall I?"), user("ja")];
        let need = |ts: i64, recommended: bool| InsightEvent { ts, actor: Actor::User, project_id: Some("p".into()), ..InsightEvent::new("needs.answer") }.meta("recommended", recommended);
        let events = [need(T + 5, true), need(T + 6, false), need(T - 5, true)];
        let mut r = report(&lines, &events, json!({}));
        assert_eq!((r.now.chat.agreed, r.now.needs_you, r.prev.as_ref().unwrap().needs_you.answers), (1, Answers { answers: 2, agreed: 1, guarded: 0 }, 1));
        // The period after it: what was above is the one before.
        let next = report(&lines, &events, json!({ "from": T + DAY, "to": T + 2 * DAY }));
        assert_eq!((next.now.chat.answers, next.prev.as_ref().unwrap().chat.agreed, next.open_cases.len()), (0, 1, 0));
        let other = report(&lines, &events, json!({ "project": "q", "compare": false }));
        assert_eq!((other.now, other.prev), (Counts::default(), None));
        r.merge(next);
        r.finish();
        assert_eq!((r.hosts.len(), r.now.chat.agreed, r.prev.unwrap().chat.agreed), (2, 1, 1));
    }
}
