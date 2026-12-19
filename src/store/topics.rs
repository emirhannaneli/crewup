//! Topics, messages, inbox and user-facing completion.
use super::*;

/// System notes and messages to the user must not restart the loop, or the idle nudge would keep rearming itself.
fn recipient_wakes(from: &str, to: &str) -> bool {
    from != "system" && to != "human" && to != from
}

impl Store {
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
    /// (first, last) message time per topic, for the job lists.
    pub fn topic_times(&self) -> Result<std::collections::HashMap<i64, (i64, i64)>> {
        let c = self.c();
        let mut s = c.prepare("SELECT topic, MIN(ts), MAX(ts) FROM messages GROUP BY topic")?;
        Ok(
            s.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
                .collect::<std::result::Result<_, _>>()?,
        )
    }
    /// The newest topic that is not finished, for `crew --resume`.
    pub fn latest_unfinished(&self) -> Result<Option<i64>> {
        Ok(self
            .topics()?
            .into_iter()
            .find(|t| t.status != TopicStatus::Done)
            .map(|t| t.id))
    }
    pub fn set_topic_status(&self, id: i64, status: TopicStatus) -> Result<()> {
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
            c.execute(
                "UPDATE reads SET nomsg=0 WHERE agent=?1 AND topic=?2",
                params![from, topic],
            )?;
        }
        drop(c);
        self.touch();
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

    pub fn inbox(&self, agent: &str) -> Result<Vec<(i64, String, i64)>> {
        let c = self.c();
        let sql = format!(
            "SELECT t.id, t.title, COUNT(m.id) FROM messages m JOIN topics t ON t.id=m.topic
            LEFT JOIN reads r ON r.agent=?1 AND r.topic=m.topic
            WHERE {} AND m.id > COALESCE(r.last_read,0) GROUP BY t.id ORDER BY t.id",
            FOR_AGENT
        );
        let mut s = c.prepare(&sql)?;
        Ok(
            s.query_map([agent], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<std::result::Result<_, _>>()?,
        )
    }
    /// Return messages, tasks and locks and mark the returned messages as read.
    /// Without `since`, an agent with a saved session for the topic gets only the messages after
    /// its last read, because the resumed session already holds the earlier ones. An agent without
    /// a session (first run, or one interrupted before its session was saved) gets the full history.
    pub fn topic_read(&self, agent: &str, topic: i64, since: Option<i64>) -> Result<TopicSnapshot> {
        let t = self
            .topic(topic)?
            .ok_or_else(|| anyhow::anyhow!("topic {topic} not found"))?;
        let since = match since {
            Some(s) => s,
            None if self.session(topic, agent)?.is_some() => self
                .c()
                .query_row(
                    "SELECT last_read FROM reads WHERE agent=?1 AND topic=?2",
                    params![agent, topic],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(0),
            None => 0,
        };
        let earlier = self.c().query_row(
            "SELECT COUNT(*) FROM messages WHERE topic=?1 AND id<=?2",
            params![topic, since],
            |r| r.get(0),
        )?;
        let msgs = self.messages(topic, since)?;
        if let Some(last) = msgs.last() {
            self.c().execute(
                "INSERT INTO reads(agent,topic,last_read) VALUES(?1,?2,?3)
                ON CONFLICT(agent,topic) DO UPDATE SET last_read=MAX(last_read,?3)",
                params![agent, topic, last.id],
            )?;
        }
        Ok(TopicSnapshot {
            topic: t,
            earlier,
            messages: msgs,
            tasks: self.tasks(topic)?,
            locks: self.locks(Some(topic))?,
        })
    }
    pub fn ask_human(&self, topic: i64, agent: &str, question: &str) -> Result<()> {
        let id = self.post(topic, agent, "human", question)?;
        self.c()
            .execute("UPDATE messages SET question=1 WHERE id=?1", [id])?;
        self.set_topic_status(topic, TopicStatus::WaitingHuman)
    }
    pub fn topic_done(&self, topic: i64, agent: &str, summary: &str) -> Result<()> {
        let t = self
            .topic(topic)?
            .ok_or_else(|| anyhow::anyhow!("topic {topic} not found"))?;
        if t.lead != agent {
            bail!("only the lead ({}) can call topic_done", t.lead);
        }
        self.post(topic, agent, "human", &format!("DONE: {summary}"))?;
        self.set_topic_status(topic, TopicStatus::Done)?;
        self.release_locks_of(topic)
    }
}
