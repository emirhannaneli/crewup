//! Render and interaction tests against a test backend.
use super::*;
use ratatui::{Terminal, backend::TestBackend};

fn setup(name: &str) -> (App, Store, Terminal<TestBackend>) {
    let dir = std::env::temp_dir().join(format!("crewup-tui-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".crewup")).unwrap();
    let proj = Project::load(&dir).unwrap();
    let st = Store::open(&proj.db()).unwrap();
    let app = App::new(proj, false).unwrap();
    (app, st, Terminal::new(TestBackend::new(130, 36)).unwrap())
}
fn screen(app: &mut App, term: &mut Terminal<TestBackend>) -> String {
    app.refresh().unwrap();
    term.draw(|f| app.draw(f)).unwrap();
    let buf = term.backend().buffer();
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}
fn has(text: &str, wants: &[&str]) {
    for w in wants {
        assert!(text.contains(w), "missing from screen: {w}\n{text}");
    }
}

#[test]
fn home_shows_composer_and_lists() {
    let (mut app, st, mut term) = setup("home");
    let a = st
        .create_topic("Refactor store locks", "claude", 30)
        .unwrap();
    st.post(a, "claude", "human", "Keep the old lock table or migrate?")
        .unwrap();
    st.set_topic_status(a, TopicStatus::WaitingHuman).unwrap();
    let b = st.create_topic("Release workflow", "claude", 30).unwrap();
    st.run_start(b, "codex", 0, "", 0).unwrap();
    let text = screen(&mut app, &mut term);
    has(
        &text,
        &[
            "What should the crew work on?",
            "new job",
            "Waiting on you · 1",
            "claude asks",
            "Running · 1",
            "codex working",
            "Ctrl+R",
        ],
    );
    // A click on the waiting row opens the job.
    let (r, _) = *app.hits.iter().find(|(_, h)| *h == Hit::Open(a)).unwrap();
    assert!(r.width > 20);
    app.open(a);
    assert_eq!(app.view, View::Job(a));
}

#[test]
fn job_shows_messages_sidebar_and_composer() {
    let (mut app, st, mut term) = setup("job");
    let t = st.create_topic("Add 2FA", "claude", 30).unwrap();
    st.post(t, "you", "claude", "Add 2FA to the login page")
        .unwrap();
    st.post(t, "codex", "claude", "Taking #1. Locking src/auth/**.")
        .unwrap();
    st.task_create(t, "claude", "TOTP API", "", Some("codex"))
        .unwrap();
    st.lock_files(t, "codex", &["src/auth/**".into()]).unwrap();
    app.refresh().unwrap();
    app.open(t);
    app.text = "@codex also rate-limit verify".into();
    let text = screen(&mut app, &mut term);
    has(
        &text,
        &[
            "#1 Add 2FA",
            "turns 0/30",
            "you → claude",
            "codex → claude",
            "Crew",
            "Tasks · 0/1 done",
            "TOTP API",
            "Locks",
            "src/auth/**",
            "message #1",
            "@codex also rate-limit verify",
        ],
    );
}

#[test]
fn questions_queue_and_answer_selection() {
    let (mut app, st, mut term) = setup("ask");
    let t = st.create_topic("Add 2FA", "claude", 30).unwrap();
    st.post(
        t,
        "codex",
        "human",
        "Rate limit per account or per IP?\n1. Per account\n2. Per IP",
    )
    .unwrap();
    st.post(t, "agy", "human", "Show a QR fallback?").unwrap();
    st.set_topic_status(t, TopicStatus::WaitingHuman).unwrap();
    app.refresh().unwrap();
    app.open(t);
    let text = screen(&mut app, &mut term);
    has(
        &text,
        &[
            "2 questions for you",
            "codex asks",
            "1. Per account",
            "2. Per IP",
            "3. Type your own answer…",
            "answer later",
        ],
    );
    // Tabs and options are clickable targets.
    assert!(app.hits.iter().any(|(_, h)| *h == Hit::Tab(1)));
    assert!(app.hits.iter().any(|(_, h)| *h == Hit::Option(2)));
    app.q_tab = 1;
    let text = screen(&mut app, &mut term);
    has(&text, &["agy asks", "1. Type your own answer…"]);
    // Answering one agent leaves the other's question open.
    st.post(t, "you", "codex", "Per account").unwrap();
    app.refresh().unwrap();
    assert_eq!(app.open_questions(t).len(), 1);
    assert_eq!(app.open_questions(t)[0].agent, "agy");
}

#[test]
fn picker_groups_filter_and_preview() {
    let (mut app, st, mut term) = setup("pick");
    let w = st
        .create_topic("Add 2FA to the login page", "claude", 30)
        .unwrap();
    st.post(
        w,
        "claude",
        "human",
        "Lock the account or ship recovery codes?",
    )
    .unwrap();
    st.set_topic_status(w, TopicStatus::WaitingHuman).unwrap();
    let r = st.create_topic("Release workflow", "claude", 30).unwrap();
    let s = st
        .create_topic("Refactor store locks", "claude", 30)
        .unwrap();
    st.set_topic_status(s, TopicStatus::Stopped).unwrap();
    let d = st.create_topic("Probe command", "claude", 30).unwrap();
    st.set_topic_status(d, TopicStatus::Done).unwrap();
    app.refresh().unwrap();
    app.view = View::Picker;
    let text = screen(&mut app, &mut term);
    has(
        &text,
        &[
            "resume a job",
            "find a job",
            "Waiting on you",
            "Running",
            "Earlier",
            "Add 2FA to the login page",
            "Refactor store locks",
            "claude asks",
            "Last messages",
        ],
    );
    let g = app.picker_groups();
    assert_eq!(
        (g[0].len(), g[1].len(), g[2].len()),
        (1, 1, 2),
        "waiting, running, earlier"
    );
    assert_eq!(g[1][0].id, r);
    app.filter = "#".to_string() + &s.to_string();
    let g = app.picker_groups();
    assert_eq!(g.iter().map(Vec::len).sum::<usize>(), 1);
    app.filter = "release".into();
    assert_eq!(app.picker_groups()[1][0].id, r);
}

#[test]
fn bell_rings_when_a_topic_starts_waiting() {
    let (mut app, st, _) = setup("bell");
    let t = st.create_topic("x", "claude", 30).unwrap();
    app.refresh().unwrap();
    assert!(!app.bell() || app.prev_status.contains_key(&t));
    st.set_topic_status(t, TopicStatus::BudgetExhausted)
        .unwrap();
    app.refresh().unwrap();
    assert!(app.bell());
    assert!(!app.bell(), "rings once per change");
}
