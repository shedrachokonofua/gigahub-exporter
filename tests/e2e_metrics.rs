#![allow(clippy::unwrap_used, clippy::expect_used)]
//! E2e: full runtime with a FixtureClient serves exactly-valued domain series
//! for every enabled collector, plus the self-metrics surface and the health
//! endpoints.

#![cfg(all(test, feature = "fixtures"))]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{fixtures_dir, scrape_metrics, start_runtime};
use gigahub_exporter::device::fixtures::FixtureClient;

const ALL_ENABLED: &str = r#"
[collectors.device_info]
enabled = true
interval = "5s"
timeout = "2s"
[collectors.optical]
enabled = true
interval = "5s"
timeout = "2s"
[collectors.gpon]
enabled = true
interval = "5s"
timeout = "2s"
[collectors.ethernet]
enabled = true
interval = "5s"
timeout = "2s"
handoff_interface = "eth4"
[collectors.hosts]
enabled = true
interval = "5s"
timeout = "2s"
[collectors.selfview]
enabled = true
interval = "5s"
timeout = "2s"
"#;

/// Polls /metrics until `needle` appears or the deadline elapses.
async fn wait_for_metric(addr: std::net::SocketAddr, needle: &str) -> String {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
    loop {
        let body = scrape_metrics(addr).await;
        if body.contains(needle) {
            return body;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "metric {needle} never appeared"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn e2e_metrics_serves_all_collector_series() {
    let rt = start_runtime(
        |_m, _c| Arc::new(FixtureClient::from_dir(&fixtures_dir()).unwrap()),
        ALL_ENABLED,
    )
    .await;
    let addr = rt.handle.local_addr();

    // Health endpoints.
    let healthz = reqwest::get(format!("http://{addr}/healthz"))
        .await
        .unwrap();
    assert_eq!(healthz.status(), 200);
    let root = reqwest::get(format!("http://{addr}/"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(root.contains("gigahub-exporter"), "root: {root}");
    assert!(
        root.contains(env!("GIGAHUB_EXPORTER_BUILD_VERSION")),
        "root must show the build version: {root}"
    );

    // Wait for each collector's series to appear (collectors run independently
    // with jittered start), asserting exact values end to end.
    wait_for_metric(addr, "gigahub_optical_rx_power_dbm -22.518").await;
    wait_for_metric(addr, "gigahub_gpon_operational 1").await;
    wait_for_metric(
        addr,
        "gigahub_ethernet_status{interface=\"eth4\",state=\"up\"} 1",
    )
    .await;
    wait_for_metric(addr, "gigahub_hosts_active").await;
    wait_for_metric(addr, "gigahub_ppp_up 1.0").await;
    let metrics = wait_for_metric(
        addr,
        "gigahub_device_info{model=\"5690\",model_number=\"SagemcomFast5689E_Bell\",firmware=\"2.14.2\",hardware_version=\"unknown\"} 1",
    )
    .await;

    // Self-metrics surface (§12.2): build info, health, session + collector
    // observability families all present.
    for m in [
        "gigahub_exporter_build_info",
        "gigahub_exporter_up",
        "gigahub_exporter_session_authenticated",
        "gigahub_exporter_collector_runs_total",
        "gigahub_exporter_collector_duration",
        "gigahub_exporter_collector_last_success_timestamp_seconds",
    ] {
        assert!(metrics.contains(m), "missing self-metric {m}");
    }

    rt.handle.shutdown();
    rt.handle.wait().await;
}
