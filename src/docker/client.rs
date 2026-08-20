//! Thin abstraction over [`bollard::Docker`]: list operations and future extension points
//! for start/stop/remove without leaking Bollard types to the UI.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Local, TimeZone, Utc};

use bollard::Docker;
use bollard::container::LogOutput;
use bollard::models::{
    ContainerBlkioStats, ContainerStatsResponse, ContainerSummary, ImageConfig,
    ImageHistoryResponseItem, ImageInspect, Ipam, MountPoint, Network, NetworkSettings, PortMap,
    Volume,
};
use bollard::query_parameters::{
    InspectContainerOptions, InspectNetworkOptions, KillContainerOptions, ListContainersOptions,
    ListImagesOptions, ListNetworksOptions, ListServicesOptions, ListVolumesOptions, LogsOptions,
    RemoveContainerOptions, RemoveImageOptions, RemoveVolumeOptions, StartContainerOptions,
    StatsOptions, StopContainerOptions,
};
use futures_util::StreamExt;

use super::error::DockerError;
use super::types::{
    ContainerDetailMountRow, ContainerDetailNetworkRow, ContainerInspectSnapshot, ContainerRow,
    ContainerStatsSnapshot, DashboardSnapshot, ImageDetailSnapshot, ImageLayerRow, ImageRow,
    NetworkAttachedContainerRow, NetworkRow, VolumeContainerMountRow, VolumeRow,
};

/// Swarm stack namespace or Docker Compose project name (same keys as the Volumes tab).
fn insert_stack_name_from_labels(labels: &HashMap<String, String>, names: &mut HashSet<String>) {
    if let Some(s) = labels
        .get("com.docker.stack.namespace")
        .or_else(|| labels.get("com.docker.compose.project"))
        .filter(|s| !s.is_empty())
    {
        names.insert(s.clone());
    }
}

fn network_stack_from_labels(labels: &Option<HashMap<String, String>>) -> String {
    labels
        .as_ref()
        .and_then(|l| {
            l.get("com.docker.stack.namespace")
                .or_else(|| l.get("com.docker.compose.project"))
                .cloned()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "—".into())
}

fn opt_bool_yes_no(b: Option<bool>) -> String {
    match b {
        Some(true) => "Yes".into(),
        Some(false) => "No".into(),
        None => "—".into(),
    }
}

/// Splits [`Ipam::config`] entries into IPv4 vs IPv6 (by subnet or gateway containing `:`).
fn ipam_columns(ipam: &Option<Ipam>) -> (String, String, String, String) {
    let mut v4_sub = Vec::new();
    let mut v4_gw = Vec::new();
    let mut v6_sub = Vec::new();
    let mut v6_gw = Vec::new();

    for c in ipam
        .as_ref()
        .and_then(|i| i.config.as_ref())
        .into_iter()
        .flatten()
    {
        let sub = c.subnet.as_deref().unwrap_or("");
        let gw = c.gateway.as_deref().unwrap_or("");
        if sub.is_empty() && gw.is_empty() {
            continue;
        }
        let is_v6 = if !sub.is_empty() {
            sub.contains(':')
        } else {
            gw.contains(':')
        };
        if is_v6 {
            if !sub.is_empty() {
                v6_sub.push(sub.to_string());
            }
            if !gw.is_empty() {
                v6_gw.push(gw.to_string());
            }
        } else {
            if !sub.is_empty() {
                v4_sub.push(sub.to_string());
            }
            if !gw.is_empty() {
                v4_gw.push(gw.to_string());
            }
        }
    }

    let fmt = |v: &[String]| -> String {
        if v.is_empty() {
            "—".into()
        } else {
            v.join(", ")
        }
    };

    (fmt(&v4_sub), fmt(&v4_gw), fmt(&v6_sub), fmt(&v6_gw))
}

/// Docker engine–managed networks (same idea as Portainer “System”): default bridges, Swarm routing mesh, etc.
fn network_is_system(name: &str, swarm_ingress: Option<bool>) -> bool {
    if swarm_ingress == Some(true) {
        return true;
    }
    matches!(
        name,
        "bridge" | "host" | "none" | "ingress" | "docker_gwbridge"
    )
}

fn network_rows_from_list(list: Vec<Network>) -> Vec<NetworkRow> {
    let mut rows: Vec<NetworkRow> = list
        .into_iter()
        .map(|n| {
            let name = n.name.clone().unwrap_or_else(|| "<none>".into());
            let is_system = network_is_system(name.as_str(), n.ingress);
            let (ipv4_subnet, ipv4_gateway, ipv6_subnet, ipv6_gateway) = ipam_columns(&n.ipam);
            NetworkRow {
                id: n.id.unwrap_or_default(),
                name,
                driver: n.driver.unwrap_or_else(|| "unknown".into()),
                scope: n.scope.unwrap_or_else(|| "local".into()),
                attachable: opt_bool_yes_no(n.attachable),
                internal: opt_bool_yes_no(n.internal),
                stack: network_stack_from_labels(&n.labels),
                ipv4_subnet,
                ipv4_gateway,
                ipv6_subnet,
                ipv6_gateway,
                is_system,
            }
        })
        .collect();
    rows.sort_by(|a, b| {
        b.is_system
            .cmp(&a.is_system)
            .then_with(|| a.name.cmp(&b.name))
    });
    rows
}

fn opt_addr_display(addr: Option<&str>) -> String {
    let Some(s) = addr else {
        return "—".into();
    };
    let s = s.trim();
    if s.is_empty() {
        return "—".into();
    }
    s.split('/').next().unwrap_or(s).to_string()
}

fn shell_vec_display(opt: &Option<Vec<String>>) -> String {
    opt.as_ref()
        .filter(|v| !v.is_empty())
        .map(|v| v.join(" "))
        .unwrap_or_else(|| "—".into())
}

/// Sorted, comma-separated display for Docker's set-like string lists (`ExposedPorts`, `Volumes`).
fn sorted_csv_display(opt: &Option<Vec<String>>) -> String {
    let Some(v) = opt.as_ref().filter(|v| !v.is_empty()) else {
        return "—".into();
    };
    let mut keys: Vec<&str> = v.iter().map(String::as_str).collect();
    keys.sort_unstable();
    keys.join(", ")
}

/// Dockerfile-oriented fields from `ImageConfig` (inspect `Config`).
fn dockerfile_fields_from_config(
    cfg: Option<&ImageConfig>,
) -> (
    String,
    String,
    Vec<String>,
    String,
    String,
    String,
    String,
    String,
    String,
) {
    let Some(cfg) = cfg else {
        return (
            "—".into(),
            "—".into(),
            vec![],
            "—".into(),
            "—".into(),
            "—".into(),
            "—".into(),
            "—".into(),
            "—".into(),
        );
    };

    let cmd = shell_vec_display(&cfg.cmd);
    let entrypoint = shell_vec_display(&cfg.entrypoint);
    let env = cfg.env.clone().unwrap_or_default();
    let working_dir = cfg
        .working_dir
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("—")
        .to_string();
    let user = cfg
        .user
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("—")
        .to_string();
    let expose = sorted_csv_display(&cfg.exposed_ports);
    let volume = sorted_csv_display(&cfg.volumes);
    let shell = shell_vec_display(&cfg.shell);
    let on_build = cfg
        .on_build
        .as_ref()
        .filter(|v| !v.is_empty())
        .map(|v| v.join(" | "))
        .unwrap_or_else(|| "—".into());

    (
        cmd,
        entrypoint,
        env,
        working_dir,
        user,
        expose,
        volume,
        shell,
        on_build,
    )
}

/// Image history is newest-first; reverse so base layer is order 1, ascending.
fn image_layers_from_history(history: Vec<ImageHistoryResponseItem>) -> Vec<ImageLayerRow> {
    history
        .into_iter()
        .rev()
        .enumerate()
        .map(|(i, h)| ImageLayerRow {
            order: i + 1,
            size: format_bytes(h.size),
            layer: h.created_by,
        })
        .collect()
}

/// Portainer-style “Build” line. Docker dropped `DockerVersion` from image inspect, so this is
/// the image platform only.
fn image_build_display(ins: &ImageInspect) -> String {
    let os = ins.os.as_deref().unwrap_or("—");
    let arch = ins.architecture.as_deref().unwrap_or("—");
    let arch_part = match ins.variant.as_deref().filter(|s| !s.is_empty()) {
        Some(v) => format!("{arch} ({v})"),
        None => arch.to_string(),
    };
    format!("{os}, {arch_part}")
}

fn format_volume_labels_csv(labels: &std::collections::HashMap<String, String>) -> String {
    if labels.is_empty() {
        return "—".into();
    }
    let mut pairs: Vec<(&String, &String)> = labels.iter().collect();
    pairs.sort_by(|a, b| a.0.cmp(b.0));
    pairs
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `RefCount` is usually **not** present on `GET /volumes`, and the `GET /system/df` model no
/// longer exposes a per-volume list. Derive it from the mounts reported by `GET /containers/json`
/// (`all=true`), which is both cheaper than `/system/df` and matches what the volume detail panel
/// shows. Every listed volume gets an entry so `0` means "no container mounts it" rather than
/// "unknown".
fn volume_ref_counts_from_containers(
    volumes: &[Volume],
    containers: &[ContainerSummary],
) -> HashMap<String, i64> {
    let mut counts: HashMap<String, i64> = volumes.iter().map(|v| (v.name.clone(), 0)).collect();
    for m in containers
        .iter()
        .flat_map(|c| c.mounts.as_deref().unwrap_or_default())
    {
        if !mount_point_type_is_volume(m.typ.as_deref()) {
            continue;
        }
        if let Some(name) = m.name.as_deref().filter(|s| !s.is_empty()) {
            *counts.entry(name.to_string()).or_insert(0) += 1;
        }
    }
    counts
}

/// Rows for the "Containers using volume" panel, built from a container list response.
fn volume_mount_rows_from_containers(
    containers: &[ContainerSummary],
    volume_name: &str,
) -> Vec<VolumeContainerMountRow> {
    let mut rows: Vec<VolumeContainerMountRow> = Vec::new();
    for c in containers {
        let container_name = c
            .names
            .as_deref()
            .unwrap_or_default()
            .first()
            .map(|n| n.trim_start_matches('/').to_string())
            .unwrap_or_default();
        if container_name.is_empty() {
            continue;
        }
        for m in c.mounts.as_deref().unwrap_or_default() {
            if !mount_point_is_named_volume(m, volume_name) {
                continue;
            }
            rows.push(VolumeContainerMountRow {
                container_name: container_name.clone(),
                mounted_at: m.destination.clone().unwrap_or_else(|| "—".into()),
                read_only: mount_point_read_only_display(m).to_string(),
            });
        }
    }
    rows.sort_by(|a, b| {
        a.container_name
            .cmp(&b.container_name)
            .then_with(|| a.mounted_at.cmp(&b.mounted_at))
    });
    rows
}

fn volume_rows_from_list(vols: Vec<Volume>, ref_by_name: &HashMap<String, i64>) -> Vec<VolumeRow> {
    let mut rows: Vec<VolumeRow> = vols
        .into_iter()
        .map(|v| {
            let stack = v
                .labels
                .get("com.docker.stack.namespace")
                .or_else(|| v.labels.get("com.docker.compose.project"))
                .cloned()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "—".into());
            let labels = format_volume_labels_csv(&v.labels);
            let created = v
                .created_at
                .as_ref()
                .map(format_volume_created)
                .unwrap_or_else(|| "—".into());
            // Prefer inline UsageData from list; else merge from `docker system df` (see `list_volumes`).
            // RefCount -1 means unknown — do not dim. Only 0 means unused.
            let ref_count = v
                .usage_data
                .as_ref()
                .map(|u| u.ref_count)
                .or_else(|| ref_by_name.get(&v.name).copied());
            let unused = ref_count.is_some_and(|rc| rc == 0);
            VolumeRow {
                name: v.name,
                driver: v.driver,
                mountpoint: v.mountpoint,
                stack,
                created,
                labels,
                unused,
            }
        })
        .collect();
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    rows
}

/// Docker `MountPoint.Type` for named volumes (`volume`) and Swarm cluster volumes (`cluster`).
fn mount_point_type_is_volume(typ: Option<&str>) -> bool {
    matches!(typ, Some("volume") | Some("cluster"))
}

fn mount_point_is_named_volume(m: &MountPoint, volume_name: &str) -> bool {
    mount_point_type_is_volume(m.typ.as_deref()) && m.name.as_deref() == Some(volume_name)
}

/// Docker [`MountPoint`] uses `RW`: `true` = writable, `false` = read-only.
/// If `RW` is missing, infer read-only from `Mode` (e.g. `ro`, `z,ro`).
fn mount_point_read_only_display(m: &MountPoint) -> &'static str {
    match m.rw {
        Some(false) => "Yes",
        Some(true) => "No",
        None => {
            if m.mode
                .as_deref()
                .is_some_and(|mode| mode.split(',').any(|p| p.trim() == "ro"))
            {
                "Yes"
            } else {
                "—"
            }
        }
    }
}

/// Owns a [`Docker`] connection and maps responses into [`crate::docker::types`].
#[derive(Clone)]
pub struct DockerClient {
    inner: Docker,
}

impl DockerClient {
    /// Connects the same way the `docker` CLI does: `DOCKER_HOST` when set, otherwise the local
    /// socket or named pipe. Keep this in sync with [`docker_endpoint_display`], which labels the
    /// endpoint on the dashboard.
    pub fn connect() -> Result<Self, DockerError> {
        let inner = Docker::connect_with_defaults()?;
        Ok(Self { inner })
    }

    pub fn from_inner(inner: Docker) -> Self {
        Self { inner }
    }

    /// `GET /_ping`. [`Self::connect`] only builds a client — it performs no I/O — so an
    /// unreachable or misconfigured endpoint would otherwise surface as a stream of failed
    /// background polls instead of one clear error at startup.
    pub async fn ping(&self) -> Result<(), DockerError> {
        self.inner.ping().await?;
        Ok(())
    }

    /// The endpoint this client resolved, for error messages and the dashboard.
    pub fn endpoint(&self) -> String {
        docker_endpoint_display()
    }

    pub async fn list_containers(&self, all: bool) -> Result<Vec<ContainerRow>, DockerError> {
        let options = Some(ListContainersOptions {
            all,
            ..Default::default()
        });
        let list = self.inner.list_containers(options).await?;
        let mut rows = Vec::new();
        for c in list.into_iter() {
            let raw_id = c.id.unwrap_or_default();
            let id = raw_id.chars().take(12).collect::<String>();
            let full_id = raw_id;
            let names = c
                .names
                .as_ref()
                .map(|n| {
                    n.iter()
                        .map(|s| s.trim_start_matches('/').to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "<none>".into());
            let image = c.image.unwrap_or_else(|| "<none>".into());
            let state = c
                .state
                .map(|s| s.to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "unknown".into());
            let status = c.status.unwrap_or_default();
            let running = state.eq_ignore_ascii_case("running");
            let stack = network_stack_from_labels(&c.labels);
            let created = c
                .created
                .and_then(|ts| Utc.timestamp_opt(ts, 0).single())
                .map(|dt| {
                    dt.with_timezone(&Local)
                        .format("%Y-%m-%d %H:%M:%S")
                        .to_string()
                })
                .unwrap_or_else(|| "—".into());
            rows.push(ContainerRow {
                id,
                full_id,
                names,
                stack,
                image,
                state,
                status,
                running,
                created,
            });
        }
        Ok(rows)
    }

    pub async fn start_container(&self, container_id: &str) -> Result<(), DockerError> {
        self.inner
            .start_container(container_id, None::<StartContainerOptions>)
            .await?;
        Ok(())
    }

    pub async fn stop_container(&self, container_id: &str) -> Result<(), DockerError> {
        self.inner
            .stop_container(container_id, Some(StopContainerOptions::default()))
            .await?;
        Ok(())
    }

    pub async fn pause_container(&self, container_id: &str) -> Result<(), DockerError> {
        self.inner.pause_container(container_id).await?;
        Ok(())
    }

    pub async fn unpause_container(&self, container_id: &str) -> Result<(), DockerError> {
        self.inner.unpause_container(container_id).await?;
        Ok(())
    }

    pub async fn kill_container(&self, container_id: &str) -> Result<(), DockerError> {
        self.inner
            .kill_container(
                container_id,
                Some(KillContainerOptions {
                    signal: "SIGKILL".into(),
                }),
            )
            .await?;
        Ok(())
    }

    /// Removes the container; `force` matches Docker’s kill-then-remove when still running.
    pub async fn remove_container(&self, container_id: &str) -> Result<(), DockerError> {
        self.inner
            .remove_container(
                container_id,
                Some(RemoveContainerOptions {
                    force: true,
                    ..Default::default()
                }),
            )
            .await?;
        Ok(())
    }

    /// Full container inspect for the detail view: start time, mounts, network endpoints, and pretty JSON.
    pub async fn inspect_container_detail(
        &self,
        container_id: &str,
    ) -> Result<(ContainerInspectSnapshot, String), DockerError> {
        let ins = self
            .inner
            .inspect_container(container_id, None::<InspectContainerOptions>)
            .await?;
        let inspect_json =
            serde_json::to_string_pretty(&ins).map_err(|e| DockerError::Json(e.to_string()))?;
        let started_at = format_container_started_at_display(
            ins.state.as_ref().and_then(|s| s.started_at.as_ref()),
        );
        let published_ports =
            published_ports_display(ins.network_settings.as_ref().and_then(|n| n.ports.as_ref()));
        let mounts = container_mount_rows_from_inspect(&ins.mounts.unwrap_or_default());
        let networks = container_network_rows_from_inspect(ins.network_settings.as_ref());
        Ok((
            ContainerInspectSnapshot {
                started_at,
                published_ports,
                mounts,
                networks,
            },
            inspect_json,
        ))
    }

    /// Recent container logs (stdout and stderr), newest tail only (see [`LogsOptions::tail`]).
    pub async fn container_logs(&self, container_id: &str) -> Result<String, DockerError> {
        let options = Some(LogsOptions {
            stdout: true,
            stderr: true,
            follow: false,
            tail: "10000".into(),
            ..Default::default()
        });
        let mut stream = self.inner.logs(container_id, options);
        let mut out = String::new();
        while let Some(item) = stream.next().await {
            let chunk = item?;
            let bytes = match &chunk {
                LogOutput::StdOut { message }
                | LogOutput::StdErr { message }
                | LogOutput::StdIn { message }
                | LogOutput::Console { message } => message,
            };
            out.push_str(&String::from_utf8_lossy(bytes.as_ref()));
        }
        Ok(out)
    }

    /// One-shot resource stats (`stream: false`, `one_shot: true`), formatted for the Stats tab.
    pub async fn container_stats(
        &self,
        container_id: &str,
    ) -> Result<ContainerStatsSnapshot, DockerError> {
        let options = Some(StatsOptions {
            stream: false,
            one_shot: true,
        });
        let mut stream = self.inner.stats(container_id, options);
        match stream.next().await {
            Some(item) => Ok(format_container_stats(&item?)),
            None => Err(DockerError::Stats("no stats returned".into())),
        }
    }

    /// Inspect metadata for the Image details panel (ID, size, created, build string, labels).
    pub async fn inspect_image_detail(
        &self,
        image_ref: &str,
    ) -> Result<ImageDetailSnapshot, DockerError> {
        let ins: ImageInspect = self.inner.inspect_image(image_ref).await?;
        let raw_id = ins.id.clone().unwrap_or_default();
        let id = raw_id
            .strip_prefix("sha256:")
            .map(str::to_owned)
            .unwrap_or(raw_id);
        let size = ins.size.map(format_bytes).unwrap_or_else(|| "—".into());
        let created = ins
            .created
            .as_ref()
            .map(|dt| {
                dt.with_timezone(&Local)
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string()
            })
            .unwrap_or_else(|| "—".into());
        let labels_map = ins
            .config
            .as_ref()
            .and_then(|c| c.labels.as_ref())
            .cloned()
            .unwrap_or_default();
        let labels = format_volume_labels_csv(&labels_map);
        let build = image_build_display(&ins);
        let tags = ins
            .repo_tags
            .as_ref()
            .filter(|v| !v.is_empty())
            .map(|v| v.join(", "))
            .unwrap_or_else(|| "<none>".into());
        let (cmd, entrypoint, env, working_dir, user, expose, volume, shell, on_build) =
            dockerfile_fields_from_config(ins.config.as_ref());
        let history = self.inner.image_history(image_ref).await?;
        let layers = image_layers_from_history(history);
        Ok(ImageDetailSnapshot {
            tags,
            id,
            size,
            created,
            build,
            labels,
            cmd,
            entrypoint,
            env,
            working_dir,
            user,
            expose,
            volume,
            shell,
            on_build,
            layers,
        })
    }

    pub async fn list_images(&self) -> Result<Vec<ImageRow>, DockerError> {
        let options = Some(ListImagesOptions {
            all: true,
            ..Default::default()
        });
        let list = self.inner.list_images(options).await?;
        let mut rows = Vec::new();
        for img in list {
            let id = img.id.chars().take(12).collect::<String>();
            if img.repo_tags.is_empty() {
                rows.push(ImageRow {
                    id: id.clone(),
                    tag: "<none>".into(),
                    size: format_bytes(img.size),
                    created: format_ts(img.created),
                });
            } else {
                for rt in img.repo_tags {
                    rows.push(ImageRow {
                        id: id.clone(),
                        tag: rt.clone(),
                        size: format_bytes(img.size),
                        created: format_ts(img.created),
                    });
                }
            }
        }
        rows.sort_by(|a, b| a.tag.cmp(&b.tag).then_with(|| a.id.cmp(&b.id)));
        Ok(rows)
    }

    pub async fn list_networks(&self) -> Result<Vec<NetworkRow>, DockerError> {
        let list = self
            .inner
            .list_networks(None::<ListNetworksOptions>)
            .await?;
        Ok(network_rows_from_list(list))
    }

    /// Endpoints attached to this network (`GET /networks/{id}` inspect).
    pub async fn containers_in_network(
        &self,
        network_id: &str,
    ) -> Result<Vec<NetworkAttachedContainerRow>, DockerError> {
        let net = self
            .inner
            .inspect_network(network_id, None::<InspectNetworkOptions>)
            .await?;

        let mut rows: Vec<NetworkAttachedContainerRow> = net
            .containers
            .unwrap_or_default()
            .into_values()
            .filter_map(|c| {
                let name = c
                    .name
                    .as_deref()
                    .unwrap_or("")
                    .trim_start_matches('/')
                    .to_string();
                if name.is_empty() {
                    return None;
                }
                Some(NetworkAttachedContainerRow {
                    container_name: name,
                    ipv4_address: opt_addr_display(c.ipv4_address.as_deref()),
                    ipv6_address: opt_addr_display(c.ipv6_address.as_deref()),
                    mac_address: c
                        .mac_address
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "—".into()),
                })
            })
            .collect();

        rows.sort_by(|a, b| a.container_name.cmp(&b.container_name));
        Ok(rows)
    }

    pub async fn list_volumes(&self) -> Result<Vec<VolumeRow>, DockerError> {
        let (resp, containers) = tokio::try_join!(
            self.inner.list_volumes(None::<ListVolumesOptions>),
            self.inner.list_containers(Some(ListContainersOptions {
                all: true,
                ..Default::default()
            })),
        )?;
        let vols = resp.volumes.unwrap_or_default();
        let ref_by_name = volume_ref_counts_from_containers(&vols, &containers);
        Ok(volume_rows_from_list(vols, &ref_by_name))
    }

    /// Remove a volume (`force: false` so the engine rejects removal while still referenced).
    pub async fn remove_volume(&self, name: &str) -> Result<(), DockerError> {
        self.inner
            .remove_volume(name, Some(RemoveVolumeOptions { force: false }))
            .await?;
        Ok(())
    }

    /// Remove an image by ID or reference (`force: false` so the engine rejects removal when unsafe).
    pub async fn remove_image(&self, image_ref: &str) -> Result<(), DockerError> {
        self.inner
            .remove_image(
                image_ref,
                Some(RemoveImageOptions {
                    force: false,
                    noprune: false,
                    ..Default::default()
                }),
                None,
            )
            .await?;
        Ok(())
    }

    /// Containers that mount this volume (named volume or cluster volume).
    ///
    /// `GET /containers/json` already reports each container's `Mounts` with the `Type`, `Name`,
    /// `Destination`, `RW` and `Mode` fields this needs, so one request is enough. It used to
    /// inspect every container individually, which cost N+1 requests every time the volume detail
    /// panel refreshed. Verified equivalent to that implementation against a live daemon.
    pub async fn containers_using_volume(
        &self,
        volume_name: &str,
    ) -> Result<Vec<VolumeContainerMountRow>, DockerError> {
        let list = self
            .inner
            .list_containers(Some(ListContainersOptions {
                all: true,
                ..Default::default()
            }))
            .await?;
        Ok(volume_mount_rows_from_containers(&list, volume_name))
    }

    pub async fn load_dashboard(&self) -> Result<DashboardSnapshot, DockerError> {
        let (info, version) = tokio::try_join!(self.inner.info(), self.inner.version())?;
        let (vol_resp, net_list) = tokio::try_join!(
            self.inner.list_volumes(None::<ListVolumesOptions>),
            self.inner.list_networks(None::<ListNetworksOptions>)
        )?;

        let volumes_raw = vol_resp.volumes.unwrap_or_default();
        let mut stack_names = HashSet::new();
        for v in &volumes_raw {
            insert_stack_name_from_labels(&v.labels, &mut stack_names);
        }
        for n in &net_list {
            if let Some(ref labels) = n.labels {
                insert_stack_name_from_labels(labels, &mut stack_names);
            }
        }

        if let Ok(services) = self.inner.list_services(None::<ListServicesOptions>).await {
            for s in services {
                if let Some(spec) = s.spec
                    && let Some(lbl) = spec.labels
                {
                    insert_stack_name_from_labels(&lbl, &mut stack_names);
                }
            }
        }

        let containers = self
            .inner
            .list_containers(Some(ListContainersOptions {
                all: true,
                ..Default::default()
            }))
            .await
            .unwrap_or_default();
        for c in &containers {
            if let Some(ref labels) = c.labels {
                insert_stack_name_from_labels(labels, &mut stack_names);
            }
        }

        let stacks = stack_names.len().to_string();
        let ref_by_name = volume_ref_counts_from_containers(&volumes_raw, &containers);
        let vols = volume_rows_from_list(volumes_raw, &ref_by_name);
        let nets = network_rows_from_list(net_list);

        let environment = {
            let os = info.os_type.as_deref().unwrap_or("?");
            let arch = info.architecture.as_deref().unwrap_or("?");
            format!("{os} ({arch})")
        };

        let operating_system = {
            let mut s = info.operating_system.clone().unwrap_or_default();
            if let Some(ver) = info.os_version.clone().filter(|v| !v.is_empty()) {
                if !s.is_empty() {
                    s.push(' ');
                }
                s.push_str(&ver);
            }
            if s.is_empty() { "—".into() } else { s }
        };

        let (volume_plugins, network_plugins) = match &info.plugins {
            Some(p) => (
                p.volume
                    .as_ref()
                    .map(|v| v.join(", "))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "—".into()),
                p.network
                    .as_ref()
                    .map(|v| v.join(", "))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "—".into()),
            ),
            None => ("—".into(), "—".into()),
        };

        Ok(DashboardSnapshot {
            environment,
            endpoint_url: docker_endpoint_display(),
            containers_total: info
                .containers
                .map(|n| n.to_string())
                .unwrap_or_else(|| "—".into()),
            volumes_total: vols.len().to_string(),
            networks_total: nets.len().to_string(),
            stacks,
            images_total: info
                .images
                .map(|n| n.to_string())
                .unwrap_or_else(|| "—".into()),
            hostname: info.name.clone().unwrap_or_else(|| "—".into()),
            operating_system,
            kernel_version: info.kernel_version.clone().unwrap_or_else(|| "—".into()),
            cpu_total: info
                .ncpu
                .map(|n| n.to_string())
                .unwrap_or_else(|| "—".into()),
            memory_total: info
                .mem_total
                .map(format_mem_bytes)
                .unwrap_or_else(|| "—".into()),
            engine_version: version
                .version
                .clone()
                .or(info.server_version.clone())
                .unwrap_or_else(|| "—".into()),
            docker_root: info.docker_root_dir.clone().unwrap_or_else(|| "—".into()),
            storage_driver: info.driver.clone().unwrap_or_else(|| "—".into()),
            logging_driver: info.logging_driver.clone().unwrap_or_else(|| "—".into()),
            volume_plugins,
            network_plugins,
        })
    }
}

/// Label for the dashboard's endpoint row. Mirrors [`DockerClient::connect`]'s resolution order.
fn docker_endpoint_display() -> String {
    std::env::var("DOCKER_HOST").unwrap_or_else(|_| {
        if cfg!(windows) {
            "npipe:////./pipe/docker_engine".into()
        } else {
            "unix:///var/run/docker.sock".into()
        }
    })
}
fn format_bytes(n: i64) -> String {
    const KB: i64 = 1024;
    const MB: i64 = KB * 1024;
    const GB: i64 = MB * 1024;
    if n >= GB {
        format!("{:.2} GB", n as f64 / GB as f64)
    } else if n >= MB {
        format!("{:.2} MB", n as f64 / MB as f64)
    } else if n >= KB {
        format!("{:.1} KB", n as f64 / KB as f64)
    } else {
        format!("{n} B")
    }
}

fn format_mem_bytes(n: i64) -> String {
    const KIB: i64 = 1024;
    const MIB: i64 = KIB * 1024;
    const GIB: i64 = MIB * 1024;
    if n >= GIB {
        format!("{:.2} GiB", n as f64 / GIB as f64)
    } else if n >= MIB {
        format!("{:.2} MiB", n as f64 / MIB as f64)
    } else if n >= KIB {
        format!("{:.1} KiB", n as f64 / KIB as f64)
    } else {
        format!("{n} B")
    }
}

fn format_u64_bytes(n: u64) -> String {
    format_mem_bytes(n.min(i64::MAX as u64) as i64)
}

fn stats_aggregate_net_rx_tx(stats: &ContainerStatsResponse) -> (u64, u64) {
    let mut rx = 0u64;
    let mut tx = 0u64;
    for n in stats.networks.iter().flat_map(|m| m.values()) {
        rx = rx.saturating_add(n.rx_bytes.unwrap_or(0));
        tx = tx.saturating_add(n.tx_bytes.unwrap_or(0));
    }
    (rx, tx)
}

fn stats_blkio_read_write(blk: Option<&ContainerBlkioStats>) -> (u64, u64) {
    let mut read_b = 0u64;
    let mut write_b = 0u64;
    for e in blk
        .and_then(|b| b.io_service_bytes_recursive.as_deref())
        .unwrap_or_default()
    {
        let value = e.value.unwrap_or(0);
        match e.op.as_deref() {
            Some(op) if op.eq_ignore_ascii_case("read") => {
                read_b = read_b.saturating_add(value);
            }
            Some(op) if op.eq_ignore_ascii_case("write") => {
                write_b = write_b.saturating_add(value);
            }
            _ => {}
        }
    }
    (read_b, write_b)
}

fn stats_cpu_percent(s: &ContainerStatsResponse) -> f64 {
    let total_usage = |c: &Option<bollard::models::ContainerCpuStats>| {
        c.as_ref()
            .and_then(|c| c.cpu_usage.as_ref())
            .and_then(|u| u.total_usage)
            .unwrap_or(0)
    };
    let cpu_delta = total_usage(&s.cpu_stats).saturating_sub(total_usage(&s.precpu_stats));
    let system_cpu = |c: &Option<bollard::models::ContainerCpuStats>| {
        c.as_ref().and_then(|c| c.system_cpu_usage)
    };
    let system_delta = match (system_cpu(&s.cpu_stats), system_cpu(&s.precpu_stats)) {
        (Some(a), Some(b)) => a.saturating_sub(b),
        _ => return 0.0,
    };
    if system_delta == 0 {
        return 0.0;
    }
    let cpu_stats = s.cpu_stats.as_ref();
    let ncpu = cpu_stats
        .and_then(|c| c.cpu_usage.as_ref())
        .and_then(|u| u.percpu_usage.as_ref())
        .filter(|v| !v.is_empty())
        .map(|v| v.len() as u64)
        .or_else(|| cpu_stats.and_then(|c| c.online_cpus).map(u64::from))
        .unwrap_or(1)
        .max(1);
    (cpu_delta as f64 / system_delta as f64) * ncpu as f64 * 100.0
}

fn format_container_stats(stats: &ContainerStatsResponse) -> ContainerStatsSnapshot {
    let cpu = stats_cpu_percent(stats);
    let mem = stats.memory_stats.as_ref();
    let usage = mem.and_then(|m| m.usage).unwrap_or(0);
    let limit = mem.and_then(|m| m.limit).unwrap_or(0);
    let mem_line = if limit > 0 {
        let pct = (usage as f64 / limit as f64) * 100.0;
        format!(
            "{} / {} ({:.2}%)",
            format_u64_bytes(usage),
            format_u64_bytes(limit),
            pct
        )
    } else {
        format!("{} / —", format_u64_bytes(usage))
    };

    let (rx, tx) = stats_aggregate_net_rx_tx(stats);
    let net_line = format!("{} in / {} out", format_u64_bytes(rx), format_u64_bytes(tx));

    let (br, bw) = stats_blkio_read_write(stats.blkio_stats.as_ref());
    let blk_line = format!(
        "{} read / {} write",
        format_u64_bytes(br),
        format_u64_bytes(bw)
    );

    let pids = stats.pids_stats.as_ref();
    let pids_cur = pids
        .and_then(|p| p.current)
        .map(|n| n.to_string())
        .unwrap_or_else(|| "—".into());
    let pids_lim = pids
        .and_then(|p| p.limit)
        .filter(|&n| n > 0)
        .map(|n| n.to_string())
        .unwrap_or_else(|| "—".into());
    let pids_line = format!("{pids_cur} / {pids_lim}");

    let lines = vec![
        "Resource usage (one-shot)".to_string(),
        String::new(),
        format!("CPU %:          {cpu:.2}%"),
        format!("Memory:         {mem_line}"),
        format!("Network I/O:    {net_line}"),
        format!("Block I/O:      {blk_line}"),
        format!("PIDs:           {pids_line}"),
        String::new(),
        "CPU and memory % are computed from the last daemon sample (same idea as docker stats)."
            .to_string(),
    ];

    ContainerStatsSnapshot { lines }
}

fn format_volume_created(d: &DateTime<Utc>) -> String {
    d.with_timezone(&Local)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

fn format_ts(ts: i64) -> String {
    if ts <= 0 {
        return "—".into();
    }
    let Ok(now) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) else {
        return ts.to_string();
    };
    let now_secs = now.as_secs() as i64;
    let age = now_secs.saturating_sub(ts);
    if age < 60 {
        format!("{age}s ago")
    } else if age < 3600 {
        format!("{}m ago", age / 60)
    } else if age < 86400 {
        format!("{}h ago", age / 3600)
    } else {
        format!("{}d ago", age / 86400)
    }
}

/// Host port bindings from inspect `NetworkSettings.Ports` (`ip:host->container/proto`, comma-separated).
fn published_ports_display(ports: Option<&PortMap>) -> String {
    let Some(map) = ports else {
        return "—".into();
    };
    if map.is_empty() {
        return "—".into();
    }
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort();
    let mut parts: Vec<String> = Vec::new();
    for key in keys {
        let bindings = map.get(key.as_str()).and_then(|x| x.as_ref());
        match bindings {
            Some(bs) if !bs.is_empty() => {
                for b in bs {
                    let ip = b
                        .host_ip
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("0.0.0.0");
                    let Some(hp) = b.host_port.as_deref().filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    parts.push(format!("{ip}:{hp}->{key}"));
                }
            }
            _ => {
                parts.push(key.clone());
            }
        }
    }
    if parts.is_empty() {
        "—".into()
    } else {
        parts.join(", ")
    }
}

fn mount_type_display(t: Option<&str>) -> String {
    match t.filter(|s| !s.is_empty()) {
        None => "—".into(),
        Some(x) => x.to_string(),
    }
}

fn container_mount_rows_from_inspect(mounts: &[MountPoint]) -> Vec<ContainerDetailMountRow> {
    let mut rows: Vec<ContainerDetailMountRow> = mounts
        .iter()
        .map(|m| {
            let mount_type = mount_type_display(m.typ.as_deref());
            let source = m
                .name
                .clone()
                .or_else(|| m.source.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "—".into());
            let destination = m
                .destination
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "—".into());
            let rw =
                m.rw.map(|w| if w { "Yes".into() } else { "No".into() })
                    .unwrap_or_else(|| "—".into());
            ContainerDetailMountRow {
                mount_type,
                source,
                destination,
                rw,
            }
        })
        .collect();
    rows.sort_by(|a, b| {
        a.mount_type
            .cmp(&b.mount_type)
            .then_with(|| a.destination.cmp(&b.destination))
            .then_with(|| a.source.cmp(&b.source))
    });
    rows
}

fn container_network_rows_from_inspect(
    ns: Option<&NetworkSettings>,
) -> Vec<ContainerDetailNetworkRow> {
    let Some(ns) = ns else {
        return vec![];
    };
    let Some(map) = ns.networks.as_ref() else {
        return vec![];
    };
    let mut rows: Vec<ContainerDetailNetworkRow> = map
        .iter()
        .map(|(name, ep)| {
            let network_id = ep
                .network_id
                .as_deref()
                .map(|id| id.chars().take(12).collect::<String>())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "—".into());
            ContainerDetailNetworkRow {
                network_name: name.clone(),
                network_id,
                ipv4: ep.ip_address.clone().unwrap_or_else(|| "—".into()),
                ipv6: ep.global_ipv6_address.clone().unwrap_or_else(|| "—".into()),
                mac_address: ep.mac_address.clone().unwrap_or_else(|| "—".into()),
            }
        })
        .collect();
    rows.sort_by(|a, b| a.network_name.cmp(&b.network_name));
    rows
}

fn format_container_started_at_display(raw: Option<&String>) -> String {
    let Some(s) = raw else {
        return "—".into();
    };
    let t = s.trim();
    if t.is_empty() || t.starts_with("0001-01-01") {
        return "—".into();
    }
    match DateTime::parse_from_rfc3339(t) {
        Ok(dt) => dt
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string(),
        Err(_) => t.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bollard::models::ContainerSummary;

    fn mount(typ: &str, name: Option<&str>, dest: &str, rw: Option<bool>) -> MountPoint {
        MountPoint {
            typ: Some(typ.to_string()),
            name: name.map(str::to_string),
            destination: Some(dest.to_string()),
            rw,
            ..Default::default()
        }
    }

    fn container(name: &str, mounts: Vec<MountPoint>) -> ContainerSummary {
        ContainerSummary {
            names: Some(vec![format!("/{name}")]),
            mounts: Some(mounts),
            ..Default::default()
        }
    }

    #[test]
    fn volume_mount_rows_pick_out_the_named_volume_only() {
        let containers = vec![
            container(
                "web",
                vec![
                    mount("volume", Some("data"), "/var/data", Some(true)),
                    mount("bind", None, "/etc/hosts", Some(true)),
                    mount("volume", Some("other"), "/srv", Some(true)),
                ],
            ),
            container(
                "db",
                vec![mount("volume", Some("data"), "/mnt", Some(false))],
            ),
        ];

        let rows = volume_mount_rows_from_containers(&containers, "data");

        assert_eq!(rows.len(), 2, "bind mounts and other volumes are excluded");
        assert_eq!(rows[0].container_name, "db", "sorted by container name");
        assert_eq!(rows[0].read_only, "Yes", "RW: false means read-only");
        assert_eq!(rows[1].container_name, "web");
        assert_eq!(rows[1].mounted_at, "/var/data");
        assert_eq!(rows[1].read_only, "No");
    }

    #[test]
    fn volume_mount_rows_include_cluster_volumes_and_skip_unnamed_containers() {
        let containers = vec![
            container(
                "swarm-task",
                vec![mount("cluster", Some("data"), "/d", None)],
            ),
            ContainerSummary {
                names: None,
                mounts: Some(vec![mount("volume", Some("data"), "/d", None)]),
                ..Default::default()
            },
        ];

        let rows = volume_mount_rows_from_containers(&containers, "data");

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].container_name, "swarm-task");
        assert_eq!(
            rows[0].read_only, "—",
            "RW absent and no Mode to infer from"
        );
    }

    #[test]
    fn volume_ref_counts_report_zero_for_volumes_nothing_mounts() {
        let volumes = vec![
            Volume {
                name: "used".into(),
                ..Default::default()
            },
            Volume {
                name: "unused".into(),
                ..Default::default()
            },
        ];
        let containers = vec![
            container("a", vec![mount("volume", Some("used"), "/x", Some(true))]),
            container("b", vec![mount("volume", Some("used"), "/y", Some(true))]),
            container("c", vec![mount("bind", None, "/z", Some(true))]),
        ];

        let counts = volume_ref_counts_from_containers(&volumes, &containers);

        assert_eq!(
            counts.get("used"),
            Some(&2),
            "counts every mounting container"
        );
        assert_eq!(
            counts.get("unused"),
            Some(&0),
            "listed volumes get an explicit 0, not a missing entry"
        );
    }

    #[test]
    fn read_only_falls_back_to_the_mode_string() {
        let mut m = mount("volume", Some("data"), "/d", None);
        m.mode = Some("z,ro".into());
        assert_eq!(mount_point_read_only_display(&m), "Yes");

        m.mode = Some("z".into());
        assert_eq!(mount_point_read_only_display(&m), "—");
    }

    #[test]
    fn exposed_ports_and_volumes_render_sorted() {
        assert_eq!(
            sorted_csv_display(&Some(vec!["80/tcp".into(), "22/tcp".into()])),
            "22/tcp, 80/tcp"
        );
        assert_eq!(sorted_csv_display(&Some(vec![])), "—");
        assert_eq!(sorted_csv_display(&None), "—");
    }

    #[test]
    fn ipam_config_splits_into_ipv4_and_ipv6_columns() {
        let ipam = Some(Ipam {
            config: Some(vec![
                bollard::models::IpamConfig {
                    subnet: Some("172.18.0.0/16".into()),
                    gateway: Some("172.18.0.1".into()),
                    ..Default::default()
                },
                bollard::models::IpamConfig {
                    subnet: Some("fd00::/64".into()),
                    gateway: Some("fd00::1".into()),
                    ..Default::default()
                },
            ]),
            ..Default::default()
        });

        let (v4_sub, v4_gw, v6_sub, v6_gw) = ipam_columns(&ipam);

        assert_eq!(v4_sub, "172.18.0.0/16");
        assert_eq!(v4_gw, "172.18.0.1");
        assert_eq!(v6_sub, "fd00::/64");
        assert_eq!(v6_gw, "fd00::1");
        assert_eq!(
            ipam_columns(&None),
            ("—".into(), "—".into(), "—".into(), "—".into())
        );
    }

    #[test]
    fn image_layers_are_ordered_base_first() {
        let history = vec![
            ImageHistoryResponseItem {
                created_by: "newest".into(),
                size: 10,
                ..Default::default()
            },
            ImageHistoryResponseItem {
                created_by: "oldest".into(),
                size: 20,
                ..Default::default()
            },
        ];

        let layers = image_layers_from_history(history);

        assert_eq!(layers[0].order, 1);
        assert_eq!(layers[0].layer, "oldest", "Docker returns newest-first");
        assert_eq!(layers[1].order, 2);
        assert_eq!(layers[1].layer, "newest");
    }

    #[test]
    fn system_networks_sort_ahead_of_user_networks() {
        let rows = network_rows_from_list(vec![
            Network {
                name: Some("app_net".into()),
                ..Default::default()
            },
            Network {
                name: Some("bridge".into()),
                ..Default::default()
            },
        ]);
        assert_eq!(rows[0].name, "bridge");
        assert!(rows[0].is_system);
        assert!(!rows[1].is_system);
    }
}
