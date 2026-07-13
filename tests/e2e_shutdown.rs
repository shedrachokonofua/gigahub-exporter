#![allow(clippy::unwrap_used, clippy::expect_used)]
//! E2e: graceful shutdown completes within shutdown_timeout even when a
//! collector is mid-flight, and /readyz stops returning 200 before exit.

#![cfg(all(test, feature = "fixtures"))]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{fixtures_dir, start_runtime};
use gigahub_exporter::device::fixtures::FixtureClient;

const CONFIG: &str = r#"
[collectors.device_info]
enabled = true
interval = "5s"
timeout = "2s"
[collectors.optical]
enabled = true
interval = "5s"
timeout = "5s"
[collectors.gpon]
enabled = false
[collectors.ethernet]
enabled = false
[collectors.hosts]
enabled = false
[collectors.selfview]
enabled = false
"#;

#[tokio::test]
async fn e2e_shutdown_is_prompt_and_flips_readyz() {
    let rt = start_runtime(
        |_m, _c| {
            let client = Arc::new(FixtureClient::from_dir(&fixtures_dir()).unwrap());
            // Delay a collector source (not the gate's Device/DeviceInfo) so a
            // cycle is in flight when shutdown fires.
            client.with_delay("Device/Optical", Duration::from_secs(8));
            client
        },
        CONFIG,
    )
    .await;
    let addr = rt.handle.local_addr();

    // Alive before shutdown.
    let readyz = reqwest::get(format!("http://{addr}/readyz")).await.unwrap();
    assert_eq!(readyz.status(), 200);

    // Give the optical collector time to start its 10s-delayed cycle so a device
    // request is genuinely in flight when shutdown fires (jitter is < interval).
    tokio::time::sleep(Duration::from_secs(6)).await;

    // Shutdown must be bounded by shutdown_timeout (3s), NOT by the 10s in-flight
    // request. Allow a small margin over shutdown_timeout.
    let started = tokio::time::Instant::now();
    rt.handle.shutdown();
    let waited = tokio::time::timeout(Duration::from_secs(5), rt.handle.wait()).await;
    assert!(
        waited.is_ok(),
        "shutdown must complete within shutdown_timeout + margin, not wait on the in-flight cycle"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "shutdown took too long: {:?}",
        started.elapsed()
    );

    // The listener is gone (or readyz no longer 200) once shutdown completes.
    let after = reqwest::get(format!("http://{addr}/readyz")).await;
    if let Ok(resp) = after {
        assert_ne!(resp.status(), 200, "readyz must not stay 200 post-shutdown");
    }
}
