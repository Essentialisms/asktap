//! Drives the real binary, the way the README says, in a throwaway home.
//! Set ASKTAP_BIN to test a release binary instead of the one Cargo just built.
#![allow(dead_code)]
use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

pub const SESSION: &str = "00000000-1111-4222-8333-444444444444";
pub const ASK: &str = "claude-00000000-1111-4222-8333-444444444444";

pub fn bin() -> PathBuf {
    std::env::var_os("ASKTAP_BIN").map_or_else(|| env!("CARGO_BIN_EXE_asktap").into(), PathBuf::from)
}

pub fn fixture(name: &str) -> String {
    fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/{name}.json"))).unwrap()
}

/// Stands in for Claude Code: same commands, same output shapes, a log of every call.
const FAKE_CLAUDE: &str = r#"#!/bin/sh
D="$FAKE_DIR"; [ -n "$D" ] || D="$(dirname "$0")"
case "$1" in
  --version) echo "2.1.354 (Claude Code)" ;;
  agents) cat "$D/agents.json" ;;
  stop) echo "stop $2" >> "$D/calls"; echo '[]' > "$D/agents.json"; echo "stopped $2"
    # Like the real one: gone from the list at once, but its process lives on for a moment.
    [ -f "$D/pid" ] && { (sleep 1; kill "$(cat "$D/pid")") >/dev/null 2>&1 & } ;;
  rm) echo "rm $2" >> "$D/calls" ;;
  --bg)
    [ -f "$D/slow" ] && { : > "$D/started"; sleep 3; }
    { echo "resume $3"; for a in "$@"; do printf 'arg:%s\n' "$a"; done; } >> "$D/calls"
    if [ -f "$D/copies" ] || { [ -f "$D/pid" ] && kill -0 "$(cat "$D/pid")" 2>/dev/null; }; then
      rm -f "$D/copies"
      echo "note: session 00000000 is already running in the background, so this started a copy as cabfcc72." >&2
      echo "backgrounded · cabfcc72 · shop"; exit 0
    fi
    [ -f "$D/fail" ] && { echo "No conversation found with session ID" >&2; exit 1; }
    echo "backgrounded · $(echo "$3" | cut -c1-8) · shop" ;;
esac
"#;

pub struct Home {
    pub dir: PathBuf,
    pub fake: PathBuf,
    pub port: u16,
}

impl Home {
    pub fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("asktap test {}-{n}", std::process::id())); // a space, on purpose
        let _ = fs::remove_dir_all(&dir);
        let fake = dir.join("fake bin");
        fs::create_dir_all(&fake).unwrap();
        fs::create_dir_all(dir.join("home/.claude")).unwrap();
        fs::write(fake.join("claude"), FAKE_CLAUDE).unwrap();
        fs::set_permissions(fake.join("claude"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(fake.join("agents.json"), "[]").unwrap();
        // Below the range the system hands out for ordinary connections. Look by connecting:
        // a port opened here could be inherited by a program another test starts right now.
        let first = 20_000 + (std::process::id() * 40 + n) % 10_000;
        let port = (first..first + 2000).step_by(40).map(|p| p as u16).find(|p| TcpStream::connect(("127.0.0.1", *p)).is_err());
        let port = port.expect("a free port");
        Self { dir, fake, port }
    }

    pub fn home(&self) -> PathBuf {
        self.dir.join("home")
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.home().join(rel)
    }

    pub fn with_codex(self) -> Self {
        fs::write(self.fake.join("codex"), "#!/bin/sh\n[ \"$1\" = --version ] && echo 'codex-cli 0.98.0'\nexit 0\n").unwrap();
        fs::set_permissions(self.fake.join("codex"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::create_dir_all(self.path(".codex")).unwrap();
        self
    }

    pub fn cmd(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut c = Command::new(program);
        c.env_clear()
            .env("HOME", self.home())
            .env("PATH", format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", self.fake.display()))
            .env("ASKTAP_GRACE", "0")
            .env("ASKTAP_SETTLE", "9")
            .env("NO_COLOR", "1");
        for k in ["XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS", "USER"] {
            if let Some(v) = std::env::var_os(k) {
                c.env(k, v);
            }
        }
        c
    }

    pub fn asktap(&self, args: &[&str]) -> Output {
        let out = self.cmd(bin()).args(args).stdin(Stdio::null()).output().unwrap();
        println!("$ asktap {}\n{}{}", args.join(" "), String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        out
    }

    pub fn connect(&self) {
        let port = self.port.to_string();
        // ASKTAP_LOGIN_ITEM=1 tests the real login item too (CI does, on fresh machines).
        let mut args = vec!["connect", "--yes", "--port", &port];
        if std::env::var_os("ASKTAP_LOGIN_ITEM").is_none() {
            args.push("--no-login-item");
        }
        assert!(self.asktap(&args).status.success());
    }

    pub fn disconnect(&self) {
        assert!(self.asktap(&["disconnect"]).status.success());
    }

    /// Run the exact hook commands from settings.json for one recorded event, as the agent does.
    pub fn hook(&self, fixture_name: &str) {
        let input = fixture(fixture_name);
        self.hook_raw(&input);
    }

    pub fn hook_raw(&self, input: &str) {
        let ev: Value = serde_json::from_str(input).unwrap();
        for command in self.hook_commands(ev["hook_event_name"].as_str().unwrap(), ev["tool_name"].as_str()) {
            let (code, took, noise) = self.sh(&command, input.as_bytes());
            assert_eq!(code, Some(0), "a hook must exit 0");
            assert!(took < Duration::from_secs(1), "a hook took {took:?}");
            // With your message goes the note about answers. Nothing else is ever printed.
            if ev["hook_event_name"] == "UserPromptSubmit" && !noise.is_empty() {
                let v: Value = serde_json::from_str(&noise).expect("what Claude Code reads as context");
                assert_eq!(v["hookSpecificOutput"]["hookEventName"], "UserPromptSubmit");
                assert!(v["hookSpecificOutput"]["additionalContext"].as_str().unwrap().contains("Answers: "));
            } else {
                assert_eq!(noise, "", "a hook must print nothing");
            }
        }
    }

    pub fn hook_commands(&self, event: &str, tool: Option<&str>) -> Vec<String> {
        let s: Value = serde_json::from_slice(&fs::read(self.path(".claude/settings.json")).unwrap()).unwrap();
        let mut out = vec![];
        for g in s["hooks"][event].as_array().into_iter().flatten() {
            if g["matcher"].as_str().is_none_or(|m| Some(m) == tool) {
                out.extend(
                    g["hooks"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter_map(|h| h["command"].as_str())
                        .filter(|c| c.contains("asktap"))
                        .map(String::from),
                );
            }
        }
        out
    }

    pub fn sh(&self, command: &str, input: &[u8]) -> (Option<i32>, Duration, String) {
        let start = Instant::now();
        let mut c =
            self.cmd("sh").args(["-c", command]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let _ = c.stdin.take().unwrap().write_all(input);
        let o = c.wait_with_output().unwrap();
        (o.status.code(), start.elapsed(), String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).into_owned())
    }

    pub fn key(&self) -> String {
        fs::read_to_string(self.path(".asktap/token")).unwrap().trim().into()
    }

    pub fn raw(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (u16, String) {
        let mut s = TcpStream::connect(("127.0.0.1", self.port)).expect("the desk is up");
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let mut req = format!("{method} {path} HTTP/1.0\r\nContent-Length: {}\r\n", body.len());
        if !headers.iter().any(|(k, _)| *k == "Host") {
            req += &format!("Host: 127.0.0.1:{}\r\n", self.port);
        }
        for (k, v) in headers {
            req += &format!("{k}: {v}\r\n");
        }
        s.write_all(format!("{req}\r\n{body}").as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        (out.split(' ').nth(1).unwrap().parse().unwrap(), out)
    }

    pub fn api(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        let auth = format!("Bearer {}", self.key());
        let body = if body.is_null() { String::new() } else { body.to_string() };
        let (code, out) = self.raw(method, path, &[("Authorization", &auth), ("Content-Type", "application/json")], &body);
        (code, serde_json::from_str(out.split_once("\r\n\r\n").unwrap().1).unwrap_or(Value::Null))
    }

    pub fn ask(&self) -> Value {
        self.api("GET", &format!("/api/asks/{ASK}"), Value::Null).1
    }

    pub fn wait_ask(&self, what: &str, ok: impl Fn(&Value) -> bool) -> Value {
        wait(what, || Some(self.ask()).filter(&ok))
    }

    pub fn reply(&self, op: &str, rev: u64, text: &str) -> (u16, Value) {
        self.api("POST", &format!("/api/asks/{ASK}/reply"), json!({ "op": op, "rev": rev, "text": text }))
    }

    pub fn op(&self, op: &str) -> Value {
        self.api("GET", &format!("/api/ops/{op}"), Value::Null).1
    }

    pub fn calls(&self) -> String {
        fs::read_to_string(self.fake.join("calls")).unwrap_or_default()
    }

    pub fn agents(&self, kind: &str, status: &str) {
        fs::write(
            self.fake.join("agents.json"),
            json!([{ "pid": 1, "id": "00000000", "cwd": "/home/dev/shop-api", "kind": kind, "startedAt": 1, "sessionId": SESSION, "name": "shop", "status": status, "state": "working" }]).to_string(),
        )
        .unwrap();
    }

    /// The same, with a process that really runs.
    pub fn agent_with_process(&self) {
        self.agents("background", "idle");
        let mut c = Command::new("sleep").arg("60").spawn().unwrap();
        let list = fs::read_to_string(self.fake.join("agents.json")).unwrap();
        fs::write(self.fake.join("agents.json"), list.replace("\"pid\":1,", &format!("\"pid\":{},", c.id()))).unwrap();
        assert!(fs::read_to_string(self.fake.join("agents.json")).unwrap().contains(&c.id().to_string()));
        fs::write(self.fake.join("pid"), c.id().to_string()).unwrap();
        std::thread::spawn(move || c.wait());
    }

    pub fn desk_pid(&self) -> String {
        fs::read_to_string(self.path(".asktap/pid")).unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        if self.path(".asktap").exists() {
            let _ = self.cmd(bin()).arg("disconnect").output();
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

pub fn wait<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(start.elapsed() < Duration::from_secs(15), "waited too long for: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}
