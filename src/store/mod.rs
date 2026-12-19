//! SQLite state store. Persistent state determines which agents to wake and which messages have been read.
use anyhow::{Result, bail};
use rusqlite::types::{Assign, FromSql, FromSqlError, FromSqlResult, ToSql, ValueRef};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::path::Path;
use std::sync::Mutex;

pub const AGENTS: [&str; 3] = ["claude", "codex", "agy"];

/// A status stored as text in SQLite and serialized under the same name in JSON.
macro_rules! string_enum {
    ($(#[$m:meta])* $name:ident { $($v:ident = $s:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name { $(#[serde(rename = $s)] $v),+ }
        impl $name {
            pub fn as_str(self) -> &'static str { match self { $(Self::$v => $s),+ } }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(self.as_str()) }
        }
        impl ToSql for $name {
            fn to_sql(&self, a: Assign) -> rusqlite::Result<()> { self.as_str().to_sql(a) }
        }
        impl FromSql for $name {
            fn column_result(v: ValueRef<'_>) -> FromSqlResult<Self> {
                match v.as_str()? {
                    $($s => Ok(Self::$v),)+
                    other => Err(FromSqlError::Other(format!("unknown {}: {other}", stringify!($name)).into())),
                }
            }
        }
    };
}

string_enum! {
    /// Lifecycle of a topic.
    TopicStatus {
        Open = "open",
        WaitingHuman = "waiting_human",
        Done = "done",
        Stopped = "stopped",
        BudgetExhausted = "budget_exhausted",
    }
}
string_enum! {
    /// Whether an agent can be woken.
    AgentStatus {
        Idle = "idle",
        Running = "running",
        Degraded = "degraded",
    }
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS agents(id TEXT PRIMARY KEY, provider TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'idle',
  failures INTEGER NOT NULL DEFAULT 0, nomsg INTEGER NOT NULL DEFAULT 0, reason TEXT);
CREATE TABLE IF NOT EXISTS topics(id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, lead TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'open', budget INTEGER NOT NULL, spent INTEGER NOT NULL DEFAULT 0,
  idle_nudged INTEGER NOT NULL DEFAULT 0, created INTEGER NOT NULL DEFAULT (unixepoch()),
  budget_usd REAL, budget_tokens INTEGER);
CREATE TABLE IF NOT EXISTS messages(id INTEGER PRIMARY KEY AUTOINCREMENT, topic INTEGER NOT NULL, sender TEXT NOT NULL,
  recipient TEXT NOT NULL, body TEXT NOT NULL, ts INTEGER NOT NULL DEFAULT (unixepoch()),
  question INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS messages_topic ON messages(topic, id);
CREATE TABLE IF NOT EXISTS reads(agent TEXT NOT NULL, topic INTEGER NOT NULL, last_read INTEGER NOT NULL DEFAULT 0,
  nudged INTEGER NOT NULL DEFAULT 0, nomsg INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(agent, topic));
CREATE TABLE IF NOT EXISTS tasks(id INTEGER PRIMARY KEY AUTOINCREMENT, topic INTEGER NOT NULL, title TEXT NOT NULL,
  detail TEXT NOT NULL DEFAULT '', creator TEXT NOT NULL, owner TEXT, status TEXT NOT NULL DEFAULT 'open');
CREATE TABLE IF NOT EXISTS locks(path TEXT PRIMARY KEY, topic INTEGER NOT NULL, owner TEXT NOT NULL,
  ts INTEGER NOT NULL DEFAULT (unixepoch()));
CREATE TABLE IF NOT EXISTS sessions(topic INTEGER NOT NULL, agent TEXT NOT NULL, session_id TEXT NOT NULL,
  PRIMARY KEY(topic, agent));
CREATE TABLE IF NOT EXISTS runs(id INTEGER PRIMARY KEY AUTOINCREMENT, topic INTEGER NOT NULL, agent TEXT NOT NULL,
  started INTEGER NOT NULL DEFAULT (unixepoch()), ended INTEGER, exit INTEGER, trigger_msg INTEGER, log TEXT, nudged_before INTEGER NOT NULL DEFAULT 0,
  tokens_in INTEGER, tokens_out INTEGER, tokens_cache INTEGER, cost_usd REAL);
";

/// Token use and cost reported by an agent's CLI for one or more runs.
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Usage {
    /// Prompt tokens not served from the cache (including cache writes).
    pub input: i64,
    pub output: i64,
    /// Prompt tokens read from the cache.
    pub cache_read: i64,
    /// Only Claude reports a price; None when no run reported one.
    pub cost_usd: Option<f64>,
}
/// Compact form for the UI: `305.2k tok · $1.57`, or without the price when none was reported.
impl std::fmt::Display for Usage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let n = self.tokens();
        if n < 1_000 {
            write!(f, "{n} tok")?;
        } else if n < 1_000_000 {
            write!(f, "{:.1}k tok", n as f64 / 1e3)?;
        } else {
            write!(f, "{:.1}M tok", n as f64 / 1e6)?;
        }
        if let Some(c) = self.cost_usd {
            write!(f, " · ${c:.2}")?;
        }
        Ok(())
    }
}
impl Usage {
    /// Sum of several agents' use, e.g. for a topic total.
    pub fn total<'a>(it: impl IntoIterator<Item = &'a Usage>) -> Usage {
        let mut t = Usage::default();
        for u in it {
            t.add(u);
        }
        t
    }
    pub fn tokens(&self) -> i64 {
        self.input + self.output + self.cache_read
    }
    pub fn is_empty(&self) -> bool {
        self.tokens() == 0 && self.cost_usd.is_none()
    }
    pub fn add(&mut self, o: &Usage) {
        self.input += o.input;
        self.output += o.output;
        self.cache_read += o.cache_read;
        self.cost_usd = match (self.cost_usd, o.cost_usd) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(0.0) + b.unwrap_or(0.0)),
        };
    }
}

pub struct Store {
    conn: Mutex<Connection>,
    /// Signalled when a message is posted, so the dispatcher reacts at once instead of polling.
    changed: tokio::sync::Notify,
}

#[derive(Serialize, Clone, Debug)]
pub struct Topic {
    pub id: i64,
    pub title: String,
    pub lead: String,
    pub status: TopicStatus,
    pub budget: i64,
    pub spent: i64,
    /// Optional cost and token caps for the whole topic, compared with the sum of its runs' usage.
    pub budget_usd: Option<f64>,
    pub budget_tokens: Option<i64>,
}
#[derive(Serialize, Clone, Debug)]
pub struct Msg {
    pub id: i64,
    pub topic: i64,
    pub sender: String,
    pub recipient: String,
    pub body: String,
    pub ts: i64,
    /// Sent with `ask_human`: the user is expected to answer it.
    pub question: bool,
}
#[derive(Serialize, Clone, Debug)]
pub struct Task {
    pub id: i64,
    pub title: String,
    pub detail: String,
    pub creator: String,
    pub owner: Option<String>,
    pub status: String,
}
#[derive(Serialize, Clone, Debug)]
pub struct Lock {
    pub path: String,
    pub owner: String,
}
/// Everything `topic_read` returns about one topic.
#[derive(Serialize, Clone, Debug)]
pub struct TopicSnapshot {
    pub topic: Topic,
    /// Older messages left out; pass `since: 0` to get them.
    pub earlier: i64,
    pub messages: Vec<Msg>,
    pub tasks: Vec<Task>,
    pub locks: Vec<Lock>,
}
#[derive(Serialize, Clone, Debug)]
pub struct AgentRow {
    pub id: String,
    pub status: AgentStatus,
    pub failures: i64,
    /// Last error that degraded the agent; cleared when the agent is reset.
    pub reason: Option<String>,
}

fn topic_row(r: &rusqlite::Row) -> rusqlite::Result<Topic> {
    Ok(Topic {
        id: r.get(0)?,
        title: r.get(1)?,
        lead: r.get(2)?,
        status: r.get(3)?,
        budget: r.get(4)?,
        spent: r.get(5)?,
        budget_usd: r.get(6)?,
        budget_tokens: r.get(7)?,
    })
}
fn msg_row(r: &rusqlite::Row) -> rusqlite::Result<Msg> {
    Ok(Msg {
        id: r.get(0)?,
        topic: r.get(1)?,
        sender: r.get(2)?,
        recipient: r.get(3)?,
        body: r.get(4)?,
        ts: r.get(5)?,
        question: r.get(6)?,
    })
}
/// Match messages sent directly to the agent or to everyone, excluding the agent's own messages.
const FOR_AGENT: &str = "m.sender != ?1 AND (m.recipient = ?1 OR m.recipient = 'all')";
const TOPIC_COLS: &str = "id,title,lead,status,budget,spent,budget_usd,budget_tokens";
const MSG_COLS: &str = "id,topic,sender,recipient,body,ts,question";

/// Bring databases created by older versions up to `SCHEMA`.
fn migrate(c: &Connection) -> Result<()> {
    let has = |table: &str, col: &str| -> rusqlite::Result<bool> {
        c.query_row(
            "SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name=?2",
            [table, col],
            |r| r.get::<_, i64>(0).map(|n| n > 0),
        )
    };
    if !has("agents", "reason")? {
        c.execute("ALTER TABLE agents ADD COLUMN reason TEXT", [])?;
    }
    // Silent turns are counted per topic so one topic's silent runs cannot park another topic.
    if has("reads", "agent")? && !has("reads", "nomsg")? {
        c.execute(
            "ALTER TABLE reads ADD COLUMN nomsg INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if has("topics", "id")? && !has("topics", "budget_usd")? {
        c.execute_batch(
            "ALTER TABLE topics ADD COLUMN budget_usd REAL;
            ALTER TABLE topics ADD COLUMN budget_tokens INTEGER;",
        )?;
    }
    if has("runs", "id")? && !has("runs", "cost_usd")? {
        c.execute_batch(
            "ALTER TABLE runs ADD COLUMN tokens_in INTEGER;
            ALTER TABLE runs ADD COLUMN tokens_out INTEGER;
            ALTER TABLE runs ADD COLUMN tokens_cache INTEGER;
            ALTER TABLE runs ADD COLUMN cost_usd REAL;",
        )?;
    }
    if !has("messages", "question")? {
        c.execute_batch(
            "ALTER TABLE messages ADD COLUMN question INTEGER NOT NULL DEFAULT 0;
            UPDATE messages SET question=1 WHERE recipient='human' AND body NOT LIKE 'DONE:%'
              AND sender IN (SELECT id FROM agents);",
        )?;
    }
    Ok(())
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let c = Connection::open(path)?;
        c.pragma_update(None, "journal_mode", "WAL")?;
        c.busy_timeout(std::time::Duration::from_secs(5))?;
        c.execute_batch(SCHEMA)?;
        migrate(&c)?;
        for a in AGENTS {
            c.execute(
                "INSERT OR IGNORE INTO agents(id,provider) VALUES(?1,?1)",
                [a],
            )?;
        }
        Ok(Self::with(c))
    }
    fn with(c: Connection) -> Self {
        Self {
            conn: Mutex::new(c),
            changed: tokio::sync::Notify::new(),
        }
    }
    /// Wake whoever waits in `changed()`. A wake-up with no waiter is kept for the next one.
    pub fn touch(&self) {
        self.changed.notify_one();
    }
    pub async fn changed(&self) {
        self.changed.notified().await
    }
    #[cfg(test)]
    pub fn memory() -> Self {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(SCHEMA).unwrap();
        for a in AGENTS {
            c.execute("INSERT INTO agents(id,provider) VALUES(?1,?1)", [a])
                .unwrap();
        }
        Self::with(c)
    }
    fn c(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Run on start: close interrupted runs, reset running agents to idle and give degraded
    /// agents another chance.
    pub fn recover(&self) -> Result<usize> {
        let c = self.c();
        // Treat messages from interrupted turns as undelivered so the same agent gets nudged again after a crash.
        c.execute("UPDATE reads SET nudged=MIN(nudged, (SELECT MIN(r.nudged_before) FROM runs r WHERE r.ended IS NULL AND r.agent=reads.agent AND r.topic=reads.topic))
            WHERE EXISTS (SELECT 1 FROM runs r WHERE r.ended IS NULL AND r.agent=reads.agent AND r.topic=reads.topic)", [])?;
        let n = c.execute(
            "UPDATE runs SET ended=unixepoch(), exit=-1 WHERE ended IS NULL",
            [],
        )?;
        c.execute("UPDATE agents SET status='idle' WHERE status='running'", [])?;
        // A restart usually follows a fix (an update, new permissions, a reset usage limit), so a
        // degradation from the previous process should not outlive it. `check_installed` runs
        // right after and degrades agents whose CLI is still missing.
        c.execute(
            "UPDATE agents SET status='idle', failures=0, reason=NULL WHERE status='degraded'",
            [],
        )?;
        Ok(n)
    }
}

mod locks;
pub use locks::normalize_lock_path;
mod runs;
mod tasks;
#[cfg(test)]
mod tests;
mod topics;
