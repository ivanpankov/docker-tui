//! Layout: top tab strip, full-width body (list or detail), footer.

use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    text::Line,
    widgets::{Block, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState},
};

use crate::app::AppState;

use super::text::*;

pub(super) fn render_dashboard(frame: &mut Frame<'_>, area: Rect, state: &mut AppState) {
    let Some(d) = &state.dashboard else {
        let p = Paragraph::new("Loading dashboard…")
            .style(Style::default().fg(Color::DarkGray))
            .block(Block::default());
        frame.render_widget(p, area);
        return;
    };

    let summary_lines: Vec<Line> = vec![
        dashboard_kv_line("Environment", &d.environment),
        dashboard_kv_line("Endpoint", &d.endpoint_url),
        dashboard_kv_line("Containers", &d.containers_total),
        dashboard_kv_line("Volumes", &d.volumes_total),
        dashboard_kv_line("Networks", &d.networks_total),
        dashboard_kv_line("Stacks", &d.stacks),
        dashboard_kv_line("Images", &d.images_total),
    ];
    let host_lines: Vec<Line> = vec![
        dashboard_kv_line("Hostname", &d.hostname),
        dashboard_kv_line("OS", &d.operating_system),
        dashboard_kv_line("Kernel", &d.kernel_version),
        dashboard_kv_line("CPUs", &d.cpu_total),
        dashboard_kv_line("Memory", &d.memory_total),
    ];
    let engine_lines: Vec<Line> = vec![
        dashboard_kv_line("Version", &d.engine_version),
        dashboard_kv_line("Root directory", &d.docker_root),
        dashboard_kv_line("Storage driver", &d.storage_driver),
        dashboard_kv_line("Logging driver", &d.logging_driver),
        dashboard_kv_line("Volume plugins", &d.volume_plugins),
        dashboard_kv_line("Network plugins", &d.network_plugins),
    ];

    let mut lines: Vec<Line> = Vec::new();
    lines.push(section_title("Summary"));
    lines.extend(summary_lines);
    lines.push(Line::default());
    lines.push(section_title("Host"));
    lines.extend(host_lines);
    lines.push(Line::default());
    lines.push(section_title("Engine"));
    lines.extend(engine_lines);

    let total_lines = lines.len().max(1);

    let block = Block::default();
    let inner = block.inner(area);
    let inner_h = inner.height as usize;

    let max_scroll = total_lines.saturating_sub(inner_h);
    state.dashboard_scroll = state.dashboard_scroll.min(max_scroll);

    let paragraph = Paragraph::new(lines)
        .block(block)
        .scroll((state.dashboard_scroll as u16, 0));

    frame.render_widget(paragraph, area);

    // Match `render_table_with_scrollbar`: `content_length` is scroll-position count
    // (`max_scroll + 1`), not total lines — otherwise the thumb length is wrong.
    let content_len = if max_scroll == 0 { 1 } else { max_scroll + 1 };
    let position = state.dashboard_scroll.min(content_len.saturating_sub(1));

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
