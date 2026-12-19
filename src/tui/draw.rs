//! Rendering: every `draw` also records the click targets used by `input`.
use super::*;

fn topic_icon(s: TopicStatus) -> &'static str {
    match s {
        TopicStatus::Open => "●",
        TopicStatus::WaitingHuman => "⏸",
        TopicStatus::Done => "✓",
        TopicStatus::Stopped => "■",
        TopicStatus::BudgetExhausted => "!",
    }
}

fn agent_icon(s: AgentStatus) -> &'static str {
    match s {
        AgentStatus::Running => "●",
        AgentStatus::Degraded => "✗",
        AgentStatus::Idle => "○",
    }
}

impl App {
    pub(super) fn draw(&mut self, f: &mut Frame) {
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
                let st = if t.status == TopicStatus::WaitingHuman
                    || t.status == TopicStatus::BudgetExhausted
                {
                    Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };
                ListItem::new(format!("{} #{} {}", topic_icon(t.status), t.id, t.title)).style(st)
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
                        && self
                            .cur()
                            .is_some_and(|t| t.status == TopicStatus::WaitingHuman);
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
                    agent_icon(a.status),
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

pub(super) fn centered(r: Rect, px: u16, py: u16) -> Rect {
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
