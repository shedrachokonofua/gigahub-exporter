//! Read-only `check` preflight command.
//!
//! Prints one line per check to stdout: `ok: <name>`, `FAIL: <name>: <reason>`,
//! or `info: <name>: <detail>`. Returns exit code 0 iff no check FAILed.
//!
//! `check` contacts the device but only performs `logIn` + `getValue`. It never
//! mutates device state, never starts the HTTP listener beyond a bind-probe,
//! never begins collection cycles (each probe is a one-shot fetch + parse with
//! the result discarded), never acquires the process lock, and never persists
//! state.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::clock::{Clock, SystemClock};
use crate::collectors::CollectorCtx;
use crate::collectors::device_info::DeviceInfoCollector;
use crate::collectors::ethernet::EthernetCollector;
use crate::collectors::gpon::GponCollector;
use crate::collectors::hosts::HostsCollector;
use crate::collectors::optical::{self, OpticalCollector};
use crate::collectors::selfview::SelfViewCollector;
use crate::config::{self, Config};
use crate::device::http::HttpDeviceClient;
use crate::outputs::prometheus::SelfMetrics;

/// Outcome of a single named check.
enum Outcome {
    Ok,
    Info(String),
    Fail(String),
}

/// Accumulates check result lines and tracks whether any FAILed.
struct Report {
    failed: bool,
    lines: Vec<String>,
}

impl Report {
    fn new() -> Self {
        Self {
            failed: false,
            lines: Vec::new(),
        }
    }

    fn record(&mut self, name: &str, outcome: Outcome) {
        let line = match outcome {
            Outcome::Ok => format!("ok: {name}"),
            Outcome::Info(detail) => format!("info: {name}: {detail}"),
            Outcome::Fail(reason) => {
                self.failed = true;
                format!("FAIL: {name}: {reason}")
            }
        };
        self.lines.push(line);
    }
}

/// Run the read-only preflight, printing each result line to stdout. Returns
/// the process exit code: 0 if every check passed, 1 otherwise.
pub async fn run(config_path: &Path) -> i32 {
    let (code, lines) = run_collecting(config_path).await;
    for line in &lines {
        println!("{line}");
    }
    code
}

/// Runs the preflight and returns `(exit_code, result_lines)` without writing
/// to stdout. Used by `run` and by tests that assert on the emitted lines.
pub async fn run_collecting(config_path: &Path) -> (i32, Vec<String>) {
    let mut report = Report::new();

    // 1. config — parse + validate.
    let config = match config::load(config_path) {
        Ok(config) => {
            report.record("config", Outcome::Ok);
            config
        }
        Err(error) => {
            let reason = error.errors.join("; ");
            report.record("config", Outcome::Fail(reason));
            // Without a valid config nothing else can run.
            return (1, report.lines);
        }
    };

    // 2. credentials — load without ever printing values. Record failure but
    //    keep going so the independent network diagnostics still run.
    let creds = match config::load_credentials(&config.auth) {
        Ok(creds) => {
            report.record("credentials", Outcome::Ok);
            Some(creds)
        }
        Err(error) => {
            report.record("credentials", Outcome::Fail(error.errors.join("; ")));
            None
        }
    };

    // 3. device-reachable — TCP connect within 3s. Depends only on the
    // address; the default port follows the configured scheme.
    let default_port: u16 = if config.device.scheme == "https" {
        443
    } else {
        80
    };
    let device_hp = config::normalize_host_port(&config.device.address, default_port);
    let reachable = match tokio::time::timeout(
        Duration::from_secs(3),
        tokio::net::TcpStream::connect(&device_hp),
    )
    .await
    {
        Ok(Ok(_stream)) => {
            report.record("device-reachable", Outcome::Ok);
            true
        }
        Ok(Err(error)) => {
            report.record(
                "device-reachable",
                Outcome::Fail(format!("connect {device_hp}: {error}")),
            );
            false
        }
        Err(_) => {
            report.record(
                "device-reachable",
                Outcome::Fail(format!("connect {device_hp}: timed out after 3s")),
            );
            false
        }
    };

    // 4. https-probe — TCP connect to :443 within 2s; never a FAIL.
    let https_hp = https_host_port(&config.device.address);
    match tokio::time::timeout(
        Duration::from_secs(2),
        tokio::net::TcpStream::connect(&https_hp),
    )
    .await
    {
        Ok(Ok(_)) => report.record(
            "https-probe",
            Outcome::Info(
                "port 443 open — HTTPS transport available via device.scheme = \"https\" + device.tls_accept_invalid_certs (REQ 3.8)".to_string(),
            ),
        ),
        _ => report.record(
            "https-probe",
            Outcome::Info("no https listener".to_string()),
        ),
    }

    // Authentication and per-collector XPath probes require both a valid
    // credential set and a reachable device. If either prerequisite failed,
    // stop here with the diagnostics already recorded above.
    let Some(creds) = creds else {
        return (1, report.lines);
    };
    if !reachable {
        return (1, report.lines);
    }

    // Build one device client whose single session is reused by all subsequent
    // device checks, serialized. A throwaway registry keeps this off any live
    // metrics surface.
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let mut registry = prometheus_client::registry::Registry::default();
    let self_metrics = Arc::new(SelfMetrics::new(&mut registry));
    let client = match HttpDeviceClient::new(
        &config.device.scheme,
        &config.device.address,
        config.device.tls_accept_invalid_certs,
        creds,
        self_metrics.session_metrics(),
        self_metrics.clone(),
        clock.clone(),
        config.device.request_timeout,
        usize::from(config.device.max_concurrent_requests.max(1)),
    ) {
        Ok(client) => Arc::new(client),
        Err(error) => {
            report.record(
                "authentication",
                Outcome::Fail(format!("client init: {error}")),
            );
            return (1, report.lines);
        }
    };

    // 5. authentication — one logIn round-trip (no getValue).
    match client.authenticate().await {
        Ok(()) => report.record("authentication", Outcome::Ok),
        Err(error) => {
            report.record("authentication", Outcome::Fail(error.to_string()));
            // No point probing xpaths without a session.
            return (1, report.lines);
        }
    }

    // 6. xpath-<collector> probes + 7. calibration, via the injectable core
    //    (also used directly by tests with a FixtureClient-backed context).
    let ctx = CollectorCtx {
        client,
        clock: clock.clone(),
        metrics: self_metrics,
        observations: None,
        instance: Arc::from(config.device.instance.as_str()),
    };
    let (probe_failed, probe_lines) = probe_collectors(&ctx, &config).await;
    report.failed |= probe_failed;
    report.lines.extend(probe_lines);

    let code = if report.failed { 1 } else { 0 };
    (code, report.lines)
}

/// Runs the per-collector XPath probes and the optical calibration gate against
/// an already-authenticated context, returning `(any_failed, lines)`. This is
/// the injectable device-check core: tests drive it with a FixtureClient-backed
/// `CollectorCtx` so probe correctness is verified without a live device.
pub async fn probe_collectors(ctx: &CollectorCtx, config: &Config) -> (bool, Vec<String>) {
    let mut report = Report::new();
    let cols = &config.collectors;

    if cols.device_info.enabled {
        let c = DeviceInfoCollector::new(cols.device_info.interval, cols.device_info.timeout);
        report.record("xpath-device_info", probe_outcome(c.probe(ctx).await));
    }

    // Optical is probed separately so its snapshot can feed calibration.
    let optical_snapshot = if cols.optical.enabled {
        let c = OpticalCollector::new(cols.optical.interval, cols.optical.timeout);
        match c.probe(ctx).await {
            Ok(snapshot) => {
                report.record("xpath-optical", Outcome::Ok);
                Some(snapshot)
            }
            Err(error) => {
                report.record("xpath-optical", Outcome::Fail(error.to_string()));
                None
            }
        }
    } else {
        None
    };

    if cols.gpon.enabled {
        let c = GponCollector::new(cols.gpon.interval, cols.gpon.timeout);
        report.record("xpath-gpon", probe_outcome(c.probe(ctx).await));
    }

    if cols.ethernet.enabled {
        let c = EthernetCollector::new(
            cols.ethernet.interval,
            cols.ethernet.timeout,
            cols.ethernet.handoff_interface.clone(),
        );
        report.record("xpath-ethernet", probe_outcome(c.probe(ctx).await));
    }

    if cols.hosts.enabled {
        let c = HostsCollector::new(cols.hosts.interval, cols.hosts.timeout);
        report.record("xpath-hosts", probe_outcome(c.probe(ctx).await));
    }

    if cols.selfview.enabled {
        // Selfview must have all five sources parse; report per-xpath failures.
        let results = SelfViewCollector::probe_sources(ctx).await;
        let failures: Vec<String> = results
            .iter()
            .filter_map(|(xpath, result)| result.as_ref().err().map(|e| format!("{xpath}: {e}")))
            .collect();
        if failures.is_empty() {
            report.record("xpath-selfview", Outcome::Ok);
        } else {
            report.record("xpath-selfview", Outcome::Fail(failures.join("; ")));
        }
    }

    // Calibration — sanity-gate the optical readings (when fetched ok).
    if let Some(snapshot) = optical_snapshot {
        report.record("calibration", calibration_outcome(&snapshot));
    }

    (report.failed, report.lines)
}

/// Maps a discard-result probe into an ok/FAIL outcome.
fn probe_outcome(result: Result<(), crate::collectors::CollectorError>) -> Outcome {
    match result {
        Ok(()) => Outcome::Ok,
        Err(error) => Outcome::Fail(error.to_string()),
    }
}

/// Sanity-gate the optical calibration values against generous physical ranges
/// (REQ §13.6). Any out-of-range value FAILs, naming the value and range.
fn calibration_outcome(snapshot: &optical::OpticalSnapshot) -> Outcome {
    let checks: [(&str, f64, f64, f64); 5] = [
        ("rx_dbm", snapshot.rx_dbm, -40.0, -3.0),
        ("tx_dbm", snapshot.tx_dbm, -5.0, 10.0),
        ("temp_c", snapshot.temp_c, 0.0, 110.0),
        ("voltage_v", snapshot.voltage_v, 2.5, 4.0),
        ("bias_ma", snapshot.bias_ma, 1.0, 100.0),
    ];
    let mut out_of_range = Vec::new();
    for (name, value, lo, hi) in checks {
        if value < lo || value > hi {
            out_of_range.push(format!("{name}={value} out of range [{lo}, {hi}]"));
        }
    }
    if out_of_range.is_empty() {
        Outcome::Ok
    } else {
        Outcome::Fail(out_of_range.join("; "))
    }
}

/// Derives a `host:443` string from the configured device address, replacing
/// any explicit port with 443 and preserving bracketed IPv6 literals.
fn https_host_port(addr: &str) -> String {
    if let Some(rest) = addr.strip_prefix('[') {
        // Bracketed IPv6: keep the [..] host, force :443.
        if let Some((host, _)) = rest.split_once(']') {
            return format!("[{host}]:443");
        }
        return format!("{addr}:443");
    }
    match addr.rsplit_once(':') {
        Some((host, _)) => format!("{host}:443"),
        None => format!("{addr}:443"),
    }
}
