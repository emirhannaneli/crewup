//! Task creation, claiming and status updates.
use super::*;

impl Store {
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
}
