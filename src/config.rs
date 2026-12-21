use crate::store::AGENTS;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// An `mcp_servers` entry: a server name other than the bridge, in an alphabet that is safe in CLI
/// flags and permission rules.
pub fn valid_server_name(s: &str) -> bool {
    !s.is_empty()
        && s != "crewup"
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    pub lead: String,
    pub budget: i64,
    /// Optional cost cap per topic in USD. Only Claude reports prices, so other agents' runs count as free.
    pub budget_usd: Option<f64>,
    /// Optional token cap per topic, counting input, output and cache reads of every agent.
    pub budget_tokens: Option<i64>,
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
    /// Agents taking part in this project, a subset of claude, codex and agy.
    pub agents: Vec<String>,
    /// Model per agent, e.g. `agy = "gemini-4-neon-medium"`; an agent without an entry uses its CLI's default.
    /// Kept last: TOML needs tables after plain values.
    pub models: BTreeMap<String, String>,
}
impl Config {
    /// The enabled agents in canonical order, as the static names the rest of crewup uses.
    pub fn crew(&self) -> Vec<&'static str> {
        AGENTS
            .into_iter()
            .filter(|a| self.agents.iter().any(|x| x == a))
            .collect()
    }
    fn validate(&self) -> Result<()> {
        // `x > 0.0` is false for NaN too, so NaN is rejected.
        let usd_ok = self.budget_usd.is_none_or(|x| x > 0.0);
        if !usd_ok || self.budget_tokens.is_some_and(|x| x <= 0) {
            anyhow::bail!(
                "budget_usd and budget_tokens must be positive; leave them out for no cap"
            );
        }
        for a in self.agents.iter().chain(self.models.keys()) {
            if !AGENTS.contains(&a.as_str()) {
                anyhow::bail!("unknown agent '{a}' (known agents: {})", AGENTS.join(", "));
            }
        }
        if !self.crew().contains(&self.lead.as_str()) {
            anyhow::bail!(
                "lead '{}' is not one of the enabled agents ({})",
                self.lead,
                self.crew().join(", ")
            );
        }
        // Model names end up in CLI flags and config overrides.
        if let Some((a, m)) = self.models.iter().find(|(_, m)| {
            m.is_empty()
                || !m
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.:/".contains(c))
        }) {
            anyhow::bail!("invalid model for {a}: '{m}'");
        }
        // Server names end up in CLI flags and permission rules, so keep them to a safe alphabet.
        for s in &self.mcp_servers {
            if !valid_server_name(s) {
                anyhow::bail!(
                    "invalid mcp_servers entry '{s}': use the server's name (letters, digits, '-', '_'), not 'crewup'"
                );
            }
        }
        Ok(())
    }
}
impl Config {
    /// The level the crew runs at. A `shell_allow` list the user wrote implies `workspace+shell`;
    /// under plain `workspace` it would otherwise be ignored and every command would ask for approval.
    pub fn permissions(&self) -> Result<crate::providers::Permissions, String> {
        use crate::providers::Permissions::*;
        match self.permission.as_str() {
            "workspace" if self.shell_allow != Config::default().shell_allow => Ok(WorkspaceShell),
            "workspace" => Ok(Workspace),
            "workspace+shell" => Ok(WorkspaceShell),
            o => Err(o.to_string()),
        }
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
            budget_usd: None,
            budget_tokens: None,
            agents: AGENTS.iter().map(|a| a.to_string()).collect(),
            models: BTreeMap::new(),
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
        assert_eq!(c.crew(), AGENTS);
        assert!(c.validate().is_ok());
    }

    #[test]
    fn agents_and_models_are_validated() {
        let c: Config = toml::from_str(
            "agents = [\"agy\", \"claude\"]\n[models]\nagy = \"gemini-4-neon-medium\"\nclaude = \"opus\"",
        )
        .unwrap();
        assert!(c.validate().is_ok());
        assert_eq!(c.crew(), ["claude", "agy"], "canonical order");
        let bad = |s: &str| toml::from_str::<Config>(s).unwrap().validate().is_err();
        assert!(bad("agents = [\"claude\", \"gpt\"]"));
        assert!(bad("agents = [\"codex\"]"), "the lead must be enabled");
        assert!(bad("[models]\ngpt = \"x\""));
        assert!(bad("[models]\nagy = \"x y\""));
        assert!(bad("budget_usd = 0.0"));
        assert!(bad("budget_tokens = -5"));
        let c: Config = toml::from_str("budget_usd = 2.5\nbudget_tokens = 1000000").unwrap();
        assert!(c.validate().is_ok());
    }

    #[test]
    fn default_config_round_trips_through_toml() {
        let s = toml::to_string_pretty(&Config::default()).unwrap();
        let c: Config = toml::from_str(&s).unwrap();
        assert_eq!(c.crew(), AGENTS);
    }
}

#[cfg(test)]
mod permissions_tests {
    use super::*;
    use crate::providers::Permissions::*;

    #[test]
    fn a_custom_shell_allow_implies_shell() {
        let mut c = Config::default();
        assert_eq!(c.permissions(), Ok(Workspace));
        c.shell_allow.push("adb".into());
        assert_eq!(c.permissions(), Ok(WorkspaceShell));
        c.permission = "bogus".into();
        assert!(c.permissions().is_err());
    }
}
