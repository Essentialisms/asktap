//! A tiny HTTP client for the desk on this machine. Only ever talks to 127.0.0.1.
use crate::config::{self, Config};
use asktap_connector::paths::Paths;
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

pub struct Client {
    port: u16,
    token: String,
}

impl Client {
    pub fn new(p: &Paths) -> Result<Self, String> {
        let c = Config::load(p).ok_or("not set up yet. Run `asktap connect` first")?;
        Ok(Self { port: c.port, token: config::token(p).map_err(|e| e.to_string())? })
    }

    pub fn get(&self, path: &str) -> Result<Value, String> {
        self.send("GET", path, "")
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Value, String> {
        self.send("POST", path, &body.to_string())
    }

    fn send(&self, method: &str, path: &str, body: &str) -> Result<Value, String> {
        let down = |e: std::io::Error| format!("the desk isn't answering ({e}). Run `asktap status`");
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).map_err(down)?;
        s.set_read_timeout(Some(Duration::from_secs(70))).map_err(down)?;
        write!(
            s,
            "{method} {path} HTTP/1.0\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            self.port,
            self.token,
            body.len()
        )
        .map_err(down)?;
        // HTTP/1.0: the answer ends when the desk closes the connection.
        let mut raw = String::new();
        s.read_to_string(&mut raw).map_err(down)?;
        let (head, body) = raw.split_once("\r\n\r\n").ok_or("the desk sent something odd")?;
        let ok = head.split(' ').nth(1).is_some_and(|c| c.starts_with('2'));
        let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
        if ok { Ok(v) } else { Err(v["error"].as_str().unwrap_or("the desk refused").to_string()) }
    }
}
