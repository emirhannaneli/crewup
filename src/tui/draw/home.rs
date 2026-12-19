//! The home screen: start a new topic.
use super::*;

impl App {
    pub(super) fn draw_home(&mut self, f: &mut Frame, head: Rect, body: Rect, foot: Rect) {
        let name = self
            .proj
            .root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut right = self.agent_dots();
        right.push(dim(self.proj.cfg.permission.clone()));
        if self.yolo {
            right.push(bold("  FULL PERMISSIONS", RED));
        }
        self.header(
            f,
            head,
            vec![bold("crewup", WHITE), dim(format!(" · {name}"))],
            right,
        );

        let margin = (body.width / 8).max(2);
        let inner = body.inner(Margin::new(margin, 0));
        let waiting: Vec<Topic> = self
            .topics
            .iter()
            .filter(|t| t.status != TopicStatus::Done && self.needs_user(t))
            .cloned()
            .collect();
        let running: Vec<Topic> = self
            .topics
            .iter()
            .filter(|t| t.status == TopicStatus::Open && !self.needs_user(t))
            .cloned()
            .collect();
        let lines = self.composer_lines(inner.width, usize::MAX).len() as u16;
        let comp_h = (lines + 4).clamp(6, 10);
        let section = |n: usize| if n == 0 { 0 } else { 2 + n.min(5) as u16 + 1 };
        let list_h = section(waiting.len()) + section(running.len());
        let total = 2 + comp_h + 1 + list_h;
        let y = inner.y + inner.height.saturating_sub(total) / 2;
        let mut y = y;

        f.render_widget(
            Paragraph::new(bold("What should the crew work on?", WHITE)),
            Rect::new(inner.x, y, inner.width, 1),
        );
        y += 2;
        let lead = self.crew[self.lead];
        let mut hints = Bar::new();
        hints
            .chip("Enter", "send", key(KeyCode::Enter))
            .sep()
            .chip(
                "Shift+Enter",
                "newline",
                Hit::Key(KeyCode::Enter, KeyModifiers::SHIFT),
            )
            .sep()
            .chip("Tab", "lead / budget", key(KeyCode::Tab));
        let crect = Rect::new(
            inner.x,
            y,
            inner.width,
            comp_h.min(inner.bottom().saturating_sub(y)),
        );
        let body_lines = self.composer_lines(crect.width, crect.height.saturating_sub(4) as usize);
        let e = Edges {
            border: KEY_FG,
            title: vec![bold(" new job ", WHITE)],
            bottom_left: vec![
                dim(" lead "),
                sp(format!("{lead} ▾"), agent_color(lead)),
                dim(" · budget "),
                bold(format!("{} turns ▾ ", BUDGETS[self.budget]), WHITE),
            ],
            bottom_right: hints,
        };
        self.boxed(f, crect, e, body_lines);
        let menu_at = crect;
        y = crect.bottom() + 2;

        let times = self.times.clone();
        let mut idx = 0usize;
        let mut sec = |app: &mut App,
                       f: &mut Frame,
                       y: &mut u16,
                       title: Span<'static>,
                       ts: &[Topic],
                       run: bool| {
            if ts.is_empty() || *y >= inner.bottom() {
                return;
            }
            f.render_widget(
                Paragraph::new(title),
                Rect::new(inner.x, *y, inner.width, 1),
            );
            *y += 2;
            for t in ts.iter().take(5) {
                if *y >= inner.bottom() {
                    break;
                }
                let rr = Rect::new(inner.x, *y, inner.width, 1);
                let selected = app.home_sel == Some(idx);
                idx += 1;
                let last = times.get(&t.id).map_or(0, |x| x.1);
                let (icon, ic) = if run {
                    ("●", GREEN)
                } else if t.status == TopicStatus::BudgetExhausted {
                    ("!", RED)
                } else {
                    ("‖", RED)
                };
                let mut l = vec![sp(icon, ic), dim(format!("  #{:<3}", t.id))];
                let tail = if run {
                    let who = app.working.get(&t.id).map(|v| v.join(", "));
                    match who {
                        Some(w) => format!(" — {w} working"),
                        None => format!(" — {} leads", t.lead),
                    }
                } else if let Some(q) = app.open_questions(t.id).last() {
                    format!(" — {} asks: “{}”", q.agent, first_line(&q.body))
                } else if t.status == TopicStatus::BudgetExhausted {
                    " — out of turns".into()
                } else {
                    " — waiting for you".into()
                };
                let right = if run {
                    format!("turns {}/{}", t.spent, t.budget)
                } else {
                    age(last, true)
                };
                let avail = (inner.width as usize).saturating_sub(7 + cols(&right) + 2);
                let title = fit(&t.title, avail);
                l.push(sp(title.clone(), FG));
                l.push(dim(fit(&tail, avail.saturating_sub(cols(&title)))));
                let used: usize = l.iter().map(|s| cols(&s.content)).sum();
                l.push(sp(
                    " ".repeat((inner.width as usize).saturating_sub(used + cols(&right))),
                    FG,
                ));
                l.push(dim(right));
                f.render_widget(Paragraph::new(list_row(l, selected)), rr);
                app.hits.push((rr, Hit::Open(t.id)));
                *y += 1;
            }
            *y += 2;
        };
        sec(
            self,
            f,
            &mut y,
            bold(format!("Waiting on you · {}", waiting.len()), RED),
            &waiting,
            false,
        );
        sec(
            self,
            f,
            &mut y,
            bold(format!("Running · {}", running.len()), DIM),
            &running,
            true,
        );
        // Drawn last so it covers the job lists and its rows win clicks.
        self.draw_command_menu(f, menu_at, body);

        let mut bar = Bar::new();
        bar.chip("Ctrl+R", "resume a job", ctrl('r'))
            .text(dim("   "))
            .chip("/", "commands", key(KeyCode::Char('/')))
            .text(dim("   "))
            .chip("@", "pick an agent", key(KeyCode::Char('@')))
            .text(dim("   "))
            .chip("?", "help", key(KeyCode::Char('?')));
        self.footer(f, foot, bar);
    }
}
