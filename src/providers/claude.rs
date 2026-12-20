use super::*;

pub struct Claude;

/// `--allowedTools` below full access: the bridge, the user's listed MCP servers, skills
/// (they only load instructions) and, at `workspace+shell`, the allowed commands.
fn allowed_tools(r: &RunRequest) -> Vec<String> {
    let mut allow: Vec<String> = std::iter::once("crewup")
        .chain(r.mcp_servers.iter().map(String::as_str))
        .map(|s| format!("mcp__{s}"))
        .collect();
    allow.push("Skill".into());
    if r.permissions == Permissions::WorkspaceShell {
        allow.extend(r.shell_allow.iter().map(|x| format!("Bash({x}:*)")));
    }
    allow
}

#[async_trait]
impl Provider for Claude {
    fn id(&self) -> &'static str {
        "claude"
    }
    async fn detect(&self) -> Detected {
        version_of("claude").await
    }
    fn install_mcp(&self, project: &Path, url: &str) -> Result<()> {
        merge_mcp_json(
            &project.join(".mcp.json"),
            serde_json::json!({"type": "http", "url": url}),
        )
    }

    async fn run(&self, r: RunRequest) -> Result<RunOutcome> {
        // Without `mcp_servers`, headless runs load only the bridge (--strict-mcp-config) for fast startup
        // independent of the user's other MCP servers. With it, the user's servers load and the listed ones are allowed.
        let cfg = r.project.join(".crewup/mcp/claude.json");
        merge_mcp_json(&cfg, serde_json::json!({"type": "http", "url": r.mcp_url}))?;
        let sid = r
            .session
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let mut c = Command::new("claude");
        c.current_dir(&r.project)
            .arg("-p")
            .arg(&r.prompt)
            // stream-json writes the log while the run is going, so Ctrl+O has something to show.
            .args(["--output-format", "stream-json", "--verbose"])
            .arg("--mcp-config")
            .arg(&cfg);
        if r.mcp_servers.is_empty() {
            c.arg("--strict-mcp-config");
        }
        if let Some(m) = &r.model {
            c.args(["--model", m]);
        }
        // User-level permissions and hooks, such as those that rewrite commands, can conflict with the allowlist,
        // so user settings (and with them user plugins) load only when the user opts in.
        c.args([
            "--setting-sources",
            if r.user_settings {
                "user,project,local"
            } else {
                "project,local"
            },
        ]);
        if r.session.is_some() {
            c.args(["--resume", &sid]);
        } else {
            c.args(["--session-id", &sid]);
        }
        if r.permissions == Permissions::Full {
            c.arg("--dangerously-skip-permissions");
        } else {
            c.args(["--permission-mode", "acceptEdits", "--allowedTools"])
                .arg(allowed_tools(&r).join(","));
        }
        let e = exec(c, &r.log, r.timeout, &r.cancel).await?;
        let v = json_lines(&e.stdout)
            .filter(|v| v["type"] == "result")
            .last()
            .unwrap_or_default();
        let is_err = v["is_error"].as_bool().unwrap_or(false);
        let denials = v["permission_denials"]
            .as_array()
            .map(|a| a.len())
            .unwrap_or(0);
        let mut note = interruption(&e);
        if note.is_none() && (e.exit != 0 || is_err) {
            note = Some(format!(
                "exit code {}: {}",
                e.exit,
                v["result"]
                    .as_str()
                    .unwrap_or_else(|| e.stderr.lines().last().unwrap_or(""))
            ));
        }
        let success = note.is_none();
        // Claude can work around denials within a turn, so report them without marking the turn as failed.
        if success && denials > 0 {
            note = Some(format!(
                "Tool calls denied due to insufficient permissions: {denials}. You can grant more permissions in crewup.toml."
            ));
        }
        Ok(RunOutcome {
            session: Some(v["session_id"].as_str().unwrap_or(&sid).to_string()),
            success,
            exit: e.exit,
            note,
            usage: usage(&v),
        })
    }
}

/// `usage` and `total_cost_usd` from the `--output-format json` result.
fn usage(v: &serde_json::Value) -> crate::store::Usage {
    let u = &v["usage"];
    crate::store::Usage {
        input: int(&u["input_tokens"]) + int(&u["cache_creation_input_tokens"]),
        output: int(&u["output_tokens"]),
        cache_read: int(&u["cache_read_input_tokens"]),
        cost_usd: v["total_cost_usd"].as_f64(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(permissions: Permissions, mcp_servers: &[&str]) -> RunRequest {
        RunRequest {
            project: PathBuf::new(),
            prompt: String::new(),
            session: None,
            timeout: Duration::from_secs(1),
            permissions,
            shell_allow: vec!["git".into()],
            mcp_servers: mcp_servers.iter().map(|s| s.to_string()).collect(),
            user_settings: false,
            model: None,
            mcp_url: String::new(),
            log: PathBuf::new(),
            cancel: CancellationToken::new(),
        }
    }

    #[test]
    fn usage_is_read_from_the_result() {
        let v = serde_json::json!({"total_cost_usd": 1.5, "usage": {"input_tokens": 10,
            "cache_creation_input_tokens": 1340, "cache_read_input_tokens": 302215, "output_tokens": 710}});
        assert_eq!(
            usage(&v),
            crate::store::Usage {
                input: 1350,
                output: 710,
                cache_read: 302215,
                cost_usd: Some(1.5)
            }
        );
        assert!(usage(&serde_json::Value::Null).is_empty());
    }

    #[test]
    fn allowed_tools_include_listed_servers_and_skills() {
        assert_eq!(
            allowed_tools(&req(Permissions::Workspace, &[])),
            ["mcp__crewup", "Skill"]
        );
        assert_eq!(
            allowed_tools(&req(Permissions::WorkspaceShell, &["github", "context7"])),
            [
                "mcp__crewup",
                "mcp__github",
                "mcp__context7",
                "Skill",
                "Bash(git:*)"
            ]
        );
    }
}
