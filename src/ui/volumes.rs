//! Layout: top tab strip, full-width body (list or detail), footer.

use ratatui::{
    Frame,
    layout::{Constraint, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Cell, Padding, Paragraph, Row, Table},
};

use crate::app::AppState;
use crate::docker::types::{VolumeContainerMountRow, VolumeRow};

use super::{panel::*, text::*};

pub(super) fn render_volumes_table(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let header_cells = ["NAME", "DRIVER", "MOUNT_POINT", "STACK", "CREATED"]
        .iter()
        .map(|h| {
            Cell::from(*h).style(
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )
        });
    let header = Row::new(header_cells);

    let rows: Vec<Row> = state
        .volumes
        .iter()
        .map(|v: &VolumeRow| {
            let row = Row::new(vec![
                Cell::from(v.name.as_str()),
                Cell::from(v.driver.as_str()),
                Cell::from(v.mountpoint.as_str()),
                Cell::from(v.stack.as_str()),
                Cell::from(v.created.as_str()),
            ]);

            // Unused: Docker RefCount == 0 (`VolumeRow::unused`); dim, not hide.
            if v.unused {
                row.style(Style::default().add_modifier(Modifier::DIM))
            } else {
                row
            }
        })
        .collect();

    let table = Table::new(
        rows,
        [
            Constraint::Min(16),
            Constraint::Length(12),
            Constraint::Min(18),
            Constraint::Min(12),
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

    let row_count = state.volumes.len();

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

pub(super) fn render_volume_detail(frame: &mut Frame<'_>, area: Rect, state: &AppState) {
    let Some(i) = state.table_state.selected() else {
        return;
    };
    let Some(v) = state.volumes.get(i) else {
        return;
    };

    let content_cols = (area.width as usize).saturating_sub(4);
    let label_prefix = "Labels: ";
    let indent = label_prefix.chars().count();

    let mut lines: Vec<Line> = vec![
        dashboard_kv_line("ID", &v.name),
        dashboard_kv_line("Created", &v.created),
        dashboard_kv_line("Mount path", &v.mountpoint),
        dashboard_kv_line("Driver", &v.driver),
    ];

    if let Some(pairs) = parse_volume_label_pairs(&v.labels) {
        let key_width = pairs
            .iter()
            .map(|(k, _)| k.chars().count())
            .max()
            .unwrap_or(0);
        for (i, (k, val)) in pairs.iter().enumerate() {
            let value_budget = content_cols.saturating_sub(indent + key_width + 1).max(1);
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
        lines.push(dashboard_kv_line("Labels", "—"));
    }

    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Volume Details ");

    frame.render_widget(Paragraph::new(lines).block(block), area);
}

pub(super) fn render_volume_mount_users_table(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &mut AppState,
) {
    let header_style = Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::BOLD);
    let header_cells = ["Container Name", "Mounted At", "Read-only"]
        .iter()
        .map(|h| Cell::from(*h).style(header_style));
    let header = Row::new(header_cells);

    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Containers using volume ");

    match &state.volume_mount_users {
        None => {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "Loading…",
                    Style::default().fg(Color::DarkGray),
                )))
                .block(block),
                area,
            );
        }
        Some(rows) if rows.is_empty() => {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "No containers are using this volume.",
                    Style::default().fg(Color::DarkGray),
                )))
                .block(block),
                area,
            );
        }
        Some(rows) => {
            let row_count = rows.len();
            let data_rows: Vec<Row> = rows
                .iter()
                .map(|r: &VolumeContainerMountRow| {
                    Row::new(vec![
                        Cell::from(r.container_name.as_str()),
                        Cell::from(r.mounted_at.as_str()),
                        Cell::from(r.read_only.as_str()),
                    ])
                    .height(1)
                })
                .collect();
            let table = Table::new(
                data_rows,
                [
                    Constraint::Min(18),
                    Constraint::Min(22),
                    Constraint::Length(12),
                ],
            )
            .header(header)
            .block(block);

            render_table_with_scrollbar(
                frame,
                area,
                table,
                &mut state.volume_mount_users_table_state,
                row_count,
                &mut state.volume_mount_users_viewport_rows,
                true,
            );
        }
    }
}

pub(super) fn volume_detail_footer_line(state: &AppState) -> Line<'static> {
    let delete_enabled = state.volume_delete_enabled();
    let d_style = if delete_enabled {
        Style::default().fg(Color::DarkGray)
    } else {
        Style::default()
            .fg(Color::DarkGray)
            .add_modifier(Modifier::DIM)
    };
    Line::from(vec![
        Span::styled(" Esc/q: back · ", Style::default().fg(Color::DarkGray)),
        Span::styled("d: remove volume", d_style),
        Span::styled(" · r: refresh", Style::default().fg(Color::DarkGray)),
    ])
}

/// Inner text lines for the Volume Details paragraph (excludes block borders).
pub(super) fn volume_detail_content_line_count(state: &AppState) -> usize {
    const BASE: usize = 4;
    let Some(i) = state.table_state.selected() else {
        return BASE + 1;
    };
    let Some(v) = state.volumes.get(i) else {
        return BASE + 1;
    };
    let label_lines = match parse_volume_label_pairs(&v.labels) {
        Some(pairs) if !pairs.is_empty() => pairs.len(),
        _ => 1,
    };
    BASE + label_lines
}
