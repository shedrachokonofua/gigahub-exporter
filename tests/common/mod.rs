#![allow(clippy::unwrap_used, clippy::expect_used, dead_code)]
//! Shared test harness: in-process axum stub device for device-layer tests.
#![cfg(all(test, feature = "fixtures"))]

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use axum::{Router, routing::post};
use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::net::TcpListener;

/// Stub device that implements /cgi/json-req with scripted responses.
/// Tracks login count, request_id monotonicity, and cnonce freshness.
pub struct StubDevice {
    pub login_count: AtomicU64,
    pub login_should_fail: AtomicBool,
    pub request_ids: Mutex<Vec<u64>>,
    pub cnonces: Mutex<Vec<u32>>,
    pub get_value_responses: Mutex<HashMap<&'static str, Value>>,
    pub auth_error_on_nth: AtomicU32, // 0 = disabled; N = fail Nth getValue with SESSION
    pub getvalue_error_all: AtomicBool, // fail every getValue with SESSION_EXPIRED
    pub get_value_count: AtomicU64,
    pub session_id: i64,
    pub server_nonce: String,
    pub delay_ms: Mutex<Option<u64>>,
}

impl StubDevice {
    pub fn new() -> Self {
        Self {
            login_count: AtomicU64::new(0),
            login_should_fail: AtomicBool::new(false),
            request_ids: Mutex::new(Vec::new()),
            cnonces: Mutex::new(Vec::new()),
            get_value_responses: Mutex::new(HashMap::new()),
            auth_error_on_nth: AtomicU32::new(0),
            getvalue_error_all: AtomicBool::new(false),
            get_value_count: AtomicU64::new(0),
            session_id: 42,
            server_nonce: "test_nonce".to_string(),
            delay_ms: Mutex::new(None),
        }
    }

    pub fn set_value(&self, xpath: &'static str, value: Value) {
        self.get_value_responses.lock().insert(xpath, value);
    }

    pub fn set_auth_error_on(&self, nth: u32) {
        self.auth_error_on_nth.store(nth, Ordering::SeqCst);
    }

    pub fn set_delay(&self, ms: u64) {
        *self.delay_ms.lock() = Some(ms);
    }

    fn handle(&self, body: &str) -> String {
        // Parse the req= prefix
        let json_str = body.strip_prefix("req=").unwrap_or(body);
        // URL-decode (simple: just unescape %XX)
        let decoded = url_decode(json_str);
        let v: Value = serde_json::from_str(&decoded).unwrap_or(Value::Null);
        let req = &v["request"];
        let empty_actions = Vec::new();
        let actions = req["actions"].as_array().unwrap_or(&empty_actions);
        let method = actions
            .first()
            .and_then(|a| a.get("method"))
            .and_then(|m| m.as_str())
            .unwrap_or("");

        // Track cnonce and request_id
        if let Some(cn) = req.get("cnonce").and_then(|c| c.as_u64()) {
            self.cnonces.lock().push(cn as u32);
        }
        if let Some(rid) = req.get("id").and_then(|i| i.as_u64()) {
            self.request_ids.lock().push(rid);
        }

        match method {
            "logIn" => {
                self.login_count.fetch_add(1, Ordering::SeqCst);
                if self.login_should_fail.load(Ordering::SeqCst) {
                    return json!({
                        "reply": {
                            "error": {"code": 1, "description": "AUTH_ERROR"},
                            "actions": []
                        }
                    })
                    .to_string();
                }
                json!({
                    "reply": {
                        "uid": 0, "id": 0,
                        "error": {"code": 16777216, "description": "XMO_REQUEST_NO_ERR"},
                        "actions": [{
                            "uid": 0, "id": 0,
                            "error": {"code": 16777216, "description": "XMO_REQUEST_NO_ERR"},
                            "callbacks": [{
                                "uid": 0, "result": {"id": 0, "nonce": ""},
                                "xpath": "",
                                "parameters": {"id": self.session_id, "nonce": &self.server_nonce}
                            }]
                        }]
                    }
                })
                .to_string()
            }
            "getValue" => {
                let xpath = actions
                    .first()
                    .and_then(|a| a.get("xpath"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("");
                let count = self.get_value_count.fetch_add(1, Ordering::SeqCst) + 1;

                // Check for injected auth error
                let nth = self.auth_error_on_nth.load(Ordering::SeqCst);
                let all_fail = self.getvalue_error_all.load(Ordering::SeqCst);
                if all_fail || (nth > 0 && count == nth as u64) {
                    return json!({
                        "reply": {
                            "uid": 0, "id": req["id"],
                            "error": {"code": 16777216, "description": "XMO_REQUEST_NO_ERR"},
                            "actions": [{
                                "uid": 0, "id": 0,
                                "error": {"code": 2, "description": "SESSION_EXPIRED"},
                                "callbacks": []
                            }]
                        }
                    })
                    .to_string();
                }

                let value = self
                    .get_value_responses
                    .lock()
                    .get(xpath)
                    .cloned()
                    .unwrap_or(Value::Null);

                json!({
                    "reply": {
                        "uid": 0, "id": req["id"],
                        "error": {"code": 16777216, "description": "XMO_REQUEST_NO_ERR"},
                        "actions": [{
                            "uid": 0, "id": 0,
                            "error": {"code": 16777216, "description": "XMO_REQUEST_NO_ERR"},
                            "callbacks": [{
                                "uid": 0, "result": {"id": 0, "nonce": ""},
                                "xpath": xpath,
                                "parameters": {"value": value}
                            }]
                        }]
                    }
                })
                .to_string()
            }
            _ => json!({"reply": {"error": {"code": 1, "description": "UNKNOWN_METHOD"}}})
                .to_string(),
        }
    }
}

fn url_decode(s: &str) -> String {
    let mut result = String::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = &s[i + 1..i + 3];
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                result.push(byte as char);
                i += 3;
                continue;
            }
        }
        if bytes[i] == b'+' {
            result.push(' ');
        } else {
            result.push(bytes[i] as char);
        }
        i += 1;
    }
    result
}

/// Start a stub device server on an ephemeral port. Returns (addr, stub).
pub async fn start_stub() -> (String, Arc<StubDevice>, tokio::task::JoinHandle<()>) {
    let stub = Arc::new(StubDevice::new());
    let stub_clone = stub.clone();

    let app = Router::new().route(
        "/cgi/json-req",
        post(move |body: String| {
            let stub = stub_clone.clone();
            async move {
                let delay = *stub.delay_ms.lock();
                if let Some(ms) = delay {
                    tokio::time::sleep(Duration::from_millis(ms)).await;
                }
                let response = stub.handle(&body);
                axum::response::Response::builder()
                    .status(200)
                    .header("Content-Type", "application/json")
                    .body(axum::body::Body::from(response))
                    .unwrap_or_else(|_| axum::response::Response::default())
            }
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    (format!("127.0.0.1:{}", addr.port()), stub, server)
}

pub fn test_metrics() -> gigahub_exporter::device::session::SessionMetrics {
    use gigahub_exporter::device::session::SessionMetrics;
    use prometheus_client::metrics::gauge::Gauge;

    SessionMetrics {
        authenticated: Gauge::default(),
        last_auth_timestamp: Gauge::default(),
        consecutive_auth_failures: Gauge::default(),
        auth_timestamp: Arc::new(arc_swap::ArcSwapOption::empty()),
    }
}

pub fn test_clock() -> Arc<dyn gigahub_exporter::clock::Clock> {
    Arc::new(gigahub_exporter::clock::SystemClock)
}
