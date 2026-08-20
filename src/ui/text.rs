//! Layout: top tab strip, full-width body (list or detail), footer.

use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub(super) fn capitalize_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(first) => first.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

pub(super) fn truncate_chars(s: &str, max: usize) -> String {
    if max == 0 {
        return "…".into();
    }
    let n = s.chars().count();
    if n <= max {
        return s.to_string();
    }
    let take = max.saturating_sub(1);
    format!("{}…", s.chars().take(take).collect::<String>())
}

/// Truncate to at most `max_width` **terminal columns** (Unicode display width), then `…`.
/// Use for boxed lines so content never spills past the right `│`.
pub(super) fn truncate_to_display_width(s: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if s.width() <= max_width {
        return s.to_string();
    }
    if max_width == 1 {
        return "…".into();
    }
    let ellipsis_w = "…".width().max(1);
    let budget = max_width.saturating_sub(ellipsis_w);
    let mut out = String::new();
    let mut w = 0usize;
    for ch in s.chars() {
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        if w + cw > budget {
            break;
        }
        w += cw;
        out.push(ch);
    }
    out.push('…');
    out
}

/// Parses `key=value` pairs from the volume list CSV (`"k1=v1, k2=v2"`).
pub(super) fn parse_volume_label_pairs(s: &str) -> Option<Vec<(String, String)>> {
    if s.trim().is_empty() || s.trim() == "—" {
        return None;
    }
    let mut pairs = Vec::new();
    for part in s.split(", ") {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (k, v) = part.split_once('=').map_or_else(
            || (part.to_string(), String::new()),
            |(k, v)| (k.to_string(), v.to_string()),
        );
        pairs.push((k, v));
    }
    if pairs.is_empty() { None } else { Some(pairs) }
}

pub(super) fn pad_key_column(k: &str, width: usize) -> String {
    let n = k.chars().count();
    if n >= width {
        k.to_string()
    } else {
        format!("{}{}", k, " ".repeat(width - n))
    }
}

pub(super) fn dashboard_kv_line(label: &str, value: &str) -> Line<'static> {
    let label_s = format!("{label}: ");
    let value_s = value.to_string();
    Line::from(vec![
        Span::styled(label_s, Style::default().fg(Color::Yellow)),
        Span::styled(value_s, Style::default().fg(Color::White)),
    ])
}

pub(super) fn dashboard_kv_line_max(label: &str, value: &str, max_width: usize) -> Line<'static> {
    let prefix = format!("{label}: ");
    let vw = max_width.saturating_sub(prefix.chars().count()).max(1);
    let v = truncate_chars(value, vw);
    Line::from(vec![
        Span::styled(prefix, Style::default().fg(Color::Yellow)),
        Span::styled(v, Style::default().fg(Color::White)),
    ])
}

pub(super) fn section_title(title: &str) -> Line<'static> {
    Line::from(vec![Span::styled(
        title.to_string(),
        Style::default()
            .fg(Color::Rgb(200, 220, 240))
            .add_modifier(Modifier::BOLD),
    )])
}
