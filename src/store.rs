//! SQLite state store. Persistent state determines which agents to wake and which messages have been read.
use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::path::Path;
use std::sync::Mutex;

pub const AGENTS: [&str; 3] = ["claude", "codex", "agy"];

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS agents(id TEXT PRIMARY KEY, provider TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'idle',
  failures INTEGER NOT NULL DEFAULT 0, nomsg INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS topics(id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, lead TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'open', budget INTEGER NOT NULL, spent INTEGER NOT NULL DEFAULT 0,
  idle_nudged INTEGER NOT NULL DEFAULT 0, created INTEGER NOT NULL DEFAULT (unixepoch()));
CREATE TABLE IF NOT EXISTS messages(id INTEGER PRIMARY KEY AUTOINCREMENT, topic INTEGER NOT NULL, sender TEXT NOT NULL,
  recipient TEXT NOT NULL, body TEXT NOT NULL, ts INTEGER NOT NULL DEFAULT (unixepoch()));
CREATE INDEX IF NOT EXISTS messages_topic ON messages(topic, id);
CREATE TABLE IF NOT EXISTS reads(agent TEXT NOT NULL, topic INTEGER NOT NULL, last_read INTEGER NOT NULL DEFAULT 0,
  nudged INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(agent, topic));
CREATE TABLE IF NOT EXISTS tasks(id INTEGER PRIMARY KEY AUTOINCREMENT, topic INTEGER NOT NULL, title TEXT NOT NULL,
  detail TEXT NOT NULL DEFAULT '', creator TEXT NOT NULL, owner TEXT, status TEXT NOT NULL DEFAULT 'open');
CREATE TABLE IF NOT EXISTS locks(path TEXT PRIMARY KEY, topic INTEGER NOT NULL, owner TEXT NOT NULL,
  ts INTEGER NOT NULL DEFAULT (unixepoch()));
CREATE TABLE IF NOT EXISTS sessions(topic INTEGER NOT NULL, agent TEXT NOT NULL, session_id TEXT NOT NULL,
  PRIMARY KEY(topic, agent));
CREATE TABLE IF NOT EXISTS runs(id INTEGER PRIMARY KEY AUTOINCREMENT, topic INTEGER NOT NULL, agent TEXT NOT NULL,
  started INTEGER NOT NULL DEFAULT (unixepoch()), ended INTEGER, exit INTEGER, trigger_msg INTEGER, log TEXT, nudged_before INTEGER NOT NULL DEFAULT 0);
";

pub struct Store(Mutex<Connection>);

#[derive(Serialize, Clone, Debug)]
pub struct Topic {
    pub id: i64,
    pub title: String,
    pub lead: String,
    pub status: String,
    pub budget: i64,
    pub spent: i64,
}
#[derive(Serialize, Clone, Debug)]
pub struct Msg {
    pub id: i64,
    pub topic: i64,
    pub sender: String,
    pub recipient: String,
    pub body: String,
    pub ts: i64,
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
#[derive(Serialize, Clone, Debug)]
pub struct AgentRow {
    pub id: String,
    pub status: String,
    pub failures: i64,
}

/// Lock paths can be prefixes such as `dir/**`. Locks conflict when either path is a prefix of the other.
fn norm(p: &str) -> &str {
    p.trim_end_matches('*').trim_end_matches('/')
}
fn overlaps(a: &str, b: &str) -> bool {
    let (a, b) = (norm(a), norm(b));
    a == b
        || a.is_empty()
        || b.is_empty()
        || b.starts_with(&format!("{a}/"))
        || a.starts_with(&format!("{b}/"))
}

/// System notes and messages to the user must not restart the loop, or the idle nudge would keep rearming itself.
fn recipient_wakes(from: &str, to: &str) -> bool {
    from != "system" && to != "human" && to != from
}

fn topic_row(r: &rusqlite::Row) -> rusqlite::Result<Topic> {
    Ok(Topic {
        id: r.get(0)?,
        title: r.get(1)?,
        lead: r.get(2)?,
        status: r.get(3)?,
        budget: r.get(4)?,
        spent: r.get(5)?,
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
    })
}
const TOPIC_COLS: &str = "id,title,lead,status,budget,spent";
const MSG_COLS: &str = "id,topic,sender,recipient,body,ts";

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let c = Connection::open(path)?;
        c.pragma_update(None, "journal_mode", "WAL")?;
        c.busy_timeout(std::time::Duration::from_secs(5))?;
        c.execute_batch(SCHEMA)?;
        for a in AGENTS {
            c.execute(
                "INSERT OR IGNORE INTO agents(id,provider) VALUES(?1,?1)",
                [a],
            )?;
        }
        Ok(Self(Mutex::new(c)))
    }
    #[cfg(test)]
    pub fn memory() -> Self {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(SCHEMA).unwrap();
        for a in AGENTS {
            c.execute("INSERT INTO agents(id,provider) VALUES(?1,?1)", [a])
                .unwrap();
        }
        Self(Mutex::new(c))
    }
    fn c(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Recover from a crash by closing interrupted runs and resetting running agents to idle.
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
        Ok(n)
    }

    // ---- topics and messages ----
    pub fn create_topic(&self, title: &str, lead: &str, budget: i64) -> Result<i64> {
        let c = self.c();
        c.execute(
            "INSERT INTO topics(title,lead,budget) VALUES(?1,?2,?3)",
            params![title, lead, budget],
        )?;
        Ok(c.last_insert_rowid())
    }
    pub fn topic(&self, id: i64) -> Result<Option<Topic>> {
        Ok(self
            .c()
            .query_row(
                &format!("SELECT {TOPIC_COLS} FROM topics WHERE id=?1"),
                [id],
                topic_row,
            )
            .optional()?)
    }
    pub fn topics(&self) -> Result<Vec<Topic>> {
        let c = self.c();
        let mut s = c.prepare(&format!("SELECT {TOPIC_COLS} FROM topics ORDER BY id DESC"))?;
        Ok(s.query_map([], topic_row)?
            .collect::<std::result::Result<_, _>>()?)
    }
    pub fn set_topic_status(&self, id: i64, status: &str) -> Result<()> {
        self.c().execute(
            "UPDATE topics SET status=?2 WHERE id=?1",
            params![id, status],
        )?;
        Ok(())
    }
    pub fn post(&self, topic: i64, from: &str, to: &str, body: &str) -> Result<i64> {
        let c = self.c();
        let exists: bool = c
            .query_row("SELECT 1 FROM topics WHERE id=?1", [topic], |_| Ok(true))
            .optional()?
            .unwrap_or(false);
        if !exists {
            bail!("topic {topic} not found");
        }
        c.execute(
            "INSERT INTO messages(topic,sender,recipient,body) VALUES(?1,?2,?3,?4)",
            params![topic, from, to, body],
        )?;
        let id = c.last_insert_rowid();
        // A new message restarts the loop. An agent's post resets its silent turn count.
        if recipient_wakes(from, to) {
            c.execute("UPDATE topics SET idle_nudged=0 WHERE id=?1", [topic])?;
        }
        if AGENTS.contains(&from) {
            c.execute("UPDATE agents SET nomsg=0 WHERE id=?1", [from])?;
        }
        Ok(id)
    }
    pub fn messages(&self, topic: i64, since: i64) -> Result<Vec<Msg>> {
        let c = self.c();
        let mut s = c.prepare(&format!(
            "SELECT {MSG_COLS} FROM messages WHERE topic=?1 AND id>?2 ORDER BY id"
        ))?;
        Ok(s.query_map(params![topic, since], msg_row)?
            .collect::<std::result::Result<_, _>>()?)
    }
    /// Match messages sent directly to the agent or to everyone, excluding the agent's own messages.
    const FOR_AGENT: &'static str = "m.sender != ?1 AND (m.recipient = ?1 OR m.recipient = 'all')";

    pub fn inbox(&self, agent: &str) -> Result<Vec<(i64, String, i64)>> {
        let c = self.c();
        let sql = format!(
            "SELECT t.id, t.title, COUNT(m.id) FROM messages m JOIN topics t ON t.id=m.topic
            LEFT JOIN reads r ON r.agent=?1 AND r.topic=m.topic
            WHERE {} AND m.id > COALESCE(r.last_read,0) GROUP BY t.id ORDER BY t.id",
            Self::FOR_AGENT
        );
        let mut s = c.prepare(&sql)?;
        Ok(
            s.query_map([agent], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<std::result::Result<_, _>>()?,
        )
    }
    /// Return messages, tasks and locks and mark the returned messages as read.
    pub fn topic_read(
        &self,
        agent: &str,
        topic: i64,
        since: Option<i64>,
    ) -> Result<(Topic, Vec<Msg>, Vec<Task>, Vec<Lock>)> {
        let t = self
            .topic(topic)?
            .ok_or_else(|| anyhow::anyhow!("topic {topic} not found"))?;
        let msgs = self.messages(topic, since.unwrap_or(0))?;
        let c = self.c();
        if let Some(last) = msgs.last() {
            c.execute(
                "INSERT INTO reads(agent,topic,last_read) VALUES(?1,?2,?3)
                ON CONFLICT(agent,topic) DO UPDATE SET last_read=MAX(last_read,?3)",
                params![agent, topic, last.id],
            )?;
        }
        let mut s = c.prepare(
            "SELECT id,title,detail,creator,owner,status FROM tasks WHERE topic=?1 ORDER BY id",
        )?;
        let tasks = s
            .query_map([topic], |r| {
                Ok(Task {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    detail: r.get(2)?,
                    creator: r.get(3)?,
                    owner: r.get(4)?,
                    status: r.get(5)?,
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        let mut s = c.prepare("SELECT path,owner FROM locks WHERE topic=?1 ORDER BY path")?;
        let locks = s
            .query_map([topic], |r| {
                Ok(Lock {
                    path: r.get(0)?,
                    owner: r.get(1)?,
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok((t, msgs, tasks, locks))
    }

    // ---- tasks ----
    pub fn task_create(
        &self,
        topic: i64,
        creator: &str,
        title: &str,
        detail: &str,
        assignee: Option<&str>,
    ) -> Result<i64> {
        let id = {
            let c = self.c();
            c.execute(
                "INSERT INTO tasks(topic,title,detail,creator,owner) VALUES(?1,?2,?3,?4,?5)",
                params![topic, title, detail, creator, assignee],
            )?;
            c.last_insert_rowid()
        };
        if let Some(a) = assignee {
            self.post(
                topic,
                "system",
                a,
                &format!("Task #{id} assigned to you: {title}"),
            )?;
        }
        Ok(id)
    }
    /// A single conditional UPDATE ensures only one agent can claim the task at a time.
    pub fn task_claim(&self, task: i64, agent: &str) -> Result<()> {
        let c = self.c();
        let n = c.execute("UPDATE tasks SET owner=?2, status=CASE WHEN status='open' THEN 'in_progress' ELSE status END
            WHERE id=?1 AND (owner IS NULL OR owner=?2) AND status NOT IN ('done')", params![task, agent])?;
        if n == 1 {
            return Ok(());
        }
        match c
            .query_row("SELECT owner,status FROM tasks WHERE id=?1", [task], |r| {
                Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?))
            })
            .optional()?
        {
            None => bail!("task {task} not found"),
            Some((Some(o), _)) => bail!("{o} has already claimed task {task}"),
            Some((None, s)) => bail!("cannot claim task {task} (status: {s})"),
        }
    }
    pub fn task_update(
        &self,
        task: i64,
        agent: &str,
        status: &str,
        note: Option<&str>,
    ) -> Result<()> {
        if !["in_progress", "review", "done", "blocked"].contains(&status) {
            bail!("invalid status: {status}");
        }
        let (topic, title, creator, owner) = {
            let c = self.c();
            let row = c
                .query_row(
                    "SELECT topic,title,creator,owner FROM tasks WHERE id=?1",
                    [task],
                    |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, Option<String>>(3)?,
                        ))
                    },
                )
                .optional()?;
            let Some(row) = row else {
                bail!("task {task} not found")
            };
            if row.3.as_deref().is_some_and(|o| o != agent) {
                bail!("task {task} belongs to {}", row.3.unwrap());
            }
            c.execute(
                "UPDATE tasks SET status=?2, owner=COALESCE(owner,?3) WHERE id=?1",
                params![task, status, agent],
            )?;
            row
        };
        let _ = owner;
        if (status == "review" || status == "blocked") && creator != agent {
            let n = note.map(|n| format!(" — {n}")).unwrap_or_default();
            self.post(
                topic,
                "system",
                &creator,
                &format!("Task #{task} ({title}) now has status {status} ({agent}){n}"),
            )?;
        }
        Ok(())
    }

    // ---- locks ----
    pub fn lock_files(&self, topic: i64, agent: &str, paths: &[String]) -> Result<()> {
        let mut c = self.c();
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let held: Vec<(String, String)> = {
            let mut s = tx.prepare("SELECT path,owner FROM locks")?;
            s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<std::result::Result<_, _>>()?
        };
        for p in paths {
            if let Some((hp, ho)) = held.iter().find(|(hp, ho)| ho != agent && overlaps(hp, p)) {
                bail!("'{p}' is locked by {ho} ('{hp}')");
            }
        }
        for p in paths {
            tx.execute("INSERT INTO locks(path,topic,owner) VALUES(?1,?2,?3) ON CONFLICT(path) DO UPDATE SET ts=unixepoch()", params![p, topic, agent])?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn unlock_files(&self, agent: &str, paths: &[String]) -> Result<usize> {
        let c = self.c();
        let mut n = 0;
        for p in paths {
            n += c.execute(
                "DELETE FROM locks WHERE path=?1 AND owner=?2",
                params![p, agent],
            )?;
        }
        Ok(n)
    }
    pub fn release_locks_of(&self, topic: i64) -> Result<()> {
        self.c()
            .execute("DELETE FROM locks WHERE topic=?1", [topic])?;
        Ok(())
    }
    pub fn all_locks(&self) -> Result<Vec<Lock>> {
        let c = self.c();
        let mut s = c.prepare("SELECT path,owner FROM locks ORDER BY path")?;
        Ok(s.query_map([], |r| {
            Ok(Lock {
                path: r.get(0)?,
                owner: r.get(1)?,
            })
        })?
        .collect::<std::result::Result<_, _>>()?)
    }
    pub fn tasks(&self, topic: i64) -> Result<Vec<Task>> {
        Ok(self.topic_tasks(topic)?)
    }
    fn topic_tasks(&self, topic: i64) -> rusqlite::Result<Vec<Task>> {
        let c = self.c();
        let mut s = c.prepare(
            "SELECT id,title,detail,creator,owner,status FROM tasks WHERE topic=?1 ORDER BY id",
        )?;
        s.query_map([topic], |r| {
            Ok(Task {
                id: r.get(0)?,
                title: r.get(1)?,
                detail: r.get(2)?,
                creator: r.get(3)?,
                owner: r.get(4)?,
                status: r.get(5)?,
            })
        })?
        .collect()
    }

    // ---- user input and completion ----
    pub fn ask_human(&self, topic: i64, agent: &str, question: &str) -> Result<()> {
        self.post(topic, agent, "human", question)?;
        self.set_topic_status(topic, "waiting_human")
    }
    pub fn topic_done(&self, topic: i64, agent: &str, summary: &str) -> Result<()> {
        let t = self
            .topic(topic)?
            .ok_or_else(|| anyhow::anyhow!("topic {topic} not found"))?;
        if t.lead != agent {
            bail!("only the lead ({}) can call topic_done", t.lead);
        }
        self.post(topic, agent, "human", &format!("DONE: {summary}"))?;
        self.set_topic_status(topic, "done")?;
        self.release_locks_of(topic)
    }

    // ---- dispatcher ----
    /// (count, highest message ID) for messages the agent has yet to be nudged about.
    pub fn pending(&self, agent: &str, topic: i64) -> Result<(i64, i64)> {
        Self::pending_on(&self.c(), agent, topic)
    }
    fn pending_on(c: &Connection, agent: &str, topic: i64) -> Result<(i64, i64)> {
        let sql = format!(
            "SELECT COUNT(*), COALESCE(MAX(m.id),0) FROM messages m
            LEFT JOIN reads r ON r.agent=?1 AND r.topic=m.topic
            WHERE m.topic=?2 AND {} AND m.id > COALESCE(r.nudged,0)",
            Self::FOR_AGENT
        );
        Ok(c.query_row(&sql, params![agent, topic], |r| Ok((r.get(0)?, r.get(1)?)))?)
    }
    /// Check for pending messages and set `waiting_human` under one lock so a new message keeps the topic open.
    pub fn park_if_idle(&self, topic: i64, wakeable: &[&str]) -> Result<bool> {
        let c = self.c();
        for a in wakeable {
            if Self::pending_on(&c, a, topic)?.0 > 0 {
                return Ok(false);
            }
        }
        let n = c.execute(
            "UPDATE topics SET status='waiting_human' WHERE id=?1 AND status='open'",
            [topic],
        )?;
        Ok(n == 1)
    }
    /// Close the run, charge one turn and update the outcome counters in a single transaction.
    /// If the run already ended (e.g. during recovery), return None without changing anything.
    pub fn finish_run(
        &self,
        run: i64,
        topic: i64,
        agent: &str,
        exit: i32,
        failed: bool,
        msg_before: i64,
    ) -> Result<Option<(Topic, i64, i64, bool)>> {
        let c = self.c();
        let tx = c.unchecked_transaction()?;
        let n = tx.execute(
            "UPDATE runs SET ended=unixepoch(), exit=?2 WHERE id=?1 AND ended IS NULL",
            params![run, exit],
        )?;
        if n == 0 {
            return Ok(None);
        }
        tx.execute("UPDATE topics SET spent=spent+1 WHERE id=?1", [topic])?;
        let posted: bool = tx.query_row(
            "SELECT COUNT(*) FROM messages WHERE topic=?1 AND sender=?2 AND id>?3",
            params![topic, agent, msg_before],
            |r| r.get::<_, i64>(0),
        )? > 0;
        tx.execute(
            "UPDATE agents SET failures = CASE WHEN ?2 THEN failures+1 ELSE 0 END,
            nomsg = CASE WHEN ?2 THEN nomsg WHEN ?3 THEN 0 ELSE nomsg+1 END WHERE id=?1",
            params![agent, failed, posted],
        )?;
        let (f, nm) = tx.query_row(
            "SELECT failures,nomsg FROM agents WHERE id=?1",
            [agent],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let t = tx.query_row(
            &format!("SELECT {TOPIC_COLS} FROM topics WHERE id=?1"),
            [topic],
            topic_row,
        )?;
        tx.commit()?;
        Ok(Some((t, f, nm, posted)))
    }
    pub fn mark_nudged(&self, agent: &str, topic: i64, upto: i64) -> Result<()> {
        self.c().execute(
            "INSERT INTO reads(agent,topic,nudged) VALUES(?1,?2,?3)
            ON CONFLICT(agent,topic) DO UPDATE SET nudged=MAX(nudged,?3)",
            params![agent, topic, upto],
        )?;
        Ok(())
    }
    pub fn agents(&self) -> Result<Vec<AgentRow>> {
        let c = self.c();
        let mut s = c.prepare("SELECT id,status,failures FROM agents ORDER BY rowid")?;
        Ok(s.query_map([], |r| {
            Ok(AgentRow {
                id: r.get(0)?,
                status: r.get(1)?,
                failures: r.get(2)?,
            })
        })?
        .collect::<std::result::Result<_, _>>()?)
    }
    pub fn set_agent_status(&self, id: &str, status: &str) -> Result<()> {
        self.c().execute(
            "UPDATE agents SET status=?2 WHERE id=?1",
            params![id, status],
        )?;
        Ok(())
    }
    pub fn reset_agent(&self, id: &str) -> Result<()> {
        self.c().execute(
            "UPDATE agents SET status='idle', failures=0, nomsg=0 WHERE id=?1",
            [id],
        )?;
        Ok(())
    }
    /// Record the run outcome and return the updated (failures, nomsg) counts.
    pub fn record_outcome(&self, agent: &str, failed: bool, posted: bool) -> Result<(i64, i64)> {
        let c = self.c();
        c.execute(
            "UPDATE agents SET failures = CASE WHEN ?2 THEN failures+1 ELSE 0 END,
            nomsg = CASE WHEN ?2 THEN nomsg WHEN ?3 THEN 0 ELSE nomsg+1 END WHERE id=?1",
            params![agent, failed, posted],
        )?;
        Ok(c.query_row(
            "SELECT failures,nomsg FROM agents WHERE id=?1",
            [agent],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }
    pub fn spend_turn(&self, topic: i64) -> Result<Topic> {
        self.c()
            .execute("UPDATE topics SET spent=spent+1 WHERE id=?1", [topic])?;
        Ok(self.topic(topic)?.unwrap())
    }
    pub fn add_budget(&self, topic: i64, n: i64) -> Result<()> {
        self.c().execute(
            "UPDATE topics SET budget=spent+?2 WHERE id=?1",
            params![topic, n],
        )?;
        Ok(())
    }
    pub fn set_idle_nudged(&self, topic: i64, v: bool) -> Result<()> {
        self.c().execute(
            "UPDATE topics SET idle_nudged=?2 WHERE id=?1",
            params![topic, v],
        )?;
        Ok(())
    }
    pub fn idle_nudged(&self, topic: i64) -> Result<bool> {
        Ok(self
            .c()
            .query_row("SELECT idle_nudged FROM topics WHERE id=?1", [topic], |r| {
                r.get(0)
            })?)
    }
    pub fn session(&self, topic: i64, agent: &str) -> Result<Option<String>> {
        Ok(self
            .c()
            .query_row(
                "SELECT session_id FROM sessions WHERE topic=?1 AND agent=?2",
                params![topic, agent],
                |r| r.get(0),
            )
            .optional()?)
    }
    pub fn set_session(&self, topic: i64, agent: &str, sid: &str) -> Result<()> {
        self.c().execute(
            "INSERT INTO sessions(topic,agent,session_id) VALUES(?1,?2,?3)
            ON CONFLICT(topic,agent) DO UPDATE SET session_id=?3",
            params![topic, agent, sid],
        )?;
        Ok(())
    }
    pub fn nudged(&self, agent: &str, topic: i64) -> Result<i64> {
        Ok(self
            .c()
            .query_row(
                "SELECT nudged FROM reads WHERE agent=?1 AND topic=?2",
                params![agent, topic],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0))
    }
    /// Allow redelivery of messages after a cancelled or interrupted run.
    pub fn rewind_run(&self, run: i64) -> Result<()> {
        self.c().execute(
            "UPDATE reads SET nudged=MIN(nudged,(SELECT nudged_before FROM runs WHERE id=?1))
            WHERE (agent,topic)=(SELECT agent,topic FROM runs WHERE id=?1)",
            [run],
        )?;
        Ok(())
    }
    pub fn run_start(
        &self,
        topic: i64,
        agent: &str,
        trigger: i64,
        log: &str,
        nudged_before: i64,
    ) -> Result<i64> {
        let c = self.c();
        c.execute(
            "INSERT INTO runs(topic,agent,trigger_msg,log,nudged_before) VALUES(?1,?2,?3,?4,?5)",
            params![topic, agent, trigger, log, nudged_before],
        )?;
        Ok(c.last_insert_rowid())
    }
    pub fn set_run_log(&self, run: i64, log: &str) -> Result<()> {
        self.c()
            .execute("UPDATE runs SET log=?2 WHERE id=?1", params![run, log])?;
        Ok(())
    }
    pub fn run_end(&self, run: i64, exit: i32) -> Result<()> {
        self.c().execute(
            "UPDATE runs SET ended=unixepoch(), exit=?2 WHERE id=?1",
            params![run, exit],
        )?;
        Ok(())
    }
    /// Did `agent` post to this topic after `since_msg`?
    pub fn posted_since(&self, topic: i64, agent: &str, since_msg: i64) -> Result<bool> {
        Ok(self.c().query_row(
            "SELECT COUNT(*) FROM messages WHERE topic=?1 AND sender=?2 AND id>?3",
            params![topic, agent, since_msg],
            |r| r.get::<_, i64>(0),
        )? > 0)
    }
    pub fn last_msg_id(&self, topic: i64) -> Result<i64> {
        Ok(self.c().query_row(
            "SELECT COALESCE(MAX(id),0) FROM messages WHERE topic=?1",
            [topic],
            |r| r.get(0),
        )?)
    }
    /// Path to the agent's most recent run log for live output.
    pub fn latest_run_log(&self, agent: &str) -> Result<Option<String>> {
        Ok(self
            .c()
            .query_row(
                "SELECT log FROM runs WHERE agent=?1 ORDER BY id DESC LIMIT 1",
                [agent],
                |r| r.get(0),
            )
            .optional()?)
    }
    #[cfg(test)]
    pub fn runs_active(&self, topic: Option<i64>) -> Result<Vec<(i64, String, i64)>> {
        let c = self.c();
        let mut s = c.prepare(
            "SELECT id,agent,topic FROM runs WHERE ended IS NULL AND (?1 IS NULL OR topic=?1)",
        )?;
        Ok(
            s.query_map([topic], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<std::result::Result<_, _>>()?,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claim_is_exclusive() {
        let s = Store::memory();
        let t = s.create_topic("x", "claude", 30).unwrap();
        let id = s.task_create(t, "claude", "a", "", None).unwrap();
        s.task_claim(id, "codex").unwrap();
        assert!(s.task_claim(id, "agy").is_err());
        s.task_claim(id, "codex").unwrap();
    }
    #[test]
    fn locks_conflict_on_overlap() {
        let s = Store::memory();
        let t = s.create_topic("x", "claude", 30).unwrap();
        s.lock_files(t, "claude", &["src/auth/**".into()]).unwrap();
        assert!(
            s.lock_files(t, "agy", &["src/auth/login.rs".into()])
                .is_err()
        );
        s.lock_files(t, "agy", &["src/ui/a.rs".into()]).unwrap();
        s.unlock_files("claude", &["src/auth/**".into()]).unwrap();
        s.lock_files(t, "agy", &["src/auth/login.rs".into()])
            .unwrap();
    }
    #[test]
    fn pending_follows_nudge_cursor() {
        let s = Store::memory();
        let t = s.create_topic("x", "claude", 30).unwrap();
        s.post(t, "you", "claude", "hello").unwrap();
        s.post(t, "claude", "all", "my own message").unwrap();
        assert_eq!(s.pending("claude", t).unwrap().0, 1);
        assert_eq!(s.pending("codex", t).unwrap().0, 1);
        let (_, up) = s.pending("claude", t).unwrap();
        s.mark_nudged("claude", t, up).unwrap();
        assert_eq!(s.pending("claude", t).unwrap().0, 0);
    }
    #[test]
    fn self_addressed_post_does_not_rearm_idle_nudge() {
        let s = Store::memory();
        let t = s.create_topic("x", "claude", 30).unwrap();
        s.set_idle_nudged(t, true).unwrap();
        s.post(t, "claude", "claude", "note to self").unwrap();
        assert!(s.idle_nudged(t).unwrap());
        s.post(t, "claude", "codex", "real message").unwrap();
        assert!(!s.idle_nudged(t).unwrap());
    }
    #[test]
    fn park_if_idle_respects_a_message_that_just_arrived() {
        let s = Store::memory();
        let t = s.create_topic("x", "claude", 30).unwrap();
        s.post(t, "you", "codex", "late message").unwrap();
        assert!(!s.park_if_idle(t, &["claude", "codex"]).unwrap());
        assert_eq!(s.topic(t).unwrap().unwrap().status, "open");
        let (_, up) = s.pending("codex", t).unwrap();
        s.mark_nudged("codex", t, up).unwrap();
        assert!(s.park_if_idle(t, &["claude", "codex"]).unwrap());
    }
    #[test]
    fn finish_run_is_atomic_and_idempotent() {
        let s = Store::memory();
        let t = s.create_topic("x", "claude", 30).unwrap();
        let run = s.run_start(t, "codex", 0, "", 0).unwrap();
        let r = s.finish_run(run, t, "codex", 0, false, 0).unwrap().unwrap();
        assert_eq!(r.0.spent, 1);
        assert!(
            s.finish_run(run, t, "codex", 0, false, 0)
                .unwrap()
                .is_none(),
            "second finish must not double-charge"
        );
        assert_eq!(s.topic(t).unwrap().unwrap().spent, 1);
    }
    #[test]
    fn recover_after_read_still_redelivers() {
        let s = Store::memory();
        let t = s.create_topic("x", "claude", 30).unwrap();
        s.post(t, "you", "codex", "task").unwrap();
        let before = s.nudged("codex", t).unwrap();
        let (_, up) = s.pending("codex", t).unwrap();
        s.run_start(t, "codex", up, "", before).unwrap();
        s.mark_nudged("codex", t, up).unwrap();
        s.topic_read("codex", t, None).unwrap(); // The agent read the message, advancing last_read.
        s.recover().unwrap();
        assert_eq!(s.pending("codex", t).unwrap().0, 1);
    }
    #[test]
    fn recover_rewinds_nudge_cursor_of_interrupted_runs() {
        let s = Store::memory();
        let t = s.create_topic("x", "claude", 30).unwrap();
        s.post(t, "you", "codex", "task").unwrap();
        let (_, up) = s.pending("codex", t).unwrap();
        s.mark_nudged("codex", t, up).unwrap();
        s.run_start(t, "codex", up, "", 0).unwrap();
        assert_eq!(s.pending("codex", t).unwrap().0, 0);
        assert_eq!(s.recover().unwrap(), 1);
        assert_eq!(
            s.pending("codex", t).unwrap().0,
            1,
            "the interrupted turn should be retried"
        );
    }
    #[test]
    fn human_messages_wake_nobody_and_only_lead_finishes() {
        let s = Store::memory();
        let t = s.create_topic("x", "claude", 30).unwrap();
        s.post(t, "codex", "human", "question").unwrap();
        assert_eq!(s.pending("claude", t).unwrap().0, 0);
        assert!(s.topic_done(t, "codex", "finished").is_err());
        s.topic_done(t, "claude", "finished").unwrap();
        assert_eq!(s.topic(t).unwrap().unwrap().status, "done");
    }
}
