mod bridge;
mod config;
mod dispatch;
mod probe;
mod providers;
mod server;
mod setup;
mod store;
mod tui;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use config::Project;
use serde_json::json;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[derive(Parser)]
#[command(
    name = "crew",
    version,
    about = "Claude Code, Codex ve Antigravity için yerel ekip ortamı"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Projeyi hazırlar: .crewdeck/, crewdeck.toml, MCP ayarları, kural blokları
    Init {
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        undo: bool,
    },
    /// Kurulumu ve bağlantıları denetler
    Doctor,
    /// Köprüyü ve santrali başlatır, TUI'yi açar
    Up {
        #[arg(long)]
        headless: bool,
        #[arg(long)]
        yolo: bool,
    },
    /// Yeni topic açar ve lideri uyandırır
    Ask {
        text: String,
        #[arg(long)]
        lead: Option<String>,
        #[arg(long)]
        budget: Option<i64>,
    },
    /// Kullanıcı olarak topic'e yazar
    Say {
        topic: i64,
        text: String,
        #[arg(long)]
        to: Option<String>,
    },
    Status,
    Log {
        topic: i64,
    },
    Stop {
        topic: Option<i64>,
        #[arg(long)]
        all: bool,
    },
    Resume {
        topic: i64,
        #[arg(long)]
        budget: Option<i64>,
    },
    Down,
    /// Aşama 0: bir sağlayıcıyı gerçek CLI ile sınar (hafıza, MCP çağrısı, git)
    Probe {
        provider: String,
        #[arg(long)]
        yolo: bool,
    },
}

fn main() -> Result<()> {
    // `crew status | head` gibi boru kapanışlarında panik yerine sessiz çık.
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let cli = Cli::parse();
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(run(cli))
}

async fn admin(
    proj: &Project,
    method: &str,
    op: &str,
    body: serde_json::Value,
) -> Result<serde_json::Value> {
    let t = proj.token()?;
    if !server::is_up(proj.cfg.port, &t).await {
        bail!("crew çalışmıyor; önce `crew up` (ya da `crew up --headless`)");
    }
    server::call(
        proj.cfg.port,
        method,
        &format!("/admin/{t}/{op}"),
        Some(&body),
    )
    .await
}

async fn run(cli: Cli) -> Result<()> {
    match cli.cmd {
        Some(Cmd::Init { yes, undo }) => {
            let root = std::env::current_dir()?;
            if undo {
                setup::undo(&root)
            } else {
                setup::init(&root, yes)
            }
        }
        Some(Cmd::Probe { provider, yolo }) => probe::run(&provider, yolo).await,
        Some(c) => with_project(c).await,
        None => {
            let proj = Project::find()?;
            if server::is_up(proj.cfg.port, &proj.token()?).await {
                tui::run_client(proj).await
            } else {
                up(proj, false, false).await
            }
        }
    }
}

async fn with_project(c: Cmd) -> Result<()> {
    let proj = Project::find()?;
    match c {
        Cmd::Doctor => {
            setup::doctor(&proj).await?;
        }
        Cmd::Up { headless, yolo } => up(proj, headless, yolo).await?,
        Cmd::Ask { text, lead, budget } => {
            let r = admin(
                &proj,
                "POST",
                "ask",
                json!({"text": text, "lead": lead, "budget": budget}),
            )
            .await?;
            println!("topic {} açıldı", r["topic"]);
        }
        Cmd::Say { topic, text, to } => {
            admin(
                &proj,
                "POST",
                "say",
                json!({"topic": topic, "body": text, "to": to}),
            )
            .await?;
        }
        Cmd::Stop {
            topic: None,
            all: false,
        } => bail!("hangi topic? `crew stop <topic>` ya da `crew stop --all`"),
        Cmd::Stop { topic, all } => {
            admin(
                &proj,
                "POST",
                "stop",
                json!({"topic": if all { None } else { topic }}),
            )
            .await?;
        }
        Cmd::Resume { topic, budget } => {
            admin(
                &proj,
                "POST",
                "resume",
                json!({"topic": topic, "budget": budget}),
            )
            .await?;
        }
        Cmd::Down => {
            admin(&proj, "POST", "down", json!({})).await?;
        }
        Cmd::Status => status(&proj)?,
        Cmd::Log { topic } => {
            let s = store::Store::open(&proj.db())?;
            for m in s.messages(topic, 0)? {
                println!(
                    "[{}] {} → {}: {}",
                    fmt_ts(m.ts),
                    m.sender,
                    m.recipient,
                    m.body
                );
            }
        }
        Cmd::Init { .. } | Cmd::Probe { .. } => unreachable!(),
    }
    Ok(())
}

pub fn fmt_ts(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%H:%M:%S")
                .to_string()
        })
        .unwrap_or_default()
}

fn status(proj: &Project) -> Result<()> {
    let s = store::Store::open(&proj.db())?;
    println!("Topic'ler:");
    for t in s.topics()? {
        println!(
            "  #{} {} [{}] tur {}/{} lider {}",
            t.id, t.title, t.status, t.spent, t.budget, t.lead
        );
        for k in s.tasks(t.id)? {
            println!(
                "      iş #{} {} [{}] {}",
                k.id,
                k.title,
                k.status,
                k.owner.unwrap_or_default()
            );
        }
    }
    println!("Ajanlar:");
    for a in s.agents()? {
        println!("  {} {} (art arda hata {})", a.id, a.status, a.failures);
    }
    println!("Kilitler:");
    for l in s.all_locks()? {
        println!("  {} ← {}", l.path, l.owner);
    }
    Ok(())
}

async fn up(proj: Project, headless: bool, yolo: bool) -> Result<()> {
    let token = proj.token()?;
    if server::is_up(proj.cfg.port, &token).await {
        bail!("crew zaten çalışıyor (port {})", proj.cfg.port);
    }
    let file = tracing_appender::rolling::never(proj.dir(), "crewdeck.log");
    tracing_subscriber::fmt()
        .with_writer(file)
        .with_ansi(false)
        .init();
    let perms = if yolo {
        providers::Permissions::Full
    } else {
        match proj.cfg.permission.as_str() {
            "workspace" => providers::Permissions::Workspace,
            "workspace+shell" => providers::Permissions::WorkspaceShell,
            o => bail!("crewdeck.toml: permission '{o}' geçersiz (full yalnızca --yolo ile)"),
        }
    };
    if perms != providers::Permissions::Full {
        eprintln!(
            "uyarı: codex komut izin listesi ifade edemez; {:?} düzeyinde kum havuzu (workspace-write) kullanılır: kabuk komutları proje klasörü içinde çalışabilir.",
            perms
        );
    }
    let st = Arc::new(store::Store::open(&proj.db())?);
    let mut urls = std::collections::HashMap::new();
    for a in store::AGENTS {
        urls.insert(a.to_string(), proj.mcp_url(a)?);
    }
    let disp = dispatch::Dispatcher::new(
        st.clone(),
        proj.cfg.clone(),
        proj.root.clone(),
        perms.clone(),
        providers::all(),
        urls,
    );
    let shutdown = CancellationToken::new();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", proj.cfg.port))
        .await
        .map_err(|e| anyhow::anyhow!("127.0.0.1:{} dinlenemedi: {e}", proj.cfg.port))?;
    let app =
        server::mcp_router(st, &token, &shutdown).merge(server::admin_router(server::Admin {
            disp: disp.clone(),
            token,
            shutdown: shutdown.clone(),
        }));
    let sd = shutdown.clone();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move { sd.cancelled_owned().await })
            .await;
    });
    let lp = tokio::spawn(disp.clone().run_loop(shutdown.clone()));
    if headless {
        println!(
            "crew çalışıyor (port {}, izin: {:?}). Durdurmak için Ctrl-C ya da `crew down`.",
            proj.cfg.port, perms
        );
        tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = shutdown.cancelled() => {} }
    } else {
        if tui::run(
            proj,
            perms == providers::Permissions::Full,
            shutdown.clone(),
        )
        .await?
        {
            println!("crew arka planda sürüyor. Durdurmak için `crew down`.");
            shutdown.cancelled().await;
        }
    }
    shutdown.cancel();
    let _ = lp.await;
    Ok(())
}
