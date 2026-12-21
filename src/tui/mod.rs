//! Prompt-first TUI: a new-job screen, a job screen, a question queue and a job picker.
//! It reads state from SQLite and sends actions through the admin API.
use crate::config::Project;
use crate::discover::{McpServer, Skill};
use crate::server::call;
use crate::store::{AGENTS, AgentRow, Lock, Msg, Store, Task, Topic, TopicStatus, Usage};
use anyhow::Result;
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyModifiers,
    MouseButton, MouseEventKind,
};
use ratatui::{
    DefaultTerminal, Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
};
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

mod draw;
mod editor;
mod input;
mod markdown;
mod select;
#[cfg(test)]
mod tests;

use input::event_loop;

const BG: Color = Color::Rgb(15, 17, 21);
const FG: Color = Color::Rgb(215, 218, 224);
const DIM: Color = Color::Rgb(139, 147, 161);
const RULE: Color = Color::Rgb(42, 48, 59);
const WHITE: Color = Color::Rgb(255, 255, 255);
const YELLOW: Color = Color::Rgb(229, 192, 123);
const CYAN: Color = Color::Rgb(86, 182, 194);
const GREEN: Color = Color::Rgb(152, 195, 121);
const RED: Color = Color::Rgb(240, 128, 138);
const BUDGETS: [i64; 5] = [10, 20, 30, 60, 100];

/// A row of the `/` menu.
#[derive(Clone, PartialEq, Debug)]
struct Command {
    name: Cow<'static, str>,
    /// Argument hint; a command with a required one is completed, not run, from the menu.
    arg: &'static str,
    help: Cow<'static, str>,
    kind: Kind,
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Builtin,
    /// A skill: sends the agents a message to use it.
    Skill,
    /// A row of `/mcp `: an MCP server to turn on or off; `name` is `mcp <server>`.
    Mcp,
}
const fn cmd(name: &'static str, arg: &'static str, help: &'static str) -> Command {
    Command {
        name: Cow::Borrowed(name),
        arg,
        help: Cow::Borrowed(help),
        kind: Kind::Builtin,
    }
}
const MCP_HELP: &str = "list MCP servers and turn them on or off";
const HOME_COMMANDS: &[Command] = &[
    cmd("jobs", "", "open the job picker"),
    cmd("mcp", "[NAME]", MCP_HELP),
    cmd("help", "", "show keys and commands"),
];
const JOB_COMMANDS: &[Command] = &[
    cmd("stop", "", "stop this job"),
    cmd("resume", "[N]", "resume, optionally with N more turns"),
    cmd("budget", "N", "resume with N more turns"),
    cmd(
        "output",
        "",
        "show what the working agent is doing (Ctrl+O)",
    ),
    cmd("new", "", "go home to start a new job"),
    cmd("jobs", "", "open the job picker"),
    cmd("mcp", "[NAME]", MCP_HELP),
    cmd("help", "", "show keys and commands"),
];

pub fn agent_color(a: &str) -> Color {
    match a {
        "claude" => YELLOW,
        "codex" => CYAN,
        "agy" => GREEN,
        "you" => WHITE,
        _ => DIM,
    }
}

/// The screen the TUI opens on.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Start {
    Home,
    /// A job (`crew --resume <topic>`, `crew --continue`).
    Job(i64),
    /// The job picker (`crew --resume` without a topic).
    Picker,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum View {
    Home,
    Job(i64),
    Picker,
}

/// What a click on a screen region does.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Open(i64),
    Tab(usize),
    Option(usize),
    /// A row of the `/` command menu.
    Command(usize),
    Key(KeyCode, KeyModifiers),
}

/// An agent's unanswered question to the user.
#[derive(Clone, Debug, PartialEq)]
struct Question {
    agent: String,
    body: String,
    ts: i64,
}

struct App {
    proj: Project,
    store: Store,
    yolo: bool,
    view: View,
    /// The view Esc returns to from the picker.
    back: View,
    /// Composer text for new jobs and messages; the answer text while typing a question answer.
    text: String,
    /// Composer cursor, in bytes from the end of `text`, so replacing the text leaves it at the end.
    tail: usize,
    /// Agents enabled in crewup.toml; `lead` and `to` index into it.
    crew: Vec<&'static str>,
    lead: usize,
    budget: usize,
    /// Message recipient in a job: 0 = all, then the agents.
    to: usize,
    filter: String,
    pick: usize,
    home_sel: Option<usize>,
    q_tab: usize,
    q_pick: usize,
    q_hidden: bool,
    /// Selected row of the `/` command menu.
    cmd_sel: usize,
    scroll: usize,
    /// The job screen shows the working agent's output instead of the chat.
    output: bool,
    topics: Vec<Topic>,
    times: HashMap<i64, (i64, i64)>,
    working: HashMap<i64, Vec<String>>,
    questions: HashMap<i64, Vec<Question>>,
    msgs: Vec<Msg>,
    tasks: Vec<Task>,
    locks: Vec<Lock>,
    /// Token use and cost of the open job, per agent.
    usage: Vec<(String, Usage)>,
    agents: Vec<AgentRow>,
    prev_status: HashMap<i64, TopicStatus>,
    flash: String,
    /// Click targets, rebuilt on every draw.
    hits: Vec<(Rect, Hit)>,
    /// Mouse drag: where it started, and the selection so far with its text.
    drag_from: Option<(u16, u16)>,
    sel: Option<((u16, u16), (u16, u16))>,
    sel_text: String,
    /// Where user skills and agent settings are looked up; None in tests.
    home: Option<PathBuf>,
    /// Skills offered as `/name` commands.
    skills: Vec<Skill>,
    /// MCP servers found in the agents' settings, for `/mcp`.
    mcp: Vec<McpServer>,
}

impl App {
    fn new(proj: Project, yolo: bool) -> Result<Self> {
        let store = Store::open(&proj.db())?;
        let crew = proj.cfg.crew();
        let lead = crew.iter().position(|a| *a == proj.cfg.lead).unwrap_or(0);
        let budget = BUDGETS
            .iter()
            .position(|b| *b == proj.cfg.budget)
            .unwrap_or(2);
        let mut a = Self {
            proj,
            store,
            yolo,
            view: View::Home,
            back: View::Home,
            text: String::new(),
            tail: 0,
            crew,
            lead,
            budget,
            to: 0,
            filter: String::new(),
            pick: 0,
            home_sel: None,
            q_tab: 0,
            q_pick: 0,
            q_hidden: false,
            cmd_sel: 0,
            scroll: 0,
            output: false,
            topics: vec![],
            times: HashMap::new(),
            working: HashMap::new(),
            questions: HashMap::new(),
            msgs: vec![],
            tasks: vec![],
            locks: vec![],
            usage: vec![],
            agents: vec![],
            prev_status: HashMap::new(),
            flash: String::new(),
            hits: vec![],
            drag_from: None,
            sel: None,
            sel_text: String::new(),
            home: std::env::var_os("HOME").map(PathBuf::from),
            skills: vec![],
            mcp: vec![],
        };
        a.rescan();
        a.refresh()?;
        a.prev_status = a.topics.iter().map(|t| (t.id, t.status)).collect();
        Ok(a)
    }

    fn start(&mut self, start: Start) {
        match start {
            Start::Home => {}
            Start::Job(id) => {
                if self.topics.iter().any(|t| t.id == id) {
                    self.open(id);
                    let _ = self.refresh();
                }
            }
            Start::Picker => self.open_picker(),
        }
    }
    fn open(&mut self, id: i64) {
        self.view = View::Job(id);
        self.clear_text();
        self.to = 0;
        self.scroll = 0;
        self.output = false;
        self.q_tab = 0;
        self.q_pick = 0;
        self.q_hidden = false;
    }
    fn job(&self) -> Option<&Topic> {
        match self.view {
            View::Job(id) => self.topic(id),
            _ => None,
        }
    }
    fn topic(&self, id: i64) -> Option<&Topic> {
        self.topics.iter().find(|t| t.id == id)
    }
    /// Composer cursor as a byte offset into `text`.
    fn cursor(&self) -> usize {
        let mut i = self.text.len().saturating_sub(self.tail);
        while !self.text.is_char_boundary(i) {
            i -= 1;
        }
        i
    }
    fn set_text(&mut self, s: String) {
        self.text = s;
        self.tail = 0;
    }
    fn clear_text(&mut self) {
        self.set_text(String::new());
    }
    /// Commands matching the composer while it holds a bare `/prefix`, in menu order;
    /// MCP servers while it holds `/mcp prefix`.
    fn command_menu(&self) -> Vec<Command> {
        let Some(prefix) = self.text.strip_prefix('/') else {
            return vec![];
        };
        if let Some(server) = prefix.strip_prefix("mcp ") {
            if server.contains(char::is_whitespace) || self.view == View::Picker {
                return vec![];
            }
            return self
                .mcp_rows()
                .into_iter()
                .filter(|c| c.name["mcp ".len()..].starts_with(server))
                .collect();
        }
        if prefix.contains(char::is_whitespace) {
            return vec![];
        }
        self.commands()
            .into_iter()
            .filter(|c| c.name.starts_with(prefix))
            .collect()
    }
    fn builtins(&self) -> &'static [Command] {
        match self.view {
            View::Home => HOME_COMMANDS,
            View::Job(_) => JOB_COMMANDS,
            View::Picker => &[],
        }
    }
    /// The built-in commands, then the skills; a built-in name hides a skill with the same name.
    fn commands(&self) -> Vec<Command> {
        let builtins = self.builtins();
        if builtins.is_empty() {
            return vec![];
        }
        let skills = self
            .skills
            .iter()
            .filter(|s| !builtins.iter().any(|c| c.name == s.name))
            .map(|s| Command {
                name: s.name.clone().into(),
                arg: "[args]",
                help: if s.description.is_empty() {
                    "skill".into()
                } else {
                    s.description.clone().into()
                },
                kind: Kind::Skill,
            });
        builtins.iter().cloned().chain(skills).collect()
    }
    fn skill(&self, name: &str) -> Option<&Skill> {
        if self.builtins().iter().any(|c| c.name == name) {
            return None;
        }
        self.skills.iter().find(|s| s.name == name)
    }
    /// Every MCP server found in the agents' settings or listed in `crewup.toml`, with its state.
    fn mcp_rows(&self) -> Vec<Command> {
        let on = &self.proj.cfg.mcp_servers;
        let mut names: Vec<&str> = self.mcp.iter().map(|s| s.name.as_str()).collect();
        names.extend(on.iter().map(String::as_str));
        names.sort();
        names.dedup();
        names
            .into_iter()
            .map(|n| {
                let state = if on.iter().any(|s| s == n) {
                    "on "
                } else {
                    "off"
                };
                let agents = self
                    .mcp
                    .iter()
                    .find(|s| s.name == n)
                    .map_or("not found in agent settings".to_string(), |s| {
                        s.agents.join(", ")
                    });
                Command {
                    name: format!("mcp {n}").into(),
                    arg: "",
                    help: format!("{state} · {agents}").into(),
                    kind: Kind::Mcp,
                }
            })
            .collect()
    }
    /// Look up skills and MCP servers again.
    fn rescan(&mut self) {
        let home = self.home.as_deref();
        self.skills = crate::discover::skills(&self.proj.root, home);
        self.mcp = crate::discover::mcp_servers(&self.proj.root, home);
    }
    fn open_questions(&self, id: i64) -> &[Question] {
        self.questions.get(&id).map(Vec::as_slice).unwrap_or(&[])
    }
    fn refresh(&mut self) -> Result<()> {
        self.topics = self.store.topics()?;
        self.times = self.store.topic_times()?;
        self.working = self.store.active_agents()?;
        self.questions.clear();
        for t in self
            .topics
            .iter()
            .filter(|t| t.status == TopicStatus::WaitingHuman)
        {
            let qs = unanswered(&self.store.messages(t.id, 0)?);
            if !qs.is_empty() {
                self.questions.insert(t.id, qs);
            }
        }
        match self.job().map(|t| t.id) {
            Some(id) => {
                self.msgs = self.store.messages(id, 0)?;
                self.tasks = self.store.tasks(id)?;
                self.locks = self.store.locks(Some(id))?;
                self.usage = self.store.usage_by_agent(id)?;
            }
            None => {
                self.msgs.clear();
                self.tasks.clear();
                self.locks.clear();
                self.usage.clear();
            }
        }
        self.agents = self.store.agents()?;
        self.agents.retain(|a| self.crew.contains(&a.id.as_str()));
        let nq = self.job().map_or(0, |t| self.open_questions(t.id).len());
        self.q_tab = self.q_tab.min(nq.saturating_sub(1));
        Ok(())
    }
    /// A topic needs the user: an open question, or it ran out of turns.
    fn needs_user(&self, t: &Topic) -> bool {
        t.status == TopicStatus::BudgetExhausted
            || t.status == TopicStatus::WaitingHuman
            || !self.open_questions(t.id).is_empty()
    }
    /// Ring the bell when a topic starts waiting for the user.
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
    async fn admin(&mut self, op: &str, body: Value) -> Option<Value> {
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
        match r {
            Ok(v) => {
                self.flash.clear();
                Some(v)
            }
            Err(e) => {
                self.flash = format!("error: {e}");
                None
            }
        }
    }
    /// Last lines of the newest run log of an agent working on the open job.
    fn live_tail(&self, n: usize) -> Option<(String, Vec<String>)> {
        let working = self.working.get(&self.job()?.id)?;
        let a = self
            .agents
            .iter()
            .find(|a| a.status == crate::store::AgentStatus::Running && working.contains(&a.id))?;
        let path = self.store.latest_run_log(&a.id).ok()??;
        let s = std::fs::read_to_string(path).unwrap_or_default();
        let lines: Vec<String> = s
            .lines()
            .filter(|l| !l.trim().is_empty())
            .filter_map(readable)
            .collect();
        Some((
            a.id.clone(),
            lines[lines.len().saturating_sub(n)..].to_vec(),
        ))
    }
}

/// A log line for the output view. Claude's stream-json lines become the assistant's text and tool
/// names; system and tool-result lines are dropped. Anything else is shown as written.
fn readable(l: &str) -> Option<String> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(l) else {
        return Some(l.to_string());
    };
    // agy's stream-json: show tool calls as they start; text arrives in tiny deltas, so skip it.
    if let Some(ev) = v["event"].as_str() {
        let u = &v["step_update"];
        return (ev == "step_update" && u["step_type"] == "tool" && u["state"] == "ACTIVE")
            .then(|| format!("→ {}", u["tool_name"].as_str().unwrap_or("tool")));
    }
    match v["type"].as_str() {
        Some("assistant") => {
            let parts: Vec<String> = v["message"]["content"]
                .as_array()?
                .iter()
                .filter_map(|c| match c["type"].as_str()? {
                    "text" => c["text"].as_str().map(|t| t.replace('\n', " ")),
                    "tool_use" => Some(format!("→ {}", c["name"].as_str()?)),
                    _ => None,
                })
                .collect();
            (!parts.is_empty()).then(|| parts.join(" "))
        }
        Some("system" | "user" | "result" | "rate_limit_event") => None,
        _ => Some(l.to_string()),
    }
}

/// Questions the agents asked the user and the user has not answered yet: the newest `ask_human`
/// question per agent, until a later message from the user addresses that agent (or `all`).
/// Plain posts to `human` are status reports and never replace a question.
fn unanswered(msgs: &[Msg]) -> Vec<Question> {
    let mut out: Vec<Question> = vec![];
    for m in msgs {
        if m.sender == "you" {
            out.retain(|q| q.agent != m.recipient && m.recipient != "all");
        } else if m.question && AGENTS.contains(&m.sender.as_str()) {
            out.retain(|q| q.agent != m.sender);
            out.push(Question {
                agent: m.sender.clone(),
                body: m.body.clone(),
                ts: m.ts,
            });
        }
    }
    out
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

/// Some(true): keep running in the background, Some(false): shut down, None: go back.
fn ask_keep(term: &mut DefaultTerminal) -> Result<Option<bool>> {
    loop {
        term.draw(|f| {
            let a = draw::centered(f.area(), 50, 20);
            f.render_widget(Clear, a);
            f.render_widget(
                Paragraph::new(
                    "Keep crew running in the background?\n\ny = yes (agents keep working; reopen with `crew`)\nn = no (stop crew and its agents)\nEsc = go back",
                )
                .block(Block::bordered().title("Quit"))
                .style(Style::new().bg(BG).fg(FG)),
                a,
            );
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

/// Open the TUI against the crew running in the background. Returns true when the user chose to
/// keep that crew running; otherwise it has been told to shut down.
pub async fn run(proj: Project, yolo: bool, start: Start) -> Result<bool> {
    let mut app = App::new(proj, yolo)?;
    app.start(start);
    let mut term = enter();
    let r = event_loop(&mut term, &mut app).await;
    leave();
    let keep = r?;
    if !keep {
        app.admin("down", json!({})).await;
        if !app.flash.is_empty() {
            eprintln!("could not stop crew: {}. Run `crew down`.", app.flash);
        }
    }
    Ok(keep)
}

#[cfg(test)]
mod readable_tests {
    use super::readable;

    #[test]
    fn stream_json_lines_become_text() {
        let a = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"hi"},{"type":"tool_use","name":"Read"}]}}"#;
        assert_eq!(readable(a).as_deref(), Some("hi → Read"));
        assert_eq!(readable(r#"{"type":"system"}"#), None);
        let t = r#"{"event":"step_update","step_update":{"step_type":"tool","state":"ACTIVE","tool_name":"read_file"}}"#;
        assert_eq!(readable(t).as_deref(), Some("→ read_file"));
        assert_eq!(readable(r#"{"event":"result","result":{}}"#), None);
        assert_eq!(readable("plain").as_deref(), Some("plain"));
    }
}
