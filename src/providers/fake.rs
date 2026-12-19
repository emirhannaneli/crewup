//! Scripted fake provider for testing the dispatcher and bridge without real CLIs.
use super::*;

pub type Script = dyn Fn(&RunRequest) -> RunOutcome + Send + Sync;

pub struct Fake {
    pub id: &'static str,
    pub script: Arc<Script>,
    pub delay: Duration,
    /// Pretend the CLI is not on PATH.
    pub missing: bool,
}

#[async_trait]
impl Provider for Fake {
    fn id(&self) -> &'static str {
        self.id
    }
    async fn detect(&self) -> Detected {
        Detected {
            installed: !self.missing,
            version: "fake".into(),
        }
    }
    fn install_mcp(&self, _: &Path, _: &str) -> Result<()> {
        Ok(())
    }
    async fn run(&self, r: RunRequest) -> Result<RunOutcome> {
        tokio::select! {
            _ = tokio::time::sleep(self.delay) => {}
            _ = r.cancel.cancelled() => return Ok(RunOutcome { exit: -1, note: Some(CANCELLED.into()), ..Default::default() }),
            _ = tokio::time::sleep(r.timeout) => return Ok(RunOutcome { exit: -1, note: Some("timed out".into()), ..Default::default() }),
        }
        let mut o = (self.script)(&r);
        o.session.get_or_insert_with(|| format!("{}-sess", self.id));
        Ok(o)
    }
}
