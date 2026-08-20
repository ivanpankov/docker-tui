//! Application-wide event types. The UI thread consumes `AppEvent` from the background
//! Docker worker and the terminal input thread.

use crossterm::event::Event;

/// User-facing navigation (Portainer-style sections).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Default)]
pub enum MainView {
    #[default]
    Dashboard,
    Containers,
    Images,
    Networks,
    Volumes,
}

/// List vs full-screen detail (per tab). Detail content and actions are wired later.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Default)]
pub enum AppScreen {
    #[default]
    List,
    Detail,
}

/// Sub-views inside container detail (`1`–`4` when screen is [`AppScreen::Detail`] on Containers).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Default)]
pub enum ContainerDetailTab {
    #[default]
    Details,
    Logs,
    Inspect,
    Stats,
}

/// Lifecycle actions available on the containers list.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum ContainerLifecycleAction {
    Start,
    Stop,
    Pause,
    Unpause,
    Kill,
    Remove,
}

impl ContainerLifecycleAction {
    /// Destructive actions require an explicit confirmation before they are sent to the engine.
    /// `Kill` delivers SIGKILL and `Remove` is issued with `force`, so neither is recoverable.
    pub fn needs_confirmation(self) -> bool {
        matches!(self, Self::Kill | Self::Remove)
    }

    /// Verb for the confirmation dialog title and the error banner context.
    pub fn label(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Pause => "pause",
            Self::Unpause => "unpause",
            Self::Kill => "kill",
            Self::Remove => "remove",
        }
    }

    /// One line describing what the engine will do, shown in the confirmation dialog.
    pub fn confirm_detail(self) -> &'static str {
        match self {
            Self::Kill => "Sends SIGKILL immediately. The container gets no chance to shut down.",
            Self::Remove => {
                "Deletes the container. It is force-removed, so it is killed first if running."
            }
            _ => "",
        }
    }
}

/// High-level events merged into the main async loop.
#[derive(Debug)]
pub enum AppEvent {
    /// Raw terminal input (keys, resize, paste).
    Terminal(Event),
    /// Results and signals from the Docker worker. Boxed: a `DockerEvent` carrying a dashboard
    /// snapshot is over 400 bytes against 24 for a terminal event, and terminal events are the
    /// overwhelming majority of what goes through the queue.
    Docker(Box<DockerEvent>),
}

impl AppEvent {
    /// Wraps a worker event, boxing it as [`AppEvent::Docker`] requires.
    pub fn docker(event: DockerEvent) -> Self {
        Self::Docker(Box::new(event))
    }
}

/// Background Docker operations report through these variants.
#[derive(Debug)]
pub enum DockerEvent {
    DashboardLoaded(crate::docker::types::DashboardSnapshot),
    ContainersLoaded(Vec<crate::docker::types::ContainerRow>),
    ImagesLoaded(Vec<crate::docker::types::ImageRow>),
    NetworksLoaded(Vec<crate::docker::types::NetworkRow>),
    VolumesLoaded(Vec<crate::docker::types::VolumeRow>),
    VolumeMountsLoaded {
        volume_name: String,
        rows: Vec<crate::docker::types::VolumeContainerMountRow>,
    },
    NetworkContainersLoaded {
        network_id: String,
        rows: Vec<crate::docker::types::NetworkAttachedContainerRow>,
    },
    ImageInspectLoaded {
        image_ref: String,
        detail: crate::docker::types::ImageDetailSnapshot,
    },
    /// Full snapshot from container inspect (start time, mounts, networks) plus formatted JSON.
    ContainerInspectLoaded {
        container_id: String,
        detail: crate::docker::types::ContainerInspectSnapshot,
        inspect_json: String,
    },
    /// Raw stdout/stderr log text for the open container (tail-limited on the client).
    ContainerLogsLoaded {
        container_id: String,
        text: String,
    },
    /// One-shot resource stats for the Stats sub-tab.
    ContainerStatsLoaded {
        container_id: String,
        stats: crate::docker::types::ContainerStatsSnapshot,
    },
    /// Volume was deleted successfully; sent before [`DockerEvent::VolumesLoaded`] so the UI closes detail first.
    VolumeRemoved {
        name: String,
    },
    /// Image was deleted successfully; sent before [`DockerEvent::ImagesLoaded`] so the UI closes detail first.
    ImageRemoved {
        image_ref: String,
    },
    /// A container lifecycle command finished, successfully or not. Always sent, and before the
    /// [`DockerEvent::ContainersLoaded`] that follows a success, so the UI can release the
    /// repeat-shortcut guard without inspecting error contexts.
    ContainerLifecycleFinished,
    OperationFailed {
        context: String,
        message: String,
    },
}
