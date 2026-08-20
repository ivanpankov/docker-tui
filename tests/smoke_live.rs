use docker_tui::docker::DockerClient;

/// Exercises every `DockerClient` call against the local daemon. Ignored by default because it
/// needs a reachable Docker socket; run with `cargo test -- --ignored --nocapture` after a
/// `bollard` bump to confirm the wire types still deserialize.
#[tokio::test]
#[ignore = "requires a running Docker daemon"]
async fn live_daemon_calls_all_succeed() {
    let c = DockerClient::connect().expect("connect");
    let d = c.load_dashboard().await.expect("dashboard");
    println!(
        "dashboard: engine={} containers={} volumes={} networks={} images={} stacks={}",
        d.engine_version,
        d.containers_total,
        d.volumes_total,
        d.networks_total,
        d.images_total,
        d.stacks
    );

    let cs = c.list_containers(true).await.expect("containers");
    println!("containers={}", cs.len());
    for r in cs.iter().take(3) {
        println!(
            "  {} state={} running={} status={}",
            r.names, r.state, r.running, r.status
        );
    }

    let imgs = c.list_images().await.expect("images");
    println!("images={}", imgs.len());
    for r in imgs.iter().take(3) {
        println!("  {} {} {}", r.tag, r.size, r.created);
    }

    let nets = c.list_networks().await.expect("networks");
    println!("networks={}", nets.len());
    for r in nets.iter().take(3) {
        println!(
            "  {} {} v4={} sys={}",
            r.name, r.driver, r.ipv4_subnet, r.is_system
        );
    }

    let vols = c.list_volumes().await.expect("volumes");
    println!("volumes={}", vols.len());
    for r in vols.iter().take(5) {
        println!("  {} unused={} stack={}", r.name, r.unused, r.stack);
    }

    if let Some(v) = vols.first() {
        let m = c
            .containers_using_volume(&v.name)
            .await
            .expect("vol mounts");
        println!("mounts of {}: {:?}", v.name, m);
    }
    if let Some(n) = nets.iter().find(|n| n.name == "bridge") {
        println!(
            "bridge attached={:?}",
            c.containers_in_network(&n.id)
                .await
                .expect("net containers")
        );
    }
    if let Some(i) = imgs.iter().find(|i| i.tag != "<none>") {
        let d = c.inspect_image_detail(&i.tag).await.expect("image inspect");
        println!(
            "image {} build={} layers={} expose={} vol={} cmd={} entry={}",
            d.tags,
            d.build,
            d.layers.len(),
            d.expose,
            d.volume,
            d.cmd,
            d.entrypoint
        );
    }
    if let Some(r) = cs.iter().find(|r| r.running) {
        let (snap, json) = c
            .inspect_container_detail(&r.full_id)
            .await
            .expect("inspect");
        println!(
            "inspect {}: started={} ports={} mounts={} nets={} json_len={}",
            r.names,
            snap.started_at,
            snap.published_ports,
            snap.mounts.len(),
            snap.networks.len(),
            json.len()
        );
        for m in &snap.mounts {
            println!(
                "   mount type={} src={} dst={} rw={}",
                m.mount_type, m.source, m.destination, m.rw
            );
        }
        let logs = c.container_logs(&r.full_id).await.expect("logs");
        println!("logs len={}", logs.len());
        let st = c.container_stats(&r.full_id).await.expect("stats");
        for l in &st.lines {
            println!("   {l}");
        }
    } else {
        println!("!! no running container: stats/logs/inspect paths not exercised");
    }
}

