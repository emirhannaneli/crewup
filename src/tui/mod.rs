//! Single-screen TUI that reads state from SQLite and sends actions through the admin API.
use crate::config::Project;
use crate::server::call;
use crate::store::{AGENTS, AgentRow, AgentStatus, Lock, Msg, Store, Task, Topic, TopicStatus};
use anyhow::Result;
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyModifiers,
    MouseButton, MouseEventKind,
};
use ratatui::{
    DefaultTerminal, Frame,
    layout::{Constraint, Direction, Layout, Position, Rect},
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
    prev_status: HashMap<i64, TopicStatus>,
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
        a.prev_status = a.topics.iter().map(|t| (t.id, t.status)).collect();
        Ok(a)
    }
    /// Select a topic in the list, if it exists.
    fn focus(&mut self, id: i64) {
        if let Some(i) = self.topics.iter().position(|t| t.id == id) {
            self.sel.select(Some(i));
            let _ = self.refresh();
        }
    }
    fn cur(&self) -> Option<&Topic> {
        self.sel.selected().and_then(|i| self.topics.get(i))
    }
    fn refresh(&mut self) -> Result<()> {
        self.topics = self.store.topics()?;
        if self.sel.selected().is_none() && !self.topics.is_empty() {
            self.sel.select(Some(0));
        }
        if let Some(i) = self.sel.selected()
            && i >= self.topics.len()
        {
            self.sel.select(self.topics.len().checked_sub(1));
        }
        if let Some(id) = self.cur().map(|t| t.id) {
            self.msgs = self.store.messages(id, 0)?;
            self.tasks = self.store.tasks(id)?;
        } else {
            self.msgs.clear();
            self.tasks.clear();
        }
        self.locks = self.store.locks(None)?;
        self.agents = self.store.agents()?;
        Ok(())
    }
    /// Ring the bell when a topic needs a decision from the user.
    fn bell(&mut self) -> bool {
        let mut ring = false;
        for t in &self.topics {
            let old = self.prev_status.insert(t.id, t.status);
            if old != Some(t.status)
                && (t.status == TopicStatus::WaitingHuman
                    || t.status == TopicStatus::BudgetExhausted)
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

pub async fn run(
    proj: Project,
    yolo: bool,
    focus: Option<i64>,
    shutdown: CancellationToken,
) -> Result<bool> {
    let mut app = App::new(proj, yolo)?;
    focus.inspect(|&id| app.focus(id));
    let mut term = enter();
    let r = event_loop(&mut term, &mut app, true).await;
    leave();
    let keep = r?;
    if !keep {
        shutdown.cancel();
    }
    Ok(keep)
}

pub async fn run_client(proj: Project, focus: Option<i64>) -> Result<()> {
    let mut app = App::new(proj, false)?;
    focus.inspect(|&id| app.focus(id));
    let mut term = enter();
    let r = event_loop(&mut term, &mut app, false).await;
    leave();
    r.map(|_| ())
}

mod draw;
use draw::centered;
use input::event_loop;
mod input;
#[cfg(test)]
mod tests;
