//! User-driven actions: ask, say, stop and resume. They share the dispatcher gate with `tick`.
use super::*;

impl Dispatcher {
    // ---- user actions ----
    pub fn stop_topic(&self, topic: i64) -> Result<()> {
        let _g = self.gate();
        self.store.set_topic_status(topic, TopicStatus::Stopped)?;
        for l in self
            .live
            .lock()
            .unwrap()
            .values()
            .filter(|l| l.topic == topic)
        {
            l.cancel.cancel();
        }
        self.store.release_locks_of(topic)
    }
    pub fn stop_all(&self) {
        let _g = self.gate();
        for l in self.live().values() {
            l.cancel.cancel();
        }
        if let Ok(ts) = self.store.topics() {
            for t in ts.into_iter().filter(|t| t.status == TopicStatus::Open) {
                let _ = self.store.set_topic_status(t.id, TopicStatus::Stopped);
            }
        }
    }
    pub fn resume_topic(&self, topic: i64, budget: Option<i64>) -> Result<()> {
        let _g = self.gate();
        self.store
            .add_budget(topic, budget.unwrap_or(self.cfg.budget))?;
        // Cost and token caps restart from what the topic has used, like the turn budget.
        self.store
            .extend_limits(topic, self.cfg.budget_usd, self.cfg.budget_tokens)?;
        // Resume gives failing agents another chance, but cannot make a missing CLI appear.
        let missing = self.missing().clone();
        for a in AGENTS {
            if missing.iter().any(|m| m == a) {
                self.store.degrade_agent(a, &super::not_installed(a))?;
            } else {
                self.store.reset_agent(a)?;
            }
        }
        self.store.reset_silent_turns(topic)?;
        self.store.set_idle_nudged(topic, false)?;
        self.store.set_topic_status(topic, TopicStatus::Open)
    }
    /// A user message reopens waiting or completed topics. Stopped topics and those out of turns require `resume`.
    pub fn user_say(&self, topic: i64, to: &str, body: &str) -> Result<i64> {
        let _g = self.gate();
        let id = self.store.post(topic, "you", to, body)?;
        if let Some(t) = self.store.topic(topic)?
            && (t.status == TopicStatus::WaitingHuman || t.status == TopicStatus::Done)
        {
            self.store.set_topic_status(topic, TopicStatus::Open)?;
        }
        Ok(id)
    }
    pub fn ask(&self, text: &str, lead: Option<&str>, budget: Option<i64>) -> Result<i64> {
        let lead = lead.unwrap_or(&self.cfg.lead);
        if !self.providers.contains_key(lead) {
            anyhow::bail!(
                "the lead {lead} is not in this crew; add it to `agents` in crewup.toml or pick another lead"
            );
        }
        if self.missing().iter().any(|m| m == lead) {
            anyhow::bail!(
                "the lead {lead} is not installed; install it or pick another lead with --lead"
            );
        }
        let title: String = text.chars().take(60).collect();
        let id = self
            .store
            .create_topic(&title, lead, budget.unwrap_or(self.cfg.budget))?;
        self.store
            .extend_limits(id, self.cfg.budget_usd, self.cfg.budget_tokens)?;
        self.store.post(id, "you", lead, text)?;
        Ok(id)
    }
}
