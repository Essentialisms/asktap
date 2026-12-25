//! With AskTap down, broken or gone, every hook still exits 0 within a second and prints nothing.
mod common;
use common::{Home, fixture, wait};
use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const ALL: [&str; 7] = [
    "user_prompt_submit",
    "pre_tool_use_question",
    "post_tool_use_question",
    "notification_permission",
    "notification_idle",
    "stop_question",
    "stop_plain",
];

fn kill_desk(h: &Home) {
    let pid = h.desk_pid();
    // With a login item the desk would come back, which is its job. Take that away first.
    if let Ok(m) = fs::read_to_string(h.path(".asktap/manifest.json")) {
        let m: serde_json::Value = serde_json::from_str(&m).unwrap();
        if let Some(label) = m["service"]["label"].as_str() {
            let uid = String::from_utf8(Command::new("id").arg("-u").output().unwrap().stdout).unwrap();
            let _ = Command::new("launchctl").args(["bootout", &format!("gui/{}/{label}", uid.trim())]).output();
        }
        if let Some(unit) = m["service"]["unit"].as_str() {
            let _ = h.cmd("systemctl").args(["--user", "stop", unit]).output();
        }
    }
    let _ = Command::new("kill").args(["-9", &pid]).output();
    wait("the desk to die", || std::net::TcpStream::connect(("127.0.0.1", h.port)).is_err().then_some(()));
}

#[test]
fn desk_down_then_back() {
    let h = Home::new();
    h.connect();
    kill_desk(&h);
    for f in ALL {
        h.hook(f); // checks exit code, time and silence
    }
    h.hook("stop_question");
    // Nothing is lost: the desk reads what the hooks left when it returns.
    h.connect();
    h.wait_ask("the question asked while the desk was down", |a| a["text"].as_str().is_some_and(|t| t.ends_with("Should I continue?")));
}

#[test]
fn program_gone() {
    let h = Home::new();
    h.connect();
    kill_desk(&h);
    fs::remove_file(h.path(".asktap/bin/asktap")).unwrap();
    for f in ALL {
        h.hook(f);
    }
}

#[test]
fn spool_not_writable_and_bad_input() {
    let h = Home::new();
    h.connect();
    kill_desk(&h);
    fs::remove_dir_all(h.path(".asktap/spool")).ok();
    fs::write(h.path(".asktap/spool"), "in the way").unwrap();
    h.hook("stop_question");
    let command = &h.hook_commands("Stop", None)[0];
    for bad in [&b""[..], b"not json", b"[]", b"{\"hook_event_name\":7}", &[0xff, 0xfe, 0x00]] {
        let (code, took, noise) = h.sh(command, bad);
        assert_eq!((code, noise.as_str()), (Some(0), ""));
        assert!(took < Duration::from_secs(1));
    }
    fs::remove_file(h.path(".asktap/spool")).unwrap();
}

#[test]
fn input_that_never_ends() {
    let h = Home::new();
    h.connect();
    let start = Instant::now();
    let mut c = h.cmd("sh").args(["-c", &h.hook_commands("Stop", None)[0]]).stdin(Stdio::piped()).spawn().unwrap();
    let mut stdin = c.stdin.take().unwrap();
    stdin.write_all(&fixture("stop_question").as_bytes()[..40]).unwrap();
    assert_eq!(c.wait().unwrap().code(), Some(0));
    assert!(start.elapsed() < Duration::from_secs(1));
}

#[test]
fn agent_with_another_home() {
    let h = Home::new();
    h.connect();
    let other = h.dir.join("other home");
    fs::create_dir_all(&other).unwrap();
    let mut c = h.cmd("sh").env("HOME", &other).args(["-c", &h.hook_commands("Stop", None)[0]]).stdin(Stdio::piped()).spawn().unwrap();
    c.stdin.take().unwrap().write_all(fixture("stop_question").as_bytes()).unwrap();
    assert!(c.wait().unwrap().success());
    h.wait_ask("the question from an agent with another home", |a| a["state"] == "open");
    assert_eq!(fs::read_dir(&other).unwrap().count(), 0, "nothing is written in the other home");
}
