//! Sağlayıcı adaptörleri: santral sağlayıcıya özel hiçbir şey bilmez.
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
    /// `workspace+shell` düzeyinde izinli komutlar (örn. "git", "cargo").
    pub shell_allow: Vec<String>,
    pub mcp_url: String,
    pub log: PathBuf,
    pub cancel: CancellationToken,
}

#[derive(Debug, Default)]
pub struct RunOutcome {
    pub session: Option<String>,
    pub success: bool,
    pub exit: i32,
    pub final_text: Option<String>,
    /// Başarısızlık nedeni (zaman aşımı, reddedilen izin vb.)
    pub note: Option<String>,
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
    /// Etkileşimli oturumlar için proje düzeyinde MCP ayarı yazar (başsız çalıştırmalar kendi ayarını bayrakla verir).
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

/// Alt süreci kendi süreç grubunda çalıştırır; zaman aşımı ya da iptalde tüm grubu öldürür.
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
        .map_err(|e| anyhow::anyhow!("başlatılamadı: {e}"))?;
    let pid = child.id();
    // Santral SIGKILL ile ölürse alt süreç yetim kalır; yeniden açılışta `reap_orphans` bu dosyadan temizler.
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
    // Torunlar boruyu tutuyorsa sonsuza dek beklemeyelim.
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

/// Önceki santralden kalan çalıştırmaları öldürür. PID yeniden kullanılmış olabilir:
/// yalnızca komut satırı `names` içinden birini içeren süreçlerin grubu öldürülür.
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
            let cmd = std::fs::read(format!("/proc/{p}/cmdline")).unwrap_or_default();
            let cmd = String::from_utf8_lossy(&cmd);
            if names.iter().any(|x| cmd.contains(x)) {
                kill_group(Some(p));
                n += 1;
            }
        }
        let _ = std::fs::remove_file(e.path());
    }
    n
}

pub fn kill_group(pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(p) = pid {
        unsafe {
            libc::killpg(p as i32, libc::SIGKILL);
        }
    }
}

pub const CANCELLED: &str = "iptal edildi";

pub fn interruption(e: &Exec) -> Option<String> {
    if e.timed_out {
        Some("zaman aşımı, süreç sonlandırıldı".into())
    } else if e.cancelled {
        Some(CANCELLED.into())
    } else {
        None
    }
}

pub fn json_lines(s: &str) -> impl Iterator<Item = serde_json::Value> + '_ {
    s.lines()
        .filter_map(|l| serde_json::from_str(l.trim()).ok())
}

/// JSON dosyasına bir `mcpServers.crewdeck` girdisi birleştirir; diğer anahtarlara dokunmaz.
pub fn merge_mcp_json(path: &Path, entry: serde_json::Value) -> Result<()> {
    let mut v: serde_json::Value = match std::fs::read_to_string(path) {
        Ok(s) if !s.trim().is_empty() => serde_json::from_str(&s)?,
        _ => serde_json::json!({}),
    };
    v.as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("{} bir nesne değil", path.display()))?
        .entry("mcpServers")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("mcpServers bir nesne değil"))?
        .insert("crewdeck".into(), entry);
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
        let log = std::env::temp_dir().join(format!("crewdeck-exec-{}.log", std::process::id()));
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
            "torun süreç hâlâ yaşıyor"
        );
    }

    #[test]
    fn reap_orphans_kills_only_matching_processes() {
        use std::os::unix::process::CommandExt;
        let dir = std::env::temp_dir().join(format!("crewdeck-reap-{}", std::process::id()));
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
        // yalnızca "sleep 301" eşleşir
        assert_eq!(reap_orphans(&dir, &["301"]), 1);
        assert!(a.wait().is_ok_and(|s| !s.success()), "eşleşen öldürülmeli");
        assert!(b.try_wait().unwrap().is_none(), "eşleşmeyen yaşamalı");
        let _ = b.kill();
        assert!(std::fs::read_dir(&dir).unwrap().next().is_none());
    }

    #[tokio::test]
    async fn timeout_is_reported() {
        let log = std::env::temp_dir().join(format!("crewdeck-exec2-{}.log", std::process::id()));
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
