//! Render and interaction tests against a test backend.
use super::*;
use ratatui::{Terminal, backend::TestBackend};

fn setup(name: &str) -> (App, Store, Terminal<TestBackend>) {
    let dir = std::env::temp_dir().join(format!("crewup-tui-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".crewup")).unwrap();
    let proj = Project::load(&dir).unwrap();
    let st = Store::open(&proj.db()).unwrap();
    let mut app = App::new(proj, false).unwrap();
    // Keep the user's own skills and MCP servers out of the tests.
    app.home = None;
    app.rescan();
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
    st.ask_human(a, "claude", "Keep the old lock table or migrate?")
        .unwrap();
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
    // Messenger layout: the user's message sits right of the agent's.
    let col = |needle: &str| {
        text.lines()
            .find_map(|l| l.find(needle).map(|b| l[..b].chars().count()))
            .unwrap_or_else(|| panic!("missing: {needle}"))
    };
    assert!(col("Add 2FA to the login page") > col("Taking #1. Locking src/auth/**.") + 20);
}

#[test]
fn job_shows_token_use_and_cost() {
    use crate::store::Usage;
    let (mut app, st, mut term) = setup("usage");
    let t = st.create_topic("Add 2FA", "claude", 30).unwrap();
    st.post(t, "you", "claude", "go").unwrap();
    for (agent, u) in [
        (
            "claude",
            Usage {
                input: 1_000,
                output: 500,
                cache_read: 300_000,
                cost_usd: Some(1.25),
            },
        ),
        (
            "codex",
            Usage {
                input: 40_000,
                output: 2_000,
                cache_read: 0,
                cost_usd: None,
            },
        ),
    ] {
        let run = st.run_start(t, agent, 0, "", 0).unwrap();
        st.set_run_usage(run, &u).unwrap();
    }
    // A $5 cap on top of the $1.25 already used.
    st.extend_limits(t, Some(5.0), None).unwrap();
    app.refresh().unwrap();
    app.open(t);
    let text = screen(&mut app, &mut term);
    has(
        &text,
        &[
            "turns 0/30 · 343.5k tok · $1.25 (cap $6.25)",
            "301.5k tok · $1.25",
            "42.0k tok",
        ],
    );
}

#[test]
fn working_agents_show_without_the_sidebar() {
    let (mut app, st, _) = setup("working");
    let mut term = Terminal::new(TestBackend::new(80, 30)).unwrap();
    let t = st.create_topic("x", "claude", 30).unwrap();
    st.run_start(t, "codex", 0, "", 0).unwrap();
    app.refresh().unwrap();
    app.open(t);
    let text = screen(&mut app, &mut term);
    has(&text, &["codex is working…", " working"]);
    assert!(!text.contains("● open"), "the header says working instead");
}

#[test]
fn long_composer_text_wraps_and_keeps_the_cursor_in_view() {
    let (mut app, st, mut term) = setup("wrap");
    let t = st.create_topic("x", "claude", 30).unwrap();
    app.refresh().unwrap();
    app.open(t);
    app.text = format!("{}END", "abcdefghij".repeat(40));
    let text = screen(&mut app, &mut term);
    has(&text, &["END█"]);
    let rows = app.composer_lines(130, usize::MAX);
    assert!(rows.len() >= 4, "400 columns wrap onto several rows");
    assert!(
        rows.iter().all(|l| l.width() <= 130 - 6),
        "rows fit inside the box"
    );
    let tail = app.composer_lines(130, 2);
    assert_eq!(tail.len(), 2);
    assert_eq!(tail[1], rows[rows.len() - 1], "the cursor row is kept");

    app.view = View::Home;
    app.text = format!("{}HOME", "klmnopqrst".repeat(40));
    has(&screen(&mut app, &mut term), &["HOME█"]);
}

#[test]
fn scrolling_up_stops_at_the_oldest_message() {
    let (mut app, st, mut term) = setup("scroll");
    let t = st.create_topic("x", "claude", 30).unwrap();
    for i in 0..30 {
        st.post(t, "codex", "claude", &format!("message number {i}"))
            .unwrap();
    }
    app.refresh().unwrap();
    app.open(t);
    app.scroll = 10_000;
    let text = screen(&mut app, &mut term);
    has(&text, &["message number 0 "]);
    let max = app.scroll;
    assert!(max > 0 && max < 10_000, "scroll is clamped: {max}");
    // The screen stays full: messages after the top one are still shown.
    has(&text, &["message number 5 "]);
    app.scroll += 5;
    screen(&mut app, &mut term);
    assert_eq!(app.scroll, max, "extra Up presses do not pile up");
}

#[test]
fn selected_rows_use_dark_text() {
    let (mut app, st, mut term) = setup("select");
    let t = st
        .create_topic("Refactor store locks", "claude", 30)
        .unwrap();
    st.ask_human(t, "claude", "Keep the old lock table?")
        .unwrap();
    app.refresh().unwrap();
    app.view = View::Picker;
    let text = screen(&mut app, &mut term);
    let (y, line) = text
        .lines()
        .enumerate()
        .find(|(_, l)| l.contains("#1   Refactor store locks"))
        .unwrap();
    let x = line
        .find("Refactor")
        .map(|b| line[..b].chars().count())
        .unwrap();
    let cell = &term.backend().buffer()[(x as u16, y as u16)];
    assert_eq!(cell.bg, draw::SELECT_BG, "row {y}: {line}\n{text}");
    assert_eq!(cell.fg, BG);
}

#[test]
fn questions_queue_and_answer_selection() {
    let (mut app, st, mut term) = setup("ask");
    let t = st.create_topic("Add 2FA", "claude", 30).unwrap();
    st.ask_human(
        t,
        "codex",
        "Rate limit per account or per IP?\n1. Per account\n2. Per IP",
    )
    .unwrap();
    st.ask_human(t, "agy", "Show a QR fallback?").unwrap();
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
fn status_post_after_question_keeps_the_question() {
    let (mut app, st, mut term) = setup("status");
    let t = st.create_topic("Rename leftovers", "claude", 30).unwrap();
    st.ask_human(t, "claude", "Delete the old config?\n1. Yes\n2. No")
        .unwrap();
    st.post(t, "claude", "human", "Asked the user; waiting.")
        .unwrap();
    app.refresh().unwrap();
    app.open(t);
    let qs = app.open_questions(t);
    assert_eq!(qs.len(), 1);
    assert!(qs[0].body.starts_with("Delete the old config?"));
    let text = screen(&mut app, &mut term);
    has(&text, &["claude asks", "1. Yes", "2. No"]);
}

#[test]
fn picker_groups_filter_and_preview() {
    let (mut app, st, mut term) = setup("pick");
    let w = st
        .create_topic("Add 2FA to the login page", "claude", 30)
        .unwrap();
    st.ask_human(w, "claude", "Lock the account or ship recovery codes?")
        .unwrap();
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

#[tokio::test]
async fn composer_cursor_moves_edits_in_place_and_is_drawn() {
    let (mut app, st, mut term) = setup("cursor");
    let t = st.create_topic("x", "claude", 30).unwrap();
    app.refresh().unwrap();
    app.open(t);
    let none = KeyModifiers::NONE;
    let ctrl = KeyModifiers::CONTROL;
    for c in "fix the bug".chars() {
        app.edit(KeyCode::Char(c), none);
    }
    // Ctrl+Left jumps a word, Home/End go to the line edges, typing inserts at the cursor.
    app.edit(KeyCode::Left, ctrl);
    app.edit(KeyCode::Char('o'), none);
    app.edit(KeyCode::Char('n'), none);
    app.edit(KeyCode::Char('e'), none);
    app.edit(KeyCode::Char(' '), none);
    assert_eq!(app.text, "fix the one bug");
    app.edit(KeyCode::Home, none);
    app.edit(KeyCode::Delete, none);
    assert_eq!(app.text, "ix the one bug");
    assert_eq!(app.cursor(), 0);
    // The cursor sits on "i": drawn inverted, with no block at the end.
    let text = screen(&mut app, &mut term);
    has(&text, &["> ix the one bug"]);
    assert!(!text.contains("bug█"));
    app.edit(KeyCode::Char('e'), ctrl);
    has(&screen(&mut app, &mut term), &["bug█"]);

    // Ctrl+A goes to the line start instead of opening questions; Ctrl+W deletes a word.
    app.press_key(KeyCode::Char('a'), ctrl).await;
    assert_eq!(app.cursor(), 0);
    app.edit(KeyCode::End, none);
    app.press_key(KeyCode::Char('w'), ctrl).await;
    assert_eq!(app.text, "ix the one ");

    // Up/Down move between lines of a multi-line message, then scroll the chat.
    app.set_text("one\ntwo".into());
    app.press_key(KeyCode::Up, none).await;
    assert_eq!(app.cursor(), 3);
    assert_eq!(app.scroll, 0);
    app.press_key(KeyCode::Up, none).await;
    assert_eq!(app.scroll, 1);

    // Ctrl+O toggles the agent output; Esc goes back to the chat first.
    app.clear_text();
    app.press_key(KeyCode::Char('o'), ctrl).await;
    assert!(app.output);
    has(
        &screen(&mut app, &mut term),
        &["No agent is working right now"],
    );
    app.press_key(KeyCode::Esc, none).await;
    assert!(!app.output);
    assert_eq!(app.view, View::Job(t));
}

#[test]
fn a_tall_composer_keeps_the_cursor_row_in_view() {
    let (mut app, _st, _) = setup("tall");
    app.set_text("a\nb\nc\nd\ne".into());
    app.tail = app.text.len(); // cursor on the first line
    let rows = app.composer_lines(40, 2);
    assert_eq!(rows.len(), 2);
    assert!(rows[0].to_string().contains('a'), "{rows:?}");
}

#[tokio::test]
async fn slash_opens_a_filtered_command_menu() {
    let (mut app, st, mut term) = setup("slash");
    let t = st.create_topic("x", "claude", 30).unwrap();
    app.refresh().unwrap();
    app.open(t);
    let none = KeyModifiers::NONE;
    assert!(app.edit(KeyCode::Char('/'), none));
    let text = screen(&mut app, &mut term);
    has(
        &text,
        &["/stop", "/budget N", "/output", "/jobs", "Tab complete"],
    );
    assert!(app.hits.iter().any(|(_, h)| *h == Hit::Command(0)));

    // Typing filters; Tab completes a command that takes an argument.
    app.edit(KeyCode::Char('b'), none);
    assert_eq!(app.command_menu().len(), 1);
    assert!(app.key_menu(KeyCode::Tab, none).await);
    assert_eq!(app.text, "/budget ");
    assert!(
        app.command_menu().is_empty(),
        "menu closes once an argument starts"
    );

    // Enter runs a command without an argument.
    app.text = "/ou".into();
    assert!(app.key_menu(KeyCode::Enter, none).await);
    assert!(app.output);
    assert!(app.text.is_empty());

    // On home, /jobs opens the picker.
    app.view = View::Home;
    app.text = "/".into();
    has(&screen(&mut app, &mut term), &["/jobs", "/help"]);
    assert!(app.key_menu(KeyCode::Enter, none).await);
    assert_eq!(app.view, View::Picker);

    // Text that is not a bare `/prefix` keeps the menu closed.
    app.view = View::Home;
    app.text = "/src/main.rs is broken".into();
    assert!(app.command_menu().is_empty());
}

#[tokio::test]
async fn skills_are_slash_commands() {
    let (mut app, _st, mut term) = setup("skills");
    let dir = app.proj.root.join(".claude/skills/review");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        "---\nname: review\ndescription: Review the diff\n---\n",
    )
    .unwrap();
    // A skill named like a built-in command stays hidden behind it.
    let dir = app.proj.root.join(".claude/skills/jobs");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("SKILL.md"), "---\nname: jobs\n---\n").unwrap();
    app.rescan();
    let none = KeyModifiers::NONE;
    app.text = "/".into();
    has(
        &screen(&mut app, &mut term),
        &["/review [args]", "Review the diff", "/mcp [NAME]"],
    );
    assert_eq!(
        app.command_menu()
            .iter()
            .filter(|c| c.name == "jobs")
            .count(),
        1
    );
    // Enter on a skill completes it so the request can be typed.
    app.text = "/rev".into();
    assert!(app.key_menu(KeyCode::Enter, none).await);
    assert_eq!(app.text, "/review ");
    assert!(app.is_command("/review fix the parser"));
    assert!(!app.is_command("/src/main.rs is broken"));
    let s = app.skill("review").unwrap().clone();
    assert_eq!(
        input::skill_prompt(&s, "fix the parser"),
        "Use the `review` skill (.claude/skills/review/SKILL.md).\n\nfix the parser"
    );
    assert!(app.skill("jobs").is_none());
}

#[tokio::test]
async fn mcp_lists_servers_and_toggles_them() {
    let (mut app, _st, mut term) = setup("mcp");
    let root = app.proj.root.clone();
    std::fs::write(
        root.join(".mcp.json"),
        r#"{"mcpServers":{"crewup":{},"context7":{},"github":{}}}"#,
    )
    .unwrap();
    std::fs::write(root.join("crewup.toml"), "lead = \"claude\"\n").unwrap();
    let none = KeyModifiers::NONE;
    // `/mcp` opens the server list.
    app.text = "/mcp".into();
    assert!(app.key_menu(KeyCode::Enter, none).await);
    assert_eq!(app.text, "/mcp ");
    has(
        &screen(&mut app, &mut term),
        &["/mcp context7", "/mcp github", "off · claude"],
    );
    assert!(!screen(&mut app, &mut term).contains("/mcp crewup"));
    // Enter turns the selected server on, writes crewup.toml and keeps the list open on it.
    app.key_menu(KeyCode::Down, none).await;
    assert!(app.key_menu(KeyCode::Enter, none).await);
    assert_eq!(app.proj.cfg.mcp_servers, ["github"]);
    assert_eq!(app.text, "/mcp ");
    assert_eq!(app.cmd_sel, 1);
    let toml = std::fs::read_to_string(root.join("crewup.toml")).unwrap();
    assert!(toml.contains("mcp_servers = [\"github\"]"), "{toml}");
    assert_eq!(Project::load(&root).unwrap().cfg.mcp_servers, ["github"]);
    has(&screen(&mut app, &mut term), &["on  · claude"]);
    // And off again.
    assert!(app.key_menu(KeyCode::Enter, none).await);
    assert!(app.proj.cfg.mcp_servers.is_empty());
}

#[test]
fn start_opens_picker_or_job() {
    let (mut app, st, _) = setup("start");
    let t = st.create_topic("Resume me", "claude", 30).unwrap();
    app.refresh().unwrap();
    app.start(Start::Picker);
    assert_eq!(app.view, View::Picker);
    assert_eq!(app.back, View::Home);
    assert_eq!(app.picker_groups().concat()[0].id, t);
    app.view = View::Home;
    app.start(Start::Job(t));
    assert_eq!(app.view, View::Job(t));
    // An unknown topic leaves the home screen open.
    app.view = View::Home;
    app.start(Start::Job(t + 100));
    assert_eq!(app.view, View::Home);
}
