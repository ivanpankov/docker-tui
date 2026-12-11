//! Golden-file test over every screen the TUI can draw.
//!
//! Renders each view, detail panel, sub-tab and modal into a fixed 140x45 buffer and compares the
//! result against `tests/snapshots/screens.txt`. A refactor that is meant to preserve appearance
//! shows up as an empty diff; one that changes it has to say so by updating the golden file.
//!
//! Regenerate after an intentional visual change:
//!
//! ```text
//! UPDATE_SNAPSHOTS=1 cargo test --test render_snapshot
//! ```
use docker_tui::app::AppState;
use docker_tui::docker::types::*;
use docker_tui::events::{AppScreen, ContainerDetailTab, MainView};
use ratatui::{Terminal, backend::TestBackend};

/// Collects rendered screens so they can be compared as one document rather than 20 assertions.
#[derive(Default)]
struct Screens(String);

impl Screens {
    fn add(&mut self, label: &str, state: &mut AppState) {
        use std::fmt::Write as _;
        let mut t = Terminal::new(TestBackend::new(140, 45)).unwrap();
        t.draw(|f| docker_tui::ui::draw(f, state)).unwrap();
        let buf = t.backend().buffer();
        let _ = writeln!(self.0, "=== {label} ===");
        for y in 0..buf.area.height {
            let row: String = (0..buf.area.width)
                .map(|x| {
                    buf.cell((x, y))
                        .map(|c| c.symbol())
                        .unwrap_or(" ")
                        .to_string()
                })
                .collect();
            let _ = writeln!(self.0, "|{}|", row.trim_end());
        }
    }
}

fn populated() -> AppState {
    let mut s = AppState::new();
    s.dashboard = Some(DashboardSnapshot {
        environment: "linux (amd64)".into(),
        endpoint_url: "unix:///var/run/docker.sock".into(),
        containers_total: "4".into(),
        volumes_total: "9".into(),
        networks_total: "6".into(),
        stacks: "4".into(),
        images_total: "23".into(),
        hostname: "host".into(),
        operating_system: "Arch Linux".into(),
        kernel_version: "6.6".into(),
        cpu_total: "8".into(),
        memory_total: "16 GB".into(),
        engine_version: "29.7.2".into(),
        docker_root: "/var/lib/docker".into(),
        storage_driver: "overlay2".into(),
        logging_driver: "json-file".into(),
        volume_plugins: "local".into(),
        network_plugins: "bridge".into(),
    });
    s.containers = vec![
        ContainerRow {
            id: "abc123456789".into(),
            full_id: "abc123456789ff".into(),
            names: "web".into(),
            stack: "app".into(),
            image: "nginx:latest".into(),
            state: "running".into(),
            status: "Up 3 minutes".into(),
            running: true,
            created: "2026-08-20 10:00:00".into(),
        },
        ContainerRow {
            id: "def123456789".into(),
            full_id: "def123456789ff".into(),
            names: "db".into(),
            stack: "app".into(),
            image: "postgres:16".into(),
            state: "exited".into(),
            status: "Exited (0)".into(),
            running: false,
            created: "2026-08-19 09:00:00".into(),
        },
        ContainerRow {
            id: "fed123456789".into(),
            full_id: "fed123456789ff".into(),
            names: "proxy".into(),
            stack: "—".into(),
            image: "traefik:3".into(),
            state: "running".into(),
            status: "Up 2 hours".into(),
            running: true,
            created: "2026-08-18 08:00:00".into(),
        },
    ];
    s.images = vec![ImageRow {
        id: "aaa111222333".into(),
        tag: "nginx:latest".into(),
        size: "142 MB".into(),
        created: "3d ago".into(),
    }];
    s.networks = vec![
        NetworkRow {
            id: "netid0000001".into(),
            name: "bridge".into(),
            driver: "bridge".into(),
            scope: "local".into(),
            attachable: "No".into(),
            internal: "No".into(),
            stack: "—".into(),
            ipv4_subnet: "172.17.0.0/16".into(),
            ipv4_gateway: "172.17.0.1".into(),
            ipv6_subnet: "—".into(),
            ipv6_gateway: "—".into(),
            is_system: true,
        },
        NetworkRow {
            id: "netid0000002".into(),
            name: "app_net".into(),
            driver: "overlay".into(),
            scope: "swarm".into(),
            attachable: "Yes".into(),
            internal: "No".into(),
            stack: "app".into(),
            ipv4_subnet: "10.0.1.0/24".into(),
            ipv4_gateway: "10.0.1.1".into(),
            ipv6_subnet: "—".into(),
            ipv6_gateway: "—".into(),
            is_system: false,
        },
    ];
    s.volumes = vec![VolumeRow {
        name: "app_data".into(),
        driver: "local".into(),
        mountpoint: "/var/lib/docker/volumes/app_data/_data".into(),
        stack: "app".into(),
        created: "2026-08-01 12:00:00".into(),
        labels: "com.docker.compose.project=app".into(),
        unused: false,
    }];
    s
}

/// Row of the first real item in a list. Containers are grouped by stack, so row 0 there is the
/// `app` header and the first container (`web`) is row 1.
fn first_item_row(view: MainView) -> usize {
    match view {
        MainView::Containers => 1,
        _ => 0,
    }
}

#[test]
fn every_screen_matches_its_snapshot() {
    let mut out = Screens::default();
    for view in [
        MainView::Dashboard,
        MainView::Containers,
        MainView::Images,
        MainView::Networks,
        MainView::Volumes,
    ] {
        let mut s = populated();
        s.view = view;
        s.screen = AppScreen::List;
        s.table_state.select(Some(first_item_row(view)));
        out.add(&format!("list {view:?}"), &mut s);

        s.screen = AppScreen::Detail;
        out.add(&format!("detail {view:?}"), &mut s);
    }

    // container sub-tabs
    for tab in [
        ContainerDetailTab::Details,
        ContainerDetailTab::Logs,
        ContainerDetailTab::Inspect,
        ContainerDetailTab::Stats,
    ] {
        let mut s = populated();
        s.view = MainView::Containers;
        s.screen = AppScreen::Detail;
        s.table_state
            .select(Some(first_item_row(MainView::Containers)));
        s.container_detail_tab = tab;
        s.container_inspect_id = Some("abc123456789".into());
        s.container_inspect = Some(ContainerInspectSnapshot {
            started_at: "2026-08-20 10:00:00".into(),
            published_ports: "0.0.0.0:8080->80/tcp".into(),
            mounts: vec![ContainerDetailMountRow {
                mount_type: "volume".into(),
                source: "app_data".into(),
                destination: "/data".into(),
                rw: "Yes".into(),
            }],
            networks: vec![ContainerDetailNetworkRow {
                network_name: "app_net".into(),
                network_id: "netid0000002".into(),
                ipv4: "10.0.1.5".into(),
                ipv6: "—".into(),
                mac_address: "02:42:0a:00:01:05".into(),
            }],
        });
        s.container_inspect_json = Some("{\n  \"Id\": \"abc\"\n}".into());
        s.container_logs = Some("line one\nline two\nline three".into());
        s.container_logs_for_id = Some("abc123456789".into());
        s.container_stats = Some(ContainerStatsSnapshot {
            lines: vec!["CPU %: 1.23%".into(), "Memory: 17 MiB".into()],
        });
        s.container_stats_for_id = Some("abc123456789".into());
        out.add(&format!("container tab {tab:?}"), &mut s);
    }

    // image detail, volume detail with mounts, network detail with containers
    let mut s = populated();
    s.view = MainView::Images;
    s.screen = AppScreen::Detail;
    s.table_state.select(Some(0));
    s.image_detail_ref = Some("nginx:latest".into());
    s.image_detail = Some(ImageDetailSnapshot {
        tags: "nginx:latest".into(),
        id: "aaa111222333".into(),
        size: "142 MB".into(),
        created: "3d ago".into(),
        build: "linux, amd64".into(),
        labels: "maintainer=nginx".into(),
        cmd: "nginx -g daemon off;".into(),
        entrypoint: "/docker-entrypoint.sh".into(),
        env: vec!["PATH=/usr/bin".into(), "NGINX_VERSION=1.27".into()],
        working_dir: "/".into(),
        user: "—".into(),
        expose: "80/tcp".into(),
        volume: "—".into(),
        shell: "—".into(),
        on_build: "—".into(),
        layers: vec![
            ImageLayerRow {
                order: 1,
                size: "77 MB".into(),
                layer: "ADD file:...".into(),
            },
            ImageLayerRow {
                order: 2,
                size: "0 B".into(),
                layer: "CMD [\"nginx\"]".into(),
            },
        ],
    });
    out.add("image detail loaded", &mut s);
    s.image_delete_confirm = true;
    out.add("image delete confirm", &mut s);

    let mut s = populated();
    s.view = MainView::Volumes;
    s.screen = AppScreen::Detail;
    s.table_state.select(Some(0));
    s.volume_mount_users_volume = Some("app_data".into());
    s.volume_mount_users = Some(vec![VolumeContainerMountRow {
        container_name: "web".into(),
        mounted_at: "/data".into(),
        read_only: "No".into(),
    }]);
    out.add("volume detail with mounts", &mut s);

    let mut s = populated();
    s.view = MainView::Networks;
    s.screen = AppScreen::Detail;
    s.table_state.select(Some(1));
    s.network_containers_network_id = Some("netid0000002".into());
    s.network_containers = Some(vec![NetworkAttachedContainerRow {
        container_name: "web".into(),
        ipv4_address: "10.0.1.5".into(),
        ipv6_address: "—".into(),
        mac_address: "02:42:0a:00:01:05".into(),
    }]);
    out.add("network detail with containers", &mut s);

    let mut s = populated();
    s.error_banner = Some("dashboard: connection refused".into());
    out.add("error banner", &mut s);

    let mut s = populated();
    s.view = MainView::Containers;
    s.screen = AppScreen::List;
    s.table_state
        .select(Some(first_item_row(MainView::Containers)));
    s.container_action_pending = Some("abc123456789".into());
    out.add("container action pending", &mut s);

    let mut s = populated();
    s.view = MainView::Containers;
    s.screen = AppScreen::List;
    s.table_state.select(Some(0));
    out.add("containers stack header selected", &mut s);
    s.collapsed_stacks.insert("app".into());
    out.add("containers stack folded", &mut s);

    let golden =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots/screens.txt");
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::create_dir_all(golden.parent().unwrap()).unwrap();
        std::fs::write(&golden, &out.0).unwrap();
        eprintln!("wrote {}", golden.display());
        return;
    }

    let expected = std::fs::read_to_string(&golden).unwrap_or_else(|e| {
        panic!(
            "cannot read {}: {e}\nrun `UPDATE_SNAPSHOTS=1 cargo test --test render_snapshot` to create it",
            golden.display()
        )
    });
    if expected != out.0 {
        let first_diff = expected
            .lines()
            .zip(out.0.lines())
            .enumerate()
            .find(|(_, (a, b))| a != b);
        let detail = match first_diff {
            Some((n, (a, b))) => format!("line {}:\n  expected {a}\n  actual   {b}", n + 1),
            None => format!(
                "length differs: expected {} lines, got {}",
                expected.lines().count(),
                out.0.lines().count()
            ),
        };
        panic!(
            "rendered screens no longer match {}.\n{detail}\n\nIf this change was intended, \
             regenerate with UPDATE_SNAPSHOTS=1 cargo test --test render_snapshot",
            golden.display()
        );
    }
}
