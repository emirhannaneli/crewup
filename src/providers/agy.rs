use super::*;

pub struct Agy;

/// Count denied tool calls. agy exits with code 0 and status SUCCESS even when a call is denied;
/// newer versions list them in `denied_actions`, older ones only print a line to stderr.
fn denials(v: &serde_json::Value, stderr: &str) -> Option<usize> {
    if let Some(n) = v["denied_actions"]
        .as_array()
        .map(Vec::len)
        .filter(|&n| n > 0)
    {
        return Some(n);
    }
    stderr
        .lines()
        .any(|l| {
            let l = l.to_lowercase();
            (l.contains("denied") || l.contains("rejected") || l.contains("declined"))
                && (l.contains("permission") || l.contains("tool") || l.contains("approval"))
        })
        .then_some(1)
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
        // `[models] agy` in crewup.toml, then the older CREWUP_AGY_MODEL variable, then the default.
        let model = r
            .model
            .clone()
            .or_else(|| std::env::var("CREWUP_AGY_MODEL").ok())
            .unwrap_or_else(|| "gemini-4-neon-medium".into());
        let mut c = Command::new("agy");
        c.current_dir(&r.project)
            .arg("-p")
            .arg(&r.prompt)
            .args(["--output-format", "stream-json", "--model", &model])
            .arg("--print-timeout")
            .arg(format!("{}s", r.timeout.as_secs()));
        if let Some(s) = &r.session {
            c.args(["--conversation", s]);
        }
        // Pass permissions via --settings for each run to preserve the user's global settings.
        let mut allow: Vec<String> = std::iter::once("crewup")
            .chain(r.mcp_servers.iter().map(String::as_str))
            .map(|s| format!("mcp({s}/*)"))
            .collect();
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
        // stream-json fills the log during the run; the last `result` event holds what `json` printed.
        let v = json_lines(&e.stdout)
            .filter(|v| v["event"] == "result")
            .last()
            .map_or(serde_json::Value::Null, |v| v["result"].clone());
        let ok_status = v["status"].as_str() == Some("SUCCESS");
        let mut note = interruption(&e);
        if note.is_none() && (e.exit != 0 || !ok_status) {
            note = Some(format!("exit code {}, status {}", e.exit, v["status"]));
        }
        let success = note.is_none();
        // A denied tool call is a permission gap, not an agent failure; counting it as one would
        // degrade agy whenever it tries a command outside `shell_allow`. Report it like claude does.
        if success {
            note = denials(&v, &e.stderr).map(|n| {
                format!("Tool calls denied due to insufficient permissions: {n}. You can grant more permissions in crewup.toml.")
            });
        }
        Ok(RunOutcome {
            session: v["conversation_id"]
                .as_str()
                .map(str::to_string)
                .or(r.session),
            success,
            exit: e.exit,
            note,
            usage: usage(&v),
        })
    }
}

/// `usage` from the JSON result. `output_tokens` already includes thinking tokens; agy reports no price.
fn usage(v: &serde_json::Value) -> crate::store::Usage {
    let u = &v["usage"];
    crate::store::Usage {
        input: int(&u["input_tokens"]),
        output: int(&u["output_tokens"]),
        cache_read: int(&u["cache_read_tokens"]),
        cost_usd: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_is_read_from_the_result() {
        let v = serde_json::json!({"status": "SUCCESS", "usage": {"input_tokens": 68123,
            "output_tokens": 5869, "thinking_tokens": 4196, "cache_read_tokens": 543299, "total_tokens": 73992}});
        let u = usage(&v);
        assert_eq!(
            (u.input, u.output, u.cache_read, u.cost_usd),
            (68123, 5869, 543299, None)
        );
    }

    #[test]
    fn denied_actions_are_counted_from_json_then_stderr() {
        let v = serde_json::json!({"status": "SUCCESS", "denied_actions": [{"action": "command"}, {"action": "command"}]});
        assert_eq!(denials(&v, ""), Some(2));
        let err = "jetski: no output produced — a tool required the \"command\" permission that headless mode cannot prompt for, so it was auto-denied.";
        assert_eq!(denials(&serde_json::json!({}), err), Some(1));
        assert_eq!(
            denials(&serde_json::json!({"denied_actions": []}), "all good"),
            None
        );
    }
}
