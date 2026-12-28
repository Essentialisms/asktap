use crate::client::Client;
use crate::config::{self, Config};
use crate::{http, mcp, store::Store, worker};
use asktap_connector::install::{self, Kind, Manifest, Undone, which};
use asktap_connector::{fsx, hook, paths::Paths, service};
use serde_json::json;
use std::fs;
use std::io::{IsTerminal, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, UdpSocket};
use std::process::{Command, ExitCode};
use std::sync::Arc;
use std::time::Duration;

const HELP: &str = "\
AskTap: see and answer every AI agent that is waiting on you.

  asktap               Set it up in your browser, or open the desk if it is set up
  asktap connect       Find your agents, show what will change, ask once, connect
  asktap disconnect    Put every file back and remove AskTap
  asktap open          Open the desk in your browser
  asktap link          Print a one-time link for another device on your network
  asktap status        Is everything connected?
  asktap ask TEXT      Ask yourself something, to try it out
  asktap mcp           The ask_human tool, for agents that speak MCP

Options for connect:
  --yes                Don't ask, connect
  --no-login-item      Don't start at login; run until the next restart
  --listen ADDRESS     Also reachable from your network, e.g. 0.0.0.0 (default 127.0.0.1)
  --host NAME          A host name the desk may be opened with. Repeat for more
  --port NUMBER        Default 4747
";

type Done = Result<(), String>;

pub fn main() -> ExitCode {
    main_with(&std::env::args().skip(1).collect::<Vec<_>>())
}

/// The same, for a program that adds its own words to the command line.
pub fn main_with(args: &[String]) -> ExitCode {
    let (cmd, rest) = args.split_first().map_or(("", &[][..]), |(c, r)| (c.as_str(), r));
    if cmd == "hook" {
        hook::run(rest.first().map_or("", String::as_str), rest.get(1..).unwrap_or_default());
        return ExitCode::SUCCESS;
    }
    let done = Paths::from_env().and_then(|p| match cmd {
        "" => start(&p, &[]),
        o if o.starts_with("--") && !matches!(o, "--help" | "--version") => start(&p, args),
        "connect" => connect(&p, rest),
        "disconnect" => disconnect(&p),
        "open" => open(&p),
        "link" => link(&p),
        "status" => status(&p),
        "run" => run(&p),
        "ask" => ask(&p, &rest.join(" ")),
        "mcp" => Client::new(&p).map(|c| mcp::serve(&c)),
        "version" | "--version" | "-V" => {
            println!("asktap {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "help" | "--help" | "-h" => {
            print!("{HELP}");
            Ok(())
        }
        other => Err(format!("no such command: {other}. Try `asktap help`")),
    });
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("asktap: {e}");
            ExitCode::FAILURE
        }
    }
}

struct Style {
    on: bool,
}

impl Style {
    fn new() -> Self {
        Self { on: std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none() }
    }
    fn paint(&self, code: &str, s: &str) -> String {
        if self.on { format!("\x1b[{code}m{s}\x1b[0m") } else { s.into() }
    }
    fn dim(&self, s: &str) -> String {
        self.paint("2", s)
    }
    fn good(&self, s: &str) -> String {
        self.paint("32", s)
    }
    fn bold(&self, s: &str) -> String {
        self.paint("1", s)
    }
}

#[derive(Debug, Default)]
struct Options {
    yes: bool,
    no_login_item: bool,
    listen: Option<IpAddr>,
    hosts: Vec<String>,
    port: Option<u16>,
}

fn options(args: &[String]) -> Result<Options, String> {
    let mut o = Options::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--yes" | "-y" => o.yes = true,
            "--no-login-item" => o.no_login_item = true,
            "--listen" => o.listen = Some(value()?.parse().map_err(|_| "--listen needs an IP address")?),
            "--host" => o.hosts.push(value()?.clone()),
            "--port" => o.port = Some(value()?.parse().map_err(|_| "--port needs a number")?),
            _ => return Err(format!("unknown option: {a}")),
        }
    }
    Ok(o)
}

/// "2.1.0" from whatever `--version` prints.
fn version(bin: &std::path::Path) -> String {
    let out = Command::new(bin).arg("--version").output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    out.split_whitespace().find(|w| w.starts_with(|c: char| c.is_ascii_digit())).unwrap_or("").to_string()
}

fn computer() -> &'static str {
    if cfg!(target_os = "macos") { "Mac" } else { "computer" }
}

const PORT_WAIT: Duration = Duration::from_secs(20);

/// `ours`: the desk that was just stopped had it. The system can take a moment to let go.
fn free_port(wanted: Option<u16>, ours: Option<u16>) -> Result<u16, String> {
    let free = |p: u16| TcpListener::bind((Ipv4Addr::LOCALHOST, p)).is_ok();
    let start = std::time::Instant::now();
    while let Some(p) = wanted.filter(|p| ours == Some(*p) && !free(*p)) {
        if start.elapsed() > PORT_WAIT {
            return Err(format!("port {p} is still in use, {} seconds after the old desk stopped", PORT_WAIT.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    match wanted {
        Some(p) if free(p) => Ok(p),
        Some(p) => Err(format!("port {p} is in use")),
        None => (config::PORT..config::PORT + 20).find(|p| free(*p)).ok_or("no free port near 4747. Pick one with --port".into()),
    }
}

/// What `connect` would do on this computer, before it does anything.
pub struct Plan {
    pub found: Vec<(Kind, String, &'static str)>,
    pub missing: Vec<&'static str>,
    /// (what changes, how): the files first, then the background service.
    pub changes: Vec<(String, String)>,
    path: String,
}

pub fn plan(p: &Paths, login_item: bool) -> Result<Plan, String> {
    let path = std::env::var("PATH").unwrap_or_default();
    let (mut found, mut missing, mut changes) = (vec![], vec![], vec![]);
    for (kind, name, bin, about) in
        [(Kind::Claude, "Claude Code", "claude", "5 hooks"), (Kind::Codex, "Codex", "codex", "notify, experimental")]
    {
        match which(bin, &path) {
            Some(b) => {
                install::check(p, kind)?;
                found.push((kind, format!("{name} {}", version(&b)), about));
            }
            None => missing.push(name),
        }
    }
    for (k, ..) in &found {
        changes.push(match k {
            Kind::Claude => (p.short(&p.claude_settings()), "adds 5 hooks: questions, permission prompts, finished runs".into()),
            Kind::Codex => (p.short(&p.codex_config()), "sets notify; a command you had there keeps running".into()),
        });
    }
    changes.push((p.short(&p.root), "the asktap program, its data, and backups of the files above".into()));
    changes.push(("In the background".into(), service::describe(login_item).into()));
    Ok(Plan { found, missing, changes, path })
}

fn connect(p: &Paths, args: &[String]) -> Done {
    let o = options(args)?;
    let s = Style::new();
    println!("{}", s.dim(&format!("Looking for agents on this {}…", computer())));
    let plan = plan(p, !o.no_login_item)?;
    for (_, name, about) in &plan.found {
        println!("  {} {:<20}{}", s.good("✓"), name, s.dim(about));
    }
    for name in &plan.missing {
        println!("  {}", s.dim(&format!("– {name:<20}not found, skipped")));
    }
    println!();
    if plan.found.is_empty() {
        println!("No Claude Code or Codex on this {}. Other agents can still ask through MCP or the webhook.\n", computer());
    } else {
        println!("This will change:");
    }
    let n = plan.changes.len();
    for (i, (what, how)) in plan.changes.iter().enumerate() {
        println!("  {:<28}{}{}", what, s.dim(how), if i + 1 == n { "\n" } else { "" });
    }
    if !o.yes && !confirm(&s, &format!("Connect this {}?", computer()))? {
        // Not a success: whatever was to follow must not happen either.
        return Err("nothing was changed".into());
    }
    apply(p, &o, &plan)?;
    println!("{}", s.good("✓ Connected."));
    println!("  {} they show up after you send them a message", s.dim("Agents already open:"));
    println!("  {} asktap open", s.dim("See your desk:"));
    println!("  {} asktap ask \"Does this work?\" (in another terminal; it waits for your answer)", s.dim("Try it:"));
    println!("  {} asktap disconnect", s.dim("Undo any time:"));
    Ok(())
}

/// Make the changes the plan lists, start the desk and wait until it answers.
/// If that fails, the desk that ran before runs again: a failed update must not switch it off.
fn apply(p: &Paths, o: &Options, plan: &Plan) -> Done {
    let old = Manifest::load(p).service;
    let had = Config::load(p);
    // Another port than now: look before anything is stopped.
    if let Some(port) = o.port.filter(|n| old.is_none() || had.as_ref().is_none_or(|c| c.port != *n)) {
        free_port(Some(port), None)?;
    }
    let done = change(p, o, plan);
    if let (Err(e), Some(old)) = (&done, old) {
        if Client::new(p).and_then(|c| c.get("/api/asks")).is_ok() {
            return done;
        }
        if let Some(c) = had {
            let _ = c.save(p);
        }
        let login_item = !matches!(old, service::Installed::Process);
        let back = service::install(p, login_item).and_then(|s| {
            let mut m = Manifest::load(p);
            m.service = Some(s);
            m.save(p)
        });
        let back = back.map_err(|e| e.to_string()).and_then(|()| answers(p));
        return Err(match back {
            Ok(()) => format!("{e}. The desk was started again"),
            Err(b) => format!("{e}. The desk could not be started again either: {b}"),
        });
    }
    done
}

fn change(p: &Paths, o: &Options, plan: &Plan) -> Done {
    let mut m = Manifest::load(p);
    let fail = |what: &str| {
        let what = what.to_string();
        move |e: std::io::Error| format!("{what}: {e}. Run `asktap disconnect` to undo what was done")
    };
    fsx::private_dir(&p.root).map_err(fail("could not make the AskTap folder"))?;
    let had = Config::load(p);
    let old = m.service.take();
    if let Some(old) = &old {
        service::uninstall(p, old).map_err(fail("could not stop the old desk"))?;
    }
    let had_port = had.as_ref().map(|c| c.port);
    let port = free_port(o.port.or(had_port), had_port.filter(|_| old.is_some()))?;
    let config = Config {
        port,
        listen: o.listen.map(|i| i.to_string()).or(had.as_ref().map(|c| c.listen.clone())).unwrap_or("127.0.0.1".into()),
        hosts: if o.hosts.is_empty() { had.map(|c| c.hosts).unwrap_or_default() } else { o.hosts.clone() },
        grace_seconds: std::env::var("ASKTAP_GRACE").ok().and_then(|v| v.parse().ok()).unwrap_or(10),
        settle_seconds: std::env::var("ASKTAP_SETTLE").ok().and_then(|v| v.parse().ok()).unwrap_or_else(config::settle),
        path: plan.path.clone(),
    };
    config.save(p).map_err(fail("could not save the settings"))?;
    config::token(p).map_err(fail("could not save the key"))?;
    let me = std::env::current_exe().and_then(fs::read).map_err(fail("could not read the asktap program"))?;
    fsx::private_dir(p.bin().parent().expect("in a folder")).map_err(fail("could not make the program folder"))?;
    fsx::write_atomic(&p.bin(), &me, 0o755).map_err(fail("could not copy the asktap program"))?;
    for (k, ..) in &plan.found {
        install::install(p, &mut m, *k).map_err(fail("could not change the agent's settings"))?;
    }
    m.service = Some(service::install(p, !o.no_login_item).map_err(fail("could not start the desk"))?);
    m.save(p).map_err(fail("could not save the record of changes"))?;
    answers(p).map_err(|e| format!("connected, but {e}. Details are in {}", p.short(&p.log())))
}

/// Wait until the desk that was just started answers.
fn answers(p: &Paths) -> Done {
    let client = Client::new(p)?;
    let start = std::time::Instant::now();
    while let Err(e) = client.get("/api/asks") {
        if start.elapsed() > Duration::from_secs(15) {
            return Err(e);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// `asktap` with nothing after it, for example from a double-click: open the desk if this
/// computer is connected, otherwise a page in the browser that sets it up.
fn start(p: &Paths, args: &[String]) -> Done {
    let o = options(args)?;
    if Manifest::load(p).service.is_some() {
        return open(p);
    }
    let plan = plan(p, !o.no_login_item)?;
    crate::setup::serve(plan, computer(), |plan| {
        apply(p, &o, plan)?;
        let port = Config::load(p).ok_or("the settings went missing")?.port;
        Ok(format!("http://127.0.0.1:{port}{}", login_path(p)?))
    })
}

/// Open a URL in the browser. False when there is no browser to open it in.
pub fn browse(url: &str) -> bool {
    let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    Command::new(opener).arg(url).status().is_ok_and(|s| s.success())
}

fn confirm(s: &Style, question: &str) -> Result<bool, String> {
    if !std::io::stdin().is_terminal() {
        return Err("nobody is here to say yes. Run it in a terminal, or add --yes".into());
    }
    print!("{} {} ", s.bold(question), s.dim("[Y/n]"));
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
    Ok(matches!(line.trim().to_lowercase().as_str(), "" | "y" | "yes"))
}

fn disconnect(p: &Paths) -> Done {
    let m = Manifest::load(p);
    if m.files.is_empty() && m.service.is_none() {
        println!("AskTap isn't connected here.");
        return Ok(());
    }
    let mut trouble = false;
    // Agents first: once the hooks are gone, nothing calls AskTap any more.
    for t in &m.files {
        let f = p.short(&t.path);
        match install::uninstall(p, t) {
            Ok(Undone::Restored) => println!("✓ {f}: exactly as it was"),
            Ok(Undone::Removed) => println!("✓ {f}: removed, it wasn't there before"),
            Ok(Undone::Cleaned) => println!("✓ {f}: AskTap's part removed, your later changes kept"),
            Ok(Undone::Untouched) => println!("✓ {f}: nothing of AskTap's was left in it"),
            Err(e) => {
                trouble = true;
                println!("✗ {f}: {e}");
            }
        }
    }
    if let Some(s) = &m.service {
        service::uninstall(p, s).map_err(|e| e.to_string())?;
        println!("✓ The desk is stopped");
    }
    if trouble {
        return Err(format!("some files need you. The originals are in {}", p.short(&p.backup())));
    }
    fs::remove_dir_all(&p.root).map_err(|e| format!("{}: {e}", p.short(&p.root)))?;
    println!("✓ {} removed", p.short(&p.root));
    Ok(())
}

fn login_path(p: &Paths) -> Result<String, String> {
    let v = Client::new(p)?.post("/api/link", &json!({}))?;
    v["path"].as_str().map(String::from).ok_or("the desk sent no link".into())
}

fn open(p: &Paths) -> Done {
    let port = Config::load(p).ok_or("not set up yet. Run `asktap connect` first")?.port;
    let url = format!("http://127.0.0.1:{port}{}", login_path(p)?);
    if !browse(&url) {
        println!("Open this in your browser. It works once, for 10 minutes:\n{url}");
    }
    Ok(())
}

fn link(p: &Paths) -> Done {
    let c = Config::load(p).ok_or("not set up yet. Run `asktap connect` first")?;
    let ip: IpAddr = c.listen.parse().map_err(|_| "the listen address is not valid")?;
    if ip.is_loopback() {
        return Err("the desk only answers on this machine. To reach it from your phone, run `asktap connect --listen 0.0.0.0`. Only do that on a network you trust, or a private one such as Tailscale: the connection isn't encrypted".into());
    }
    let name = match c.hosts.first() {
        Some(h) => h.clone(),
        // No packet is sent: this only asks which address the machine would use.
        None if ip.is_unspecified() => UdpSocket::bind("0.0.0.0:0")
            .and_then(|s| s.connect("192.0.2.1:9").and_then(|()| s.local_addr()))
            .map_err(|e| format!("no network address found: {e}"))?
            .ip()
            .to_string(),
        None => ip.to_string(),
    };
    println!("Open this on the other device. It works once, for 10 minutes:\nhttp://{name}:{}{}", c.port, login_path(p)?);
    Ok(())
}

fn status(p: &Paths) -> Done {
    let m = Manifest::load(p);
    if m.service.is_none() {
        println!("Not connected. Run `asktap connect`.");
        return Ok(());
    }
    for t in &m.files {
        let there = fs::read_to_string(&t.path).is_ok_and(|s| s.contains(&*p.bin().to_string_lossy()));
        println!("{} {}", if there { "✓ connected  " } else { "✗ hooks gone " }, p.short(&t.path));
    }
    let v = Client::new(p)?.get("/api/asks")?;
    let open = v["asks"].as_array().map_or(0, |a| a.iter().filter(|x| x["state"] == "open").count());
    println!("✓ desk running  {open} waiting on you");
    Ok(())
}

fn ask(p: &Paths, text: &str) -> Done {
    let c = Client::new(p)?;
    let new = c.post("/api/asks", &json!({ "text": text, "from": "Terminal" }))?;
    let id = new["id"].as_str().unwrap_or_default();
    println!("It's on your desk (`asktap open`). Waiting for your answer…");
    loop {
        let a = c.get(&format!("/api/asks/{id}?wait=50"))?;
        if a["state"] != "open" {
            println!("{}", a["answer"].as_str().map_or("Closed without an answer.".into(), |t| format!("You answered: {t}")));
            return Ok(());
        }
    }
}

/// The desk itself. The login item runs this.
fn run(p: &Paths) -> Done {
    let config = Config::load(p).ok_or("not set up yet. Run `asktap connect` first")?;
    let ip: IpAddr = config.listen.parse().map_err(|_| "the listen address is not valid")?;
    // The port doubles as a lock: a second desk stops here, before it touches the data.
    let bind = |ip| TcpListener::bind(SocketAddr::new(ip, config.port)).map_err(|e| format!("port {}: {e}", config.port));
    let mut listeners = vec![bind(ip)?];
    if !ip.is_loopback() && !ip.is_unspecified() {
        listeners.push(bind(Ipv4Addr::LOCALHOST.into())?); // this machine's own tools use it
    }
    fs::write(p.root.join("pid"), std::process::id().to_string()).map_err(|e| e.to_string())?;
    let store = Arc::new(Store::open(p.state(), config.grace_seconds * 1000, config.settle_seconds * 1000).map_err(|e| e.to_string())?);
    let desk = http::Desk::new(store.clone(), config.clone(), config::token(p).map_err(|e| e.to_string())?, p.state());
    worker::start(p.clone(), config, store);
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().map_err(|e| e.to_string())?;
    rt.block_on(async move {
        let app = http::router(desk);
        let mut set = tokio::task::JoinSet::new();
        for l in listeners {
            l.set_nonblocking(true).map_err(|e| e.to_string())?;
            let l = tokio::net::TcpListener::from_std(l).map_err(|e| e.to_string())?;
            let app = app.clone();
            set.spawn(async move { axum::serve(l, app).await });
        }
        match set.join_next().await {
            Some(Ok(Err(e))) => Err(e.to_string()),
            _ => Err("the desk stopped".into()),
        }
    })
}
