//! Rendering. Every draw rebuilds `App::hits`, the click targets used by `input`.
use super::*;
use crate::store::AgentStatus;
use ratatui::layout::Margin;
use ratatui::widgets::Padding;

mod home;
mod job;
mod picker;
mod questions;

/// Rows of the `/` menu shown at once.
const MENU_ROWS: usize = 10;
const KEY_FG: Color = Color::Rgb(230, 233, 239);
pub(super) const SELECT_BG: Color = Color::Rgb(230, 233, 239);
const DASH: Color = Color::Rgb(58, 65, 80);
/// Chat bubbles: the user's on the right, everyone else's on the left.
const MINE_BG: Color = Color::Rgb(40, 50, 68);
const THEIRS_BG: Color = Color::Rgb(30, 34, 42);

/// One chat message, messenger style: the user's bubble sits on the right, an agent's on the
/// left, and system notices are centered without a bubble.
fn chat_bubble(m: &Msg, width: usize) -> Vec<Line<'static>> {
    if m.sender == "system" {
        return wrap(&m.body, width.saturating_sub(8))
            .into_iter()
            .map(|l| Line::from(dim(l)).alignment(ratatui::layout::Alignment::Center))
            .collect();
    }
    let mine = m.sender == "you";
    let bg = if mine { MINE_BG } else { THEIRS_BG };
    // A bubble takes at most 3/4 of the width, with one column of padding on each side.
    let max_inner = (width * 3 / 4).saturating_sub(2).max(8);
    let body = markdown::render(&m.body, max_inner, Style::new().fg(FG));
    let row_w = |r: &[Span<'static>]| r.iter().map(|s| cols(&s.content)).sum::<usize>();
    let head = vec![
        sp(m.sender.clone(), agent_color(&m.sender)),
        dim(format!(" → {}", m.recipient)),
        dim(format!("  {}", hhmm(m.ts))),
    ];
    let head_w: usize = head.iter().map(|s| cols(&s.content)).sum();
    let inner = body.iter().map(|r| row_w(r)).max().unwrap_or(0).max(head_w);
    let indent = if mine {
        width.saturating_sub(inner + 2)
    } else {
        0
    };
    let pad = |spans: Vec<Span<'static>>, used: usize| {
        let mut v = vec![Span::raw(" ".repeat(indent)), Span::raw(" ")];
        v.extend(spans);
        v.push(Span::raw(" ".repeat(inner - used + 1)));
        Line::from(
            v.into_iter()
                .enumerate()
                .map(|(i, s)| {
                    // Code keeps its own background inside the bubble.
                    if i == 0 || s.style.bg.is_some() {
                        s
                    } else {
                        Span::styled(s.content, s.style.bg(bg))
                    }
                })
                .collect::<Vec<_>>(),
        )
    };
    let mut out = vec![pad(head, head_w)];
    for r in body {
        let w = row_w(&r);
        out.push(pad(r, w));
    }
    out
}

/// A list row. On the selected row every span turns dark, because span colors would
/// otherwise override the row style and leave light text on the light highlight.
fn list_row(spans: Vec<Span<'static>>, selected: bool) -> Line<'static> {
    if !selected {
        return Line::from(spans);
    }
    let st = Style::new().bg(SELECT_BG).fg(BG);
    Line::from(
        spans
            .into_iter()
            .map(|s| Span::styled(s.content, s.style.patch(st)))
            .collect::<Vec<_>>(),
    )
    .style(st)
}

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
/// The topic's cost and token caps for the job header, e.g. ` (cap $5.00 · 2.0M tok)`; empty without caps.
fn caps(t: &Topic) -> String {
    let mut c = vec![];
    if let Some(usd) = t.budget_usd {
        c.push(format!("${usd:.2}"));
    }
    if let Some(n) = t.budget_tokens {
        c.push(
            Usage {
                input: n,
                ..Default::default()
            }
            .to_string(),
        );
    }
    if c.is_empty() {
        String::new()
    } else {
        format!(" (cap {})", c.join(" · "))
    }
}
/// The sidebar shows at most this many lines of a degraded agent's last error.
const REASON_LINES: usize = 3;
/// Wrap a degraded agent's last error into a few indented sidebar lines.
fn degraded_reason(why: &str, w: usize) -> Vec<String> {
    let flat = why.split_whitespace().collect::<Vec<_>>().join(" ");
    let inner = w.saturating_sub(2);
    let mut lines = wrap(&flat, inner);
    if lines.len() > REASON_LINES {
        lines.truncate(REASON_LINES);
        let last = lines.pop().unwrap_or_default();
        lines.push(fit(&(last + " …"), inner));
    }
    lines.into_iter().map(|s| format!("  {s}")).collect()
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
/// Split styled spans into rows of at most `w` columns, cutting at any character so typed text
/// (and the cursor at its end) stays where it is as rows fill up.
fn hard_wrap(spans: Vec<Span<'static>>, w: usize) -> Vec<Vec<Span<'static>>> {
    let mut rows = vec![vec![]];
    let mut used = 0;
    for s in spans {
        let mut chars = s.content.chars().peekable();
        while chars.peek().is_some() {
            if used == w {
                rows.push(vec![]);
                used = 0;
            }
            let chunk: String = chars.by_ref().take(w - used).collect();
            used += cols(&chunk);
            if let Some(r) = rows.last_mut() {
                r.push(Span::styled(chunk, s.style));
            }
        }
    }
    rows
}
/// Mark the cursor at byte `at` of the spans' text: the character under it is drawn inverted, or
/// a block is appended when the cursor sits at the end.
fn with_cursor(spans: Vec<Span<'static>>, at: usize) -> Vec<Span<'static>> {
    let mut out = vec![];
    let mut off = 0;
    let mut placed = false;
    for s in spans {
        let len = s.content.len();
        if !placed && at < off + len {
            let i = at - off;
            let c = s.content[i..].chars().next().unwrap_or(' ');
            let j = i + c.len_utf8();
            out.push(Span::styled(s.content[..i].to_string(), s.style));
            out.push(Span::styled(c.to_string(), Style::new().bg(KEY_FG).fg(BG)));
            out.push(Span::styled(s.content[j..].to_string(), s.style));
            placed = true;
        } else {
            out.push(s);
        }
        off += len;
    }
    if !placed {
        out.push(Span::styled("█", Style::new().fg(KEY_FG)));
    }
    out.retain(|s| !s.content.is_empty());
    out
}
/// A spinner frame that advances with the clock (the TUI redraws every 150 ms).
fn spinner() -> &'static str {
    const FRAMES: [&str; 8] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"];
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    FRAMES[(ms / 150) as usize % FRAMES.len()]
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

    /// Composer text with a prompt and a cursor, wrapped to a box `width` columns wide (borders
    /// and padding included). A leading `@agent` keeps the agent's colour. At most `rows` lines
    /// are returned, chosen so the cursor row stays in view.
    pub(super) fn composer_lines(&self, width: u16, rows: usize) -> Vec<Line<'static>> {
        // Borders (2), padding (4) and the "> " prompt (2).
        let w = (width as usize).saturating_sub(8).max(1);
        let cursor = self.cursor();
        let mut out = vec![];
        let mut cursor_row = 0;
        let mut off = 0;
        for (i, p) in self.text.split('\n').enumerate() {
            let mut segs: Vec<Span<'static>> = vec![];
            let (mention, rest) = match p.strip_prefix('@').and_then(|r| r.split_once(' ')) {
                Some((a, rest)) if self.crew.contains(&a) => (Some(a), rest),
                _ => (None, p),
            };
            if let Some(a) = mention {
                segs.push(sp(format!("@{a}"), agent_color(a)));
                segs.push(sp(" ", FG));
            }
            segs.push(sp(rest.to_string(), FG));
            if (off..=off + p.len()).contains(&cursor) {
                let at = cursor - off;
                segs = with_cursor(segs, at);
                cursor_row = out.len() + cols(&p[..at]) / w;
            }
            off += p.len() + 1;
            for (j, row) in hard_wrap(segs, w).into_iter().enumerate() {
                let lead = if i == 0 && j == 0 { "> " } else { "  " };
                let mut l = vec![dim(lead)];
                l.extend(row);
                out.push(Line::from(l));
            }
        }
        let skip = (cursor_row + 1).saturating_sub(rows);
        out.into_iter().skip(skip).take(rows).collect()
    }

    /// The `/` command menu, drawn over the screen next to the composer: above it when there is
    /// room inside `area`, below it otherwise.
    fn draw_command_menu(&mut self, f: &mut Frame, composer: Rect, area: Rect) {
        let menu = self.command_menu();
        if menu.is_empty() {
            return;
        }
        let sel = self.cmd_sel.min(menu.len() - 1);
        // Many skills make a long list; show a window of it that follows the selection.
        let rows = menu.len().min(MENU_ROWS);
        let first = (sel + 1).saturating_sub(rows);
        let menu = &menu[first..first + rows];
        let h = rows as u16 + 2;
        let y = if composer.y >= area.y + h {
            composer.y - h
        } else {
            composer.bottom().min(area.bottom().saturating_sub(h))
        };
        let r = Rect::new(composer.x, y, composer.width, h.min(area.bottom() - y));
        let name_w = menu
            .iter()
            .map(|c| cols(&c.name) + cols(c.arg) + 2)
            .max()
            .unwrap_or(0)
            .min(r.width as usize / 2);
        let inner_w = r.width.saturating_sub(2) as usize;
        let lines: Vec<Line<'static>> = menu
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let head = format!(" /{} {}", c.name, c.arg);
                let pad = " ".repeat((name_w + 2).saturating_sub(cols(&head)));
                let used = cols(&head) + pad.len();
                let help = fit(&c.help, inner_w.saturating_sub(used + 1));
                let tail = " ".repeat(inner_w.saturating_sub(used + cols(&help)));
                list_row(
                    vec![bold(head, WHITE), sp(pad, FG), dim(help), sp(tail, FG)],
                    first + i == sel,
                )
            })
            .collect();
        f.render_widget(Clear, r);
        f.render_widget(
            Paragraph::new(lines)
                .style(Style::new().bg(BG).fg(FG))
                .block(
                    Block::bordered()
                        .border_type(BorderType::Rounded)
                        .border_style(Style::new().fg(RULE))
                        .title_bottom(
                            Line::from(dim(" ↑↓ select · Enter run · Tab complete · Esc "))
                                .right_aligned(),
                        ),
                ),
            r,
        );
        for i in 0..menu.len() as u16 {
            let row = r.y + 1 + i;
            if row + 1 < r.bottom() {
                self.hits.push((
                    Rect::new(r.x + 1, row, r.width.saturating_sub(2), 1),
                    Hit::Command(first + i as usize),
                ));
            }
        }
    }
}

fn owner_color(o: &str) -> Color {
    agent_color(o)
}
