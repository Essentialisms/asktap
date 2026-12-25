//! Keep the desk running: a login item on macOS, a user service on Linux,
//! or a plain background process where neither works.
use crate::{fsx, paths::Paths};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{Error, Result};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Installed {
    Launchd {
        label: String,
        plist: PathBuf,
    },
    Systemd {
        unit: String,
        file: PathBuf,
    },
    /// Runs until the next restart.
    Process,
}

/// One service per AskTap folder, so a second home (a test, another user folder) never
/// replaces the first one's.
fn label(p: &Paths) -> String {
    format!("asktap-{}", &fsx::sha256(p.root.as_os_str().as_encoded_bytes())[..8])
}

fn quiet(cmd: &mut Command) -> bool {
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

fn uid() -> String {
    Command::new("id").arg("-u").output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
}

pub fn describe(login_item: bool) -> &'static str {
    match (login_item, cfg!(target_os = "macos")) {
        (false, _) => "Runs the desk in the background until you restart",
        (true, true) => "Starts the desk at login (a LaunchAgent)",
        (true, false) => "Starts the desk at login (a systemd user service)",
    }
}

pub fn install(p: &Paths, login_item: bool) -> Result<Installed> {
    if login_item {
        let done = if cfg!(target_os = "macos") { launchd(p) } else { systemd(p) };
        if let Some(s) = done {
            return Ok(s);
        }
    }
    process(p)?;
    Ok(Installed::Process)
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn launchd(p: &Paths) -> Option<Installed> {
    let label = label(p);
    let dir = p.home.join("Library/LaunchAgents");
    fs::create_dir_all(&dir).ok()?;
    let plist = dir.join(format!("{label}.plist"));
    let env: String = [("HOME", &p.home), ("ASKTAP_HOME", &p.root)]
        .iter()
        .map(|(k, v)| format!("    <key>{k}</key><string>{}</string>\n", xml(&v.to_string_lossy())))
        .collect();
    let body = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{label}</string>
  <key>ProgramArguments</key><array><string>{}</string><string>run</string></array>
  <key>EnvironmentVariables</key><dict>
{env}  </dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>ThrottleInterval</key><integer>5</integer>
  <key>ProcessType</key><string>Background</string>
</dict>
</plist>
"#,
        xml(&p.bin().to_string_lossy())
    );
    fsx::write_atomic(&plist, body.as_bytes(), 0o644).ok()?;
    let domain = format!("gui/{}", uid());
    let _ = quiet(Command::new("launchctl").args(["bootout", &format!("{domain}/{label}")]));
    for _ in 0..10 {
        if quiet(Command::new("launchctl").args(["bootstrap", &domain]).arg(&plist)) {
            return Some(Installed::Launchd { label, plist });
        }
        std::thread::sleep(Duration::from_millis(300)); // a bootout can take a moment to finish
    }
    let _ = fs::remove_file(&plist);
    None
}

fn systemd(p: &Paths) -> Option<Installed> {
    if !quiet(Command::new("systemctl").args(["--user", "show-environment"])) {
        return None;
    }
    let unit = format!("{}.service", label(p));
    let dir = p.home.join(".config/systemd/user");
    fs::create_dir_all(&dir).ok()?;
    let file = dir.join(&unit);
    let q = |s: &std::path::Path| format!("\"{}\"", s.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%"));
    let body = format!(
        "[Unit]\nDescription=AskTap desk\n\n[Service]\nExecStart={} run\nEnvironment={}\nEnvironment={}\nRestart=always\nRestartSec=5\n\n[Install]\nWantedBy=default.target\n",
        q(&p.bin()),
        q(&PathBuf::from(format!("HOME={}", p.home.display()))),
        q(&PathBuf::from(format!("ASKTAP_HOME={}", p.root.display()))),
    );
    fsx::write_atomic(&file, body.as_bytes(), 0o644).ok()?;
    let ok = quiet(Command::new("systemctl").args(["--user", "daemon-reload"]))
        && quiet(Command::new("systemctl").args(["--user", "enable", "--now"]).arg(&file));
    if !ok {
        let _ = fs::remove_file(&file);
        return None;
    }
    Some(Installed::Systemd { unit, file })
}

fn process(p: &Paths) -> Result<()> {
    let log = OpenOptions::new().create(true).append(true).open(p.log())?;
    Command::new(p.bin())
        .arg("run")
        .env("HOME", &p.home)
        .env("ASKTAP_HOME", &p.root)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .process_group(0)
        .spawn()
        .map(|_| ())
}

pub fn uninstall(p: &Paths, s: &Installed) -> Result<()> {
    match s {
        Installed::Launchd { label, plist } => {
            let _ = quiet(Command::new("launchctl").args(["bootout", &format!("gui/{}/{label}", uid())]));
            remove(plist)?;
        }
        Installed::Systemd { unit, file } => {
            let _ = quiet(Command::new("systemctl").args(["--user", "disable", "--now", unit]));
            remove(file)?;
            let _ = quiet(Command::new("systemctl").args(["--user", "daemon-reload"]));
        }
        Installed::Process => {}
    }
    stop_process(p);
    Ok(())
}

fn remove(f: &PathBuf) -> Result<()> {
    match fs::remove_file(f) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(Error::other(format!("{}: {e}", f.display()))),
        _ => Ok(()),
    }
}

/// Stop a desk left over from any way of starting it. Checks the program behind the
/// process id first: the id may have been reused.
pub fn stop_process(p: &Paths) {
    let Ok(pid) = fs::read_to_string(p.root.join("pid")) else { return };
    let pid = pid.trim();
    let is_ours = || {
        Command::new("ps")
            .args(["-o", "command=", "-p", pid])
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == format!("{} run", p.bin().display()))
    };
    if pid.parse::<u32>().is_err() || !is_ours() {
        return;
    }
    let _ = quiet(Command::new("kill").arg(pid));
    for _ in 0..50 {
        if !is_ours() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
