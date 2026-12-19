//! The topic picker: topics grouped as waiting, running and earlier, with a preview.
use super::*;

impl App {
    /// Topics matching the filter, grouped as waiting, running and earlier.
    pub(in crate::tui) fn picker_groups(&self) -> [Vec<Topic>; 3] {
        let f = self.filter.trim().to_lowercase();
        let f = f.trim_start_matches('#');
        let mut g: [Vec<Topic>; 3] = Default::default();
        for t in &self.topics {
            let hay = format!("{} {} {}", t.id, t.title.to_lowercase(), t.lead);
            if !f.is_empty() && !hay.contains(f) {
                continue;
            }
            let i = if t.status == TopicStatus::Done || t.status == TopicStatus::Stopped {
                2
            } else if self.needs_user(t) {
                0
            } else {
                1
            };
            g[i].push(t.clone());
        }
        g
    }

    pub(super) fn draw_picker(&mut self, f: &mut Frame, head: Rect, body: Rect, foot: Rect) {
        let name = self
            .proj
            .root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.header(
            f,
            head,
            vec![
                bold("crewup", WHITE),
                dim(format!(" · resume a job · {name}")),
            ],
            self.agent_dots(),
        );
        let inner = body.inner(Margin::new(2, 0));
        let v = Layout::vertical([Constraint::Length(5), Constraint::Min(3)]).split(inner);
        let mut hint = vec![Span::styled("█", Style::new().fg(KEY_FG))];
        if self.filter.is_empty() {
            hint.push(dim(" type to filter by title, #id or agent"));
        }
        let mut l = vec![dim("> "), sp(self.filter.clone(), FG)];
        l.extend(hint);
        let e = Edges {
            border: KEY_FG,
            title: vec![bold(" find a job ", WHITE)],
            bottom_left: vec![],
            bottom_right: Bar::new(),
        };
        self.boxed(f, v[0], e, vec![Line::from(l)]);

        let groups = self.picker_groups();
        let total: usize = groups.iter().map(Vec::len).sum();
        self.pick = self.pick.min(total.saturating_sub(1));
        let wide = v[1].width >= 90;
        let h = Layout::horizontal([
            Constraint::Min(30),
            Constraint::Length(if wide { 40 } else { 0 }),
        ])
        .split(v[1].inner(Margin::new(0, 1)));
        let r = h[0];
        let mut y = r.y;
        let mut flat = 0usize;
        let mut selected: Option<Topic> = None;
        for (gi, ts) in groups.iter().enumerate() {
            if ts.is_empty() {
                continue;
            }
            if y >= r.bottom() {
                break;
            }
            let title = ["Waiting on you", "Running", "Earlier"][gi];
            let c = if gi == 0 { RED } else { DIM };
            f.render_widget(
                Paragraph::new(bold(title, c)),
                Rect::new(r.x, y, r.width, 1),
            );
            y += 1;
            for t in ts {
                if y >= r.bottom() {
                    break;
                }
                let sel = flat == self.pick;
                if sel {
                    selected = Some(t.clone());
                }
                flat += 1;
                let rr = Rect::new(r.x, y, r.width, 1);
                let (icon, ic) = match t.status {
                    TopicStatus::Done => ("✓", GREEN),
                    TopicStatus::Stopped => ("■", DIM),
                    TopicStatus::BudgetExhausted => ("!", RED),
                    TopicStatus::WaitingHuman => ("‖", RED),
                    TopicStatus::Open if gi == 0 => ("‖", RED),
                    TopicStatus::Open => ("●", GREEN),
                };
                let turns = if t.status == TopicStatus::BudgetExhausted {
                    format!("{}/{} out", t.spent, t.budget)
                } else {
                    format!("{}/{}", t.spent, t.budget)
                };
                let turns_c = if t.status == TopicStatus::BudgetExhausted {
                    RED
                } else {
                    DIM
                };
                let last = self.times.get(&t.id).map_or(0, |x| x.1);
                let when = if t.status == TopicStatus::Open && gi == 1 {
                    "now".to_string()
                } else {
                    age(last, false)
                };
                let suffix = if t.status == TopicStatus::Stopped {
                    " — stopped"
                } else {
                    ""
                };
                let right_w = 10 + 10;
                let avail = (r.width as usize).saturating_sub(7 + right_w);
                let title = fit(&t.title, avail);
                let mut line = vec![
                    sp(icon, ic),
                    dim(format!("  #{:<3} ", t.id)),
                    sp(title.clone(), FG),
                    dim(fit(suffix, avail.saturating_sub(cols(&title)))),
                ];
                let used: usize = line.iter().map(|s| cols(&s.content)).sum();
                line.push(sp(
                    " ".repeat((r.width as usize).saturating_sub(used + right_w)),
                    FG,
                ));
                line.push(sp(format!("{turns:<10}"), turns_c));
                line.push(dim(format!("{when:>10}")));
                f.render_widget(Paragraph::new(list_row(line, sel)), rr);
                self.hits.push((rr, Hit::Open(t.id)));
                y += 1;
            }
            y += 1;
        }
        if total == 0 {
            f.render_widget(
                Paragraph::new(dim("no matching jobs")),
                Rect::new(r.x, r.y, r.width, 1),
            );
        }
        if wide {
            self.draw_preview(f, h[1], selected);
        }
        let mut bar = Bar::new();
        bar.chip("↑↓", "pick", key(KeyCode::Down))
            .sep()
            .chip("Enter", "open and answer", key(KeyCode::Enter))
            .sep()
            .chip("Ctrl+N", "new job", ctrl('n'))
            .sep()
            .chip("Ctrl+S", "stop", ctrl('s'))
            .sep()
            .chip("Esc", "back", key(KeyCode::Esc));
        self.footer(f, foot, bar);
    }

    fn draw_preview(&mut self, f: &mut Frame, r: Rect, t: Option<Topic>) {
        let block = Block::new()
            .borders(Borders::LEFT)
            .border_style(Style::new().fg(RULE))
            .padding(Padding::new(2, 0, 0, 0));
        let inner = block.inner(r);
        f.render_widget(block, r);
        let Some(t) = t else { return };
        let tasks = self.store.tasks(t.id).unwrap_or_default();
        let done = tasks.iter().filter(|x| x.status == "done").count();
        let started = self.times.get(&t.id).map_or(0, |x| x.0);
        let w = inner.width as usize;
        let mut l: Vec<Line<'static>> = vec![
            Line::from(bold(fit(&format!("#{} {}", t.id, t.title), w), WHITE)),
            Line::from(vec![
                dim("lead "),
                sp(t.lead.clone(), agent_color(&t.lead)),
                dim(format!(
                    " · tasks {done}/{} · started {}",
                    tasks.len(),
                    hhmm(started)
                )),
            ]),
            Line::default(),
        ];
        let msgs = self.store.messages(t.id, 0).unwrap_or_default();
        let qs = self.open_questions(t.id).to_vec();
        if let Some(q) = qs.last() {
            l.push(Line::from(bold(format!("┃ {} asks", q.agent), RED)));
            for x in wrap(&q.body, w.saturating_sub(2)).into_iter().take(5) {
                l.push(Line::from(vec![sp("┃ ", RED), sp(x, FG)]));
            }
            l.push(Line::default());
        }
        l.push(Line::from(bold("Last messages", DIM)));
        for m in msgs.iter().rev().take(3).rev() {
            l.push(Line::from(vec![
                sp(m.sender.clone(), agent_color(&m.sender)),
                dim(format!(
                    " {}",
                    fit(first_line(&m.body), w.saturating_sub(cols(&m.sender) + 1))
                )),
            ]));
        }
        f.render_widget(Paragraph::new(l), inner);
    }
}
