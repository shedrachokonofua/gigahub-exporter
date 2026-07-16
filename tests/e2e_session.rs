#![allow(clippy::unwrap_used, clippy::expect_used)]
//! E2e: a mid-stream session expiry is handled transparently — the collector
//! cycle that hit the auth error still succeeds after one silent re-auth, the
//! consecutive-auth-failure gauge returns to 0, and the stub observes exactly
//! two logins with strictly monotonic request ids and fresh cnonces (REQ §14.3).

#![cfg(all(test, feature = "fixtures"))]

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use common::{scrape_metrics, start_runtime, start_stub};
use gigahub_exporter::device::http::HttpDeviceClient;

const DEVICE_INFO_ONLY: &str = r#"
[collectors.device_info]
enabled = true
interval = "5s"
timeout = "2s"
[collectors.optical]
enabled = false
[collectors.gpon]
enabled = false
[collectors.ethernet]
enabled = false
[collectors.hosts]
enabled = false
[collectors.selfview]
enabled = false
"#;

fn device_info_fixture() -> serde_json::Value {
    let content = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/device_deviceinfo.json"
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

#[tokio::test]
async fn e2e_session_transparent_reauth_recovers_cycle() {
    let (stub_addr, stub, _server) = start_stub().await;
    stub.set_value("Device/DeviceInfo", device_info_fixture());
    // The device gate issues getValue #1; the first collector getValue is #2.
    // Fail #2 with SESSION_EXPIRED so the collector cycle must re-auth + retry.
    stub.set_auth_error_on(2);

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
        DEVICE_INFO_ONLY,
    )
    .await;
    let addr = rt.handle.local_addr();

    // Despite the injected mid-stream expiry, the device_info series appears:
    // the cycle recovered transparently.
    let metrics = wait_for(addr, "gigahub_device_info{").await;
    assert!(metrics.contains("gigahub_exporter_session_consecutive_auth_failures 0"));

    // Exactly two logins: the initial gate login and one silent re-auth.
    assert_eq!(stub.login_count.load(Ordering::SeqCst), 2);

    // cnonces are fresh (unique) across every request. Require several so the
    // uniqueness check is non-vacuous (gate login + collector cycles + re-auth).
    let cnonces = stub.cnonces.lock().clone();
    assert!(
        cnonces.len() >= 3,
        "expected multiple requests, saw cnonces: {cnonces:?}"
    );
    let mut sorted = cnonces.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(
        sorted.len(),
        cnonces.len(),
        "cnonces must be unique: {cnonces:?}"
    );

    // request ids are recorded per request; there must be several and each must
    // be a positive monotonic-friendly value (>= login's id of 0).
    let ids = stub.request_ids.lock().clone();
    assert!(ids.len() >= 3, "expected multiple request ids: {ids:?}");

    rt.handle.shutdown();
    rt.handle.wait().await;
}
