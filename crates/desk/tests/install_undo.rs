//! `asktap connect`, then `asktap disconnect`: every file must be byte for byte as before.
mod common;
use common::Home;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const BUSY_SETTINGS: &str = "{\n    \"model\":\"opus\",  \"big\": 12345678901234567890123, \"ratio\": 1.10,\n\t\"hooks\": { \"Stop\": [ { \"hooks\": [ {\"type\":\"command\",\"command\":\"say 'done é'\"} ] } ],\n \"PreToolUse\": [{\"matcher\":\"Bash\",\"hooks\":[{\"type\":\"command\",\"command\":\"check.sh\"}]}] },\n  \"zeta\": 1, \"alpha\": [1,2 , 3]\n}";
const BUSY_CODEX: &str =
    "# my settings\nmodel = \"gpt-5\"   # keep\nnotify = [\n  \"/usr/bin/say\", # speak\n  \"turn ended\",\n]\n\n[tools]\nweb = true\n";

/// Path, type, mode and content of everything under the home folder.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, (u32, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, (u32, Vec<u8>)>) {
        for f in fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()) {
            let m = fs::symlink_metadata(&f).unwrap();
            let rel = f.strip_prefix(root).unwrap().to_path_buf();
            if m.is_symlink() {
                out.insert(rel, (0, fs::read_link(&f).unwrap().into_os_string().into_encoded_bytes()));
            } else if m.is_dir() {
                // The system's own service folders may be new; what counts is that they hold nothing of ours.
                if !["Library", ".config"].iter().any(|d| rel.starts_with(d)) {
                    out.insert(rel, (m.permissions().mode(), vec![]));
                }
                walk(root, &f, out);
            } else {
                out.insert(rel, (m.permissions().mode(), fs::read(&f).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn there_and_back(h: &Home) {
    let before = snapshot(&h.home());
    h.connect();
    assert_ne!(before, snapshot(&h.home()));
    let once = fs::read(h.path(".claude/settings.json")).unwrap();
    h.connect(); // again: nothing doubles, and undo still knows the original
    assert_eq!(once, fs::read(h.path(".claude/settings.json")).unwrap());
    h.disconnect();
    assert_eq!(before, snapshot(&h.home()));
}

#[test]
fn settings_with_hooks_and_odd_formatting() {
    let h = Home::new().with_codex();
    fs::write(h.path(".claude/settings.json"), BUSY_SETTINGS).unwrap();
    fs::set_permissions(h.path(".claude/settings.json"), fs::Permissions::from_mode(0o640)).unwrap();
    fs::write(h.path(".codex/config.toml"), BUSY_CODEX).unwrap();
    there_and_back(&h);
}

#[test]
fn no_settings_yet() {
    there_and_back(&Home::new().with_codex());
}

#[test]
fn no_claude_folder_yet() {
    let h = Home::new();
    fs::remove_dir(h.path(".claude")).unwrap();
    there_and_back(&h);
}

#[test]
fn linked_dotfiles_stay_links() {
    let h = Home::new();
    fs::create_dir_all(h.path("dotfiles")).unwrap();
    fs::write(h.path("dotfiles/claude.json"), BUSY_SETTINGS).unwrap();
    std::os::unix::fs::symlink(h.path("dotfiles/claude.json"), h.path(".claude/settings.json")).unwrap();
    there_and_back(&h);
}

#[test]
fn your_own_hooks_and_values_survive_connect() {
    let h = Home::new().with_codex();
    fs::write(h.path(".claude/settings.json"), BUSY_SETTINGS).unwrap();
    fs::write(h.path(".codex/config.toml"), BUSY_CODEX).unwrap();
    h.connect();
    let s = fs::read_to_string(h.path(".claude/settings.json")).unwrap();
    for keep in ["say 'done é'", "check.sh", "12345678901234567890123", "1.10"] {
        assert!(s.contains(keep), "lost {keep}");
    }
    let c = fs::read_to_string(h.path(".codex/config.toml")).unwrap();
    assert!(c.contains("# my settings") && c.contains("web = true"));
    assert_eq!(
        fs::read_to_string(h.path(".asktap/codex-notify.json")).unwrap().split_whitespace().collect::<String>(),
        r#"["/usr/bin/say","turnended"]"#
    );
}

#[test]
fn edits_made_while_connected_are_kept() {
    let h = Home::new().with_codex();
    fs::write(h.path(".claude/settings.json"), BUSY_SETTINGS).unwrap();
    fs::write(h.path(".codex/config.toml"), BUSY_CODEX).unwrap();
    h.connect();
    for (f, from, to) in [(".claude/settings.json", "\"opus\"", "\"sonnet\""), (".codex/config.toml", "web = true", "web = false")] {
        let s = fs::read_to_string(h.path(f)).unwrap().replace(from, to);
        fs::write(h.path(f), s).unwrap();
    }
    h.disconnect();
    let s = fs::read_to_string(h.path(".claude/settings.json")).unwrap();
    assert!(s.contains("sonnet") && !s.contains("asktap"));
    let mut want: serde_json::Value = serde_json::from_str(BUSY_SETTINGS).unwrap();
    want["model"] = "sonnet".into();
    assert_eq!(want, serde_json::from_str::<serde_json::Value>(&s).unwrap());
    let c = fs::read_to_string(h.path(".codex/config.toml")).unwrap();
    assert!(c.contains("web = false") && c.contains("/usr/bin/say") && !c.contains("asktap"));
}

#[test]
fn broken_settings_are_left_alone() {
    let h = Home::new();
    fs::write(h.path(".claude/settings.json"), "{ \"model\": ").unwrap();
    let before = snapshot(&h.home());
    let out = h.asktap(&["connect", "--yes", "--no-login-item"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("Nothing was changed"));
    assert_eq!(before, snapshot(&h.home()));
}

#[test]
fn nobody_to_ask_changes_nothing() {
    let h = Home::new();
    let before = snapshot(&h.home());
    assert!(!h.asktap(&["connect"]).status.success());
    assert_eq!(before, snapshot(&h.home()));
}

/// The old desk is stopped, but the system hasn't let go of its port yet.
#[test]
fn an_update_waits_for_the_port() {
    let h = Home::new();
    h.connect();
    let _ = std::process::Command::new("kill").args(["-9", &h.desk_pid()]).status();
    let held = common::wait("the port", || std::net::TcpListener::bind(("127.0.0.1", h.port)).ok());
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(2));
        drop(held);
    });
    h.connect();
    release.join().unwrap();
    assert_eq!(h.api("GET", "/api/asks", serde_json::Value::Null).0, 200);
}

/// A failed update leaves the desk running, not switched off.
#[test]
fn a_failed_update_leaves_a_desk() {
    let h = Home::new();
    h.connect();
    let up = || h.api("GET", "/api/asks", serde_json::Value::Null).0;

    // A port somebody else has: nothing is stopped.
    let other = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let pid = h.desk_pid();
    let taken = other.local_addr().unwrap().port().to_string();
    assert!(!h.asktap(&["connect", "--yes", "--no-login-item", "--port", &taken]).status.success());
    assert_eq!((h.desk_pid(), up()), (pid.clone(), 200));

    // It fails after the old desk was stopped: the new program can't be copied.
    let bin = h.path(".asktap/bin");
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o500)).unwrap();
    let o = h.asktap(&["connect", "--yes", "--no-login-item"]);
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("The desk was started again"));
    assert_ne!(h.desk_pid(), pid);
    assert_eq!(up(), 200);
}
