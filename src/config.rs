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
    /// "workspace" | "workspace+shell" ("full" yalnızca `crew up --yolo` ile)
    pub permission: String,
    pub shell_allow: Vec<String>,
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
        }
    }
}

pub struct Project {
    pub root: PathBuf,
    pub cfg: Config,
}

impl Project {
    pub fn dir(&self) -> PathBuf {
        self.root.join(".crewdeck")
    }
    pub fn db(&self) -> PathBuf {
        self.dir().join("crewdeck.db")
    }
    pub fn token_path(&self) -> PathBuf {
        self.dir().join("token")
    }
    pub fn token(&self) -> Result<String> {
        Ok(std::fs::read_to_string(self.token_path())
            .context("belirteç yok: önce `crew init` çalıştır")?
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
        let f = root.join("crewdeck.toml");
        let cfg = match std::fs::read_to_string(&f) {
            Ok(s) => toml::from_str(&s).with_context(|| format!("{} okunamadı", f.display()))?,
            Err(_) => Config::default(),
        };
        Ok(Self {
            root: root.to_path_buf(),
            cfg,
        })
    }
    /// Çalışma dizininden yukarı doğru `crewdeck.toml` ya da `.crewdeck` arar.
    pub fn find() -> Result<Self> {
        let mut d = std::env::current_dir()?;
        loop {
            if d.join("crewdeck.toml").exists() || d.join(".crewdeck").exists() {
                return Self::load(&d);
            }
            if !d.pop() {
                anyhow::bail!("crewdeck projesi bulunamadı; `crew init` çalıştır");
            }
        }
    }
}
