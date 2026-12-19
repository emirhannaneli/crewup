use super::*;

pub struct Codex;

#[async_trait]
impl Provider for Codex {
    fn id(&self) -> &'static str {
        "codex"
    }
    async fn detect(&self) -> Detected {
        version_of("codex").await
    }
    /// Codex stores MCP settings at the user level. After confirmation, `crew init` writes them in `setup`.
    /// Headless runs pass the bridge via `-c` for each run, leaving user settings untouched.
    fn install_mcp(&self, _project: &Path, _url: &str) -> Result<()> {
        Ok(())
    }

    async fn run(&self, r: RunRequest) -> Result<RunOutcome> {
        let mut c = Command::new("codex");
        c.current_dir(&r.project).arg("exec");
        if let Some(s) = &r.session {
            c.args(["resume", s]);
        }
        c.arg("--json");
        // `exec resume` rejects --sandbox, so use -c for both new and resumed sessions.
        let sandbox = match r.permissions {
            // The Codex sandbox cannot enforce a command allowlist, so workspace and workspace+shell use the same sandbox.
            Permissions::Workspace | Permissions::WorkspaceShell => "workspace-write",
            Permissions::Full => "danger-full-access",
        };
        c.args([
            "-c",
            &format!("sandbox_mode=\"{sandbox}\""),
            "-c",
            "approval_policy=\"never\"",
        ]);
        c.args(["-c", &format!("mcp_servers.crewup.url=\"{}\"", r.mcp_url)]);
        // approval_policy=never rejects MCP calls that need approval. Preapprove the bridge and the user's own servers
        // listed in `mcp_servers`; those must already be defined in ~/.codex/config.toml.
        for s in std::iter::once("crewup").chain(r.mcp_servers.iter().map(String::as_str)) {
            c.args([
                "-c",
                &format!("mcp_servers.{s}.default_tools_approval_mode=\"approve\""),
            ]);
        }
        c.arg(&r.prompt);
        let e = exec(c, &r.log, r.timeout, &r.cancel).await?;
        let (mut session, mut failed) = (r.session.clone(), None);
        for v in json_lines(&e.stdout) {
            match v["type"].as_str() {
                Some("thread.started") => session = v["thread_id"].as_str().map(str::to_string),
                Some("turn.failed") => {
                    failed = Some(
                        v["error"]["message"]
                            .as_str()
                            .unwrap_or("turn.failed")
                            .to_string(),
                    )
                }
                _ => {}
            }
        }
        let mut note = interruption(&e).or(failed);
        if note.is_none() && e.exit != 0 {
            note = Some(format!("exit code {}", e.exit));
        }
        Ok(RunOutcome {
            session,
            success: note.is_none(),
            exit: e.exit,
            note,
        })
    }
}
