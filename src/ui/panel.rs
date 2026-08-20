//! Layout: top tab strip, full-width body (list or detail), footer.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style},
    text::{Line, Span},
    widgets::{
        Block, Borders, Clear, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState, Table,
        TableState, Wrap,
    },
};

use super::text::*;

pub(super) fn bordered_panel_from_inner_lines(
    title: &str,
    inner: Vec<Line<'static>>,
    full_width: usize,
) -> Vec<Line<'static>> {
    let box_fg = Color::Rgb(120, 140, 170);
    let inner_w = full_width.saturating_sub(2);
    let content_w = inner_w.saturating_sub(2);

    let title_part = format!(" {title} ");
    let fill_count = inner_w.saturating_sub(title_part.chars().count());
    let top = format!("┌{}{}┐", title_part, "─".repeat(fill_count));

    let mut out = vec![Line::from(Span::styled(top, Style::default().fg(box_fg)))];

    for mut line in inner {
        if line.width() > content_w {
            let plain: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
            let style = line.spans.first().map(|s| s.style).unwrap_or_default();
            line = Line::from(vec![Span::styled(
                truncate_to_display_width(&plain, content_w),
                style,
            )]);
        }
        let w = line.width();
        let pad = content_w.saturating_sub(w);
        let mut spans = vec![Span::styled("│ ", box_fg)];
        spans.extend(line);
        if pad > 0 {
            spans.push(Span::raw(" ".repeat(pad)));
        }
        spans.push(Span::styled(" │", box_fg));
        out.push(Line::from(spans));
    }

    let bottom = format!("└{}┘", "─".repeat(inner_w));
    out.push(Line::from(Span::styled(
        bottom,
        Style::default().fg(box_fg),
    )));
    out
}

/// Renders the table in `area` and paints a vertical scrollbar on the block’s right border
/// (last column), using [`TableState::offset`] after the table updates it.
pub(super) fn render_table_with_scrollbar(
    frame: &mut Frame<'_>,
    area: Rect,
    table: Table<'_>,
    table_state: &mut TableState,
    row_count: usize,
    viewport_rows_out: &mut usize,
    bordered: bool,
) {
    frame.render_stateful_widget(table, area, table_state);

    if row_count == 0 {
        return;
    }

    let viewport_lines = usize::from(area.height.saturating_sub(1));
    *viewport_rows_out = viewport_lines.max(1);

    // ScrollbarState: `content_length` is scroll-position count (`max_offset + 1`), same as
    // [`render_dashboard`]. `TableState::offset` is the first visible data row index.
    let max_offset = row_count.saturating_sub(viewport_lines);
    let content_len = if max_offset == 0 { 1 } else { max_offset + 1 };
    let position = table_state.offset().min(content_len.saturating_sub(1));

    let mut scrollbar_state = ScrollbarState::new(content_len)
        .position(position)
        .viewport_content_length(viewport_lines.max(1));

    let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight);

    let scrollbar_area = if bordered {
        Rect {
            x: area.x,
            y: area.y.saturating_add(2),
            width: area.width,
            height: area.height.saturating_sub(3),
        }
    } else {
        Rect {
            x: area.x,
            y: area.y.saturating_add(1),
            width: area.width,
            height: area.height.saturating_sub(1),
        }
    };

    frame.render_stateful_widget(scrollbar, scrollbar_area, &mut scrollbar_state);
}

pub(super) fn render_footer_lines(frame: &mut Frame<'_>, area: Rect, lines: Vec<Line<'static>>) {
    let p = Paragraph::new(lines).style(Style::default().bg(Color::Rgb(22, 22, 28)));
    frame.render_widget(p, area);
}

/// Modal error overlay ([`Clear`] + bordered block), same pattern as the
/// [Ratatui popup example](https://ratatui.rs/examples/apps/popup/).
pub(super) fn render_error_popup(frame: &mut Frame<'_>, area: Rect, msg: &str) {
    let vertical = Layout::vertical([
        Constraint::Percentage(18),
        Constraint::Length(16),
        Constraint::Percentage(18),
    ])
    .split(area);
    let horizontal = Layout::horizontal([
        Constraint::Percentage(6),
        Constraint::Percentage(88),
        Constraint::Percentage(6),
    ])
    .split(vertical[1]);
    let popup_area = horizontal[1];

    frame.render_widget(Clear, popup_area);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Red))
        .title(Span::styled(" Error ", Style::default().fg(Color::Red)));

    let text =
        format!("{msg}\n\nEnter or Space: dismiss · On the main list, q or Esc exits the app");
    let p = Paragraph::new(text).wrap(Wrap { trim: true }).block(block);

    frame.render_widget(p, popup_area);
}

/// Centred yellow-bordered modal used by every destructive-action confirmation, so they are
/// visually identical wherever one appears.
pub(super) fn render_confirm_popup(frame: &mut Frame<'_>, area: Rect, title: &str, body: &str) {
    let vertical = Layout::vertical([
        Constraint::Percentage(18),
        Constraint::Length(16),
        Constraint::Percentage(18),
    ])
    .split(area);
    let horizontal = Layout::horizontal([
        Constraint::Percentage(6),
        Constraint::Percentage(88),
        Constraint::Percentage(6),
    ])
    .split(vertical[1]);
    let popup_area = horizontal[1];

    frame.render_widget(Clear, popup_area);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow))
        .title(Span::styled(
            title.to_string(),
            Style::default().fg(Color::Yellow),
        ));

    let p = Paragraph::new(body.to_string())
        .wrap(Wrap { trim: true })
        .block(block);

    frame.render_widget(p, popup_area);
}
