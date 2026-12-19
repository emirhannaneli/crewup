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
fn only_ask_human_marks_a_question() {
    let s = Store::memory();
    let t = s.create_topic("x", "claude", 30).unwrap();
    s.ask_human(t, "claude", "which one?").unwrap();
    s.post(t, "claude", "human", "status").unwrap();
    assert_eq!(question_flags(&s.c()), [true, false]);
}
