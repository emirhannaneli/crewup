//! Santral: kalıcı durumdan kimin uyanacağını türetir, adaptörü çağırır, sınırları uygular.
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
    /// agent -> MCP adresi
    pub mcp_urls: HashMap<String, String>,
    live: Mutex<HashMap<i64, Live>>,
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
        })
    }

    pub async fn run_loop(self: Arc<Self>, shutdown: CancellationToken) {
        crate::providers::reap_orphans(
            &self.project.join(".crewdeck/runs"),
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
        let agents = self.store.agents()?;
        for t in self
            .store
            .topics()?
            .into_iter()
            .filter(|t| t.status == "open")
        {
            let inflight = self.running_in(t.id) as i64;
            if t.spent + inflight >= t.budget {
                if inflight == 0 {
                    self.store.set_topic_status(t.id, "budget_exhausted")?;
                    self.store.post(
                        t.id,
                        "system",
                        "human",
                        &format!(
                            "Tur bütçesi bitti ({}/{}). Devam için `crew resume {}`.",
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

    /// Uyanacak kimse yok, topic hâlâ açık: lider bir kez dürtülür; sonra insana sorulur.
    fn idle(&self, topic: i64, lead: &str, agents: &[crate::store::AgentRow]) -> Result<()> {
        let lead_ok = agents
            .iter()
            .any(|r| r.id == lead && r.status != "degraded");
        if lead_ok && !self.store.idle_nudged(topic)? {
            self.store.post(topic, "system", lead, "Kimse çalışmıyor ve topic açık. İş bitti ise topic_done çağır; devam gerekiyorsa iş ata; karar kullanıcıdaysa ask_human çağır.")?;
            self.store.set_idle_nudged(topic, true)?;
        } else {
            self.store.post(
                topic,
                "system",
                "human",
                "Döngü durdu: uyanacak ajan kalmadı. Yön vermek için mesaj yaz.",
            )?;
            self.store.set_topic_status(topic, "waiting_human")?;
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
        let log = self.project.join(format!(".crewdeck/runs/{run}.log"));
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
                "crewdeck: \"{title}\" başlığında (topic {topic}) senin için {n} yeni mesaj var. topic_read ile oku, gerekeni yap, sonucu post ile yaz ve dur."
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
        // Kullanıcı durdurduysa bu bir hata değildir: ajan cezalandırılmaz.
        if note.as_deref() == Some(crate::providers::CANCELLED) {
            self.store.rewind_run(run)?;
            self.store.set_agent_status(agent, "idle")?;
            self.store.run_end(run, exit)?;
            return Ok(());
        }
        if let Some(s) = session {
            self.store.set_session(topic, agent, &s)?;
        }
        self.store.run_end(run, exit)?;
        let t = self.store.spend_turn(topic)?;
        let posted = self.store.posted_since(topic, agent, msg_before)?;
        let (failures, nomsg) = self.store.record_outcome(agent, !ok, posted)?;
        let alive = t.status == "open";
        if !ok {
            let why = note.unwrap_or_else(|| "bilinmeyen hata".into());
            self.store.post(
                topic,
                "system",
                "human",
                &format!("{agent} çalıştırması başarısız: {why}"),
            )?;
            if failures >= 2 {
                self.store.set_agent_status(agent, "degraded")?;
                self.store.post(topic, "system", "human", &format!("{agent} art arda {failures} kez başarısız oldu; 'degraded' durumda, dürtülmeyecek."))?;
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
                    &format!("{agent} mesaj yazmadan bitti."),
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
                &format!("{agent} mesaj yazmadan bitti."),
            )?;
            if nomsg >= 2 {
                self.store.set_topic_status(topic, "waiting_human")?;
            }
        }
        self.store.set_agent_status(agent, "idle")?;
        Ok(())
    }

    // ---- kullanıcı eylemleri ----
    pub fn stop_topic(&self, topic: i64) -> Result<()> {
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
        self.store
            .add_budget(topic, budget.unwrap_or(self.cfg.budget))?;
        for a in AGENTS {
            self.store.reset_agent(a)?;
        }
        self.store.set_idle_nudged(topic, false)?;
        self.store.set_topic_status(topic, "open")
    }
    /// Kullanıcı yazınca bekleyen/bitmiş topic canlanır; durdurulmuş ya da bütçesi bitmiş olan `resume` ister.
    pub fn user_say(&self, topic: i64, to: &str, body: &str) -> Result<i64> {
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

    /// Sahte ajan: prompt'tan topic'i okur, `act(store, topic, çağrı sayısı)` ile davranır; true dönerse "başarılı".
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
                    note: (!ok).then(|| "hata".into()),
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
        panic!("zaman aşımı: koşul gerçekleşmedi");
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
                                s.post(t, "claude", "codex", "şunu yap").unwrap();
                            } else {
                                s.topic_done(t, "claude", "tamam").unwrap();
                            }
                            true
                        }),
                    ),
                    fake(
                        "codex",
                        st,
                        20,
                        Arc::new(|s, t, _| {
                            s.post(t, "codex", "claude", "yaptım").unwrap();
                            true
                        }),
                    ),
                ]
            },
            Config::default(),
        );
        let t = d.ask("bir iş", None, None).unwrap();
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
        let t = d.ask("sonsuz", None, Some(4)).unwrap();
        until(|| st.topic(t).unwrap().unwrap().status == "budget_exhausted").await;
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(st.topic(t).unwrap().unwrap().spent, 4, "bütçe aşılmamalı");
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
        d.store.post(t, "you", "claude", "tekrar").unwrap();
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(
            st.topic(t).unwrap().unwrap().spent,
            2,
            "degraded ajan dürtülmemeli"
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
        // 1. tur sessiz; lider boşta dürtülür, 2. tur da sessiz -> waiting_human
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
                            s.ask_human(t, "claude", "hangisi?").unwrap();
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
            "waiting_human iken ajan uyanmamalı"
        );
        d.user_say(t, "claude", "ikincisi").unwrap();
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
            "ajan başına tek çalıştırma"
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
                        s.post(t, "claude", "human", "durum").unwrap();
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
            "dürtme tek sefer olmalı"
        );
        ct.cancel();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn crash_recovery_closes_orphans_and_resumes_from_state() {
        let st = Arc::new(Store::memory());
        let t = st.create_topic("x", "claude", 30).unwrap();
        st.post(t, "you", "claude", "merhaba").unwrap();
        st.run_start(t, "claude", 1, "", 0).unwrap();
        st.set_agent_status("claude", "running").unwrap();
        // "yeniden açılış": yeni santral aynı DB ile açılır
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
