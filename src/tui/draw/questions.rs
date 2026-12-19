//! The question panel: the user's open questions, with numbered lines shown as options.
use super::*;

impl App {
    /// Numbered lines in a question ("1. Per account") become options.
    pub(in crate::tui) fn split_options(body: &str) -> (String, Vec<String>) {
        let mut text = vec![];
        let mut opts = vec![];
        for l in body.lines() {
            let t = l.trim_start();
            let digits = t.chars().take_while(char::is_ascii_digit).count();
            let rest = &t[digits..];
            if digits > 0 && (rest.starts_with(". ") || rest.starts_with(") ")) {
                opts.push(rest[2..].trim().to_string());
            } else {
                text.push(l);
            }
        }
        if opts.len() < 2 {
            return (body.to_string(), vec![]);
        }
        (text.join("\n").trim_end().to_string(), opts)
    }

    pub(super) fn question_height(&self, qs: &[Question], w: usize) -> u16 {
        let q = &qs[self.q_tab.min(qs.len() - 1)];
        let (body, opts) = Self::split_options(&q.body);
        let n = markdown::render(&body, w, Style::new()).len();
        (4 + 2 + 1 + n + 1 + opts.len() + 1) as u16 + 1
    }
    pub(super) fn draw_questions(&mut self, f: &mut Frame, r: Rect, qs: &[Question]) {
        let tab = self.q_tab.min(qs.len() - 1);
        let q = &qs[tab];
        let (body, opts) = Self::split_options(&q.body);
        let mut hints = Bar::new();
        hints
            .chip("↑↓", "select", key(KeyCode::Down))
            .sep()
            .chip("Enter", "answer", key(KeyCode::Enter))
            .sep()
            .chip("←→", "switch question", key(KeyCode::Right))
            .sep()
            .chip("Esc", "answer later", key(KeyCode::Esc));
        let mut lines: Vec<Line<'static>> = vec![];
        let mut tabs: Vec<Span<'static>> = vec![];
        let mut x = 0u16;
        let mut tab_hits = vec![];
        for (i, qq) in qs.iter().enumerate() {
            let short = fit(first_line(&Self::split_options(&qq.body).0), 18);
            let label = format!(" {} {} {} ", i + 1, qq.agent, short);
            let w = cols(&label) as u16;
            let st = if i == tab {
                Style::new().bg(RULE).fg(WHITE).add_modifier(Modifier::BOLD)
            } else {
                Style::new().fg(DIM)
            };
            tabs.push(Span::styled(label, st));
            tabs.push(sp("  ", FG));
            tab_hits.push((x, w, i));
            x += w + 2;
        }
        lines.push(Line::from(tabs));
        lines.push(Line::default());
        lines.push(Line::from(vec![
            bold(format!("{} asks", q.agent), agent_color(&q.agent)),
            dim(format!(" · {}", age(q.ts, true))),
        ]));
        let inner_w = r.width.saturating_sub(6) as usize;
        for r in markdown::render(&body, inner_w, Style::new().fg(WHITE)) {
            lines.push(Line::from(r));
        }
        lines.push(Line::default());
        let opt_y = lines.len() as u16;
        let typing_row = opts.len();
        for (i, o) in opts.iter().enumerate() {
            lines.push(self.option_line(i == self.q_pick, &format!("{}. {o}", i + 1)));
        }
        let typing = self.q_pick >= typing_row;
        if typing && !self.text.is_empty() {
            // The selected row is one styled span, so a thin bar marks a cursor inside the text.
            let (a, b) = self.text.split_at(self.cursor());
            let mark = if b.is_empty() { "█" } else { "▏" };
            lines.push(self.option_line(true, &format!("{}. {a}{mark}{b}", typing_row + 1)));
        } else {
            lines.push(self.option_line(
                typing,
                &format!("{}. Type your own answer…", typing_row + 1),
            ));
        }
        let n = qs.len();
        let title = vec![bold(
            format!(" {n} question{} for you ", if n == 1 { "" } else { "s" }),
            RED,
        )];
        let e = Edges {
            border: RED,
            title,
            bottom_left: vec![],
            bottom_right: hints,
        };
        let inner = self.boxed(f, r, e, lines);
        for (x, w, i) in tab_hits {
            self.hits
                .push((Rect::new(inner.x + x, inner.y, w, 1), Hit::Tab(i)));
        }
        for i in 0..=opts.len() {
            self.hits.push((
                Rect::new(inner.x, inner.y + opt_y + i as u16, inner.width, 1),
                Hit::Option(i),
            ));
        }
    }
    fn option_line(&self, selected: bool, text: &str) -> Line<'static> {
        if selected {
            Line::from(Span::styled(
                format!("❯ {text}"),
                Style::new()
                    .bg(SELECT_BG)
                    .fg(BG)
                    .add_modifier(Modifier::BOLD),
            ))
        } else {
            Line::from(sp(
                format!("  {text}"),
                if text.contains("Type your own") {
                    DIM
                } else {
                    FG
                },
            ))
        }
    }
}
