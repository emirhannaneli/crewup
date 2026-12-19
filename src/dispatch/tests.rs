//! End-to-end dispatcher tests with scripted fake providers.
use super::*;
use crate::providers::{RunOutcome, fake::Fake};

type Act = Arc<dyn Fn(&Store, i64, usize) -> bool + Send + Sync>;

/// The fake agent reads the topic ID from the prompt and succeeds if `act(store, topic, call_count)` returns true.
fn fake(id: &'static str, st: Arc<Store>, delay_ms: u64, act: Act) -> Arc<dyn Provider> {
    let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    Arc::new(Fake {
        id,
        delay: Duration::from_millis(delay_ms),
        missing: false,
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
    until(|| st.topic(t).unwrap().unwrap().status == TopicStatus::Done).await;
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
    until(|| st.topic(t).unwrap().unwrap().status == TopicStatus::BudgetExhausted).await;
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
            .any(|a| a.id == "claude" && a.status == AgentStatus::Degraded)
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
async fn run_end_releases_only_that_agents_locks() {
    let (d, st, ct) = setup(
        |st| {
            vec![fake(
                "claude",
                st,
                5,
                Arc::new(|s, t, _| {
                    s.lock_files(t, "claude", &["src/a.rs".into()]).unwrap();
                    s.post(t, "claude", "human", "edited a.rs, forgot to unlock")
                        .unwrap();
                    true
                }),
            )]
        },
        Config::default(),
    );
    let t = d.ask("x", None, None).unwrap();
    st.lock_files(t, "codex", &["src/b.rs".into()]).unwrap();
    until(|| st.topic(t).unwrap().unwrap().spent >= 1).await;
    until(|| {
        st.locks(Some(t))
            .unwrap()
            .iter()
            .all(|l| l.owner != "claude")
    })
    .await;
    let left: Vec<_> = st
        .locks(Some(t))
        .unwrap()
        .into_iter()
        .map(|l| l.path)
        .collect();
    assert_eq!(left, ["src/b.rs"], "another agent's lock must survive");
    ct.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_cli_is_never_woken_and_stays_degraded_across_resume() {
    let (d, st, ct) = setup(
        |st| {
            vec![
                fake("claude", st, 5, Arc::new(|_, _, _| true)),
                Arc::new(Fake {
                    id: "codex",
                    delay: Duration::ZERO,
                    missing: true,
                    script: Arc::new(|_| panic!("a missing CLI must not run")),
                }),
            ]
        },
        Config::default(),
    );
    let codex = |st: &Store| {
        st.agents()
            .unwrap()
            .into_iter()
            .find(|a| a.id == "codex")
            .unwrap()
    };
    until(|| codex(&st).status == AgentStatus::Degraded).await;
    assert!(codex(&st).reason.unwrap().starts_with("not installed"));
    let t = d.ask("x", None, None).unwrap();
    st.post(t, "you", "codex", "are you there?").unwrap();
    d.resume_topic(t, None).unwrap();
    assert_eq!(
        codex(&st).status,
        AgentStatus::Degraded,
        "resume must not revive a missing CLI"
    );
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(
        st.runs_active(Some(t))
            .unwrap()
            .iter()
            .all(|r| r.1 != "codex")
    );
    assert!(
        d.ask("y", Some("codex"), None).is_err(),
        "a missing lead is rejected"
    );
    ct.cancel();
}

#[tokio::test]
async fn installing_the_cli_lifts_the_degradation() {
    let st = Arc::new(Store::memory());
    st.degrade_agent("codex", &not_installed("codex")).unwrap();
    st.degrade_agent("agy", "usage limit").unwrap();
    let d = Dispatcher::new(
        st.clone(),
        Config::default(),
        std::env::temp_dir(),
        Permissions::Workspace,
        vec![
            fake("codex", st.clone(), 0, Arc::new(|_, _, _| true)),
            fake("agy", st.clone(), 0, Arc::new(|_, _, _| true)),
        ],
        HashMap::new(),
    );
    d.check_installed().await.unwrap();
    let status = |id: &str| {
        st.agents()
            .unwrap()
            .into_iter()
            .find(|a| a.id == id)
            .unwrap()
            .status
    };
    assert_eq!(status("codex"), AgentStatus::Idle);
    assert_eq!(
        status("agy"),
        AgentStatus::Degraded,
        "other failures stay until resume"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn run_usage_is_recorded_per_agent() {
    use crate::store::Usage;
    let st = Arc::new(Store::memory());
    let used = |cost| Usage {
        input: 100,
        output: 10,
        cache_read: 1000,
        cost_usd: cost,
    };
    let script = |id: &'static str, cost: Option<f64>| -> Arc<dyn Provider> {
        Arc::new(Fake {
            id,
            delay: Duration::from_millis(5),
            missing: false,
            script: Arc::new(move |_| RunOutcome {
                success: true,
                usage: used(cost),
                ..Default::default()
            }),
        })
    };
    let d = Dispatcher::new(
        st.clone(),
        Config::default(),
        std::env::temp_dir(),
        Permissions::Workspace,
        vec![script("claude", Some(0.5)), script("codex", None)],
        HashMap::new(),
    );
    let ct = CancellationToken::new();
    tokio::spawn(d.clone().run_loop(ct.clone()));
    // Two turns: one run each, with no idle nudge for the silent lead afterwards.
    let t = d.ask("x", None, Some(2)).unwrap();
    st.post(t, "you", "codex", "you too").unwrap();
    until(|| st.topic(t).unwrap().unwrap().status == TopicStatus::BudgetExhausted).await;
    let u = st.usage_by_agent(t).unwrap();
    assert_eq!(u[0], ("claude".to_string(), used(Some(0.5))));
    assert_eq!(u[1], ("codex".to_string(), used(None)));
    ct.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn cost_caps_stop_the_topic_and_resume_extends_them() {
    // Claude runs cost $1 each; claude and codex keep pinging each other.
    let st = Arc::new(Store::memory());
    let cfg = Config {
        budget_usd: Some(2.5),
        budget_tokens: None,
        ..Config::default()
    };
    let d = Dispatcher::new(
        st.clone(),
        cfg,
        std::env::temp_dir(),
        Permissions::Workspace,
        vec![
            fake_with_usage(st.clone(), "claude", "codex", Some(1.0)),
            fake_with_usage(st.clone(), "codex", "claude", None),
        ],
        HashMap::new(),
    );
    let ct = CancellationToken::new();
    tokio::spawn(d.clone().run_loop(ct.clone()));
    let t = d.ask("x", None, None).unwrap();
    until(|| st.topic(t).unwrap().unwrap().status == TopicStatus::BudgetExhausted).await;
    let cost = |st: &Store| st.topic_usage(t).unwrap().cost_usd.unwrap();
    assert_eq!(cost(&st), 3.0, "stops at the first check at or past $2.50");
    let note = st.messages(t, 0).unwrap().into_iter().last().unwrap().body;
    assert!(
        note.starts_with("Cost budget exhausted ($3.00/$2.50)"),
        "{note}"
    );
    d.resume_topic(t, None).unwrap();
    assert_eq!(st.topic(t).unwrap().unwrap().budget_usd, Some(5.5));
    until(|| st.topic(t).unwrap().unwrap().status == TopicStatus::BudgetExhausted).await;
    assert!(cost(&st) >= 5.5);
    ct.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn token_caps_stop_the_topic() {
    let st = Arc::new(Store::memory());
    let cfg = Config {
        budget_tokens: Some(2_500),
        ..Config::default()
    };
    let d = Dispatcher::new(
        st.clone(),
        cfg,
        std::env::temp_dir(),
        Permissions::Workspace,
        vec![
            fake_with_usage(st.clone(), "claude", "codex", None),
            fake_with_usage(st.clone(), "codex", "claude", None),
        ],
        HashMap::new(),
    );
    let ct = CancellationToken::new();
    tokio::spawn(d.clone().run_loop(ct.clone()));
    let t = d.ask("x", None, None).unwrap();
    until(|| st.topic(t).unwrap().unwrap().status == TopicStatus::BudgetExhausted).await;
    assert_eq!(st.topic_usage(t).unwrap().tokens(), 3_000);
    ct.cancel();
}

/// A fake agent that posts to `to` and reports 1000 tokens (and `cost`) per run.
fn fake_with_usage(
    st: Arc<Store>,
    id: &'static str,
    to: &'static str,
    cost: Option<f64>,
) -> Arc<dyn Provider> {
    let inner = fake(
        id,
        st,
        5,
        Arc::new(move |s, t, _| {
            s.post(t, id, to, "ping").unwrap();
            true
        }),
    );
    Arc::new(WithUsage(inner, cost))
}
struct WithUsage(Arc<dyn Provider>, Option<f64>);
#[async_trait::async_trait]
impl Provider for WithUsage {
    fn id(&self) -> &'static str {
        self.0.id()
    }
    async fn detect(&self) -> crate::providers::Detected {
        self.0.detect().await
    }
    fn install_mcp(&self, p: &std::path::Path, u: &str) -> Result<()> {
        self.0.install_mcp(p, u)
    }
    async fn run(&self, r: RunRequest) -> Result<RunOutcome> {
        let mut o = self.0.run(r).await?;
        o.usage = crate::store::Usage {
            input: 1_000,
            cost_usd: self.1,
            ..Default::default()
        };
        Ok(o)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn agents_outside_the_crew_do_not_keep_the_topic_open() {
    // Only claude is in the crew; a message to codex must not keep the loop waiting for it.
    let (d, st, ct) = setup(
        |st| vec![fake("claude", st, 5, Arc::new(|_, _, _| true))],
        Config::default(),
    );
    let t = d.ask("x", None, None).unwrap();
    st.post(t, "you", "codex", "hello?").unwrap();
    until(|| st.topic(t).unwrap().unwrap().status == TopicStatus::WaitingHuman).await;
    assert!(d.ask("y", Some("codex"), None).is_err());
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
    until(|| st.topic(t).unwrap().unwrap().status == TopicStatus::WaitingHuman).await;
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
    until(|| st.topic(t).unwrap().unwrap().status == TopicStatus::WaitingHuman).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        st.topic(t).unwrap().unwrap().spent,
        1,
        "agents must not wake while the topic is waiting_human"
    );
    d.user_say(t, "claude", "the second one").unwrap();
    until(|| st.topic(t).unwrap().unwrap().status == TopicStatus::Done).await;
    ct.cancel();
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_cancels_running_agent_without_penalty() {
    let (d, st, ct) = setup(
        |st| vec![fake("claude", st, 30_000, Arc::new(|_, _, _| true))],
        Config::default(),
    );
    let t = d.ask("x", None, None).unwrap();
    until(|| {
        st.agents()
            .unwrap()
            .iter()
            .any(|a| a.status == AgentStatus::Running)
    })
    .await;
    d.stop_topic(t).unwrap();
    until(|| {
        st.agents()
            .unwrap()
            .iter()
            .all(|a| a.status == AgentStatus::Idle)
    })
    .await;
    assert_eq!(st.agents().unwrap()[0].failures, 0);
    assert_eq!(st.topic(t).unwrap().unwrap().status, TopicStatus::Stopped);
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
    until(|| st.topic(a).unwrap().unwrap().spent >= 1 && st.topic(b).unwrap().unwrap().spent >= 1)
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
    until(|| st.topic(t).unwrap().unwrap().status == TopicStatus::WaitingHuman).await;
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
    st.set_agent_status("claude", AgentStatus::Running).unwrap();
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
    until(|| st.topic(t).unwrap().unwrap().status == TopicStatus::Done).await;
    assert!(st.runs_active(None).unwrap().is_empty());
    ct.cancel();
}
