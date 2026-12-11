//! Layout: top tab strip, full-width body (list or detail), footer.

use ratatui::{
    Frame,
    layout::{Constraint, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, Cell, Padding, Paragraph, Row, Scrollbar, ScrollbarOrientation, ScrollbarState,
        Table,
    },
};

use crate::app::{AppState, ContainerListRow, TreePos};
use crate::docker::types::ContainerRow;
use crate::events::ContainerDetailTab;

use super::{panel::*, text::*};

pub(super) fn render_containers_table(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let list_rows = state.container_list_rows();
    let row_count = list_rows.len();
    // No STACK column: the stack is the group header now, and repeating it on every member row
    // only took width away from NAME and IMAGE.
    let header_cells = ["NAME", "IMAGE", "STATE", "STATUS"].iter().map(|h| {
        Cell::from(*h).style(
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )
    });
    let header = Row::new(header_cells);

    let rows: Vec<Row> = list_rows
        .iter()
        .map(|r| match r {
            ContainerListRow::Stack {
                name,
                total,
                running,
                collapsed,
            } => stack_header_row(name, *total, *running, *collapsed),
            ContainerListRow::Container { index, pos } => {
                container_row(&state.containers[*index], *pos)
            }
        })
        .collect();

    let table = Table::new(
        rows,
        [
            Constraint::Min(16),
            Constraint::Min(18),
            Constraint::Length(10),
            Constraint::Length(32),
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

/// A stack's group row: fold marker, name, and how much of it is up. Dimmed when nothing in the
/// stack is running, matching how stopped container rows are drawn.
fn stack_header_row(name: &str, total: usize, running: usize, collapsed: bool) -> Row<'static> {
    let marker = if collapsed { '▸' } else { '▾' };
    let noun = if total == 1 {
        "container"
    } else {
        "containers"
    };
    let fg = if running == 0 {
        Color::DarkGray
    } else {
        Color::Cyan
    };
    Row::new(vec![
        Cell::from(format!("{marker} {name}")),
        Cell::from(format!("{total} {noun}")),
        Cell::from(""),
        Cell::from(format!("{running}/{total} running")),
    ])
    .style(Style::default().fg(fg).add_modifier(Modifier::BOLD))
}

fn container_row(c: &ContainerRow, pos: TreePos) -> Row<'_> {
    let branch = match pos {
        TreePos::Standalone => "",
        TreePos::Member => "  ├─ ",
        TreePos::LastMember => "  └─ ",
    };
    let row = Row::new(vec![
        Cell::from(format!("{branch}{}", c.names)),
        Cell::from(c.image.as_str()),
        Cell::from(c.state.as_str()),
        Cell::from(c.status.as_str()),
    ]);
    if c.running {
        row
    } else {
        row.style(Style::default().fg(Color::DarkGray))
    }
}

/// Second-level tabs when viewing a container (keys `1`–`4` in detail).
pub(super) fn render_container_detail_tab_strip(
    frame: &mut Frame<'_>,
    area: Rect,
    active: ContainerDetailTab,
) {
    let tabs = [
        (ContainerDetailTab::Details, "1", "Details"),
        (ContainerDetailTab::Logs, "2", "Logs"),
        (ContainerDetailTab::Inspect, "3", "Inspect"),
        (ContainerDetailTab::Stats, "4", "Stats"),
    ];

    let inactive_fg = Color::Rgb(175, 182, 195);
    let active_fg = Color::Rgb(250, 252, 255);
    let active_bg = Color::Rgb(52, 88, 138);
    let sep_fg = Color::Rgb(65, 74, 88);

    let mut spans: Vec<Span> = vec![Span::raw(" ")];
    for (i, (tab, num, name)) in tabs.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(" · ", Style::default().fg(sep_fg)));
        }
        let selected = *tab == active;
        let style = if selected {
            Style::default()
                .fg(active_fg)
                .bg(active_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(inactive_fg)
        };
        let label = format!("{num} {name}");
        if selected {
            spans.push(Span::styled(format!(" {label} "), style));
        } else {
            spans.push(Span::styled(label, style));
        }
    }

    let tabs_bar =
        Paragraph::new(Line::from(spans)).style(Style::default().bg(Color::Rgb(22, 28, 36)));
    frame.render_widget(tabs_bar, area);
}

/// Logs tab: stdout/stderr text (tail-limited when fetched).
pub(super) fn render_container_logs_tab(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let lines: Vec<Line<'static>> = match &state.container_logs {
        None => vec![Line::from(Span::styled(
            "Loading…",
            Style::default().fg(Color::DarkGray),
        ))],
        Some(text) if text.is_empty() => vec![Line::from(Span::styled(
            "No log output.",
            Style::default().fg(Color::DarkGray),
        ))],
        Some(text) => text
            .lines()
            .map(|l| Line::from(Span::raw(l.to_string())))
            .collect(),
    };
    let total_lines = lines.len().max(1);

    let block = Block::default();
    let inner = block.inner(area);
    let inner_h = inner.height as usize;

    let max_scroll = total_lines.saturating_sub(inner_h);
    state.container_logs_scroll = state.container_logs_scroll.min(max_scroll);

    let paragraph = Paragraph::new(lines)
        .block(block)
        .scroll((state.container_logs_scroll as u16, 0));

    frame.render_widget(paragraph, area);

    let content_len = if max_scroll == 0 { 1 } else { max_scroll + 1 };
    let position = state
        .container_logs_scroll
        .min(content_len.saturating_sub(1));

    let mut scrollbar_state = ScrollbarState::new(content_len)
        .position(position)
        .viewport_content_length(inner_h.max(1));

    let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight);

    let scrollbar_area = Rect {
        x: area.x.saturating_add(1),
        y: area.y,
        width: area.width,
        height: area.height,
    };
    frame.render_stateful_widget(scrollbar, scrollbar_area, &mut scrollbar_state);
}

/// Inspect tab: pretty-printed `docker inspect` JSON.
pub(super) fn render_container_inspect_tab(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &mut AppState,
) {
    let lines: Vec<Line<'static>> = match &state.container_inspect_json {
        None => vec![Line::from(Span::styled(
            "Loading…",
            Style::default().fg(Color::DarkGray),
        ))],
        Some(text) if text.is_empty() => vec![Line::from(Span::styled(
            "(empty)",
            Style::default().fg(Color::DarkGray),
        ))],
        Some(text) => text
            .lines()
            .map(|l| Line::from(Span::raw(l.to_string())))
            .collect(),
    };
    let total_lines = lines.len().max(1);

    let block = Block::default();
    let inner = block.inner(area);
    let inner_h = inner.height as usize;

    let max_scroll = total_lines.saturating_sub(inner_h);
    state.container_inspect_json_scroll = state.container_inspect_json_scroll.min(max_scroll);

    let paragraph = Paragraph::new(lines)
        .block(block)
        .scroll((state.container_inspect_json_scroll as u16, 0));

    frame.render_widget(paragraph, area);

    let content_len = if max_scroll == 0 { 1 } else { max_scroll + 1 };
    let position = state
        .container_inspect_json_scroll
        .min(content_len.saturating_sub(1));

    let mut scrollbar_state = ScrollbarState::new(content_len)
        .position(position)
        .viewport_content_length(inner_h.max(1));

    let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight);

    let scrollbar_area = Rect {
        x: area.x.saturating_add(1),
        y: area.y,
        width: area.width,
        height: area.height,
    };
    frame.render_stateful_widget(scrollbar, scrollbar_area, &mut scrollbar_state);
}

/// Stats tab: one-shot CPU, memory, network, block I/O, PIDs (`docker stats` snapshot).
pub(super) fn render_container_stats_tab(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let lines: Vec<Line<'static>> = match &state.container_stats {
        None => vec![Line::from(Span::styled(
            "Loading…",
            Style::default().fg(Color::DarkGray),
        ))],
        Some(snapshot) if snapshot.lines.is_empty() => vec![Line::from(Span::styled(
            "No stats data.",
            Style::default().fg(Color::DarkGray),
        ))],
        Some(snapshot) => snapshot
            .lines
            .iter()
            .map(|l| {
                if l.is_empty() {
                    Line::default()
                } else {
                    Line::from(Span::raw(l.clone()))
                }
            })
            .collect(),
    };
    let total_lines = lines.len().max(1);

    let block = Block::default();
    let inner = block.inner(area);
    let inner_h = inner.height as usize;

    let max_scroll = total_lines.saturating_sub(inner_h);
    state.container_stats_scroll = state.container_stats_scroll.min(max_scroll);

    let paragraph = Paragraph::new(lines)
        .block(block)
        .scroll((state.container_stats_scroll as u16, 0));

    frame.render_widget(paragraph, area);

    let content_len = if max_scroll == 0 { 1 } else { max_scroll + 1 };
    let position = state
        .container_stats_scroll
        .min(content_len.saturating_sub(1));

    let mut scrollbar_state = ScrollbarState::new(content_len)
        .position(position)
        .viewport_content_length(inner_h.max(1));

    let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight);

    let scrollbar_area = Rect {
        x: area.x.saturating_add(1),
        y: area.y,
        width: area.width,
        height: area.height,
    };
    frame.render_stateful_widget(scrollbar, scrollbar_area, &mut scrollbar_state);
}

/// Details tab: one scroll — status, details, volumes, networks (ASCII box panels).
pub(super) fn render_container_detail_details_tab(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &mut AppState,
) {
    let full_width = (area.width as usize).saturating_sub(2).max(12);
    let lines = container_detail_panel_lines(state, full_width);
    let total_lines = lines.len().max(1);

    let block = Block::default();
    let inner = block.inner(area);
    let inner_h = inner.height as usize;

    let max_scroll = total_lines.saturating_sub(inner_h);
    state.container_detail_scroll = state.container_detail_scroll.min(max_scroll);

    let paragraph = Paragraph::new(lines)
        .block(block)
        .scroll((state.container_detail_scroll as u16, 0));

    frame.render_widget(paragraph, area);

    let content_len = if max_scroll == 0 { 1 } else { max_scroll + 1 };
    let position = state
        .container_detail_scroll
        .min(content_len.saturating_sub(1));

    let mut scrollbar_state = ScrollbarState::new(content_len)
        .position(position)
        .viewport_content_length(inner_h.max(1));

    let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight);

    let scrollbar_area = Rect {
        x: area.x.saturating_add(1),
        y: area.y,
        width: area.width,
        height: area.height,
    };
    frame.render_stateful_widget(scrollbar, scrollbar_area, &mut scrollbar_state);
}

pub(super) fn container_detail_panel_lines(
    state: &AppState,
    full_width: usize,
) -> Vec<Line<'static>> {
    let text_cols = full_width.saturating_sub(4).max(8);
    let Some(c) = state.selected_container() else {
        return bordered_panel_from_inner_lines(
            "Container details",
            vec![Line::from(Span::styled(
                "No container selected.",
                Style::default().fg(Color::DarkGray),
            ))],
            full_width,
        );
    };

    let mut lines = Vec::new();
    lines.extend(bordered_panel_from_inner_lines(
        "Container status",
        container_status_inner_lines(state, c, text_cols),
        full_width,
    ));
    lines.push(Line::default());
    lines.extend(bordered_panel_from_inner_lines(
        "Container details",
        container_detail_kv_inner_lines(state, c, text_cols),
        full_width,
    ));
    lines.push(Line::default());
    lines.extend(bordered_panel_from_inner_lines(
        "Volumes",
        container_volumes_inner_lines(state, text_cols),
        full_width,
    ));
    lines.push(Line::default());
    lines.extend(bordered_panel_from_inner_lines(
        "Connected networks",
        container_networks_inner_lines(state, text_cols),
        full_width,
    ));
    lines
}

/// Mounts as columnar text (same style as image layers — scrolls with the main view).
pub(super) fn container_volumes_inner_lines(
    state: &AppState,
    text_cols: usize,
) -> Vec<Line<'static>> {
    let Some(ins) = &state.container_inspect else {
        return vec![Line::from(Span::styled(
            "Loading…",
            Style::default().fg(Color::DarkGray),
        ))];
    };

    if ins.mounts.is_empty() {
        return vec![Line::from(Span::styled(
            "No mounts.",
            Style::default().fg(Color::DarkGray),
        ))];
    }

    const T_W: usize = 8;
    const RW_W: usize = 4;
    let gap = 3usize;
    let rem = text_cols.saturating_sub(T_W + RW_W + gap);
    let s_w = (rem / 2).max(6);
    let d_w = rem.saturating_sub(s_w).max(6);

    let header_style = Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::BOLD);
    let header_str = format!(
        "{:<tw$} {:<sw$} {:<dw$} {:<rw$}",
        "Type",
        "Source",
        "Destination",
        "RW",
        tw = T_W,
        sw = s_w,
        dw = d_w,
        rw = RW_W,
    );
    let mut lines: Vec<Line<'static>> = vec![Line::from(Span::styled(
        truncate_to_display_width(&header_str, text_cols),
        header_style,
    ))];

    for r in &ins.mounts {
        let ty = truncate_to_display_width(&r.mount_type, T_W);
        let src = truncate_to_display_width(&r.source, s_w);
        let dst = truncate_to_display_width(&r.destination, d_w);
        let rw = truncate_to_display_width(&r.rw, RW_W);
        let row = format!(
            "{:<tw$} {:<sw$} {:<dw$} {:<rw$}",
            ty,
            src,
            dst,
            rw,
            tw = T_W,
            sw = s_w,
            dw = d_w,
            rw = RW_W,
        );
        lines.push(Line::from(Span::styled(
            truncate_to_display_width(&row, text_cols),
            Style::default().fg(Color::White),
        )));
    }

    lines
}

/// Network endpoints as columnar text (scrolls with the main view).
pub(super) fn container_networks_inner_lines(
    state: &AppState,
    text_cols: usize,
) -> Vec<Line<'static>> {
    let Some(ins) = &state.container_inspect else {
        return vec![Line::from(Span::styled(
            "Loading…",
            Style::default().fg(Color::DarkGray),
        ))];
    };

    if ins.networks.is_empty() {
        return vec![Line::from(Span::styled(
            "No network attachments.",
            Style::default().fg(Color::DarkGray),
        ))];
    }

    const ID_W: usize = 12;
    const V4_W: usize = 14;
    let gap = 4usize;
    let rem = text_cols.saturating_sub(ID_W + V4_W + gap);
    let n_w = (rem * 28 / 100).max(10);
    let v6_w = (rem * 32 / 100).max(8);
    let mac_w = rem.saturating_sub(n_w + v6_w).max(8);

    let header_style = Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::BOLD);
    let header_str = format!(
        "{:<nw$} {:<idw$} {:<v4$} {:<v6$} {:<mw$}",
        "Network",
        "Network ID",
        "IPv4",
        "IPv6",
        "MAC",
        nw = n_w,
        idw = ID_W,
        v4 = V4_W,
        v6 = v6_w,
        mw = mac_w,
    );
    let mut lines: Vec<Line<'static>> = vec![Line::from(Span::styled(
        truncate_to_display_width(&header_str, text_cols),
        header_style,
    ))];

    for r in &ins.networks {
        let net = truncate_to_display_width(&r.network_name, n_w);
        let nid = truncate_to_display_width(&r.network_id, ID_W);
        let v4 = truncate_to_display_width(&r.ipv4, V4_W);
        let v6 = truncate_to_display_width(&r.ipv6, v6_w);
        let mac = truncate_to_display_width(&r.mac_address, mac_w);
        let row = format!(
            "{:<nw$} {:<idw$} {:<v4$} {:<v6$} {:<mw$}",
            net,
            nid,
            v4,
            v6,
            mac,
            nw = n_w,
            idw = ID_W,
            v4 = V4_W,
            v6 = v6_w,
            mw = mac_w,
        );
        lines.push(Line::from(Span::styled(
            truncate_to_display_width(&row, text_cols),
            Style::default().fg(Color::White),
        )));
    }

    lines
}

pub(super) fn container_status_inner_lines(
    state: &AppState,
    c: &ContainerRow,
    text_cols: usize,
) -> Vec<Line<'static>> {
    let start_time = match &state.container_inspect {
        Some(s) => s.started_at.as_str(),
        None => {
            if state.container_inspect_id.as_deref() == Some(c.id.as_str()) {
                "Loading…"
            } else {
                "—"
            }
        }
    };
    vec![
        dashboard_kv_line_max("State", &c.state, text_cols),
        dashboard_kv_line_max("Status", &c.status, text_cols),
        dashboard_kv_line_max("Running", if c.running { "Yes" } else { "No" }, text_cols),
        dashboard_kv_line_max("Created", &c.created, text_cols),
        dashboard_kv_line_max("Start time", start_time, text_cols),
    ]
}

pub(super) fn container_detail_kv_inner_lines(
    state: &AppState,
    c: &ContainerRow,
    text_cols: usize,
) -> Vec<Line<'static>> {
    let id_show = if c.full_id.is_empty() {
        "—"
    } else {
        c.full_id.as_str()
    };
    let published_ports = match &state.container_inspect {
        Some(s) => s.published_ports.as_str(),
        None => {
            if state.container_inspect_id.as_deref() == Some(c.id.as_str()) {
                "Loading…"
            } else {
                "—"
            }
        }
    };
    vec![
        dashboard_kv_line_max("ID", id_show, text_cols),
        dashboard_kv_line_max("Names", &c.names, text_cols),
        dashboard_kv_line_max("Image", &c.image, text_cols),
        dashboard_kv_line_max("Stack", &c.stack, text_cols),
        dashboard_kv_line_max("Published ports", published_ports, text_cols),
    ]
}
