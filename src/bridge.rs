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
