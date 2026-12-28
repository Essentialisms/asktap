//! What is waiting on you, and the answers on their way back.
//!
//! Every answer is written to disk before it is accepted, carries an id chosen by the
//! sender, and is delivered once or reported as failed.
use asktap_connector::Delivery;
use asktap_connector::event::{Agent, Event, What, ends_with_question, good_answers, split_answers};
use asktap_connector::{fsx, fsx::now_ms};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use tokio::sync::watch;

pub const MAX_TEXT: usize = 20_000;
const DAY: u64 = 86_400_000;
/// A run this long that ends without a question is still worth a look.
const LONG_RUN: u64 = 120_000;
const RETRY_S: [u64; 8] = [5, 15, 30, 60, 120, 300, 600, 1200];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Question,
    Choice,
    Permission,
    Finished,
    /// Sent in through MCP or the webhook. The answer goes back the same way.
    External,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Waiting on you.
    Open,
    /// You answered; the agent doesn't have it yet.
    Answered,
    /// The agent has your answer and is working.
    Working,
    Done,
    Dismissed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ask {
    pub id: String,
    pub agent: Agent,
    /// Who asks, for people: "Claude Code", or the name a webhook gave.
    pub from: String,
    pub project: String,
    pub cwd: String,
    pub session: Option<String>,
    #[serde(default)]
    pub transcript: String,
    pub kind: Kind,
    pub text: String,
    #[serde(default)]
    pub choices: Vec<String>,
    pub state: State,
    /// Goes up with every new question. An answer names the one it was written for.
    pub rev: u64,
    /// Hidden until then, so a question you answer at the keyboard never shows up.
    pub shown_at: u64,
    pub created: u64,
    pub updated: u64,
    pub answer: Option<String>,
    /// The agent's last words after your answer.
    pub last_message: Option<String>,
    /// Why the last answer didn't arrive.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpState {
    Pending,
    /// Being handed over right now. After a crash this means "check before sending again".
    Sending,
    Done,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Op {
    pub id: String,
    pub ask: String,
    pub rev: u64,
    pub text: String,
    pub by: String,
    pub state: OpState,
    pub tries: u32,
    pub created: u64,
    pub next: u64,
    pub sending_at: u64,
    pub finished: u64,
    pub message: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Data {
    asks: BTreeMap<String, Ask>,
    ops: BTreeMap<String, Op>,
    /// When each session last got a message.
    started: BTreeMap<String, u64>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    NotFound,
    /// The agent has asked something else since.
    Stale,
    AlreadyAnswered,
    Bad(&'static str),
}

pub struct Store {
    dir: PathBuf,
    grace: u64,
    /// After this long, a send that was cut off can't still arrive.
    settle: u64,
    /// Answers that were being sent when the desk last stopped.
    unsure: Mutex<Vec<String>>,
    data: Mutex<Data>,
    changed: watch::Sender<u64>,
}

pub fn valid_id(id: &str) -> bool {
    (8..=120).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl Store {
    pub fn open(dir: PathBuf, grace_ms: u64, settle_ms: u64) -> std::io::Result<Self> {
        fsx::private_dir(&dir)?;
        let file = dir.join("desk.json");
        let data: Data = match fsx::read_json(&file) {
            Some(d) => d,
            None if file.exists() => {
                // Never overwrite a file we can't read.
                std::fs::rename(&file, dir.join(format!("desk-unreadable-{}.json", now_ms())))?;
                Data::default()
            }
            None => Data::default(),
        };
        let unsure = data.ops.values().filter(|o| o.state == OpState::Sending).map(|o| o.id.clone()).collect();
        let changed = watch::Sender::new(now_ms());
        Ok(Self { dir, grace: grace_ms, settle: settle_ms, unsure: Mutex::new(unsure), data: Mutex::new(data), changed })
    }

    fn lock(&self) -> MutexGuard<'_, Data> {
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, d: &Data) -> std::io::Result<()> {
        fsx::write_json(&self.dir.join("desk.json"), d)?;
        self.changed.send_modify(|v| *v += 1);
        Ok(())
    }

    /// Ticks on every change.
    pub fn watch(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// The desk stopped while handing over an answer. What it started may still be
    /// running, so an answer that isn't in the transcript yet may still get there.
    /// Look until that is no longer possible. Only then send it again, and only
    /// if there is a transcript to be sure from.
    pub fn settle(&self) {
        let mut unsure = self.unsure.lock().unwrap_or_else(|e| e.into_inner());
        unsure.retain(|id| {
            let (op, transcript) = {
                let d = self.lock();
                let Some(op) = d.ops.get(id).filter(|o| o.state == OpState::Sending).cloned() else { return false };
                let transcript = d.asks.get(&op.ask).map(|a| a.transcript.clone()).unwrap_or_default();
                (op, transcript)
            };
            if asktap_connector::claude::transcript_has(&transcript, &op.text, op.sending_at) {
                self.finish(id, Delivery::Sent);
                return false;
            }
            if now_ms() < op.sending_at + self.settle {
                return true;
            }
            if std::path::Path::new(&transcript).is_file() {
                self.finish(id, Delivery::Retry("AskTap stopped before your answer went out".into()));
            } else {
                let m = "AskTap stopped while sending your answer and can't tell if it arrived. Check the session before you answer again.";
                self.finish(id, Delivery::Fail(m.into()));
            }
            false
        });
    }

    pub fn asks(&self) -> Vec<Ask> {
        let now = now_ms();
        let mut v: Vec<Ask> = self.lock().asks.values().filter(|a| a.shown_at <= now).cloned().collect();
        // Blocked agents first, then the longest wait.
        v.sort_by_key(|a| (!matches!(a.kind, Kind::Choice | Kind::Permission), a.kind == Kind::Finished, a.updated));
        v
    }

    pub fn ask(&self, id: &str) -> Option<Ask> {
        self.lock().asks.get(id).cloned()
    }

    pub fn op(&self, id: &str) -> Option<Op> {
        self.lock().ops.get(id).cloned()
    }

    /// The newest answer sent for an ask.
    pub fn last_op(&self, ask: &str) -> Option<Op> {
        self.lock().ops.values().filter(|o| o.ask == ask).max_by_key(|o| o.created).cloned()
    }

    /// Take in one hook event.
    pub fn apply(&self, e: &Event) -> std::io::Result<()> {
        let mut guard = self.lock();
        let d = &mut *guard;
        let id = format!("{}-{}", if e.agent == Agent::Codex { "codex" } else { "claude" }, e.session);
        let known = d.asks.get(&id).map(|a| (a.state, a.kind, a.updated));
        let open = known.is_some_and(|(s, ..)| s == State::Open);
        let mut close = |state: State, last: Option<String>| {
            if let Some(a) = d.asks.get_mut(&id) {
                a.state = state;
                a.updated = e.at;
                if last.is_some() {
                    a.last_message = last;
                }
            }
        };
        let new = match &e.what {
            What::Prompt => {
                d.started.insert(id.clone(), e.at);
                match known.map(|k| k.0) {
                    Some(State::Answered) => close(State::Working, None),
                    Some(State::Open) => close(State::Done, None), // answered in the terminal
                    _ => {}
                }
                None
            }
            What::ChoiceAnswered => {
                if open {
                    close(State::Done, None);
                }
                None
            }
            What::Choice { text, choices } => Some((Kind::Choice, text.clone(), choices.clone())),
            // Claude Code also calls a multiple-choice question a permission prompt.
            What::Permission { .. } if open && known.is_some_and(|k| k.1 == Kind::Choice) => None,
            What::Permission { text } => Some((Kind::Permission, text.clone(), vec![])),
            What::Stopped { message, still_running } => {
                let ran = d.started.get(&id).map(|s| e.at.saturating_sub(*s));
                // The answers are the session's own. Offering some means it is asking.
                let (text, answers) = split_answers(message);
                if !answers.is_empty() || ends_with_question(text) {
                    Some((Kind::Question, text.into(), answers))
                } else if *still_running {
                    None
                } else if known.is_some_and(|(s, ..)| matches!(s, State::Working | State::Answered)) {
                    close(State::Done, Some(message.clone()));
                    None
                } else if e.agent == Agent::Codex || ran.is_some_and(|r| r >= LONG_RUN) {
                    Some((Kind::Finished, message.clone(), vec![]))
                } else {
                    if open {
                        close(State::Done, Some(message.clone()));
                    }
                    None
                }
            }
        };
        if let Some((kind, text, choices)) = new {
            let old = d.asks.get(&id);
            let ask = Ask {
                agent: e.agent,
                from: e.agent.label().into(),
                project: PathBuf::from(&e.cwd).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                cwd: e.cwd.clone(),
                session: Some(e.session.clone()),
                transcript: e.transcript.clone(),
                kind,
                text: clip(&text),
                choices,
                state: State::Open,
                rev: old.map_or(1, |a| a.rev + 1),
                shown_at: e.at + self.grace,
                created: e.at,
                updated: e.at,
                answer: None,
                last_message: None,
                problem: None,
                id: id.clone(),
            };
            d.asks.insert(id, ask);
        }
        self.save(d)
    }

    /// An ask from MCP or the webhook. The same key again replaces the question.
    pub fn external(&self, id: &str, from: &str, project: &str, text: &str, choices: Vec<String>) -> Result<Ask, Refused> {
        if !valid_id(id) {
            return Err(Refused::Bad("the id needs 8 to 120 letters, digits, - or _"));
        }
        if text.trim().is_empty() || text.len() > MAX_TEXT {
            return Err(Refused::Bad("the text is empty or too long"));
        }
        let choices: Vec<String> = choices.iter().map(|c| c.trim().to_string()).collect();
        if !choices.is_empty() && !good_answers(&choices) {
            return Err(Refused::Bad("give 2 to 4 different answers of at most 60 characters, or none"));
        }
        let id = format!("ext-{id}");
        let now = now_ms();
        let mut d = self.lock();
        let ask = Ask {
            agent: Agent::External,
            from: from.chars().take(60).collect(),
            project: project.chars().take(80).collect(),
            cwd: String::new(),
            session: None,
            transcript: String::new(),
            kind: Kind::External,
            text: text.trim().into(),
            choices,
            state: State::Open,
            rev: d.asks.get(&id).map_or(1, |a| a.rev + 1),
            shown_at: now,
            created: now,
            updated: now,
            answer: None,
            last_message: None,
            problem: None,
            id: id.clone(),
        };
        d.asks.insert(id, ask.clone());
        self.save(&d).map_err(|_| Refused::Bad("could not save"))?;
        Ok(ask)
    }

    /// Accept an answer. It is on disk when this returns. The same op id again changes nothing.
    pub fn reply(&self, op_id: &str, ask_id: &str, rev: u64, text: &str, by: &str) -> Result<Op, Refused> {
        if !valid_id(op_id) {
            return Err(Refused::Bad("bad op id"));
        }
        let text = text.trim().replace("\r\n", "\n");
        if text.is_empty() || text.len() > MAX_TEXT || text.contains('\0') {
            return Err(Refused::Bad("the answer is empty or too long"));
        }
        let mut guard = self.lock();
        let d = &mut *guard;
        if let Some(op) = d.ops.get(op_id) {
            return if op.ask == ask_id { Ok(op.clone()) } else { Err(Refused::Bad("op id already used")) };
        }
        let ask = d.asks.get_mut(ask_id).ok_or(Refused::NotFound)?;
        if ask.rev != rev {
            return Err(Refused::Stale);
        }
        if matches!(ask.state, State::Answered | State::Working) {
            return Err(Refused::AlreadyAnswered);
        }
        let now = now_ms();
        let external = ask.kind == Kind::External;
        ask.answer = Some(text.clone());
        ask.state = if external { State::Done } else { State::Answered };
        ask.updated = now;
        ask.problem = None;
        let op = Op {
            id: op_id.into(),
            ask: ask_id.into(),
            rev,
            text,
            by: by.into(),
            state: if external { OpState::Done } else { OpState::Pending },
            tries: 0,
            created: now,
            next: now,
            sending_at: 0,
            finished: if external { now } else { 0 },
            message: String::new(),
        };
        d.ops.insert(op.id.clone(), op.clone());
        self.save(d).map_err(|_| Refused::Bad("could not save the answer"))?;
        self.audit(&op, if external { "done" } else { "accepted" });
        Ok(op)
    }

    pub fn close(&self, id: &str, state: State) -> Result<(), Refused> {
        let mut d = self.lock();
        let a = d.asks.get_mut(id).ok_or(Refused::NotFound)?;
        a.state = state;
        a.updated = now_ms();
        self.save(&d).map_err(|_| Refused::Bad("could not save"))
    }

    /// The next answer to hand over, already marked as being sent.
    pub fn take_due(&self) -> Option<(Op, Ask)> {
        let now = now_ms();
        let mut guard = self.lock();
        let d = &mut *guard;
        loop {
            let id = d.ops.values().filter(|o| o.state == OpState::Pending && o.next <= now).min_by_key(|o| o.created)?.id.clone();
            let op = d.ops.get_mut(&id).expect("just found");
            let ask = d.asks.get(&op.ask).cloned();
            // The question may have moved on, or been answered in the terminal, while this waited.
            let still = ask.filter(|a| a.rev == op.rev && a.state == State::Answered);
            match still {
                Some(ask) => {
                    op.state = OpState::Sending;
                    op.sending_at = now;
                    let op = op.clone();
                    self.save(d).ok()?;
                    return Some((op, ask));
                }
                None => {
                    op.state = OpState::Failed;
                    op.finished = now;
                    op.message = "The agent moved on before your answer went out, so it wasn't sent.".into();
                    let op = op.clone();
                    self.save(d).ok()?;
                    self.audit(&op, "failed");
                }
            }
        }
    }

    pub fn finish(&self, op_id: &str, outcome: Delivery) {
        use Delivery::{Fail, Retry, Sent, Wait};
        let now = now_ms();
        let mut guard = self.lock();
        let d = &mut *guard;
        let Some(op) = d.ops.get_mut(op_id) else { return };
        let failed = match outcome {
            Sent => {
                op.state = OpState::Done;
                op.finished = now;
                op.message.clear();
                None
            }
            Wait(m) if now - op.created < DAY => {
                op.state = OpState::Pending;
                op.next = now + 5_000;
                op.message = m;
                None
            }
            Retry(m) if (op.tries as usize) < RETRY_S.len() => {
                op.state = OpState::Pending;
                op.next = now + RETRY_S[op.tries as usize] * 1000;
                op.tries += 1;
                op.message = format!("Trying again soon: {m}");
                None
            }
            Wait(m) | Retry(m) | Fail(m) => {
                op.state = OpState::Failed;
                op.finished = now;
                op.message = m.clone();
                Some(m)
            }
        };
        let op = op.clone();
        if let Some(m) = failed
            && let Some(a) = d.asks.get_mut(&op.ask).filter(|a| a.rev == op.rev && a.state == State::Answered)
        {
            a.state = State::Open; // back on your list, with the reason
            a.updated = now;
            a.problem = Some(m);
        }
        let _ = self.save(d);
        if matches!(op.state, OpState::Done | OpState::Failed) {
            self.audit(&op, if op.state == OpState::Done { "done" } else { "failed" });
        }
    }

    /// Who answered what, when and how it went. Never the text itself.
    fn audit(&self, op: &Op, outcome: &str) {
        let line = serde_json::json!({ "at": now_ms(), "op": op.id, "ask": op.ask, "by": op.by, "outcome": outcome });
        let file = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(self.dir.join("audit.jsonl"));
        if let Ok(mut f) = file {
            let _ = writeln!(f, "{line}");
        }
    }

    /// Finished asks go after 30 days, answers after one.
    pub fn purge(&self) {
        let now = now_ms();
        let mut d = self.lock();
        d.asks.retain(|_, a| matches!(a.state, State::Open | State::Answered) || now.saturating_sub(a.updated) < 30 * DAY);
        d.ops.retain(|_, o| o.finished == 0 || now.saturating_sub(o.finished) < DAY);
        d.started.retain(|_, at| now.saturating_sub(*at) < 30 * DAY);
        let _ = self.save(&d);
    }
}

/// Keep the end: that is where the question is.
fn clip(s: &str) -> String {
    let s = s.trim();
    if s.len() <= MAX_TEXT {
        return s.into();
    }
    let mut i = s.len() - MAX_TEXT;
    while !s.is_char_boundary(i) {
        i += 1;
    }
    format!("…{}", &s[i..])
}
