//! Layout: top tab strip, full-width body (list or detail), footer.

use ratatui::{
    Frame,
    layout::{Constraint, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Cell, Padding, Paragraph, Row, Table},
};

use crate::app::AppState;
use crate::docker::types::{NetworkAttachedContainerRow, NetworkRow};

use super::{panel::*, text::*};

pub(super) fn render_networks_table(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let row_count = state.networks.len();
    let header_cells = [
        "NAME",
        "DRIVER",
        "STACK",
        "IPV4 Subnet",
        "IPV4 Gateway",
        "IPV6 Subnet",
        "IPV6 Gateway",
    ]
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
        .networks
        .iter()
        .map(|n: &NetworkRow| {
            let name_cell = if n.is_system {
                Cell::from(Span::styled(
                    n.name.as_str(),
                    Style::default().fg(Color::Blue),
                ))
            } else {
                Cell::from(n.name.as_str())
            };
            Row::new(vec![
                name_cell,
                Cell::from(n.driver.as_str()),
                Cell::from(n.stack.as_str()),
                Cell::from(n.ipv4_subnet.as_str()),
                Cell::from(n.ipv4_gateway.as_str()),
                Cell::from(n.ipv6_subnet.as_str()),
                Cell::from(n.ipv6_gateway.as_str()),
            ])
        })
        .collect();

    let table = Table::new(
        rows,
        [
            Constraint::Min(16),
            Constraint::Length(12),
            Constraint::Min(12),
            Constraint::Min(14),
            Constraint::Min(12),
            Constraint::Min(14),
            Constraint::Min(12),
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

pub(super) fn render_network_detail(frame: &mut Frame<'_>, area: Rect, state: &AppState) {
    let Some(i) = state.table_state.selected() else {
        return;
    };
    let Some(n) = state.networks.get(i) else {
        return;
    };

    let max_w = (area.width as usize).saturating_sub(12).max(24);
    let t = |s: &str| truncate_chars(s, max_w);

    let lines: Vec<Line> = vec![
        dashboard_kv_line("Name", &t(&n.name)),
        dashboard_kv_line("ID", &t(&n.id)),
        dashboard_kv_line("Driver", &t(&n.driver)),
        dashboard_kv_line("Scope", &t(&n.scope)),
        dashboard_kv_line("Attachable", &n.attachable),
        dashboard_kv_line("Internal", &n.internal),
        dashboard_kv_line("IPV4 Subnet", &t(&n.ipv4_subnet)),
        dashboard_kv_line("IPV4 Gateway", &t(&n.ipv4_gateway)),
        dashboard_kv_line("IPV6 Subnet", &t(&n.ipv6_subnet)),
        dashboard_kv_line("IPV6 Gateway", &t(&n.ipv6_gateway)),
    ];

    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Network Details ");

    frame.render_widget(Paragraph::new(lines).block(block), area);
}

pub(super) fn render_network_containers_in_network(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &mut AppState,
) {
    let header_style = Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::BOLD);
    let header_cells = [
        "Container Name",
        "IPv4 Address",
        "IPv6 Address",
        "MacAddress",
    ]
    .iter()
    .map(|h| Cell::from(*h).style(header_style));
    let header = Row::new(header_cells);

    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Containers in network ");

    match &state.network_containers {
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
                    "No containers are attached to this network.",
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
                .map(|r: &NetworkAttachedContainerRow| {
                    Row::new(vec![
                        Cell::from(r.container_name.as_str()),
                        Cell::from(r.ipv4_address.as_str()),
                        Cell::from(r.ipv6_address.as_str()),
                        Cell::from(r.mac_address.as_str()),
                    ])
                    .height(1)
                })
                .collect();

            let table = Table::new(
                data_rows,
                [
                    Constraint::Min(18),
                    Constraint::Min(14),
                    Constraint::Min(18),
                    Constraint::Min(17),
                ],
            )
            .header(header)
            .block(block);

            render_table_with_scrollbar(
                frame,
                area,
                table,
                &mut state.network_containers_table_state,
                row_count,
                &mut state.network_containers_viewport_rows,
                true,
            );
        }
    }
}

/// Inner text lines for the Network Details paragraph (excludes block borders).
pub(super) fn network_detail_content_line_count() -> usize {
    10
}

/// The "Containers in network" panel is only for user-defined networks, not Docker system networks.
pub(super) fn network_detail_show_containers_panel(state: &AppState) -> bool {
    let Some(i) = state.table_state.selected() else {
        return false;
    };
    state.networks.get(i).is_some_and(|n| !n.is_system)
}
