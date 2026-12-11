//! Layout: top tab strip, full-width body (list or detail), footer.

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::app::AppState;
use crate::events::{AppScreen, ContainerDetailTab, MainView};

use super::{containers, dashboard, images, networks, panel::*, text::*, volumes};

/// Shortcuts available on every list screen. Fixed text, so it lives here rather than in
/// [`AppState`], where it used to sit as a field that was assigned once and never changed.
pub(super) const GLOBAL_HINTS: &str =
    "1-5: tab · Tab: cycle · ↑↓ j/k · PgUp/Dn · Enter: details · r: refresh · q: quit";

pub(super) fn footer_lines(state: &AppState) -> Vec<Line<'static>> {
    if let Some(name) = &state.volume_remove_pending {
        let t = truncate_chars(name, 48);
        return vec![Line::from(vec![Span::styled(
            format!(" Removing volume {t}… · please wait"),
            Style::default().fg(Color::DarkGray),
        )])];
    }
    if let Some(id) = &state.image_remove_pending {
        let t = truncate_chars(id, 48);
        return vec![Line::from(vec![Span::styled(
            format!(" Removing image {t}… · please wait"),
            Style::default().fg(Color::DarkGray),
        )])];
    }
    if let Some(id) = &state.container_action_pending {
        let t = truncate_chars(id, 12);
        return vec![Line::from(vec![Span::styled(
            format!(" Container action ({t})… · please wait"),
            Style::default().fg(Color::DarkGray),
        )])];
    }
    if state.image_delete_confirm {
        return vec![footer_single_line("Enter/y: delete · Esc/n/q: cancel")];
    }
    if let Some(pending) = &state.container_action_confirm {
        return vec![footer_single_line(&format!(
            "Enter/y: {} · Esc/n/q: cancel",
            pending.action.label()
        ))];
    }
    if state.screen == AppScreen::Detail && state.view == MainView::Volumes {
        return vec![volumes::volume_detail_footer_line(state)];
    }
    if state.screen == AppScreen::Detail && state.view == MainView::Networks {
        return vec![footer_single_line(
            "Esc/q: back · r: refresh · ↑↓ j/k PgUp/Dn: scroll containers",
        )];
    }
    if state.screen == AppScreen::Detail && state.view == MainView::Images {
        return vec![images::image_detail_footer_line(state)];
    }
    if state.screen == AppScreen::Detail && state.view == MainView::Containers {
        return vec![footer_single_line(
            "Esc/q: back · r: refresh · 1-4: section · ↑↓ j/k · PgUp/Dn · Home/End: scroll (Details, Logs, Inspect, Stats)",
        )];
    }
    if state.screen == AppScreen::Detail {
        return vec![footer_single_line("Esc/q: back to list")];
    }
    if state.screen == AppScreen::List && state.view == MainView::Containers {
        return vec![
            footer_single_line(GLOBAL_HINTS),
            footer_single_line(
                "s: start · t: stop · p: pause · u: unpause · K: kill · d: remove (both confirm) · Space/Enter ←→ h/l: fold stack",
            ),
        ];
    }
    vec![footer_single_line(GLOBAL_HINTS)]
}

pub fn draw(frame: &mut Frame<'_>, state: &mut AppState) {
    let footer_lines_buf = footer_lines(state);
    let footer_h = footer_lines_buf.len().clamp(1, 2) as u16;

    let layout = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(8),
        Constraint::Length(footer_h),
    ]);

    let area = frame.area();

    let [tabs_area, body_area, footer_area] = area.layout(&layout);

    render_tab_strip(frame, tabs_area, state.view, state.screen);

    let table_rect = body_area.inner(Margin {
        vertical: 1,
        horizontal: 1,
    });

    match state.screen {
        AppScreen::Detail => {
            if state.view == MainView::Volumes {
                let content_lines = volumes::volume_detail_content_line_count(state) as u16;
                let desired = content_lines.saturating_add(2); // top + bottom border
                let detail_h = desired.min(table_rect.height.saturating_sub(5)).max(7);
                let chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([Constraint::Length(detail_h), Constraint::Min(5)])
                    .split(table_rect);
                volumes::render_volume_detail(frame, chunks[0], state);
                volumes::render_volume_mount_users_table(frame, chunks[1], state);
            } else if state.view == MainView::Networks {
                if networks::network_detail_show_containers_panel(state) {
                    let content_lines = networks::network_detail_content_line_count() as u16;
                    let desired = content_lines.saturating_add(2); // top + bottom border
                    let detail_h = desired.min(table_rect.height.saturating_sub(5)).max(7);
                    let chunks = Layout::default()
                        .direction(Direction::Vertical)
                        .constraints([Constraint::Length(detail_h), Constraint::Min(5)])
                        .split(table_rect);
                    networks::render_network_detail(frame, chunks[0], state);
                    networks::render_network_containers_in_network(frame, chunks[1], state);
                } else {
                    networks::render_network_detail(frame, table_rect, state);
                }
            } else if state.view == MainView::Images {
                images::render_image_detail(frame, table_rect, state);
            } else if state.view == MainView::Containers {
                let chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([Constraint::Length(1), Constraint::Min(1)])
                    .split(table_rect);
                let subtab_area = chunks[0];
                let detail_area = chunks[1];
                containers::render_container_detail_tab_strip(
                    frame,
                    subtab_area,
                    state.container_detail_tab,
                );
                match state.container_detail_tab {
                    ContainerDetailTab::Details => {
                        containers::render_container_detail_details_tab(frame, detail_area, state);
                    }
                    ContainerDetailTab::Logs => {
                        containers::render_container_logs_tab(frame, detail_area, state);
                    }
                    ContainerDetailTab::Inspect => {
                        containers::render_container_inspect_tab(frame, detail_area, state);
                    }
                    ContainerDetailTab::Stats => {
                        containers::render_container_stats_tab(frame, detail_area, state);
                    }
                }
            } else {
                render_detail_placeholder(frame, table_rect, state);
            }
        }
        AppScreen::List => match state.view {
            MainView::Dashboard => dashboard::render_dashboard(frame, table_rect, state),
            MainView::Containers => containers::render_containers_table(frame, table_rect, state),
            MainView::Images => images::render_images_table(frame, table_rect, state),
            MainView::Networks => networks::render_networks_table(frame, table_rect, state),
            MainView::Volumes => volumes::render_volumes_table(frame, table_rect, state),
        },
    }

    render_footer_lines(frame, footer_area, footer_lines_buf);

    if let Some(ref msg) = state.error_banner {
        render_error_popup(frame, body_area, msg);
    }
    if state.image_delete_confirm {
        images::render_image_delete_confirm_popup(frame, body_area, state);
    }
    if let Some(pending) = &state.container_action_confirm {
        let title = format!(" {} container? ", capitalize_first(pending.action.label()));
        let body = format!(
            "{}\n\nContainer: {}\n\nEnter or y: confirm · Esc, n, or q: cancel",
            pending.action.confirm_detail(),
            pending.label,
        );
        render_confirm_popup(frame, body_area, &title, &body);
    }
}

pub(super) fn footer_single_line(text: &str) -> Line<'static> {
    Line::from(vec![Span::styled(
        format!(" {text}"),
        Style::default().fg(Color::DarkGray),
    )])
}

pub(super) fn render_tab_strip(
    frame: &mut Frame<'_>,
    area: Rect,
    view: MainView,
    screen: AppScreen,
) {
    let tabs = [
        (MainView::Dashboard, "1", "Dashboard"),
        (MainView::Containers, "2", "Containers"),
        (MainView::Images, "3", "Images"),
        (MainView::Networks, "4", "Networks"),
        (MainView::Volumes, "5", "Volumes"),
    ];

    // Contrast on dark tab bar; inactive must stay readable (no DIM on inactive — too faint).
    let inactive_fg = Color::Rgb(175, 182, 195);
    let active_fg = Color::Rgb(250, 252, 255);
    let active_bg = Color::Rgb(52, 88, 138);
    let sep_fg = Color::Rgb(65, 74, 88);

    let mut spans: Vec<Span> = vec![Span::raw(" ")];
    for (i, (tab_view, num, name)) in tabs.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(" · ", Style::default().fg(sep_fg)));
        }
        let selected = *tab_view == view;
        let mut style = if selected {
            Style::default()
                .fg(active_fg)
                .bg(active_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(inactive_fg)
        };
        if screen == AppScreen::Detail && selected {
            style = style.add_modifier(Modifier::DIM);
        }
        let label = format!("{num} {name}");
        if selected {
            spans.push(Span::styled(format!(" {label} "), style));
        } else {
            spans.push(Span::styled(label, style));
        }
    }

    // Do not wrap tabs in a Block with borders here: tabs_row is only 1 cell tall, and a
    // bottom border would consume the only row and hide all tab text.
    let tabs_bar =
        Paragraph::new(Line::from(spans)).style(Style::default().bg(Color::Rgb(22, 28, 36)));
    frame.render_widget(tabs_bar, area);
}

pub(super) fn render_detail_placeholder(frame: &mut Frame<'_>, area: Rect, state: &AppState) {
    let (title, intro) = match state.view {
        MainView::Dashboard => ("Details", "Nothing to show."),
        MainView::Containers => (
            "Container",
            "Inspect and lifecycle actions will appear here.",
        ),
        MainView::Images => ("Image", "Image metadata and actions will appear here."),
        MainView::Networks => ("Network", "Network details will appear here."),
        MainView::Volumes => ("Volume", "Volume details will appear here."),
    };

    let mut lines: Vec<Line> = vec![
        Line::from(vec![
            Span::styled("Selection: ", Style::default().fg(Color::Yellow)),
            Span::styled(
                state.detail_selection_label(),
                Style::default().fg(Color::White),
            ),
        ]),
        Line::default(),
        Line::from(Span::styled(intro, Style::default().fg(Color::DarkGray))),
    ];

    if state.view == MainView::Containers {
        lines.push(Line::default());
        lines.push(Line::from(Span::styled(
            "On the list: s start · t stop · p pause · u resume · K kill · d remove · Planned: r restart",
            Style::default().fg(Color::Rgb(90, 100, 120)),
        )));
    }

    let block = Block::default()
        .borders(Borders::ALL)
        .title(format!(" {title} "))
        .border_style(Style::default().fg(Color::Rgb(80, 100, 130)));

    frame.render_widget(Paragraph::new(lines).block(block), area);
}
