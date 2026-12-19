use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    pub lead: String,
    pub budget: i64,
    pub port: u16,
    pub run_timeout_min: u64,
    pub max_parallel: usize,
    /// "workspace" | "workspace+shell" ("full" requires `crew up --yolo`)
    pub permission: String,
    pub shell_allow: Vec<String>,
    /// MCP servers, besides the bridge, that agents may use without approval. Names must match the
    /// servers configured in each agent's own settings (e.g. `~/.claude.json`, `~/.codex/config.toml`).
    pub mcp_servers: Vec<String>,
    /// Claude: also load user settings, so user plugins with their skills and MCP servers are available.
    /// Off by default because user hooks and permission rules can conflict with crewup's allowlist.
    pub user_settings: bool,
    /// Run logs in `.crewup/runs/` older than this many days are deleted when crew starts; 0 keeps them forever.
    pub log_keep_days: u64,
}
impl Config {
    /// Server names end up in CLI flags and permission rules, so keep them to a safe alphabet.
    fn validate(&self) -> Result<()> {
        for s in &self.mcp_servers {
            if s.is_empty()
                || s == "crewup"
                || !s
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                anyhow::bail!(
                    "invalid mcp_servers entry '{s}': use the server's name (letters, digits, '-', '_'), not 'crewup'"
                );
            }
        }
        Ok(())
    }
}
impl Default for Config {
    fn default() -> Self {
        Self {
            lead: "claude".into(),
            budget: 30,
            port: 7788,
            run_timeout_min: 15,
            max_parallel: 3,
            permission: "workspace".into(),
            shell_allow: vec!["git".into(), "cargo".into()],
            mcp_servers: Vec::new(),
            user_settings: false,
            log_keep_days: 14,
        }
    }
}

pub struct Project {
    pub root: PathBuf,
    pub cfg: Config,
}

impl Project {
    pub fn dir(&self) -> PathBuf {
        self.root.join(".crewup")
    }
    pub fn db(&self) -> PathBuf {
        self.dir().join("crewup.db")
    }
    pub fn token_path(&self) -> PathBuf {
        self.dir().join("token")
    }
    pub fn token(&self) -> Result<String> {
        Ok(std::fs::read_to_string(self.token_path())
            .context("missing token. Run `crew init` first")?
            .trim()
            .to_string())
    }
    pub fn mcp_url(&self, agent: &str) -> Result<String> {
        Ok(format!(
            "http://127.0.0.1:{}/mcp/{}/{agent}",
            self.cfg.port,
            self.token()?
        ))
    }
    pub fn load(root: &Path) -> Result<Self> {
        let f = root.join("crewup.toml");
        let cfg: Config = match std::fs::read_to_string(&f) {
            Ok(s) => {
                toml::from_str(&s).with_context(|| format!("could not read {}", f.display()))?
            }
            Err(_) => Config::default(),
        };
        cfg.validate()
            .with_context(|| format!("invalid {}", f.display()))?;
        Ok(Self {
            root: root.to_path_buf(),
            cfg,
        })
    }
    /// Search the working directory and its parents for `crewup.toml` or `.crewup`.
    pub fn find() -> Result<Self> {
        let mut d = std::env::current_dir()?;
        loop {
            if d.join("crewup.toml").exists() || d.join(".crewup").exists() {
                return Self::load(&d);
            }
            if !d.pop() {
                anyhow::bail!("crewup project not found. Run `crew init`");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(servers: &[&str]) -> Config {
        Config {
            mcp_servers: servers.iter().map(|s| s.to_string()).collect(),
            ..Config::default()
        }
    }

    #[test]
    fn mcp_server_names_are_validated() {
        assert!(with(&[]).validate().is_ok());
        assert!(
            with(&["github", "context7", "my_server-2"])
                .validate()
                .is_ok()
        );
        for bad in ["", "crewup", "a.b", "x\"y", "a b", "mcp__x/*"] {
            assert!(with(&[bad]).validate().is_err(), "{bad:?} must be rejected");
        }
    }

    #[test]
    fn old_config_files_still_load() {
        let c: Config = toml::from_str("lead = \"codex\"\nshell_allow = [\"git\"]").unwrap();
        assert!(c.mcp_servers.is_empty() && !c.user_settings);
    }
}
