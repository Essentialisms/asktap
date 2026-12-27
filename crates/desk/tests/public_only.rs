//! This repository must stand on its own: no private code, no private words, no personal data.
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn files() -> Vec<PathBuf> {
    let out = Command::new("git").args(["ls-files", "-co", "--exclude-standard"]).current_dir(root()).output().unwrap();
    let list: Vec<PathBuf> = String::from_utf8(out.stdout).unwrap().lines().map(|f| root().join(f)).filter(|f| f.is_file()).collect();
    assert!(list.len() > 20, "git listed no files");
    list
}

fn hash(s: &str) -> String {
    Sha256::digest(format!("asktap:{s}")).iter().map(|b| format!("{b:02x}")).collect()
}

/// Where this repository lives, from Cargo.toml: "owner/name".
fn address() -> String {
    let c = fs::read_to_string(root().join("Cargo.toml")).unwrap();
    let a = c.lines().find_map(|l| l.strip_prefix("repository = \"https://github.com/")?.strip_suffix('"')).unwrap().to_lowercase();
    assert!(a.split('/').count() == 2 && a.ends_with("/asktap"), "{a}");
    a
}

/// The list holds hashes, so it doesn't name what it guards against.
#[test]
fn no_private_words() {
    let list = fs::read_to_string(root().join("scripts/private-words.sha256")).unwrap();
    let banned: HashSet<&str> = list.lines().filter(|l| !l.is_empty()).collect();
    assert!(banned.len() > 10);
    let home = address();
    let mut found = vec![];
    for f in files() {
        if f.ends_with("LICENSE") || f.ends_with("Cargo.lock") {
            continue;
        }
        // The repository's own public address, and only that, may hold words from the list.
        let text = String::from_utf8_lossy(&fs::read(&f).unwrap()).to_lowercase().replace(&home, "asktap");
        let words: Vec<&str> = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
        for (i, w) in words.iter().enumerate() {
            let pair = words.get(i + 1).map(|n| format!("{w} {n}")).unwrap_or_default();
            if banned.contains(hash(w).as_str()) || banned.contains(hash(&pair).as_str()) {
                found.push(format!("{}: {w}", f.display()));
            }
        }
    }
    assert!(found.is_empty(), "private words:\n{}", found.join("\n"));
}

#[test]
fn no_personal_data() {
    let mut found = vec![];
    for f in files() {
        if f.ends_with("LICENSE") || f.ends_with("Cargo.lock") || f.ends_with("private-words.sha256") || f.ends_with("public_only.rs") {
            continue;
        }
        let bytes = fs::read(&f).unwrap();
        let media = ["png", "gif", "jpg", "mp4"].iter().any(|e| f.extension().is_some_and(|x| x == *e));
        // In images and video only readable text can carry personal data (metadata, paths),
        // so scan the runs of 8+ printable ASCII characters, as `strings` would.
        let text = if media {
            bytes
                .split(|b| !(0x20..0x7f).contains(b))
                .filter(|r| r.len() >= 8)
                .map(|r| String::from_utf8_lossy(r))
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            String::from_utf8_lossy(&bytes).into_owned()
        };
        for w in text.split(|c: char| c.is_whitespace() || "\"'`<>()[]{},;=".contains(c)) {
            let email = if media {
                strict_email(w)
            } else {
                w.split_once('@').is_some_and(|(a, b)| !a.is_empty() && b.contains('.') && !a.contains('/') && !a.contains('$'))
            };
            let home = w.contains("/Users/") || w.contains("claude.ai/");
            let private_ip =
                w.split(|c: char| !c.is_ascii_digit() && c != '.').filter_map(|x| x.parse::<std::net::Ipv4Addr>().ok()).any(|ip| {
                    let [a, b, ..] = ip.octets();
                    (a == 100 && (64..128).contains(&b)) || a == 10 || (a == 192 && b == 168)
                });
            let id = w.split(|c: char| !c.is_ascii_hexdigit()).any(|h| h.len() == 32);
            if email || home || private_ip || id {
                found.push(format!("{}: {w}", f.display()));
            }
        }
    }
    assert!(found.is_empty(), "personal data:\n{}", found.join("\n"));
}

/// name@domain.tld with plain address characters, for text pulled out of binary files,
/// where the loose check above matches random bytes.
fn strict_email(w: &str) -> bool {
    let Some((a, b)) = w.rsplit_once('@') else { return false };
    let a = a.rsplit(|c: char| !(c.is_ascii_alphanumeric() || "._%+-".contains(c))).next().unwrap_or("");
    let b = b.split(|c: char| !(c.is_ascii_alphanumeric() || ".-".contains(c))).next().unwrap_or("");
    let parts: Vec<&str> = b.split('.').collect();
    a.len() >= 2
        && parts.len() >= 2
        && parts.iter().all(|x| !x.is_empty())
        && parts.last().is_some_and(|t| t.len() >= 2 && t.chars().all(|c| c.is_ascii_alphabetic()))
}

/// Every dependency is in this workspace or on crates.io.
#[test]
fn no_private_dependencies() {
    for f in files().iter().filter(|f| f.ends_with("Cargo.toml")) {
        let t: toml_edit::DocumentMut = fs::read_to_string(f).unwrap().parse().unwrap();
        let s = t.to_string();
        assert!(!s.contains("git ="), "{} has a git dependency", f.display());
        for p in s.lines().filter_map(|l| l.split("path = \"").nth(1)).map(|p| p.split('"').next().unwrap()) {
            assert!(!p.contains("..") && !p.starts_with('/'), "{}: path {p} leaves the repository", f.display());
        }
    }
    let lock = fs::read_to_string(root().join("Cargo.lock")).unwrap();
    for l in lock.lines().filter(|l| l.starts_with("source = ")) {
        assert!(l.contains("registry+https://github.com/rust-lang/crates.io-index"), "{l}");
    }
}
