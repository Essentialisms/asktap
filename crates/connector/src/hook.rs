//! `asktap hook <agent>`: what the agent runs. It must be quick and must never
//! get in the agent's way, so every error is swallowed and it always exits 0.
use crate::event::{self, Event, What};
use crate::{fsx, paths::Paths};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const STDIN_WAIT: Duration = Duration::from_millis(600);
const MAX_INPUT: u64 = 8 * 1024 * 1024;
/// With the desk down for days, stop collecting rather than fill the disk.
const MAX_SPOOLED: usize = 2000;

pub fn run(agent: &str, args: &[String]) {
    // A panic must not print into the agent's session or change the exit code.
    std::panic::set_hook(Box::new(|_| {}));
    let _ = std::panic::catch_unwind(|| match agent {
        "claude" => claude(),
        "codex" => codex(args),
        _ => None,
    });
}

/// Set for agents that AskTap or a script starts and that nobody should be asked about.
fn muted() -> bool {
    std::env::var_os("ASKTAP_OFF").is_some_and(|v| !v.is_empty())
}

fn claude() -> Option<()> {
    // `claude -p` runs belong to a script: nobody waits for a question there.
    let headless = std::env::var("CLAUDE_CODE_ENTRYPOINT").is_ok_and(|e| e.starts_with("sdk"));
    if muted() || headless {
        return None;
    }
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = std::io::stdin().lock().take(MAX_INPUT).read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    let v: Value = serde_json::from_slice(&rx.recv_timeout(STDIN_WAIT).ok()?).ok()?;
    let e = event::from_claude(&v, fsx::now_ms())?;
    let saved = spool(&e);
    if saved.is_some() && e.what == What::Prompt {
        let out = json!({ "hookSpecificOutput": { "hookEventName": "UserPromptSubmit", "additionalContext": event::NOTE } });
        let _ = writeln!(std::io::stdout(), "{out}");
    }
    saved
}

fn codex(args: &[String]) -> Option<()> {
    let paths = Paths::for_hook().ok()?;
    let payload = args.last()?;
    // Codex allows one notify command. If you had one, it still runs, with the same input.
    if let Some(prev) = fsx::read_json::<Vec<String>>(&paths.codex_previous())
        && let Some((program, rest)) = prev.split_first()
    {
        let _ = Command::new(program).args(rest).arg(payload).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    }
    if muted() {
        return None;
    }
    let v: Value = serde_json::from_str(payload).ok()?;
    spool(&event::from_codex(&v, fsx::now_ms())?)
}

fn spool(e: &Event) -> Option<()> {
    let dir = Paths::for_hook().ok()?.spool();
    fsx::private_dir(&dir).ok()?;
    if std::fs::read_dir(&dir).ok()?.count() >= MAX_SPOOLED {
        return None;
    }
    let name = format!("{:013}-{:07}.json", e.at, std::process::id());
    fsx::write_atomic(&dir.join(name), &serde_json::to_vec(e).ok()?, 0o600).ok()
}
