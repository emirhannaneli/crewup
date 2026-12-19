//! MCP köprüsü: çağıranın kimliği adresten (/mcp/<belirteç>/<ajan>) gelir.
use crate::store::{AGENTS, Store};
use rmcp::{
    ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{ServerCapabilities, ServerConfig},
    schemars, tool, tool_handler, tool_router,
};
use serde::Deserialize;
use std::sync::Arc;

#[derive(Clone)]
pub struct Bridge {
    agent: String,
    store: Arc<Store>,
    tool_router: ToolRouter<Self>,
}

impl Bridge {
    pub fn new(agent: &str, store: Arc<Store>) -> Self {
        Self {
            agent: agent.into(),
            store,
            tool_router: Self::tool_router(),
        }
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
    /// Topic numarası
    topic: i64,
    /// Yalnızca bu mesaj numarasından sonrakiler
    since: Option<i64>,
}
#[derive(Deserialize, schemars::JsonSchema)]
struct Post {
    topic: i64,
    body: String,
    /// ajan adı (claude|codex|agy), "all" ya da "human"; boşsa all
    to: Option<String>,
}
#[derive(Deserialize, schemars::JsonSchema)]
struct TaskCreate {
    topic: i64,
    title: String,
    detail: Option<String>,
    /// atanacak ajan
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
    /// dosya yolları ya da `dir/**` önekleri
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
    #[tool(description = "Okunmamış mesajı olan topic'leri ve sayılarını döner.")]
    fn inbox(&self) -> Result<String, String> {
        let rows = e(self.store.inbox(&self.agent))?;
        Ok(js(&rows
            .iter()
            .map(|(id, t, n)| serde_json::json!({"topic": id, "title": t, "unread": n}))
            .collect::<Vec<_>>()))
    }
    #[tool(
        description = "Topic'in mesajlarını, işlerini ve kilitlerini döner; okunanları okundu sayar."
    )]
    fn topic_read(&self, Parameters(p): Parameters<TopicRead>) -> Result<String, String> {
        let (t, m, tasks, locks) = e(self.store.topic_read(&self.agent, p.topic, p.since))?;
        Ok(js(
            &serde_json::json!({"topic": t, "messages": m, "tasks": tasks, "locks": locks}),
        ))
    }
    #[tool(description = "Topic'e mesaj yazar. `to`: ajan adı, 'all' ya da 'human'; boşsa 'all'.")]
    fn post(&self, Parameters(p): Parameters<Post>) -> Result<String, String> {
        let to = p.to.unwrap_or_else(|| "all".into());
        if to != "all" && to != "human" && !AGENTS.contains(&to.as_str()) {
            return Err(format!("bilinmeyen alıcı: {to}"));
        }
        let id = e(self.store.post(p.topic, &self.agent, &to, &p.body))?;
        Ok(format!("mesaj {id} yazıldı"))
    }
    #[tool(description = "İş açar; assignee verilirse o ajan uyandırılır.")]
    fn task_create(&self, Parameters(p): Parameters<TaskCreate>) -> Result<String, String> {
        if let Some(a) = &p.assignee {
            if !AGENTS.contains(&a.as_str()) {
                return Err(format!("bilinmeyen ajan: {a}"));
            }
        }
        let id = e(self.store.task_create(
            p.topic,
            &self.agent,
            &p.title,
            p.detail.as_deref().unwrap_or(""),
            p.assignee.as_deref(),
        ))?;
        Ok(format!("iş {id} açıldı"))
    }
    #[tool(description = "İşi sahiplenir; başkası aldıysa reddedilir.")]
    fn task_claim(&self, Parameters(p): Parameters<TaskClaim>) -> Result<String, String> {
        e(self.store.task_claim(p.task, &self.agent))?;
        Ok("iş senin".into())
    }
    #[tool(description = "İş durumunu günceller: in_progress, review, done, blocked.")]
    fn task_update(&self, Parameters(p): Parameters<TaskUpdate>) -> Result<String, String> {
        e(self
            .store
            .task_update(p.task, &self.agent, &p.status, p.note.as_deref()))?;
        Ok("güncellendi".into())
    }
    #[tool(
        description = "Dosya ya da `dir/**` kilidi alır. Başkasında kilitliyse kimde olduğunu söyleyip reddeder. Kilit bildirimseldir: dosya sistemini kilitlemez."
    )]
    fn lock_files(&self, Parameters(p): Parameters<LockFiles>) -> Result<String, String> {
        e(self.store.lock_files(p.topic, &self.agent, &p.paths))?;
        Ok("kilitlendi".into())
    }
    #[tool(description = "Kendi kilitlerini bırakır.")]
    fn unlock_files(&self, Parameters(p): Parameters<UnlockFiles>) -> Result<String, String> {
        let n = e(self.store.unlock_files(&self.agent, &p.paths))?;
        Ok(format!("{n} kilit bırakıldı"))
    }
    #[tool(
        description = "Karar kullanıcıya aitse sorar; topic bekleme durumuna geçer ve döngü durur."
    )]
    fn ask_human(&self, Parameters(p): Parameters<AskHuman>) -> Result<String, String> {
        e(self.store.ask_human(p.topic, &self.agent, &p.question))?;
        Ok("soru kullanıcıya iletildi; çalışmayı bitir".into())
    }
    #[tool(description = "Yalnızca lider: topic'i özetle kapatır.")]
    fn topic_done(&self, Parameters(p): Parameters<TopicDone>) -> Result<String, String> {
        e(self.store.topic_done(p.topic, &self.agent, &p.summary))?;
        Ok("topic kapatıldı".into())
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Bridge {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }
}
