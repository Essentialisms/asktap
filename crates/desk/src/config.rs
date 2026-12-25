use asktap_connector::{fsx, paths::Paths};
use serde::{Deserialize, Serialize};
use std::io::Result;

pub const PORT: u16 = 4747;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub port: u16,
    /// 127.0.0.1 keeps the desk on this machine.
    pub listen: String,
    /// Extra host names the desk answers to, such as a private-network name.
    #[serde(default)]
    pub hosts: Vec<String>,
    /// Questions show after this long, so ones you answer at the keyboard don't.
    pub grace_seconds: u64,
    /// How long a send that was cut off by a crash may still arrive.
    #[serde(default = "settle")]
    pub settle_seconds: u64,
    /// PATH of the shell that ran `asktap connect`.
    pub path: String,
}

/// `claude` gets 60 seconds to resume a session. This is that and some more.
pub fn settle() -> u64 {
    90
}

impl Config {
    pub fn load(p: &Paths) -> Option<Self> {
        fsx::read_json(&p.config())
    }
    pub fn save(&self, p: &Paths) -> Result<()> {
        fsx::write_json(&p.config(), self)
    }
}

pub fn random_hex(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    getrandom::fill(&mut b).expect("the system has no random numbers");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The desk's key, made once and readable only by you.
pub fn token(p: &Paths) -> Result<String> {
    if let Ok(t) = std::fs::read_to_string(p.token()) {
        return Ok(t.trim().into());
    }
    let t = random_hex(24);
    fsx::write_atomic(&p.token(), t.as_bytes(), 0o600)?;
    Ok(t)
}
