#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Device layer integration tests: session, fixtures, concurrency, timeout.

#![cfg(all(test, feature = "fixtures"))]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{start_stub, test_clock, test_metrics};
use gigahub_exporter::device::DeviceClient;
use gigahub_exporter::device::DeviceError;
use gigahub_exporter::device::fixtures::FixtureClient;
use gigahub_exporter::device::session::SessionManager;

fn make_creds(user: &str, pass: &str) -> gigahub_exporter::config::Credentials {
    let dir = tempfile::tempdir().unwrap();
    let u_path = dir.path().join("u");
    let p_path = dir.path().join("p");
    std::fs::write(&u_path, user).unwrap();
    std::fs::write(&p_path, pass).unwrap();
    let auth = gigahub_exporter::config::AuthConfig {
        method: "sha512".into(),
        username_file: u_path,
        password_file: p_path,
    };
    gigahub_exporter::config::load_credentials(&auth).unwrap()
}

fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap()
}

// --- FixtureClient tests ---

#[tokio::test]
async fn fixture_client_returns_loaded_values() {
    let client = FixtureClient::from_dir(std::path::Path::new("tests/fixtures")).unwrap();
    let v = client.get_value("Device/DeviceInfo").await.unwrap();
    assert_eq!(v["ModelName"], "5690");
}

#[tokio::test]
async fn fixture_client_missing_path_returns_http_error() {
    let client = FixtureClient::from_dir(std::path::Path::new("tests/fixtures")).unwrap();
    let err = client.get_value("Nonexistent/Path").await.unwrap_err();
    assert!(matches!(err, DeviceError::Http(_)));
}

#[tokio::test]
async fn fixture_client_injected_error() {
    let client = FixtureClient::from_dir(std::path::Path::new("tests/fixtures")).unwrap();
    client.with_error("Device/DeviceInfo", DeviceError::Timeout);
    let err = client.get_value("Device/DeviceInfo").await.unwrap_err();
    assert!(matches!(err, DeviceError::Timeout));
}

#[tokio::test]
async fn fixture_client_injected_delay() {
    let client = FixtureClient::from_dir(std::path::Path::new("tests/fixtures")).unwrap();
    client.with_delay("Device/DeviceInfo", Duration::from_millis(50));
    let start = std::time::Instant::now();
    let _ = client.get_value("Device/DeviceInfo").await;
    assert!(start.elapsed() >= Duration::from_millis(40));
}

// --- SessionManager tests ---

#[tokio::test]
async fn session_login_and_get_value() {
    let (addr, stub, _server) = start_stub().await;
    stub.set_value("Device/Info", serde_json::json!({"test": true}));

    let creds = make_creds("admin", "secret");
    let session = SessionManager::new(
        http_client(),
        "http",
        &addr,
        creds,
        test_metrics(),
        test_clock(),
        Duration::from_secs(5),
    );

    session.ensure_session().await.unwrap();
    assert_eq!(
        stub.login_count.load(std::sync::atomic::Ordering::SeqCst),
        1
    );

    let v = session.get_value("Device/Info").await.unwrap();
    assert_eq!(v["test"], true);

    // Second getValue reuses the session (no new login)
    let _ = session.get_value("Device/Info").await.unwrap();
    assert_eq!(
        stub.login_count.load(std::sync::atomic::Ordering::SeqCst),
        1
    );
}

#[tokio::test]
async fn session_reauth_on_expiry() {
    let (addr, stub, _server) = start_stub().await;
    stub.set_value("Device/Info", serde_json::json!({"ok": true}));
    stub.set_auth_error_on(1); // 1st getValue → SESSION_EXPIRED

    let creds = make_creds("admin", "secret");
    let session = SessionManager::new(
        http_client(),
        "http",
        &addr,
        creds,
        test_metrics(),
        test_clock(),
        Duration::from_secs(5),
    );

    let v = session.get_value("Device/Info").await.unwrap();
    assert_eq!(v["ok"], true);
    // Exactly 2 logins: initial + re-auth after expiry
    assert_eq!(
        stub.login_count.load(std::sync::atomic::Ordering::SeqCst),
        2
    );
}

#[tokio::test]
async fn session_request_id_monotonic_and_cnonce_fresh() {
    let (addr, stub, _server) = start_stub().await;
    stub.set_value("Device/Info", serde_json::json!({}));

    let creds = make_creds("admin", "secret");
    let session = SessionManager::new(
        http_client(),
        "http",
        &addr,
        creds,
        test_metrics(),
        test_clock(),
        Duration::from_secs(5),
    );

    session.ensure_session().await.unwrap();
    for _ in 0..3 {
        let _ = session.get_value("Device/Info").await.unwrap();
    }

    let ids = stub.request_ids.lock().clone();
    assert_eq!(ids.len(), 4);
    assert_eq!(ids[0], 0);
    assert!(
        ids.windows(2).all(|w| w[0] < w[1]),
        "ids not monotonic: {ids:?}"
    );

    let cnonces = stub.cnonces.lock().clone();
    assert_eq!(cnonces.len(), 4);
    let unique: std::collections::HashSet<_> = cnonces.iter().collect();
    assert_eq!(unique.len(), cnonces.len(), "cnonce not fresh per request");
}

#[tokio::test]
async fn session_timeout_on_hung_server() {
    let (addr, stub, _server) = start_stub().await;
    stub.set_delay(2000);

    let creds = make_creds("admin", "secret");
    let session = SessionManager::new(
        http_client(),
        "http",
        &addr,
        creds,
        test_metrics(),
        test_clock(),
        Duration::from_millis(100),
    );

    let result = session.ensure_session().await;
    assert!(
        matches!(result, Err(DeviceError::Timeout)),
        "expected Timeout, got {result:?}"
    );
}

#[tokio::test]
async fn session_repeated_expiry_returns_session_error() {
    let (addr, stub, _server) = start_stub().await;
    stub.set_value("Device/Info", serde_json::json!({}));
    stub.set_auth_error_on(1);

    let creds = make_creds("admin", "secret");
    let session = SessionManager::new(
        http_client(),
        "http",
        &addr,
        creds,
        test_metrics(),
        test_clock(),
        Duration::from_secs(5),
    );
    session.ensure_session().await.unwrap();
    stub.login_should_fail
        .store(true, std::sync::atomic::Ordering::SeqCst);

    let result = session.get_value("Device/Info").await;
    assert!(matches!(result, Err(DeviceError::Session)));
    assert_eq!(
        stub.login_count.load(std::sync::atomic::Ordering::SeqCst),
        2
    );
}

#[tokio::test]
async fn session_persistent_expiry_clears_auth_timestamp() {
    use gigahub_exporter::device::session::SessionMetrics;
    use prometheus_client::metrics::gauge::Gauge;

    let (addr, stub, _server) = start_stub().await;
    stub.set_value("Device/Info", serde_json::json!({}));
    stub.set_auth_error_on(1);

    let authenticated = Gauge::default();
    let auth_timestamp = Arc::new(arc_swap::ArcSwapOption::empty());
    let metrics = SessionMetrics {
        authenticated: authenticated.clone(),
        last_auth_timestamp: Gauge::default(),
        consecutive_auth_failures: Gauge::default(),
        auth_timestamp: auth_timestamp.clone(),
    };

    let creds = make_creds("admin", "secret");
    let session = SessionManager::new(
        http_client(),
        "http",
        &addr,
        creds,
        metrics,
        test_clock(),
        Duration::from_secs(5),
    );

    // Successful login populates the session-age timestamp.
    session.ensure_session().await.unwrap();
    assert!(auth_timestamp.load_full().is_some());
    assert_eq!(authenticated.get(), 1);

    // Persistent expiry: first getValue expires, re-auth fails permanently.
    stub.login_should_fail
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let result = session.get_value("Device/Info").await;
    assert!(matches!(result, Err(DeviceError::Session)));

    // Session age must not linger once unauthenticated.
    assert!(auth_timestamp.load_full().is_none());
    assert_eq!(authenticated.get(), 0);
}

#[tokio::test]
async fn session_retry_expiry_after_successful_reauth_clears_state() {
    use gigahub_exporter::device::session::SessionMetrics;
    use prometheus_client::metrics::gauge::Gauge;
    use std::sync::atomic::Ordering;

    let (addr, stub, _server) = start_stub().await;
    stub.set_value("Device/Info", serde_json::json!({}));

    let authenticated = Gauge::default();
    let auth_timestamp = Arc::new(arc_swap::ArcSwapOption::empty());
    let metrics = SessionMetrics {
        authenticated: authenticated.clone(),
        last_auth_timestamp: Gauge::default(),
        consecutive_auth_failures: Gauge::default(),
        auth_timestamp: auth_timestamp.clone(),
    };

    let creds = make_creds("admin", "secret");
    let session = SessionManager::new(
        http_client(),
        "http",
        &addr,
        creds,
        metrics,
        test_clock(),
        Duration::from_secs(5),
    );

    // Initial login succeeds and populates the timestamp.
    session.ensure_session().await.unwrap();
    assert!(auth_timestamp.load_full().is_some());

    // Every getValue now expires, but re-login still succeeds. The first get
    // expires, re-auth succeeds (login_count -> 2), retry get expires again:
    // the retry generation must be invalidated so no stale session lingers.
    stub.getvalue_error_all.store(true, Ordering::SeqCst);
    let result = session.get_value("Device/Info").await;
    assert!(matches!(result, Err(DeviceError::Session)));
    assert_eq!(stub.login_count.load(Ordering::SeqCst), 2);
    assert!(auth_timestamp.load_full().is_none());
    assert_eq!(authenticated.get(), 0);
}

#[tokio::test]
async fn http_device_semaphore_queue_timeout() {
    let (addr, stub, _server) = start_stub().await;
    stub.set_value("Device/Info", serde_json::json!({}));

    let creds = make_creds("admin", "secret");
    let mut registry = prometheus_client::registry::Registry::default();
    let self_metrics = std::sync::Arc::new(
        gigahub_exporter::outputs::prometheus::SelfMetrics::new(&mut registry),
    );
    let device = Arc::new(
        gigahub_exporter::device::http::HttpDeviceClient::new(
            "http",
            &addr,
            false,
            creds,
            test_metrics(),
            self_metrics,
            test_clock(),
            Duration::from_millis(250),
            1,
        )
        .unwrap(),
    );

    // Warm the session first (login with no delay)
    device.get_value("Device/Info").await.unwrap();
    assert_eq!(
        stub.login_count.load(std::sync::atomic::Ordering::SeqCst),
        1
    );

    // Now set a 200ms delay on each getValue request
    stub.set_delay(200);

    // First call holds the permit for ~200ms; second call queues behind it
    let d1 = device.clone();
    let h1 = tokio::spawn(async move { d1.get_value("Device/Info").await });

    tokio::time::sleep(Duration::from_millis(10)).await;

    let d2 = device.clone();
    let h2 = tokio::spawn(async move { d2.get_value("Device/Info").await });

    let r1 = h1.await.unwrap();
    let r2 = h2.await.unwrap();

    assert!(r1.is_ok(), "first call should succeed: {r1:?}");
    assert!(
        matches!(r2, Err(DeviceError::Timeout)),
        "second call should timeout, got {r2:?}"
    );
}
