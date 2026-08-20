mod state;

pub use state::{AppState, PendingContainerAction};

use std::io::stdout;

use anyhow::{Context, Result};
use crossterm::{
    cursor::Show,
    event::{Event, KeyCode, KeyEvent, KeyEventKind},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend, widgets::TableState};
use tokio::sync::mpsc;

use crate::docker::types::{ContainerInspectSnapshot, ContainerStatsSnapshot};
use crate::docker::DockerClient;
use crate::events::{AppEvent, AppScreen, ContainerDetailTab, DockerEvent, MainView};
use crate::runtime::{
    ContainerLifecycleAction, WorkerCommand, spawn_docker_worker, spawn_input_forwarder,
};
use crate::ui;

/// Undoes the terminal setup performed by [`run`]. Idempotent and infallible by design: it also
/// runs from the panic hook, where there is nothing useful to do about a second failure.
fn restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(stdout(), LeaveAlternateScreen, Show);
}

/// Restores the terminal before the default hook prints. Without this, a panic anywhere in the
/// draw path leaves the user in raw mode on the alternate screen: the backtrace is painted onto a
/// buffer that is discarded on exit, and the shell comes back with no echo.
fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        default_hook(info);
    }));
}

/// Entry point: terminal setup, channels, background tasks, and the main event loop.
pub async fn run() -> Result<()> {
    let docker = DockerClient::connect().context("connect to the Docker endpoint")?;
    docker
        .ping()
        .await
        .with_context(|| format!("reach the Docker endpoint at {}", docker.endpoint()))?;

    install_panic_hook();
    enable_raw_mode().context("enable raw mode")?;
    let mut stdout = stdout();
    execute!(stdout, EnterAlternateScreen).context("enter alternate screen")?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend).context("create terminal")?;

    let (app_tx, mut app_rx) = tokio::sync::mpsc::unbounded_channel::<AppEvent>();
    let (worker_cmd_tx, worker_cmd_rx) = mpsc::channel::<WorkerCommand>(8);

    spawn_input_forwarder(app_tx.clone());
    let _worker = spawn_docker_worker(docker, app_tx.clone(), worker_cmd_rx);

    let mut state = AppState::new();

    let result: Result<()> = loop {
        terminal
            .draw(|f| ui::draw(f, &mut state))
            .context("draw frame")?;

        // Block for one event, then drain whatever else is already queued before painting again.
        // A refresh pushes five events (dashboard plus four lists) in a burst; handling them one
        // repaint at a time meant five full redraws for a single poll, and any key held down
        // repainted per keystroke.
        let Some(event) = app_rx.recv().await else {
            break Ok(()); // every sender dropped: nothing can arrive again
        };
        let mut events = vec![event];
        while let Ok(next) = app_rx.try_recv() {
            events.push(next);
        }

        let mut quit = false;
        for event in events {
            if let LoopCtl::Quit = handle_app_event(event, &mut state, &worker_cmd_tx) {
                quit = true;
                break;
            }
        }
        if quit {
            break Ok(());
        }
    };

    restore_terminal();

    result
}

enum LoopCtl {
    Continue,
    Quit,
}

fn selected_container_id(state: &AppState) -> Option<String> {
    let i = state.table_state.selected()?;
    state.containers.get(i).map(|c| c.id.clone())
}

/// Containers-list shortcut. Recoverable actions go straight to the worker; destructive ones
/// ([`ContainerLifecycleAction::needs_confirmation`]) only arm a confirmation dialog, so no single
/// keypress can kill or delete a container.
fn request_container_lifecycle(
    state: &mut AppState,
    worker_cmd_tx: &mpsc::Sender<WorkerCommand>,
    action: ContainerLifecycleAction,
) {
    if state.screen != AppScreen::List || state.view != MainView::Containers {
        return;
    }
    if state.container_action_pending.is_some() || state.container_action_confirm.is_some() {
        return;
    }
    let Some(c) = state
        .table_state
        .selected()
        .and_then(|i| state.containers.get(i))
    else {
        return;
    };
    let container_id = c.full_id.clone();
    if action.needs_confirmation() {
        state.container_action_confirm = Some(PendingContainerAction {
            action,
            container_id,
            label: format!("{} — {}", c.id, c.names),
        });
        return;
    }
    dispatch_container_lifecycle(state, worker_cmd_tx, action, container_id);
}

/// Sends the command and arms the in-flight guard, so a repeated keypress cannot queue a second
/// one. The guard is released by [`DockerEvent::ContainerLifecycleFinished`], which the worker
/// emits on both the success and the failure path.
fn dispatch_container_lifecycle(
    state: &mut AppState,
    worker_cmd_tx: &mpsc::Sender<WorkerCommand>,
    action: ContainerLifecycleAction,
    container_id: String,
) {
    if worker_cmd_tx
        .try_send(WorkerCommand::ContainerLifecycle {
            container_id: container_id.clone(),
            action,
        })
        .is_ok()
    {
        state.container_action_pending = Some(container_id);
    }
}

fn request_container_logs(
    state: &mut AppState,
    worker_cmd_tx: &mpsc::Sender<WorkerCommand>,
    force: bool,
) {
    if state.screen != AppScreen::Detail || state.view != MainView::Containers {
        return;
    }
    let Some(id) = selected_container_id(state) else {
        return;
    };
    if !force {
        if state.container_logs_for_id.as_deref() == Some(id.as_str())
            && state.container_logs.is_some()
        {
            return;
        }
    }
    state.container_logs = None;
    state.container_logs_for_id = None;
    let _ = worker_cmd_tx.try_send(WorkerCommand::FetchContainerLogs { container_id: id });
}

fn request_container_stats(
    state: &mut AppState,
    worker_cmd_tx: &mpsc::Sender<WorkerCommand>,
    force: bool,
) {
    if state.screen != AppScreen::Detail || state.view != MainView::Containers {
        return;
    }
    let Some(id) = selected_container_id(state) else {
        return;
    };
    if !force {
        if state.container_stats_for_id.as_deref() == Some(id.as_str())
            && state.container_stats.is_some()
        {
            return;
        }
    }
    state.container_stats = None;
    state.container_stats_for_id = None;
    let _ = worker_cmd_tx.try_send(WorkerCommand::FetchContainerStats { container_id: id });
}

/// How a confirmation dialog reads a keypress. Shared by every dialog so the answer keys stay the
/// same wherever one appears.
enum ConfirmKey {
    Accept,
    Reject,
    Ignore,
}

fn classify_confirm_key(key: KeyEvent) -> ConfirmKey {
    match key.code {
        KeyCode::Enter | KeyCode::Char('y' | 'Y') => ConfirmKey::Accept,
        KeyCode::Esc | KeyCode::Char('n' | 'N' | 'q' | 'Q') => ConfirmKey::Reject,
        _ => ConfirmKey::Ignore,
    }
}

fn handle_image_delete_confirm_key(
    key: KeyEvent,
    state: &mut AppState,
    worker_cmd_tx: &mpsc::Sender<WorkerCommand>,
) -> LoopCtl {
    match classify_confirm_key(key) {
        ConfirmKey::Reject => state.image_delete_confirm = false,
        ConfirmKey::Accept => {
            if let Some(id) = state.image_detail_ref.clone()
                && worker_cmd_tx
                    .try_send(WorkerCommand::RemoveImage {
                        image_ref: id.clone(),
                    })
                    .is_ok()
            {
                state.image_remove_pending = Some(id);
                state.image_delete_confirm = false;
            }
        }
        ConfirmKey::Ignore => {}
    }
    LoopCtl::Continue
}

fn handle_container_action_confirm_key(
    key: KeyEvent,
    state: &mut AppState,
    worker_cmd_tx: &mpsc::Sender<WorkerCommand>,
) -> LoopCtl {
    match classify_confirm_key(key) {
        ConfirmKey::Reject => state.container_action_confirm = None,
        ConfirmKey::Accept => {
            if let Some(pending) = state.container_action_confirm.take() {
                dispatch_container_lifecycle(
                    state,
                    worker_cmd_tx,
                    pending.action,
                    pending.container_id,
                );
            }
        }
        ConfirmKey::Ignore => {}
    }
    LoopCtl::Continue
}

fn handle_app_event(
    event: AppEvent,
    state: &mut AppState,
    worker_cmd_tx: &mpsc::Sender<WorkerCommand>,
) -> LoopCtl {
    match event {
        AppEvent::Terminal(ev) => handle_terminal(ev, state, worker_cmd_tx),
        AppEvent::Docker(ev) => {
            match ev {
                DockerEvent::DashboardLoaded(snapshot) => {
                    state.dashboard = Some(snapshot);
                }
                DockerEvent::ContainersLoaded(rows) => {
                    state.containers = rows;
                    state.clamp_selection();
                    if state.screen == AppScreen::Detail && state.view == MainView::Containers {
                        if let Some(i) = state.table_state.selected() {
                            if let Some(c) = state.containers.get(i) {
                                let same = state.container_inspect_id.as_deref()
                                    == Some(c.id.as_str());
                                if !same {
                                    state.container_inspect = None;
                                    state.container_inspect_json = None;
                                    state.container_inspect_json_scroll = 0;
                                    state.container_logs = None;
                                    state.container_logs_for_id = None;
                                    state.container_logs_scroll = 0;
                                    state.container_stats = None;
                                    state.container_stats_for_id = None;
                                    state.container_stats_scroll = 0;
                                }
                                state.container_inspect_id = Some(c.id.clone());
                                let _ = worker_cmd_tx.try_send(WorkerCommand::FetchContainerInspect {
                                    container_id: c.id.clone(),
                                });
                            }
                        }
                    }
                }
                DockerEvent::ContainerInspectLoaded {
                    container_id,
                    detail,
                    inspect_json,
                } => {
                    if state.screen == AppScreen::Detail && state.view == MainView::Containers {
                        if state.container_inspect_id.as_deref() == Some(container_id.as_str()) {
                            state.container_inspect = Some(detail);
                            state.container_inspect_json = Some(inspect_json);
                            state.container_inspect_json_scroll = 0;
                        }
                    }
                }
                DockerEvent::ContainerLogsLoaded { container_id, text } => {
                    if state.screen == AppScreen::Detail && state.view == MainView::Containers {
                        if state.container_inspect_id.as_deref() == Some(container_id.as_str()) {
                            state.container_logs = Some(text);
                            state.container_logs_for_id = Some(container_id);
                            state.container_logs_scroll = usize::MAX;
                        }
                    }
                }
                DockerEvent::ContainerStatsLoaded { container_id, stats } => {
                    if state.screen == AppScreen::Detail && state.view == MainView::Containers {
                        if state.container_inspect_id.as_deref() == Some(container_id.as_str()) {
                            state.container_stats = Some(stats);
                            state.container_stats_for_id = Some(container_id);
                            state.container_stats_scroll = 0;
                        }
                    }
                }
                DockerEvent::ImagesLoaded(rows) => {
                    state.images = rows;
                    state.clamp_selection();
                    if state.screen == AppScreen::Detail && state.view == MainView::Images {
                        if let Some(i) = state.table_state.selected() {
                            if let Some(im) = state.images.get(i) {
                                let same =
                                    state.image_detail_ref.as_deref() == Some(im.docker_ref());
                                if !same {
                                    state.image_detail = None;
                                }
                                let image_ref = im.docker_ref().to_string();
                                state.image_detail_ref = Some(image_ref.clone());
                                let _ = worker_cmd_tx
                                    .try_send(WorkerCommand::FetchImageInspect { image_ref });
                            }
                        }
                    }
                }
                DockerEvent::ImageInspectLoaded { image_ref, detail } => {
                    if state.screen == AppScreen::Detail && state.view == MainView::Images {
                        if state.image_detail_ref.as_deref() == Some(image_ref.as_str()) {
                            state.image_detail = Some(detail);
                        }
                    }
                }
                DockerEvent::NetworksLoaded(rows) => {
                    state.networks = rows;
                    state.clamp_selection();
                    if state.screen == AppScreen::Detail && state.view == MainView::Networks {
                        if let Some(i) = state.table_state.selected() {
                            if let Some(net) = state.networks.get(i) {
                                if net.is_system {
                                    state.network_containers = None;
                                    state.network_containers_network_id = None;
                                    state.network_containers_table_state = TableState::default();
                                } else {
                                    let same = state.network_containers_network_id.as_deref()
                                        == Some(net.id.as_str());
                                    if !same {
                                        state.network_containers = None;
                                        state.network_containers_network_id = None;
                                        state.network_containers_table_state =
                                            TableState::default();
                                    }
                                    let _ = worker_cmd_tx.try_send(
                                        WorkerCommand::FetchNetworkContainers {
                                            network_id: net.id.clone(),
                                        },
                                    );
                                }
                            }
                        }
                    }
                }
                DockerEvent::NetworkContainersLoaded { network_id, rows } => {
                    if state.screen == AppScreen::Detail && state.view == MainView::Networks {
                        if let Some(i) = state.table_state.selected() {
                            if state.networks.get(i).map(|n| n.id.as_str())
                                == Some(network_id.as_str())
                            {
                                state.network_containers = Some(rows);
                                state.network_containers_network_id = Some(network_id);
                                state.network_containers_table_state = TableState::default();
                            }
                        }
                    }
                }
                DockerEvent::VolumesLoaded(rows) => {
                    state.volumes = rows;
                    state.clamp_selection();
                    if state.screen == AppScreen::Detail && state.view == MainView::Volumes {
                        if let Some(i) = state.table_state.selected() {
                            if let Some(name) = state.volumes.get(i).map(|v| v.name.clone()) {
                                let same_volume = state.volume_mount_users_volume.as_deref()
                                    == Some(name.as_str());
                                if !same_volume {
                                    state.volume_mount_users = None;
                                    state.volume_mount_users_volume = None;
                                    state.volume_mount_users_table_state = TableState::default();
                                }
                                let _ = worker_cmd_tx.try_send(WorkerCommand::FetchVolumeMounts {
                                    volume_name: name,
                                });
                            }
                        }
                    }
                }
                DockerEvent::VolumeMountsLoaded { volume_name, rows } => {
                    if state.screen == AppScreen::Detail && state.view == MainView::Volumes {
                        if let Some(i) = state.table_state.selected() {
                            if state.volumes.get(i).map(|v| v.name.as_str())
                                == Some(volume_name.as_str())
                            {
                                state.volume_mount_users = Some(rows);
                                state.volume_mount_users_volume = Some(volume_name);
                                state.volume_mount_users_table_state = TableState::default();
                            }
                        }
                    }
                }
                DockerEvent::VolumeRemoved { .. } => {
                    state.volume_remove_pending = None;
                    if state.screen == AppScreen::Detail && state.view == MainView::Volumes {
                        state.close_detail();
                    }
                }
                DockerEvent::ImageRemoved { .. } => {
                    state.image_remove_pending = None;
                    if state.screen == AppScreen::Detail && state.view == MainView::Images {
                        state.close_detail();
                    }
                }
                DockerEvent::ContainerLifecycleFinished => {
                    state.container_action_pending = None;
                }
                DockerEvent::OperationFailed { context, message } => {
                    // The lifecycle guard is released only by ContainerLifecycleFinished, which
                    // the worker sends on every exit path. Clearing it here would let an unrelated
                    // failing poll unlock the shortcuts while a command is still in flight.
                    state.error_banner = Some(format!("{context}: {message}"));
                    if context == "inspect container"
                        && state.screen == AppScreen::Detail
                        && state.view == MainView::Containers
                    {
                        state.container_inspect = Some(ContainerInspectSnapshot {
                            started_at: "—".into(),
                            published_ports: "—".into(),
                            mounts: vec![],
                            networks: vec![],
                        });
                        state.container_inspect_json =
                            Some(format!("Could not load inspect JSON: {message}"));
                    }
                    if context == "container logs"
                        && state.screen == AppScreen::Detail
                        && state.view == MainView::Containers
                    {
                        state.container_logs = Some(format!("Could not load logs: {message}"));
                        state.container_logs_for_id = state.container_inspect_id.clone();
                    }
                    if context == "container stats"
                        && state.screen == AppScreen::Detail
                        && state.view == MainView::Containers
                    {
                        state.container_stats = Some(ContainerStatsSnapshot {
                            lines: vec![format!("Could not load stats: {message}")],
                        });
                        state.container_stats_for_id = state.container_inspect_id.clone();
                    }
                    if matches!(
                        context.as_str(),
                        "remove volume" | "list volumes after remove"
                    ) {
                        state.volume_remove_pending = None;
                    }
                    if matches!(
                        context.as_str(),
                        "remove image" | "list images after remove"
                    ) {
                        state.image_remove_pending = None;
                    }
                }
            }
            LoopCtl::Continue
        }
    }
}

fn handle_terminal(
    ev: Event,
    state: &mut AppState,
    worker_cmd_tx: &mpsc::Sender<WorkerCommand>,
) -> LoopCtl {
    match ev {
        Event::Key(key) if key.kind == KeyEventKind::Press => {
            if state.image_delete_confirm {
                return handle_image_delete_confirm_key(key, state, worker_cmd_tx);
            }
            if state.container_action_confirm.is_some() {
                return handle_container_action_confirm_key(key, state, worker_cmd_tx);
            }
            // Quit from the main list even when the error popup is visible (otherwise q/Esc only
            // dismiss the modal and a failing background refresh can immediately show it again).
            if state.screen == AppScreen::List {
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
                        return LoopCtl::Quit;
                    }
                    _ => {}
                }
            }
            if state.error_banner.is_some() {
                match key.code {
                    KeyCode::Esc | KeyCode::Enter | KeyCode::Char(' ') => {
                        state.error_banner = None;
                    }
                    KeyCode::Char('q') | KeyCode::Char('Q') => {
                        state.error_banner = None;
                    }
                    _ => {}
                }
                return LoopCtl::Continue;
            }
            match key.code {
                KeyCode::Esc => {
                    if state.screen == AppScreen::Detail {
                        state.close_detail();
                    }
                }
                KeyCode::Char('q') | KeyCode::Char('Q') => {
                    if state.screen == AppScreen::Detail {
                        state.close_detail();
                    } else {
                        return LoopCtl::Quit;
                    }
                }
                KeyCode::Char('1') => {
                    if state.screen == AppScreen::Detail && state.view == MainView::Containers {
                        state.container_detail_tab = ContainerDetailTab::Details;
                    } else if state.screen == AppScreen::List {
                        let next = MainView::Dashboard;
                        if state.view != next {
                            state.view = next;
                            state.reset_tab_scroll();
                        }
                    }
                }
                KeyCode::Char('2') => {
                    if state.screen == AppScreen::Detail && state.view == MainView::Containers {
                        state.container_detail_tab = ContainerDetailTab::Logs;
                        request_container_logs(state, worker_cmd_tx, false);
                    } else if state.screen == AppScreen::List {
                        let next = MainView::Containers;
                        if state.view != next {
                            state.view = next;
                            state.reset_tab_scroll();
                        }
                    }
                }
                KeyCode::Char('3') => {
                    if state.screen == AppScreen::Detail && state.view == MainView::Containers {
                        state.container_detail_tab = ContainerDetailTab::Inspect;
                    } else if state.screen == AppScreen::List {
                        let next = MainView::Images;
                        if state.view != next {
                            state.view = next;
                            state.reset_tab_scroll();
                        }
                    }
                }
                KeyCode::Char('4') => {
                    if state.screen == AppScreen::Detail && state.view == MainView::Containers {
                        state.container_detail_tab = ContainerDetailTab::Stats;
                        request_container_stats(state, worker_cmd_tx, false);
                    } else if state.screen == AppScreen::List {
                        let next = MainView::Networks;
                        if state.view != next {
                            state.view = next;
                            state.reset_tab_scroll();
                        }
                    }
                }
                KeyCode::Char('5') => {
                    if state.screen == AppScreen::List {
                        let next = MainView::Volumes;
                        if state.view != next {
                            state.view = next;
                            state.reset_tab_scroll();
                        }
                    }
                }
                KeyCode::Char('s')
                    if state.screen == AppScreen::List && state.view == MainView::Containers =>
                {
                    request_container_lifecycle(
                        state,
                        worker_cmd_tx,
                        ContainerLifecycleAction::Start,
                    );
                }
                KeyCode::Char('t')
                    if state.screen == AppScreen::List && state.view == MainView::Containers =>
                {
                    request_container_lifecycle(
                        state,
                        worker_cmd_tx,
                        ContainerLifecycleAction::Stop,
                    );
                }
                KeyCode::Char('p')
                    if state.screen == AppScreen::List && state.view == MainView::Containers =>
                {
                    request_container_lifecycle(
                        state,
                        worker_cmd_tx,
                        ContainerLifecycleAction::Pause,
                    );
                }
                KeyCode::Char('u')
                    if state.screen == AppScreen::List && state.view == MainView::Containers =>
                {
                    request_container_lifecycle(
                        state,
                        worker_cmd_tx,
                        ContainerLifecycleAction::Unpause,
                    );
                }
                // Shift-K, not `k`: plain `k` is vim-style Up and must never be destructive.
                KeyCode::Char('K')
                    if state.screen == AppScreen::List && state.view == MainView::Containers =>
                {
                    request_container_lifecycle(
                        state,
                        worker_cmd_tx,
                        ContainerLifecycleAction::Kill,
                    );
                }
                KeyCode::Char('d')
                    if state.screen == AppScreen::List && state.view == MainView::Containers =>
                {
                    request_container_lifecycle(
                        state,
                        worker_cmd_tx,
                        ContainerLifecycleAction::Remove,
                    );
                }
                KeyCode::Tab => {
                    if state.screen == AppScreen::List {
                        state.view = match state.view {
                            MainView::Dashboard => MainView::Containers,
                            MainView::Containers => MainView::Images,
                            MainView::Images => MainView::Networks,
                            MainView::Networks => MainView::Volumes,
                            MainView::Volumes => MainView::Dashboard,
                        };
                        state.reset_tab_scroll();
                    }
                }
                KeyCode::Enter => {
                    if state.screen != AppScreen::List {
                        return LoopCtl::Continue;
                    }
                    if state.view == MainView::Volumes {
                        if let Some(i) = state.table_state.selected() {
                            if let Some(name) = state.volumes.get(i).map(|v| v.name.clone()) {
                                if state.open_detail() {
                                    state.volume_mount_users = None;
                                    state.volume_mount_users_volume = None;
                                    state.volume_mount_users_table_state = TableState::default();
                                    let _ =
                                        worker_cmd_tx.try_send(WorkerCommand::FetchVolumeMounts {
                                            volume_name: name,
                                        });
                                }
                            }
                        }
                    } else if state.view == MainView::Networks {
                        if let Some(i) = state.table_state.selected() {
                            if let Some(net) = state.networks.get(i) {
                                let network_id = net.id.clone();
                                let is_system = net.is_system;
                                if state.open_detail() {
                                    if !is_system {
                                        state.network_containers = None;
                                        state.network_containers_network_id = None;
                                        state.network_containers_table_state =
                                            TableState::default();
                                        let _ = worker_cmd_tx.try_send(
                                            WorkerCommand::FetchNetworkContainers { network_id },
                                        );
                                    }
                                }
                            }
                        }
                    } else if state.view == MainView::Images {
                        if let Some(i) = state.table_state.selected() {
                            let image_ref = state
                                .images
                                .get(i)
                                .map(|im| im.docker_ref().to_string());
                            if let Some(image_ref) = image_ref {
                                state.image_detail_scroll = 0;
                                state.image_detail = None;
                                state.image_detail_ref = Some(image_ref.clone());
                                if state.open_detail() {
                                    let _ = worker_cmd_tx
                                        .try_send(WorkerCommand::FetchImageInspect { image_ref });
                                }
                            }
                        }
                    } else if state.view == MainView::Containers {
                        state.container_detail_scroll = 0;
                        state.container_detail_tab = ContainerDetailTab::Details;
                        state.container_logs = None;
                        state.container_logs_for_id = None;
                        state.container_logs_scroll = 0;
                        state.container_inspect_json = None;
                        state.container_inspect_json_scroll = 0;
                        state.container_stats = None;
                        state.container_stats_for_id = None;
                        state.container_stats_scroll = 0;
                        if state.open_detail() {
                            if let Some(i) = state.table_state.selected() {
                                if let Some(c) = state.containers.get(i) {
                                    state.container_inspect_id = Some(c.id.clone());
                                    state.container_inspect = None;
                                    let _ = worker_cmd_tx.try_send(WorkerCommand::FetchContainerInspect {
                                        container_id: c.id.clone(),
                                    });
                                }
                            }
                        }
                    } else if state.view != MainView::Dashboard {
                        let _ = state.open_detail();
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if state.screen == AppScreen::Detail {
                        if state.view == MainView::Networks && state.network_containers_scrollable()
                        {
                            state.scroll_network_containers_table(1);
                        } else if state.view == MainView::Volumes
                            && state.volume_mount_users_scrollable()
                        {
                            state.scroll_volume_mount_users_table(1);
                        } else if state.view == MainView::Images {
                            state.image_detail_scroll = state.image_detail_scroll.saturating_add(1);
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Details
                        {
                            state.container_detail_scroll =
                                state.container_detail_scroll.saturating_add(1);
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Logs
                        {
                            state.container_logs_scroll =
                                state.container_logs_scroll.saturating_add(1);
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Inspect
                        {
                            state.container_inspect_json_scroll =
                                state.container_inspect_json_scroll.saturating_add(1);
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Stats
                        {
                            state.container_stats_scroll =
                                state.container_stats_scroll.saturating_add(1);
                        }
                        return LoopCtl::Continue;
                    }
                    if state.view == MainView::Dashboard {
                        state.dashboard_scroll = state.dashboard_scroll.saturating_add(1);
                    } else {
                        state.move_selection_next();
                    }
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    if state.screen == AppScreen::Detail {
                        if state.view == MainView::Networks && state.network_containers_scrollable()
                        {
                            state.scroll_network_containers_table(-1);
                        } else if state.view == MainView::Volumes
                            && state.volume_mount_users_scrollable()
                        {
                            state.scroll_volume_mount_users_table(-1);
                        } else if state.view == MainView::Images {
                            state.image_detail_scroll = state.image_detail_scroll.saturating_sub(1);
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Details
                        {
                            state.container_detail_scroll =
                                state.container_detail_scroll.saturating_sub(1);
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Logs
                        {
                            state.container_logs_scroll =
                                state.container_logs_scroll.saturating_sub(1);
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Inspect
                        {
                            state.container_inspect_json_scroll =
                                state.container_inspect_json_scroll.saturating_sub(1);
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Stats
                        {
                            state.container_stats_scroll =
                                state.container_stats_scroll.saturating_sub(1);
                        }
                        return LoopCtl::Continue;
                    }
                    if state.view == MainView::Dashboard {
                        state.dashboard_scroll = state.dashboard_scroll.saturating_sub(1);
                    } else {
                        state.move_selection_prev();
                    }
                }
                KeyCode::PageDown => {
                    if state.screen == AppScreen::Detail {
                        if state.view == MainView::Networks && state.network_containers_scrollable()
                        {
                            let step = state.network_containers_viewport_rows.max(1) as isize;
                            state.scroll_network_containers_table(step);
                        } else if state.view == MainView::Volumes
                            && state.volume_mount_users_scrollable()
                        {
                            let step = state.volume_mount_users_viewport_rows.max(1) as isize;
                            state.scroll_volume_mount_users_table(step);
                        } else if state.view == MainView::Images {
                            state.image_detail_scroll = state.image_detail_scroll.saturating_add(8);
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Details
                        {
                            state.container_detail_scroll =
                                state.container_detail_scroll.saturating_add(8);
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Logs
                        {
                            state.container_logs_scroll =
                                state.container_logs_scroll.saturating_add(8);
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Inspect
                        {
                            state.container_inspect_json_scroll =
                                state.container_inspect_json_scroll.saturating_add(8);
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Stats
                        {
                            state.container_stats_scroll =
                                state.container_stats_scroll.saturating_add(8);
                        }
                        return LoopCtl::Continue;
                    }
                    if state.view == MainView::Dashboard {
                        state.dashboard_scroll = state.dashboard_scroll.saturating_add(8);
                    } else {
                        state.move_selection_page_down();
                    }
                }
                KeyCode::PageUp => {
                    if state.screen == AppScreen::Detail {
                        if state.view == MainView::Networks && state.network_containers_scrollable()
                        {
                            let step = -(state.network_containers_viewport_rows.max(1) as isize);
                            state.scroll_network_containers_table(step);
                        } else if state.view == MainView::Volumes
                            && state.volume_mount_users_scrollable()
                        {
                            let step = -(state.volume_mount_users_viewport_rows.max(1) as isize);
                            state.scroll_volume_mount_users_table(step);
                        } else if state.view == MainView::Images {
                            state.image_detail_scroll = state.image_detail_scroll.saturating_sub(8);
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Details
                        {
                            state.container_detail_scroll =
                                state.container_detail_scroll.saturating_sub(8);
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Logs
                        {
                            state.container_logs_scroll =
                                state.container_logs_scroll.saturating_sub(8);
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Inspect
                        {
                            state.container_inspect_json_scroll =
                                state.container_inspect_json_scroll.saturating_sub(8);
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Stats
                        {
                            state.container_stats_scroll =
                                state.container_stats_scroll.saturating_sub(8);
                        }
                        return LoopCtl::Continue;
                    }
                    if state.view == MainView::Dashboard {
                        state.dashboard_scroll = state.dashboard_scroll.saturating_sub(8);
                    } else {
                        state.move_selection_page_up();
                    }
                }
                KeyCode::Home => {
                    if state.screen == AppScreen::Detail {
                        if state.view == MainView::Images {
                            state.image_detail_scroll = 0;
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Details
                        {
                            state.container_detail_scroll = 0;
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Logs
                        {
                            state.container_logs_scroll = 0;
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Inspect
                        {
                            state.container_inspect_json_scroll = 0;
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Stats
                        {
                            state.container_stats_scroll = 0;
                        }
                        return LoopCtl::Continue;
                    }
                    if state.view == MainView::Dashboard {
                        state.dashboard_scroll = 0;
                    } else if state.selected_len() > 0 {
                        state.table_state.select(Some(0));
                    }
                }
                KeyCode::End => {
                    if state.screen == AppScreen::Detail {
                        if state.view == MainView::Images {
                            state.image_detail_scroll = usize::MAX;
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Details
                        {
                            state.container_detail_scroll = usize::MAX;
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Logs
                        {
                            state.container_logs_scroll = usize::MAX;
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Inspect
                        {
                            state.container_inspect_json_scroll = usize::MAX;
                        } else if state.view == MainView::Containers
                            && state.container_detail_tab == ContainerDetailTab::Stats
                        {
                            state.container_stats_scroll = usize::MAX;
                        }
                        return LoopCtl::Continue;
                    }
                    if state.view == MainView::Dashboard {
                        state.dashboard_scroll = usize::MAX;
                    } else {
                        let len = state.selected_len();
                        if len > 0 {
                            state.table_state.select(Some(len - 1));
                        }
                    }
                }
                KeyCode::Char('r') => {
                    let _ = worker_cmd_tx.try_send(WorkerCommand::Refresh);
                    if state.screen == AppScreen::Detail
                        && state.view == MainView::Containers
                        && state.container_detail_tab == ContainerDetailTab::Logs
                    {
                        request_container_logs(state, worker_cmd_tx, true);
                    }
                    if state.screen == AppScreen::Detail
                        && state.view == MainView::Containers
                        && state.container_detail_tab == ContainerDetailTab::Inspect
                    {
                        if let Some(i) = state.table_state.selected() {
                            if let Some(c) = state.containers.get(i) {
                                state.container_inspect = None;
                                state.container_inspect_json = None;
                                state.container_inspect_json_scroll = 0;
                                let _ = worker_cmd_tx.try_send(WorkerCommand::FetchContainerInspect {
                                    container_id: c.id.clone(),
                                });
                            }
                        }
                    }
                    if state.screen == AppScreen::Detail
                        && state.view == MainView::Containers
                        && state.container_detail_tab == ContainerDetailTab::Stats
                    {
                        request_container_stats(state, worker_cmd_tx, true);
                    }
                }
                KeyCode::Char('d') => {
                    if state.screen == AppScreen::Detail && state.view == MainView::Volumes {
                        if !state.volume_delete_enabled() {
                            return LoopCtl::Continue;
                        }
                        if let Some(i) = state.table_state.selected() {
                            if let Some(name) = state.volumes.get(i).map(|v| v.name.clone()) {
                                match worker_cmd_tx
                                    .try_send(WorkerCommand::RemoveVolume { name: name.clone() })
                                {
                                    Ok(()) => {
                                        state.volume_remove_pending = Some(name);
                                    }
                                    Err(_) => {}
                                }
                            }
                        }
                    } else if state.screen == AppScreen::Detail && state.view == MainView::Images {
                        if !state.image_delete_enabled() {
                            return LoopCtl::Continue;
                        }
                        state.image_delete_confirm = true;
                    }
                }
                _ => {}
            }
        }
        Event::Resize(_, _) => {}
        _ => {}
    }
    LoopCtl::Continue
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docker::types::{ContainerRow, ImageRow};

    fn container(id: &str, name: &str) -> ContainerRow {
        ContainerRow {
            id: id.into(),
            full_id: format!("{id}0000000000000000000000000000000000000000000000000000"),
            names: name.into(),
            stack: "—".into(),
            image: "alpine".into(),
            state: "running".into(),
            status: "Up 1 minute".into(),
            running: true,
            created: "—".into(),
        }
    }

    /// Containers list with two rows and the second one selected.
    fn containers_list() -> AppState {
        let mut state = AppState::new();
        state.view = MainView::Containers;
        state.screen = AppScreen::List;
        state.containers = vec![container("aaaaaaaaaaaa", "first"), container("bbbbbbbbbbbb", "second")];
        state.table_state.select(Some(1));
        state
    }

    fn press(state: &mut AppState, tx: &mpsc::Sender<WorkerCommand>, code: KeyCode) -> LoopCtl {
        handle_terminal(
            Event::Key(KeyEvent::new(code, crossterm::event::KeyModifiers::NONE)),
            state,
            tx,
        )
    }

    fn channel() -> (mpsc::Sender<WorkerCommand>, mpsc::Receiver<WorkerCommand>) {
        mpsc::channel(8)
    }

    #[test]
    fn lowercase_k_scrolls_up_and_never_kills() {
        let (tx, mut rx) = channel();
        let mut state = containers_list();

        press(&mut state, &tx, KeyCode::Char('k'));

        assert_eq!(state.table_state.selected(), Some(0), "k must move the selection up");
        assert!(state.container_action_confirm.is_none());
        assert!(state.container_action_pending.is_none());
        assert!(rx.try_recv().is_err(), "k must not send anything to the worker");
    }

    #[test]
    fn shift_k_only_arms_a_confirmation() {
        let (tx, mut rx) = channel();
        let mut state = containers_list();

        press(&mut state, &tx, KeyCode::Char('K'));

        let pending = state.container_action_confirm.as_ref().expect("confirmation armed");
        assert_eq!(pending.action, ContainerLifecycleAction::Kill);
        assert!(pending.label.contains("second"), "dialog names the selected row");
        assert_eq!(state.table_state.selected(), Some(1), "K must not move the selection");
        assert!(rx.try_recv().is_err(), "nothing is sent before confirmation");
    }

    #[test]
    fn d_on_the_list_only_arms_a_confirmation() {
        let (tx, mut rx) = channel();
        let mut state = containers_list();

        press(&mut state, &tx, KeyCode::Char('d'));

        assert_eq!(
            state.container_action_confirm.as_ref().map(|p| p.action),
            Some(ContainerLifecycleAction::Remove)
        );
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn confirming_dispatches_the_action_for_the_captured_container() {
        let (tx, mut rx) = channel();
        let mut state = containers_list();
        let expected_id = state.containers[1].full_id.clone();

        press(&mut state, &tx, KeyCode::Char('K'));
        press(&mut state, &tx, KeyCode::Char('y'));

        match rx.try_recv().expect("command sent after confirming") {
            WorkerCommand::ContainerLifecycle { container_id, action } => {
                assert_eq!(container_id, expected_id, "acts on the full engine ID");
                assert_eq!(action, ContainerLifecycleAction::Kill);
            }
            other => panic!("unexpected command: {other:?}"),
        }
        assert!(state.container_action_confirm.is_none(), "dialog closes");
        assert_eq!(state.container_action_pending.as_ref(), Some(&expected_id));
    }

    #[test]
    fn rejecting_sends_nothing_and_closes_the_dialog() {
        for key in [KeyCode::Esc, KeyCode::Char('n'), KeyCode::Char('q')] {
            let (tx, mut rx) = channel();
            let mut state = containers_list();

            press(&mut state, &tx, KeyCode::Char('K'));
            let ctl = press(&mut state, &tx, key);

            assert!(matches!(ctl, LoopCtl::Continue), "{key:?} must not quit the app");
            assert!(state.container_action_confirm.is_none(), "{key:?} closes the dialog");
            assert!(rx.try_recv().is_err(), "{key:?} sends nothing");
        }
    }

    #[test]
    fn navigation_keys_do_not_answer_the_dialog() {
        let (tx, mut rx) = channel();
        let mut state = containers_list();

        press(&mut state, &tx, KeyCode::Char('K'));
        press(&mut state, &tx, KeyCode::Char('j'));
        press(&mut state, &tx, KeyCode::Down);

        assert!(state.container_action_confirm.is_some(), "dialog still owns the keyboard");
        assert_eq!(state.table_state.selected(), Some(1), "selection is frozen");
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn recoverable_actions_dispatch_without_confirmation() {
        let (tx, mut rx) = channel();
        let mut state = containers_list();

        press(&mut state, &tx, KeyCode::Char('s'));

        assert!(state.container_action_confirm.is_none());
        assert!(matches!(
            rx.try_recv(),
            Ok(WorkerCommand::ContainerLifecycle {
                action: ContainerLifecycleAction::Start,
                ..
            })
        ));
    }

    #[test]
    fn an_unrelated_failure_keeps_the_lifecycle_guard_armed() {
        let (tx, _rx) = channel();
        let mut state = containers_list();
        press(&mut state, &tx, KeyCode::Char('s'));
        assert!(state.container_action_pending.is_some());

        handle_app_event(
            AppEvent::Docker(DockerEvent::OperationFailed {
                context: "dashboard".into(),
                message: "boom".into(),
            }),
            &mut state,
            &tx,
        );

        assert!(
            state.container_action_pending.is_some(),
            "a failing poll must not unlock the shortcuts mid-command"
        );

        handle_app_event(
            AppEvent::Docker(DockerEvent::ContainerLifecycleFinished),
            &mut state,
            &tx,
        );
        assert!(state.container_action_pending.is_none(), "the worker releases the guard");
    }

    #[test]
    fn lifecycle_shortcuts_are_inert_outside_the_containers_list() {
        for view in [MainView::Images, MainView::Volumes, MainView::Networks] {
            let (tx, mut rx) = channel();
            let mut state = containers_list();
            state.view = view;

            press(&mut state, &tx, KeyCode::Char('K'));

            assert!(state.container_action_confirm.is_none(), "{view:?}");
            assert!(rx.try_recv().is_err(), "{view:?}");
        }
    }

    #[test]
    fn image_rows_are_addressed_by_tag_and_fall_back_to_id() {
        let tagged = ImageRow {
            id: "abc123456789".into(),
            tag: "alpine:latest".into(),
            size: "8 MB".into(),
            created: "—".into(),
        };
        assert_eq!(tagged.docker_ref(), "alpine:latest");

        let untagged = ImageRow {
            tag: "<none>".into(),
            ..tagged.clone()
        };
        assert_eq!(untagged.docker_ref(), "abc123456789");

        let dangling = ImageRow {
            tag: "<none>:<none>".into(),
            ..tagged
        };
        assert_eq!(dangling.docker_ref(), "abc123456789");
    }
}
