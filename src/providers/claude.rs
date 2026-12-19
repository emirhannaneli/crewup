use super::*;

pub struct Claude;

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
        // Başsız çalıştırma yalnızca köprüyü yükler (--strict-mcp-config): hızlı ve kullanıcının diğer MCP'lerinden bağımsız.
        let cfg = r.project.join(".crewdeck/mcp/claude.json");
        merge_mcp_json(&cfg, serde_json::json!({"type": "http", "url": r.mcp_url}))?;
        let sid = r
            .session
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let mut c = Command::new("claude");
        c.current_dir(&r.project)
            .arg("-p")
            .arg(&r.prompt)
            .args(["--output-format", "json"])
            .arg("--mcp-config")
            .arg(&cfg)
            .arg("--strict-mcp-config")
            // Kullanıcı düzeyindeki hook ve izinler (komutu yeniden yazan hook gibi) izin listesiyle çakışır.
            .args(["--setting-sources", "project,local"]);
        if r.session.is_some() {
            c.args(["--resume", &sid]);
        } else {
            c.args(["--session-id", &sid]);
        }
        match r.permissions {
            Permissions::Workspace => {
                c.args([
                    "--permission-mode",
                    "acceptEdits",
                    "--allowedTools",
                    "mcp__crewdeck",
                ]);
            }
            Permissions::WorkspaceShell => {
                let mut allow = vec!["mcp__crewdeck".to_string()];
                allow.extend(r.shell_allow.iter().map(|x| format!("Bash({x}:*)")));
                c.args(["--permission-mode", "acceptEdits", "--allowedTools"])
                    .arg(allow.join(","));
            }
            Permissions::Full => {
                c.arg("--dangerously-skip-permissions");
            }
        }
        let e = exec(c, &r.log, r.timeout, &r.cancel).await?;
        let v: serde_json::Value = serde_json::from_str(e.stdout.trim()).unwrap_or_default();
        let is_err = v["is_error"].as_bool().unwrap_or(false);
        let denials = v["permission_denials"]
            .as_array()
            .map(|a| a.len())
            .unwrap_or(0);
        let mut note = interruption(&e);
        if note.is_none() && (e.exit != 0 || is_err) {
            note = Some(format!(
                "çıkış {}: {}",
                e.exit,
                v["result"]
                    .as_str()
                    .unwrap_or_else(|| e.stderr.lines().last().unwrap_or(""))
            ));
        }
        let success = note.is_none();
        // Claude'da ret, tur içinde ajanın başka yoldan çözebildiği bir kısıttır: tur başarısız sayılmaz, yalnızca bildirilir.
        if success && denials > 0 {
            note = Some(format!(
                "{denials} araç çağrısı izin nedeniyle reddedildi (izin düzeyini crewdeck.toml'dan genişletebilirsin)"
            ));
        }
        Ok(RunOutcome {
            session: Some(v["session_id"].as_str().unwrap_or(&sid).to_string()),
            success,
            exit: e.exit,
            final_text: v["result"].as_str().map(str::to_string),
            note,
        })
    }
}
