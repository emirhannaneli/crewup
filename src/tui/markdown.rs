//! A small Markdown renderer for chat messages: headings, lists, task lists, quotes, rules,
//! fenced code, tables, and inline bold, italic, code and links. Output rows are wrapped to a
//! width and carry their own styles; spans with a background (code) keep it inside bubbles.
use super::*;

const CODE_FG: Color = Color::Rgb(209, 154, 102);
const CODE_BG: Color = Color::Rgb(20, 23, 29);
const LINK_FG: Color = Color::Rgb(97, 175, 239);

type Row = Vec<Span<'static>>;
/// Styled text before wrapping.
type Segs = Vec<(String, Style)>;

/// Render `text` into rows at most `w` columns wide; `base` styles plain text.
pub(super) fn render(text: &str, w: usize, base: Style) -> Vec<Row> {
    let w = w.max(8);
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<Row> = vec![];
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            let fence = &t[..3];
            let mut code = vec![];
            i += 1;
            while i < lines.len() && !lines[i].trim_start().starts_with(fence) {
                code.push(lines[i]);
                i += 1;
            }
            i += 1; // closing fence
            out.extend(code_block(&code, w));
            continue;
        }
        if is_table_row(t) {
            let start = i;
            while i < lines.len() && is_table_row(lines[i].trim_start()) {
                i += 1;
            }
            out.extend(table(&lines[start..i], w, base));
            continue;
        }
        i += 1;
        out.extend(block_line(line, w, base));
    }
    if out.is_empty() {
        out.push(vec![]);
    }
    out
}

/// One line outside code and tables.
fn block_line(line: &str, w: usize, base: Style) -> Vec<Row> {
    let indent = line.len() - line.trim_start().len();
    let t = line.trim_start();
    if t.is_empty() {
        return vec![vec![]];
    }
    // Horizontal rule.
    let rule_chars: String = t.chars().filter(|c| !c.is_whitespace()).collect();
    if rule_chars.len() >= 3
        && let Some(c) = rule_chars.chars().next()
        && matches!(c, '-' | '*' | '_')
        && rule_chars.chars().all(|x| x == c)
    {
        return vec![vec![Span::styled(
            "─".repeat(w.min(30)),
            Style::new().fg(RULE),
        )]];
    }
    // Heading.
    let hashes = t.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
        let mut st = base.fg(WHITE).add_modifier(Modifier::BOLD);
        if hashes == 1 {
            st = st.add_modifier(Modifier::UNDERLINED);
        }
        return wrap_segs(&inline(t[hashes..].trim(), st), w);
    }
    // Quote.
    if let Some(rest) = t.strip_prefix('>') {
        let bar = Span::styled("│ ", Style::new().fg(DIM));
        let st = base.fg(DIM).add_modifier(Modifier::ITALIC);
        return prefixed(
            wrap_segs(&inline(rest.trim_start(), st), w.saturating_sub(2)),
            bar.clone(),
            bar,
        );
    }
    // List item: bullet, task box or number, with a hanging indent.
    let pad = " ".repeat(indent.min(w / 2));
    let marker = if let Some(rest) = t
        .strip_prefix("- ")
        .or_else(|| t.strip_prefix("* "))
        .or_else(|| t.strip_prefix("+ "))
    {
        if let Some(r) = rest.strip_prefix("[ ] ") {
            Some(("☐ ".to_string(), r))
        } else if let Some(r) = rest
            .strip_prefix("[x] ")
            .or_else(|| rest.strip_prefix("[X] "))
        {
            Some(("☑ ".to_string(), r))
        } else {
            Some(("• ".to_string(), rest))
        }
    } else {
        let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
        let after = &t[digits..];
        if digits > 0 && digits < 4 && (after.starts_with(". ") || after.starts_with(") ")) {
            Some((format!("{} ", &t[..digits + 1]), &after[2..]))
        } else {
            None
        }
    };
    if let Some((m, rest)) = marker {
        let first = format!("{pad}{m}");
        let hang = " ".repeat(first.chars().count());
        let rows = wrap_segs(&inline(rest, base), w.saturating_sub(hang.len()).max(4));
        return prefixed(rows, Span::styled(first, base.fg(DIM)), Span::raw(hang));
    }
    let rows = wrap_segs(&inline(t, base), w.saturating_sub(pad.len()).max(4));
    if pad.is_empty() {
        rows
    } else {
        prefixed(rows, Span::raw(pad.clone()), Span::raw(pad))
    }
}

fn prefixed(rows: Vec<Row>, first: Span<'static>, rest: Span<'static>) -> Vec<Row> {
    rows.into_iter()
        .enumerate()
        .map(|(i, r)| {
            let mut v = vec![if i == 0 { first.clone() } else { rest.clone() }];
            v.extend(r);
            v
        })
        .collect()
}

fn code_block(code: &[&str], w: usize) -> Vec<Row> {
    let st = Style::new().fg(CODE_FG).bg(CODE_BG);
    let mut rows: Vec<String> = vec![];
    for l in code {
        let l = l.replace('\t', "    ");
        let chars: Vec<char> = l.chars().collect();
        if chars.is_empty() {
            rows.push(String::new());
        }
        // Hard wrap with one column of padding on each side.
        for c in chars.chunks(w.saturating_sub(2).max(1)) {
            rows.push(c.iter().collect());
        }
    }
    let inner = rows.iter().map(|r| r.chars().count()).max().unwrap_or(0);
    rows.into_iter()
        .map(|r| {
            let n = r.chars().count();
            vec![Span::styled(format!(" {r}{} ", " ".repeat(inner - n)), st)]
        })
        .collect()
}

fn is_table_row(t: &str) -> bool {
    t.starts_with('|') && t.trim_end().len() > 1
}
fn cells(row: &str) -> Vec<String> {
    let r = row.trim();
    let r = r.strip_prefix('|').unwrap_or(r);
    let r = r.strip_suffix('|').unwrap_or(r);
    r.split('|').map(|c| c.trim().to_string()).collect()
}
fn is_separator(cs: &[String]) -> bool {
    cs.iter()
        .all(|c| !c.is_empty() && c.chars().all(|x| matches!(x, '-' | ':' | ' ')))
}

/// A table with aligned columns; too wide for `w`, each row becomes a wrapped line instead.
fn table(lines: &[&str], w: usize, base: Style) -> Vec<Row> {
    let rows: Vec<Vec<String>> = lines.iter().map(|l| cells(l)).collect();
    let header = rows.len() > 1 && is_separator(&rows[1]);
    let body: Vec<(usize, Vec<Segs>)> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| !is_separator(r))
        .map(|(i, r)| {
            let st = if header && i == 0 {
                base.fg(WHITE).add_modifier(Modifier::BOLD)
            } else {
                base
            };
            (i, r.iter().map(|c| inline(c, st)).collect())
        })
        .collect();
    let ncols = body.iter().map(|(_, r)| r.len()).max().unwrap_or(0);
    let seg_w = |s: &[(String, Style)]| s.iter().map(|(t, _)| t.chars().count()).sum::<usize>();
    let mut widths = vec![0; ncols];
    for (_, r) in &body {
        for (j, c) in r.iter().enumerate() {
            widths[j] = widths[j].max(seg_w(c));
        }
    }
    let total = widths.iter().sum::<usize>() + 3 * ncols.saturating_sub(1);
    let sep = || Span::styled(" │ ", Style::new().fg(RULE));
    let mut out = vec![];
    if total > w {
        for (_, r) in &body {
            let mut segs = vec![];
            for (j, c) in r.iter().enumerate() {
                if j > 0 {
                    segs.push((" │ ".to_string(), Style::new().fg(RULE)));
                }
                segs.extend(c.iter().cloned());
            }
            out.extend(wrap_segs(&segs, w));
        }
        return out;
    }
    for (i, r) in &body {
        let mut row: Row = vec![];
        for (j, wj) in widths.iter().enumerate() {
            if j > 0 {
                row.push(sep());
            }
            let c = r.get(j).cloned().unwrap_or_default();
            let n = seg_w(&c);
            row.extend(c.into_iter().map(|(t, s)| Span::styled(t, s)));
            row.push(Span::raw(" ".repeat(wj - n)));
        }
        out.push(row);
        if header && *i == 0 {
            let line = widths
                .iter()
                .map(|x| "─".repeat(*x))
                .collect::<Vec<_>>()
                .join("─┼─");
            out.push(vec![Span::styled(line, Style::new().fg(RULE))]);
        }
    }
    out
}

/// Inline Markdown: `code`, **bold**, *italic* / _italic_, ~~strike~~, [text](url), \escapes.
fn inline(s: &str, base: Style) -> Vec<(String, Style)> {
    let c: Vec<char> = s.chars().collect();
    let mut out: Vec<(String, Style)> = vec![];
    let (mut bold, mut italic, mut strike) = (false, false, false);
    let style = |b: bool, it: bool, st: bool| {
        let mut x = base;
        if b {
            x = x.add_modifier(Modifier::BOLD);
        }
        if it {
            x = x.add_modifier(Modifier::ITALIC);
        }
        if st {
            x = x.add_modifier(Modifier::CROSSED_OUT);
        }
        x
    };
    let push = |out: &mut Vec<(String, Style)>, t: &str, st: Style| {
        if let Some(last) = out.last_mut()
            && last.1 == st
        {
            last.0.push_str(t);
            return;
        }
        out.push((t.to_string(), st));
    };
    let alnum = |i: usize| c.get(i).is_some_and(|x| x.is_alphanumeric());
    let space = |i: Option<usize>| i.and_then(|i| c.get(i)).is_none_or(|x| x.is_whitespace());
    let find = |from: usize, pat: &[char]| (from..c.len()).find(|&k| c[k..].starts_with(pat));
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        let cur = style(bold, italic, strike);
        match ch {
            '\\' if i + 1 < c.len() && c[i + 1].is_ascii_punctuation() => {
                push(&mut out, &c[i + 1].to_string(), cur);
                i += 2;
            }
            '`' => {
                let ticks = c[i..].iter().take_while(|x| **x == '`').count();
                let pat = vec!['`'; ticks];
                match find(i + ticks, &pat) {
                    Some(end) => {
                        let code: String = c[i + ticks..end].iter().collect();
                        let code = code.trim().to_string();
                        out.push((code, Style::new().fg(CODE_FG).bg(CODE_BG)));
                        i = end + ticks;
                    }
                    None => {
                        push(&mut out, &pat.iter().collect::<String>(), cur);
                        i += ticks;
                    }
                }
            }
            '*' | '_' if c.get(i + 1) == Some(&ch) => {
                let opening = !bold;
                let ok = if opening {
                    !space(Some(i + 2)) && find(i + 2, &[ch, ch]).is_some()
                } else {
                    !space(i.checked_sub(1))
                };
                if ok && !(ch == '_' && (alnum(i.wrapping_sub(1)) && opening)) {
                    bold = !bold;
                } else {
                    push(&mut out, &format!("{ch}{ch}"), cur);
                }
                i += 2;
            }
            '*' | '_' => {
                let opening = !italic;
                // `_` inside a word (snake_case) is text, as is a `*` between spaces.
                let ok = if opening {
                    !space(Some(i + 1))
                        && !(ch == '_' && i > 0 && alnum(i - 1))
                        && (i + 1..c.len()).any(|k| c[k] == ch && !space(k.checked_sub(1)))
                } else {
                    !space(i.checked_sub(1)) && !(ch == '_' && alnum(i + 1))
                };
                if ok {
                    italic = !italic;
                } else {
                    push(&mut out, &ch.to_string(), cur);
                }
                i += 1;
            }
            '~' if c.get(i + 1) == Some(&'~') => {
                if strike || find(i + 2, &['~', '~']).is_some() {
                    strike = !strike;
                } else {
                    push(&mut out, "~~", cur);
                }
                i += 2;
            }
            '[' => {
                let close = find(i + 1, &[']', '(']);
                let end = close.and_then(|k| find(k + 2, &[')']));
                match (close, end) {
                    (Some(k), Some(e)) => {
                        let text: String = c[i + 1..k].iter().collect();
                        let url: String = c[k + 2..e].iter().collect();
                        let lst = cur.fg(LINK_FG).add_modifier(Modifier::UNDERLINED);
                        for (t, s) in inline(&text, lst) {
                            push(&mut out, &t, s);
                        }
                        if !url.is_empty() && url != text {
                            push(&mut out, &format!(" ({url})"), base.fg(DIM));
                        }
                        i = e + 1;
                    }
                    _ => {
                        push(&mut out, "[", cur);
                        i += 1;
                    }
                }
            }
            _ => {
                push(&mut out, &ch.to_string(), cur);
                i += 1;
            }
        }
    }
    out
}

/// Greedy word wrap over styled segments; words longer than `w` are cut.
fn wrap_segs(segs: &[(String, Style)], w: usize) -> Vec<Row> {
    let w = w.max(1);
    // Words as styled pieces, each with the style of the space before it.
    let mut words: Vec<(Style, Vec<(String, Style)>)> = vec![];
    let mut cur: Vec<(String, Style)> = vec![];
    let mut gap = Style::new();
    for (t, st) in segs {
        for ch in t.chars() {
            if ch == ' ' {
                if !cur.is_empty() {
                    words.push((gap, std::mem::take(&mut cur)));
                }
                gap = *st;
            } else {
                match cur.last_mut() {
                    Some((s, x)) if x == st => s.push(ch),
                    _ => cur.push((ch.to_string(), *st)),
                }
            }
        }
    }
    if !cur.is_empty() {
        words.push((gap, cur));
    }
    let mut rows: Vec<Row> = vec![vec![]];
    let mut used = 0;
    for (gap, pieces) in words {
        let ww: usize = pieces.iter().map(|(t, _)| t.chars().count()).sum();
        if used > 0 && used + 1 + ww > w {
            rows.push(vec![]);
            used = 0;
        }
        if used > 0 {
            rows.last_mut().unwrap().push(Span::styled(" ", gap));
            used += 1;
        }
        for (t, st) in pieces {
            let mut chars: Vec<char> = t.chars().collect();
            while !chars.is_empty() {
                if used == w {
                    rows.push(vec![]);
                    used = 0;
                }
                let take = (w - used).min(chars.len());
                let chunk: String = chars.drain(..take).collect();
                used += take;
                rows.last_mut().unwrap().push(Span::styled(chunk, st));
            }
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| r.iter().map(|s| s.content.to_string()).collect::<String>())
            .collect()
    }
    fn styled<'a>(rows: &'a [Row], text: &str) -> &'a Span<'static> {
        rows.iter()
            .flatten()
            .find(|s| s.content.contains(text))
            .unwrap_or_else(|| panic!("missing span {text}: {:?}", plain(rows)))
    }

    #[test]
    fn inline_markup_is_styled_and_hidden() {
        let rows = render(
            "Use **bold**, *it*, `cargo test` and [docs](https://x.dev) in snake_case_name",
            200,
            Style::new(),
        );
        assert_eq!(
            plain(&rows),
            vec!["Use bold, it, cargo test and docs (https://x.dev) in snake_case_name"]
        );
        assert!(
            styled(&rows, "bold")
                .style
                .add_modifier
                .contains(Modifier::BOLD)
        );
        assert!(
            styled(&rows, "it")
                .style
                .add_modifier
                .contains(Modifier::ITALIC)
        );
        // The space inside the code span keeps the code background too.
        let code: Vec<_> = rows[0]
            .iter()
            .filter(|s| s.style.bg == Some(CODE_BG))
            .map(|s| s.content.to_string())
            .collect();
        assert_eq!(code.concat(), "cargo test");
        assert!(
            styled(&rows, "docs")
                .style
                .add_modifier
                .contains(Modifier::UNDERLINED)
        );
    }

    #[test]
    fn blocks_render_without_markers() {
        let md = "## Plan\n- first item that is long enough to wrap around\n  - nested\n1. one\n- [x] done\n> quoted\n---\n```rust\nfn main() {}\n```";
        let p = plain(&render(md, 24, Style::new()));
        assert_eq!(p[0], "Plan");
        assert!(p[1].starts_with("• first"), "{p:?}");
        assert!(p[2].starts_with("  "), "hanging indent: {p:?}");
        assert!(p.iter().any(|l| l.starts_with("  • nested")), "{p:?}");
        assert!(p.contains(&"1. one".to_string()), "{p:?}");
        assert!(p.contains(&"☑ done".to_string()), "{p:?}");
        assert!(p.contains(&"│ quoted".to_string()), "{p:?}");
        assert!(p.iter().any(|l| l.starts_with("───")), "{p:?}");
        assert!(p.contains(&" fn main() {} ".to_string()), "{p:?}");
        assert!(
            !p.iter().any(|l| l.contains("```") || l.contains("##")),
            "{p:?}"
        );
        assert!(p.iter().all(|l| l.chars().count() <= 24), "{p:?}");
    }

    #[test]
    fn tables_align_columns() {
        let md = "| Name | Status |\n|---|---|\n| store | done |\n| tui | in progress |";
        let p = plain(&render(md, 80, Style::new()));
        assert_eq!(p[0], "Name  │ Status     ");
        assert!(p[1].starts_with("──────┼─"), "{p:?}");
        assert_eq!(p[3], "tui   │ in progress");
    }

    #[test]
    fn plain_text_is_left_alone() {
        let p = plain(&render("2 * 3 = 6 and a_b_c\n\nnext", 80, Style::new()));
        assert_eq!(p, vec!["2 * 3 = 6 and a_b_c", "", "next"]);
    }
}
