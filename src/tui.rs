//! Single-screen TUI that reads state from SQLite and sends actions through the admin API.
use crate::config::Project;
use crate::server::call;
use crate::store::{AGENTS, AgentRow, Lock, Msg, Store, Task, Topic};
use anyhow::Result;
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyModifiers,
    MouseButton, MouseEventKind,
};
use ratatui::{
    DefaultTerminal, Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, List, ListItem, ListState, Paragraph, Wrap},
};
use serde_json::json;
use std::collections::HashMap;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[derive(PartialEq, Clone, Copy)]
enum Panel {
    Topics,
    Messages,
    Crew,
}
#[derive(PartialEq, Clone, Copy)]
enum Act {
    New,
    Say,
    Stop,
    Resume,
    Live,
    Quit,
    Help,
}
const BUTTONS: [(&str, char, Act); 7] = [
    ("New", 'n', Act::New),
    ("Write", 'i', Act::Say),
    ("Stop", 's', Act::Stop),
    ("Resume", 'r', Act::Resume),
    ("Live", 'l', Act::Live),
    ("Quit", 'q', Act::Quit),
    ("Help", '?', Act::Help),
];

enum Mode {
    Normal,
    Say,
    New,
    Budget,
}

struct App {
    proj: Project,
    store: Store,
    yolo: bool,
    panel: Panel,
    mode: Mode,
    input: String,
    topics: Vec<Topic>,
    sel: ListState,
    msgs: Vec<Msg>,
    tasks: Vec<Task>,
    locks: Vec<Lock>,
    agents: Vec<AgentRow>,
    agent_sel: usize,
    scroll: usize,
    live_log: Option<String>,
    prev_status: HashMap<i64, String>,
    flash: String,
    /// Click targets, refreshed on every draw.
    r_topics: Rect,
    r_msgs: Rect,
    r_crew: Rect,
    buttons: Vec<(Rect, Act)>,
}

pub fn agent_color(a: &str) -> Color {
    match a {
        "claude" => Color::Yellow,
        "codex" => Color::Cyan,
        "agy" => Color::Green,
        "you" => Color::White,
        _ => Color::DarkGray,
    }
}
fn topic_icon(s: &str) -> &'static str {
    match s {
        "open" => "●",
        "waiting_human" => "⏸",
        "done" => "✓",
        "stopped" => "■",
        "budget_exhausted" => "!",
        _ => "?",
    }
}
fn agent_icon(s: &str) -> &'static str {
    match s {
        "running" => "●",
        "degraded" => "✗",
        _ => "○",
    }
}

impl App {
    fn new(proj: Project, yolo: bool) -> Result<Self> {
        let store = Store::open(&proj.db())?;
        let mut a = Self {
            proj,
            store,
            yolo,
            panel: Panel::Topics,
            mode: Mode::Normal,
            input: String::new(),
            topics: vec![],
            sel: ListState::default(),
            msgs: vec![],
            tasks: vec![],
            locks: vec![],
            agents: vec![],
            agent_sel: 0,
            scroll: 0,
            live_log: None,
            prev_status: HashMap::new(),
            flash: String::new(),
            r_topics: Rect::default(),
            r_msgs: Rect::default(),
            r_crew: Rect::default(),
            buttons: vec![],
        };
        a.refresh()?;
        a.prev_status = a.topics.iter().map(|t| (t.id, t.status.clone())).collect();
        Ok(a)
    }
    fn cur(&self) -> Option<&Topic> {
        self.sel.selected().and_then(|i| self.topics.get(i))
    }
    fn refresh(&mut self) -> Result<()> {
        self.topics = self.store.topics()?;
        if self.sel.selected().is_none() && !self.topics.is_empty() {
            self.sel.select(Some(0));
        }
        if let Some(i) = self.sel.selected() {
            if i >= self.topics.len() {
                self.sel.select(self.topics.len().checked_sub(1));
            }
        }
        if let Some(id) = self.cur().map(|t| t.id) {
            self.msgs = self.store.messages(id, 0)?;
            self.tasks = self.store.tasks(id)?;
        } else {
            self.msgs.clear();
            self.tasks.clear();
        }
        self.locks = self.store.all_locks()?;
        self.agents = self.store.agents()?;
        Ok(())
    }
    /// Ring the bell when a topic needs a decision from the user.
    fn bell(&mut self) -> bool {
        let mut ring = false;
        for t in &self.topics {
            let old = self.prev_status.insert(t.id, t.status.clone());
            if old.as_deref() != Some(&t.status)
                && (t.status == "waiting_human" || t.status == "budget_exhausted")
            {
                ring = true;
            }
        }
        ring
    }
    async fn admin(&mut self, op: &str, body: serde_json::Value) {
        let r = match self.proj.token() {
            Ok(t) => {
                call(
                    self.proj.cfg.port,
                    "POST",
                    &format!("/admin/{t}/{op}"),
                    Some(&body),
                )
                .await
            }
            Err(e) => Err(e),
        };
        self.flash = match r {
            Ok(_) => String::new(),
            Err(e) => format!("error: {e}"),
        };
    }
    async fn submit(&mut self) {
        let text = std::mem::take(&mut self.input);
        let mode = std::mem::replace(&mut self.mode, Mode::Normal);
        let id = self.cur().map(|t| t.id);
        match mode {
            Mode::New if !text.trim().is_empty() => {
                self.admin("ask", json!({"text": text.trim()})).await
            }
            Mode::Say if !text.trim().is_empty() => {
                if let Some(id) = id {
                    let (to, body) = match text.strip_prefix('@').and_then(|r| r.split_once(' ')) {
                        Some((a, b)) if AGENTS.contains(&a) => (a.to_string(), b.to_string()),
                        _ => ("all".to_string(), text.clone()),
                    };
                    self.admin("say", json!({"topic": id, "to": to, "body": body}))
                        .await;
                    self.scroll = 0;
                }
            }
            Mode::Budget => {
                if let Some(id) = id {
                    self.admin(
                        "resume",
                        json!({"topic": id, "budget": text.trim().parse::<i64>().ok()}),
                    )
                    .await
                }
            }
            _ => {}
        }
    }
    /// Last few lines of live output from the selected agent.
    fn log_tail(&self, h: usize) -> Vec<String> {
        let Some(a) = self
            .live_log
            .as_ref()
            .and_then(|_| AGENTS.get(self.agent_sel))
        else {
            return vec![];
        };
        let Ok(Some(p)) = self.store.latest_run_log(a) else {
            return vec!["(no runs)".into()];
        };
        let s = std::fs::read_to_string(p).unwrap_or_default();
        let lines: Vec<String> = s.lines().map(str::to_string).collect();
        lines[lines.len().saturating_sub(h)..].to_vec()
    }

    fn draw(&mut self, f: &mut Frame) {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(5), Constraint::Length(3)])
            .split(f.area());
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(26),
                Constraint::Min(30),
                Constraint::Length(30),
            ])
            .split(rows[0]);
        let hl = |p: Panel| {
            if self.panel == p {
                Style::default().fg(Color::White)
            } else {
                Style::default().fg(Color::DarkGray)
            }
        };

        let items: Vec<ListItem> = self
            .topics
            .iter()
            .map(|t| {
                let st = if t.status == "waiting_human" || t.status == "budget_exhausted" {
                    Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };
                ListItem::new(format!("{} #{} {}", topic_icon(&t.status), t.id, t.title)).style(st)
            })
            .collect();
        f.render_stateful_widget(
            List::new(items)
                .block(
                    Block::bordered()
                        .title("Topics")
                        .border_style(hl(Panel::Topics)),
                )
                .highlight_style(Style::default().add_modifier(Modifier::REVERSED)),
            cols[0],
            &mut self.sel,
        );

        let (title, lines) = match self.cur() {
            Some(t) => {
                let w = cols[1].width.saturating_sub(2) as usize;
                let mut ls: Vec<Line> = vec![];
                for m in &self.msgs {
                    let c = agent_color(&m.sender);
                    let hot = m.recipient == "human"
                        && self.cur().is_some_and(|t| t.status == "waiting_human");
                    let body_style = if hot {
                        Style::default().add_modifier(Modifier::BOLD).fg(Color::Red)
                    } else if m.sender == "system" {
                        Style::default().fg(Color::DarkGray)
                    } else {
                        Style::default()
                    };
                    ls.push(Line::from(vec![
                        Span::styled(
                            format!("{} {:<6}", crate::fmt_ts(m.ts), m.sender),
                            Style::default().fg(c),
                        ),
                        Span::styled(
                            format!("→{} ", m.recipient),
                            Style::default().fg(Color::DarkGray),
                        ),
                        Span::styled(m.body.replace('\n', " "), body_style),
                    ]));
                }
                let _ = w;
                (
                    format!(
                        "#{} {} ── {} · turns {}/{}",
                        t.id, t.title, t.status, t.spent, t.budget
                    ),
                    ls,
                )
            }
            None => ("Messages — press `n` to start a new request".into(), vec![]),
        };
        let inner_h = cols[1].height.saturating_sub(2) as usize;
        let total: usize = lines
            .iter()
            .map(|l| l.width() / cols[1].width.max(1) as usize + 1)
            .sum();
        let off = total.saturating_sub(inner_h).saturating_sub(self.scroll) as u16;
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .scroll((off, 0))
                .block(
                    Block::bordered()
                        .title(title)
                        .border_style(hl(Panel::Messages)),
                ),
            cols[1],
        );

        let right = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(5),
                Constraint::Min(3),
                Constraint::Min(3),
            ])
            .split(cols[2]);
        let ai: Vec<ListItem> = self
            .agents
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let mark = if i == self.agent_sel && self.panel == Panel::Crew {
                    "▶"
                } else {
                    " "
                };
                ListItem::new(format!(
                    "{mark}{:<7}{} {}",
                    a.id,
                    agent_icon(&a.status),
                    a.status
                ))
                .style(Style::default().fg(agent_color(&a.id)))
            })
            .collect();
        f.render_widget(
            List::new(ai).block(
                Block::bordered()
                    .title("Crew")
                    .border_style(hl(Panel::Crew)),
            ),
            right[0],
        );
        let ti: Vec<ListItem> = self
            .tasks
            .iter()
            .map(|t| {
                let ic = match t.status.as_str() {
                    "done" => "✓",
                    "in_progress" => "◐",
                    "review" => "◑",
                    "blocked" => "✗",
                    _ => "○",
                };
                ListItem::new(format!(
                    "{ic} #{} {} {}",
                    t.id,
                    t.title,
                    t.owner.clone().unwrap_or_default()
                ))
            })
            .collect();
        f.render_widget(
            List::new(ti).block(Block::bordered().title("Tasks")),
            right[1],
        );
        let li: Vec<ListItem> = self
            .locks
            .iter()
            .map(|l| {
                ListItem::new(format!("{} {}", l.path, l.owner))
                    .style(Style::default().fg(agent_color(&l.owner)))
            })
            .collect();
        f.render_widget(
            List::new(li).block(Block::bordered().title("Locks")),
            right[2],
        );

        let prompt = match self.mode {
            Mode::Say => "message (@claude, @codex, @agy)> ",
            Mode::New => "new request> ",
            Mode::Budget => "how many turns? (empty = default)> ",
            Mode::Normal => "",
        };
        self.buttons.clear();
        let line = if matches!(self.mode, Mode::Normal) {
            let mut spans = vec![];
            let mut x = rows[1].x + 1;
            if self.yolo {
                let w = " ⚠ FULL PERMISSIONS (--yolo) ";
                x += w.chars().count() as u16;
                spans.push(Span::styled(
                    w,
                    Style::default().bg(Color::Red).fg(Color::White),
                ));
            }
            for (label, key, act) in BUTTONS {
                let t = format!(" {key} {label} ");
                let w = t.chars().count() as u16;
                self.buttons.push((Rect::new(x, rows[1].y + 1, w, 1), act));
                spans.push(Span::styled(
                    t,
                    Style::default().bg(Color::DarkGray).fg(Color::White),
                ));
                spans.push(Span::raw(" "));
                x += w + 1;
            }
            spans.push(Span::raw(self.flash.clone()));
            Line::from(spans)
        } else {
            Line::from(format!("{prompt}{}", self.input))
        };
        f.render_widget(Paragraph::new(line).block(Block::bordered()), rows[1]);
        self.r_topics = cols[0];
        self.r_msgs = cols[1];
        self.r_crew = right[0];

        if self.live_log.is_some() {
            let area = centered(f.area(), 80, 70);
            let h = area.height.saturating_sub(2) as usize;
            let a = AGENTS.get(self.agent_sel).copied().unwrap_or("");
            f.render_widget(ratatui::widgets::Clear, area);
            f.render_widget(
                Paragraph::new(self.log_tail(h).join("\n"))
                    .wrap(Wrap { trim: false })
                    .block(
                        Block::bordered().title(format!("{a} live output (click or l to close)")),
                    ),
                area,
            );
        }
    }
}

fn centered(r: Rect, px: u16, py: u16) -> Rect {
    let v = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - py) / 2),
            Constraint::Percentage(py),
            Constraint::Percentage((100 - py) / 2),
        ])
        .split(r);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - px) / 2),
            Constraint::Percentage(px),
            Constraint::Percentage((100 - px) / 2),
        ])
        .split(v[1])[1]
}

/// A return value of `true` keeps the process running in the background after the TUI closes.
fn key_act(c: char) -> Option<Act> {
    BUTTONS.iter().find(|b| b.1 == c).map(|b| b.2)
}

impl App {
    fn move_topic(&mut self, delta: isize) {
        let n = self.topics.len() as isize;
        if n > 0 {
            let i = (self.sel.selected().unwrap_or(0) as isize + delta).clamp(0, n - 1);
            self.sel.select(Some(i as usize));
            self.scroll = 0;
        }
    }
    /// Runs a toolbar action (key or click). `Some(keep)` means quit.
    async fn act(
        &mut self,
        term: &mut DefaultTerminal,
        in_process: bool,
        a: Act,
    ) -> Result<Option<bool>> {
        match a {
            Act::Quit => {
                if !in_process {
                    return Ok(Some(true));
                }
                if let Some(keep) = ask_keep(term)? {
                    return Ok(Some(keep));
                }
            }
            Act::New => self.mode = Mode::New,
            Act::Say => {
                if self.cur().is_some() {
                    self.mode = Mode::Say
                }
            }
            Act::Stop => {
                if let Some(id) = self.cur().map(|t| t.id) {
                    self.admin("stop", json!({"topic": id})).await
                }
            }
            Act::Resume => {
                if self.cur().is_some() {
                    self.mode = Mode::Budget
                }
            }
            Act::Live => {
                self.live_log = if self.live_log.is_some() {
                    None
                } else {
                    Some(String::new())
                }
            }
            Act::Help => {
                self.flash = "click a panel or button · Tab/j/k navigate · wheel scrolls".into()
            }
        }
        Ok(None)
    }

    /// Click on a panel: focus it and select the row under the cursor.
    fn select_at(&mut self, x: u16, y: u16) {
        let hit = |r: Rect| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height;
        let row = |r: Rect| (y.saturating_sub(r.y + 1)) as usize;
        if hit(self.r_topics) {
            self.panel = Panel::Topics;
            let i = row(self.r_topics) + self.sel.offset();
            if y > self.r_topics.y && i < self.topics.len() {
                self.sel.select(Some(i));
                self.scroll = 0;
            }
        } else if hit(self.r_msgs) {
            self.panel = Panel::Messages;
            if self.cur().is_some() {
                self.mode = Mode::Say;
            }
        } else if hit(self.r_crew) {
            self.panel = Panel::Crew;
            let i = row(self.r_crew);
            if y > self.r_crew.y && i < AGENTS.len() {
                self.agent_sel = i;
            }
        }
    }

    async fn click(
        &mut self,
        term: &mut DefaultTerminal,
        in_process: bool,
        x: u16,
        y: u16,
    ) -> Result<Option<bool>> {
        let hit = |r: Rect| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height;
        if let Some((_, a)) = self.buttons.iter().find(|(r, _)| hit(*r)).copied() {
            return self.act(term, in_process, a).await;
        }
        if self.live_log.is_some() {
            self.live_log = None;
            return Ok(None);
        }
        self.select_at(x, y);
        Ok(None)
    }
}

/// Returns true when the process should keep running in the background after the TUI closes.
async fn event_loop(term: &mut DefaultTerminal, app: &mut App, in_process: bool) -> Result<bool> {
    loop {
        app.refresh()?;
        if app.bell() {
            print!("\x07");
        }
        term.draw(|f| app.draw(f))?;
        if !event::poll(Duration::from_millis(150))? {
            continue;
        }
        match event::read()? {
            Event::Mouse(m) if matches!(app.mode, Mode::Normal) => match m.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(keep) = app.click(term, in_process, m.column, m.row).await? {
                        return Ok(keep);
                    }
                }
                MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                    let up = m.kind == MouseEventKind::ScrollUp;
                    let over = |r: Rect| {
                        m.column >= r.x
                            && m.column < r.x + r.width
                            && m.row >= r.y
                            && m.row < r.y + r.height
                    };
                    if over(app.r_msgs) {
                        app.scroll = if up {
                            app.scroll + 3
                        } else {
                            app.scroll.saturating_sub(3)
                        };
                    } else if over(app.r_topics) {
                        app.move_topic(if up { -1 } else { 1 });
                    }
                }
                _ => {}
            },
            Event::Key(KeyEvent {
                code, modifiers, ..
            }) => {
                if modifiers.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c') {
                    return Ok(false);
                }
                match app.mode {
                    Mode::Normal => match code {
                        KeyCode::Char(c) if key_act(c).is_some() => {
                            if let Some(keep) =
                                app.act(term, in_process, key_act(c).unwrap()).await?
                            {
                                return Ok(keep);
                            }
                        }
                        KeyCode::Enter => {
                            app.act(term, in_process, Act::Say).await?;
                        }
                        KeyCode::Tab => {
                            app.panel = match app.panel {
                                Panel::Topics => Panel::Messages,
                                Panel::Messages => Panel::Crew,
                                Panel::Crew => Panel::Topics,
                            }
                        }
                        KeyCode::Char('j') | KeyCode::Down => match app.panel {
                            Panel::Topics => app.move_topic(1),
                            Panel::Messages => app.scroll = app.scroll.saturating_sub(1),
                            Panel::Crew => {
                                app.agent_sel = (app.agent_sel + 1).min(AGENTS.len() - 1)
                            }
                        },
                        KeyCode::Char('k') | KeyCode::Up => match app.panel {
                            Panel::Topics => app.move_topic(-1),
                            Panel::Messages => app.scroll += 1,
                            Panel::Crew => app.agent_sel = app.agent_sel.saturating_sub(1),
                        },
                        KeyCode::Esc => app.live_log = None,
                        _ => {}
                    },
                    _ => match code {
                        KeyCode::Esc => {
                            app.mode = Mode::Normal;
                            app.input.clear();
                        }
                        KeyCode::Enter => app.submit().await,
                        KeyCode::Backspace => {
                            app.input.pop();
                        }
                        KeyCode::Char(c) => app.input.push(c),
                        _ => {}
                    },
                }
            }
            _ => {}
        }
    }
}

/// Some(true): keep running in the background, Some(false): shut down, None: go back.
fn ask_keep(term: &mut DefaultTerminal) -> Result<Option<bool>> {
    loop {
        term.draw(|f| {
            let a = centered(f.area(), 50, 20);
            f.render_widget(ratatui::widgets::Clear, a);
            f.render_widget(Paragraph::new("Keep crew running in the background?\n\ny = yes (bridge and dispatcher keep running)\nn = no (shut down)\nEsc = go back").block(Block::bordered().title("Quit")), a);
        })?;
        if let Event::Key(k) = event::read()? {
            match k.code {
                KeyCode::Char('y') => return Ok(Some(true)),
                KeyCode::Char('n') => return Ok(Some(false)),
                KeyCode::Esc => return Ok(None),
                _ => {}
            }
        }
    }
}

fn enter() -> DefaultTerminal {
    let t = ratatui::init();
    let _ = crossterm::execute!(std::io::stdout(), EnableMouseCapture);
    t
}
fn leave() {
    let _ = crossterm::execute!(std::io::stdout(), DisableMouseCapture);
    ratatui::restore();
}

pub async fn run(proj: Project, yolo: bool, shutdown: CancellationToken) -> Result<bool> {
    let mut app = App::new(proj, yolo)?;
    let mut term = enter();
    let r = event_loop(&mut term, &mut app, true).await;
    leave();
    let keep = r?;
    if !keep {
        shutdown.cancel();
    }
    Ok(keep)
}

pub async fn run_client(proj: Project) -> Result<()> {
    let mut app = App::new(proj, false)?;
    let mut term = enter();
    let r = event_loop(&mut term, &mut app, false).await;
    leave();
    r.map(|_| ())
}

#[cfg(test)]
mod tests {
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
            app.bell() == false,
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
        st.set_topic_status(t, "budget_exhausted").unwrap();
        app.refresh().unwrap();
        assert!(app.bell());
    }
}
