//! The dispatcher uses persistent state to decide which agents to wake, calls their adapters and enforces limits.
use crate::config::Config;
use crate::providers::{Permissions, Provider, RunRequest};
use crate::store::{AGENTS, AgentStatus, Store, TopicStatus};
use anyhow::Result;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Longest time between two ticks when nothing signals a change.
const HEARTBEAT: Duration = Duration::from_secs(5);
const NOT_INSTALLED: &str = "not installed";
fn not_installed(agent: &str) -> String {
    format!("{NOT_INSTALLED}: `{agent}` was not found on PATH. Install it and restart crew.")
}

struct Live {
    agent: String,
    topic: i64,
    cancel: CancellationToken,
}

pub struct Dispatcher {
    pub store: Arc<Store>,
    pub cfg: Config,
    pub project: PathBuf,
    pub perms: Permissions,
    pub providers: HashMap<String, Arc<dyn Provider>>,
    /// Agent to MCP URL mapping
    pub mcp_urls: HashMap<String, String>,
    live: Mutex<HashMap<i64, Live>>,
    /// Agents whose CLI was not found at startup. They stay degraded, even across `resume`.
    missing: Mutex<Vec<String>>,
    /// Serialize ticks, stops, resumes and user messages so stopped topics cannot start new turns.
    gate: Mutex<()>,
}

impl Dispatcher {
    pub fn new(
        store: Arc<Store>,
        cfg: Config,
        project: PathBuf,
        perms: Permissions,
        providers: Vec<Arc<dyn Provider>>,
        mcp_urls: HashMap<String, String>,
    ) -> Arc<Self> {
        let providers = providers
            .into_iter()
            .map(|p| (p.id().to_string(), p))
            .collect();
        Arc::new(Self {
            store,
            cfg,
            project,
            perms,
            providers,
            mcp_urls,
            live: Mutex::new(HashMap::new()),
            missing: Mutex::new(Vec::new()),
            gate: Mutex::new(()),
        })
    }

    pub async fn run_loop(self: Arc<Self>, shutdown: CancellationToken) {
        crate::providers::reap_orphans(
            &self.project.join(".crewup/runs"),
            &["claude", "codex", "agy"],
        );
        let _ = self.store.recover();
        if self.cfg.log_keep_days > 0 {
            let n = crate::providers::prune_logs(
                &self.project.join(".crewup/runs"),
                Duration::from_secs(self.cfg.log_keep_days * 86_400),
            );
            if n > 0 {
                tracing::info!(
                    "deleted {n} run log(s) older than {} days",
                    self.cfg.log_keep_days
                );
            }
        }
        // Before the first tick, so an agent without a CLI never costs a turn.
        if let Err(e) = self.check_installed().await {
            tracing::error!("check_installed: {e:#}");
        }
        loop {
            if let Err(e) = self.tick() {
                tracing::error!("tick: {e:#}");
            }
            // Wake on a new message or a finished run (both call `Store::touch`) or a user action.
            // The heartbeat is only a safety net for state changed some other way.
            tokio::select! {
                _ = self.store.changed() => {}
                _ = tokio::time::sleep(HEARTBEAT) => {}
                _ = shutdown.cancelled() => break,
            }
        }
        self.stop_all();
    }

    /// Degrade agents whose CLI is missing, with the reason shown in the UI, and lift that
    /// degradation from agents that have since been installed.
    pub async fn check_installed(&self) -> Result<()> {
        let mut missing = Vec::new();
        for p in self.providers.values() {
            if !p.detect().await.installed {
                missing.push(p.id().to_string());
            }
        }
        let _g = self.gate();
        for a in self.store.agents()? {
            if missing.contains(&a.id) {
                self.store.degrade_agent(&a.id, &not_installed(&a.id))?;
            } else if a
                .reason
                .as_deref()
                .is_some_and(|r| r.starts_with(NOT_INSTALLED))
            {
                self.store.reset_agent(&a.id)?;
            }
        }
        *self.missing() = missing;
        Ok(())
    }
    fn missing(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
        self.missing.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn gate(&self) -> std::sync::MutexGuard<'_, ()> {
        self.gate.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn live(&self) -> std::sync::MutexGuard<'_, HashMap<i64, Live>> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// A system note for the user; it wakes no agent.
    fn note(&self, topic: i64, text: &str) -> Result<()> {
        self.store.post(topic, "system", "human", text)?;
        Ok(())
    }

    fn running(&self, agent: &str) -> bool {
        self.live().values().any(|l| l.agent == agent)
    }

    pub fn tick(self: &Arc<Self>) -> Result<()> {
        let _g = self.gate();
        let agents = self.store.agents()?;
        // Count live runs before reading `spent`. Since finish charges a turn before removing the run, we can overcount but never undercount.
        let live_counts: HashMap<i64, i64> = {
            let mut m = HashMap::new();
            for l in self.live().values() {
                *m.entry(l.topic).or_insert(0) += 1;
            }
            m
        };
        for t in self
            .store
            .topics()?
            .into_iter()
            .filter(|t| t.status == TopicStatus::Open)
        {
            let inflight = live_counts.get(&t.id).copied().unwrap_or(0);
            if let Some(why) = self.exhausted(&t, inflight)? {
                if inflight == 0 {
                    self.store
                        .set_topic_status(t.id, TopicStatus::BudgetExhausted)?;
                    self.note(
                        t.id,
                        &format!("{why}. Run `crew resume {}` to continue.", t.id),
                    )?;
                }
                continue;
            }
            let mut any_wakeable = false;
            let mut spawned = 0;
            for a in AGENTS {
                if !self.can_wake(a, &agents) {
                    continue;
                }
                let (n, upto) = self.store.pending(a, t.id)?;
                if n == 0 {
                    continue;
                }
                any_wakeable = true;
                if self.running(a) || self.live().len() >= self.cfg.max_parallel {
                    continue;
                }
                if t.spent + inflight + spawned >= t.budget {
                    continue;
                }
                self.spawn(a, t.id, n, upto)?;
                spawned += 1;
            }
            if !any_wakeable && inflight == 0 && spawned == 0 {
                self.idle(t.id, &t.lead, &agents)?;
            }
        }
        Ok(())
    }

    /// Which budget, if any, stops new runs in the topic. Cost and tokens are known only after a run
    /// ends, so a run in flight can overshoot those caps; the turn budget counts runs in flight.
    fn exhausted(&self, t: &crate::store::Topic, inflight: i64) -> Result<Option<String>> {
        if t.spent + inflight >= t.budget {
            return Ok(Some(format!(
                "Turn budget exhausted ({}/{})",
                t.spent, t.budget
            )));
        }
        if t.budget_usd.is_none() && t.budget_tokens.is_none() {
            return Ok(None);
        }
        let u = self.store.topic_usage(t.id)?;
        if let Some(max) = t.budget_usd
            && u.cost_usd.unwrap_or(0.0) >= max
        {
            return Ok(Some(format!(
                "Cost budget exhausted (${:.2}/${max:.2})",
                u.cost_usd.unwrap_or(0.0)
            )));
        }
        if let Some(max) = t.budget_tokens
            && u.tokens() >= max
        {
            return Ok(Some(format!(
                "Token budget exhausted ({}/{max} tokens)",
                u.tokens()
            )));
        }
        Ok(None)
    }

    /// An agent can be woken if it is in this crew (has a provider) and is not degraded.
    fn can_wake(&self, agent: &str, agents: &[crate::store::AgentRow]) -> bool {
        self.providers.contains_key(agent)
            && !agents
                .iter()
                .any(|r| r.id == agent && r.status == AgentStatus::Degraded)
    }

    /// If the topic is still open and no one can wake up, nudge the lead once, then ask the user.
    fn idle(&self, topic: i64, lead: &str, agents: &[crate::store::AgentRow]) -> Result<()> {
        if self.can_wake(lead, agents) && !self.store.idle_nudged(topic)? {
            self.store.post(topic, "system", lead, "No one is working and the topic is still open. Call topic_done if the work is complete, or assign tasks if more work is needed. If the user needs to decide, call ask_human.")?;
            self.store.set_idle_nudged(topic, true)?;
        } else {
            let wakeable: Vec<&str> = AGENTS
                .into_iter()
                .filter(|a| self.can_wake(a, agents))
                .collect();
            if self.store.park_if_idle(topic, &wakeable)? {
                self.note(topic, "The loop stopped because there are no agents left to wake. Send a message to give the team direction.")?;
            }
        }
        Ok(())
    }

    fn spawn(self: &Arc<Self>, agent: &str, topic: i64, n: i64, upto: i64) -> Result<()> {
        let Some(provider) = self.providers.get(agent).cloned() else {
            return Ok(());
        };
        let msg_before = self.store.last_msg_id(topic)?;
        let run = self
            .store
            .run_start(topic, agent, upto, "", self.store.nudged(agent, topic)?)?;
        let log = self.project.join(format!(".crewup/runs/{run}.log"));
        self.store.set_run_log(run, &log.to_string_lossy())?;
        self.store.mark_nudged(agent, topic, upto)?;
        self.store.set_agent_status(agent, AgentStatus::Running)?;
        let cancel = CancellationToken::new();
        self.live().insert(
            run,
            Live {
                agent: agent.into(),
                topic,
                cancel: cancel.clone(),
            },
        );
        let me = self.clone();
        let (agent, title) = (
            agent.to_string(),
            self.store
                .topic(topic)?
                .map(|t| t.title)
                .unwrap_or_default(),
        );
        tokio::spawn(async move {
            let prompt = format!(
                "crewup: You have {n} new messages in \"{title}\" (topic {topic}). Read them with topic_read, do what is needed, post the result and stop. Write to the user in the language the user writes in."
            );
            let req = RunRequest {
                project: me.project.clone(),
                prompt,
                session: me.store.session(topic, &agent).ok().flatten(),
                timeout: Duration::from_secs(me.cfg.run_timeout_min * 60),
                permissions: me.perms.clone(),
                shell_allow: me.cfg.shell_allow.clone(),
                // Re-read, so servers turned on or off with `/mcp` apply from the next run on.
                mcp_servers: Some(&me.project)
                    .filter(|p| p.join("crewup.toml").exists())
                    .and_then(|p| crate::config::Project::load(p).ok())
                    .map(|p| p.cfg.mcp_servers)
                    .unwrap_or_else(|| me.cfg.mcp_servers.clone()),
                user_settings: me.cfg.user_settings,
                model: me.cfg.models.get(&agent).cloned(),
                mcp_url: me.mcp_urls.get(&agent).cloned().unwrap_or_default(),
                log,
                cancel,
            };
            let out = provider.run(req).await;
            if let Err(e) = me.finish(run, &agent, topic, msg_before, out) {
                tracing::error!("finish: {e:#}");
            }
            me.live().remove(&run);
            // A free slot, a charged turn or a new status can let the next run start.
            me.store.touch();
        });
        Ok(())
    }

    fn finish(
        &self,
        run: i64,
        agent: &str,
        topic: i64,
        msg_before: i64,
        out: Result<crate::providers::RunOutcome>,
    ) -> Result<()> {
        let (ok, exit, note, session) = match out {
            Ok(o) => {
                if !o.usage.is_empty() {
                    self.store.set_run_usage(run, &o.usage)?;
                }
                (o.success, o.exit, o.note, o.session)
            }
            Err(e) => (false, -1, Some(format!("{e:#}")), None),
        };
        // A run is the unit of work: locks the agent forgot to release must not block others until the topic closes.
        let left = self.store.release_agent_locks(topic, agent)?;
        if left > 0 {
            tracing::info!("run {run}: released {left} lock(s) {agent} left in topic {topic}");
        }
        // A user cancellation does not count as an agent failure.
        if note.as_deref() == Some(crate::providers::CANCELLED) {
            self.store.rewind_run(run)?;
            self.store.set_agent_status(agent, AgentStatus::Idle)?;
            self.store.run_end(run, exit)?;
            return Ok(());
        }
        if let Some(s) = session {
            self.store.set_session(topic, agent, &s)?;
        }
        let Some((t, failures, nomsg, posted)) = self
            .store
            .finish_run(run, topic, agent, exit, !ok, msg_before)?
        else {
            return Ok(());
        };
        let alive = t.status == TopicStatus::Open;
        if !ok {
            let why = note.unwrap_or_else(|| "unknown error".into());
            self.note(topic, &format!("{agent} run failed: {why}"))?;
            if failures >= 2 {
                self.store.degrade_agent(agent, &why)?;
                self.note(topic, &format!("{agent} failed {failures} times in a row. Its status is now 'degraded' and it will no longer be nudged. Last error: {why}"))?;
                return Ok(());
            }
        } else {
            if let Some(n) = note {
                self.note(topic, &format!("{agent}: {n}"))?;
            }
            if !posted && alive {
                self.note(
                    topic,
                    &format!("{agent} finished without posting a message."),
                )?;
                if nomsg >= 2 {
                    self.store
                        .set_topic_status(topic, TopicStatus::WaitingHuman)?;
                }
            }
        }
        self.store.set_agent_status(agent, AgentStatus::Idle)?;
        Ok(())
    }
}

mod actions;
#[cfg(test)]
mod tests;
