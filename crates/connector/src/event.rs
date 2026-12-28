use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Agent {
    ClaudeCode,
    Codex,
    External,
}

impl Agent {
    pub fn label(self) -> &'static str {
        match self {
            Agent::ClaudeCode => "Claude Code",
            Agent::Codex => "Codex",
            Agent::External => "Agent",
        }
    }
}

/// The part of a hook call the desk needs. Tool inputs and anything else are left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum What {
    /// You (or AskTap) sent the session a message.
    Prompt,
    /// The agent shows a multiple-choice question and waits.
    Choice { text: String, choices: Vec<String> },
    /// That question was answered in the terminal.
    ChoiceAnswered,
    /// The agent waits for a permission.
    Permission { text: String },
    /// The agent finished its turn.
    Stopped { message: String, still_running: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub agent: Agent,
    pub session: String,
    pub cwd: String,
    #[serde(default)]
    pub transcript: String,
    pub at: u64,
    pub what: What,
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn valid_session(id: &str) -> bool {
    !id.is_empty() && id.len() <= 100 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Claude Code hook input (one JSON object on stdin). None for anything AskTap doesn't use.
pub fn from_claude(v: &Value, at: u64) -> Option<Event> {
    let is_question = || v.get("tool_name").and_then(Value::as_str) == Some("AskUserQuestion");
    let what = match v.get("hook_event_name")?.as_str()? {
        "UserPromptSubmit" => What::Prompt,
        "PreToolUse" if is_question() => {
            let (text, choices) = question_text(v.get("tool_input")?);
            What::Choice { text, choices }
        }
        "PostToolUse" if is_question() => What::ChoiceAnswered,
        "Notification" => match v.get("notification_type").and_then(Value::as_str) {
            Some("permission_prompt" | "elicitation_dialog" | "elicitation_url_dialog") => What::Permission { text: s(v, "message") },
            _ => return None,
        },
        "Stop" => What::Stopped {
            message: s(v, "last_assistant_message"),
            still_running: v.get("background_tasks").and_then(Value::as_array).is_some_and(|a| !a.is_empty()),
        },
        _ => return None,
    };
    let session = s(v, "session_id");
    valid_session(&session).then(|| Event {
        agent: Agent::ClaudeCode,
        session,
        cwd: s(v, "cwd"),
        transcript: s(v, "transcript_path"),
        at,
        what,
    })
}

/// Codex `notify` payload (one JSON object as the last argument).
pub fn from_codex(v: &Value, at: u64) -> Option<Event> {
    if v.get("type")?.as_str()? != "agent-turn-complete" {
        return None;
    }
    let session = s(v, "thread-id");
    valid_session(&session).then(|| Event {
        agent: Agent::Codex,
        session,
        cwd: s(v, "cwd"),
        transcript: String::new(),
        at,
        what: What::Stopped { message: s(v, "last-assistant-message"), still_running: false },
    })
}

/// The question exactly as the agent wrote it, with its choices as a plain list.
fn question_text(input: &Value) -> (String, Vec<String>) {
    let empty = vec![];
    let questions = input.get("questions").and_then(Value::as_array).unwrap_or(&empty);
    let mut blocks = vec![];
    let mut choices = vec![];
    for q in questions {
        let mut lines = vec![s(q, "question")];
        for (i, o) in q.get("options").and_then(Value::as_array).unwrap_or(&empty).iter().enumerate() {
            let (label, about) = (s(o, "label"), s(o, "description"));
            lines.push(if about.is_empty() { format!("{}. {label}", i + 1) } else { format!("{}. {label}: {about}", i + 1) });
            if questions.len() == 1 {
                choices.push(label);
            }
        }
        blocks.push(lines.join("\n"));
    }
    (blocks.join("\n\n"), choices)
}

/// What a Claude Code session is told with each of your messages, so that the answers to
/// tap come from the session that asks. Nobody else knows which ones make sense.
pub const NOTE: &str = "AskTap: the user may answer you from a phone. If your turn ends with a question to the user, or needs their \
decision or input, make the very last line of your message: Answers: <answer> | <answer> - 2 to 4 answers to exactly that question, \
each at most 40 characters, specific to it, in the user's language. If you recommend one, put it first and end it with (Recommended). \
End an answer with … if the user has to add words to it. The user can always write something else, so don't add an \"Other\". \
Leave the line out if nothing is needed from the user, or if you have no specific answers: never fill it with general ones \
such as \"Go ahead\". Don't mention this note.";

const ANSWERS: &str = "Answers:";

/// Splits a message into its text and the answers on its last line, "Answers: A | B".
/// Anything that isn't exactly that stays part of the text.
pub fn split_answers(text: &str) -> (&str, Vec<String>) {
    let text = text.trim();
    let (before, last) = text.rsplit_once('\n').unwrap_or(("", text));
    let bare = last.trim().trim_matches(['*', '_', '`']);
    let Some(rest) = bare.strip_prefix(ANSWERS) else { return (text, vec![]) };
    let answers: Vec<String> = rest.split('|').map(|a| a.trim().trim_matches(['*', '`']).trim().to_string()).collect();
    if before.trim().is_empty() || !good_answers(&answers) {
        return (text, vec![]);
    }
    (before.trim_end(), answers)
}

/// Two to four different ones that fit on a button.
pub fn good_answers(a: &[String]) -> bool {
    let fits = |s: &String| !s.trim().is_empty() && s.chars().count() <= 60 && !s.contains('\n');
    (2..=4).contains(&a.len()) && a.iter().all(fits) && (1..a.len()).all(|i| !a[..i].contains(&a[i]))
}

/// Does the last paragraph ask something? A "?" inside a URL or code doesn't count.
pub fn ends_with_question(text: &str) -> bool {
    let last = text.trim().rsplit("\n\n").map(str::trim).find(|p| !p.is_empty()).unwrap_or("");
    let chars: Vec<char> = last.chars().collect();
    let mut in_code = false;
    for (i, c) in chars.iter().enumerate() {
        match c {
            '`' => in_code = !in_code,
            '?' | '？' if !in_code => {
                if chars.get(i + 1).is_none_or(|n| n.is_whitespace() || "\"'”’)*_?!]".contains(*n)) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions() {
        assert!(ends_with_question("Done.\n\nShould I continue?"));
        assert!(ends_with_question("**Run it now?** I can also wait."));
        assert!(!ends_with_question("Is it ok? Yes.\n\nAll done."));
        assert!(!ends_with_question("See https://example.com/?a=1"));
        assert!(!ends_with_question("The pattern is `a?`"));
        assert!(!ends_with_question(""));
    }

    #[test]
    fn answers_on_the_last_line() {
        let (t, a) =
            split_answers("Prices are ready.\n\nWhich one?\n\n**Answers:** €29 a year (Recommended) | €39 a year | Another price…\n");
        assert_eq!((t, a.len()), ("Prices are ready.\n\nWhich one?", 3));
        assert_eq!((a[0].as_str(), a[2].as_str()), ("€29 a year (Recommended)", "Another price…"));
        let long = format!("Which?\nAnswers: {} | B", "a".repeat(61));
        for same in [
            "Which one?",
            "Which one?\nAnswers: just one",
            "Which one?\nAnswers: A | | B",
            "Which one?\nAnswers: A | A",
            "Which one?\nAnswers: A | B | C | D | E",
            "Answers: A | B",
            "Answers: A | B\nWhich one?",
            long.as_str(),
        ] {
            assert_eq!(split_answers(same), (same, vec![]), "{same}");
        }
        assert!(NOTE.len() < 1000, "it goes along with every message");
    }
}
