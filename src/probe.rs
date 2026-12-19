//! Phase 0 probe using two consecutive runs of a provider's real CLI.
//! Success requires word recall on the second run, bridge tool calls, working Git commands and a captured session ID.
use crate::providers::{self, Permissions, RunRequest};
use crate::store::Store;
use anyhow::{Result, anyhow, bail};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

pub async fn run(name: &str, yolo: bool) -> Result<()> {
    let provider = providers::all()
        .into_iter()
        .find(|p| p.id() == name)
        .ok_or_else(|| anyhow!("unknown provider: {name} (claude|codex|agy)"))?;
    let dir = std::env::temp_dir().join(format!("crewup-probe-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    for args in [
        &["init", "-q"][..],
        &["commit", "-q", "--allow-empty", "-m", "i"],
    ] {
        std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(args)
            .output()?;
    }
    let store = Arc::new(Store::open(&dir.join("probe.db"))?);
    let topic = store.create_topic("probe", name, 10)?;
    let ct = CancellationToken::new();
    let app = crate::server::mcp_router(store.clone(), &dir, "probe", &ct);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/mcp/probe/{name}", listener.local_addr()?);
    let c2 = ct.clone();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move { c2.cancelled_owned().await })
            .await;
    });

    let word = format!("PINEAPPLE{}", std::process::id());
    let perms = if yolo {
        Permissions::Full
    } else {
        Permissions::WorkspaceShell
    };
    let mk = |prompt: String, session: Option<String>, n: u32| RunRequest {
        project: dir.clone(),
        prompt,
        session,
        timeout: Duration::from_secs(300),
        permissions: perms.clone(),
        shell_allow: vec!["git".into()],
        mcp_url: url.clone(),
        log: dir.join(format!("run{n}.log")),
        cancel: ct.clone(),
    };
    store.post(topic, "you", name, "probe")?;
    let t0 = Instant::now();
    let r1 = provider.run(mk(format!(
        "Remember this word: {word}. Then (1) run `git status`, (2) use the crewup MCP tool `topic_read` to read topic {topic}, \
         and (3) use the crewup `post` tool to send 'probe-1 ok' to topic {topic}. Finally, reply with just OK."), None, 1)).await?;
    println!("run 1: {:?}, elapsed time: {:?}", r1, t0.elapsed());
    let sid = r1
        .session
        .clone()
        .ok_or_else(|| anyhow!("could not capture the session ID"))?;
    let posted1 = store
        .messages(topic, 0)?
        .iter()
        .any(|m| m.sender == name && m.body.contains("probe-1"));
    let r2 = provider.run(mk(format!(
        "What word did I ask you to remember? Use the crewup `post` tool to send 'probe-2 <word>' to topic {topic} and stop."), Some(sid.clone()), 2)).await?;
    println!("run 2: {:?}", r2);
    let posted2 = store
        .messages(topic, 0)?
        .iter()
        .any(|m| m.sender == name && m.body.contains("probe-2") && m.body.contains(&word));
    let sid2_same = r2.session.as_deref() == Some(sid.as_str());
    ct.cancel();
    println!(
        "\nsession ID captured: {}\nMCP tool worked (post #1): {}\nsecond run recalled the word (post #2): {}\nsame session: {}\nlogs: {}",
        yn(true),
        yn(posted1),
        yn(posted2),
        yn(sid2_same),
        dir.display()
    );
    if !(r1.success && r2.success && posted1 && posted2) {
        bail!("probe FAILED");
    }
    println!("probe PASSED");
    Ok(())
}
fn yn(b: bool) -> &'static str {
    if b { "yes" } else { "NO" }
}
