//! Carry an answer into a Codex session. Experimental: see the README.
use crate::Delivery;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Codex {
    pub bin: PathBuf,
    pub path: String,
    pub log: PathBuf,
}

impl Codex {
    /// `codex exec resume` runs the whole turn, so it is left running. When the turn ends,
    /// Codex calls the notify hook and the result shows on the desk.
    pub fn deliver(&self, session: &str, cwd: &str, text: &str) -> Delivery {
        let out = match File::create(&self.log) {
            Ok(f) => Stdio::from(f),
            Err(e) => return Delivery::Retry(e.to_string()),
        };
        let mut cmd = Command::new(&self.bin);
        cmd.args(["exec", "resume", session, "--", text]).env("PATH", &self.path);
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(out);
        if Path::new(cwd).is_dir() {
            cmd.current_dir(cwd);
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return Delivery::Retry(format!("could not run codex: {e}")),
        };
        for _ in 0..30 {
            match child.try_wait() {
                Ok(Some(s)) if !s.success() => return Delivery::Retry(format!("codex stopped at once ({s})")),
                Ok(Some(_)) => return Delivery::Sent,
                _ => std::thread::sleep(Duration::from_millis(100)),
            }
        }
        std::thread::spawn(move || child.wait()); // collect it when it ends
        Delivery::Sent
    }
}
