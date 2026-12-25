//! `asktap connect` and `asktap disconnect` for the agents' own config files.
//!
//! Every file is copied to `~/.asktap/backup` before the first change. Undo puts the
//! exact original bytes back. If you edited the file in the meantime, undo removes
//! only AskTap's lines and keeps your edits.
use crate::{fsx, paths::Paths};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::fs;
use std::io::{Error, Result};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// Events AskTap listens to, and the tool each is limited to.
pub const CLAUDE_HOOKS: [(&str, Option<&str>); 5] = [
    ("Notification", None),
    ("Stop", None),
    ("UserPromptSubmit", None),
    ("PreToolUse", Some("AskUserQuestion")),
    ("PostToolUse", Some("AskUserQuestion")),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Claude,
    Codex,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Touched {
    pub kind: Kind,
    /// The real file, with symlinks followed, so a linked dotfile stays a link.
    pub path: PathBuf,
    /// None: the file did not exist and undo deletes it.
    pub backup: Option<PathBuf>,
    pub mode: u32,
    /// What AskTap wrote. If the file still has this hash, undo is byte for byte.
    pub written: String,
    pub made_dir: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Manifest {
    pub files: Vec<Touched>,
    #[serde(default)]
    pub service: Option<crate::service::Installed>,
}

impl Manifest {
    pub fn load(p: &Paths) -> Self {
        fsx::read_json(&p.manifest()).unwrap_or_default()
    }
    pub fn save(&self, p: &Paths) -> Result<()> {
        fsx::write_json(&p.manifest(), self)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Undone {
    /// Exactly the original bytes.
    Restored,
    /// AskTap created the file, so it is gone again.
    Removed,
    /// You changed the file since: only AskTap's part was taken out.
    Cleaned,
    /// Nothing of AskTap's was left in it.
    Untouched,
}

fn target(p: &Paths, kind: Kind) -> PathBuf {
    let f = match kind {
        Kind::Claude => p.claude_settings(),
        Kind::Codex => p.codex_config(),
    };
    fs::canonicalize(&f).unwrap_or(f)
}

fn hook_command(p: &Paths, agent: &str) -> String {
    // `|| true`: even with the binary gone, the agent sees a clean exit.
    format!("{} hook {agent} 2>/dev/null || true", sh_quote(&p.bin().to_string_lossy()))
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn ours(p: &Paths, hook: &Value) -> bool {
    hook["command"].as_str().is_some_and(|c| c == hook_command(p, "claude"))
}

/// Check that a file can be changed safely, without changing it.
pub fn check(p: &Paths, kind: Kind) -> std::result::Result<(), String> {
    let path = target(p, kind);
    match fs::read(&path) {
        Ok(b) => change(p, kind, Some(&b)).map(|_| ()).map_err(|e| format!("{}: {e}. Nothing was changed.", p.short(&path))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", p.short(&path))),
    }
}

/// The new content, plus the notify command it replaces (Codex).
type Change = (Vec<u8>, Option<Vec<String>>);

/// None if AskTap is already in.
fn change(p: &Paths, kind: Kind, old: Option<&[u8]>) -> std::result::Result<Option<Change>, String> {
    match kind {
        Kind::Claude => add_claude(p, old).map(|o| o.map(|b| (b, None))),
        Kind::Codex => add_codex(p, old),
    }
}

/// Add AskTap to one agent's config. Safe to run twice. Returns false if nothing had to change.
pub fn install(p: &Paths, m: &mut Manifest, kind: Kind) -> Result<bool> {
    let path = target(p, kind);
    let dir = path.parent().ok_or_else(|| Error::other("no parent folder"))?.to_path_buf();
    let old = match fs::read(&path) {
        Ok(b) => Some(b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let Some((new, previous)) = change(p, kind, old.as_deref()).map_err(Error::other)? else {
        return Ok(false);
    };
    let mode = fs::metadata(&path).map_or(0o600, |m| m.permissions().mode() & 0o7777);
    let backup = match &old {
        Some(bytes) => {
            fsx::private_dir(&p.backup())?;
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let agent = if kind == Kind::Claude { "claude" } else { "codex" };
            let b = p.backup().join(format!("{agent}-{}-{name}", fsx::now_ms()));
            fsx::write_atomic(&b, bytes, 0o600)?;
            Some(b)
        }
        None => None,
    };
    let made_dir = !dir.exists();
    // The record goes first: if the next step fails, undo still knows what to do.
    m.files.retain(|f| f.path != path);
    m.files.push(Touched { kind, path: path.clone(), backup, mode, written: fsx::sha256(&new), made_dir });
    m.save(p)?;
    if let Some(prev) = previous {
        fsx::write_json(&p.codex_previous(), &prev)?;
    }
    if made_dir {
        fsx::private_dir(&dir)?;
    }
    fsx::write_atomic(&path, &new, mode)?;
    Ok(true)
}

pub fn uninstall(p: &Paths, t: &Touched) -> Result<Undone> {
    let now = match fs::read(&t.path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Undone::Untouched),
        Err(e) => return Err(e),
    };
    let original = t.backup.as_ref().map(fs::read).transpose()?;
    let done = if fsx::sha256(&now) == t.written {
        match &original {
            Some(bytes) => {
                fsx::write_atomic(&t.path, bytes, t.mode)?;
                Undone::Restored
            }
            None => {
                fs::remove_file(&t.path)?;
                Undone::Removed
            }
        }
    } else {
        let cleaned = match t.kind {
            Kind::Claude => remove_claude(p, &now, original.as_deref()),
            Kind::Codex => remove_codex(p, &now),
        }
        .map_err(|e| Error::other(format!("{}: {e}", p.short(&t.path))))?;
        match cleaned {
            None => Undone::Untouched,
            Some(new) => {
                let mode = fs::metadata(&t.path)?.permissions().mode() & 0o7777;
                fsx::write_atomic(&t.path, &new, mode)?;
                Undone::Cleaned
            }
        }
    };
    if t.made_dir
        && let Some(d) = t.path.parent()
    {
        let _ = fs::remove_dir(d); // only works when empty, which is the point
    }
    Ok(done)
}

fn add_claude(p: &Paths, old: Option<&[u8]>) -> std::result::Result<Option<Vec<u8>>, String> {
    let text = old.map(|b| std::str::from_utf8(b).map_err(|e| e.to_string())).transpose()?.unwrap_or("");
    let mut root: Value =
        if text.trim().is_empty() { json!({}) } else { serde_json::from_str(text).map_err(|e| format!("not valid JSON ({e})"))? };
    let top = root.as_object_mut().ok_or("not a JSON object")?;
    let hooks = top.entry("hooks").or_insert_with(|| json!({})).as_object_mut().ok_or("\"hooks\" is not an object")?;
    let mut changed = false;
    for (event, matcher) in CLAUDE_HOOKS {
        let groups =
            hooks.entry(event).or_insert_with(|| json!([])).as_array_mut().ok_or_else(|| format!("hooks.{event} is not a list"))?;
        let there = groups.iter().any(|g| g["hooks"].as_array().is_some_and(|hs| hs.iter().any(|h| ours(p, h))));
        if there {
            continue;
        }
        let mut group = Map::new();
        if let Some(m) = matcher {
            group.insert("matcher".into(), json!(m));
        }
        group.insert("hooks".into(), json!([{ "type": "command", "command": hook_command(p, "claude"), "timeout": 5 }]));
        groups.push(Value::Object(group));
        changed = true;
    }
    changed.then(|| pretty(&root)).transpose()
}

fn pretty(v: &Value) -> std::result::Result<Vec<u8>, String> {
    let mut out = serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?;
    out.push(b'\n');
    Ok(out)
}

fn remove_claude(p: &Paths, now: &[u8], original: Option<&[u8]>) -> std::result::Result<Option<Vec<u8>>, String> {
    let mut root: Value =
        serde_json::from_slice(now).map_err(|e| format!("not valid JSON ({e}). Remove the lines with \"asktap\" by hand"))?;
    let before: Value = original.and_then(|b| serde_json::from_slice(b).ok()).unwrap_or(Value::Null);
    let Some(hooks) = root.get_mut("hooks").and_then(Value::as_object_mut) else { return Ok(None) };
    let mut changed = false;
    for (event, _) in CLAUDE_HOOKS {
        let Some(groups) = hooks.get_mut(event).and_then(Value::as_array_mut) else { continue };
        for g in groups.iter_mut() {
            let mut emptied = false;
            if let Some(hs) = g.get_mut("hooks").and_then(Value::as_array_mut) {
                let n = hs.len();
                hs.retain(|h| !ours(p, h));
                if hs.len() != n {
                    changed = true;
                    emptied = hs.is_empty();
                }
            }
            if emptied {
                *g = Value::Null;
            }
        }
        groups.retain(|g| !g.is_null());
        if groups.is_empty() && before["hooks"].get(event).is_none() {
            hooks.shift_remove(event);
        }
    }
    if hooks.is_empty() && before.get("hooks").is_none() {
        root.as_object_mut().expect("has hooks").shift_remove("hooks");
    }
    changed.then(|| pretty(&root)).transpose()
}

fn codex_notify(p: &Paths) -> toml_edit::Item {
    let mut a = toml_edit::Array::new();
    a.extend([p.bin().to_string_lossy().as_ref(), "hook", "codex"]);
    toml_edit::value(a)
}

fn notify_words(doc: &toml_edit::DocumentMut) -> std::result::Result<Option<Vec<String>>, String> {
    let Some(item) = doc.get("notify") else { return Ok(None) };
    item.as_array()
        .and_then(|a| a.iter().map(|v| v.as_str().map(String::from)).collect::<Option<Vec<_>>>())
        .map(Some)
        .ok_or_else(|| "\"notify\" is not a list of words".into())
}

fn is_our_notify(p: &Paths, words: &[String]) -> bool {
    words.first().is_some_and(|w| *w == p.bin().to_string_lossy()) && words.get(1).is_some_and(|w| w == "hook")
}

type CodexChange = Option<Change>;

fn add_codex(p: &Paths, old: Option<&[u8]>) -> std::result::Result<CodexChange, String> {
    let text = old.map(|b| std::str::from_utf8(b).map_err(|e| e.to_string())).transpose()?.unwrap_or("");
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("not valid TOML ({e})"))?;
    let prev = notify_words(&doc)?;
    if prev.as_ref().is_some_and(|w| is_our_notify(p, w)) {
        return Ok(None);
    }
    doc["notify"] = codex_notify(p);
    Ok(Some((doc.to_string().into_bytes(), prev.filter(|w| !w.is_empty()))))
}

fn remove_codex(p: &Paths, now: &[u8]) -> std::result::Result<Option<Vec<u8>>, String> {
    let text = std::str::from_utf8(now).map_err(|e| e.to_string())?;
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("not valid TOML ({e}). Remove the \"notify\" line by hand"))?;
    if !notify_words(&doc)?.is_some_and(|w| is_our_notify(p, &w)) {
        return Ok(None);
    }
    match fsx::read_json::<Vec<String>>(&p.codex_previous()) {
        Some(prev) => {
            let mut a = toml_edit::Array::new();
            a.extend(prev);
            doc["notify"] = toml_edit::value(a);
        }
        None => {
            doc.remove("notify");
        }
    }
    Ok(Some(doc.to_string().into_bytes()))
}

/// Find a program on PATH.
pub fn which(name: &str, path: &str) -> Option<PathBuf> {
    path.split(':')
        .filter(|d| !d.is_empty())
        .map(|d| Path::new(d).join(name))
        .find(|f| fs::metadata(f).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0))
}
