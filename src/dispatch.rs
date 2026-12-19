//! The dispatcher uses persistent state to decide which agents to wake, calls their adapters and enforces limits.
use crate::config::Config;
use crate::providers::{Permissions, Provider, RunRequest};
use crate::store::{AGENTS, Store};
use anyhow::Result;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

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
            gate: Mutex::new(()),
        })
    }

    pub async fn run_loop(self: Arc<Self>, shutdown: CancellationToken) {
        crate::providers::reap_orphans(
            &self.project.join(".crewup/runs"),
            &["claude", "codex", "agy"],
        );
        let _ = self.store.recover();
        loop {
            if let Err(e) = self.tick() {
                tracing::error!("tick: {e:#}");
            }
            tokio::select! { _ = tokio::time::sleep(Duration::from_millis(250)) => {}, _ = shutdown.cancelled() => break }
        }
        self.stop_all();
    }

    fn running(&self, agent: &str) -> bool {
        self.live.lock().unwrap().values().any(|l| l.agent == agent)
    }
    fn running_in(&self, topic: i64) -> usize {
        self.live
            .lock()
            .unwrap()
            .values()
            .filter(|l| l.topic == topic)
            .count()
    }

    pub fn tick(self: &Arc<Self>) -> Result<()> {
        let _g = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let agents = self.store.agents()?;
        // Count live runs before reading `spent`. Since finish charges a turn before removing the run, we can overcount but never undercount.
        let live_counts: HashMap<i64, i64> = {
            let mut m = HashMap::new();
            for l in self.live.lock().unwrap().values() {
                *m.entry(l.topic).or_insert(0) += 1;
            }
            m
        };
        for t in self
            .store
            .topics()?
            .into_iter()
            .filter(|t| t.status == "open")
        {
            let inflight = live_counts.get(&t.id).copied().unwrap_or(0);
            if t.spent + inflight >= t.budget {
                if inflight == 0 {
                    self.store.set_topic_status(t.id, "budget_exhausted")?;
                    self.store.post(
                        t.id,
                        "system",
                        "human",
                        &format!(
                            "Turn budget exhausted ({}/{}). Run `crew resume {}` to continue.",
                            t.spent, t.budget, t.id
                        ),
                    )?;
                }
                continue;
            }
            let mut any_wakeable = false;
            let mut spawned = 0;
            for a in AGENTS {
                if agents.iter().any(|r| r.id == a && r.status == "degraded") {
                    continue;
                }
                let (n, upto) = self.store.pending(a, t.id)?;
                if n == 0 {
                    continue;
                }
                any_wakeable = true;
                if self.running(a) || self.live.lock().unwrap().len() >= self.cfg.max_parallel {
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

    /// If the topic is still open and no one can wake up, nudge the lead once, then ask the user.
    fn idle(&self, topic: i64, lead: &str, agents: &[crate::store::AgentRow]) -> Result<()> {
        let lead_ok = agents
            .iter()
            .any(|r| r.id == lead && r.status != "degraded");
        if lead_ok && !self.store.idle_nudged(topic)? {
            self.store.post(topic, "system", lead, "No one is working and the topic is still open. Call topic_done if the work is complete, or assign tasks if more work is needed. If the user needs to decide, call ask_human.")?;
            self.store.set_idle_nudged(topic, true)?;
        } else {
            let wakeable: Vec<&str> = agents
                .iter()
                .filter(|r| r.status != "degraded")
                .map(|r| r.id.as_str())
                .collect();
            if self.store.park_if_idle(topic, &wakeable)? {
                self.store.post(
                    topic,
                    "system",
                    "human",
                    "The loop stopped because there are no agents left to wake. Send a message to give the team direction.",
                )?;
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
        self.store.set_agent_status(agent, "running")?;
        let cancel = CancellationToken::new();
        self.live.lock().unwrap().insert(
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
                "crewup: You have {n} new messages in \"{title}\" (topic {topic}). Read them with topic_read, do what is needed, post the result and stop."
            );
            let req = RunRequest {
                project: me.project.clone(),
                prompt,
                session: me.store.session(topic, &agent).ok().flatten(),
                timeout: Duration::from_secs(me.cfg.run_timeout_min * 60),
                permissions: me.perms.clone(),
                shell_allow: me.cfg.shell_allow.clone(),
                mcp_url: me.mcp_urls.get(&agent).cloned().unwrap_or_default(),
                log,
                cancel,
            };
            let out = provider.run(req).await;
            if let Err(e) = me.finish(run, &agent, topic, msg_before, out) {
                tracing::error!("finish: {e:#}");
            }
            me.live.lock().unwrap().remove(&run);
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
            Ok(o) => (o.success, o.exit, o.note, o.session),
            Err(e) => (false, -1, Some(format!("{e:#}")), None),
        };
        // A user cancellation does not count as an agent failure.
        if note.as_deref() == Some(crate::providers::CANCELLED) {
            self.store.rewind_run(run)?;
            self.store.set_agent_status(agent, "idle")?;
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
        let alive = t.status == "open";
        if !ok {
            let why = note.unwrap_or_else(|| "unknown error".into());
            self.store.post(
                topic,
                "system",
                "human",
                &format!("{agent} run failed: {why}"),
            )?;
            if failures >= 2 {
                self.store.set_agent_status(agent, "degraded")?;
                self.store.post(topic, "system", "human", &format!("{agent} failed {failures} times in a row. Its status is now 'degraded' and it will no longer be nudged."))?;
                return Ok(());
            }
        } else if let Some(n) = note.filter(|_| ok) {
            self.store
                .post(topic, "system", "human", &format!("{agent}: {n}"))?;
            if !posted && alive {
                self.store.post(
                    topic,
                    "system",
                    "human",
                    &format!("{agent} finished without posting a message."),
                )?;
                if nomsg >= 2 {
                    self.store.set_topic_status(topic, "waiting_human")?;
                }
            }
        } else if !posted && alive {
            self.store.post(
                topic,
                "system",
                "human",
                &format!("{agent} finished without posting a message."),
            )?;
            if nomsg >= 2 {
                self.store.set_topic_status(topic, "waiting_human")?;
            }
        }
        self.store.set_agent_status(agent, "idle")?;
        Ok(())
    }

    // ---- user actions ----
    pub fn stop_topic(&self, topic: i64) -> Result<()> {
        let _g = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        self.store.set_topic_status(topic, "stopped")?;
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
        let _g = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        for l in self.live.lock().unwrap().values() {
            l.cancel.cancel();
        }
        if let Ok(ts) = self.store.topics() {
            for t in ts.into_iter().filter(|t| t.status == "open") {
                let _ = self.store.set_topic_status(t.id, "stopped");
            }
        }
    }
    pub fn resume_topic(&self, topic: i64, budget: Option<i64>) -> Result<()> {
        let _g = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        self.store
            .add_budget(topic, budget.unwrap_or(self.cfg.budget))?;
        for a in AGENTS {
            self.store.reset_agent(a)?;
        }
        self.store.set_idle_nudged(topic, false)?;
        self.store.set_topic_status(topic, "open")
    }
    /// A user message reopens waiting or completed topics. Stopped topics and those out of turns require `resume`.
    pub fn user_say(&self, topic: i64, to: &str, body: &str) -> Result<i64> {
        let _g = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let id = self.store.post(topic, "you", to, body)?;
        if let Some(t) = self.store.topic(topic)? {
            if t.status == "waiting_human" || t.status == "done" {
                self.store.set_topic_status(topic, "open")?;
            }
        }
        Ok(id)
    }
    pub fn ask(&self, text: &str, lead: Option<&str>, budget: Option<i64>) -> Result<i64> {
        let lead = lead.unwrap_or(&self.cfg.lead);
        let title: String = text.chars().take(60).collect();
        let id = self
            .store
            .create_topic(&title, lead, budget.unwrap_or(self.cfg.budget))?;
        self.store.post(id, "you", lead, text)?;
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{RunOutcome, fake::Fake};

    type Act = Arc<dyn Fn(&Store, i64, usize) -> bool + Send + Sync>;

    /// The fake agent reads the topic ID from the prompt and succeeds if `act(store, topic, call_count)` returns true.
    fn fake(id: &'static str, st: Arc<Store>, delay_ms: u64, act: Act) -> Arc<dyn Provider> {
        let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        Arc::new(Fake {
            id,
            delay: Duration::from_millis(delay_ms),
            script: Arc::new(move |r| {
                let topic: i64 = r
                    .prompt
                    .split("topic ")
                    .nth(1)
                    .and_then(|s| s.split(')').next())
                    .unwrap()
                    .parse()
                    .unwrap();
                let k = n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let ok = act(&st, topic, k);
                RunOutcome {
                    success: ok,
                    exit: if ok { 0 } else { 1 },
                    note: (!ok).then(|| "error".into()),
                    ..Default::default()
                }
            }),
        })
    }

    fn setup(
        mk: impl Fn(Arc<Store>) -> Vec<Arc<dyn Provider>>,
        cfg: Config,
    ) -> (Arc<Dispatcher>, Arc<Store>, CancellationToken) {
        let st = Arc::new(Store::memory());
        let d = Dispatcher::new(
            st.clone(),
            cfg,
            std::env::temp_dir(),
            Permissions::Workspace,
            mk(st.clone()),
            HashMap::new(),
        );
        let ct = CancellationToken::new();
        tokio::spawn(d.clone().run_loop(ct.clone()));
        (d, st, ct)
    }

    async fn until(mut f: impl FnMut() -> bool) {
        for _ in 0..200 {
            if f() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("timed out waiting for the condition");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn full_loop_lead_delegates_worker_replies_lead_closes() {
        let (d, st, ct) = setup(
            |st| {
                vec![
                    fake(
                        "claude",
                        st.clone(),
                        20,
                        Arc::new(|s, t, k| {
                            if k == 0 {
                                s.post(t, "claude", "codex", "do this").unwrap();
                            } else {
                                s.topic_done(t, "claude", "all done").unwrap();
                            }
                            true
                        }),
                    ),
                    fake(
                        "codex",
                        st,
                        20,
                        Arc::new(|s, t, _| {
                            s.post(t, "codex", "claude", "done").unwrap();
                            true
                        }),
                    ),
                ]
            },
            Config::default(),
        );
        let t = d.ask("a task", None, None).unwrap();
        until(|| st.topic(t).unwrap().unwrap().status == "done").await;
        assert_eq!(st.topic(t).unwrap().unwrap().spent, 3); // claude, codex, claude
        ct.cancel();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn budget_stops_ping_pong() {
        let (d, st, ct) = setup(
            |st| {
                vec![
                    fake(
                        "claude",
                        st.clone(),
                        5,
                        Arc::new(|s, t, _| {
                            s.post(t, "claude", "codex", "ping").unwrap();
                            true
                        }),
                    ),
                    fake(
                        "codex",
                        st,
                        5,
                        Arc::new(|s, t, _| {
                            s.post(t, "codex", "claude", "pong").unwrap();
                            true
                        }),
                    ),
                ]
            },
            Config::default(),
        );
        let t = d.ask("endless loop", None, Some(4)).unwrap();
        until(|| st.topic(t).unwrap().unwrap().status == "budget_exhausted").await;
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(
            st.topic(t).unwrap().unwrap().spent,
            4,
            "must stay within the turn budget"
        );
        d.resume_topic(t, Some(2)).unwrap();
        until(|| st.topic(t).unwrap().unwrap().spent == 6).await;
        ct.cancel();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_failures_degrade_agent() {
        let (d, st, ct) = setup(
            |st| {
                vec![fake(
                    "claude",
                    st,
                    5,
                    Arc::new(|s, t, _| {
                        let _ = (s, t);
                        false
                    }),
                )]
            },
            Config::default(),
        );
        let t = d.ask("x", None, None).unwrap();
        until(|| {
            st.agents()
                .unwrap()
                .iter()
                .any(|a| a.id == "claude" && a.status == "degraded")
        })
        .await;
        d.store.post(t, "you", "claude", "try again").unwrap();
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(
            st.topic(t).unwrap().unwrap().spent,
            2,
            "a degraded agent must not be nudged"
        );
        ct.cancel();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn silent_runs_send_topic_to_human() {
        let (d, st, ct) = setup(
            |st| vec![fake("claude", st, 5, Arc::new(|_, _, _| true))],
            Config::default(),
        );
        let t = d.ask("x", None, None).unwrap();
        // The lead gets an idle nudge after one silent turn. A second silent turn triggers waiting_human.
        until(|| st.topic(t).unwrap().unwrap().status == "waiting_human").await;
        ct.cancel();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn ask_human_pauses_and_user_reply_resumes() {
        let (d, st, ct) = setup(
            |st| {
                vec![fake(
                    "claude",
                    st,
                    5,
                    Arc::new(|s, t, k| {
                        if k == 0 {
                            s.ask_human(t, "claude", "which one?").unwrap();
                        } else {
                            s.topic_done(t, "claude", "ok").unwrap();
                        }
                        true
                    }),
                )]
            },
            Config::default(),
        );
        let t = d.ask("x", None, None).unwrap();
        until(|| st.topic(t).unwrap().unwrap().status == "waiting_human").await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(
            st.topic(t).unwrap().unwrap().spent,
            1,
            "agents must not wake while the topic is waiting_human"
        );
        d.user_say(t, "claude", "the second one").unwrap();
        until(|| st.topic(t).unwrap().unwrap().status == "done").await;
        ct.cancel();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stop_cancels_running_agent_without_penalty() {
        let (d, st, ct) = setup(
            |st| vec![fake("claude", st, 30_000, Arc::new(|_, _, _| true))],
            Config::default(),
        );
        let t = d.ask("x", None, None).unwrap();
        until(|| st.agents().unwrap().iter().any(|a| a.status == "running")).await;
        d.stop_topic(t).unwrap();
        until(|| st.agents().unwrap().iter().all(|a| a.status == "idle")).await;
        assert_eq!(st.agents().unwrap()[0].failures, 0);
        assert_eq!(st.topic(t).unwrap().unwrap().status, "stopped");
        ct.cancel();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn parallelism_is_bounded_per_agent_and_overall() {
        let peak = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let cur = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (p, c) = (peak.clone(), cur.clone());
        let (d, st, ct) = setup(
            move |st| {
                let (p, c) = (p.clone(), c.clone());
                vec![fake(
                    "claude",
                    st,
                    200,
                    Arc::new(move |s, t, _| {
                        let n = c.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                        p.fetch_max(n, std::sync::atomic::Ordering::SeqCst);
                        s.post(t, "claude", "human", "ok").unwrap();
                        c.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                        true
                    }),
                )]
            },
            Config::default(),
        );
        let a = d.ask("a", None, None).unwrap();
        let b = d.ask("b", None, None).unwrap();
        until(|| {
            st.topic(a).unwrap().unwrap().spent >= 1 && st.topic(b).unwrap().unwrap().spent >= 1
        })
        .await;
        assert_eq!(
            peak.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "only one run at a time per agent"
        );
        ct.cancel();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn lead_answering_nudge_with_status_does_not_loop() {
        let (d, st, ct) = setup(
            |st| {
                vec![fake(
                    "claude",
                    st,
                    5,
                    Arc::new(|s, t, _| {
                        s.post(t, "claude", "human", "status").unwrap();
                        true
                    }),
                )]
            },
            Config::default(),
        );
        let t = d.ask("x", None, None).unwrap();
        until(|| st.topic(t).unwrap().unwrap().status == "waiting_human").await;
        assert!(
            st.topic(t).unwrap().unwrap().spent <= 2,
            "the lead should be nudged only once"
        );
        ct.cancel();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn crash_recovery_closes_orphans_and_resumes_from_state() {
        let st = Arc::new(Store::memory());
        let t = st.create_topic("x", "claude", 30).unwrap();
        st.post(t, "you", "claude", "hello").unwrap();
        st.run_start(t, "claude", 1, "", 0).unwrap();
        st.set_agent_status("claude", "running").unwrap();
        // Simulate a restart by opening a new dispatcher on the same database.
        let d = Dispatcher::new(
            st.clone(),
            Config::default(),
            std::env::temp_dir(),
            Permissions::Workspace,
            vec![fake(
                "claude",
                st.clone(),
                5,
                Arc::new(|s, t, _| {
                    s.topic_done(t, "claude", "ok").unwrap();
                    true
                }),
            )],
            HashMap::new(),
        );
        let ct = CancellationToken::new();
        tokio::spawn(d.run_loop(ct.clone()));
        until(|| st.topic(t).unwrap().unwrap().status == "done").await;
        assert!(st.runs_active(None).unwrap().is_empty());
        ct.cancel();
    }
}
