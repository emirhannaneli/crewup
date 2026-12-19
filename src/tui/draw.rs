//! Rendering. Every draw rebuilds `App::hits`, the click targets used by `input`.
use super::*;
use crate::store::AgentStatus;
use ratatui::layout::Margin;
use ratatui::widgets::Padding;

const KEY_FG: Color = Color::Rgb(230, 233, 239);
const SELECT_BG: Color = Color::Rgb(230, 233, 239);
const DASH: Color = Color::Rgb(58, 65, 80);

fn sp(t: impl Into<String>, c: Color) -> Span<'static> {
    Span::styled(t.into(), Style::new().fg(c))
}
fn bold(t: impl Into<String>, c: Color) -> Span<'static> {
    Span::styled(t.into(), Style::new().fg(c).add_modifier(Modifier::BOLD))
}
fn dim(t: impl Into<String>) -> Span<'static> {
    sp(t, DIM)
}
fn cols(s: &str) -> usize {
    s.chars().count()
}
/// Cut `s` to `w` columns, ending in an ellipsis when it was longer.
fn fit(s: &str, w: usize) -> String {
    if cols(s) <= w {
        s.to_string()
    } else {
        s.chars().take(w.saturating_sub(1)).collect::<String>() + "…"
    }
}
/// Greedy word wrap that keeps explicit newlines.
fn wrap(text: &str, w: usize) -> Vec<String> {
    let w = w.max(8);
    let mut out = vec![];
    for para in text.lines() {
        let mut cur = String::new();
        for word in para.split_whitespace() {
            let mut word = word.to_string();
            while cols(&word) > w {
                let head: String = word.chars().take(w).collect();
                word = word.chars().skip(w).collect();
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                out.push(head);
            }
            if cur.is_empty() {
                cur = word;
            } else if cols(&cur) + 1 + cols(&word) <= w {
                cur.push(' ');
                cur.push_str(&word);
            } else {
                out.push(std::mem::replace(&mut cur, word));
            }
        }
        out.push(cur);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}
fn hhmm(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|d| d.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_default()
}
fn now() -> i64 {
    chrono::Utc::now().timestamp()
}
/// "now", "4m", "3h", "yesterday", "2d"; with `ago` it reads "4m ago".
fn age(ts: i64, ago: bool) -> String {
    let d = (now() - ts).max(0);
    let (n, unit) = match d {
        0..=59 => return "now".into(),
        60..=3599 => (d / 60, "m"),
        3600..=86399 => (d / 3600, "h"),
        86400..=172799 if !ago => return "yesterday".into(),
        _ => (d / 86400, "d"),
    };
    format!("{n}{unit}{}", if ago { " ago" } else { "" })
}
fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or("")
}

pub(super) fn centered(r: Rect, px: u16, py: u16) -> Rect {
    let v = Layout::vertical([
        Constraint::Percentage((100 - py) / 2),
        Constraint::Percentage(py),
        Constraint::Percentage((100 - py) / 2),
    ])
    .split(r);
    Layout::horizontal([
        Constraint::Percentage((100 - px) / 2),
        Constraint::Percentage(px),
        Constraint::Percentage((100 - px) / 2),
    ])
    .split(v[1])[1]
}

/// The coloured border and edge labels of a box.
struct Edges {
    border: Color,
    title: Vec<Span<'static>>,
    bottom_left: Vec<Span<'static>>,
    bottom_right: Bar,
}

/// A line of spans that tracks its width, so clickable chips know where they sit.
struct Bar {
    spans: Vec<Span<'static>>,
    width: u16,
    hits: Vec<(u16, u16, Hit)>,
}
impl Bar {
    fn new() -> Self {
        Self {
            spans: vec![],
            width: 0,
            hits: vec![],
        }
    }
    fn text(&mut self, s: Span<'static>) -> &mut Self {
        self.width += cols(&s.content) as u16;
        self.spans.push(s);
        self
    }
    /// A key chip followed by its label; clicking either presses the key.
    fn chip(&mut self, key: &str, label: &str, hit: Hit) -> &mut Self {
        let start = self.width;
        self.text(Span::styled(
            format!(" {key} "),
            Style::new().bg(RULE).fg(KEY_FG),
        ));
        self.text(dim(format!(" {label}")));
        self.hits.push((start, self.width, hit));
        self
    }
    fn sep(&mut self) -> &mut Self {
        self.text(dim("  ·  "))
    }
}
const CTRL: KeyModifiers = KeyModifiers::CONTROL;
const NONE: KeyModifiers = KeyModifiers::NONE;
fn ctrl(c: char) -> Hit {
    Hit::Key(KeyCode::Char(c), CTRL)
}
fn key(k: KeyCode) -> Hit {
    Hit::Key(k, NONE)
}

impl App {
    pub(super) fn draw(&mut self, f: &mut Frame) {
        self.hits.clear();
        let area = f.area();
        f.render_widget(Block::new().style(Style::new().bg(BG).fg(FG)), area);
        let rows = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(3),
            Constraint::Length(2),
        ])
        .split(area);
        match self.view {
            View::Home => self.draw_home(f, rows[0], rows[1], rows[2]),
            View::Job(_) => self.draw_job(f, rows[0], rows[1], rows[2]),
            View::Picker => self.draw_picker(f, rows[0], rows[1], rows[2]),
        }
    }

    fn agent_dots(&self) -> Vec<Span<'static>> {
        let mut v = vec![];
        for a in &self.agents {
            let dot = match a.status {
                AgentStatus::Running => "●",
                AgentStatus::Degraded => "✗",
                AgentStatus::Idle => "○",
            };
            v.push(sp(format!("{} {dot}", a.id), agent_color(&a.id)));
            v.push(dim("  "));
        }
        v
    }

    fn header(&self, f: &mut Frame, r: Rect, left: Vec<Span<'static>>, right: Vec<Span<'static>>) {
        let block = Block::new()
            .borders(Borders::BOTTOM)
            .border_style(Style::new().fg(RULE));
        let inner = block.inner(r).inner(Margin::new(2, 0));
        f.render_widget(block, r);
        let rw = right.iter().map(|s| cols(&s.content)).sum::<usize>() as u16;
        let c = Layout::horizontal([Constraint::Min(0), Constraint::Length(rw)]).split(inner);
        f.render_widget(Paragraph::new(Line::from(left)), c[0]);
        f.render_widget(Paragraph::new(Line::from(right)), c[1]);
    }

    /// Footer: hint chips on the left, quit on the right; a flash message replaces the hints.
    fn footer(&mut self, f: &mut Frame, r: Rect, mut left: Bar) {
        let block = Block::new()
            .borders(Borders::TOP)
            .border_style(Style::new().fg(RULE));
        let inner = block.inner(r).inner(Margin::new(2, 0));
        f.render_widget(block, r);
        let mut quit = Bar::new();
        quit.chip("Ctrl+C", "quit", ctrl('c'));
        let qw = quit.width;
        let c = Layout::horizontal([Constraint::Min(0), Constraint::Length(qw)]).split(inner);
        if self.flash.is_empty() {
            for (a, b, h) in &left.hits {
                self.hits
                    .push((Rect::new(c[0].x + a, c[0].y, b - a, 1), *h));
            }
            f.render_widget(
                Paragraph::new(Line::from(std::mem::take(&mut left.spans))),
                c[0],
            );
        } else {
            f.render_widget(
                Paragraph::new(Line::from(bold(fit(&self.flash, c[0].width as usize), RED))),
                c[0],
            );
        }
        for (a, b, h) in &quit.hits {
            self.hits
                .push((Rect::new(c[1].x + a, c[1].y, b - a, 1), *h));
        }
        f.render_widget(Paragraph::new(Line::from(quit.spans)), c[1]);
    }

    /// A bordered box whose edges carry labels, like the design's composer.
    fn boxed(&mut self, f: &mut Frame, r: Rect, e: Edges, body: Vec<Line<'static>>) -> Rect {
        let Edges {
            border,
            title,
            bottom_left,
            bottom_right,
        } = e;
        let mut block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(border))
            .padding(Padding::new(2, 2, 1, 1))
            .title_top(Line::from(title).left_aligned());
        if !bottom_left.is_empty() {
            block = block.title_bottom(Line::from(bottom_left).left_aligned());
        }
        let inner = block.inner(r);
        f.render_widget(block, r);
        // The right label sits on the bottom edge; its chips are clickable.
        let bw = bottom_right.width.min(r.width.saturating_sub(4));
        let bx = r.x + r.width.saturating_sub(bw + 2);
        let by = r.y + r.height.saturating_sub(1);
        if bw > 0 {
            f.render_widget(
                Paragraph::new(Line::from(bottom_right.spans.clone())).style(Style::new().bg(BG)),
                Rect::new(bx, by, bw, 1),
            );
            for (a, b, h) in &bottom_right.hits {
                if *b <= bw {
                    self.hits.push((Rect::new(bx + a, by, b - a, 1), *h));
                }
            }
        }
        f.render_widget(Paragraph::new(body), inner);
        inner
    }

    /// Composer text with a prompt and a cursor. A leading `@agent` keeps the agent's colour.
    fn composer_lines(&self, placeholder: &str) -> Vec<Line<'static>> {
        let mut out = vec![];
        let parts: Vec<&str> = self.text.split('\n').collect();
        for (i, p) in parts.iter().enumerate() {
            let mut l = vec![if i == 0 { dim("> ") } else { dim("  ") }];
            let (mention, rest) = match p.strip_prefix('@').and_then(|r| r.split_once(' ')) {
                Some((a, rest)) if AGENTS.contains(&a) => (Some(a), rest),
                _ => (None, *p),
            };
            if let Some(a) = mention {
                l.push(sp(format!("@{a}"), agent_color(a)));
                l.push(sp(" ", FG));
            }
            l.push(sp(rest.to_string(), FG));
            if i + 1 == parts.len() {
                if self.text.is_empty() && !placeholder.is_empty() {
                    l.push(Span::styled("█", Style::new().fg(KEY_FG)));
                    l.push(dim(format!(" {placeholder}")));
                } else {
                    l.push(Span::styled("█", Style::new().fg(KEY_FG)));
                }
            }
            out.push(Line::from(l));
        }
        out
    }

    // ---- home ----

    fn draw_home(&mut self, f: &mut Frame, head: Rect, body: Rect, foot: Rect) {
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
        let lines = self.text.split('\n').count() as u16;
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
        let lead = AGENTS[self.lead];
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
        let body_lines = self.composer_lines("");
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
                let style = if selected {
                    Style::new().bg(SELECT_BG).fg(BG)
                } else {
                    Style::new()
                };
                f.render_widget(Paragraph::new(Line::from(l)).style(style), rr);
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

    // ---- job ----

    fn draw_job(&mut self, f: &mut Frame, head: Rect, body: Rect, foot: Rect) {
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
                dim(format!("   turns {}/{}   lead ", t.spent, t.budget)),
                sp(t.lead.clone(), agent_color(&t.lead)),
            ],
        );

        let questioning = !qs.is_empty() && !self.q_hidden;
        let lines = self.text.split('\n').count() as u16;
        let box_h = if questioning {
            self.question_height(&qs, body.width.saturating_sub(8) as usize)
                .min(body.height * 2 / 3)
        } else {
            (lines + 4).max(5)
        };
        let inner = body.inner(Margin::new(2, 0));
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

        if questioning {
            self.draw_questions(f, v[2], &qs);
        } else {
            let to = if self.to == 0 {
                "all"
            } else {
                AGENTS[self.to - 1]
            };
            let mut bar = Bar::new();
            bar.chip("Enter", "send", key(KeyCode::Enter))
                .sep()
                .chip("@", "agent", key(KeyCode::Char('@')))
                .sep()
                .chip("/", "stop, live, budget", key(KeyCode::Char('/')))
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
                    format!("· {} question(s) waiting, Ctrl+A to answer ", qs.len()),
                    RED,
                ));
            }
            let body_lines = self.composer_lines("");
            let e = Edges {
                border: KEY_FG,
                title,
                bottom_left: vec![],
                bottom_right: bar,
            };
            self.boxed(f, v[2], e, body_lines);
        }

        // The question box carries its own hints, so the footer stays quiet there.
        let mut bar = Bar::new();
        if !questioning {
            bar.chip("Esc", "home", key(KeyCode::Esc))
                .sep()
                .chip("Ctrl+S", "stop", ctrl('s'))
                .sep()
                .chip("PgUp/PgDn", "scroll", key(KeyCode::PageUp));
        }
        self.footer(f, foot, bar);
    }

    fn draw_messages(&mut self, f: &mut Frame, r: Rect) {
        let live = self.live_tail(if self.live { r.height as usize } else { 1 });
        let live_h = if live.is_some() { 2 } else { 0 };
        let area_h = r.height.saturating_sub(live_h);
        let ma = Rect::new(r.x, r.y, r.width, area_h);
        let mut lines: Vec<Line<'static>> = vec![];
        if self.live {
            if let Some((a, tail)) = &live {
                lines.push(Line::from(vec![
                    sp(a.clone(), agent_color(a)),
                    dim(" live output"),
                ]));
                for l in tail {
                    lines.push(Line::from(dim(fit(l, r.width as usize))));
                }
            } else {
                lines.push(Line::from(dim("no agent is running")));
            }
        } else {
            let bw = (r.width as usize).saturating_sub(25);
            for m in &self.msgs {
                let who = if m.sender == "system" {
                    vec![dim("system")]
                } else {
                    vec![
                        sp(m.sender.clone(), agent_color(&m.sender)),
                        dim(format!(" → {}", m.recipient)),
                    ]
                };
                let wl: usize = who.iter().map(|s| cols(&s.content)).sum();
                let body_style = if m.sender == "system" { DIM } else { FG };
                for (i, b) in wrap(&m.body, bw).into_iter().enumerate() {
                    let mut l = if i == 0 {
                        let mut v = vec![dim(format!("{}  ", hhmm(m.ts)))];
                        v.extend(who.clone());
                        v.push(sp(" ".repeat(18usize.saturating_sub(wl)), FG));
                        v
                    } else {
                        vec![sp(" ".repeat(25), FG)]
                    };
                    l.push(sp(b, body_style));
                    lines.push(Line::from(l));
                }
                lines.push(Line::default());
            }
            lines.pop();
        }
        let h = ma.height as usize;
        let end = lines
            .len()
            .saturating_sub(self.scroll.min(lines.len().saturating_sub(1)));
        let start = end.saturating_sub(h);
        let shown: Vec<Line> = lines[start..end].to_vec();
        f.render_widget(Paragraph::new(shown), ma);
        if live_h > 0 && !self.live {
            let y = r.bottom() - 2;
            f.render_widget(
                Paragraph::new(Line::from(sp("┄".repeat(r.width as usize), DASH))),
                Rect::new(r.x, y, r.width, 1),
            );
            if let Some((a, tail)) = live {
                let last = tail.last().cloned().unwrap_or_default();
                let last = if last.is_empty() {
                    "working…".into()
                } else {
                    last
                };
                f.render_widget(
                    Paragraph::new(Line::from(vec![
                        sp(a.clone(), agent_color(&a)),
                        dim(" live · "),
                        dim(fit(&last, (r.width as usize).saturating_sub(a.len() + 18))),
                        dim("  "),
                        Span::styled(" /live ", Style::new().bg(RULE).fg(KEY_FG)),
                        dim(" to expand"),
                    ])),
                    Rect::new(r.x, y + 1, r.width, 1),
                );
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

    // ---- questions ----

    /// Numbered lines in a question ("1. Per account") become options.
    pub(super) fn split_options(body: &str) -> (String, Vec<String>) {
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
    fn question_height(&self, qs: &[Question], w: usize) -> u16 {
        let q = &qs[self.q_tab.min(qs.len() - 1)];
        let (body, opts) = Self::split_options(&q.body);
        (4 + 2 + 1 + wrap(&body, w).len() + 1 + opts.len() + 1) as u16 + 1
    }
    fn draw_questions(&mut self, f: &mut Frame, r: Rect, qs: &[Question]) {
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
        for l in wrap(&body, inner_w) {
            lines.push(Line::from(sp(l, WHITE)));
        }
        lines.push(Line::default());
        let opt_y = lines.len() as u16;
        let typing_row = opts.len();
        for (i, o) in opts.iter().enumerate() {
            lines.push(self.option_line(i == self.q_pick, &format!("{}. {o}", i + 1)));
        }
        let typing = self.q_pick >= typing_row;
        if typing && !self.text.is_empty() {
            lines.push(self.option_line(true, &format!("{}. {}█", typing_row + 1, self.text)));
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

    // ---- picker ----

    /// Topics matching the filter, grouped as waiting, running and earlier.
    pub(super) fn picker_groups(&self) -> [Vec<Topic>; 3] {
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

    fn draw_picker(&mut self, f: &mut Frame, head: Rect, body: Rect, foot: Rect) {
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
                let style = if sel {
                    Style::new().bg(SELECT_BG).fg(BG)
                } else {
                    Style::new()
                };
                f.render_widget(Paragraph::new(Line::from(line)).style(style), rr);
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

fn owner_color(o: &str) -> Color {
    agent_color(o)
}
