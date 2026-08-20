//! Layout: top tab strip, full-width body (list or detail), footer.

use ratatui::{
    Frame,
    layout::{Constraint, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, Cell, Padding, Paragraph, Row, Scrollbar, ScrollbarOrientation, ScrollbarState,
        Table, Wrap,
    },
};

use crate::app::AppState;
use crate::docker::types::ImageRow;

use super::{panel::*, text::*};

pub(super) fn render_images_table(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let row_count = state.images.len();
    let header_cells = ["IMAGE ID", "TAG", "SIZE", "AGE"].iter().map(|h| {
        Cell::from(*h).style(
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )
    });
    let header = Row::new(header_cells);

    let rows: Vec<Row> = state
        .images
        .iter()
        .map(|im: &ImageRow| {
            Row::new(vec![
                Cell::from(im.id.as_str()),
                Cell::from(im.tag.as_str()),
                Cell::from(im.size.as_str()),
                Cell::from(im.created.as_str()),
            ])
        })
        .collect();

    let table = Table::new(
        rows,
        [
            Constraint::Length(16),
            Constraint::Min(22),
            Constraint::Length(12),
            Constraint::Length(12),
            Constraint::Length(22),
        ],
    )
    .header(header)
    .block(Block::default().padding(Padding {
        top: 0,
        bottom: 0,
        left: 1,
        right: 1,
    }))
    .row_highlight_style(
        Style::default()
            .bg(Color::Rgb(45, 55, 72))
            .add_modifier(Modifier::BOLD),
    );

    render_table_with_scrollbar(
        frame,
        area,
        table,
        &mut state.table_state,
        row_count,
        &mut state.table_viewport_rows,
        false,
    );
}

/// Portainer-style image detail: fixed tags header, one scroll (Image + Dockerfile + Layers text table).
pub(super) fn render_image_detail(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let h = area.height;
    // Header: minimum 2 lines; 1 line margin below when there is room for header + gap + ≥1 scroll line.
    let header_h = 2u16.min(h);
    let remaining_after_header = h.saturating_sub(header_h);
    let margin_h = if remaining_after_header >= 2 { 1 } else { 0 };
    let scroll_h = remaining_after_header.saturating_sub(margin_h);

    let header_area = Rect {
        x: area.x,
        y: area.y,
        width: area.width,
        height: header_h,
    };
    let scroll_area = Rect {
        x: area.x,
        y: area.y + header_h + margin_h,
        width: area.width,
        height: scroll_h,
    };

    render_image_detail_header(frame, header_area, state);

    if scroll_h == 0 {
        return;
    }

    let full_width = (scroll_area.width as usize).saturating_sub(2).max(12);
    let lines = image_detail_panel_lines(state, full_width);
    let total_lines = lines.len().max(1);

    let block = Block::default();
    let inner = block.inner(scroll_area);
    let inner_h = inner.height as usize;

    let max_scroll = total_lines.saturating_sub(inner_h);
    state.image_detail_scroll = state.image_detail_scroll.min(max_scroll);

    let paragraph = Paragraph::new(lines)
        .block(block)
        .scroll((state.image_detail_scroll as u16, 0));

    frame.render_widget(paragraph, scroll_area);

    let content_len = if max_scroll == 0 { 1 } else { max_scroll + 1 };
    let position = state.image_detail_scroll.min(content_len.saturating_sub(1));

    let mut scrollbar_state = ScrollbarState::new(content_len)
        .position(position)
        .viewport_content_length(inner_h.max(1));

    let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight);

    let scrollbar_area = Rect {
        x: scroll_area.x.saturating_add(1),
        y: scroll_area.y,
        width: scroll_area.width,
        height: scroll_area.height,
    };
    frame.render_stateful_widget(scrollbar, scrollbar_area, &mut scrollbar_state);
}

/// Fixed header: repo tags (full list after inspect, or selected row tag while loading).
pub(super) fn render_image_detail_header(frame: &mut Frame<'_>, area: Rect, state: &AppState) {
    let tag_bar_bg = Color::Rgb(22, 28, 36);
    let label_style = Style::default()
        .fg(Color::Rgb(175, 182, 195))
        .add_modifier(Modifier::BOLD);
    let value_style = Style::default().fg(Color::Rgb(250, 252, 255));

    let tags_text = image_detail_tags_display(state);
    let header = Paragraph::new(Line::from(vec![
        Span::styled("Tags: ", label_style),
        Span::styled(tags_text, value_style),
    ]))
    .wrap(Wrap { trim: true })
    .block(
        Block::default()
            .style(Style::default().bg(tag_bar_bg))
            .padding(Padding {
                left: 1,
                right: 1,
                top: 0,
                bottom: 0,
            }),
    );

    frame.render_widget(header, area);
}

pub(super) fn image_detail_tags_display(state: &AppState) -> String {
    if let Some(d) = &state.image_detail {
        return d.tags.clone();
    }
    if let Some(i) = state.table_state.selected()
        && let Some(im) = state.images.get(i)
    {
        return im.tag.clone();
    }
    "—".into()
}

/// All image detail panels in one scroll: Image + Dockerfile + Layers (columnar text, no table scrollbar).
pub(super) fn image_detail_panel_lines(state: &AppState, full_width: usize) -> Vec<Line<'static>> {
    let text_cols = full_width.saturating_sub(4).max(8);
    let mut lines = Vec::new();
    lines.extend(bordered_panel_from_inner_lines(
        "Image details",
        image_details_inner_lines(state, text_cols),
        full_width,
    ));
    lines.push(Line::default());
    lines.extend(bordered_panel_from_inner_lines(
        "Dockerfile details",
        dockerfile_details_inner_lines(state, text_cols),
        full_width,
    ));
    lines.push(Line::default());
    lines.extend(bordered_panel_from_inner_lines(
        "Image layers",
        image_layers_inner_lines(state, text_cols),
        full_width,
    ));
    lines
}

/// Order / Size / Layer as fixed-width text rows (no ratatui Table — scrolls with the page).
pub(super) fn image_layers_inner_lines(state: &AppState, text_cols: usize) -> Vec<Line<'static>> {
    let Some(d) = &state.image_detail else {
        return vec![Line::from(Span::styled(
            "Loading…",
            Style::default().fg(Color::DarkGray),
        ))];
    };

    if d.layers.is_empty() {
        return vec![Line::from(Span::styled(
            "No layer history.",
            Style::default().fg(Color::DarkGray),
        ))];
    }

    const ORDER_W: usize = 6;
    const SIZE_W: usize = 12;
    let layer_w = text_cols.saturating_sub(ORDER_W + 1 + SIZE_W + 1).max(4);

    let header_style = Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::BOLD);
    let header_str = format!("{:<6} {:<12} {}", "Order", "Size", "Layer");
    let mut lines: Vec<Line<'static>> = vec![Line::from(Span::styled(
        truncate_to_display_width(&header_str, text_cols),
        header_style,
    ))];

    for r in &d.layers {
        let size_show = truncate_to_display_width(&r.size, SIZE_W);
        let layer_show = truncate_to_display_width(&r.layer, layer_w);
        let row = format!("{:<6} {:12} {}", r.order, size_show, layer_show);
        lines.push(Line::from(Span::styled(
            truncate_to_display_width(&row, text_cols),
            Style::default().fg(Color::White),
        )));
    }

    lines
}

/// Dockerfile-style lines from image `Config` (CMD, ENTRYPOINT, ENV, …).
pub(super) fn dockerfile_details_inner_lines(
    state: &AppState,
    text_cols: usize,
) -> Vec<Line<'static>> {
    let Some(d) = &state.image_detail else {
        return vec![Line::from(Span::styled(
            "Loading…",
            Style::default().fg(Color::DarkGray),
        ))];
    };

    let mut lines: Vec<Line<'static>> = vec![
        dashboard_kv_line_max("CMD", &d.cmd, text_cols),
        dashboard_kv_line_max("ENTRYPOINT", &d.entrypoint, text_cols),
    ];
    push_env_lines_like_labels(&mut lines, &d.env, text_cols);
    lines.extend([
        dashboard_kv_line_max("WORKDIR", &d.working_dir, text_cols),
        dashboard_kv_line_max("USER", &d.user, text_cols),
        dashboard_kv_line_max("EXPOSE", &d.expose, text_cols),
        dashboard_kv_line_max("VOLUME", &d.volume, text_cols),
        dashboard_kv_line_max("SHELL", &d.shell, text_cols),
        dashboard_kv_line_max("ONBUILD", &d.on_build, text_cols),
    ]);
    lines
}

pub(super) fn push_env_lines_like_labels(
    lines: &mut Vec<Line<'static>>,
    env: &[String],
    text_cols: usize,
) {
    let label_prefix = "ENV: ";
    let indent = label_prefix.chars().count();
    if env.is_empty() {
        lines.push(dashboard_kv_line_max("ENV", "—", text_cols));
        return;
    }
    for (i, e) in env.iter().enumerate() {
        let budget = text_cols.saturating_sub(indent).max(1);
        let row = truncate_chars(e, budget);
        if i == 0 {
            lines.push(Line::from(vec![
                Span::styled(label_prefix.to_string(), Style::default().fg(Color::Yellow)),
                Span::styled(row, Style::default().fg(Color::White)),
            ]));
        } else {
            let pad = " ".repeat(indent);
            lines.push(Line::from(vec![
                Span::styled(pad, Style::default()),
                Span::styled(row, Style::default().fg(Color::White)),
            ]));
        }
    }
}

/// Key/value lines for the Image details panel (matches Volume Details label layout).
pub(super) fn image_details_inner_lines(state: &AppState, text_cols: usize) -> Vec<Line<'static>> {
    let Some(d) = &state.image_detail else {
        return vec![Line::from(Span::styled(
            "Loading…",
            Style::default().fg(Color::DarkGray),
        ))];
    };

    let mut lines: Vec<Line<'static>> = vec![
        dashboard_kv_line_max("ID", &d.id, text_cols),
        dashboard_kv_line_max("Size", &d.size, text_cols),
        dashboard_kv_line_max("Created", &d.created, text_cols),
        dashboard_kv_line_max("Build", &d.build, text_cols),
    ];

    let label_prefix = "Labels: ";
    let indent = label_prefix.chars().count();
    if let Some(pairs) = parse_volume_label_pairs(&d.labels) {
        let key_width = pairs
            .iter()
            .map(|(k, _)| k.chars().count())
            .max()
            .unwrap_or(0);
        for (i, (k, val)) in pairs.iter().enumerate() {
            let value_budget = text_cols.saturating_sub(indent + key_width + 1).max(1);
            let val_show = truncate_chars(val, value_budget);
            let key_col = pad_key_column(k, key_width);
            let row = format!("{key_col} {val_show}");
            if i == 0 {
                lines.push(Line::from(vec![
                    Span::styled(label_prefix.to_string(), Style::default().fg(Color::Yellow)),
                    Span::styled(row, Style::default().fg(Color::White)),
                ]));
            } else {
                let pad = " ".repeat(indent);
                lines.push(Line::from(vec![
                    Span::styled(pad, Style::default()),
                    Span::styled(row, Style::default().fg(Color::White)),
                ]));
            }
        }
    } else {
        lines.push(dashboard_kv_line_max("Labels", "—", text_cols));
    }

    lines
}

pub(super) fn image_detail_footer_line(state: &AppState) -> Line<'static> {
    let delete_enabled = state.image_delete_enabled();
    let d_style = if delete_enabled {
        Style::default().fg(Color::DarkGray)
    } else {
        Style::default()
            .fg(Color::DarkGray)
            .add_modifier(Modifier::DIM)
    };
    Line::from(vec![
        Span::styled(" Esc/q: back · ", Style::default().fg(Color::DarkGray)),
        Span::styled("d: remove image", d_style),
        Span::styled(
            " · r: refresh · ↑↓ j/k · PgUp/Dn · Home/End: scroll",
            Style::default().fg(Color::DarkGray),
        ),
    ])
}

pub(super) fn render_image_delete_confirm_popup(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &AppState,
) {
    // Prefer the real ID from inspect; image_detail_ref is the row's tag when it has one.
    let id_line = state
        .image_detail
        .as_ref()
        .map(|d| d.id.as_str())
        .or(state.image_detail_ref.as_deref())
        .unwrap_or("—");
    let tags = state
        .image_detail
        .as_ref()
        .map(|d| d.tags.as_str())
        .unwrap_or("—");
    let deleting = state.image_detail_ref.as_deref().unwrap_or("—");
    let body = format!(
        "This cannot be undone.\n\nDeleting: {deleting}\nID: {id_line}\nTags: {tags}\n\nEnter or y: delete · Esc, n, or q: cancel"
    );
    render_confirm_popup(frame, area, " Delete image? ", &body);
}
