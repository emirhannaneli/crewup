use super::*;

pub struct Codex;

/// Codex cannot enforce `shell_allow`: below full access it runs in the workspace-write sandbox,
/// where any command may run inside the project. Shown by `crew up` and `crew doctor`.
pub fn permission_warning(p: &Permissions) -> Option<String> {
    (*p != Permissions::Full).then(|| {
        let level = if *p == Permissions::Workspace {
            "workspace"
        } else {
            "workspace+shell"
        };
        format!(
            "Codex has no command allowlist: at the {level} level it runs in the workspace-write sandbox, \
             which lets it run any shell command inside the project, not only those in shell_allow."
        )
    })
}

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
        // A config override, like the sandbox, because it works for both `exec` and `exec resume`.
        if let Some(m) = &r.model {
            c.args(["-c", &format!("model=\"{m}\"")]);
        }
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
        let mut usage = crate::store::Usage::default();
        for v in json_lines(&e.stdout) {
            match v["type"].as_str() {
                Some("thread.started") => session = v["thread_id"].as_str().map(str::to_string),
                Some("turn.completed") => usage.add(&turn_usage(&v["usage"])),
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
            usage,
        })
    }
}

/// `usage` of a `turn.completed` event. Codex counts cached tokens inside `input_tokens`
/// and reasoning inside `output_tokens`; it reports no price.
fn turn_usage(u: &serde_json::Value) -> crate::store::Usage {
    let cached = int(&u["cached_input_tokens"]);
    crate::store::Usage {
        input: (int(&u["input_tokens"]) - cached).max(0),
        output: int(&u["output_tokens"]),
        cache_read: cached,
        cost_usd: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_warning_only_below_full_access() {
        assert!(permission_warning(&Permissions::Full).is_none());
        let w = permission_warning(&Permissions::WorkspaceShell).unwrap();
        assert!(w.contains("workspace+shell") && w.contains("shell_allow"));
        assert!(
            permission_warning(&Permissions::Workspace)
                .unwrap()
                .contains("at the workspace level")
        );
    }

    #[test]
    fn usage_sums_completed_turns() {
        let out = r#"{"type":"thread.started","thread_id":"t"}
{"type":"turn.completed","usage":{"input_tokens":1000,"cached_input_tokens":800,"output_tokens":50}}
{"type":"turn.completed","usage":{"input_tokens":500,"cached_input_tokens":0,"output_tokens":20}}"#;
        let mut u = crate::store::Usage::default();
        for v in json_lines(out).filter(|v| v["type"] == "turn.completed") {
            u.add(&turn_usage(&v["usage"]));
        }
        assert_eq!(
            (u.input, u.output, u.cache_read, u.cost_usd),
            (700, 70, 800, None)
        );
    }
}
