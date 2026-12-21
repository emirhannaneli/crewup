//! Text selection inside the TUI, as in Claude Code: drag to select, release to copy.
//! The terminal's own selection is off while the mouse is captured, so the app highlights the
//! cells itself and copies them through the terminal's clipboard escape (OSC 52).
use ratatui::{buffer::Buffer, style::Modifier};

/// Highlights the cells between two screen positions (reading order) and returns their text.
pub(super) fn paint(buf: &mut Buffer, a: (u16, u16), b: (u16, u16)) -> String {
    let ((x0, y0), (x1, y1)) = if (a.1, a.0) <= (b.1, b.0) {
        (a, b)
    } else {
        (b, a)
    };
    let (w, h) = (buf.area.width, buf.area.height);
    let mut rows = vec![];
    for y in y0..=y1.min(h.saturating_sub(1)) {
        let from = if y == y0 { x0 } else { 0 };
        let to = if y == y1 {
            x1.min(w.saturating_sub(1))
        } else {
            w.saturating_sub(1)
        };
        let mut row = String::new();
        for x in from..=to {
            if let Some(c) = buf.cell_mut((x, y)) {
                row.push_str(c.symbol());
                c.modifier.insert(Modifier::REVERSED);
            }
        }
        rows.push(row.trim_end().to_string());
    }
    rows.join("\n")
}

/// The escape sequence that puts `text` on the system clipboard.
pub(super) fn osc52(text: &str) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::from("\x1b]52;c;");
    for c in text.as_bytes().chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() {
                T[(n >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out.push('\x07');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_text_in_reading_order_even_when_dragged_backwards() {
        let mut b = Buffer::with_lines(["hello world", "second line"]);
        assert_eq!(paint(&mut b, (6, 0), (2, 1)), "world\nsec");
        let mut b = Buffer::with_lines(["hello world", "second line"]);
        assert_eq!(paint(&mut b, (4, 1), (0, 0)), "hello world\nsecon");
        assert!(
            b.cell_mut((0, 0))
                .unwrap()
                .modifier
                .contains(Modifier::REVERSED)
        );
    }

    #[test]
    fn osc52_is_base64() {
        assert_eq!(osc52("hi"), "\x1b]52;c;aGk=\x07");
        assert_eq!(osc52("abc"), "\x1b]52;c;YWJj\x07");
        assert_eq!(osc52("a"), "\x1b]52;c;YQ==\x07");
    }
}
