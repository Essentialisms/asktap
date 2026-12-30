//! From a recorded Claude Code event to an answer in the same session, exactly once.
mod common;
use common::{ASK, Home, SESSION, fixture, wait};
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::time::Duration;

fn asked() -> (Home, u64) {
    let h = Home::new();
    h.connect();
    h.hook("user_prompt_submit");
    h.hook("stop_question");
    let a = h.wait_ask("the question", |a| a["state"] == "open");
    (h, a["rev"].as_u64().unwrap())
}

#[test]
fn every_event_does_its_part() {
    let h = Home::new();
    h.connect();
    h.hook("session_start");
    h.hook("user_prompt_submit");
    h.hook("pre_tool_use_question");
    let a = h.wait_ask("the choice", |a| a["kind"] == "choice");
    assert_eq!(
        a["text"],
        "Which colour do you prefer?\n1. Red: Choose red as your preferred colour.\n2. Green: Choose green as your preferred colour.\n3. Blue: Choose blue as your preferred colour."
    );
    assert_eq!((&a["project"], &a["from"]), (&json!("shop-api"), &json!("Claude Code")));
    h.hook("notification_permission"); // Claude Code sends this for the same question
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(h.ask()["kind"], "choice");
    h.hook("post_tool_use_question");
    h.wait_ask("answered in the terminal", |a| a["state"] == "done");
    h.hook("notification_permission");
    h.wait_ask("the permission", |a| a["kind"] == "permission" && a["state"] == "open");
    h.hook("stop_plain");
    h.wait_ask("a finished short run closes it", |a| a["state"] == "done");
    h.hook("stop_question");
    h.wait_ask("the question", |a| a["kind"] == "question" && a["state"] == "open");
    h.hook("user_prompt_submit");
    h.wait_ask("answered in the terminal", |a| a["state"] == "done");
}

#[test]
fn the_answers_to_tap_are_the_sessions_own() {
    let h = Home::new();
    h.connect();
    h.hook("user_prompt_submit");
    let says = |t: &str| h.hook_raw(&fixture("stop_question").replace("Should I continue?", t));
    says("Which plan first?\\n\\nAnswers: Yearly (Recommended) | Monthly | Another one…");
    let a = h.wait_ask("the question", |a| a["state"] == "open");
    assert_eq!(a["text"], "Blue it is.\n\nWhich plan first?");
    assert_eq!(a["choices"], json!(["Yearly (Recommended)", "Monthly", "Another one…"]));
    says("Tell me the price.\\nAnswers: €29 | €39"); // no question mark, but it is asking
    let b = h.wait_ask("the request", |b| b["rev"].as_u64() > a["rev"].as_u64());
    assert_eq!((&b["kind"], &b["choices"]), (&json!("question"), &json!(["€29", "€39"])));
    says("Shall I go on?");
    let c = h.wait_ask("one without answers", |c| c["rev"].as_u64() > b["rev"].as_u64());
    assert_eq!(c["choices"], json!([]), "none of its own: none at all");

    let new = |choices: Value| h.api("POST", "/api/asks", json!({ "id": "build-42", "text": "Deploy build 42?", "choices": choices }));
    assert_eq!(new(json!(["Deploy it"])).0, 400);
    assert_eq!(new(json!(["Deploy it", "Not today"])).0, 201);
    assert_eq!(h.api("GET", "/api/asks/ext-build-42", Value::Null).1["choices"], json!(["Deploy it", "Not today"]));
}

#[test]
fn an_answer_goes_into_the_same_session_once() {
    let (h, rev) = asked();
    h.agents("background", "idle");
    let text = "--yes; $(touch pwned) `x`\nsecond line";
    for _ in 0..3 {
        assert_eq!(h.reply("op-same-0001", rev, text).0, 202); // the phone retries: still one answer
    }
    wait("delivery", || (h.op("op-same-0001")["state"] == "done").then_some(()));
    let want = format!("stop 00000000\nresume {SESSION}\narg:--bg\narg:--resume\narg:{SESSION}\narg:--\narg:{text}\n");
    assert_eq!(h.calls(), want, "one stop, one resume, the text as one plain argument, no permission options");
    h.hook("user_prompt_submit");
    h.wait_ask("working", |a| a["state"] == "working");
    h.hook("stop_plain");
    let a = h.wait_ask("done", |a| a["state"] == "done");
    assert_eq!(a["last_message"], "Done. The header is blue now.");
}

#[test]
fn never_a_copy_of_the_session() {
    let (h, rev) = asked();
    h.agent_with_process();
    assert_eq!(h.reply("op-test-0101", rev, "Blue").0, 202);
    wait("the answer to be sent", || (h.op("op-test-0101")["state"] == "done").then_some(()));
    let calls = h.calls();
    assert_eq!((calls.matches("resume ").count(), calls.contains("rm ")), (1, false), "it waits until the old one is gone: {calls}");

    // Should Claude Code start one anyway, that is no success. Away with it, and you hear
    // about it: the copy may have acted on the answer, so it doesn't go out twice.
    h.hook("stop_question");
    let a = h.wait_ask("the next question", |a| a["state"] == "open" && a["rev"].as_u64() > Some(rev));
    fs::write(h.fake.join("copies"), "").unwrap();
    assert_eq!(h.reply("op-test-0102", a["rev"].as_u64().unwrap(), "Red").0, 202);
    let a = h.wait_ask("the question to come back", |a| a["state"] == "open" && !a["problem"].is_null());
    assert!(a["problem"].as_str().unwrap().contains("a copy"));
    let calls = h.calls();
    assert!(calls.contains("stop cabfcc72") && calls.contains("rm cabfcc72"), "{calls}");
    assert_eq!(calls.matches("arg:Red").count(), 1, "{calls}");
}

#[test]
fn wakes_the_job_the_session_runs_in() {
    let (h, rev) = asked();
    // After /clear the job runs a session with another id. An older AskTap left a second, dead entry for it.
    let own = "beefbeef-1111-4222-8333-444444444444";
    let list = json!([{ "id": "00000000", "sessionId": SESSION, "kind": "background" },
        { "pid": 1, "id": "beefbeef", "sessionId": SESSION, "kind": "background", "status": "idle" }]);
    fs::write(h.fake.join("agents.json"), list.to_string()).unwrap();
    for (id, full) in [("beefbeef", own), ("00000000", SESSION)] {
        fs::create_dir_all(h.path(&format!(".claude/jobs/{id}"))).unwrap();
        fs::write(h.path(&format!(".claude/jobs/{id}/state.json")), json!({ "sessionId": full, "resumeSessionId": SESSION }).to_string())
            .unwrap();
    }
    assert_eq!(h.reply("op-test-0103", rev, "Blue").0, 202);
    wait("the answer to be sent", || (h.op("op-test-0103")["state"] == "done").then_some(()));
    let calls = h.calls();
    assert!(calls.contains("stop beefbeef\n") && calls.contains(&format!("resume {own}\n")), "{calls}");
    assert!(!calls.contains("rm ") && calls.matches("resume ").count() == 1, "another id is no copy: {calls}");
}

#[test]
fn never_answers_a_newer_question() {
    let (h, rev) = asked();
    let newer = fixture("stop_question").replace("Should I continue?", "Delete the database?");
    h.hook_raw(&newer);
    h.wait_ask("the newer question", |a| a["rev"].as_u64() == Some(rev + 1));
    assert_eq!(h.reply("op-stale-0001", rev, "yes").0, 409);
    // Also when the answer was already waiting for a busy session.
    h.agents("background", "busy");
    assert_eq!(h.reply("op-stale-0002", rev + 1, "no").0, 202);
    wait("the wait note", || h.op("op-stale-0002")["message"].as_str().filter(|m| m.contains("working")).map(|_| ()));
    h.hook_raw(&fixture("stop_question").replace("Should I continue?", "Something else?"));
    h.wait_ask("the third question", |a| a["rev"].as_u64() == Some(rev + 2));
    h.agents("background", "idle");
    wait("the old answer to be dropped", || (h.op("op-stale-0002")["state"] == "failed").then_some(()));
    assert_eq!(h.calls(), "");
    assert_eq!(h.ask()["state"], "open");
}

#[test]
fn waits_for_a_busy_session_and_a_terminal() {
    let (h, rev) = asked();
    h.agents("interactive", "idle");
    h.reply("op-busy-0001", rev, "go");
    wait("the terminal note", || h.op("op-busy-0001")["message"].as_str().filter(|m| m.contains("open in a terminal")).map(|_| ()));
    assert_eq!(h.calls(), "");
    fs::write(h.fake.join("agents.json"), "[]").unwrap(); // the terminal is closed
    wait("delivery", || (h.op("op-busy-0001")["state"] == "done").then_some(()));
    assert!(h.calls().starts_with("resume"));
}

#[test]
fn a_failed_answer_comes_back_with_the_reason() {
    let (h, rev) = asked();
    fs::write(h.fake.join("fail"), "").unwrap();
    h.reply("op-fail-0001", rev, "go");
    let a = h.wait_ask("back on the list", |a| a["state"] == "open" && a["problem"].is_string());
    assert_eq!(a["problem"], "Claude Code no longer has this session.");
}

/// The desk dies while an answer is on its way, and is back at once, as a login item is.
/// Returns what became of the answer, and how often it was sent again.
fn crash_while_sending(transcript_line: Option<Value>) -> (Home, Value, usize) {
    let h = Home::new();
    h.connect();
    let transcript = h.dir.join("transcript.jsonl");
    h.hook_raw(
        &fixture("stop_question")
            .replace(&format!("/home/dev/.claude/projects/-home-dev-shop-api/{SESSION}.jsonl"), transcript.to_str().unwrap()),
    );
    let rev = h.wait_ask("the question", |a| a["state"] == "open")["rev"].as_u64().unwrap();
    fs::write(h.fake.join("slow"), "").unwrap(); // the resume takes 3 seconds
    h.reply("op-crash-0001", rev, "go");
    wait("the first send to start", || h.fake.join("started").exists().then_some(()));
    assert!(Command::new("kill").args(["-9", &h.desk_pid()]).status().unwrap().success());
    h.connect();
    // The first send may outlive the desk (it does without a login item). Give it time to end.
    std::thread::sleep(Duration::from_secs(4));
    fs::remove_file(h.fake.join("slow")).unwrap();
    let sends = |h: &Home| h.calls().matches("arg:--resume").count();
    let before = sends(&h);
    if let Some(line) = transcript_line {
        fs::write(&transcript, format!("{line}\n")).unwrap();
    }
    let op = wait("the answer to settle", || Some(h.op("op-crash-0001")).filter(|o| o["state"] == "done" || o["state"] == "failed"));
    let again = sends(&h) - before;
    (h, op, again)
}

fn said(text: &str) -> Option<Value> {
    Some(json!({ "type": "user", "timestamp": "2999-01-01T00:00:00.000Z", "message": { "role": "user", "content": text } }))
}

#[test]
fn crash_after_it_arrived_does_not_send_twice() {
    let (_h, op, again) = crash_while_sending(said("go"));
    assert_eq!(op["state"], "done");
    assert_eq!(again, 0);
}

#[test]
fn crash_before_it_arrived_sends_it() {
    let (_h, op, again) = crash_while_sending(said("something else"));
    assert_eq!(op["state"], "done");
    assert_eq!(again, 1);
}

#[test]
fn crash_and_no_way_to_tell_asks_you() {
    let (h, op, again) = crash_while_sending(None);
    assert_eq!(op["state"], "failed");
    assert_eq!(again, 0, "never a guess");
    let a = h.ask();
    assert_eq!(a["state"], "open");
    assert!(a["problem"].as_str().unwrap().contains("can't tell if it arrived"));
}

#[test]
fn only_you_get_in() {
    let (h, rev) = asked();
    let host = format!("127.0.0.1:{}", h.port);
    assert_eq!(h.raw("GET", "/", &[], "").0, 401);
    assert_eq!(h.raw("GET", "/api/asks", &[], "").0, 401);
    assert_eq!(h.raw("GET", "/api/asks", &[("Authorization", "Bearer wrong")], "").0, 401);
    let auth = format!("Bearer {}", h.key());
    assert_eq!(h.raw("GET", "/api/asks", &[("Authorization", &auth), ("Host", "evil.example")], "").0, 403);
    // The one-time link, as a browser uses it.
    let path = h.api("POST", "/api/link", Value::Null).1["path"].as_str().unwrap().to_string();
    let code = path.rsplit('/').next().unwrap();
    let form = [("Content-Type", "application/x-www-form-urlencoded")];
    let (status, out) = h.raw("POST", "/login", &form, &format!("code={code}"));
    assert_eq!(status, 303);
    let cookie = out.lines().find_map(|l| l.strip_prefix("set-cookie: ")).unwrap().split(';').next().unwrap().to_string();
    assert_eq!(h.raw("POST", "/login", &form, &format!("code={code}")).0, 403, "a link works once");
    let (status, html) = h.raw("GET", "/", &[("Cookie", &cookie)], "");
    assert!(status == 200 && html.contains("1 agent is waiting on you.") && html.contains("Should I continue?"));
    assert!(!html.contains("<script"));
    let body = format!("op=op-form-0001&rev={rev}&text=Yes%2C+go");
    let answer = format!("/ask/{ASK}");
    let evil = [form[0], ("Cookie", cookie.as_str()), ("Origin", "http://evil.example")];
    assert_eq!(h.raw("POST", &answer, &evil, &body).0, 403);
    let own = format!("http://{host}");
    assert_eq!(h.raw("POST", &answer, &[form[0], ("Cookie", &cookie), ("Origin", &own)], &body).0, 303);
    wait("delivery", || (h.op("op-form-0001")["state"] == "done").then_some(()));
    // The key and state are for your eyes only.
    use std::os::unix::fs::PermissionsExt;
    for f in ["token", "state/desk.json", "state/browsers.json", "config.json"] {
        assert_eq!(fs::metadata(h.path(&format!(".asktap/{f}"))).unwrap().permissions().mode() & 0o077, 0, "{f}");
    }
    let audit = fs::read_to_string(h.path(".asktap/state/audit.jsonl")).unwrap();
    assert!(audit.contains("op-form-0001") && !audit.contains("Yes, go"));
}

#[test]
fn text_from_agents_is_never_markup() {
    let h = Home::new();
    h.connect();
    h.hook_raw(&fixture("stop_question").replace("Blue it is.", "<img src=x onerror=alert(1)>"));
    h.wait_ask("the question", |a| a["state"] == "open");
    let auth = format!("Bearer {}", h.key());
    let html = h.raw("GET", &format!("/ask/{ASK}"), &[("Authorization", &auth)], "").1;
    assert!(html.contains("&lt;img src=x") && !html.contains("<img"));
}

#[test]
fn mcp_and_webhook() {
    let h = Home::new();
    h.connect();
    let mut c = h.cmd(common::bin()).arg("mcp").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut to = c.stdin.take().unwrap();
    let mut from = BufReader::new(c.stdout.take().unwrap()).lines();
    writeln!(to, "{}", json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } }))
        .unwrap();
    writeln!(to, "{}", json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).unwrap();
    writeln!(to, "{}", json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).unwrap();
    writeln!(to, "{}", json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "ask_human", "arguments": { "question": "Ship it?" } } })).unwrap();
    let mut next = || serde_json::from_str::<Value>(&from.next().unwrap().unwrap()).unwrap();
    assert_eq!(next()["result"]["serverInfo"]["name"], "asktap");
    assert_eq!(next()["result"]["tools"][0]["name"], "ask_human");
    let ask = wait("the MCP question", || h.api("GET", "/api/asks", Value::Null).1["asks"].get(0).cloned());
    assert_eq!(ask["text"], "Ship it?");
    let id = ask["id"].as_str().unwrap();
    h.api("POST", &format!("/api/asks/{id}/reply"), json!({ "op": "op-mcp-00001", "rev": 1, "text": "Yes, after lunch" }));
    assert_eq!(next()["result"]["content"][0]["text"], "They answered: Yes, after lunch");
    drop(to);
    assert!(c.wait().unwrap().success());

    let (code, new) = h.api("POST", "/api/asks", json!({ "text": "Deploy?", "from": "CI", "id": "build-1234" }));
    assert_eq!((code, new["id"].as_str().unwrap()), (201, "ext-build-1234"));
    h.api("POST", "/api/asks/ext-build-1234/reply", json!({ "op": "op-hook-0001", "rev": 1, "text": "ok" }));
    assert_eq!(h.api("GET", "/api/asks/ext-build-1234?wait=5", Value::Null).1["answer"], "ok");
}

#[test]
fn codex_turns_show_up_and_your_notify_still_runs() {
    let h = Home::new().with_codex();
    let said = h.dir.join("said");
    let say = h.fake.join("say");
    fs::write(&say, format!("#!/bin/sh\necho \"$1 $2\" > '{}'\n", said.display())).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&say, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(h.path(".codex/config.toml"), format!("notify = [{:?}, \"done\"]\n", say.to_str().unwrap())).unwrap();
    h.connect();
    let payload = json!({ "type": "agent-turn-complete", "thread-id": "0199-abc", "turn-id": "1", "cwd": "/home/dev/api", "input-messages": ["x"], "last-assistant-message": "Use tabs?" }).to_string();
    let out = h.cmd(h.path(".asktap/bin/asktap")).args(["hook", "codex", &payload]).output().unwrap();
    assert!(out.status.success());
    let a = wait("the Codex question", || h.api("GET", "/api/asks", Value::Null).1["asks"].get(0).cloned());
    assert_eq!((&a["id"], &a["text"]), (&json!("codex-0199-abc"), &json!("Use tabs?")));
    let line = wait("your own notify", || fs::read_to_string(&said).ok().filter(|s| !s.is_empty()));
    assert_eq!(line.trim(), format!("done {payload}"));
}
