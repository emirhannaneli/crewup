//! Provider adapters keep provider-specific details out of the dispatcher.
use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

pub mod agy;
pub mod claude;
pub mod codex;
#[cfg(test)]
pub mod fake;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "level", rename_all = "kebab-case")]
pub enum Permissions {
    Workspace,
    #[serde(rename = "workspace+shell")]
    WorkspaceShell,
    Full,
}

pub struct RunRequest {
    pub project: PathBuf,
    pub prompt: String,
    pub session: Option<String>,
    pub timeout: Duration,
    pub permissions: Permissions,
    /// Commands allowed at the `workspace+shell` level (e.g. "git", "cargo").
    pub shell_allow: Vec<String>,
    /// Extra MCP servers (by name) the agent may use without approval.
    pub mcp_servers: Vec<String>,
    /// Claude only: load user settings (plugins, their skills and MCP servers).
    pub user_settings: bool,
    /// Model from `[models]` in crewup.toml; None uses the CLI's default.
    pub model: Option<String>,
    pub mcp_url: String,
    pub log: PathBuf,
    pub cancel: CancellationToken,
}

#[derive(Debug, Default)]
pub struct RunOutcome {
    pub session: Option<String>,
    pub success: bool,
    pub exit: i32,
    /// Reason for failure, such as a timeout or permission denial.
    pub note: Option<String>,
    /// Token use and cost as reported by the CLI; empty when it reported none.
    pub usage: crate::store::Usage,
}

#[derive(Debug, Default)]
pub struct Detected {
    pub installed: bool,
    pub version: String,
}

#[async_trait]
pub trait Provider: Send + Sync {
    fn id(&self) -> &'static str;
    async fn detect(&self) -> Detected;
    /// Write project-level MCP settings for interactive sessions. Headless runs pass their own settings via flags.
    fn install_mcp(&self, project: &Path, url: &str) -> Result<()>;
    async fn run(&self, req: RunRequest) -> Result<RunOutcome>;
}

pub fn all() -> Vec<Arc<dyn Provider>> {
    vec![
        Arc::new(claude::Claude),
        Arc::new(codex::Codex),
        Arc::new(agy::Agy),
    ]
}

pub struct Exec {
    pub exit: i32,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub cancelled: bool,
}

/// Run the child in its own process group and kill the whole group on timeout or cancellation.
pub async fn exec(
    mut cmd: Command,
    log: &Path,
    timeout: Duration,
    cancel: &CancellationToken,
) -> Result<Exec> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    if let Some(d) = log.parent() {
        std::fs::create_dir_all(d)?;
    }
    let logf = Arc::new(Mutex::new(
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)?,
    ));
    let mut child = cmd
        .spawn()
        .map_err(|e| anyhow::anyhow!("failed to start process: {e}"))?;
    let pid = child.id();
    // If SIGKILL leaves an orphaned child, `reap_orphans` uses this file to clean it up on restart.
    let pidfile = log.with_extension("pid");
    if let Some(p) = pid {
        let _ = std::fs::write(&pidfile, p.to_string());
    }
    let pump = |mut r: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
                sink: Arc<Mutex<Vec<u8>>>,
                logf: Arc<Mutex<std::fs::File>>| async move {
        let mut buf = [0u8; 4096];
        loop {
            match r.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    sink.lock().unwrap().extend_from_slice(&buf[..n]);
                    use std::io::Write;
                    let _ = logf.lock().unwrap().write_all(&buf[..n]);
                }
            }
        }
    };
    let (out, err) = (
        Arc::new(Mutex::new(Vec::new())),
        Arc::new(Mutex::new(Vec::new())),
    );
    let t1 = tokio::spawn(pump(
        Box::new(child.stdout.take().unwrap()),
        out.clone(),
        logf.clone(),
    ));
    let t2 = tokio::spawn(pump(
        Box::new(child.stderr.take().unwrap()),
        err.clone(),
        logf.clone(),
    ));
    let (mut timed_out, mut cancelled) = (false, false);
    let status = tokio::select! {
        s = child.wait() => s?.code().unwrap_or(-1),
        _ = tokio::time::sleep(timeout) => { timed_out = true; kill_group(pid); let _ = child.wait().await; -1 }
        _ = cancel.cancelled() => { cancelled = true; kill_group(pid); let _ = child.wait().await; -1 }
    };
    // Avoid waiting forever if descendants keep the pipe open.
    let _ = tokio::time::timeout(Duration::from_secs(2), async {
        let _ = t1.await;
        let _ = t2.await;
    })
    .await;
    let _ = std::fs::remove_file(&pidfile);
    let s = |b: &Arc<Mutex<Vec<u8>>>| String::from_utf8_lossy(&b.lock().unwrap()).into_owned();
    Ok(Exec {
        exit: status,
        stdout: s(&out),
        stderr: s(&err),
        timed_out,
        cancelled,
    })
}

/// Kill runs left behind by the previous dispatcher. PIDs can be reused, so only kill
/// a process group if the command line contains one of the entries in `names`.
/// The process's command line, or empty if it is gone. `ps` works on Linux and macOS; `/proc` is Linux-only.
fn command_line(pid: u32) -> String {
    std::process::Command::new("ps")
        .args(["-o", "command=", "-p", &pid.to_string()])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

pub fn reap_orphans(runs_dir: &Path, names: &[&str]) -> usize {
    let mut n = 0;
    let Ok(rd) = std::fs::read_dir(runs_dir) else {
        return 0;
    };
    for e in rd
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "pid"))
    {
        let pid: Option<u32> = std::fs::read_to_string(e.path())
            .ok()
            .and_then(|s| s.trim().parse().ok());
        if let Some(p) = pid {
            let cmd = command_line(p);
            if names.iter().any(|x| cmd.contains(x)) {
                kill_group(Some(p));
                n += 1;
            }
        }
        let _ = std::fs::remove_file(e.path());
    }
    n
}

/// Delete run logs last written more than `max_age` ago; returns how many were removed.
/// Runs in progress keep writing to their logs, so their modification time is always recent.
pub fn prune_logs(runs_dir: &Path, max_age: Duration) -> usize {
    let Ok(rd) = std::fs::read_dir(runs_dir) else {
        return 0;
    };
    let Some(cutoff) = std::time::SystemTime::now().checked_sub(max_age) else {
        return 0;
    };
    rd.flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "log"))
        .filter(|e| {
            e.metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| t < cutoff)
        })
        .filter(|e| std::fs::remove_file(e.path()).is_ok())
        .count()
}

pub fn kill_group(pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(p) = pid {
        unsafe {
            libc::killpg(p as i32, libc::SIGKILL);
        }
    }
}

pub const CANCELLED: &str = "cancelled";

pub fn interruption(e: &Exec) -> Option<String> {
    if e.timed_out {
        Some("process terminated after timeout".into())
    } else if e.cancelled {
        Some(CANCELLED.into())
    } else {
        None
    }
}

/// A non-negative integer field, 0 when missing.
pub fn int(v: &serde_json::Value) -> i64 {
    v.as_i64().unwrap_or(0).max(0)
}

pub fn json_lines(s: &str) -> impl Iterator<Item = serde_json::Value> + '_ {
    s.lines()
        .filter_map(|l| serde_json::from_str(l.trim()).ok())
}

/// Merge an `mcpServers.crewup` entry into a JSON file, preserving all other keys.
/// The file is left untouched when it already holds this entry, so per-run calls do not rewrite it.
pub fn merge_mcp_json(path: &Path, entry: serde_json::Value) -> Result<()> {
    let mut v: serde_json::Value = match std::fs::read_to_string(path) {
        Ok(s) if !s.trim().is_empty() => serde_json::from_str(&s)?,
        _ => serde_json::json!({}),
    };
    if v["mcpServers"]["crewup"] == entry {
        return Ok(());
    }
    v.as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("{} is not a JSON object", path.display()))?
        .entry("mcpServers")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("mcpServers is not a JSON object"))?
        .insert("crewup".into(), entry);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, serde_json::to_string_pretty(&v)? + "\n")?;
    Ok(())
}

pub async fn version_of(bin: &str) -> Detected {
    match Command::new(bin)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .await
    {
        Ok(o) if o.status.success() => Detected {
            installed: true,
            version: String::from_utf8_lossy(&o.stdout).trim().to_string(),
        },
        _ => Detected::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancel_kills_grandchildren() {
        let log = std::env::temp_dir().join(format!("crewup-exec-{}.log", std::process::id()));
        let mut c = Command::new("sh");
        c.args(["-c", "sleep 300 & echo $!; wait"]);
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(500)).await;
            c2.cancel();
        });
        let e = exec(c, &log, Duration::from_secs(30), &cancel)
            .await
            .unwrap();
        assert!(e.cancelled);
        let pid: i32 = e.stdout.trim().parse().unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            unsafe { libc::kill(pid, 0) } != 0,
            "grandchild process is still running"
        );
    }

    #[test]
    fn reap_orphans_kills_only_matching_processes() {
        use std::os::unix::process::CommandExt;
        let dir = std::env::temp_dir().join(format!("crewup-reap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut a = std::process::Command::new("sleep")
            .arg("301")
            .process_group(0)
            .spawn()
            .unwrap();
        let mut b = std::process::Command::new("sleep")
            .arg("302")
            .process_group(0)
            .spawn()
            .unwrap();
        std::fs::write(dir.join("1.pid"), a.id().to_string()).unwrap();
        std::fs::write(dir.join("2.pid"), b.id().to_string()).unwrap();
        // Only "sleep 301" matches.
        assert_eq!(reap_orphans(&dir, &["301"]), 1);
        assert!(
            a.wait().is_ok_and(|s| !s.success()),
            "the matching process should be killed"
        );
        assert!(
            b.try_wait().unwrap().is_none(),
            "the other process should still be running"
        );
        let _ = b.kill();
        assert!(std::fs::read_dir(&dir).unwrap().next().is_none());
    }

    #[test]
    fn merge_mcp_json_keeps_other_keys_and_skips_unchanged_files() {
        let dir = std::env::temp_dir().join(format!("crewup-merge-{}", std::process::id()));
        let f = dir.join("mcp.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&f, r#"{"mcpServers":{"github":{"url":"g"}},"x":1}"#).unwrap();
        let entry = serde_json::json!({"url": "http://bridge"});
        merge_mcp_json(&f, entry.clone()).unwrap();
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
        assert_eq!(v["mcpServers"]["crewup"], entry);
        assert_eq!(
            (v["mcpServers"]["github"]["url"].as_str(), v["x"].as_i64()),
            (Some("g"), Some(1))
        );
        let old = std::time::SystemTime::now() - Duration::from_secs(3600);
        std::fs::File::options()
            .write(true)
            .open(&f)
            .unwrap()
            .set_modified(old)
            .unwrap();
        merge_mcp_json(&f, entry).unwrap();
        let mtime = std::fs::metadata(&f).unwrap().modified().unwrap();
        assert_eq!(mtime, old, "an unchanged file must not be rewritten");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn prune_logs_removes_only_old_logs() {
        let dir = std::env::temp_dir().join(format!("crewup-prune-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(10 * 86400);
        for f in ["1.log", "2.log", "3.pid"] {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        for f in ["1.log", "3.pid"] {
            std::fs::File::options()
                .write(true)
                .open(dir.join(f))
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        assert_eq!(prune_logs(&dir, Duration::from_secs(7 * 86400)), 1);
        let mut left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["2.log", "3.pid"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn timeout_is_reported() {
        let log = std::env::temp_dir().join(format!("crewup-exec2-{}.log", std::process::id()));
        let mut c = Command::new("sleep");
        c.arg("30");
        let e = exec(
            c,
            &log,
            Duration::from_millis(300),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(e.timed_out && interruption(&e).is_some());
    }
}
