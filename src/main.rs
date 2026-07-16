//! gigahub-exporter binary entry point.

use std::process::ExitCode;
use std::sync::Arc;

use gigahub_exporter::cli::{Command, parse};

fn main() -> ExitCode {
    match parse() {
        Command::Version => {
            println!(
                "gigahub-exporter {} ({})",
                env!("GIGAHUB_EXPORTER_BUILD_VERSION"),
                env!("GIGAHUB_EXPORTER_GIT_REV")
            );
            ExitCode::SUCCESS
        }
        Command::Run { config } => {
            // Explicit 2-worker multi-threaded runtime (one for the HTTP server
            // draining scrapes, one for collector cycles + supervisor).
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .max_blocking_threads(2)
                .thread_name("gigahub-exporter")
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(error) => {
                    eprintln!("failed to build async runtime: {error}");
                    return ExitCode::from(1);
                }
            };
            rt.block_on(run_exporter(config))
        }
        Command::Check { config } => {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(error) => {
                    eprintln!("failed to build async runtime: {error}");
                    return ExitCode::from(1);
                }
            };
            let code = rt.block_on(gigahub_exporter::check::run(&config));
            ExitCode::from(code as u8)
        }
    }
}

/// Loads config, inits tracing, constructs the device client + collectors,
/// starts the runtime, and awaits shutdown. Returns 0 on clean shutdown, 1 on
/// fatal startup error.
async fn run_exporter(config_path: std::path::PathBuf) -> ExitCode {
    use gigahub_exporter::clock::{Clock, SystemClock};
    use gigahub_exporter::config;
    use gigahub_exporter::device::DeviceClient;
    use gigahub_exporter::outputs::prometheus::SelfMetrics;

    // 1. Load + validate config.
    let config = match config::load(&config_path) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("configuration error:\n{error}");
            return ExitCode::from(1);
        }
    };

    // 2. Init tracing: pretty, human-readable output on an interactive TTY;
    //    structured JSON otherwise (systemd/journald). RUST_LOG overrides the
    //    info default.
    use std::io::IsTerminal;
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let builder = tracing_subscriber::fmt().with_env_filter(filter);
    if std::io::stdout().is_terminal() {
        builder.init();
    } else {
        builder.json().init();
    }

    // 3. Clock + credentials.
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let creds = match config::load_credentials(&config.auth) {
        Ok(creds) => creds,
        Err(error) => {
            eprintln!("credentials error:\n{error}");
            return ExitCode::from(1);
        }
    };

    // 4. Registry + self-metrics + collectors. build_collectors registers each
    //    enabled collector's renderer plus the aggregate cache-age collector.
    let mut registry = prometheus_client::registry::Registry::default();
    let self_metrics = Arc::new(SelfMetrics::new(&mut registry));

    // 5. Device client. With `--features fixtures`, GIGAHUB_EXPORTER_FIXTURES_DIR
    //    swaps in the FixtureClient for dev smoke tests only (the feature is
    //    never enabled in release artifacts).
    let client: Arc<dyn DeviceClient> = match build_client(&config, creds, &self_metrics, &clock) {
        Ok(client) => client,
        Err(error) => {
            eprintln!("device client error: {error}");
            return ExitCode::from(1);
        }
    };

    let collectors = gigahub_exporter::collectors::build_collectors(
        &config,
        &mut registry,
        self_metrics.session_age_timestamp.clone(),
        clock.clone(),
    );

    // 6. Start the runtime and await shutdown.
    let registry = Arc::new(registry);
    match gigahub_exporter::runtime::start(
        config,
        client,
        clock,
        collectors,
        registry,
        self_metrics,
    )
    .await
    {
        Ok(handle) => {
            handle.wait().await;
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("runtime failed to start: {error}");
            ExitCode::from(1)
        }
    }
}

/// Builds the production HTTP device client, or the fixture client when the
/// `fixtures` feature is enabled and `GIGAHUB_EXPORTER_FIXTURES_DIR` is set.
fn build_client(
    config: &gigahub_exporter::config::Config,
    creds: gigahub_exporter::config::Credentials,
    self_metrics: &Arc<gigahub_exporter::outputs::prometheus::SelfMetrics>,
    clock: &Arc<dyn gigahub_exporter::clock::Clock>,
) -> Result<Arc<dyn gigahub_exporter::device::DeviceClient>, gigahub_exporter::device::DeviceError>
{
    #[cfg(feature = "fixtures")]
    {
        if let Ok(dir) = std::env::var("GIGAHUB_EXPORTER_FIXTURES_DIR") {
            let _ = &creds;
            let fixture = gigahub_exporter::device::fixtures::FixtureClient::from_dir(
                std::path::Path::new(&dir),
            )?;
            return Ok(Arc::new(fixture));
        }
    }
    let client = gigahub_exporter::device::http::HttpDeviceClient::new(
        &config.device.scheme,
        &config.device.address,
        config.device.tls_accept_invalid_certs,
        creds,
        self_metrics.session_metrics(),
        self_metrics.clone(),
        clock.clone(),
        config.device.request_timeout,
        usize::from(config.device.max_concurrent_requests.max(1)),
    )?;
    Ok(Arc::new(client))
}
