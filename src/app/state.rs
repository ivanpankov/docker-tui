use ratatui::widgets::TableState;

use crate::docker::types::{
    ContainerInspectSnapshot, ContainerRow, ContainerStatsSnapshot, DashboardSnapshot,
    ImageDetailSnapshot, ImageRow, NetworkAttachedContainerRow, NetworkRow,
    VolumeContainerMountRow, VolumeRow,
};
use crate::events::{AppScreen, ContainerDetailTab, ContainerLifecycleAction, MainView};

/// A destructive container action waiting on the user's confirmation. Held instead of being sent
/// straight to the worker so `K` (kill) and `d` (remove) cannot fire on a single keypress.
pub struct PendingContainerAction {
    pub action: ContainerLifecycleAction,
    /// Full engine ID, as required by [`crate::runtime::WorkerCommand::ContainerLifecycle`].
    pub container_id: String,
    /// `<short id> — <names>` for the dialog, captured when the key was pressed so a background
    /// refresh reordering the list cannot change what the dialog claims to act on.
    pub label: String,
}

/// A scroll request from the keyboard, before it is resolved against the current screen. Each
/// scrollable thing decides its own page size, so PageUp/PageDown means "one screenful of
/// whatever is focused" rather than a fixed number of rows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Scroll {
    LineUp,
    LineDown,
    PageUp,
    PageDown,
    Start,
    End,
}

/// Lines a PageUp/PageDown covers in a detail text panel.
const DETAIL_PAGE_LINES: usize = 8;

/// Applies a scroll to a text panel's first-visible-line offset. `usize::MAX` is the renderer's
/// "clamp to the last page" sentinel, so [`Scroll::End`] does not need to know the line count.
fn apply_line_scroll(offset: &mut usize, req: Scroll) {
    *offset = match req {
        Scroll::LineUp => offset.saturating_sub(1),
        Scroll::LineDown => offset.saturating_add(1),
        Scroll::PageUp => offset.saturating_sub(DETAIL_PAGE_LINES),
        Scroll::PageDown => offset.saturating_add(DETAIL_PAGE_LINES),
        Scroll::Start => 0,
        Scroll::End => usize::MAX,
    };
}

/// Scrolls a detail table by whole rows, clamped so the last page stays full.
fn scroll_table(ts: &mut TableState, rows: usize, viewport: usize, req: Scroll) {
    let viewport = viewport.max(1);
    let max_offset = rows.saturating_sub(viewport);
    let cur = ts.offset();
    let next = match req {
        Scroll::LineUp => cur.saturating_sub(1),
        Scroll::LineDown => cur.saturating_add(1),
        Scroll::PageUp => cur.saturating_sub(viewport),
        Scroll::PageDown => cur.saturating_add(viewport),
        Scroll::Start => 0,
        Scroll::End => max_offset,
    };
    *ts.offset_mut() = next.min(max_offset);
}

/// UI and data snapshot for one frame.
pub struct AppState {
    pub view: MainView,
    pub screen: AppScreen,
    /// First visible line index for the Dashboard scroll view.
    pub dashboard_scroll: usize,
    /// First visible line index for the Images detail (three-panel) scroll view.
    pub image_detail_scroll: usize,
    /// First visible line index for the Containers detail (four-panel) scroll view.
    pub container_detail_scroll: usize,
    /// First visible line for the container Logs sub-tab.
    pub container_logs_scroll: usize,
    /// `GET /images/{id}/json` payload for the open image (`None` until loaded).
    pub image_detail: Option<ImageDetailSnapshot>,
    /// Short image ID from the list row for this request (stale-while-revalidate on list refresh).
    pub image_detail_ref: Option<String>,
    pub dashboard: Option<DashboardSnapshot>,
    pub containers: Vec<ContainerRow>,
    pub images: Vec<ImageRow>,
    pub networks: Vec<NetworkRow>,
    pub volumes: Vec<VolumeRow>,
    pub table_state: TableState,
    /// Data rows visible in the last table paint (for PageUp/PageDown step).
    pub table_viewport_rows: usize,
    pub error_banner: Option<String>,
    /// `None` until [`crate::events::DockerEvent::VolumeMountsLoaded`] for the open volume.
    pub volume_mount_users: Option<Vec<VolumeContainerMountRow>>,
    /// Volume name that [`Self::volume_mount_users`] belongs to (for stale-while-revalidate on list refresh).
    pub volume_mount_users_volume: Option<String>,
    /// Scroll state for the "Containers using volume" table (separate from the main list [`Self::table_state`]).
    pub volume_mount_users_table_state: TableState,
    /// Last viewport height (data rows) for that table; used for PageUp/PageDown scroll step.
    pub volume_mount_users_viewport_rows: usize,
    /// Set while a [`crate::runtime::WorkerCommand::RemoveVolume`] is in flight (blocks repeat `d`).
    pub volume_remove_pending: Option<String>,
    /// Set while a [`crate::runtime::WorkerCommand::RemoveImage`] is in flight (blocks repeat `d`).
    pub image_remove_pending: Option<String>,
    /// Set while a container lifecycle command is in flight from the containers list (blocks repeat shortcuts).
    pub container_action_pending: Option<String>,
    /// `d` on image detail opened the delete confirmation dialog (blocks interaction until dismissed).
    pub image_delete_confirm: bool,
    /// `K` or `d` on the containers list opened a confirmation dialog (blocks interaction until
    /// dismissed). `None` when no destructive container action is awaiting confirmation.
    pub container_action_confirm: Option<PendingContainerAction>,
    /// `None` until [`crate::events::DockerEvent::NetworkContainersLoaded`] for the open network (non-system only).
    pub network_containers: Option<Vec<NetworkAttachedContainerRow>>,
    /// Network ID that [`Self::network_containers`] belongs to (stale-while-revalidate on list refresh).
    pub network_containers_network_id: Option<String>,
    /// Scroll state for the "Containers in network" table (separate from the main list [`Self::table_state`]).
    pub network_containers_table_state: TableState,
    /// Last viewport height (data rows) for the containers table; used for PageUp/PageDown scroll step.
    pub network_containers_viewport_rows: usize,
    /// Short container ID for the open container detail (inspect ref).
    pub container_inspect_id: Option<String>,
    /// Result of `docker inspect` for the open container (`None` until loaded).
    pub container_inspect: Option<ContainerInspectSnapshot>,
    /// Pretty-printed full inspect JSON for the Inspect sub-tab (`None` until loaded).
    pub container_inspect_json: Option<String>,
    /// Scroll offset for the Inspect sub-tab JSON view.
    pub container_inspect_json_scroll: usize,
    /// Active section within container detail (`1`–`4`); default is [`ContainerDetailTab::Details`].
    pub container_detail_tab: ContainerDetailTab,
    /// Log text for [`Self::container_logs_for_id`] (`None` while loading).
    pub container_logs: Option<String>,
    /// Container ID the current [`Self::container_logs`] belongs to (`None` if not loaded).
    pub container_logs_for_id: Option<String>,
    /// One-shot stats for [`Self::container_stats_for_id`] (`None` while loading).
    pub container_stats: Option<ContainerStatsSnapshot>,
    /// Container ID for [`Self::container_stats`] (`None` if not loaded).
    pub container_stats_for_id: Option<String>,
    /// Scroll offset for the Stats sub-tab.
    pub container_stats_scroll: usize,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            view: MainView::default(),
            screen: AppScreen::default(),
            dashboard_scroll: 0,
            image_detail_scroll: 0,
            container_detail_scroll: 0,
            container_logs_scroll: 0,
            image_detail: None,
            image_detail_ref: None,
            dashboard: None,
            containers: Vec::new(),
            images: Vec::new(),
            networks: Vec::new(),
            volumes: Vec::new(),
            table_state: TableState::default().with_selected(0),
            table_viewport_rows: 8,
            error_banner: None,
            volume_mount_users: None,
            volume_mount_users_volume: None,
            volume_mount_users_table_state: TableState::default(),
            volume_mount_users_viewport_rows: 8,
            volume_remove_pending: None,
            image_remove_pending: None,
            container_action_pending: None,
            image_delete_confirm: false,
            container_action_confirm: None,
            network_containers: None,
            network_containers_network_id: None,
            network_containers_table_state: TableState::default(),
            network_containers_viewport_rows: 8,
            container_inspect_id: None,
            container_inspect: None,
            container_inspect_json: None,
            container_inspect_json_scroll: 0,
            container_detail_tab: ContainerDetailTab::default(),
            container_logs: None,
            container_logs_for_id: None,
            container_stats: None,
            container_stats_for_id: None,
            container_stats_scroll: 0,
        }
    }

    pub fn selected_len(&self) -> usize {
        match self.view {
            MainView::Dashboard => 0,
            MainView::Containers => self.containers.len(),
            MainView::Images => self.images.len(),
            MainView::Networks => self.networks.len(),
            MainView::Volumes => self.volumes.len(),
        }
    }

    /// Call after switching tabs: return to list, scroll to top, selection to first row.
    /// Call after switching tabs: return to list, scroll to top, selection to first row.
    pub fn reset_tab_scroll(&mut self) {
        self.close_detail();
        self.dashboard_scroll = 0;
        self.container_action_pending = None;
        *self.table_state.offset_mut() = 0;
        self.table_state
            .select((self.selected_len() > 0).then_some(0));
    }

    /// Resolves a scroll key against whatever the current screen actually scrolls: a detail text
    /// panel, a detail table, the dashboard, or the list selection. Previously each of the six
    /// keys re-derived this with its own copy of the same view/tab ladder.
    pub fn scroll(&mut self, req: Scroll) {
        if self.screen == AppScreen::Detail {
            self.scroll_detail(req);
        } else if self.view == MainView::Dashboard {
            apply_line_scroll(&mut self.dashboard_scroll, req);
        } else {
            self.move_selection(req);
        }
    }

    fn scroll_detail(&mut self, req: Scroll) {
        match self.view {
            // Detail tables scroll by whole rows and clamp to their own length.
            MainView::Networks => {
                if let Some(rows) = self.network_containers.as_ref().map(Vec::len) {
                    let viewport = self.network_containers_viewport_rows;
                    scroll_table(
                        &mut self.network_containers_table_state,
                        rows,
                        viewport,
                        req,
                    );
                }
            }
            MainView::Volumes => {
                if let Some(rows) = self.volume_mount_users.as_ref().map(Vec::len) {
                    let viewport = self.volume_mount_users_viewport_rows;
                    scroll_table(
                        &mut self.volume_mount_users_table_state,
                        rows,
                        viewport,
                        req,
                    );
                }
            }
            MainView::Images => apply_line_scroll(&mut self.image_detail_scroll, req),
            MainView::Containers => {
                let offset = match self.container_detail_tab {
                    ContainerDetailTab::Details => &mut self.container_detail_scroll,
                    ContainerDetailTab::Logs => &mut self.container_logs_scroll,
                    ContainerDetailTab::Inspect => &mut self.container_inspect_json_scroll,
                    ContainerDetailTab::Stats => &mut self.container_stats_scroll,
                };
                apply_line_scroll(offset, req);
            }
            // The dashboard has no detail screen.
            MainView::Dashboard => {}
        }
    }

    fn move_selection(&mut self, req: Scroll) {
        let len = self.selected_len();
        if len == 0 {
            self.table_state.select(None);
            return;
        }
        let last = len - 1;
        let page = self.table_viewport_rows.max(1);
        let i = self.table_state.selected().unwrap_or(0);
        let next = match req {
            Scroll::LineUp => i.saturating_sub(1),
            Scroll::LineDown => i.saturating_add(1),
            Scroll::PageUp => i.saturating_sub(page),
            Scroll::PageDown => i.saturating_add(page),
            Scroll::Start => 0,
            Scroll::End => last,
        };
        self.table_state.select(Some(next.min(last)));
    }

    pub fn clamp_selection(&mut self) {
        let len = self.selected_len();
        if len == 0 {
            self.table_state.select(None);
            return;
        }
        let i = self.table_state.selected().unwrap_or(0).min(len - 1);
        self.table_state.select(Some(i));
    }

    /// Human-readable label for the current selection (detail header); empty if none.
    pub fn detail_selection_label(&self) -> String {
        let Some(i) = self.table_state.selected() else {
            return "—".into();
        };
        match self.view {
            MainView::Dashboard => String::new(),
            MainView::Containers => self
                .containers
                .get(i)
                .map(|c| format!("{} — {}", c.id, c.names))
                .unwrap_or_else(|| "—".into()),
            MainView::Images => self
                .images
                .get(i)
                .map(|im| format!("{} — {}", im.id, im.tag))
                .unwrap_or_else(|| "—".into()),
            MainView::Networks => self
                .networks
                .get(i)
                .map(|n| {
                    let short: String = n.id.chars().take(12).collect();
                    format!("{short} — {}", n.name)
                })
                .unwrap_or_else(|| "—".into()),
            MainView::Volumes => self
                .volumes
                .get(i)
                .map(|v| v.name.clone())
                .unwrap_or_else(|| "—".into()),
        }
    }

    pub fn close_detail(&mut self) {
        self.screen = AppScreen::List;
        self.clear_detail_state();
    }

    /// Drops everything owned by a detail screen. Both [`Self::close_detail`] and
    /// [`Self::reset_tab_scroll`] funnel through here, so a newly added detail field cannot leak
    /// into the next screen by being cleared in one path but forgotten in the other.
    fn clear_detail_state(&mut self) {
        self.image_detail_scroll = 0;
        self.image_detail = None;
        self.image_detail_ref = None;
        self.image_delete_confirm = false;
        self.container_action_confirm = None;

        self.volume_mount_users = None;
        self.volume_mount_users_volume = None;
        self.volume_mount_users_table_state = TableState::default();

        self.network_containers = None;
        self.network_containers_network_id = None;
        self.network_containers_table_state = TableState::default();

        self.container_detail_scroll = 0;
        self.container_detail_tab = ContainerDetailTab::default();
        self.container_inspect_id = None;
        self.container_inspect = None;
        self.container_inspect_json = None;
        self.container_inspect_json_scroll = 0;
        self.container_logs = None;
        self.container_logs_for_id = None;
        self.container_logs_scroll = 0;
        self.container_stats = None;
        self.container_stats_for_id = None;
        self.container_stats_scroll = 0;
    }

    /// Opens detail when on a resource tab with a selected row. Returns false if nothing opened.
    pub fn open_detail(&mut self) -> bool {
        if self.view == MainView::Dashboard || self.selected_len() == 0 {
            return false;
        }
        self.screen = AppScreen::Detail;
        true
    }

    /// Whether `d` may remove the open volume: only when mounts are loaded and no container uses it.
    pub fn volume_delete_enabled(&self) -> bool {
        if self.volume_remove_pending.is_some() {
            return false;
        }
        if self.screen != AppScreen::Detail || self.view != MainView::Volumes {
            return true;
        }
        match &self.volume_mount_users {
            None => false,
            Some(rows) => rows.is_empty(),
        }
    }

    /// Whether `d` may remove the open image: only after inspect has loaded.
    pub fn image_delete_enabled(&self) -> bool {
        if self.image_remove_pending.is_some() || self.image_delete_confirm {
            return false;
        }
        if self.screen != AppScreen::Detail || self.view != MainView::Images {
            return true;
        }
        self.image_detail.is_some()
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docker::types::{NetworkAttachedContainerRow, VolumeRow};

    fn volume(name: &str) -> VolumeRow {
        VolumeRow {
            name: name.into(),
            driver: "local".into(),
            mountpoint: "/x".into(),
            stack: "—".into(),
            created: "—".into(),
            labels: "—".into(),
            unused: false,
        }
    }

    fn list_of(n: usize) -> AppState {
        let mut state = AppState::new();
        state.view = MainView::Volumes;
        state.screen = AppScreen::List;
        state.volumes = (0..n).map(|i| volume(&format!("v{i}"))).collect();
        state.table_viewport_rows = 4;
        state.table_state.select(Some(0));
        state
    }

    #[test]
    fn list_selection_moves_by_line_and_clamps_at_both_ends() {
        let mut state = list_of(3);

        state.scroll(Scroll::LineUp);
        assert_eq!(state.table_state.selected(), Some(0), "clamps at the top");

        state.scroll(Scroll::LineDown);
        state.scroll(Scroll::LineDown);
        assert_eq!(state.table_state.selected(), Some(2));
        state.scroll(Scroll::LineDown);
        assert_eq!(
            state.table_state.selected(),
            Some(2),
            "clamps at the bottom"
        );
    }

    #[test]
    fn list_selection_pages_by_viewport_height() {
        let mut state = list_of(20);

        state.scroll(Scroll::PageDown);
        assert_eq!(
            state.table_state.selected(),
            Some(4),
            "one viewport of 4 rows"
        );
        state.scroll(Scroll::PageUp);
        assert_eq!(state.table_state.selected(), Some(0));
    }

    #[test]
    fn list_start_and_end_jump_to_the_extremes() {
        let mut state = list_of(20);

        state.scroll(Scroll::End);
        assert_eq!(state.table_state.selected(), Some(19));
        state.scroll(Scroll::Start);
        assert_eq!(state.table_state.selected(), Some(0));
    }

    #[test]
    fn scrolling_an_empty_list_clears_the_selection() {
        let mut state = list_of(0);
        for req in [Scroll::LineDown, Scroll::PageDown, Scroll::End] {
            state.scroll(req);
            assert_eq!(state.table_state.selected(), None, "{req:?}");
        }
    }

    #[test]
    fn the_dashboard_scrolls_its_text_instead_of_a_selection() {
        let mut state = AppState::new();
        state.view = MainView::Dashboard;
        state.screen = AppScreen::List;

        state.scroll(Scroll::LineDown);
        assert_eq!(state.dashboard_scroll, 1);
        state.scroll(Scroll::PageDown);
        assert_eq!(state.dashboard_scroll, 1 + DETAIL_PAGE_LINES);
        state.scroll(Scroll::Start);
        assert_eq!(state.dashboard_scroll, 0);
        state.scroll(Scroll::LineUp);
        assert_eq!(state.dashboard_scroll, 0, "saturates at the top");
        state.scroll(Scroll::End);
        assert_eq!(
            state.dashboard_scroll,
            usize::MAX,
            "renderer clamps the sentinel"
        );
    }

    #[test]
    fn container_detail_scrolls_the_offset_of_the_open_sub_tab() {
        let mut state = AppState::new();
        state.view = MainView::Containers;
        state.screen = AppScreen::Detail;

        for (tab, get) in [
            (
                ContainerDetailTab::Details,
                (|s: &AppState| s.container_detail_scroll) as fn(&AppState) -> usize,
            ),
            (ContainerDetailTab::Logs, |s| s.container_logs_scroll),
            (ContainerDetailTab::Inspect, |s| {
                s.container_inspect_json_scroll
            }),
            (ContainerDetailTab::Stats, |s| s.container_stats_scroll),
        ] {
            state.container_detail_tab = tab;
            state.container_detail_scroll = 0;
            state.container_logs_scroll = 0;
            state.container_inspect_json_scroll = 0;
            state.container_stats_scroll = 0;

            state.scroll(Scroll::LineDown);

            assert_eq!(get(&state), 1, "{tab:?} advanced");
            let others = state.container_detail_scroll
                + state.container_logs_scroll
                + state.container_inspect_json_scroll
                + state.container_stats_scroll;
            assert_eq!(others, 1, "{tab:?} moved only its own offset");
        }
    }

    #[test]
    fn image_detail_scrolls_its_own_offset() {
        let mut state = AppState::new();
        state.view = MainView::Images;
        state.screen = AppScreen::Detail;

        state.scroll(Scroll::PageDown);
        assert_eq!(state.image_detail_scroll, DETAIL_PAGE_LINES);
    }

    #[test]
    fn detail_tables_scroll_by_rows_and_keep_the_last_page_full() {
        let mut state = AppState::new();
        state.view = MainView::Networks;
        state.screen = AppScreen::Detail;
        state.network_containers_viewport_rows = 3;
        state.network_containers = Some(
            (0..10)
                .map(|i| NetworkAttachedContainerRow {
                    container_name: format!("c{i}"),
                    ipv4_address: "—".into(),
                    ipv6_address: "—".into(),
                    mac_address: "—".into(),
                })
                .collect(),
        );

        state.scroll(Scroll::LineDown);
        assert_eq!(state.network_containers_table_state.offset(), 1);

        state.scroll(Scroll::PageDown);
        assert_eq!(
            state.network_containers_table_state.offset(),
            4,
            "one viewport of 3"
        );

        state.scroll(Scroll::End);
        assert_eq!(
            state.network_containers_table_state.offset(),
            7,
            "10 rows minus a 3-row viewport"
        );

        state.scroll(Scroll::LineDown);
        assert_eq!(state.network_containers_table_state.offset(), 7, "clamped");

        state.scroll(Scroll::Start);
        assert_eq!(state.network_containers_table_state.offset(), 0);
    }

    #[test]
    fn scrolling_a_detail_table_that_has_not_loaded_is_a_no_op() {
        let mut state = AppState::new();
        state.view = MainView::Volumes;
        state.screen = AppScreen::Detail;
        state.volume_mount_users = None;

        state.scroll(Scroll::PageDown);
        assert_eq!(state.volume_mount_users_table_state.offset(), 0);

        state.volume_mount_users = Some(vec![]);
        state.scroll(Scroll::PageDown);
        assert_eq!(
            state.volume_mount_users_table_state.offset(),
            0,
            "no rows to show"
        );
    }

    #[test]
    fn closing_detail_clears_every_detail_field() {
        let mut state = list_of(3);
        state.screen = AppScreen::Detail;
        state.image_detail_scroll = 7;
        state.image_detail_ref = Some("alpine".into());
        state.image_delete_confirm = true;
        state.container_inspect_id = Some("abc".into());
        state.container_inspect_json = Some("{}".into());
        state.container_logs = Some("log".into());
        state.container_logs_for_id = Some("abc".into());
        state.container_stats_scroll = 4;
        state.container_detail_tab = ContainerDetailTab::Stats;
        state.volume_mount_users = Some(vec![]);
        state.network_containers = Some(vec![]);

        state.close_detail();

        assert_eq!(state.screen, AppScreen::List);
        assert_eq!(state.image_detail_scroll, 0);
        assert!(state.image_detail_ref.is_none());
        assert!(!state.image_delete_confirm);
        assert!(state.container_inspect_id.is_none());
        assert!(state.container_inspect_json.is_none());
        assert!(state.container_logs.is_none());
        assert!(state.container_logs_for_id.is_none());
        assert_eq!(state.container_stats_scroll, 0);
        assert_eq!(state.container_detail_tab, ContainerDetailTab::Details);
        assert!(state.volume_mount_users.is_none());
        assert!(state.network_containers.is_none());
    }

    #[test]
    fn switching_tabs_also_resets_the_list_position_and_pending_action() {
        let mut state = list_of(10);
        state.screen = AppScreen::Detail;
        state.dashboard_scroll = 5;
        state.container_action_pending = Some("abc".into());
        state.scroll(Scroll::End);
        *state.table_state.offset_mut() = 6;

        state.reset_tab_scroll();

        assert_eq!(state.screen, AppScreen::List, "returns to the list");
        assert_eq!(state.dashboard_scroll, 0);
        assert!(state.container_action_pending.is_none());
        assert_eq!(state.table_state.offset(), 0);
        assert_eq!(state.table_state.selected(), Some(0));
    }

    #[test]
    fn switching_to_an_empty_tab_selects_nothing() {
        let mut state = list_of(0);
        state.reset_tab_scroll();
        assert_eq!(state.table_state.selected(), None);
    }
}
