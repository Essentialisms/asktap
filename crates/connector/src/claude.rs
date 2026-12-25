//! Carry an answer into a Claude Code session.
//!
//! The session is stopped and resumed with your text, so it arrives as your own
//! next message, in the same session, with the session's own saved options.
//! AskTap never adds a permission option: an answer can't grant more than the
//! agent already has.
use crate::Delivery;
use serde::Deserialize;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: Option<String>,
    pub session_id: Option<String>,
    pub pid: Option<u64>,
    pub kind: Option<String>,
    pub status: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Claude {
    pub bin: PathBuf,
    /// PATH from the shell that ran `asktap connect`: a login item starts with a bare one.
    pub path: String,
}

impl Claude {
    /// Run the CLI with a deadline. Output is only read from pipes, never through a shell.
    pub fn run(&self, args: &[&str], cwd: Option<&Path>, limit: Duration) -> Result<(bool, String), String> {
        let mut cmd = Command::new(&self.bin);
        cmd.args(args).env("PATH", &self.path).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        // When the desk was started from inside a session, don't pass that session's identity on.
        for (k, _) in std::env::vars_os() {
            let k = k.to_string_lossy().into_owned();
            if k == "CLAUDECODE"
                || k == "CLAUDE_PID"
                || k == "CLAUDE_JOB_DIR"
                || k.starts_with("CLAUDE_CODE_CHILD")
                || k == "CLAUDE_CODE_SESSION_ID"
            {
                cmd.env_remove(k);
            }
        }
        if let Some(d) = cwd {
            cmd.current_dir(d);
        }
        let mut child = cmd.spawn().map_err(|e| format!("could not run {}: {e}", self.bin.display()))?;
        let read = |mut r: Box<dyn Read + Send>| {
            std::thread::spawn(move || {
                let mut s = Vec::new();
                let _ = r.read_to_end(&mut s);
                String::from_utf8_lossy(&s).into_owned()
            })
        };
        let out = read(Box::new(child.stdout.take().expect("piped")));
        let err = read(Box::new(child.stderr.take().expect("piped")));
        let start = Instant::now();
        let status = loop {
            if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
                break s;
            }
            if start.elapsed() > limit {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("claude {} took too long", args.first().unwrap_or(&"")));
            }
            std::thread::sleep(Duration::from_millis(25));
        };
        let mut text = out.join().unwrap_or_default();
        if !status.success() {
            text.push_str(&err.join().unwrap_or_default());
        }
        Ok((status.success(), text))
    }

    pub fn sessions(&self) -> Result<Vec<Session>, String> {
        let (ok, out) = self.run(&["agents", "--json", "--all"], None, Duration::from_secs(30))?;
        if !ok {
            return Err(format!("claude agents failed: {}", tail(&out)));
        }
        serde_json::from_str(&out).map_err(|e| format!("claude agents: {e}"))
    }

    fn find(&self, session: &str) -> Result<Option<Session>, String> {
        Ok(self.sessions()?.into_iter().find(|s| s.session_id.as_deref() == Some(session)))
    }

    pub fn deliver(&self, session: &str, cwd: &str, text: &str) -> Delivery {
        let live = match self.find(session) {
            Ok(s) => s.filter(|s| s.pid.is_some()),
            Err(e) => return Delivery::Retry(e),
        };
        if let Some(s) = live {
            if s.kind.as_deref() == Some("interactive") {
                return Delivery::Wait(
                    "This session is open in a terminal. Answer it there, or close it and your answer goes through.".into(),
                );
            }
            if s.status.as_deref() == Some("busy") {
                return Delivery::Wait("The agent is working. Your answer goes in when it pauses.".into());
            }
            let Some(id) = s.id else { return Delivery::Retry("this session has no id yet".into()) };
            if let Err(e) = self.run(&["stop", &id], None, Duration::from_secs(30)) {
                return Delivery::Retry(e);
            }
            // Resuming while the old process is alive would start a copy instead.
            let start = Instant::now();
            loop {
                match self.find(session) {
                    Ok(Some(s)) if s.pid.is_some() => {}
                    Ok(_) => break,
                    Err(e) => return Delivery::Retry(e),
                }
                if start.elapsed() > Duration::from_secs(20) {
                    return Delivery::Retry("the session did not stop".into());
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        let dir = Path::new(cwd);
        let dir = dir.is_dir().then_some(dir);
        match self.run(&["--bg", "--resume", session, "--", text], dir, Duration::from_secs(60)) {
            Ok((_, out)) if out.contains("started a copy") => {
                if let Some(copy) = copy_id(&out) {
                    let _ = self.run(&["stop", &copy], None, Duration::from_secs(30));
                    let _ = self.run(&["rm", &copy], None, Duration::from_secs(30));
                }
                Delivery::Retry("the session was still running".into())
            }
            Ok((true, _)) => Delivery::Sent,
            Ok((false, out)) if out.contains("No conversation found") => Delivery::Fail("Claude Code no longer has this session.".into()),
            Ok((false, out)) => Delivery::Retry(tail(&out)),
            Err(e) => Delivery::Retry(e),
        }
    }
}

fn copy_id(out: &str) -> Option<String> {
    let rest = out.split("copy as ").nth(1)?;
    let id: String = rest.chars().take_while(char::is_ascii_hexdigit).collect();
    (id.len() >= 6).then_some(id)
}

fn tail(s: &str) -> String {
    let t = s.trim();
    t.char_indices().rev().nth(299).map_or(t, |(i, _)| &t[i..]).to_string()
}

/// Did this session already get this text at or after `since`? Answers the one question
/// a crash leaves open: "was it sent or not?"
pub fn transcript_has(transcript: &str, text: &str, since: u64) -> bool {
    let Ok(f) = std::fs::File::open(transcript) else { return false };
    use std::io::{BufRead, BufReader};
    BufReader::new(f).lines().map_while(Result::ok).any(|line| {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else { return false };
        if v["type"] != "user" {
            return false;
        }
        let c = &v["message"]["content"];
        let same = c.as_str() == Some(text) || c.as_array().is_some_and(|a| a.iter().any(|p| p["text"].as_str() == Some(text)));
        // Timestamps are ISO 8601 in UTC, so they compare as text.
        same && v["timestamp"].as_str().is_some_and(|t| t >= iso_utc(since).as_str())
    })
}

/// 2026-01-31T09:41:00.000Z
pub fn iso_utc(ms: u64) -> String {
    let (days, secs) = ((ms / 86_400_000) as i64, ms / 1000 % 86_400);
    // Days to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z", secs / 3600, secs / 60 % 60, secs % 60, ms % 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_utc(1_709_210_096_789), "2024-02-29T12:34:56.789Z");
    }

    #[test]
    fn finds_the_copy() {
        assert_eq!(copy_id("started a copy as 1a2b3c4d · x"), Some("1a2b3c4d".into()));
        assert_eq!(copy_id("backgrounded · 1a2b3c4d"), None);
    }
}
