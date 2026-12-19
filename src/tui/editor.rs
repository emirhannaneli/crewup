//! Cursor movement and editing for the composer, on byte offsets into a `String`.
//! Keys follow Claude Code and readline: arrows, Home/End, Ctrl+A/E, word jumps, Ctrl+W/U/K.
use crossterm::event::{KeyCode, KeyModifiers};

/// Largest char boundary at or below `i`.
fn floor(s: &str, i: usize) -> usize {
    let mut i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}
fn prev(s: &str, i: usize) -> usize {
    s[..i].char_indices().next_back().map_or(0, |(j, _)| j)
}
fn next(s: &str, i: usize) -> usize {
    s[i..].chars().next().map_or(i, |c| i + c.len_utf8())
}
pub(super) fn line_start(s: &str, i: usize) -> usize {
    s[..i].rfind('\n').map_or(0, |j| j + 1)
}
fn line_end(s: &str, i: usize) -> usize {
    s[i..].find('\n').map_or(s.len(), |j| i + j)
}
/// Start of the word left of `i`: skip whitespace, then the word.
fn word_left(s: &str, i: usize) -> usize {
    let mut j = i;
    while j > 0 && s[..j].chars().next_back().is_some_and(char::is_whitespace) {
        j = prev(s, j);
    }
    while j > 0
        && s[..j]
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_whitespace())
    {
        j = prev(s, j);
    }
    j
}
/// End of the word right of `i`: skip whitespace, then the word.
fn word_right(s: &str, i: usize) -> usize {
    let mut j = i;
    while s[j..].chars().next().is_some_and(char::is_whitespace) {
        j = next(s, j);
    }
    while s[j..].chars().next().is_some_and(|c| !c.is_whitespace()) {
        j = next(s, j);
    }
    j
}
/// The same column (in chars) on the line above or below, clamped to that line's end.
/// None on the first line going up or the last line going down.
fn vertical(s: &str, i: usize, up: bool) -> Option<usize> {
    let start = line_start(s, i);
    let col = s[start..i].chars().count();
    let target = if up {
        if start == 0 {
            return None;
        }
        line_start(s, start - 1)
    } else {
        let end = line_end(s, i);
        if end == s.len() {
            return None;
        }
        end + 1
    };
    let end = line_end(s, target);
    Some(
        s[target..end]
            .char_indices()
            .nth(col)
            .map_or(end, |(j, _)| target + j),
    )
}

/// Apply an editing key to `text` with the cursor at byte `cur`. Returns the new cursor, or
/// None when the key is not an editing key (Up/Down on the first/last line included, so the
/// caller can scroll or move a selection instead).
pub(super) fn apply(
    text: &mut String,
    cur: usize,
    code: KeyCode,
    m: KeyModifiers,
) -> Option<usize> {
    let ctrl = m.contains(KeyModifiers::CONTROL);
    let alt = m.contains(KeyModifiers::ALT);
    let cur = floor(text, cur);
    let s = text.as_str();
    let cut = |text: &mut String, a: usize, b: usize| {
        text.replace_range(a..b, "");
        Some(a)
    };
    match code {
        KeyCode::Char(c) if ctrl => match c {
            'a' => Some(line_start(s, cur)),
            'e' => Some(line_end(s, cur)),
            'b' => Some(prev(s, cur)),
            'f' => Some(next(s, cur)),
            'w' | 'h' => cut(
                text,
                if c == 'w' {
                    word_left(s, cur)
                } else {
                    prev(s, cur)
                },
                cur,
            ),
            'u' => cut(text, line_start(s, cur), cur),
            'k' => {
                // At a line end Ctrl+K joins the next line, as in readline.
                let end = line_end(s, cur);
                cut(text, cur, if end == cur { next(s, cur) } else { end })
            }
            'd' => {
                let n = next(s, cur);
                cut(text, cur, n)
            }
            'j' => {
                text.insert(cur, '\n');
                Some(cur + 1)
            }
            _ => None,
        },
        KeyCode::Char(c) if alt => match c {
            'b' => Some(word_left(s, cur)),
            'f' => Some(word_right(s, cur)),
            'd' => {
                let n = word_right(s, cur);
                cut(text, cur, n)
            }
            _ => None,
        },
        KeyCode::Char(c) => {
            text.insert(cur, c);
            Some(cur + c.len_utf8())
        }
        KeyCode::Enter if m.intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) => {
            text.insert(cur, '\n');
            Some(cur + 1)
        }
        KeyCode::Backspace if ctrl || alt => cut(text, word_left(s, cur), cur),
        KeyCode::Backspace => cut(text, prev(s, cur), cur),
        KeyCode::Delete if ctrl || alt => cut(text, cur, word_right(s, cur)),
        KeyCode::Delete => cut(text, cur, next(s, cur)),
        KeyCode::Left if ctrl || alt => Some(word_left(s, cur)),
        KeyCode::Right if ctrl || alt => Some(word_right(s, cur)),
        KeyCode::Left => Some(prev(s, cur)),
        KeyCode::Right => Some(next(s, cur)),
        KeyCode::Home if ctrl => Some(0),
        KeyCode::End if ctrl => Some(s.len()),
        KeyCode::Home => Some(line_start(s, cur)),
        KeyCode::End => Some(line_end(s, cur)),
        KeyCode::Up => vertical(s, cur, true),
        KeyCode::Down => vertical(s, cur, false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const N: KeyModifiers = KeyModifiers::NONE;
    const C: KeyModifiers = KeyModifiers::CONTROL;
    const A: KeyModifiers = KeyModifiers::ALT;

    fn run(text: &str, cur: usize, keys: &[(KeyCode, KeyModifiers)]) -> (String, usize) {
        let mut t = text.to_string();
        let mut c = cur;
        for &(k, m) in keys {
            c = apply(&mut t, c, k, m).expect("editing key");
        }
        (t, c)
    }

    #[test]
    fn moves_by_char_word_and_line() {
        let s = "hello big world";
        assert_eq!(run(s, 15, &[(KeyCode::Left, N)]).1, 14);
        assert_eq!(run(s, 15, &[(KeyCode::Left, C)]).1, 10);
        assert_eq!(run(s, 15, &[(KeyCode::Left, A), (KeyCode::Left, A)]).1, 6);
        assert_eq!(run(s, 0, &[(KeyCode::Right, C)]).1, 5);
        assert_eq!(run(s, 7, &[(KeyCode::Home, N)]).1, 0);
        assert_eq!(run(s, 7, &[(KeyCode::Char('e'), C)]).1, 15);
        assert_eq!(run(s, 0, &[(KeyCode::Left, N)]).1, 0, "stops at the start");
        assert_eq!(run(s, 15, &[(KeyCode::Right, N)]).1, 15, "stops at the end");
    }

    #[test]
    fn inserts_and_deletes_at_the_cursor() {
        assert_eq!(
            run("held", 3, &[(KeyCode::Char('l'), N)]),
            ("helld".into(), 4)
        );
        assert_eq!(
            run("hello", 2, &[(KeyCode::Backspace, N)]),
            ("hllo".into(), 1)
        );
        assert_eq!(run("hello", 2, &[(KeyCode::Delete, N)]), ("helo".into(), 2));
        assert_eq!(
            run("one two", 7, &[(KeyCode::Char('w'), C)]),
            ("one ".into(), 4)
        );
        assert_eq!(
            run("one two", 3, &[(KeyCode::Char('u'), C)]),
            (" two".into(), 0)
        );
        assert_eq!(
            run("one two", 3, &[(KeyCode::Char('k'), C)]),
            ("one".into(), 3)
        );
        assert_eq!(run("ab", 1, &[(KeyCode::Enter, A)]), ("a\nb".into(), 2));
    }

    #[test]
    fn handles_multibyte_text() {
        let s = "çiğ öğe";
        let end = s.len();
        let (t, c) = run(s, end, &[(KeyCode::Left, N), (KeyCode::Backspace, N)]);
        assert_eq!(t, "çiğ öe");
        assert_eq!(&t[c..], "e");
        assert_eq!(
            run(s, end, &[(KeyCode::Home, N), (KeyCode::Right, N)]).1,
            'ç'.len_utf8()
        );
    }

    #[test]
    fn up_and_down_keep_the_column_and_stop_at_the_edges() {
        let s = "abcdef\nxy\nlmnop";
        // From column 4 of the last line, up lands at the end of the short middle line.
        assert_eq!(apply(&mut s.into(), 14, KeyCode::Up, N), Some(9));
        assert_eq!(apply(&mut s.into(), 9, KeyCode::Up, N), Some(2));
        assert_eq!(apply(&mut s.into(), 2, KeyCode::Down, N), Some(9));
        assert_eq!(apply(&mut s.into(), 3, KeyCode::Up, N), None);
        assert_eq!(apply(&mut s.into(), 12, KeyCode::Down, N), None);
    }

    #[test]
    fn other_keys_are_not_edits() {
        assert_eq!(apply(&mut "x".into(), 1, KeyCode::Tab, N), None);
        assert_eq!(apply(&mut "x".into(), 1, KeyCode::Char('r'), C), None);
    }
}
