//! Command line: argument parsing and the `crew` subcommands. Both binaries call `main`.
use crate::config::Project;
use crate::{dispatch, probe, providers, server, setup, store, tui};
use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use serde_json::json;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[derive(Parser)]
#[command(
    name = "crew",
    version,
    about = "Local crew environment for Claude Code, Codex and Antigravity"
)]
struct Cli {
    /// Resume a topic with a fresh turn budget; without TOPIC, pick one from the job list
    #[arg(short, long, value_name = "TOPIC", num_args = 0..=1)]
    resume: Option<Option<i64>>,
    /// Resume the newest unfinished topic
    #[arg(short = 'c', long = "continue", conflicts_with = "resume")]
    cont: bool,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Set up the project: .crewup/, crewup.toml, MCP configs, rule blocks
    Init {
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        undo: bool,
    },
    /// Check the installation and connections
    Doctor,
    /// Start the bridge and dispatcher and open the TUI
    Up {
        #[arg(long)]
        headless: bool,
        #[arg(long)]
        yolo: bool,
    },
    /// Open a new topic and wake the lead
    Ask {
        text: String,
        #[arg(long)]
        lead: Option<String>,
        #[arg(long)]
        budget: Option<i64>,
    },
    /// Post to a topic as the user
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
    /// Resume a topic with a fresh turn budget; without TOPIC, pick one from the job list
    Resume {
        topic: Option<i64>,
        #[arg(long)]
        budget: Option<i64>,
    },
    Down,
    /// Test one provider against its real CLI (memory, MCP call, git)
    Probe {
        provider: String,
        #[arg(long)]
        yolo: bool,
    },
}

pub fn main() -> Result<()> {
    // Exit quietly instead of panicking when a pipe closes (`crew status | head`).
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let cli = Cli::parse();
    if (cli.resume.is_some() || cli.cont) && cli.cmd.is_some() {
        eprintln!(
            "error: --resume and --continue cannot be combined with a subcommand (use `crew resume [topic]`)"
        );
        std::process::exit(2);
    }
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
        bail!("crew is not running; start it with `crew` or `crew up --headless`");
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
                setup::init(&root, yes, false)
            }
        }
        Some(Cmd::Probe { provider, yolo }) => probe::run(&provider, yolo).await,
        // Without a topic there is nothing to resume headlessly; open the picker like `crew --resume`.
        Some(Cmd::Resume {
            topic: None,
            budget: None,
        }) => interactive(Some(None), false).await,
        Some(Cmd::Resume {
            topic: None,
            budget: Some(_),
        }) => bail!("--budget needs a topic: `crew resume <topic> --budget N`"),
        Some(c) => with_project(c).await,
        None => interactive(cli.resume, cli.cont).await,
    }
}

/// A bare `crew`: open the TUI on the home screen, a resumed job, or the job picker.
async fn interactive(resume: Option<Option<i64>>, cont: bool) -> Result<()> {
    let proj = auto_init().await?;
    let start = start_screen(&proj, resume, cont)?;
    let topic = match start {
        tui::Start::Job(t) => Some(t),
        _ => None,
    };
    if server::is_up(proj.cfg.port, &proj.token()?).await {
        if let Some(t) = topic {
            admin(&proj, "POST", "resume", json!({"topic": t, "budget": null})).await?;
        }
        tui::run_client(proj, start).await
    } else {
        up(proj, false, false, start).await
    }
}

async fn with_project(c: Cmd) -> Result<()> {
    let proj = Project::find()?;
    match c {
        Cmd::Doctor => {
            if !setup::doctor(&proj).await {
                bail!("doctor found problems");
            }
        }
        Cmd::Up { headless, yolo } => up(proj, headless, yolo, tui::Start::Home).await?,
        Cmd::Ask { text, lead, budget } => {
            let r = admin(
                &proj,
                "POST",
                "ask",
                json!({"text": text, "lead": lead, "budget": budget}),
            )
            .await?;
            println!("opened topic {}", r["topic"]);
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
        } => bail!("which topic? Use `crew stop <topic>` or `crew stop --all`"),
        Cmd::Stop { topic, all } => {
            admin(
                &proj,
                "POST",
                "stop",
                json!({"topic": if all { None } else { topic }}),
            )
            .await?;
        }
        Cmd::Resume {
            topic: Some(topic),
            budget,
        } => {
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
        Cmd::Init { .. } | Cmd::Probe { .. } | Cmd::Resume { topic: None, .. } => {
            unreachable!()
        }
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
    println!("Topics:");
    for t in s.topics()? {
        println!(
            "  #{} {} [{}] turns {}/{} lead {}",
            t.id, t.title, t.status, t.spent, t.budget, t.lead
        );
        let usage = s.usage_by_agent(t.id)?;
        if !usage.is_empty() {
            let per: Vec<String> = usage.iter().map(|(a, u)| format!("{a} {u}")).collect();
            println!(
                "      usage {} ({})",
                store::Usage::total(usage.iter().map(|(_, u)| u)),
                per.join(", ")
            );
        }
        for k in s.tasks(t.id)? {
            println!(
                "      task #{} {} [{}] {}",
                k.id,
                k.title,
                k.status,
                k.owner.unwrap_or_default()
            );
        }
    }
    println!("Agents:");
    for a in s.agents()? {
        println!(
            "  {} {} (consecutive failures: {})",
            a.id, a.status, a.failures
        );
    }
    println!("Locks:");
    for l in s.locks(None)? {
        println!("  {} ← {}", l.path, l.owner);
    }
    Ok(())
}

async fn up(proj: Project, headless: bool, yolo: bool, start: tui::Start) -> Result<()> {
    let token = proj.token()?;
    if server::is_up(proj.cfg.port, &token).await {
        bail!("crew is already running on port {}", proj.cfg.port);
    }
    let file = tracing_appender::rolling::never(proj.dir(), "crewup.log");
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
            o => bail!("crewup.toml: invalid permission '{o}' (full requires --yolo)"),
        }
    };
    let crew = proj.cfg.crew();
    if perms != providers::Permissions::Full && crew.contains(&"codex") {
        eprintln!(
            "Warning: Codex does not support command allowlists. At the {:?} permission level, it uses the workspace-write sandbox, which allows shell commands to run in the project directory.",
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
        providers::all()
            .into_iter()
            .filter(|p| crew.contains(&p.id()))
            .collect(),
        urls,
    );
    if let tui::Start::Job(t) = start {
        disp.resume_topic(t, None)?;
    }
    let shutdown = CancellationToken::new();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", proj.cfg.port))
        .await
        .map_err(|e| anyhow::anyhow!("could not listen on 127.0.0.1:{}: {e}", proj.cfg.port))?;
    let app = server::mcp_router(st, &proj.root, &crew, &token, &shutdown).merge(
        server::admin_router(server::Admin {
            disp: disp.clone(),
            token,
            shutdown: shutdown.clone(),
        }),
    );
    let sd = shutdown.clone();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move { sd.cancelled_owned().await })
            .await;
    });
    let lp = tokio::spawn(disp.clone().run_loop(shutdown.clone()));
    if headless {
        println!(
            "crew is running (port {}, permissions: {:?}). Press Ctrl-C or run `crew down` to stop it.",
            proj.cfg.port, perms
        );
        tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = shutdown.cancelled() => {} }
    } else {
        if tui::run(
            proj,
            perms == providers::Permissions::Full,
            start,
            shutdown.clone(),
        )
        .await?
        {
            println!("crew is still running in the background. Run `crew down` to stop it.");
            shutdown.cancelled().await;
        }
    }
    shutdown.cancel();
    let _ = lp.await;
    Ok(())
}

/// The screen a bare `crew` opens on, as in Claude Code: `--resume <topic>` opens that job,
/// `--resume` alone opens the job picker, `--continue` opens the newest unfinished job.
fn start_screen(proj: &Project, resume: Option<Option<i64>>, cont: bool) -> Result<tui::Start> {
    let s = store::Store::open(&proj.db())?;
    match (resume, cont) {
        (Some(Some(t)), _) if s.topic(t)?.is_some() => Ok(tui::Start::Job(t)),
        (Some(Some(t)), _) => bail!("topic {t} not found"),
        (Some(None), _) if s.topics()?.is_empty() => bail!("no topic to resume"),
        (Some(None), _) => Ok(tui::Start::Picker),
        (None, true) => s
            .latest_unfinished()?
            .map(tui::Start::Job)
            .ok_or_else(|| anyhow::anyhow!("no unfinished topic to continue")),
        (None, false) => Ok(tui::Start::Home),
    }
}

/// A bare `crew` initializes the project when needed and runs the doctor before opening the TUI.
async fn auto_init() -> Result<Project> {
    let root = match Project::find() {
        Ok(p) => p.root,
        Err(_) => std::env::current_dir()?,
    };
    if !setup::is_initialized(&root) {
        if !setup::is_git_repo(&root) {
            bail!(
                "{} is not a git repository (Codex requires one); run `git init` first",
                root.display()
            );
        }
        println!("Setting up crewup in {} ...", root.display());
        setup::init(&root, true, true)?;
    }
    let proj = Project::load(&root)?;
    let token = proj.token()?;
    if !server::is_up(proj.cfg.port, &token).await && !setup::doctor(&proj).await {
        println!(
            "\nSome checks failed (see above). Press Enter to continue anyway, Ctrl-C to abort."
        );
        let _ = std::io::stdin().read_line(&mut String::new());
    }
    Ok(proj)
}
