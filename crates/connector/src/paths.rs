use std::env;
use std::path::PathBuf;

/// Every place AskTap reads or writes. All of it hangs off `$HOME`, unless the
/// agents' own variables (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`) say otherwise.
#[derive(Debug, Clone)]
pub struct Paths {
    pub home: PathBuf,
    pub root: PathBuf,
    pub claude_dir: PathBuf,
    pub codex_dir: PathBuf,
}

impl Paths {
    pub fn from_env() -> Result<Self, String> {
        let var = |k: &str| env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        let home = var("HOME").ok_or("HOME is not set")?;
        Ok(Self {
            root: var("ASKTAP_HOME").unwrap_or_else(|| home.join(".asktap")),
            claude_dir: var("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home.join(".claude")),
            codex_dir: var("CODEX_HOME").unwrap_or_else(|| home.join(".codex")),
            home,
        })
    }

    /// For the hooks. The agent may run with another `$HOME` than the desk, so the
    /// installed copy trusts the folder it was installed in, not the environment.
    pub fn for_hook() -> Result<Self, String> {
        let mut p = Self::from_env()?;
        if let Some(root) = env::current_exe().ok().as_deref().and_then(|exe| exe.parent()?.parent())
            && root.join("manifest.json").is_file()
        {
            p.root = root.to_path_buf();
        }
        Ok(p)
    }

    pub fn under(home: impl Into<PathBuf>) -> Self {
        let home = home.into();
        Self { root: home.join(".asktap"), claude_dir: home.join(".claude"), codex_dir: home.join(".codex"), home }
    }

    pub fn claude_settings(&self) -> PathBuf {
        self.claude_dir.join("settings.json")
    }
    pub fn codex_config(&self) -> PathBuf {
        self.codex_dir.join("config.toml")
    }
    /// The installed copy that hooks and the login item run.
    pub fn bin(&self) -> PathBuf {
        self.root.join("bin/asktap")
    }
    pub fn spool(&self) -> PathBuf {
        self.root.join("spool")
    }
    pub fn backup(&self) -> PathBuf {
        self.root.join("backup")
    }
    pub fn manifest(&self) -> PathBuf {
        self.root.join("manifest.json")
    }
    pub fn codex_previous(&self) -> PathBuf {
        self.root.join("codex-notify.json")
    }
    pub fn config(&self) -> PathBuf {
        self.root.join("config.json")
    }
    pub fn token(&self) -> PathBuf {
        self.root.join("token")
    }
    pub fn state(&self) -> PathBuf {
        self.root.join("state")
    }
    pub fn log(&self) -> PathBuf {
        self.root.join("asktap.log")
    }

    /// `~/x` instead of the full path, for messages.
    pub fn short(&self, p: &std::path::Path) -> String {
        match p.strip_prefix(&self.home) {
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => p.display().to_string(),
        }
    }
}
