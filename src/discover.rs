//! Find the skills and MCP servers the agents have configured, so the TUI can offer them, and
//! write the `mcp_servers` choice back to `crewup.toml`.
use crate::config::valid_server_name;
use anyhow::{Context, Result};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// A skill: a directory with a `SKILL.md`.
#[derive(Clone, Debug, PartialEq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    /// The `SKILL.md`, relative to the project when it lives there.
    pub path: PathBuf,
}

/// Project skills first, then user skills; the first skill with a name wins.
pub fn skills(root: &Path, home: Option<&Path>) -> Vec<Skill> {
    let mut dirs = vec![root.join(".claude/skills"), root.join(".agents/skills")];
    if let Some(h) = home {
        dirs.extend([
            h.join(".claude/skills"),
            h.join(".agents/skills"),
            h.join(".codex/skills"),
        ]);
    }
    let mut out: Vec<Skill> = vec![];
    for d in dirs {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        let mut found: Vec<Skill> = entries
            .flatten()
            .filter_map(|e| {
                let file = e.path().join("SKILL.md");
                let text = std::fs::read_to_string(&file).ok()?;
                let (name, description) = front_matter(&text);
                let name = name.unwrap_or_else(|| e.file_name().to_string_lossy().into_owned());
                Some(Skill {
                    name,
                    description: description.unwrap_or_default(),
                    path: file
                        .strip_prefix(root)
                        .map(Path::to_path_buf)
                        .unwrap_or(file),
                })
            })
            .filter(|s| {
                s.name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_:.".contains(c))
            })
            .collect();
        found.sort_by(|a, b| a.name.cmp(&b.name));
        for s in found {
            if !out.iter().any(|o| o.name == s.name) {
                out.push(s);
            }
        }
    }
    out
}

/// `name` and `description` from a `---` front matter block.
fn front_matter(text: &str) -> (Option<String>, Option<String>) {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return (None, None);
    }
    let (mut name, mut desc) = (None, None);
    for l in lines.take_while(|l| l.trim() != "---") {
        let Some((k, v)) = l.split_once(':') else {
            continue;
        };
        let v = v.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
        match k.trim() {
            "name" if !v.is_empty() => name = Some(v),
            "description" if !v.is_empty() => desc = Some(v),
            _ => {}
        }
    }
    (name, desc)
}

/// An MCP server configured for at least one agent.
#[derive(Clone, Debug, PartialEq)]
pub struct McpServer {
    pub name: String,
    /// The agents whose settings define it.
    pub agents: Vec<&'static str>,
}

/// MCP servers from Claude (`~/.claude.json`, `.mcp.json`), Codex (`~/.codex/config.toml`) and
/// Antigravity (`.agents/mcp_config.json`, `~/.gemini/antigravity/mcp_config.json`), by name.
/// The crewup bridge and names crewup cannot pass on safely are left out.
pub fn mcp_servers(root: &Path, home: Option<&Path>) -> Vec<McpServer> {
    let mut found: BTreeMap<String, Vec<&'static str>> = BTreeMap::new();
    let mut add = |agent: &'static str, names: Vec<String>| {
        for n in names {
            let e = found.entry(n).or_default();
            if !e.contains(&agent) {
                e.push(agent);
            }
        }
    };
    add(
        "claude",
        json_keys(&root.join(".mcp.json"), &["mcpServers"]),
    );
    add(
        "agy",
        json_keys(&root.join(".agents/mcp_config.json"), &["mcpServers"]),
    );
    if let Some(h) = home {
        let user = h.join(".claude.json");
        add("claude", json_keys(&user, &["mcpServers"]));
        let key = root.to_string_lossy();
        add(
            "claude",
            json_keys(&user, &["projects", &key, "mcpServers"]),
        );
        let codex = std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| h.join(".codex"));
        add(
            "codex",
            toml_keys(&codex.join("config.toml"), "mcp_servers"),
        );
        add(
            "agy",
            json_keys(
                &h.join(".gemini/antigravity/mcp_config.json"),
                &["mcpServers"],
            ),
        );
    }
    found
        .into_iter()
        .filter(|(n, _)| valid_server_name(n))
        .map(|(name, agents)| McpServer { name, agents })
        .collect()
}

fn json_keys(path: &Path, at: &[&str]) -> Vec<String> {
    let Some(mut v) = std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
    else {
        return vec![];
    };
    for k in at {
        v = v[*k].take();
    }
    v.as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default()
}

fn toml_keys(path: &Path, table: &str) -> Vec<String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| s.parse::<toml::Table>().ok())
        .and_then(|t| {
            t.get(table)?
                .as_table()
                .map(|t| t.keys().cloned().collect())
        })
        .unwrap_or_default()
}

/// Replace the top-level `mcp_servers` list in `crewup.toml`, keeping the rest of the file as written.
pub fn set_mcp_servers(path: &Path, servers: &[String]) -> Result<()> {
    let old = std::fs::read_to_string(path).unwrap_or_default();
    let list: Vec<String> = servers.iter().map(|s| format!("{s:?}")).collect();
    let line = format!("mcp_servers = [{}]", list.join(", "));
    let new = replace_key(&old, "mcp_servers", &line);
    // Never write a file crewup could not read back.
    let cfg: crate::config::Config =
        toml::from_str(&new).with_context(|| format!("could not update {}", path.display()))?;
    anyhow::ensure!(
        cfg.mcp_servers == servers,
        "could not update {}",
        path.display()
    );
    std::fs::write(path, new).with_context(|| format!("could not write {}", path.display()))
}

/// `text` with the top-level `key = ...` (which may span lines, like a list) replaced by `line`,
/// or with `line` added before the first table when the key is missing.
fn replace_key(text: &str, key: &str, line: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let is_key = |l: &str| {
        l.strip_prefix(key)
            .is_some_and(|r| r.trim_start().starts_with('='))
    };
    let first_table = lines
        .iter()
        .position(|l| l.trim_start().starts_with('['))
        .unwrap_or(lines.len());
    let mut out: Vec<String> = vec![];
    match lines[..first_table].iter().position(|l| is_key(l)) {
        Some(i) => {
            // A list may continue on the next lines until its brackets balance.
            let mut depth = 0i32;
            let mut end = i;
            for (j, l) in lines.iter().enumerate().skip(i) {
                let code = l.split('#').next().unwrap_or("");
                depth += code.matches('[').count() as i32 - code.matches(']').count() as i32;
                end = j;
                if depth <= 0 {
                    break;
                }
            }
            out.extend(lines[..i].iter().map(|s| s.to_string()));
            out.push(line.to_string());
            out.extend(lines[end + 1..].iter().map(|s| s.to_string()));
        }
        None => {
            out.extend(lines[..first_table].iter().map(|s| s.to_string()));
            out.push(line.to_string());
            out.extend(lines[first_table..].iter().map(|s| s.to_string()));
        }
    }
    out.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("crewup-discover-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn write(p: PathBuf, s: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    }

    #[test]
    fn skills_come_from_project_and_home() {
        let (root, home) = (tmp("skills-root"), tmp("skills-home"));
        write(
            root.join(".claude/skills/review/SKILL.md"),
            "---\nname: review\ndescription: \"Review the diff\"\n---\nbody",
        );
        write(
            root.join(".agents/skills/review/SKILL.md"),
            "---\nname: review\n---\n",
        );
        write(
            home.join(".claude/skills/deploy/SKILL.md"),
            "no front matter",
        );
        write(home.join(".claude/skills/empty/README.md"), "not a skill");
        let s = skills(&root, Some(&home));
        let names: Vec<&str> = s.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["review", "deploy"]);
        assert_eq!(s[0].description, "Review the diff");
        assert_eq!(s[0].path, Path::new(".claude/skills/review/SKILL.md"));
        assert!(s[1].path.is_absolute());
        assert_eq!(skills(&root, None).len(), 1);
    }

    #[test]
    fn mcp_servers_merge_every_agent() {
        let (root, home) = (tmp("mcp-root"), tmp("mcp-home"));
        write(
            root.join(".mcp.json"),
            r#"{"mcpServers":{"crewup":{},"github":{}}}"#,
        );
        write(
            home.join(".claude.json"),
            &format!(
                r#"{{"mcpServers":{{"context7":{{}}}},"projects":{{"{}":{{"mcpServers":{{"db":{{}}}}}}}}}}"#,
                root.display()
            ),
        );
        write(
            home.join(".codex/config.toml"),
            "[mcp_servers.github]\ncommand = \"x\"\n[mcp_servers.crewup]\nurl = \"y\"\n[mcp_servers.\"bad name\"]\n",
        );
        write(
            root.join(".agents/mcp_config.json"),
            r#"{"mcpServers":{"crewup":{},"github":{}}}"#,
        );
        // CODEX_HOME would redirect the Codex lookup; tests run without it.
        if std::env::var_os("CODEX_HOME").is_some() {
            return;
        }
        let m = mcp_servers(&root, Some(&home));
        let got: Vec<(&str, Vec<&str>)> = m
            .iter()
            .map(|s| (s.name.as_str(), s.agents.clone()))
            .collect();
        assert_eq!(
            got,
            [
                ("context7", vec!["claude"]),
                ("db", vec!["claude"]),
                ("github", vec!["claude", "agy", "codex"]),
            ]
        );
    }

    #[test]
    fn set_mcp_servers_keeps_the_rest_of_the_file() {
        let d = tmp("set");
        let f = d.join("crewup.toml");
        std::fs::write(
            &f,
            "lead = \"claude\"\nmcp_servers = [\n    \"a\",\n    \"b\", # old\n]\nbudget = 5\n\n[models]\nclaude = \"opus\"\n",
        )
        .unwrap();
        set_mcp_servers(&f, &["github".into()]).unwrap();
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            "lead = \"claude\"\nmcp_servers = [\"github\"]\nbudget = 5\n\n[models]\nclaude = \"opus\"\n"
        );
        // A file without the key gets it before the first table.
        std::fs::write(&f, "lead = \"claude\"\n# models\n[models]\n").unwrap();
        set_mcp_servers(&f, &["x".into(), "y".into()]).unwrap();
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            "lead = \"claude\"\n# models\nmcp_servers = [\"x\", \"y\"]\n[models]\n"
        );
        set_mcp_servers(&f, &[]).unwrap();
        assert!(
            std::fs::read_to_string(&f)
                .unwrap()
                .contains("mcp_servers = []\n")
        );
    }
}
