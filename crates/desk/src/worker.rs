//! Background work: read hook events, hand over answers, purge old items.
use crate::config::Config;
use crate::store::{Kind, State, Store};
use asktap_connector::event::{Agent, Event};
use asktap_connector::{Delivery, claude::Claude, codex::Codex, fsx, install::which, paths::Paths};
use std::sync::Arc;
use std::time::Duration;

/// Read what the hooks left, oldest first.
pub fn drain_spool(p: &Paths, store: &Store) {
    let Ok(dir) = std::fs::read_dir(p.spool()) else { return };
    let mut files: Vec<_> = dir.flatten().map(|f| f.path()).filter(|f| f.extension().is_some_and(|x| x == "json")).collect();
    files.sort();
    for f in files {
        match fsx::read_json::<Event>(&f) {
            // Keep the file if the event could not be saved: next round tries again.
            Some(e) if store.apply(&e).is_err() => return,
            _ => {
                let _ = std::fs::remove_file(&f);
            }
        }
    }
}

fn find(name: &str, var: &str, c: &Config) -> Option<std::path::PathBuf> {
    std::env::var_os(var).map(Into::into).or_else(|| which(name, &c.path))
}

fn claude(c: &Config) -> Option<Claude> {
    Some(Claude { bin: find("claude", "ASKTAP_CLAUDE_BIN", c)?, path: c.path.clone() })
}

/// A permission answered in the terminal fires no hook. Look, and clear the card.
fn check_permissions(c: &Config, store: &Store) {
    let open: Vec<_> = store.asks().into_iter().filter(|a| a.state == State::Open && a.kind == Kind::Permission).collect();
    if open.is_empty() {
        return;
    }
    let Some(Ok(sessions)) = claude(c).map(|x| x.sessions()) else { return };
    for a in open {
        if sessions.iter().any(|s| s.session_id == a.session && s.status.as_deref() == Some("busy")) {
            let _ = store.close(&a.id, State::Done);
        }
    }
}

pub fn deliver(p: &Paths, c: &Config, agent: Agent, session: &str, cwd: &str, text: &str) -> Delivery {
    match agent {
        Agent::ClaudeCode => match claude(c) {
            Some(x) => x.deliver(session, cwd, text),
            None => Delivery::Retry("the claude command was not found".into()),
        },
        Agent::Codex => match find("codex", "ASKTAP_CODEX_BIN", c) {
            Some(bin) => Codex { bin, path: c.path.clone(), log: p.root.join("codex-last.log") }.deliver(session, cwd, text),
            None => Delivery::Retry("the codex command was not found".into()),
        },
        Agent::External => Delivery::Fail("nothing to deliver to".into()),
    }
}

pub fn start(p: Paths, c: Config, store: Arc<Store>) {
    {
        let (p, store) = (p.clone(), store.clone());
        std::thread::spawn(move || {
            loop {
                drain_spool(&p, &store);
                std::thread::sleep(Duration::from_millis(250));
            }
        });
    }
    {
        let (c, store) = (c.clone(), store.clone());
        std::thread::spawn(move || {
            loop {
                store.purge();
                for _ in 0..360 {
                    std::thread::sleep(Duration::from_secs(10));
                    check_permissions(&c, &store);
                }
            }
        });
    }
    std::thread::spawn(move || {
        loop {
            store.settle();
            while let Some((op, ask)) = store.take_due() {
                let session = ask.session.as_deref().unwrap_or_default();
                let out = deliver(&p, &c, ask.agent, session, &ask.cwd, &op.text);
                store.finish(&op.id, out);
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    });
}
