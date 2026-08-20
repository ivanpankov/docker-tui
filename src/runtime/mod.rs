//! Background work: Docker polling on an interval, user-triggered refresh, and a blocking
//! terminal reader that forwards Crossterm events into the async `AppEvent` stream.

use std::thread;
use std::time::Duration;

use crossterm::event;
use tokio::sync::mpsc;

use crate::docker::{DockerClient, DockerError};
use crate::events::{AppEvent, DockerEvent};

pub use crate::events::ContainerLifecycleAction;

/// Commands sent from the UI loop to the Docker worker.
#[derive(Debug)]
pub enum WorkerCommand {
    Refresh,
    /// Inspect all containers and list mounts of this named volume.
    FetchVolumeMounts {
        volume_name: String,
    },
    /// Inspect network and list attached container endpoints.
    FetchNetworkContainers {
        network_id: String,
    },
    /// Inspect image by ID or tag (UI passes the short image ID from the list row).
    FetchImageInspect {
        image_ref: String,
    },
    /// Inspect container for start time (UI passes the short ID from the list row).
    FetchContainerInspect {
        container_id: String,
    },
    /// Fetch recent container logs (stdout+stderr).
    FetchContainerLogs {
        container_id: String,
    },
    /// One-shot `docker stats` for the open container.
    FetchContainerStats {
        container_id: String,
    },
    /// DELETE volume by name (fails if still referenced).
    RemoveVolume {
        name: String,
    },
    /// DELETE image by ID or reference (fails if used by a running container, etc.).
    RemoveImage {
        image_ref: String,
    },
    /// Start, stop, pause, kill, or remove a container (full engine ID from the list row).
    ContainerLifecycle {
        container_id: String,
        action: ContainerLifecycleAction,
    },
}

/// The engine's "volume is in use" rejection does not say what to do about it, and the Volumes tab
/// only blocks `d` when it has already loaded the mount list. Prefix the advice when we recognise
/// the refusal, and pass anything else through untouched.
fn explain_volume_in_use(message: String) -> String {
    let lower = message.to_lowercase();
    if lower.contains("in use") || lower.contains("is being used") {
        format!("Cannot remove: volume is still in use by a container. {message}")
    } else {
        message
    }
}

/// Awaits a Docker call and forwards it as one event, or reports the failure under `context`.
///
/// Every worker branch has this shape, so writing it out per call added twelve near-identical
/// `match` blocks. `context` is what the UI shows in the error banner and, for a few branches, what
/// it matches on to clear an in-flight guard.
async fn forward<T, F>(
    app_tx: &mpsc::UnboundedSender<AppEvent>,
    context: &str,
    call: impl std::future::Future<Output = Result<T, DockerError>>,
    to_event: F,
) -> bool
where
    F: FnOnce(T) -> DockerEvent,
{
    match call.await {
        Ok(value) => {
            let _ = app_tx.send(AppEvent::docker(to_event(value)));
            true
        }
        Err(e) => {
            let _ = app_tx.send(AppEvent::docker(DockerEvent::OperationFailed {
                context: context.to_string(),
                message: e.to_string(),
            }));
            false
        }
    }
}

const POLL_TICK: Duration = Duration::from_millis(250);

/// Spawns a thread that blocks on Crossterm and forwards input to `tx`.
///
/// Returns once there is no longer anything to forward to, or anything to forward: a closed
/// receiver means the UI loop has exited, and a read error means stdin is gone. The previous
/// version swallowed both with `unwrap_or(false)` and kept looping, so a broken stdin turned into
/// a busy spin.
pub fn spawn_input_forwarder(tx: tokio::sync::mpsc::UnboundedSender<AppEvent>) {
    thread::spawn(move || {
        loop {
            match event::poll(POLL_TICK) {
                Ok(true) => match event::read() {
                    Ok(ev) => {
                        if tx.send(AppEvent::Terminal(ev)).is_err() {
                            return;
                        }
                    }
                    Err(_) => return,
                },
                // Idle: nothing arrived this interval. Check whether the UI is still listening.
                Ok(false) => {
                    if tx.is_closed() {
                        return;
                    }
                }
                Err(_) => return,
            }
        }
    });
}

/// Tokio task: periodic refresh and explicit [`WorkerCommand::Refresh`].
pub fn spawn_docker_worker(
    client: DockerClient,
    app_tx: tokio::sync::mpsc::UnboundedSender<AppEvent>,
    mut cmd_rx: mpsc::Receiver<WorkerCommand>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(5));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        async fn push_lists(client: &DockerClient, app_tx: &mpsc::UnboundedSender<AppEvent>) {
            forward(
                app_tx,
                "dashboard",
                client.load_dashboard(),
                DockerEvent::DashboardLoaded,
            )
            .await;
            forward(
                app_tx,
                "list containers",
                client.list_containers(true),
                DockerEvent::ContainersLoaded,
            )
            .await;
            forward(
                app_tx,
                "list images",
                client.list_images(),
                DockerEvent::ImagesLoaded,
            )
            .await;
            forward(
                app_tx,
                "list networks",
                client.list_networks(),
                DockerEvent::NetworksLoaded,
            )
            .await;
            forward(
                app_tx,
                "list volumes",
                client.list_volumes(),
                DockerEvent::VolumesLoaded,
            )
            .await;
        }

        push_lists(&client, &app_tx).await;

        loop {
            tokio::select! {
                _ = interval.tick() => {
                    push_lists(&client, &app_tx).await;
                }
                Some(cmd) = cmd_rx.recv() => {
                    match cmd {
                        WorkerCommand::Refresh => {
                            push_lists(&client, &app_tx).await;
                        }
                        WorkerCommand::FetchVolumeMounts { volume_name } => {
                            forward(
                                &app_tx,
                                "volume mounts",
                                client.containers_using_volume(&volume_name),
                                |rows| DockerEvent::VolumeMountsLoaded {
                                    volume_name: volume_name.clone(),
                                    rows,
                                },
                            )
                            .await;
                        }
                        WorkerCommand::FetchImageInspect { image_ref } => {
                            forward(
                                &app_tx,
                                "inspect image",
                                client.inspect_image_detail(&image_ref),
                                |detail| DockerEvent::ImageInspectLoaded {
                                    image_ref: image_ref.clone(),
                                    detail,
                                },
                            )
                            .await;
                        }
                        WorkerCommand::FetchContainerInspect { container_id } => {
                            forward(
                                &app_tx,
                                "inspect container",
                                client.inspect_container_detail(&container_id),
                                |(detail, inspect_json)| DockerEvent::ContainerInspectLoaded {
                                    container_id: container_id.clone(),
                                    detail,
                                    inspect_json,
                                },
                            )
                            .await;
                        }
                        WorkerCommand::FetchContainerLogs { container_id } => {
                            forward(
                                &app_tx,
                                "container logs",
                                client.container_logs(&container_id),
                                |text| DockerEvent::ContainerLogsLoaded {
                                    container_id: container_id.clone(),
                                    text,
                                },
                            )
                            .await;
                        }
                        WorkerCommand::FetchContainerStats { container_id } => {
                            forward(
                                &app_tx,
                                "container stats",
                                client.container_stats(&container_id),
                                |stats| DockerEvent::ContainerStatsLoaded {
                                    container_id: container_id.clone(),
                                    stats,
                                },
                            )
                            .await;
                        }
                        WorkerCommand::FetchNetworkContainers { network_id } => {
                            forward(
                                &app_tx,
                                "network containers",
                                client.containers_in_network(&network_id),
                                |rows| DockerEvent::NetworkContainersLoaded {
                                    network_id: network_id.clone(),
                                    rows,
                                },
                            )
                            .await;
                        }
                        WorkerCommand::RemoveVolume { name } => {
                            match client.remove_volume(&name).await {
                                Ok(()) => {
                                    // Close detail before VolumesLoaded so we do not re-fetch
                                    // mounts while still on the detail screen for the deleted name.
                                    let _ = app_tx.send(AppEvent::docker(
                                        DockerEvent::VolumeRemoved { name },
                                    ));
                                    forward(
                                        &app_tx,
                                        "list volumes after remove",
                                        client.list_volumes(),
                                        DockerEvent::VolumesLoaded,
                                    )
                                    .await;
                                }
                                Err(e) => {
                                    let _ = app_tx.send(AppEvent::docker(
                                        DockerEvent::OperationFailed {
                                            context: "remove volume".into(),
                                            message: explain_volume_in_use(e.to_string()),
                                        },
                                    ));
                                }
                            }
                        }
                        WorkerCommand::RemoveImage { image_ref } => {
                            match client.remove_image(&image_ref).await {
                                Ok(()) => {
                                    let _ = app_tx.send(AppEvent::docker(
                                        DockerEvent::ImageRemoved { image_ref },
                                    ));
                                    forward(
                                        &app_tx,
                                        "list images after remove",
                                        client.list_images(),
                                        DockerEvent::ImagesLoaded,
                                    )
                                    .await;
                                }
                                Err(e) => {
                                    let _ = app_tx.send(AppEvent::docker(
                                        DockerEvent::OperationFailed {
                                            context: "remove image".into(),
                                            message: e.to_string(),
                                        },
                                    ));
                                }
                            }
                        }
                        WorkerCommand::ContainerLifecycle {
                            container_id,
                            action,
                        } => {
                            let res = match action {
                                ContainerLifecycleAction::Start => {
                                    client.start_container(&container_id).await
                                }
                                ContainerLifecycleAction::Stop => {
                                    client.stop_container(&container_id).await
                                }
                                ContainerLifecycleAction::Pause => {
                                    client.pause_container(&container_id).await
                                }
                                ContainerLifecycleAction::Unpause => {
                                    client.unpause_container(&container_id).await
                                }
                                ContainerLifecycleAction::Kill => {
                                    client.kill_container(&container_id).await
                                }
                                ContainerLifecycleAction::Remove => {
                                    client.remove_container(&container_id).await
                                }
                            };
                            // The UI blocks repeat shortcuts until it sees
                            // ContainerLifecycleFinished, so it must be sent on every exit path.
                            let _ = app_tx
                                .send(AppEvent::docker(DockerEvent::ContainerLifecycleFinished));
                            match res {
                                Ok(()) => {
                                    forward(
                                        &app_tx,
                                        "list containers",
                                        client.list_containers(true),
                                        DockerEvent::ContainersLoaded,
                                    )
                                    .await;
                                }
                                Err(e) => {
                                    let _ = app_tx.send(AppEvent::docker(
                                        DockerEvent::OperationFailed {
                                            context: format!("{} container", action.label()),
                                            message: e.to_string(),
                                        },
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_use_rejections_get_actionable_advice() {
        let msg = explain_volume_in_use("Docker API: volume is in use - [abc123]".into());
        assert!(msg.starts_with("Cannot remove: volume is still in use by a container."));
        assert!(msg.contains("abc123"), "keeps the engine's original text");

        // Docker has used both phrasings.
        assert!(
            explain_volume_in_use("remove abc: volume is being used".into())
                .starts_with("Cannot remove:")
        );
    }

    #[test]
    fn unrelated_failures_are_passed_through_untouched() {
        let original = "Docker API: permission denied";
        assert_eq!(explain_volume_in_use(original.into()), original);
    }

    #[tokio::test]
    async fn forward_sends_the_event_on_success() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

        let ok = forward(&tx, "ctx", async { Ok(vec![]) }, DockerEvent::ImagesLoaded).await;

        assert!(ok);
        match rx.try_recv().expect("event sent") {
            AppEvent::Docker(ev) => match *ev {
                DockerEvent::ImagesLoaded(rows) => assert!(rows.is_empty()),
                other => panic!("unexpected: {other:?}"),
            },
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[tokio::test]
    async fn forward_reports_failures_under_the_given_context() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

        let ok = forward(
            &tx,
            "list images",
            async { Err::<Vec<crate::docker::types::ImageRow>, _>(DockerError::NoStats) },
            DockerEvent::ImagesLoaded,
        )
        .await;

        assert!(!ok);
        match rx.try_recv().expect("failure reported") {
            AppEvent::Docker(ev) => match *ev {
                DockerEvent::OperationFailed { context, message } => {
                    assert_eq!(context, "list images", "context reaches the error banner");
                    assert!(
                        message.contains("no sample"),
                        "the error's Display text reaches the banner: {message}"
                    );
                }
                other => panic!("unexpected: {other:?}"),
            },
            other => panic!("unexpected: {other:?}"),
        }
    }
}
