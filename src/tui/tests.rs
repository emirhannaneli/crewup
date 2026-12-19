//! Render and click tests against a test backend.
use super::*;
use ratatui::{Terminal, backend::TestBackend};

#[test]
fn renders_topics_messages_and_alerts() {
    let dir = std::env::temp_dir().join(format!("crewup-tui-{}", std::process::id()));
    std::fs::create_dir_all(dir.join(".crewup")).unwrap();
    let proj = Project::load(&dir).unwrap();
    let st = Store::open(&proj.db()).unwrap();
    let t = st.create_topic("Add 2FA", "claude", 30).unwrap();
    st.post(t, "you", "claude", "Add 2FA to the login page")
        .unwrap();
    st.task_create(t, "claude", "TOTP API", "", Some("codex"))
        .unwrap();
    st.lock_files(t, "agy", &["src/auth/**".into()]).unwrap();
    st.ask_human(t, "claude", "Which library?").unwrap();
    let mut app = App::new(proj, true).unwrap();
    let mut term = Terminal::new(TestBackend::new(120, 24)).unwrap();
    term.draw(|f| app.draw(f)).unwrap();
    let text: String = term
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect();
    for want in [
        "Topics",
        "Add 2FA",
        "waiting_human",
        "Which library?",
        "TOTP API",
        "src/auth/**",
        "FULL",
    ] {
        assert!(text.contains(want), "missing from screen: {want}");
    }
    assert!(
        !app.bell(),
        "the bell should stay silent on the first draw because the topic was already waiting"
    );
    // Clicks: second topic row selects it; a toolbar button is hit-testable; the message panel opens the input.
    let t2 = st.create_topic("second", "claude", 30).unwrap();
    app.refresh().unwrap();
    term.draw(|f| app.draw(f)).unwrap();
    assert!(app.buttons.len() == BUTTONS.len());
    app.select_at(app.r_topics.x + 2, app.r_topics.y + 1); // first row: newest topic
    assert_eq!(app.cur().unwrap().id, t2);
    app.select_at(app.r_topics.x + 2, app.r_topics.y + 2);
    assert_eq!(app.cur().unwrap().id, t);
    app.select_at(app.r_msgs.x + 3, app.r_msgs.y + 3);
    assert!(matches!(app.mode, Mode::Say));
    app.mode = Mode::Normal;
    st.set_topic_status(t, TopicStatus::BudgetExhausted)
        .unwrap();
    app.refresh().unwrap();
    assert!(app.bell());
}
