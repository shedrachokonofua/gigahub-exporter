#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Integration tests for the read-only `check` preflight.
//!
//! Exercises `check::run_collecting` against the StubDevice HTTP server,
//! asserting exit codes, emitted lines, that the device is contacted only via
//! logIn + getValue, and that no lock file or listener is left behind.

#![cfg(all(test, feature = "fixtures"))]

mod common;

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use common::start_stub;
use serde_json::json;

/// Writes a credentials pair + a config pointing at `device_addr`, returning
/// the config path (kept alive by the returned tempdir).
fn write_config(device_addr: &str, collectors_toml: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let state_dir = dir.path().join("state");
    let u = dir.path().join("u");
    let p = dir.path().join("p");
    std::fs::write(&u, "admin\n").unwrap();
    std::fs::write(&p, "secret\n").unwrap();

    let toml = format!(
        r#"
[server]
state_directory = "{state}"

[device]
address = "{addr}"

[auth]
method = "sha512"
username_file = "{u}"
password_file = "{p}"

{collectors}
"#,
        state = state_dir.display(),
        addr = device_addr,
        u = u.display(),
        p = p.display(),
        collectors = collectors_toml,
    );
    let path = dir.path().join("config.toml");
    std::fs::write(&path, toml).unwrap();
    (dir, path)
}

const ONLY_DEVICE_INFO: &str = r#"
[collectors.device_info]
enabled = true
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

const ALL_ENABLED: &str = r#"
[collectors.device_info]
enabled = true
[collectors.optical]
enabled = true
[collectors.gpon]
enabled = true
[collectors.ethernet]
enabled = true
handoff_interface = "eth4"
[collectors.hosts]
enabled = true
[collectors.selfview]
enabled = true
"#;

/// Builds a CollectorCtx backed by a FixtureClient over `tests/fixtures`, plus
/// the loaded config, for driving `probe_collectors` directly.
fn fixture_ctx() -> (
    gigahub_exporter::collectors::CollectorCtx,
    std::sync::Arc<gigahub_exporter::device::fixtures::FixtureClient>,
    gigahub_exporter::config::Config,
) {
    use std::sync::Arc;
    let (_dir, path) = write_config("192.168.2.1", ALL_ENABLED);
    let config = gigahub_exporter::config::load(&path).unwrap();
    let client = Arc::new(
        gigahub_exporter::device::fixtures::FixtureClient::from_dir(std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures"
        )))
        .unwrap(),
    );
    let mut registry = prometheus_client::registry::Registry::default();
    let self_metrics = Arc::new(gigahub_exporter::outputs::prometheus::SelfMetrics::new(
        &mut registry,
    ));
    let ctx = gigahub_exporter::collectors::CollectorCtx {
        client: client.clone(),
        clock: Arc::new(gigahub_exporter::clock::SystemClock),
        metrics: self_metrics,
        observations: None,
        instance: Arc::from("fixture"),
    };
    (ctx, client, config)
}

fn fixture(name: &str) -> serde_json::Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/");
    let content = std::fs::read_to_string(format!("{path}{name}")).unwrap();
    serde_json::from_str(&content).unwrap()
}

#[tokio::test]
async fn check_invalid_config_fails_immediately() {
    let (code, lines) =
        gigahub_exporter::check::run_collecting(std::path::Path::new("/nonexistent/config.toml"))
            .await;
    assert_eq!(code, 1);
    assert!(lines.iter().any(|l| l.starts_with("FAIL: config:")));
    // Nothing beyond config should have been attempted.
    assert!(!lines.iter().any(|l| l.contains("credentials")));
}

#[tokio::test]
async fn check_device_unreachable_fails() {
    // Port 1 on loopback: nothing listens; connect is refused fast.
    let (_dir, path) = write_config("127.0.0.1:1", ONLY_DEVICE_INFO);
    let (code, lines) = gigahub_exporter::check::run_collecting(&path).await;

    assert_eq!(code, 1);
    assert!(lines.contains(&"ok: config".to_string()));
    assert!(lines.contains(&"ok: credentials".to_string()));
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("FAIL: device-reachable:"))
    );
    // Independent network diagnostics still run: https-probe is informational
    // and always emitted, even after an unreachable device.
    assert!(lines.iter().any(|l| l.starts_with("info: https-probe:")));
    // Authentication requires a reachable device, so it is not attempted.
    assert!(!lines.iter().any(|l| l.contains("authentication")));
}

#[tokio::test]
async fn check_passes_for_enabled_device_info() {
    let (addr, stub, _server) = start_stub().await;
    stub.set_value("Device/DeviceInfo", fixture("device_deviceinfo.json"));

    let (_dir, path) = write_config(&addr, ONLY_DEVICE_INFO);
    let (code, lines) = gigahub_exporter::check::run_collecting(&path).await;

    assert_eq!(code, 0, "lines: {lines:?}");
    assert!(lines.contains(&"ok: config".to_string()));
    assert!(lines.contains(&"ok: credentials".to_string()));
    assert!(lines.contains(&"ok: device-reachable".to_string()));
    assert!(lines.contains(&"ok: authentication".to_string()));
    assert!(lines.contains(&"ok: xpath-device_info".to_string()));
    // https-probe is informational and must never FAIL.
    assert!(lines.iter().any(|l| l.starts_with("info: https-probe:")));
    // Disabled collectors emit no xpath line.
    assert!(!lines.iter().any(|l| l.contains("xpath-optical")));

    // Exactly one login; check never begins collection cycles nor extra reads.
    assert_eq!(stub.login_count.load(Ordering::SeqCst), 1);
    // One getValue for device_info (authentication does not issue a getValue).
    assert_eq!(stub.get_value_count.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn check_reports_xpath_parse_failure() {
    let (addr, stub, _server) = start_stub().await;
    // Malformed device_info payload: parser must reject it.
    stub.set_value("Device/DeviceInfo", json!({"unexpected": true}));

    let (_dir, path) = write_config(&addr, ONLY_DEVICE_INFO);
    let (code, lines) = gigahub_exporter::check::run_collecting(&path).await;

    assert_eq!(code, 1);
    assert!(lines.contains(&"ok: authentication".to_string()));
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("FAIL: xpath-device_info:"))
    );
}

#[tokio::test]
async fn check_leaves_no_lock_file_or_listener() {
    let (addr, stub, _server) = start_stub().await;
    stub.set_value("Device/DeviceInfo", fixture("device_deviceinfo.json"));

    let (dir, path) = write_config(&addr, ONLY_DEVICE_INFO);
    let (_code, _lines) = gigahub_exporter::check::run_collecting(&path).await;

    // No lock file created anywhere under the state directory.
    let state_dir = dir.path().join("state");
    if state_dir.exists() {
        let lock = state_dir.join("lock");
        assert!(!lock.exists(), "check must not create a lock file");
    }
}

#[tokio::test]
async fn probe_collectors_passes_all_six_with_fixtures() {
    let (ctx, _client, config) = fixture_ctx();
    let (failed, lines) = gigahub_exporter::check::probe_collectors(&ctx, &config).await;

    assert!(!failed, "lines: {lines:?}");
    for name in [
        "ok: xpath-device_info",
        "ok: xpath-optical",
        "ok: xpath-gpon",
        "ok: xpath-ethernet",
        "ok: xpath-hosts",
        "ok: xpath-selfview",
        "ok: calibration",
    ] {
        assert!(
            lines.contains(&name.to_string()),
            "missing {name} in {lines:?}"
        );
    }
}

#[tokio::test]
async fn probe_collectors_selfview_reports_each_failed_source() {
    let (ctx, client, config) = fixture_ctx();
    // Fail two of the five selfview sources; the other three still parse.
    client.with_error("Device/DNS", gigahub_exporter::device::DeviceError::Timeout);
    client.with_error("Device/NAT", gigahub_exporter::device::DeviceError::Timeout);

    let (failed, lines) = gigahub_exporter::check::probe_collectors(&ctx, &config).await;
    assert!(failed);
    let selfview = lines
        .iter()
        .find(|l| l.starts_with("FAIL: xpath-selfview:"))
        .expect("selfview must FAIL");
    assert!(selfview.contains("Device/DNS"));
    assert!(selfview.contains("Device/NAT"));
}

#[tokio::test]
async fn probe_collectors_calibration_fails_out_of_range() {
    let (ctx, client, config) = fixture_ctx();
    // Take the real optical fixture and drive rx power below the -40 dBm floor
    // (raw is milli-units, ÷1000): -99000 => -99 dBm.
    let mut optical = fixture("device_optical.json");
    optical["Interfaces"][0]["OpticalSignalLevel"] = json!(-99000);
    client.with_value("Device/Optical", optical);

    let (failed, lines) = gigahub_exporter::check::probe_collectors(&ctx, &config).await;
    assert!(failed);
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("FAIL: calibration:") && l.contains("rx_dbm")),
        "expected calibration rx_dbm failure in {lines:?}"
    );
}

#[tokio::test]
async fn check_credentials_failure_still_runs_network_probes() {
    // Point at a live stub so device-reachable succeeds, but delete the
    // password file so credentials FAIL. Network diagnostics must still run.
    let (addr, stub, _server) = start_stub().await;
    stub.set_value("Device/DeviceInfo", fixture("device_deviceinfo.json"));
    let (dir, path) = write_config(&addr, ONLY_DEVICE_INFO);
    std::fs::remove_file(dir.path().join("p")).unwrap();

    let (code, lines) = gigahub_exporter::check::run_collecting(&path).await;
    assert_eq!(code, 1);
    assert!(lines.iter().any(|l| l.starts_with("FAIL: credentials:")));
    // device-reachable + https-probe depend only on the address, so they run.
    assert!(lines.contains(&"ok: device-reachable".to_string()));
    assert!(lines.iter().any(|l| l.starts_with("info: https-probe:")));
    // Authentication needs credentials, so it is skipped.
    assert!(!lines.iter().any(|l| l.contains("authentication")));
}

#[tokio::test]
async fn check_leaves_metrics_address_bindable() {
    // After a full check run, the configured listen address must still be
    // bindable: check never starts the HTTP listener.
    let (addr, stub, _server) = start_stub().await;
    stub.set_value("Device/DeviceInfo", fixture("device_deviceinfo.json"));
    let (_dir, path) = write_config(&addr, ONLY_DEVICE_INFO);

    let (_code, _lines) = gigahub_exporter::check::run_collecting(&path).await;

    // Default listen is 127.0.0.1:9similar; bind the default to prove it's free.
    let config = gigahub_exporter::config::load(&path).unwrap();
    let listener = std::net::TcpListener::bind(config.server.listen);
    assert!(
        listener.is_ok(),
        "check must not leave the metrics listener bound"
    );
}
