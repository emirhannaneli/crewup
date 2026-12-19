//! Dispatcher state: nudge cursors, agents, sessions and runs.
use super::*;

impl Store {
    /// (count, highest message ID) for messages the agent has yet to be nudged about.
    pub fn pending(&self, agent: &str, topic: i64) -> Result<(i64, i64)> {
        Self::pending_on(&self.c(), agent, topic)
    }
    fn pending_on(c: &Connection, agent: &str, topic: i64) -> Result<(i64, i64)> {
        let sql = format!(
            "SELECT COUNT(*), COALESCE(MAX(m.id),0) FROM messages m
            LEFT JOIN reads r ON r.agent=?1 AND r.topic=m.topic
            WHERE m.topic=?2 AND {} AND m.id > COALESCE(r.nudged,0)",
            FOR_AGENT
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
    pub fn set_run_usage(&self, run: i64, u: &Usage) -> Result<()> {
        self.c().execute(
            "UPDATE runs SET tokens_in=?2, tokens_out=?3, tokens_cache=?4, cost_usd=?5 WHERE id=?1",
            params![run, u.input, u.output, u.cache_read, u.cost_usd],
        )?;
        Ok(())
    }
    /// Set the topic's cost and token caps to what it has used so far plus `usd` / `tokens`,
    /// like `add_budget` does for turns; None removes the cap.
    pub fn extend_limits(&self, topic: i64, usd: Option<f64>, tokens: Option<i64>) -> Result<()> {
        self.c().execute(
            "UPDATE topics SET
              budget_usd = CASE WHEN ?2 IS NULL THEN NULL
                ELSE ?2 + COALESCE((SELECT SUM(cost_usd) FROM runs WHERE topic=?1), 0) END,
              budget_tokens = CASE WHEN ?3 IS NULL THEN NULL
                ELSE ?3 + COALESCE((SELECT SUM(COALESCE(tokens_in,0) + COALESCE(tokens_out,0)
                  + COALESCE(tokens_cache,0)) FROM runs WHERE topic=?1), 0) END
            WHERE id=?1",
            params![topic, usd, tokens],
        )?;
        Ok(())
    }
    /// Total token use and cost of one topic.
    pub fn topic_usage(&self, topic: i64) -> Result<Usage> {
        Ok(Usage::total(
            self.usage_by_agent(topic)?.iter().map(|(_, u)| u),
        ))
    }
    /// Token use and cost of one topic, per agent, in agent order.
    pub fn usage_by_agent(&self, topic: i64) -> Result<Vec<(String, Usage)>> {
        let c = self.c();
        let mut s = c.prepare(
            "SELECT agent, COALESCE(SUM(tokens_in),0), COALESCE(SUM(tokens_out),0),
              COALESCE(SUM(tokens_cache),0), SUM(cost_usd)
            FROM runs WHERE topic=?1 GROUP BY agent",
        )?;
        let mut rows: Vec<(String, Usage)> = s
            .query_map([topic], |r| {
                Ok((
                    r.get(0)?,
                    Usage {
                        input: r.get(1)?,
                        output: r.get(2)?,
                        cache_read: r.get(3)?,
                        cost_usd: r.get(4)?,
                    },
                ))
            })?
            .collect::<std::result::Result<_, _>>()?;
        rows.retain(|(_, u)| !u.is_empty());
        rows.sort_by_key(|(a, _)| AGENTS.iter().position(|x| x == a));
        Ok(rows)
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
        // Failures stay agent-wide (usage limits, auth and missing binaries affect every topic);
        // silent turns are counted per topic.
        tx.execute(
            "UPDATE agents SET failures = CASE WHEN ?2 THEN failures+1 ELSE 0 END WHERE id=?1",
            params![agent, failed],
        )?;
        tx.execute(
            "INSERT INTO reads(agent,topic,nomsg) VALUES(?1,?2,CASE WHEN ?3 OR ?4 THEN 0 ELSE 1 END)
            ON CONFLICT(agent,topic) DO UPDATE SET
              nomsg = CASE WHEN ?3 THEN nomsg WHEN ?4 THEN 0 ELSE nomsg+1 END",
            params![agent, topic, failed, posted],
        )?;
        let f = tx.query_row("SELECT failures FROM agents WHERE id=?1", [agent], |r| {
            r.get(0)
        })?;
        let nm = tx.query_row(
            "SELECT nomsg FROM reads WHERE agent=?1 AND topic=?2",
            params![agent, topic],
            |r| r.get(0),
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
        let mut s = c.prepare("SELECT id,status,failures,reason FROM agents ORDER BY rowid")?;
        Ok(s.query_map([], |r| {
            Ok(AgentRow {
                id: r.get(0)?,
                status: r.get(1)?,
                failures: r.get(2)?,
                reason: r.get(3)?,
            })
        })?
        .collect::<std::result::Result<_, _>>()?)
    }
    pub fn set_agent_status(&self, id: &str, status: AgentStatus) -> Result<()> {
        self.c().execute(
            "UPDATE agents SET status=?2 WHERE id=?1",
            params![id, status],
        )?;
        Ok(())
    }
    /// Stop nudging the agent and record why, so the UI can show it.
    pub fn degrade_agent(&self, id: &str, reason: &str) -> Result<()> {
        self.c().execute(
            "UPDATE agents SET status='degraded', reason=?2 WHERE id=?1",
            params![id, reason],
        )?;
        Ok(())
    }
    pub fn reset_agent(&self, id: &str) -> Result<()> {
        self.c().execute(
            "UPDATE agents SET status='idle', failures=0, nomsg=0, reason=NULL WHERE id=?1",
            [id],
        )?;
        Ok(())
    }

    /// Forget the silent-turn counts of one topic, e.g. when the user resumes it.
    pub fn reset_silent_turns(&self, topic: i64) -> Result<()> {
        self.c()
            .execute("UPDATE reads SET nomsg=0 WHERE topic=?1", [topic])?;
        Ok(())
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
    /// Agents with a run in progress, by topic.
    pub fn active_agents(&self) -> Result<std::collections::HashMap<i64, Vec<String>>> {
        let c = self.c();
        let mut s = c.prepare("SELECT topic, agent FROM runs WHERE ended IS NULL ORDER BY id")?;
        let mut out: std::collections::HashMap<i64, Vec<String>> = Default::default();
        for r in s.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
            let (t, a) = r?;
            out.entry(t).or_default().push(a);
        }
        Ok(out)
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
