//! Phase 0 probe using two consecutive runs of a provider's real CLI.
//! Success requires word recall on the second run, bridge tool calls, working Git commands and a captured session ID.
use crate::providers::{self, Permissions, RunRequest};
use crate::store::{AGENTS, Store};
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
    let app = crate::server::mcp_router(store.clone(), &dir, &AGENTS, "probe", &ct);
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
    // Use the current project's MCP and settings options so `crew probe` checks what crew runs will get.
    let extra = crate::config::Project::find()
        .map(|p| p.cfg)
        .unwrap_or_default();
    let mk = |prompt: String, session: Option<String>, n: u32| RunRequest {
        project: dir.clone(),
        prompt,
        session,
        timeout: Duration::from_secs(300),
        permissions: perms.clone(),
        shell_allow: vec!["git".into()],
        mcp_servers: extra.mcp_servers.clone(),
        user_settings: extra.user_settings,
        model: extra.models.get(name).cloned(),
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
    // Third run, only when crewup.toml lists user MCP servers: each must be callable, and skills are reported.
    let mut servers_ok = true;
    if !extra.mcp_servers.is_empty() {
        let list = extra.mcp_servers.join(", ");
        let r3 = provider.run(mk(format!(
            "For each of these MCP servers: {list} — call one harmless read-only tool of it (a list, search or get tool). \
             Then use the crewup `post` tool once to send to topic {topic} one line per server in the form \
             'probe-3 <server>: ok' or 'probe-3 <server>: failed <reason>', plus a line 'probe-3 skills: <names of the skills you can use>'. Stop after posting."),
            Some(sid.clone()), 3)).await?;
        println!("run 3: {:?}", r3);
        let report: String = store
            .messages(topic, 0)?
            .into_iter()
            .filter(|m| m.sender == name && m.body.contains("probe-3"))
            .map(|m| m.body)
            .collect::<Vec<_>>()
            .join("\n");
        println!("\nMCP/skill report:\n{report}");
        servers_ok = r3.success
            && extra
                .mcp_servers
                .iter()
                .all(|s| report.contains(&format!("{s}: ok")));
    }
    ct.cancel();
    println!(
        "\nsession ID captured: {}\nMCP tool worked (post #1): {}\nsecond run recalled the word (post #2): {}\nsame session: {}\nuser MCP servers callable: {}\nlogs: {}",
        yn(true),
        yn(posted1),
        yn(posted2),
        yn(sid2_same),
        if extra.mcp_servers.is_empty() {
            "skipped (mcp_servers is empty)"
        } else {
            yn(servers_ok)
        },
        dir.display()
    );
    if !(r1.success && r2.success && posted1 && posted2 && servers_ok) {
        bail!("probe FAILED");
    }
    println!("probe PASSED");
    Ok(())
}
fn yn(b: bool) -> &'static str {
    if b { "yes" } else { "NO" }
}
