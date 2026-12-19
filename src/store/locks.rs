//! Declarative file locks.
use super::*;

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

/// Turn a lock path into its canonical project-relative form so that `./src/a.rs`,
/// `src//a.rs` and `/abs/project/src/a.rs` name the same lock. A trailing `*`/`**`
/// becomes `/**`; the whole project is `**`. Paths outside `root` are rejected.
pub fn normalize_lock_path(p: &str, root: &std::path::Path) -> Result<String> {
    let p = p.trim();
    let glob = p.ends_with('*');
    let body = p.trim_end_matches('*');
    let rel = if body.starts_with('/') {
        let root = root.to_string_lossy();
        let root = root.trim_end_matches('/');
        match body.strip_prefix(root) {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => rest.to_string(),
            _ => bail!("'{p}' is outside the project"),
        }
    } else {
        body.to_string()
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in rel.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    bail!("'{p}' is outside the project");
                }
            }
            s => parts.push(s),
        }
    }
    Ok(match (parts.is_empty(), glob) {
        (true, _) => "**".into(),
        (false, true) => format!("{}/**", parts.join("/")),
        (false, false) => parts.join("/"),
    })
}

impl Store {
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
    /// Release what one agent holds in one topic, e.g. when its run ends; returns the count.
    pub fn release_agent_locks(&self, topic: i64, agent: &str) -> Result<usize> {
        Ok(self.c().execute(
            "DELETE FROM locks WHERE topic=?1 AND owner=?2",
            params![topic, agent],
        )?)
    }
    pub fn release_locks_of(&self, topic: i64) -> Result<()> {
        self.c()
            .execute("DELETE FROM locks WHERE topic=?1", [topic])?;
        Ok(())
    }
    /// Locks of one topic, or of every topic when `topic` is `None`.
    pub fn locks(&self, topic: Option<i64>) -> Result<Vec<Lock>> {
        let c = self.c();
        let mut s =
            c.prepare("SELECT path,owner FROM locks WHERE ?1 IS NULL OR topic=?1 ORDER BY path")?;
        Ok(s.query_map([topic], |r| {
            Ok(Lock {
                path: r.get(0)?,
                owner: r.get(1)?,
            })
        })?
        .collect::<std::result::Result<_, _>>()?)
    }
    pub fn tasks(&self, topic: i64) -> Result<Vec<Task>> {
        let c = self.c();
        let mut s = c.prepare(
            "SELECT id,title,detail,creator,owner,status FROM tasks WHERE topic=?1 ORDER BY id",
        )?;
        Ok(s.query_map([topic], |r| {
            Ok(Task {
                id: r.get(0)?,
                title: r.get(1)?,
                detail: r.get(2)?,
                creator: r.get(3)?,
                owner: r.get(4)?,
                status: r.get(5)?,
            })
        })?
        .collect::<std::result::Result<_, _>>()?)
    }
}
