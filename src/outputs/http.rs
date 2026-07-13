//! Axum HTTP router: /metrics /healthz /readyz /

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use axum::Router;
use axum::extract::State;
use axum::http::header;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use prometheus_client::registry::Registry;

use crate::outputs::prometheus;

#[derive(Clone)]
pub struct HttpState {
    pub registry: Arc<Registry>,
    pub size_hint: Arc<AtomicUsize>,
    pub ready: Arc<AtomicBool>,
}

pub fn router(state: HttpState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/metrics", get(metrics))
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .with_state(state)
}

async fn index() -> Html<&'static str> {
    Html(concat!(
        "<html><body><h1>gigahub-exporter</h1><p>version ",
        env!("GIGAHUB_EXPORTER_BUILD_VERSION"),
        " (",
        env!("GIGAHUB_EXPORTER_GIT_REV"),
        ")</p><ul><li><a href=\"/metrics\">/metrics</a></li>",
        "<li><a href=\"/healthz\">/healthz</a></li>",
        "<li><a href=\"/readyz\">/readyz</a></li></ul></body></html>",
    ))
}

async fn metrics(State(state): State<HttpState>) -> Response {
    let body = prometheus::render(&state.registry, &state.size_hint);
    ([(header::CONTENT_TYPE, prometheus::CONTENT_TYPE)], body).into_response()
}

async fn healthz() -> Response {
    "ok".into_response()
}

async fn readyz(State(state): State<HttpState>) -> Response {
    if state.ready.load(Ordering::SeqCst) {
        "ready".into_response()
    } else {
        (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            [(header::CONTENT_TYPE, "text/plain")],
            "starting",
        )
            .into_response()
    }
}

/// Run the HTTP server until shutdown is signaled.
pub async fn run_server(
    listener: tokio::net::TcpListener,
    registry: Arc<Registry>,
    size_hint: Arc<AtomicUsize>,
    ready: Arc<AtomicBool>,
    mut shutdown_rx: tokio::sync::watch::Receiver<bool>,
) {
    let state = HttpState {
        registry,
        size_hint,
        ready: ready.clone(),
    };
    let app = router(state);

    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = shutdown_rx.wait_for(|v| *v).await;
            ready.store(false, Ordering::SeqCst);
        })
        .await
        .ok();
}
