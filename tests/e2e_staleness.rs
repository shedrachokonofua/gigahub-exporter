#![allow(clippy::unwrap_used, clippy::expect_used)]
//! E2e: after a successful cycle, a permanent device outage keeps the cached
//! series serving with prior values, grows collector_cache_age_seconds, flips
//! gigahub_exporter_up to 0, and leaves /readyz at 200 (device down != exporter
//! down, REQ §14.2).

#![cfg(all(test, feature = "fixtures"))]

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use common::{scrape_metrics, start_runtime, start_stub};
use gigahub_exporter::device::http::HttpDeviceClient;

const OPTICAL_ONLY: &str = r#"
[collectors.device_info]
enabled = false
[collectors.optical]
enabled = true
interval = "5s"
timeout = "2s"
[collectors.gpon]
enabled = false
[collectors.ethernet]
enabled = false
[collectors.hosts]
enabled = false
[collectors.selfview]
enabled = false
"#;

fn optical_fixture() -> serde_json::Value {
    let content = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/device_optical.json"
    ))
    .unwrap();
    serde_json::from_str(&content).unwrap()
}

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

/// Extracts the float value of a single-sample metric line beginning `name `.
fn metric_value(body: &str, name: &str) -> f64 {
    body.lines()
        .find(|l| l.starts_with(name) && !l.starts_with('#'))
        .and_then(|l| l.rsplit(' ').next())
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or_else(|| panic!("metric {name} not found in:\n{body}"))
}

#[tokio::test]
async fn e2e_staleness_serves_last_known_good_and_flips_up() {
    let (stub_addr, stub, _server) = start_stub().await;
    stub.set_value("Device/Optical", optical_fixture());

    // Build the device client inside the factory so it shares the runtime's own
    // SelfMetrics — that is the surface `/metrics` serves, so `gigahub_exporter_up`
    // reflects device call outcomes.
    let stub_addr_c = stub_addr.clone();
    let rt = start_runtime(
        move |m, c| {
            Arc::new(
                HttpDeviceClient::new(
                    "http",
                    &stub_addr_c,
                    false,
                    common::make_creds(),
                    m.session_metrics(),
                    m.clone(),
                    c.clone(),
                    Duration::from_secs(2),
                    4,
                )
                .unwrap(),
            )
        },
        OPTICAL_ONLY,
    )
    .await;
    let addr = rt.handle.local_addr();

    // First successful cycle populates the optical series; up becomes 1 once a
    // device call has succeeded.
    wait_for(addr, "gigahub_optical_rx_power_dbm -22.518").await;
    wait_for(addr, "gigahub_exporter_up 1").await;

    // Permanent outage: every getValue now errors.
    stub.getvalue_error_all.store(true, Ordering::SeqCst);

    // Wait for up to flip to 0 (next cycle after the error takes effect).
    let stale = wait_for(addr, "gigahub_exporter_up 0").await;

    // Last-known-good persists: the optical series is still served.
    assert!(
        stale.contains("gigahub_optical_rx_power_dbm -22.518"),
        "cached optical series must persist during outage:\n{stale}"
    );

    // Cache age grows across scrapes.
    let age1 = metric_value(
        &scrape_metrics(addr).await,
        "gigahub_exporter_collector_cache_age_seconds{collector=\"optical\"}",
    );
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let age2 = metric_value(
        &scrape_metrics(addr).await,
        "gigahub_exporter_collector_cache_age_seconds{collector=\"optical\"}",
    );
    assert!(age2 > age1, "cache age must grow: {age1} -> {age2}");

    // Readyz stays 200: the exporter is alive even though the device is down.
    let readyz = reqwest::get(format!("http://{addr}/readyz")).await.unwrap();
    assert_eq!(readyz.status(), 200);

    rt.handle.shutdown();
    rt.handle.wait().await;
}
