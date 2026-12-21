//! Keyboard and mouse handling.
use super::*;
use crossterm::event::KeyEventKind;

const CTRL: KeyModifiers = KeyModifiers::CONTROL;
const HELP: &str = "Enter send · Shift+Enter newline · ←→ Home End Ctrl+A/E move · Ctrl+←→ word · Ctrl+W/U/K delete · Tab lead/to · @agent · / commands · Ctrl+O agent output · Ctrl+Q questions · Ctrl+R jobs · Ctrl+N new job · Ctrl+S stop · Ctrl+C quit";

impl App {
    /// Topics listed on the home screen, in drawing order.
    fn home_ids(&self) -> Vec<i64> {
        let waiting = self
            .topics
            .iter()
            .filter(|t| t.status != TopicStatus::Done && self.needs_user(t))
            .take(5)
            .map(|t| t.id);
        let running = self
            .topics
            .iter()
            .filter(|t| t.status == TopicStatus::Open && !self.needs_user(t))
            .take(5)
            .map(|t| t.id);
        waiting.chain(running).collect()
    }
    fn picked(&self) -> Option<Topic> {
        self.picker_groups().into_iter().flatten().nth(self.pick)
    }

    /// Handle one key. Returns `Some(keep_running)` when the TUI should close.
    pub(super) async fn press(
        &mut self,
        term: &mut DefaultTerminal,
        code: KeyCode,
        m: KeyModifiers,
    ) -> Result<Option<bool>> {
        if m.contains(CTRL) && code == KeyCode::Char('c') {
            self.flash.clear();
            return ask_keep(term);
        }
        self.press_key(code, m).await;
        Ok(None)
    }

    /// Every key but Ctrl+C, which needs the terminal.
    pub(super) async fn press_key(&mut self, code: KeyCode, m: KeyModifiers) {
        self.flash.clear();
        self.sel = None;
        if m.contains(CTRL) {
            match code {
                KeyCode::Char('n') => {
                    self.view = View::Home;
                    self.clear_text();
                    return;
                }
                KeyCode::Char('r') => {
                    self.open_picker();
                    return;
                }
                KeyCode::Char('s') => {
                    let id = match self.view {
                        View::Job(id) => Some(id),
                        View::Picker => self.picked().map(|t| t.id),
                        View::Home => None,
                    };
                    if let Some(id) = id {
                        self.admin("stop", json!({"topic": id})).await;
                    }
                    return;
                }
                KeyCode::Char('o') => {
                    if matches!(self.view, View::Job(_)) {
                        self.output = !self.output;
                        self.scroll = 0;
                    }
                    return;
                }
                KeyCode::Char('q') => {
                    self.q_hidden = false;
                    return;
                }
                // Other Ctrl keys (Ctrl+A/E/W/U/K/J, Ctrl+arrows) edit the composer.
                _ => {}
            }
        }
        match self.view {
            View::Home => self.key_home(code, m).await,
            View::Job(id) => self.key_job(id, code, m).await,
            View::Picker => self.key_picker(code, m).await,
        }
    }

    pub(super) fn open_picker(&mut self) {
        if self.view != View::Picker {
            self.back = self.view;
            self.view = View::Picker;
        }
        self.filter.clear();
        self.pick = 0;
    }

    /// Keys for the `/` command menu, shown while the composer holds a bare `/prefix`.
    /// Returns true when the key was consumed.
    pub(super) async fn key_menu(&mut self, code: KeyCode, m: KeyModifiers) -> bool {
        let menu = self.command_menu();
        if menu.is_empty() {
            return false;
        }
        let sel = self.cmd_sel.min(menu.len() - 1);
        match code {
            KeyCode::Up => self.cmd_sel = sel.saturating_sub(1),
            KeyCode::Down => self.cmd_sel = (sel + 1).min(menu.len() - 1),
            KeyCode::Tab => self.set_text(format!("/{} ", menu[sel].name)),
            KeyCode::Enter if !m.intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) => {
                let c = &menu[sel];
                match c.kind {
                    // A skill takes the request as its argument, so it is completed for typing.
                    Kind::Skill => self.set_text(format!("/{} ", c.name)),
                    // Toggling a server keeps the list open on the same row.
                    Kind::Mcp => {
                        self.run_command(&c.name).await;
                        self.cmd_sel = sel;
                    }
                    // A required argument has to be typed first; anything else runs now.
                    Kind::Builtin if c.arg.is_empty() || c.arg.starts_with('[') => {
                        self.run_command(&c.name).await
                    }
                    Kind::Builtin => self.set_text(format!("/{} ", c.name)),
                }
            }
            KeyCode::Esc => self.clear_text(),
            _ => return false,
        }
        true
    }

    /// Run a slash command (without the leading `/`).
    async fn run_command(&mut self, cmd: &str) {
        self.clear_text();
        self.cmd_sel = 0;
        let (name, arg) = cmd.split_once(' ').unwrap_or((cmd, ""));
        let job = match self.view {
            View::Job(id) => Some(id),
            _ => None,
        };
        match (name, job) {
            ("jobs", _) => self.open_picker(),
            ("help", _) => self.flash = HELP.into(),
            ("new" | "home", _) => self.view = View::Home,
            ("stop", Some(id)) => {
                self.admin("stop", json!({"topic": id})).await;
            }
            ("output", Some(_)) => {
                self.output = !self.output;
                self.scroll = 0;
            }
            ("resume" | "budget", Some(id)) => {
                let n = arg.trim().parse::<i64>().ok();
                self.admin("resume", json!({"topic": id, "budget": n}))
                    .await;
            }
            ("mcp", _) if arg.trim().is_empty() => {
                self.rescan();
                if self.mcp_rows().is_empty() {
                    self.flash = "no MCP servers found in the agents' settings (.mcp.json, ~/.claude.json, ~/.codex/config.toml, .agents/mcp_config.json)".into();
                } else {
                    self.set_text("/mcp ".into());
                    self.flash =
                        "Enter turns a server on or off; agents get the change from their next run"
                            .into();
                }
            }
            ("mcp", _) => {
                self.toggle_mcp(arg.trim());
                self.set_text("/mcp ".into());
            }
            (name, _) if self.skill(name).is_some() => {
                let s = self.skill(name).cloned().unwrap();
                if !self.send(skill_prompt(&s, arg.trim())).await {
                    self.set_text(format!("/{cmd}"));
                }
            }
            (other, _) => {
                let names: Vec<String> =
                    self.builtins().iter().map(|c| c.name.to_string()).collect();
                self.flash = format!("unknown command /{other} ({})", names.join(", "));
            }
        }
    }

    /// Turn an MCP server on or off in `crewup.toml`.
    fn toggle_mcp(&mut self, name: &str) {
        let mut list = self.proj.cfg.mcp_servers.clone();
        let on = !list.iter().any(|s| s == name);
        if on {
            if !crate::config::valid_server_name(name) {
                self.flash = format!("invalid MCP server name '{name}'");
                return;
            }
            list.push(name.to_string());
        } else {
            list.retain(|s| s != name);
        }
        match crate::discover::set_mcp_servers(&self.proj.root.join("crewup.toml"), &list) {
            Ok(()) => {
                self.proj.cfg.mcp_servers = list;
                self.flash = format!(
                    "{name} {}; agents get the change from their next run",
                    if on { "on" } else { "off" }
                );
            }
            Err(e) => self.flash = format!("error: {e:#}"),
        }
    }

    /// Send composer text: a new job on home, a message in a job (`@agent` picks the recipient).
    /// Returns true when it was sent.
    async fn send(&mut self, text: String) -> bool {
        match self.view {
            View::Home => {
                let body = json!({
                    "text": text,
                    "lead": self.crew[self.lead],
                    "budget": BUDGETS[self.budget],
                });
                let Some(v) = self.admin("ask", body).await else {
                    return false;
                };
                self.clear_text();
                if let Some(id) = v["topic"].as_i64() {
                    self.open(id);
                }
                true
            }
            View::Job(id) => {
                let (to, body) = match text.strip_prefix('@').and_then(|r| r.split_once(' ')) {
                    Some((a, b)) if self.crew.contains(&a) => (a.to_string(), b.trim().to_string()),
                    _ => (
                        if self.to == 0 {
                            "all"
                        } else {
                            self.crew[self.to - 1]
                        }
                        .to_string(),
                        text.clone(),
                    ),
                };
                let sent = self
                    .admin("say", json!({"topic": id, "to": to, "body": body}))
                    .await
                    .is_some();
                if sent {
                    self.clear_text();
                    self.scroll = 0;
                }
                sent
            }
            View::Picker => false,
        }
    }

    /// Whether `text` starts with the name of a command or skill (`/name ...`).
    pub(super) fn is_command(&self, text: &str) -> bool {
        let Some(rest) = text.strip_prefix('/') else {
            return false;
        };
        let name = rest.split_whitespace().next().unwrap_or("");
        self.builtins().iter().any(|c| c.name == name) || self.skill(name).is_some()
    }

    /// Edit the composer text. Returns true when the key was consumed.
    /// Arrows, Home/End and the readline keys move the cursor; see `editor::apply`.
    pub(super) fn edit(&mut self, code: KeyCode, m: KeyModifiers) -> bool {
        let cur = self.cursor();
        let Some(cur) = editor::apply(&mut self.text, cur, code, m) else {
            return false;
        };
        self.tail = self.text.len() - cur;
        self.cmd_sel = 0;
        true
    }

    async fn key_home(&mut self, code: KeyCode, m: KeyModifiers) {
        if self.key_menu(code, m).await {
            return;
        }
        let ids = self.home_ids();
        match code {
            KeyCode::Tab => self.lead = (self.lead + 1) % self.crew.len(),
            KeyCode::BackTab => self.budget = (self.budget + 1) % BUDGETS.len(),
            KeyCode::Down if self.text.is_empty() && !ids.is_empty() => {
                self.home_sel = Some(self.home_sel.map_or(0, |i| (i + 1).min(ids.len() - 1)));
            }
            KeyCode::Up if self.text.is_empty() => {
                self.home_sel = self.home_sel.and_then(|i| i.checked_sub(1));
            }
            KeyCode::Esc => {
                self.home_sel = None;
                self.clear_text();
            }
            KeyCode::Char('?') if self.text.is_empty() => self.flash = HELP.into(),
            KeyCode::Enter if !m.intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) => {
                let text = self.text.trim().to_string();
                if text.is_empty() {
                    if let Some(id) = self.home_sel.and_then(|i| ids.get(i).copied()) {
                        self.open(id);
                    }
                } else if self.is_command(&text) {
                    // Other text starting with `/`, like a path, starts a job.
                    self.run_command(&text[1..]).await;
                } else {
                    self.send(text).await;
                }
            }
            _ => {
                self.edit(code, m);
            }
        }
    }

    async fn key_job(&mut self, id: i64, code: KeyCode, m: KeyModifiers) {
        let qs = self.open_questions(id).to_vec();
        if !qs.is_empty() && !self.q_hidden {
            return self.key_question(id, &qs, code, m).await;
        }
        if self.key_menu(code, m).await {
            return;
        }
        // Up/Down move between the lines of a multi-line message before they scroll.
        if matches!(code, KeyCode::Up | KeyCode::Down) && self.edit(code, m) {
            return;
        }
        match code {
            KeyCode::Up => self.scroll += 1,
            KeyCode::Down => self.scroll = self.scroll.saturating_sub(1),
            KeyCode::PageUp => self.scroll += 10,
            KeyCode::PageDown => self.scroll = self.scroll.saturating_sub(10),
            KeyCode::Tab => self.to = (self.to + 1) % (self.crew.len() + 1),
            KeyCode::Esc => {
                if !self.text.is_empty() {
                    self.clear_text();
                } else if self.output {
                    self.output = false;
                } else {
                    self.view = View::Home;
                }
            }
            KeyCode::Char('?') if self.text.is_empty() => self.flash = HELP.into(),
            KeyCode::Enter if !m.intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) => {
                self.submit_job(id).await
            }
            _ => {
                self.edit(code, m);
            }
        }
    }

    /// A message to the crew, or a slash command.
    async fn submit_job(&mut self, id: i64) {
        let text = self.text.trim().to_string();
        if text.is_empty() {
            return;
        }
        if let Some(cmd) = text.strip_prefix('/') {
            return self.run_command(cmd).await;
        }
        debug_assert_eq!(self.view, View::Job(id));
        self.send(text).await;
    }

    async fn key_question(&mut self, id: i64, qs: &[Question], code: KeyCode, m: KeyModifiers) {
        let tab = self.q_tab.min(qs.len() - 1);
        let (_, opts) = Self::split_options(&qs[tab].body);
        let typing_row = opts.len();
        // While typing an answer, the arrows and Home/End edit it; Left/Right switch questions
        // only when the answer is empty.
        let typing = self.q_pick >= typing_row;
        let arrows = matches!(code, KeyCode::Up | KeyCode::Down);
        let sideways = matches!(code, KeyCode::Left | KeyCode::Right);
        if typing && (arrows || !self.text.is_empty() || !sideways) && self.edit(code, m) {
            return;
        }
        match code {
            KeyCode::Up => self.q_pick = self.q_pick.saturating_sub(1),
            KeyCode::Down => self.q_pick = (self.q_pick + 1).min(typing_row),
            KeyCode::Left => self.switch_tab(tab.saturating_sub(1)),
            KeyCode::Right => self.switch_tab((tab + 1).min(qs.len() - 1)),
            KeyCode::Esc => {
                if self.q_pick >= typing_row && !self.text.is_empty() {
                    self.clear_text();
                } else {
                    self.q_hidden = true;
                }
            }
            KeyCode::Enter => {
                let answer = if self.q_pick < typing_row {
                    opts[self.q_pick].clone()
                } else {
                    self.text.trim().to_string()
                };
                if answer.is_empty() {
                    return;
                }
                let body = json!({"topic": id, "to": qs[tab].agent, "body": answer});
                if self.admin("say", body).await.is_some() {
                    self.clear_text();
                    self.q_pick = 0;
                    self.q_tab = tab.saturating_sub(1);
                }
            }
            KeyCode::Char(c) if self.q_pick < typing_row && c.is_ascii_digit() => {
                let n = c.to_digit(10).unwrap_or(0) as usize;
                if (1..=typing_row).contains(&n) {
                    self.q_pick = n - 1;
                }
            }
            _ => {
                if self.q_pick >= typing_row {
                    self.edit(code, m);
                }
            }
        }
    }
    fn switch_tab(&mut self, i: usize) {
        self.q_tab = i;
        self.q_pick = 0;
        self.clear_text();
    }

    async fn key_picker(&mut self, code: KeyCode, m: KeyModifiers) {
        match code {
            KeyCode::Up => self.pick = self.pick.saturating_sub(1),
            KeyCode::Down => self.pick += 1,
            KeyCode::Esc => {
                self.view = if self.back == View::Picker {
                    View::Home
                } else {
                    self.back
                };
            }
            KeyCode::Enter => {
                if let Some(t) = self.picked() {
                    self.open_from_picker(t).await;
                }
            }
            KeyCode::Char(c) if !m.contains(CTRL) => {
                self.filter.push(c);
                self.pick = 0;
            }
            KeyCode::Backspace => {
                self.filter.pop();
                self.pick = 0;
            }
            _ => {}
        }
    }
    /// Opening a stopped job or one out of turns also resumes it.
    async fn open_from_picker(&mut self, t: Topic) {
        if matches!(
            t.status,
            TopicStatus::Stopped | TopicStatus::BudgetExhausted
        ) {
            self.admin("resume", json!({"topic": t.id, "budget": null}))
                .await;
        }
        self.open(t.id);
    }

    async fn click(&mut self, term: &mut DefaultTerminal, x: u16, y: u16) -> Result<Option<bool>> {
        let Some(hit) = self
            .hits
            .iter()
            .rev()
            .find(|(r, _)| r.contains(Position::new(x, y)))
            .map(|(_, h)| *h)
        else {
            return Ok(None);
        };
        match hit {
            Hit::Key(code, m) => return self.press(term, code, m).await,
            Hit::Open(id) => {
                if self.view == View::Picker
                    && let Some(t) = self.topic(id).cloned()
                {
                    self.open_from_picker(t).await;
                } else {
                    self.open(id);
                }
            }
            Hit::Tab(i) => self.switch_tab(i),
            Hit::Command(i) => {
                self.cmd_sel = i;
                self.key_menu(KeyCode::Enter, KeyModifiers::NONE).await;
            }
            Hit::Option(i) => {
                self.q_pick = i;
                let qs = self.open_questions(self.job().map_or(0, |t| t.id)).to_vec();
                if let (Some(q), View::Job(id)) = (qs.get(self.q_tab), self.view) {
                    let n = Self::split_options(&q.body).1.len();
                    if i < n {
                        self.key_question(id, &qs, KeyCode::Enter, KeyModifiers::NONE)
                            .await;
                    }
                }
            }
        }
        Ok(None)
    }

    fn wheel(&mut self, up: bool) {
        match self.view {
            View::Job(_) => {
                self.scroll = if up {
                    self.scroll + 3
                } else {
                    self.scroll.saturating_sub(3)
                }
            }
            View::Picker => {
                self.pick = if up {
                    self.pick.saturating_sub(1)
                } else {
                    self.pick + 1
                }
            }
            View::Home => {}
        }
    }
}

/// The message `/skill args` sends: the agents are headless, so they get the skill by name and file.
pub(super) fn skill_prompt(s: &Skill, args: &str) -> String {
    let head = format!("Use the `{}` skill ({}).", s.name, s.path.display());
    if args.is_empty() {
        head
    } else {
        format!("{head}\n\n{args}")
    }
}

/// Returns true when crew should keep running in the background after the TUI closes.
pub(super) async fn event_loop(term: &mut DefaultTerminal, app: &mut App) -> Result<bool> {
    loop {
        app.refresh()?;
        if app.bell() {
            print!("\x07");
        }
        term.draw(|f| {
            app.draw(f);
            if let Some((a, b)) = app.sel {
                app.sel_text = select::paint(f.buffer_mut(), a, b);
            }
        })?;
        if !event::poll(Duration::from_millis(150))? {
            continue;
        }
        let r = match event::read()? {
            Event::Key(KeyEvent {
                code,
                modifiers,
                kind: KeyEventKind::Press | KeyEventKind::Repeat,
                ..
            }) => app.press(term, code, modifiers).await?,
            Event::Mouse(m) => match m.kind {
                MouseEventKind::Drag(MouseButton::Left) => {
                    if let Some(from) = app.drag_from {
                        app.sel = Some((from, (m.column, m.row)));
                    }
                    None
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    if app.sel.is_some() && !app.sel_text.is_empty() {
                        let _ = std::io::Write::write_all(
                            &mut std::io::stdout(),
                            select::osc52(&app.sel_text).as_bytes(),
                        );
                        app.flash = "copied".into();
                    }
                    app.drag_from = None;
                    None
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    app.sel = None;
                    app.drag_from = Some((m.column, m.row));
                    app.click(term, m.column, m.row).await?
                }
                MouseEventKind::ScrollUp => {
                    app.wheel(true);
                    None
                }
                MouseEventKind::ScrollDown => {
                    app.wheel(false);
                    None
                }
                _ => None,
            },
            _ => None,
        };
        if let Some(keep) = r {
            return Ok(keep);
        }
    }
}
