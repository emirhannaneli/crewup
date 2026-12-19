//! Store behavior tests.
use super::*;

#[test]
fn claim_is_exclusive() {
    let s = Store::memory();
    let t = s.create_topic("x", "claude", 30).unwrap();
    let id = s.task_create(t, "claude", "a", "", None).unwrap();
    s.task_claim(id, "codex").unwrap();
    assert!(s.task_claim(id, "agy").is_err());
    s.task_claim(id, "codex").unwrap();
}
#[test]
fn locks_conflict_on_overlap() {
    let s = Store::memory();
    let t = s.create_topic("x", "claude", 30).unwrap();
    s.lock_files(t, "claude", &["src/auth/**".into()]).unwrap();
    assert!(
        s.lock_files(t, "agy", &["src/auth/login.rs".into()])
            .is_err()
    );
    s.lock_files(t, "agy", &["src/ui/a.rs".into()]).unwrap();
    s.unlock_files("claude", &["src/auth/**".into()]).unwrap();
    s.lock_files(t, "agy", &["src/auth/login.rs".into()])
        .unwrap();
}
#[test]
fn lock_paths_are_normalized_to_the_project() {
    let root = std::path::Path::new("/work/proj");
    let n = |p: &str| normalize_lock_path(p, root);
    for (input, want) in [
        ("src/a.rs", "src/a.rs"),
        ("./src//a.rs", "src/a.rs"),
        ("/work/proj/src/a.rs", "src/a.rs"),
        ("src/x/../a.rs", "src/a.rs"),
        ("src/auth/", "src/auth"),
        ("src/auth/**", "src/auth/**"),
        ("./src/auth/*", "src/auth/**"),
        ("/work/proj/", "**"),
        (".", "**"),
    ] {
        assert_eq!(n(input).unwrap(), want, "{input}");
    }
    for bad in [
        "../other/a.rs",
        "/work/projX/a.rs",
        "/etc/passwd",
        "src/../../a",
    ] {
        assert!(n(bad).is_err(), "{bad} must be rejected");
    }
}
#[test]
fn release_agent_locks_is_scoped_to_agent_and_topic() {
    let s = Store::memory();
    let a = s.create_topic("a", "claude", 30).unwrap();
    let b = s.create_topic("b", "claude", 30).unwrap();
    s.lock_files(a, "claude", &["x".into()]).unwrap();
    s.lock_files(b, "claude", &["y".into()]).unwrap();
    s.lock_files(a, "codex", &["z".into()]).unwrap();
    assert_eq!(s.release_agent_locks(a, "claude").unwrap(), 1);
    let left: Vec<_> = s.locks(None).unwrap().into_iter().map(|l| l.path).collect();
    assert_eq!(left, ["y", "z"]);
}
#[test]
fn pending_follows_nudge_cursor() {
    let s = Store::memory();
    let t = s.create_topic("x", "claude", 30).unwrap();
    s.post(t, "you", "claude", "hello").unwrap();
    s.post(t, "claude", "all", "my own message").unwrap();
    assert_eq!(s.pending("claude", t).unwrap().0, 1);
    assert_eq!(s.pending("codex", t).unwrap().0, 1);
    let (_, up) = s.pending("claude", t).unwrap();
    s.mark_nudged("claude", t, up).unwrap();
    assert_eq!(s.pending("claude", t).unwrap().0, 0);
}
#[test]
fn self_addressed_post_does_not_rearm_idle_nudge() {
    let s = Store::memory();
    let t = s.create_topic("x", "claude", 30).unwrap();
    s.set_idle_nudged(t, true).unwrap();
    s.post(t, "claude", "claude", "note to self").unwrap();
    assert!(s.idle_nudged(t).unwrap());
    s.post(t, "claude", "codex", "real message").unwrap();
    assert!(!s.idle_nudged(t).unwrap());
}
#[test]
fn park_if_idle_respects_a_message_that_just_arrived() {
    let s = Store::memory();
    let t = s.create_topic("x", "claude", 30).unwrap();
    s.post(t, "you", "codex", "late message").unwrap();
    assert!(!s.park_if_idle(t, &["claude", "codex"]).unwrap());
    assert_eq!(s.topic(t).unwrap().unwrap().status, TopicStatus::Open);
    let (_, up) = s.pending("codex", t).unwrap();
    s.mark_nudged("codex", t, up).unwrap();
    assert!(s.park_if_idle(t, &["claude", "codex"]).unwrap());
}
#[test]
fn finish_run_is_atomic_and_idempotent() {
    let s = Store::memory();
    let t = s.create_topic("x", "claude", 30).unwrap();
    let run = s.run_start(t, "codex", 0, "", 0).unwrap();
    let r = s.finish_run(run, t, "codex", 0, false, 0).unwrap().unwrap();
    assert_eq!(r.0.spent, 1);
    assert!(
        s.finish_run(run, t, "codex", 0, false, 0)
            .unwrap()
            .is_none(),
        "second finish must not double-charge"
    );
    assert_eq!(s.topic(t).unwrap().unwrap().spent, 1);
}
#[test]
fn recover_lifts_degradation() {
    let s = Store::memory();
    s.degrade_agent("agy", "permission denied").unwrap();
    s.recover().unwrap();
    let a = s
        .agents()
        .unwrap()
        .into_iter()
        .find(|a| a.id == "agy")
        .unwrap();
    assert_eq!(a.status, AgentStatus::Idle);
    assert_eq!(a.failures, 0);
    assert_eq!(a.reason, None);
}
#[test]
fn recover_after_read_still_redelivers() {
    let s = Store::memory();
    let t = s.create_topic("x", "claude", 30).unwrap();
    s.post(t, "you", "codex", "task").unwrap();
    let before = s.nudged("codex", t).unwrap();
    let (_, up) = s.pending("codex", t).unwrap();
    s.run_start(t, "codex", up, "", before).unwrap();
    s.mark_nudged("codex", t, up).unwrap();
    s.topic_read("codex", t, None).unwrap(); // The agent read the message, advancing last_read.
    s.recover().unwrap();
    assert_eq!(s.pending("codex", t).unwrap().0, 1);
}
#[test]
fn recover_rewinds_nudge_cursor_of_interrupted_runs() {
    let s = Store::memory();
    let t = s.create_topic("x", "claude", 30).unwrap();
    s.post(t, "you", "codex", "task").unwrap();
    let (_, up) = s.pending("codex", t).unwrap();
    s.mark_nudged("codex", t, up).unwrap();
    s.run_start(t, "codex", up, "", 0).unwrap();
    assert_eq!(s.pending("codex", t).unwrap().0, 0);
    assert_eq!(s.recover().unwrap(), 1);
    assert_eq!(
        s.pending("codex", t).unwrap().0,
        1,
        "the interrupted turn should be retried"
    );
}
#[test]
fn human_messages_wake_nobody_and_only_lead_finishes() {
    let s = Store::memory();
    let t = s.create_topic("x", "claude", 30).unwrap();
    s.post(t, "codex", "human", "question").unwrap();
    assert_eq!(s.pending("claude", t).unwrap().0, 0);
    assert!(s.topic_done(t, "codex", "finished").is_err());
    s.topic_done(t, "claude", "finished").unwrap();
    assert_eq!(s.topic(t).unwrap().unwrap().status, TopicStatus::Done);
}

#[test]
fn latest_unfinished_skips_done_topics() {
    let s = Store::memory();
    assert_eq!(s.latest_unfinished().unwrap(), None);
    let a = s.create_topic("a", "claude", 30).unwrap();
    let b = s.create_topic("b", "claude", 30).unwrap();
    s.set_topic_status(b, TopicStatus::Done).unwrap();
    assert_eq!(s.latest_unfinished().unwrap(), Some(a));
    s.set_topic_status(a, TopicStatus::Stopped).unwrap();
    assert_eq!(s.latest_unfinished().unwrap(), Some(a));
}

fn question_flags(c: &Connection) -> Vec<bool> {
    c.prepare("SELECT question FROM messages ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn migrate_adds_question_flag_to_old_databases() {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(
        "CREATE TABLE agents(id TEXT PRIMARY KEY, provider TEXT NOT NULL);
        INSERT INTO agents VALUES('claude','claude');
        CREATE TABLE messages(id INTEGER PRIMARY KEY AUTOINCREMENT, topic INTEGER NOT NULL, sender TEXT NOT NULL,
          recipient TEXT NOT NULL, body TEXT NOT NULL, ts INTEGER NOT NULL DEFAULT 0);
        INSERT INTO messages(topic,sender,recipient,body) VALUES
          (1,'claude','human','which one?'), (1,'claude','human','DONE: ok'), (1,'claude','all','hi');",
    )
    .unwrap();
    migrate(&c).unwrap();
    // A second run must be a no-op.
    migrate(&c).unwrap();
    assert_eq!(question_flags(&c), [true, false, false]);
}

#[test]
fn degrade_records_reason_and_reset_clears_it() {
    let s = Store::memory();
    let get = |s: &Store| {
        s.agents()
            .unwrap()
            .into_iter()
            .find(|a| a.id == "codex")
            .unwrap()
    };
    s.degrade_agent("codex", "usage limit").unwrap();
    let a = get(&s);
    assert_eq!(a.status, AgentStatus::Degraded);
    assert_eq!(a.reason.as_deref(), Some("usage limit"));
    s.reset_agent("codex").unwrap();
    let a = get(&s);
    assert_eq!(a.status, AgentStatus::Idle);
    assert_eq!(a.reason, None);
}

#[test]
fn only_ask_human_marks_a_question() {
    let s = Store::memory();
    let t = s.create_topic("x", "claude", 30).unwrap();
    s.ask_human(t, "claude", "which one?").unwrap();
    s.post(t, "claude", "human", "status").unwrap();
    assert_eq!(question_flags(&s.c()), [true, false]);
}

#[test]
fn silent_turns_are_counted_per_topic() {
    let s = Store::memory();
    let a = s.create_topic("a", "claude", 30).unwrap();
    let b = s.create_topic("b", "claude", 30).unwrap();
    let silent = |t| {
        let run = s.run_start(t, "codex", 0, "", 0).unwrap();
        s.finish_run(run, t, "codex", 0, false, s.last_msg_id(t).unwrap())
            .unwrap()
            .unwrap()
            .2
    };
    assert_eq!(silent(a), 1);
    // A silent turn in another topic must not count toward this one.
    assert_eq!(silent(b), 1);
    assert_eq!(silent(a), 2);
    // Posting resets only the topic posted to.
    s.post(a, "codex", "all", "hi").unwrap();
    assert_eq!(silent(a), 1);
    assert_eq!(silent(b), 2);
    s.reset_silent_turns(b).unwrap();
    assert_eq!(silent(b), 1);
}

#[test]
fn topic_read_skips_history_already_in_the_session() {
    let s = Store::memory();
    let t = s.create_topic("x", "claude", 30).unwrap();
    s.post(t, "you", "claude", "one").unwrap();
    // No session yet: full history.
    let r = s.topic_read("claude", t, None).unwrap();
    assert_eq!((r.earlier, r.messages.len()), (0, 1));
    let two = s.post(t, "codex", "claude", "two").unwrap();
    // Still no session (e.g. the run was interrupted): full history again.
    assert_eq!(s.topic_read("claude", t, None).unwrap().messages.len(), 2);
    s.set_session(t, "claude", "sid").unwrap();
    s.post(t, "you", "claude", "three").unwrap();
    let r = s.topic_read("claude", t, None).unwrap();
    assert_eq!(r.earlier, 2);
    let bodies: Vec<_> = r.messages.iter().map(|m| m.body.as_str()).collect();
    assert_eq!(bodies, ["three"]);
    // An explicit `since` still wins.
    assert_eq!(
        s.topic_read("claude", t, Some(0)).unwrap().messages.len(),
        3
    );
    assert_eq!(
        s.topic_read("claude", t, Some(two - 1))
            .unwrap()
            .messages
            .len(),
        2
    );
}

#[test]
fn migrate_adds_silent_turn_counter_to_reads() {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(
        "CREATE TABLE agents(id TEXT PRIMARY KEY, provider TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'idle',
          failures INTEGER NOT NULL DEFAULT 0, nomsg INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE messages(id INTEGER PRIMARY KEY AUTOINCREMENT, topic INTEGER NOT NULL, sender TEXT NOT NULL,
          recipient TEXT NOT NULL, body TEXT NOT NULL, ts INTEGER NOT NULL DEFAULT (unixepoch()));
        CREATE TABLE reads(agent TEXT NOT NULL, topic INTEGER NOT NULL, last_read INTEGER NOT NULL DEFAULT 0,
          nudged INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(agent, topic));
        INSERT INTO reads(agent,topic,last_read) VALUES('codex',1,5);",
    )
    .unwrap();
    migrate(&c).unwrap();
    let n: i64 = c
        .query_row("SELECT nomsg FROM reads WHERE agent='codex'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(n, 0);
}

#[test]
fn migrate_adds_usage_columns_to_runs() {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(
        "CREATE TABLE agents(id TEXT PRIMARY KEY, provider TEXT NOT NULL, reason TEXT);
        CREATE TABLE messages(id INTEGER PRIMARY KEY, topic INTEGER, sender TEXT, recipient TEXT, body TEXT, question INTEGER);
        CREATE TABLE runs(id INTEGER PRIMARY KEY AUTOINCREMENT, topic INTEGER NOT NULL, agent TEXT NOT NULL);
        INSERT INTO runs(topic,agent) VALUES(1,'claude');",
    )
    .unwrap();
    migrate(&c).unwrap();
    migrate(&c).unwrap();
    let cost: Option<f64> = c
        .query_row("SELECT cost_usd FROM runs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(cost, None);
}

#[test]
fn usage_display_is_compact() {
    let u = |n, cost| Usage {
        input: n,
        cost_usd: cost,
        ..Default::default()
    };
    assert_eq!(u(950, None).to_string(), "950 tok");
    assert_eq!(u(12_345, Some(0.5)).to_string(), "12.3k tok · $0.50");
    assert_eq!(u(2_500_000, None).to_string(), "2.5M tok");
    let mut t = u(1, None);
    t.add(&u(1, Some(1.0)));
    assert_eq!(t.cost_usd, Some(1.0), "a priced run makes the total priced");
}
