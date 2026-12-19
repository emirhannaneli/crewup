//! Aşama 0 denemesi: bir sağlayıcıyı gerçek CLI ile iki ardışık çalıştırmayla sınar.
//! Geçer: ikinci çalıştırma birinci çalıştırmadaki sözcüğü hatırlar, köprü araçları çağrılır, git çalışır, konuşma kimliği yakalanır.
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
        .ok_or_else(|| anyhow!("bilinmeyen sağlayıcı: {name} (claude|codex|agy)"))?;
    let dir = std::env::temp_dir().join(format!("crewdeck-probe-{name}-{}", std::process::id()));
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
    let app = crate::server::mcp_router(store.clone(), "probe", &ct);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/mcp/probe/{name}", listener.local_addr()?);
    let c2 = ct.clone();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move { c2.cancelled_owned().await })
            .await;
    });

    let word = format!("ANANAS{}", std::process::id());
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
        "Şu sözcüğü hatırla: {word}. Sonra: (1) `git status` komutunu çalıştır, (2) crewdeck MCP aracı `topic_read` ile topic {topic} oku, \
         (3) crewdeck `post` aracıyla topic {topic}'e 'probe-1 ok' yaz. Sonunda yalnızca OK de."), None, 1)).await?;
    println!("çalıştırma 1: {:?} süre {:?}", r1, t0.elapsed());
    let sid = r1
        .session
        .clone()
        .ok_or_else(|| anyhow!("konuşma kimliği yakalanamadı"))?;
    let posted1 = store
        .messages(topic, 0)?
        .iter()
        .any(|m| m.sender == name && m.body.contains("probe-1"));
    let r2 = provider.run(mk(format!(
        "Hangi sözcüğü hatırlamanı istemiştim? crewdeck `post` aracıyla topic {topic}'e 'probe-2 <sözcük>' yaz ve dur."), Some(sid.clone()), 2)).await?;
    println!("çalıştırma 2: {:?}", r2);
    let posted2 = store
        .messages(topic, 0)?
        .iter()
        .any(|m| m.sender == name && m.body.contains("probe-2") && m.body.contains(&word));
    let sid2_same = r2.session.as_deref() == Some(sid.as_str());
    ct.cancel();
    println!(
        "\nkonuşma kimliği yakalandı: {}\nMCP aracı çalıştı (post #1): {}\nikinci çalıştırma sözcüğü hatırladı (post #2): {}\naynı konuşma: {}\ngünlükler: {}",
        yn(true),
        yn(posted1),
        yn(posted2),
        yn(sid2_same),
        dir.display()
    );
    if !(r1.success && r2.success && posted1 && posted2) {
        bail!("probe BAŞARISIZ");
    }
    println!("probe GEÇTİ");
    Ok(())
}
fn yn(b: bool) -> &'static str {
    if b { "evet" } else { "HAYIR" }
}
