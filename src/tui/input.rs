//! Keyboard and mouse handling.
use super::*;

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
    pub(super) fn select_at(&mut self, x: u16, y: u16) {
        let hit = |r: Rect| r.contains(Position::new(x, y));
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
        let hit = |r: Rect| r.contains(Position::new(x, y));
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
pub(super) async fn event_loop(
    term: &mut DefaultTerminal,
    app: &mut App,
    in_process: bool,
) -> Result<bool> {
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
                    let over = |r: Rect| r.contains(Position::new(m.column, m.row));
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
