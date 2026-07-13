#![allow(clippy::unwrap_used, clippy::expect_used)]
//! E2e: one collector's device failure leaves the other collectors' series
//! served, and a never-successful collector emits no domain series (absence
//! semantics, REQ §9.3).

#![cfg(all(test, feature = "fixtures"))]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{fixtures_dir, scrape_metrics, start_runtime};
use gigahub_exporter::device::DeviceError;
use gigahub_exporter::device::fixtures::FixtureClient;

const CONFIG: &str = r#"
[collectors.device_info]
enabled = false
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
enabled = false
[collectors.selfview]
enabled = false
"#;

async fn wait_for(addr: std::net::SocketAddr, needle: &str) -> String {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
    loop {
        let body = scrape_metrics(addr).await;
        if body.contains(needle) {
            return body;
        }
        assert!(tokio::time::Instant::now() < deadline, "{needle} missing");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn e2e_isolation_optical_failure_leaves_others_served() {
    let rt = start_runtime(
        |_m, _c| {
            let client = Arc::new(FixtureClient::from_dir(&fixtures_dir()).unwrap());
            client.with_error("Device/Optical", DeviceError::Timeout);
            client
        },
        CONFIG,
    )
    .await;
    let addr = rt.handle.local_addr();

    // Ethernet + gpon still serve their series despite optical failing. Wait for
    // each independently (collectors start with jitter).
    wait_for(addr, "gigahub_gpon_operational 1").await;
    wait_for(
        addr,
        "gigahub_ethernet_status{interface=\"eth4\",state=\"up\"} 1",
    )
    .await;

    // Wait until optical's failure has actually been observed (a timeout-classed
    // run recorded) — only then is its absence meaningful rather than a race.
    let metrics = wait_for(
        addr,
        "gigahub_exporter_collector_runs_total{collector=\"optical\",result=\"timeout\"}",
    )
    .await;

    // Optical never succeeded => no optical domain series at all (REQ §9.3).
    assert!(
        !metrics.contains("gigahub_optical_rx_power_dbm"),
        "optical must be absent after a failed run: {metrics}"
    );
    // Siblings remain served in the same scrape.
    assert!(metrics.contains("gigahub_gpon_operational 1"));
    assert!(metrics.contains("gigahub_ethernet_status{interface=\"eth4\",state=\"up\"} 1"));

    rt.handle.shutdown();
    rt.handle.wait().await;
}
