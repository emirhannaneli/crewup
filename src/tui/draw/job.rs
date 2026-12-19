//! The job screen: one topic's chat, its sidebar and its open questions.
use super::*;

impl App {
    pub(super) fn draw_job(&mut self, f: &mut Frame, head: Rect, body: Rect, foot: Rect) {
        let Some(t) = self.job().cloned() else {
            self.view = View::Home;
            return;
        };
        let qs = self.open_questions(t.id).to_vec();
        let status = match t.status {
            _ if !qs.is_empty() => bold(
                format!(
                    "‖ {} question{} for you",
                    qs.len(),
                    if qs.len() == 1 { "" } else { "s" }
                ),
                RED,
            ),
            TopicStatus::Open if self.working.contains_key(&t.id) => {
                sp(format!("{} working", spinner()), GREEN)
            }
            TopicStatus::Open => sp("● open", GREEN),
            TopicStatus::WaitingHuman => sp("‖ waiting for you", RED),
            TopicStatus::BudgetExhausted => sp("! out of turns", RED),
            TopicStatus::Stopped => sp("■ stopped", DIM),
            TopicStatus::Done => sp("✓ done", GREEN),
        };
        self.header(
            f,
            head,
            vec![
                bold("crewup", WHITE),
                dim(" · "),
                bold(format!("#{} {}", t.id, t.title), WHITE),
            ],
            vec![
                status,
                dim(format!("   turns {}/{}", t.spent, t.budget)),
                dim(if self.usage.is_empty() {
                    String::new()
                } else {
                    format!(" · {}", Usage::total(self.usage.iter().map(|(_, u)| u)))
                }),
                dim(caps(&t)),
                dim("   lead "),
                sp(t.lead.clone(), agent_color(&t.lead)),
            ],
        );

        let questioning = !qs.is_empty() && !self.q_hidden;
        let inner = body.inner(Margin::new(2, 0));
        let box_h = if questioning {
            self.question_height(&qs, body.width.saturating_sub(8) as usize)
                .min(body.height * 2 / 3)
        } else {
            let lines = self.composer_lines(inner.width, usize::MAX).len() as u16;
            (lines + 4).clamp(5, (body.height / 2).max(5))
        };
        let v = Layout::vertical([
            Constraint::Min(3),
            Constraint::Length(1),
            Constraint::Length(box_h.min(inner.height.saturating_sub(4))),
        ])
        .split(inner);
        let wide = inner.width >= 100;
        let h = Layout::horizontal([
            Constraint::Min(30),
            Constraint::Length(if wide { 30 } else { 0 }),
        ])
        .split(v[0]);
        self.draw_messages(f, h[0]);
        if wide {
            self.draw_sidebar(f, h[1], &t, !qs.is_empty());
        }
        // Who is working, right above the composer, at any width.
        if let Some(who) = self.working.get(&t.id).filter(|w| !w.is_empty()) {
            let mut l = vec![sp(format!("{} ", spinner()), GREEN)];
            for (i, a) in who.iter().enumerate() {
                if i > 0 {
                    l.push(dim(", "));
                }
                l.push(bold(a.clone(), agent_color(a)));
            }
            l.push(dim(if who.len() == 1 {
                " is working…"
            } else {
                " are working…"
            }));
            f.render_widget(Paragraph::new(Line::from(l)), v[1]);
        }

        if questioning {
            self.draw_questions(f, v[2], &qs);
        } else {
            let to = if self.to == 0 {
                "all"
            } else {
                self.crew[self.to - 1]
            };
            let mut bar = Bar::new();
            bar.chip("Enter", "send", key(KeyCode::Enter))
                .sep()
                .chip("@", "agent", key(KeyCode::Char('@')))
                .sep()
                .chip("/", "commands", key(KeyCode::Char('/')))
                .sep()
                .chip("Ctrl+N", "new job", ctrl('n'))
                .sep()
                .chip("Ctrl+R", "jobs", ctrl('r'));
            let mut title = vec![
                bold(format!(" message #{} ", t.id), WHITE),
                dim("· to "),
                sp(
                    format!("{to} ▾ "),
                    if self.to == 0 { FG } else { agent_color(to) },
                ),
            ];
            if !qs.is_empty() {
                title.push(bold(
                    format!("· {} question(s) waiting, Ctrl+Q to answer ", qs.len()),
                    RED,
                ));
            }
            let body_lines =
                self.composer_lines(v[2].width, v[2].height.saturating_sub(4) as usize);
            let e = Edges {
                border: KEY_FG,
                title,
                bottom_left: vec![],
                bottom_right: bar,
            };
            self.boxed(f, v[2], e, body_lines);
            self.draw_command_menu(f, v[2], body);
        }

        // The question box carries its own hints, so the footer stays quiet there.
        let mut bar = Bar::new();
        if !questioning {
            bar.chip(
                "Esc",
                if self.output { "chat" } else { "home" },
                key(KeyCode::Esc),
            )
            .sep()
            .chip(
                "Ctrl+O",
                if self.output { "chat" } else { "agent output" },
                ctrl('o'),
            )
            .sep()
            .chip("Ctrl+S", "stop", ctrl('s'))
            .sep()
            .chip("PgUp/PgDn", "scroll", key(KeyCode::PageUp));
        }
        self.footer(f, foot, bar);
    }

    fn draw_messages(&mut self, f: &mut Frame, r: Rect) {
        // Keep a few hundred lines so the output view can scroll back.
        let live = self.live_tail(if self.output { 500 } else { 1 });
        let live_h = if live.is_some() && !self.output { 2 } else { 0 };
        let area_h = r.height.saturating_sub(live_h);
        let ma = Rect::new(r.x, r.y, r.width, area_h);
        let mut lines: Vec<Line<'static>> = vec![];
        if self.output {
            if let Some((a, tail)) = &live {
                lines.push(Line::from(vec![
                    sp(a.clone(), agent_color(a)),
                    dim(" output · Ctrl+O or Esc back to chat"),
                ]));
                for l in tail {
                    lines.push(Line::from(dim(fit(l, r.width as usize))));
                }
            } else {
                lines.push(Line::from(dim(
                    "No agent is working right now. Ctrl+O or Esc back to chat",
                )));
            }
        } else {
            for m in &self.msgs {
                lines.extend(chat_bubble(m, r.width as usize));
                lines.push(Line::default());
            }
            lines.pop();
        }
        let h = ma.height as usize;
        // Stop once the oldest line reaches the top; clamping the stored value also keeps
        // extra Up presses from piling up before Down responds.
        self.scroll = self.scroll.min(lines.len().saturating_sub(h));
        let end = lines.len() - self.scroll;
        let start = end.saturating_sub(h);
        let shown: Vec<Line> = lines[start..end].to_vec();
        f.render_widget(Paragraph::new(shown), ma);
        if live_h > 0 {
            let y = r.bottom() - 2;
            f.render_widget(
                Paragraph::new(Line::from(sp("┄".repeat(r.width as usize), DASH))),
                Rect::new(r.x, y, r.width, 1),
            );
            if let Some((a, tail)) = live {
                let last = tail.last().cloned().unwrap_or_default();
                const HINT: &str = "   Ctrl+O  show output";
                let room = (r.width as usize).saturating_sub(a.len() + 3 + HINT.len());
                let row = Rect::new(r.x, y + 1, r.width, 1);
                f.render_widget(
                    Paragraph::new(Line::from(vec![
                        sp(a.clone(), agent_color(&a)),
                        dim(" › "),
                        dim(fit(&last, room)),
                        dim("  "),
                        Span::styled(" Ctrl+O ", Style::new().bg(RULE).fg(KEY_FG)),
                        dim(" show output"),
                    ])),
                    row,
                );
                self.hits.push((row, ctrl('o')));
            }
        }
    }

    fn draw_sidebar(&mut self, f: &mut Frame, r: Rect, t: &Topic, questions: bool) {
        let r = Rect::new(r.x + 1, r.y, r.width.saturating_sub(1), r.height);
        let block = Block::new()
            .borders(Borders::LEFT)
            .border_style(Style::new().fg(RULE))
            .padding(Padding::new(2, 0, 0, 0));
        let inner = block.inner(r);
        f.render_widget(block, r);
        let w = inner.width as usize;
        let mut l: Vec<Line<'static>> = vec![Line::from(bold("Crew", DIM))];
        let asked: Vec<&str> = self
            .open_questions(t.id)
            .iter()
            .map(|q| q.agent.as_str())
            .collect();
        let working = self.working.get(&t.id).cloned().unwrap_or_default();
        for a in &self.agents {
            let (txt, c) = if asked.contains(&a.id.as_str()) {
                ("‖ asked you".to_string(), RED)
            } else if working.contains(&a.id) {
                (format!("● working #{}", t.id), agent_color(&a.id))
            } else if a.status == AgentStatus::Degraded {
                ("✗ degraded".into(), RED)
            } else {
                ("○ idle".into(), DIM)
            };
            let pad = w.saturating_sub(cols(&a.id) + cols(&txt));
            l.push(Line::from(vec![
                sp(a.id.clone(), agent_color(&a.id)),
                sp(" ".repeat(pad), FG),
                sp(txt, c),
            ]));
            if let Some((_, u)) = self.usage.iter().find(|(id, _)| *id == a.id) {
                l.push(Line::from(dim(fit(&format!("  {u}"), w))));
            }
            if a.status == AgentStatus::Degraded && !working.contains(&a.id) {
                let why = a.reason.as_deref().unwrap_or("failed twice in a row");
                l.extend(
                    degraded_reason(why, w)
                        .into_iter()
                        .map(|s| Line::from(dim(s))),
                );
            }
        }
        l.push(Line::default());
        let done = self.tasks.iter().filter(|x| x.status == "done").count();
        let mut head = format!("Tasks · {done}/{} done", self.tasks.len());
        if questions && !self.locks.is_empty() {
            head += &format!(
                " · {} lock{}",
                self.locks.len(),
                if self.locks.len() == 1 { "" } else { "s" }
            );
        }
        l.push(Line::from(bold(head, DIM)));
        for x in &self.tasks {
            let (ic, c) = match x.status.as_str() {
                "done" => ("✓", GREEN),
                "in_progress" => ("◐", x.owner.as_deref().map_or(DIM, agent_color)),
                "review" => ("◑", x.owner.as_deref().map_or(DIM, agent_color)),
                "blocked" => ("✗", RED),
                _ => ("○", DIM),
            };
            let owner = x.owner.clone().unwrap_or_default();
            let title = fit(&x.title, w.saturating_sub(cols(&owner) + 7));
            l.push(Line::from(vec![
                sp(format!("{ic} "), c),
                sp(format!("#{} {title} ", x.id), FG),
                sp(owner.clone(), owner_color(&owner)),
            ]));
        }
        if !questions && !self.locks.is_empty() {
            l.push(Line::default());
            l.push(Line::from(bold("Locks", DIM)));
            for k in &self.locks {
                l.push(Line::from(vec![
                    sp(
                        fit(&k.path, w.saturating_sub(cols(&k.owner) + 1)),
                        agent_color(&k.owner),
                    ),
                    dim(format!(" {}", k.owner)),
                ]));
            }
        }
        f.render_widget(Paragraph::new(l), inner);
    }
}
