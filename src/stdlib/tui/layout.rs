use super::{MAX_COLS, MAX_ROWS, Result, Value, text};

// Keep the frame a set of printable cells. Terminal commands are emitted
// exclusively by screen.rs. Use a conservative width for CJK and emoji.
fn cell(c: char) -> (char, usize) {
    match c {
        '\u{0300}'..='\u{036f}'
        | '\u{200b}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}'
        | '\u{fe00}'..='\u{fe0f}'
        | '\u{feff}' => (' ', 0),
        '\u{1100}'..='\u{115f}'
        | '\u{2e80}'..='\u{a4cf}'
        | '\u{ac00}'..='\u{d7a3}'
        | '\u{f900}'..='\u{faff}'
        | '\u{fe10}'..='\u{fe6f}'
        | '\u{ff01}'..='\u{ff60}'
        | '\u{1f300}'..='\u{1faff}'
        | '\u{20000}'..='\u{3fffd}' => (c, 2),
        _ if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') => (' ', 1),
        _ => (c, 1),
    }
}
fn width(line: &str) -> usize {
    line.chars().map(|c| cell(c).1).sum()
}
pub(super) fn fit(line: &str, cols: usize, pad: char) -> String {
    let mut left = cols;
    let mut s = String::new();
    for c in line.chars() {
        let (c, n) = cell(c);
        if n > left {
            break;
        }
        if n > 0 {
            s.push(c);
            left -= n
        }
    }
    s.extend(std::iter::repeat_n(pad, left));
    s
}

pub(super) fn panel(title: &str, body: &str, w: usize, h: usize, focus: bool) -> String {
    let edge = if focus { '=' } else { '-' };
    let mut rows = vec![format!("+{}+", fit(&format!(" {title} "), w - 2, edge))];
    let mut lines = body.split('\n');
    for _ in 2..h {
        rows.push(format!("|{}|", fit(lines.next().unwrap_or(""), w - 2, ' ')));
    }
    rows.push(format!("+{}+", edge.to_string().repeat(w - 2)));
    rows.join("\n")
}

pub(super) fn beside(a: &str, b: &str, gap: usize) -> Result<String> {
    let lines = |s: &str| s.split('\n').count();
    let h = lines(a).max(lines(b));
    let cols = |s: &str| s.split('\n').map(width).max().unwrap_or(0);
    let (left, right) = (cols(a), cols(b));
    if h > MAX_ROWS || left + right + gap > MAX_COLS {
        return Err("layout exceeds 240x100 cells");
    }
    let mut a = a.split('\n');
    let mut b = b.split('\n');
    Ok((0..h)
        .map(|_| {
            fit(a.next().unwrap_or(""), left + gap, ' ') + &fit(b.next().unwrap_or(""), right, ' ')
        })
        .collect::<Vec<_>>()
        .join("\n"))
}

pub(super) fn menu(items: &[Value], selected: usize, w: usize) -> Result<String> {
    items
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let mark = if i == selected { "> " } else { "  " };
            Ok(format!("{mark}{}", fit(text(v)?, w - 2, ' ')))
        })
        .collect::<Result<Vec<_>>>()
        .map(|rows| rows.join("\n"))
}

pub(super) fn gauge(f: f64, w: usize) -> Result<String> {
    if !(0.0..=1.0).contains(&f) {
        return Err("expected ratio in 0..1");
    }
    let n = w - 7;
    let done = (n as f64 * f).round() as usize;
    Ok(format!(
        "[{}{}] {:3.0}%",
        "#".repeat(done),
        "-".repeat(n - done),
        100.0 * f
    ))
}
