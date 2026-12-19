use super::*;

pub struct Agy;

/// Check stderr for denials because agy exits with code 0 even when a call is denied.
fn denial(stderr: &str) -> Option<String> {
    stderr
        .lines()
        .find(|l| {
            let l = l.to_lowercase();
            (l.contains("denied") || l.contains("rejected") || l.contains("declined"))
                && (l.contains("permission") || l.contains("tool") || l.contains("approval"))
        })
        .map(|l| l.trim().to_string())
}

#[async_trait]
impl Provider for Agy {
    fn id(&self) -> &'static str {
        "agy"
    }
    async fn detect(&self) -> Detected {
        version_of("agy").await
    }
    fn install_mcp(&self, project: &Path, url: &str) -> Result<()> {
        merge_mcp_json(
            &project.join(".agents/mcp_config.json"),
            serde_json::json!({"serverUrl": url}),
        )
    }

    async fn run(&self, r: RunRequest) -> Result<RunOutcome> {
        self.install_mcp(&r.project, &r.mcp_url)?;
        let model =
            std::env::var("CREWUP_AGY_MODEL").unwrap_or_else(|_| "gemini-4-neon-medium".into());
        let mut c = Command::new("agy");
        c.current_dir(&r.project)
            .arg("-p")
            .arg(&r.prompt)
            .args(["--output-format", "json", "--model", &model])
            .arg("--print-timeout")
            .arg(format!("{}s", r.timeout.as_secs()));
        if let Some(s) = &r.session {
            c.args(["--conversation", s]);
        }
        // Pass permissions via --settings for each run to preserve the user's global settings.
        let mut allow = vec!["mcp(crewup/*)".to_string()];
        match r.permissions {
            Permissions::Workspace => {
                c.args(["--mode", "accept-edits"]);
            }
            Permissions::WorkspaceShell => {
                c.args(["--mode", "accept-edits"]);
                // Include both bare commands and `x *` for compound commands and arguments. Some agy versions require exact matches.
                allow.extend(
                    r.shell_allow
                        .iter()
                        .flat_map(|x| [format!("command({x})"), format!("command({x} *)")]),
                );
            }
            Permissions::Full => {
                c.arg("--dangerously-skip-permissions");
            }
        }
        c.arg("--settings")
            .arg(serde_json::json!({"permissions": {"allow": allow}}).to_string());
        // Phase 0 confirmed that redirecting stdin to /dev/null prevents hangs without a PTY.
        let e = exec(c, &r.log, r.timeout + Duration::from_secs(10), &r.cancel).await?;
        let v: serde_json::Value = serde_json::from_str(e.stdout.trim()).unwrap_or_default();
        let ok_status = v["status"].as_str() == Some("SUCCESS");
        let mut note = interruption(&e)
            .or_else(|| denial(&e.stderr).map(|d| format!("permission denied: {d}")));
        if note.is_none() && (e.exit != 0 || !ok_status) {
            note = Some(format!("exit code {}, status {}", e.exit, v["status"]));
        }
        Ok(RunOutcome {
            session: v["conversation_id"]
                .as_str()
                .map(str::to_string)
                .or(r.session),
            success: note.is_none(),
            exit: e.exit,
            final_text: v["response"].as_str().map(str::to_string),
            note,
        })
    }
}
