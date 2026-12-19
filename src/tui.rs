//! Tek ekranlı TUI: durumu SQLite'tan okur, eylemleri yönetim API'siyle yapar.
use crate::config::Project;
use crate::server::call;
use crate::store::{AGENTS, AgentRow, Lock, Msg, Store, Task, Topic};
use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers};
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
    /// Kullanıcıdan karar bekleyen topic'ler zil çalar.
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
            Err(e) => format!("hata: {e}"),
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
    /// Seçili ajanın canlı çıktısının son satırları.
    fn log_tail(&self, h: usize) -> Vec<String> {
        let Some(a) = self
            .live_log
            .as_ref()
            .and_then(|_| AGENTS.get(self.agent_sel))
        else {
            return vec![];
        };
        let Ok(Some(p)) = self.store.latest_run_log(a) else {
            return vec!["(çalıştırma yok)".into()];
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
                        "#{} {} ── {} · tur {}/{}",
                        t.id, t.title, t.status, t.spent, t.budget
                    ),
                    ls,
                )
            }
            None => ("Mesajlar — `n` ile yeni istek aç".into(), vec![]),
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

        let (prompt, hint) = match self.mode {
            Mode::Say => ("mesaj (@claude, @codex, @agy)> ", ""),
            Mode::New => ("yeni istek> ", ""),
            Mode::Budget => ("kaç tur bütçe? (boş = varsayılan)> ", ""),
            Mode::Normal => (
                "",
                "n yeni  i yaz  s durdur  r devam  l canlı çıktı  q çık  ? yardım",
            ),
        };
        let warn = if self.yolo {
            " ⚠ FULL İZİN (--yolo) "
        } else {
            ""
        };
        let line = if matches!(self.mode, Mode::Normal) {
            Line::from(vec![
                Span::styled(warn, Style::default().bg(Color::Red).fg(Color::White)),
                Span::raw(format!(" {hint} {}", self.flash)),
            ])
        } else {
            Line::from(format!("{prompt}{}", self.input))
        };
        f.render_widget(Paragraph::new(line).block(Block::bordered()), rows[1]);

        if self.live_log.is_some() {
            let area = centered(f.area(), 80, 70);
            let h = area.height.saturating_sub(2) as usize;
            let a = AGENTS.get(self.agent_sel).copied().unwrap_or("");
            f.render_widget(ratatui::widgets::Clear, area);
            f.render_widget(
                Paragraph::new(self.log_tail(h).join("\n"))
                    .wrap(Wrap { trim: false })
                    .block(Block::bordered().title(format!("{a} canlı çıktı (l: kapat)"))),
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

/// `true` dönerse süreç TUI kapandıktan sonra arka planda sürer.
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
        let Event::Key(KeyEvent {
            code, modifiers, ..
        }) = event::read()?
        else {
            continue;
        };
        if modifiers.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c') {
            return Ok(false);
        }
        match app.mode {
            Mode::Normal => match code {
                KeyCode::Char('q') => {
                    if !in_process {
                        return Ok(true);
                    }
                    if let Some(keep) = ask_keep(term)? {
                        return Ok(keep);
                    }
                }
                KeyCode::Tab => {
                    app.panel = match app.panel {
                        Panel::Topics => Panel::Messages,
                        Panel::Messages => Panel::Crew,
                        Panel::Crew => Panel::Topics,
                    }
                }
                KeyCode::Char('j') | KeyCode::Down => match app.panel {
                    Panel::Topics => {
                        let n = app.topics.len();
                        if n > 0 {
                            app.sel
                                .select(Some((app.sel.selected().unwrap_or(0) + 1).min(n - 1)));
                            app.scroll = 0;
                        }
                    }
                    Panel::Messages => app.scroll = app.scroll.saturating_sub(1),
                    Panel::Crew => app.agent_sel = (app.agent_sel + 1).min(AGENTS.len() - 1),
                },
                KeyCode::Char('k') | KeyCode::Up => match app.panel {
                    Panel::Topics => {
                        app.sel
                            .select(Some(app.sel.selected().unwrap_or(0).saturating_sub(1)));
                        app.scroll = 0;
                    }
                    Panel::Messages => app.scroll += 1,
                    Panel::Crew => app.agent_sel = app.agent_sel.saturating_sub(1),
                },
                KeyCode::Char('n') => app.mode = Mode::New,
                KeyCode::Char('i') | KeyCode::Enter => {
                    if app.cur().is_some() {
                        app.mode = Mode::Say
                    }
                }
                KeyCode::Char('s') => {
                    if let Some(id) = app.cur().map(|t| t.id) {
                        app.admin("stop", json!({"topic": id})).await
                    }
                }
                KeyCode::Char('r') => {
                    if app.cur().is_some() {
                        app.mode = Mode::Budget
                    }
                }
                KeyCode::Char('l') => {
                    app.live_log = if app.live_log.is_some() {
                        None
                    } else {
                        Some(String::new())
                    }
                }
                KeyCode::Char('?') => app.flash =
                    "Tab panel · j/k gez · n yeni · i yaz · s durdur · r devam · l çıktı · q çık"
                        .into(),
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
}

/// Some(true) arka planda sürsün, Some(false) kapat, None geri dön.
fn ask_keep(term: &mut DefaultTerminal) -> Result<Option<bool>> {
    loop {
        term.draw(|f| {
            let a = centered(f.area(), 50, 20);
            f.render_widget(ratatui::widgets::Clear, a);
            f.render_widget(Paragraph::new("Süreç arka planda sürsün mü?\n\ne = evet (köprü ve santral çalışır)\nh = hayır (kapat)\nEsc = geri").block(Block::bordered().title("Çık")), a);
        })?;
        if let Event::Key(k) = event::read()? {
            match k.code {
                KeyCode::Char('e') => return Ok(Some(true)),
                KeyCode::Char('h') => return Ok(Some(false)),
                KeyCode::Esc => return Ok(None),
                _ => {}
            }
        }
    }
}

pub async fn run(proj: Project, yolo: bool, shutdown: CancellationToken) -> Result<bool> {
    let mut app = App::new(proj, yolo)?;
    let mut term = ratatui::init();
    let r = event_loop(&mut term, &mut app, true).await;
    ratatui::restore();
    let keep = r?;
    if !keep {
        shutdown.cancel();
    }
    Ok(keep)
}

pub async fn run_client(proj: Project) -> Result<()> {
    let mut app = App::new(proj, false)?;
    let mut term = ratatui::init();
    let r = event_loop(&mut term, &mut app, false).await;
    ratatui::restore();
    r.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn renders_topics_messages_and_alerts() {
        let dir = std::env::temp_dir().join(format!("crewdeck-tui-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".crewdeck")).unwrap();
        let proj = Project::load(&dir).unwrap();
        let st = Store::open(&proj.db()).unwrap();
        let t = st.create_topic("2FA ekle", "claude", 30).unwrap();
        st.post(t, "you", "claude", "login sayfasına 2FA ekle")
            .unwrap();
        st.task_create(t, "claude", "TOTP API", "", Some("codex"))
            .unwrap();
        st.lock_files(t, "agy", &["src/auth/**".into()]).unwrap();
        st.ask_human(t, "claude", "hangi kütüphane?").unwrap();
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
            "2FA ekle",
            "waiting_human",
            "hangi kütüphane?",
            "TOTP API",
            "src/auth/**",
            "FULL",
        ] {
            assert!(text.contains(want), "ekranda yok: {want}");
        }
        assert!(
            app.bell() == false,
            "ilk çizimde zil çalmamalı (durum zaten bekliyordu)"
        );
        st.set_topic_status(t, "budget_exhausted").unwrap();
        app.refresh().unwrap();
        assert!(app.bell());
    }
}
