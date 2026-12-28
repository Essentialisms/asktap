//! The desk's pages: plain HTML from the server, no scripts.
use crate::store::{Ask, Kind, Op, OpState, State};
use asktap_connector::event::Agent;
use asktap_connector::fsx::now_ms;
use std::fmt::Write;

pub const CSS: &str = include_str!("style.css");

pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn page(title: &str, refresh: Option<u32>, body: &str) -> String {
    let refresh = refresh.map(|s| format!(r#"<meta http-equiv="refresh" content="{s}">"#)).unwrap_or_default();
    format!(
        r##"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover"><meta name="color-scheme" content="light dark">{refresh}<title>{}</title><link rel="stylesheet" href="/style.css"><link rel="icon" href="/icon.svg"></head><body><main><header><a class="brand" href="/">AskTap</a></header>{body}</main></body></html>"##,
        esc(title)
    )
}

fn ago(ms: u64) -> String {
    match now_ms().saturating_sub(ms) / 1000 {
        s if s < 60 => "just now".into(),
        s if s < 3600 => format!("{} min", s / 60),
        s if s < 86_400 => format!("{} h", s / 3600),
        s => format!("{} d", s / 86_400),
    }
}

fn who(a: &Ask) -> String {
    let mut s = esc(&a.from);
    if !a.project.is_empty() {
        let _ = write!(s, " · {}", esc(&a.project));
    }
    s
}

fn waiting(a: &Ask) -> String {
    let verb = match a.kind {
        Kind::Finished => "finished",
        _ if a.state != State::Open => "asked",
        Kind::Permission => "needs a permission",
        _ => "waiting",
    };
    format!("{} · {verb} {}", who(a), ago(a.updated))
}

fn short(s: &str, max: usize) -> String {
    // The question is at the end of a long message, so that is the part to show.
    let n = s.chars().count();
    if n <= max { s.into() } else { format!("…{}", s.chars().skip(n - max).collect::<String>()) }
}

/// What is happening to your answer, in one line.
pub fn status(a: &Ask, op: Option<&Op>) -> (&'static str, String) {
    match (a.state, op) {
        (State::Working, _) => ("good", "working on it".into()),
        (State::Answered, Some(o)) if o.state == OpState::Done => ("good", "has your answer".into()),
        (State::Answered, Some(o)) if o.message.is_empty() => ("", "saved, on its way".into()),
        (State::Answered, Some(o)) => ("", format!("saved. {}", o.message)),
        (State::Answered, None) => ("", "saved".into()),
        (State::Done, _) => ("", "done".into()),
        (State::Dismissed, _) => ("", "dismissed".into()),
        (State::Open, _) => ("", "waiting on you".into()),
    }
}

fn close_form(a: &Ask, to: &str, label: &str, class: &str) -> String {
    format!(r#"<form method="post" action="/ask/{}/{to}"><button class="{class}">{label}</button></form>"#, esc(&a.id))
}

pub fn list(asks: &[Ask], op: impl Fn(&str) -> Option<Op>) -> String {
    let open: Vec<_> = asks.iter().filter(|a| a.state == State::Open).collect();
    let away: Vec<_> = asks.iter().filter(|a| matches!(a.state, State::Answered | State::Working)).collect();
    let mut done: Vec<_> = asks.iter().filter(|a| a.state == State::Done && a.last_message.is_some()).collect();
    done.sort_by_key(|a| std::cmp::Reverse(a.updated));
    let title = match open.len() {
        0 => "Nothing is waiting on you.".to_string(),
        1 => "1 agent is waiting on you.".into(),
        n => format!("{n} agents are waiting on you."),
    };
    let mut b = format!("<h1>{title}</h1>");
    if asks.is_empty() {
        b.push_str(
            r#"<p class="mute">When an agent asks something, it shows up here. Try it: <code>asktap ask "Does this work?"</code></p>"#,
        );
    }
    for a in &open {
        let _ = write!(b, r#"<article class="card"><p class="meta">{}</p>"#, waiting(a));
        if let Some(p) = &a.problem {
            let _ = write!(b, r#"<p class="problem">Your last answer didn't arrive: {}</p>"#, esc(p));
        }
        let _ = write!(
            b,
            r#"<p class="text">{}</p><div class="row"><a class="button primary" href="/ask/{}">Answer</a>{}{}</div></article>"#,
            esc(&short(&a.text, 600)),
            esc(&a.id),
            close_form(a, "done", "Done", "button"),
            close_form(a, "dismiss", "Dismiss", "quiet")
        );
    }
    let mut section = |name: &str, items: &[&Ask]| {
        if items.is_empty() {
            return;
        }
        let _ = write!(b, "<section><h2>{name}</h2>");
        for a in items {
            let o = op(&a.id);
            let (class, s) = status(a, o.as_ref());
            let said = a
                .answer
                .as_deref()
                .map(|t| format!("You: {}", short(t, 90)))
                .unwrap_or_else(|| short(a.last_message.as_deref().unwrap_or(&a.text), 90));
            let _ = write!(
                b,
                r#"<a class="line" href="/ask/{}"><span>{}</span><small class="{class}">{} · {}</small></a>"#,
                esc(&a.id),
                esc(&said),
                who(a),
                esc(&s)
            );
        }
        b.push_str("</section>");
    };
    section("With your agents", &away);
    section("Done", &done[..done.len().min(10)]);
    page(&format!("{} waiting · AskTap", open.len()), Some(5), &b)
}

/// One question. The page never reloads while there is something to type.
pub fn ask(a: &Ask, op: Option<&Op>, new_op: &str, note: Option<&str>) -> String {
    let mut b = format!(r#"<p><a class="mute" href="/">← All questions</a></p><p class="meta">{}</p>"#, waiting(a));
    if !a.cwd.is_empty() {
        let _ = write!(b, r#"<p class="path">{}</p>"#, esc(&a.cwd));
    }
    if let Some(n) = note {
        let _ = write!(b, r#"<p class="problem" role="alert">{}</p>"#, esc(n));
    }
    let _ = write!(b, r#"<div class="text big">{}</div>"#, esc(&a.text));
    // A multiple-choice question lists its choices in the text already.
    if a.kind != Kind::Choice && !a.choices.is_empty() {
        let _ = write!(b, r#"<p class="mute">{} suggests: {}</p>"#, who(a), esc(&a.choices.join(" · ")));
    }
    if let Some(t) = &a.answer {
        let (class, s) = status(a, op);
        let _ = write!(b, r#"<p class="you">You: {}</p><p class="{class}">{} · {}</p>"#, esc(t), who(a), esc(&s));
    }
    if let Some(m) = &a.last_message {
        let _ = write!(b, r#"<div class="said">{}</div>"#, esc(m));
    }
    let moving = matches!(a.state, State::Answered | State::Working);
    if !moving {
        if let Some(p) = &a.problem {
            let _ = write!(b, r#"<p class="problem">Your last answer didn't arrive: {}</p>"#, esc(p));
        }
        if a.kind == Kind::Permission {
            b.push_str(r#"<p class="mute">AskTap can't approve a permission: only the terminal can. What you write here interrupts the agent and tells it something else.</p>"#);
        }
        let hint = if a.agent == Agent::External {
            "It goes back to the tool that asked."
        } else {
            "It arrives as your next message in the same session. The agent keeps its own permission rules."
        };
        if a.agent != Agent::External || a.state == State::Open {
            let _ = write!(
                b,
                r#"<form class="reply" method="post" action="/ask/{id}"><input type="hidden" name="op" value="{new_op}"><input type="hidden" name="rev" value="{rev}"><label for="t">Your answer</label><textarea id="t" name="text" rows="4" maxlength="20000" required></textarea><button class="button primary wide">Send to {from}</button><p class="mute small">{hint}</p></form>"#,
                id = esc(&a.id),
                rev = a.rev,
                from = esc(&a.from)
            );
        }
    }
    page(&format!("{} · AskTap", a.from), moving.then_some(2), &b)
}

pub fn message(title: &str, text: &str) -> String {
    page(title, None, &format!("<h1>{}</h1><p class=\"mute\">{}</p>", esc(title), esc(text)))
}

pub fn login(code: &str) -> String {
    page(
        "Open your desk · AskTap",
        None,
        &format!(
            r#"<h1>Open your desk in this browser?</h1><p class="mute">This link works once.</p><form method="post" action="/login"><input type="hidden" name="code" value="{}"><button class="button primary wide">Open my desk</button></form>"#,
            esc(code)
        ),
    )
}

/// The page `asktap` opens on a computer that isn't connected yet.
pub fn setup(plan: &crate::cli::Plan, computer: &str, base: &str, problem: Option<&str>) -> String {
    let mut b = format!("<h1>Connect this {}</h1>", esc(computer));
    b.push_str(r#"<p class="text big meta">Your agents' questions and permission requests will land on one page. Nothing changes until you press Connect.</p>"#);
    if let Some(e) = problem {
        let _ = write!(b, r#"<p class="text problem">That didn't work: {}</p>"#, esc(e));
    }
    let _ = write!(b, "<section><h2>Agents on this {}</h2>", esc(computer));
    for (kind, name, _) in &plan.found {
        let about = match kind {
            asktap_connector::install::Kind::Claude => "questions, permission prompts, finished runs",
            asktap_connector::install::Kind::Codex => "finished runs (experimental)",
        };
        let _ =
            write!(b, r#"<div class="line"><span><span class="ok">✓</span> {}</span><span class="meta">{}</span></div>"#, esc(name), about);
    }
    for name in &plan.missing {
        let _ = write!(b, r#"<div class="line meta">– {} not found, skipped</div>"#, esc(name));
    }
    if plan.found.is_empty() {
        b.push_str(r#"<p class="meta">No Claude Code or Codex here. Other agents can still ask through MCP or the webhook.</p>"#);
    }
    b.push_str("</section><section><h2>This will change</h2>");
    for (what, how) in &plan.changes {
        let class = if what.starts_with(['~', '/']) { "path" } else { "text" };
        let _ = write!(b, r#"<div class="line"><span class="{class}">{}</span><span class="meta">{}</span></div>"#, esc(what), esc(how));
    }
    let _ = write!(
        b,
        r#"</section><form method="post" action="{base}/connect"><button class="button primary wide">Connect this {c}</button></form><form method="post" action="{base}/cancel" class="row spread"><button class="quiet">Not now</button><span class="meta">Undo any time: <span class="path">asktap disconnect</span> puts every file back.</span></form>"#,
        c = esc(computer)
    );
    page("Connect AskTap", None, &b)
}

/// The setup page after "Not now", or when it is no longer needed.
pub fn setup_closed(text: &str) -> String {
    page("AskTap", None, &format!(r#"<h1>{}</h1><p class="meta">You can close this tab.</p>"#, esc(text)))
}
