//! Runtime supervisor: startup gates, process lock, scheduler, watchdog, shutdown.

use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tracing::{info, warn};

use crate::clock::Clock;
use crate::collectors::{Collector, CollectorCtx};
use crate::config::Config;
use crate::error::ErrorClass;
use crate::outputs::http::run_server;
use crate::outputs::prometheus::SelfMetrics;

#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error("Another instance holds the lock")]
    LockConflict,
    #[error("I/O error: {0}")]
    Io(String),
    #[error("Bind failed: {0}")]
    BindFailed(String),
    #[error("Device gate failed: {0}")]
    DeviceGateFailed(String),
}

pub struct RuntimeHandle {
    pub local_addr: SocketAddr,
    shutdown_tx: watch::Sender<bool>,
    supervisor: Option<JoinHandle<()>>,
    #[allow(dead_code)]
    _lock: Option<std::fs::File>,
}

impl RuntimeHandle {
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }

    pub async fn wait(mut self) {
        if let Some(h) = self.supervisor.take() {
            let _ = h.await;
        }
    }
}

/// Start the runtime: bind listener, device gate, spawn collectors + HTTP, set ready.
pub async fn start(
    config: Config,
    client: Arc<dyn crate::device::DeviceClient>,
    clock: Arc<dyn Clock>,
    collectors: Vec<Arc<dyn Collector>>,
    registry: Arc<prometheus_client::registry::Registry>,
    self_metrics: Arc<SelfMetrics>,
) -> Result<RuntimeHandle, RuntimeError> {
    // 1. Create state_directory if missing
    create_state_dir(&config.server.state_directory)?;

    // 2. Process lock
    let lock = acquire_lock(&config.server.state_directory)?;

    let (delivery_actor, delivery_handle) = if config.observations.enabled {
        prepare_observation_directory(&config.observations.directory)?;
        let (delivery_tx, delivery_rx) = tokio::sync::mpsc::channel(16);
        let directory = config.observations.directory.clone();
        let staging_suffix = config.observations.staging_suffix.clone();
        let sealed_suffix = config.observations.sealed_suffix.clone();
        let max_records = config.observations.max_records_per_file;
        let max_bytes = config.observations.emergency_max_bytes;
        let max_age = config.observations.emergency_max_age;
        let actor_metrics = (*self_metrics).clone();
        let actor = tokio::spawn(async move {
            crate::outputs::delivery_files::run_delivery_actor(
                delivery_rx,
                directory,
                staging_suffix,
                sealed_suffix,
                actor_metrics,
                max_bytes,
                max_age,
                max_records,
            )
            .await;
        });
        (
            Some(actor),
            Some(crate::outputs::observations::DeliveryHandle::new(
                delivery_tx,
                config.observations.max_open_duration,
            )),
        )
    } else {
        (None, None)
    };

    // 3. Bind listener
    let listener = TcpListener::bind(config.server.listen)
        .await
        .map_err(|e| RuntimeError::BindFailed(format!("{e}")))?;
    let local_addr = listener
        .local_addr()
        .map_err(|e| RuntimeError::BindFailed(format!("{e}")))?;

    // 4. Device gate with visible retry
    device_gate(&config, &client, &clock).await;

    // 5. Spawn HTTP + collectors
    let ready = Arc::new(AtomicBool::new(false));
    let size_hint = Arc::new(AtomicUsize::new(65536));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    // HTTP server
    let http_registry = registry;
    let http_size = size_hint;
    let http_ready = ready.clone();
    let http_shutdown = shutdown_rx.clone();
    let http_handle = tokio::spawn(async move {
        run_server(
            listener,
            http_registry,
            http_size,
            http_ready,
            http_shutdown,
        )
        .await;
    });

    // Collector tasks
    let ctx = CollectorCtx {
        client,
        clock: clock.clone(),
        metrics: self_metrics.clone(),
        observations: delivery_handle,
        instance: Arc::from(config.device.instance.as_str()),
    };
    let mut collector_handles: Vec<JoinHandle<()>> = Vec::new();
    for collector in collectors {
        let c = collector.clone();
        let ctx = ctx.clone();
        let shutdown_rx = shutdown_rx.clone();
        let handle = tokio::spawn(async move {
            run_collector(c, &ctx, shutdown_rx).await;
        });
        collector_handles.push(handle);
    }

    // 6. Set ready
    ready.store(true, Ordering::SeqCst);
    let _ = sd_notify::notify(true, &[sd_notify::NotifyState::Ready]);
    info!(event = "runtime_ready", "runtime is ready");

    // 7. Supervisor loop
    let sup_ready = ready;
    let sup_shutdown = shutdown_tx.clone();
    let sup_timeout = config.server.shutdown_timeout;
    let supervisor = tokio::spawn(async move {
        let mut shutdown_rx_clone = shutdown_rx;
        let mut watchdog_interval = std::env::var("WATCHDOG_USEC")
            .ok()
            .and_then(|usec| usec.parse::<u64>().ok())
            .map(|usec| tokio::time::interval(Duration::from_micros((usec / 2).max(1))));

        loop {
            #[cfg(unix)]
            {
                #[allow(clippy::expect_used)]
                let mut sigterm =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                        .expect("sigterm handler");
                #[allow(clippy::expect_used)]
                let mut sigint =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
                        .expect("sigint handler");

                tokio::select! {
                    _ = sigterm.recv() => break,
                    _ = sigint.recv() => break,
                    _ = shutdown_rx_clone.wait_for(|v| *v) => break,
                    _ = async {
                        if let Some(ref mut interval) = watchdog_interval {
                            interval.tick().await;
                            let any_alive = collector_handles.iter().any(|h| !h.is_finished());
                            if any_alive {
                                let _ = sd_notify::notify(true, &[sd_notify::NotifyState::Watchdog]);
                            }
                        } else {
                            std::future::pending::<()>().await;
                        }
                    } => {}
                }
            }
            #[cfg(not(unix))]
            {
                tokio::select! {
                    _ = shutdown_rx_clone.wait_for(|v| *v) => break,
                    _ = tokio::signal::ctrl_c() => break,
                    _ = async {
                        if let Some(ref mut interval) = watchdog_interval {
                            interval.tick().await;
                            let any_alive = collector_handles.iter().any(|h| !h.is_finished());
                            if any_alive {
                                let _ = sd_notify::notify(true, &[sd_notify::NotifyState::Watchdog]);
                            }
                        } else {
                            std::future::pending::<()>().await;
                        }
                    } => {}
                }
            }
        } // end loop

        info!(event = "shutdown", "starting graceful shutdown");
        let _ = sd_notify::notify(true, &[sd_notify::NotifyState::Stopping]);
        sup_ready.store(false, Ordering::SeqCst);
        let _ = sup_shutdown.send(true);

        // Wait for collector tasks with timeout
        let deadline = tokio::time::sleep(sup_timeout);
        tokio::pin!(deadline);
        for handle in collector_handles {
            let mut h = handle;
            tokio::select! {
                _ = &mut h => {}
                _ = &mut deadline => {
                    warn!("collector task did not shut down in time, aborting");
                    h.abort();
                }
            }
        }

        if let Some(actor) = delivery_actor {
            let mut actor = actor;
            tokio::select! {
                _ = &mut actor => {}
                _ = &mut deadline => {
                    warn!("observation delivery actor did not shut down in time, aborting");
                    actor.abort();
                }
            }
        }

        // The server receives the same shutdown signal and must finish its
        // graceful drain before the runtime is considered stopped.
        let _ = http_handle.await;
    });

    Ok(RuntimeHandle {
        local_addr,
        shutdown_tx,
        supervisor: Some(supervisor),
        _lock: lock,
    })
}

fn create_state_dir(path: &Path) -> Result<(), RuntimeError> {
    if !path.exists() {
        fs::create_dir_all(path).map_err(|e| RuntimeError::Io(format!("create state dir: {e}")))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|e| RuntimeError::Io(format!("set dir mode: {e}")))?;
    }
    Ok(())
}

fn prepare_observation_directory(directory: &Path) -> Result<(), RuntimeError> {
    create_state_dir(directory)?;
    let probe = directory.join("write-probe.tmp");
    let file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&probe)
        .map_err(|error| RuntimeError::Io(format!("observation write probe: {error}")))?;
    file.sync_all()
        .map_err(|error| RuntimeError::Io(format!("observation write probe sync: {error}")))?;
    drop(file);
    fs::remove_file(&probe)
        .map_err(|error| RuntimeError::Io(format!("observation write probe cleanup: {error}")))?;
    Ok(())
}

#[cfg(unix)]
fn acquire_lock(state_dir: &Path) -> Result<Option<std::fs::File>, RuntimeError> {
    let lock_path = state_dir.join("lock");
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .map_err(|e| RuntimeError::Io(format!("open lock file: {e}")))?;

    use rustix::fd::AsFd;
    use rustix::fs::FlockOperation;
    match rustix::fs::flock(file.as_fd(), FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(file)),
        Err(_) => Err(RuntimeError::LockConflict),
    }
}

#[cfg(not(unix))]
fn acquire_lock(_state_dir: &Path) -> Result<Option<std::fs::File>, RuntimeError> {
    Ok(None)
}

async fn device_gate(
    config: &Config,
    client: &Arc<dyn crate::device::DeviceClient>,
    _clock: &Arc<dyn Clock>,
) {
    let default_port: u16 = if config.device.scheme == "https" {
        443
    } else {
        80
    };
    let host_port = crate::config::normalize_host_port(&config.device.address, default_port);

    let tcp_probe = client.requires_tcp_probe();
    let mut attempts = 0u32;
    loop {
        attempts += 1;
        // The TCP reachability leg is skipped for clients without a real socket
        // (the fixture client); the getValue gate below still runs.
        let probe = if tcp_probe {
            match tokio::time::timeout(
                Duration::from_secs(2),
                tokio::net::TcpStream::connect(&host_port),
            )
            .await
            {
                Ok(Ok(_stream)) => Ok(()),
                Ok(Err(error)) => Err(format!("TCP probe failed: {error}")),
                Err(_) => Err("TCP probe timed out after 2s".to_string()),
            }
        } else {
            Ok(())
        };
        let failure = match probe {
            Ok(()) => match client.get_value("Device/DeviceInfo").await {
                Ok(_) => {
                    info!(event = "device_gate", attempts, "device authenticated");
                    break;
                }
                Err(error) => Some(format!("authentication failed: {error}")),
            },
            Err(error) => Some(error),
        };

        if let Some(error) = failure {
            warn!(event = "device_gate", attempts, %error, "waiting for device");
            let _ = sd_notify::notify(
                true,
                &[sd_notify::NotifyState::Status(&format!(
                    "waiting for device ({attempts} attempts)"
                ))],
            );
            let delay = Duration::from_secs((1u64 << (attempts - 1).min(6)).min(60));
            tokio::time::sleep(delay).await;
        }
    }
}

async fn run_collector(
    collector: Arc<dyn Collector>,
    ctx: &CollectorCtx,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let name = collector.name();
    let interval = collector.interval();
    let timeout = collector.timeout();

    // Initial jittered sleep
    let jitter = Duration::from_millis(fastrand::u64(
        0..interval.min(Duration::from_secs(30)).as_millis() as u64,
    ));
    tokio::select! {
        _ = tokio::time::sleep(jitter) => {}
        _ = shutdown_rx.wait_for(|v| *v) => { return; }
    }

    loop {
        let start = std::time::Instant::now();
        let result = tokio::time::timeout(timeout, collector.run_cycle(ctx)).await;

        let elapsed = start.elapsed().as_secs_f64();
        ctx.metrics
            .collector_duration
            .get_or_create(&CollectorLabels { collector: name })
            .observe(elapsed);

        match result {
            Ok(Ok(())) => {
                ctx.metrics
                    .collector_runs
                    .get_or_create(&CollectorRunLabels {
                        collector: name,
                        result: ErrorClass::Ok.as_str(),
                    })
                    .inc();
                ctx.metrics
                    .collector_last_success
                    .get_or_create(&CollectorLabels { collector: name })
                    .set(ctx.clock.now().timestamp());
                ctx.metrics
                    .collector_consecutive_failures
                    .get_or_create(&CollectorLabels { collector: name })
                    .set(0);
            }
            Ok(Err(e)) => {
                let class = e.class();
                ctx.metrics
                    .collector_runs
                    .get_or_create(&CollectorRunLabels {
                        collector: name,
                        result: class.as_str(),
                    })
                    .inc();
                ctx.metrics
                    .collector_consecutive_failures
                    .get_or_create(&CollectorLabels { collector: name })
                    .inc();
                warn!(
                    collector = name,
                    error_class = class.as_str(),
                    "collector cycle failed"
                );
            }
            Err(_) => {
                ctx.metrics
                    .collector_runs
                    .get_or_create(&CollectorRunLabels {
                        collector: name,
                        result: ErrorClass::Timeout.as_str(),
                    })
                    .inc();
                ctx.metrics
                    .collector_timeout
                    .get_or_create(&CollectorLabels { collector: name })
                    .inc();
                ctx.metrics
                    .collector_consecutive_failures
                    .get_or_create(&CollectorLabels { collector: name })
                    .inc();
                warn!(collector = name, "collector cycle timed out");
            }
        }

        tokio::select! {
            _ = tokio::time::sleep(interval) => {}
            _ = shutdown_rx.wait_for(|v| *v) => { return; }
        }
    }
}

use crate::outputs::prometheus::{CollectorLabels, CollectorRunLabels};
