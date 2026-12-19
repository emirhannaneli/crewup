//! The MCP bridge identifies the caller by URL (/mcp/<token>/<agent>).
use crate::store::{Store, normalize_lock_path};
use rmcp::{
    ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{ServerCapabilities, ServerConfig},
    schemars, tool, tool_handler, tool_router,
};
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone)]
pub struct Bridge {
    agent: String,
    store: Arc<Store>,
    /// Project root, used to make lock paths project-relative.
    root: Arc<PathBuf>,
    /// Agents enabled in crewup.toml; messages and tasks can only go to them.
    crew: Arc<Vec<&'static str>>,
    tool_router: ToolRouter<Self>,
}

impl Bridge {
    pub fn new(
        agent: &str,
        store: Arc<Store>,
        root: Arc<PathBuf>,
        crew: Arc<Vec<&'static str>>,
    ) -> Self {
        Self {
            agent: agent.into(),
            store,
            root,
            crew,
            tool_router: Self::tool_router(),
        }
    }
    fn check_member(&self, a: &str) -> Result<(), String> {
        if self.crew.contains(&a) {
            Ok(())
        } else {
            Err(format!(
                "'{a}' is not in this crew (agents: {})",
                self.crew.join(", ")
            ))
        }
    }
    fn lock_paths(&self, paths: &[String]) -> Result<Vec<String>, String> {
        paths
            .iter()
            .map(|p| e(normalize_lock_path(p, &self.root)))
            .collect()
    }
}

fn js<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}
fn e<T>(r: anyhow::Result<T>) -> Result<T, String> {
    r.map_err(|e| format!("{e:#}"))
}

#[derive(Deserialize, schemars::JsonSchema)]
struct TopicRead {
    /// Topic ID
    topic: i64,
    /// Return only messages after this message ID. Defaults to your last read in a resumed session; pass 0 for the full history.
    since: Option<i64>,
}
#[derive(Deserialize, schemars::JsonSchema)]
struct Post {
    topic: i64,
    body: String,
    /// Agent name (claude|codex|agy), "all" or "human". Defaults to "all".
    to: Option<String>,
}
#[derive(Deserialize, schemars::JsonSchema)]
struct TaskCreate {
    topic: i64,
    title: String,
    detail: Option<String>,
    /// Agent to assign the task to
    assignee: Option<String>,
}
#[derive(Deserialize, schemars::JsonSchema)]
struct TaskClaim {
    task: i64,
}
#[derive(Deserialize, schemars::JsonSchema)]
struct TaskUpdate {
    task: i64,
    /// in_progress | review | done | blocked
    status: String,
    note: Option<String>,
}
#[derive(Deserialize, schemars::JsonSchema)]
struct LockFiles {
    topic: i64,
    /// File paths or directory prefixes such as `dir/**`
    paths: Vec<String>,
}
#[derive(Deserialize, schemars::JsonSchema)]
struct UnlockFiles {
    paths: Vec<String>,
}
#[derive(Deserialize, schemars::JsonSchema)]
struct AskHuman {
    topic: i64,
    question: String,
}
#[derive(Deserialize, schemars::JsonSchema)]
struct TopicDone {
    topic: i64,
    summary: String,
}

#[tool_router]
impl Bridge {
    #[tool(description = "List topics with unread messages and the unread count for each.")]
    fn inbox(&self) -> Result<String, String> {
        let rows = e(self.store.inbox(&self.agent))?;
        Ok(js(&rows
            .iter()
            .map(|(id, t, n)| serde_json::json!({"topic": id, "title": t, "unread": n}))
            .collect::<Vec<_>>()))
    }
    #[tool(
        description = "Return the topic's new messages, tasks and locks, and mark the returned messages as read. `earlier` counts older messages left out; pass since=0 to read them."
    )]
    fn topic_read(&self, Parameters(p): Parameters<TopicRead>) -> Result<String, String> {
        Ok(js(&e(self.store.topic_read(
            &self.agent,
            p.topic,
            p.since,
        ))?))
    }
    #[tool(
        description = "Post a message to a topic. Set `to` to an agent name, 'all' or 'human'. Defaults to 'all'."
    )]
    fn post(&self, Parameters(p): Parameters<Post>) -> Result<String, String> {
        let to = p.to.unwrap_or_else(|| "all".into());
        if to != "all" && to != "human" {
            self.check_member(&to)?;
        }
        let id = e(self.store.post(p.topic, &self.agent, &to, &p.body))?;
        Ok(format!("posted message {id}"))
    }
    #[tool(description = "Create a task and wake the assigned agent, if any.")]
    fn task_create(&self, Parameters(p): Parameters<TaskCreate>) -> Result<String, String> {
        if let Some(a) = &p.assignee {
            self.check_member(a)?;
        }
        let id = e(self.store.task_create(
            p.topic,
            &self.agent,
            &p.title,
            p.detail.as_deref().unwrap_or(""),
            p.assignee.as_deref(),
        ))?;
        Ok(format!("created task {id}"))
    }
    #[tool(description = "Claim a task. Fails if another agent has already claimed it.")]
    fn task_claim(&self, Parameters(p): Parameters<TaskClaim>) -> Result<String, String> {
        e(self.store.task_claim(p.task, &self.agent))?;
        Ok("task claimed".into())
    }
    #[tool(description = "Set the task status to in_progress, review, done or blocked.")]
    fn task_update(&self, Parameters(p): Parameters<TaskUpdate>) -> Result<String, String> {
        e(self
            .store
            .task_update(p.task, &self.agent, &p.status, p.note.as_deref()))?;
        Ok("task updated".into())
    }
    #[tool(
        description = "Lock files or a directory (`dir/**`). If another agent holds a conflicting lock, the request fails and identifies the owner. Locks are advisory and do not prevent filesystem changes. Paths are stored relative to the project root. Your locks in a topic are released when your run ends."
    )]
    fn lock_files(&self, Parameters(p): Parameters<LockFiles>) -> Result<String, String> {
        let paths = self.lock_paths(&p.paths)?;
        e(self.store.lock_files(p.topic, &self.agent, &paths))?;
        Ok("lock acquired".into())
    }
    #[tool(description = "Release your own locks.")]
    fn unlock_files(&self, Parameters(p): Parameters<UnlockFiles>) -> Result<String, String> {
        let paths = self.lock_paths(&p.paths)?;
        let n = e(self.store.unlock_files(&self.agent, &paths))?;
        Ok(format!("locks released: {n}"))
    }
    #[tool(
        description = "Ask the user for a decision. The topic enters the waiting state and the loop pauses. Make the question self-contained and put each choice on its own numbered line (\"1. ...\"); the UI shows them as options. This replaces the run's closing post."
    )]
    fn ask_human(&self, Parameters(p): Parameters<AskHuman>) -> Result<String, String> {
        e(self.store.ask_human(p.topic, &self.agent, &p.question))?;
        Ok("question sent to the user. End this run now; do not post again.".into())
    }
    #[tool(description = "Close the topic with a summary. Only the lead can do this.")]
    fn topic_done(&self, Parameters(p): Parameters<TopicDone>) -> Result<String, String> {
        e(self.store.topic_done(p.topic, &self.agent, &p.summary))?;
        Ok("topic closed".into())
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Bridge {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }
}

/// End to end over HTTP: the real router, MCP session handshake and tool calls, as an agent's CLI does it.
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_util::sync::CancellationToken;

    struct Reply {
        status: u16,
        session: Option<String>,
        body: Option<Value>,
    }

    /// One JSON-RPC message over a fresh connection. Handles JSON, SSE and chunked bodies.
    async fn send(port: u16, path: &str, session: Option<&str>, msg: Value) -> Reply {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let b = msg.to_string();
        let sid = session
            .map(|s| format!("Mcp-Session-Id: {s}\r\n"))
            .unwrap_or_default();
        s.write_all(format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\n{sid}Content-Length: {}\r\n\r\n{b}", b.len()).as_bytes()).await.unwrap();
        let mut raw = String::new();
        s.read_to_string(&mut raw).await.unwrap();
        let (head, mut body) = raw.split_once("\r\n\r\n").unwrap();
        let head = head.to_ascii_lowercase();
        let status = head[9..12].parse().unwrap();
        let header = |name: &str| {
            raw.split("\r\n\r\n").next().unwrap().lines().find_map(|l| {
                let (k, v) = l.split_once(':')?;
                (k.trim().eq_ignore_ascii_case(name)).then(|| v.trim().to_string())
            })
        };
        let dechunked;
        if head.contains("transfer-encoding: chunked") {
            let mut out = String::new();
            let mut rest = body;
            while let Some((size, tail)) = rest.split_once("\r\n") {
                let n = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
                if n == 0 {
                    break;
                }
                out.push_str(&tail[..n]);
                rest = &tail[n + 2..];
            }
            dechunked = out;
            body = &dechunked;
        }
        let parsed = body
            .lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .filter_map(|d| serde_json::from_str::<Value>(d.trim()).ok())
            .find(|v| v.get("id").is_some())
            .or_else(|| serde_json::from_str(body.trim()).ok());
        Reply {
            status,
            session: header("mcp-session-id"),
            body: parsed,
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn agents_use_the_bridge_over_http() {
        let store = Arc::new(Store::memory());
        let t = store.create_topic("x", "claude", 30).unwrap();
        let root = std::path::Path::new("/work/proj");
        let ct = CancellationToken::new();
        let app = crate::server::mcp_router(store.clone(), root, &["claude", "codex"], "tok", &ct);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let c2 = ct.clone();
        tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async move { c2.cancelled_owned().await })
                .await
                .unwrap();
        });
        let path = "/mcp/tok/codex";

        // A wrong token finds nothing.
        let r = send(port, "/mcp/nope/codex", None, json!({})).await;
        assert_eq!(r.status, 404);

        let init = send(port, path, None, json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}})).await;
        assert_eq!(init.status, 200, "{:?}", init.body);
        let sid = init.session.expect("session id");
        let sid = Some(sid.as_str());
        let r = send(
            port,
            path,
            sid,
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        )
        .await;
        assert!(r.status == 202 || r.status == 200, "{}", r.status);

        let mut id = 1;
        let mut call = async |name: &str, args: Value| {
            id += 1;
            let r = send(
                port,
                path,
                sid,
                json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": {"name": name, "arguments": args}}),
            )
            .await;
            let res = r.body.unwrap()["result"].clone();
            let text = res["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            (res["isError"].as_bool().unwrap_or(false), text)
        };

        let tools = send(
            port,
            path,
            sid,
            json!({"jsonrpc": "2.0", "id": 99, "method": "tools/list"}),
        )
        .await;
        let names: Vec<String> = tools.body.unwrap()["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        for n in [
            "inbox",
            "topic_read",
            "post",
            "task_create",
            "lock_files",
            "ask_human",
            "topic_done",
        ] {
            assert!(names.iter().any(|x| x == n), "missing tool {n}: {names:?}");
        }

        // The URL decides who is speaking.
        let (err, text) = call("post", json!({"topic": t, "body": "hi", "to": "claude"})).await;
        assert!(!err && text.starts_with("posted message"), "{text}");
        let m = store.messages(t, 0).unwrap().pop().unwrap();
        assert_eq!(
            (m.sender.as_str(), m.recipient.as_str()),
            ("codex", "claude")
        );

        // agy is not in this crew.
        let (err, text) = call("post", json!({"topic": t, "body": "hi", "to": "agy"})).await;
        assert!(err && text.contains("not in this crew"), "{text}");

        // Lock paths are stored relative to the project root.
        let (err, _) = call(
            "lock_files",
            json!({"topic": t, "paths": ["/work/proj/src/./a.rs"]}),
        )
        .await;
        assert!(!err);
        assert_eq!(store.locks(Some(t)).unwrap()[0].path, "src/a.rs");
        let (err, text) = call("lock_files", json!({"topic": t, "paths": ["/etc/passwd"]})).await;
        assert!(err && text.contains("outside the project"), "{text}");

        // Only the lead may close the topic.
        let (err, text) = call("topic_done", json!({"topic": t, "summary": "done"})).await;
        assert!(err && text.contains("only the lead"), "{text}");
        ct.cancel();
    }
}
