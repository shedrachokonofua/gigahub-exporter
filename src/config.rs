//! Typed configuration and validation.
//!
//! Reads `config.toml` into a validated `Config`. All validation errors are
//! aggregated into a single report; the caller decides whether to fatal-exit.

use serde::Deserialize;
use std::fmt;
use std::fs;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::time::Duration;

// ---------------------------------------------------------------------------
// Config roots
// ---------------------------------------------------------------------------

/// Complete application configuration (resolved, not directly deserialized).
#[derive(Debug)]
pub struct Config {
    pub server: ServerConfig,
    pub device: DeviceConfig,
    pub auth: AuthConfig,
    pub observations: ObservationsConfig,
    pub collectors: CollectorsConfig,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    #[serde(default = "default_listen")]
    pub listen: SocketAddr,
    #[serde(default = "default_shutdown_timeout", with = "awhile::serde")]
    pub shutdown_timeout: Duration,
    pub state_directory: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceConfig {
    #[serde(default = "default_instance")]
    pub instance: String,
    pub address: String,
    #[serde(default = "default_request_timeout", with = "awhile::serde")]
    pub request_timeout: Duration,
    #[serde(default = "default_max_concurrent")]
    pub max_concurrent_requests: u8,
    /// Transport scheme: `"http"` (default) or `"https"` (REQ 3.8).
    #[serde(default = "default_scheme")]
    pub scheme: String,
    /// Accept the device's self-signed TLS certificate. The GigaHub's cert
    /// (`CN=self-signedkey`) can never pass hostname verification, so HTTPS
    /// against this device requires opting into encryption-without-
    /// authentication. Only meaningful (and only accepted) with
    /// `scheme = "https"`.
    #[serde(default)]
    pub tls_accept_invalid_certs: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthConfig {
    pub method: String,
    pub username_file: PathBuf,
    pub password_file: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservationsConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub directory: PathBuf,
    #[serde(default = "default_staging_suffix")]
    pub staging_suffix: String,
    #[serde(default = "default_sealed_suffix")]
    pub sealed_suffix: String,
    #[serde(default = "default_max_records_per_file")]
    pub max_records_per_file: usize,
    #[serde(default = "default_max_open_duration", with = "awhile::serde")]
    pub max_open_duration: Duration,
    #[serde(default = "default_emergency_max_age", with = "awhile::serde")]
    pub emergency_max_age: Duration,
    #[serde(default = "default_emergency_max_bytes")]
    pub emergency_max_bytes: u64,
}

impl Default for ObservationsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            directory: PathBuf::new(),
            staging_suffix: default_staging_suffix(),
            sealed_suffix: default_sealed_suffix(),
            max_records_per_file: default_max_records_per_file(),
            max_open_duration: default_max_open_duration(),
            emergency_max_age: default_emergency_max_age(),
            emergency_max_bytes: default_emergency_max_bytes(),
        }
    }
}

// ---------------------------------------------------------------------------
// Resolved collector configs (public)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct CollectorsConfig {
    pub device_info: CollectorEntry,
    pub optical: CollectorEntry,
    pub gpon: CollectorEntry,
    pub ethernet: EthernetCollectorEntry,
    pub hosts: CollectorEntry,
    pub selfview: CollectorEntry,
}

#[derive(Debug, Clone)]
pub struct CollectorEntry {
    pub enabled: bool,
    pub interval: Duration,
    pub timeout: Duration,
}

#[derive(Debug, Clone)]
pub struct EthernetCollectorEntry {
    pub enabled: bool,
    pub interval: Duration,
    pub timeout: Duration,
    pub handoff_interface: String,
}

// ---------------------------------------------------------------------------
// Raw deserialization types (timeout is Option so we can compute default)
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCollectorsConfig {
    #[serde(default)]
    device_info: RawDeviceInfoEntry,
    #[serde(default)]
    optical: RawCollectorEntry,
    #[serde(default)]
    gpon: RawCollectorEntry,
    #[serde(default)]
    ethernet: RawEthernetEntry,
    #[serde(default)]
    hosts: RawHostsEntry,
    #[serde(default)]
    selfview: RawSelfViewEntry,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCollectorEntry {
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default = "default_interval_30s", with = "awhile::serde")]
    interval: Duration,
    #[serde(default, with = "awhile::serde::option")]
    timeout: Option<Duration>,
}

impl Default for RawCollectorEntry {
    fn default() -> Self {
        Self {
            enabled: true,
            interval: Duration::from_secs(30),
            timeout: None,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDeviceInfoEntry {
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default = "default_interval_5m", with = "awhile::serde")]
    interval: Duration,
    #[serde(default, with = "awhile::serde::option")]
    timeout: Option<Duration>,
}

impl Default for RawDeviceInfoEntry {
    fn default() -> Self {
        Self {
            enabled: true,
            interval: Duration::from_secs(300),
            timeout: None,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHostsEntry {
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default = "default_interval_5m", with = "awhile::serde")]
    interval: Duration,
    #[serde(default, with = "awhile::serde::option")]
    timeout: Option<Duration>,
}

impl Default for RawHostsEntry {
    fn default() -> Self {
        Self {
            enabled: true,
            interval: Duration::from_secs(300),
            timeout: None,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEthernetEntry {
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default = "default_interval_30s", with = "awhile::serde")]
    interval: Duration,
    #[serde(default, with = "awhile::serde::option")]
    timeout: Option<Duration>,
    #[serde(default = "default_handoff")]
    handoff_interface: String,
}

impl Default for RawEthernetEntry {
    fn default() -> Self {
        Self {
            enabled: true,
            interval: Duration::from_secs(30),
            timeout: None,
            handoff_interface: "eth4".to_string(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSelfViewEntry {
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default = "default_interval_2m", with = "awhile::serde")]
    interval: Duration,
    #[serde(default, with = "awhile::serde::option")]
    timeout: Option<Duration>,
}

impl Default for RawSelfViewEntry {
    fn default() -> Self {
        Self {
            enabled: true,
            interval: Duration::from_secs(120),
            timeout: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Default helpers
// ---------------------------------------------------------------------------

fn default_listen() -> SocketAddr {
    SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(127, 0, 0, 1), 9343))
}

fn default_shutdown_timeout() -> Duration {
    Duration::from_secs(15)
}

fn default_request_timeout() -> Duration {
    Duration::from_secs(15)
}

fn default_max_concurrent() -> u8 {
    1
}

fn default_true() -> bool {
    true
}

fn default_instance() -> String {
    "gigahub".to_string()
}

fn default_staging_suffix() -> String {
    ".tmp".to_string()
}

fn default_sealed_suffix() -> String {
    ".ndjson".to_string()
}

fn default_max_records_per_file() -> usize {
    5000
}

fn default_max_open_duration() -> Duration {
    Duration::from_secs(30)
}

fn default_emergency_max_age() -> Duration {
    Duration::from_secs(7 * 24 * 60 * 60)
}

fn default_emergency_max_bytes() -> u64 {
    256 * 1024 * 1024
}

fn default_interval_30s() -> Duration {
    Duration::from_secs(30)
}

fn default_interval_5m() -> Duration {
    Duration::from_secs(300)
}

fn default_interval_2m() -> Duration {
    Duration::from_secs(120)
}

fn default_scheme() -> String {
    "http".to_string()
}

fn default_handoff() -> String {
    "eth4".to_string()
}

// ---------------------------------------------------------------------------
// Credentials
// ---------------------------------------------------------------------------

/// Loaded credentials. Debug is redacted; never Clone or Serialize.
pub struct Credentials {
    pub username: String,
    password: String,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials").finish_non_exhaustive()
    }
}

#[allow(dead_code)]
impl Credentials {
    /// Returns the password. Only the session manager should call this.
    pub(crate) fn password(&self) -> &str {
        &self.password
    }
}

// ---------------------------------------------------------------------------
// Config loading
// ---------------------------------------------------------------------------

/// Loads and validates the configuration from `path`.
pub fn load(path: &Path) -> Result<Config, ConfigError> {
    let content = fs::read_to_string(path).map_err(|e| ConfigError {
        errors: vec![format!("cannot read config: {e}")],
    })?;

    let raw: RawConfig = toml::from_str(&content).map_err(|e| ConfigError {
        errors: vec![format!("cannot parse config: {e}")],
    })?;

    let config = resolve(raw);
    validate(&config)?;
    Ok(config)
}

/// Intermediate deserialization target.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    server: ServerConfig,
    device: DeviceConfig,
    auth: AuthConfig,
    #[serde(default)]
    observations: ObservationsConfig,
    #[serde(default)]
    collectors: RawCollectorsConfig,
}

/// Resolve raw config into final config, computing timeout defaults.
fn resolve(raw: RawConfig) -> Config {
    let c = raw.collectors;
    let d30 = Duration::from_secs(30);
    let d90 = Duration::from_secs(90);
    let address = raw.device.address.trim().to_string();
    Config {
        server: raw.server,
        device: DeviceConfig {
            address,
            ..raw.device
        },
        auth: raw.auth,
        observations: raw.observations,
        collectors: CollectorsConfig {
            device_info: resolve_entry(
                c.device_info.enabled,
                c.device_info.interval,
                c.device_info.timeout,
                d30,
            ),
            optical: resolve_entry(
                c.optical.enabled,
                c.optical.interval,
                c.optical.timeout,
                d30,
            ),
            gpon: resolve_entry(c.gpon.enabled, c.gpon.interval, c.gpon.timeout, d30),
            hosts: resolve_entry(c.hosts.enabled, c.hosts.interval, c.hosts.timeout, d30),
            ethernet: EthernetCollectorEntry {
                enabled: c.ethernet.enabled,
                interval: c.ethernet.interval,
                timeout: resolve_timeout(c.ethernet.interval, c.ethernet.timeout, d30),
                handoff_interface: c.ethernet.handoff_interface,
            },
            selfview: resolve_entry(
                c.selfview.enabled,
                c.selfview.interval,
                c.selfview.timeout,
                d90,
            ),
        },
    }
}

fn resolve_entry(
    enabled: bool,
    interval: Duration,
    timeout: Option<Duration>,
    default_timeout: Duration,
) -> CollectorEntry {
    CollectorEntry {
        enabled,
        interval,
        timeout: resolve_timeout(interval, timeout, default_timeout),
    }
}

/// Default timeout = min(interval, default_timeout) when not explicitly set.
fn resolve_timeout(
    interval: Duration,
    timeout: Option<Duration>,
    default_timeout: Duration,
) -> Duration {
    timeout.unwrap_or_else(|| interval.min(default_timeout))
}

/// Loads credentials from the configured files.
pub fn load_credentials(auth: &AuthConfig) -> Result<Credentials, ConfigError> {
    let username = read_cred_file(&auth.username_file, "username")?;
    let password = read_cred_file(&auth.password_file, "password")?;
    Ok(Credentials { username, password })
}

/// Normalizes a device address into a `host:port` string, applying
/// `default_port` when the address carries no explicit port. Handles
/// bracketed IPv6 literals (`[::1]` / `[::1]:443`).
#[must_use]
pub fn normalize_host_port(addr: &str, default_port: u16) -> String {
    if addr.starts_with('[') {
        if addr
            .rsplit_once(']')
            .is_some_and(|(_, suffix)| suffix.starts_with(':'))
        {
            addr.to_string()
        } else {
            format!("{addr}:{default_port}")
        }
    } else if addr.contains(':') {
        addr.to_string()
    } else {
        format!("{addr}:{default_port}")
    }
}

fn read_cred_file(path: &Path, label: &str) -> Result<String, ConfigError> {
    let content = fs::read_to_string(path).map_err(|e| ConfigError {
        errors: vec![format!("cannot read {label} file {}: {e}", path.display())],
    })?;
    // Trim exactly one trailing \n or \r\n if present
    let trimmed = if content.ends_with("\r\n") {
        &content[..content.len() - 2]
    } else if content.ends_with('\n') {
        &content[..content.len() - 1]
    } else {
        &content
    };
    if trimmed.is_empty() {
        return Err(ConfigError {
            errors: vec![format!("{label} file {} is empty", path.display())],
        });
    }
    Ok(trimmed.to_string())
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

/// Validation error — aggregates all problems.
#[derive(Debug, thiserror::Error)]
#[error("configuration errors:\n{}", errors.join("\n"))]
pub struct ConfigError {
    pub errors: Vec<String>,
}

impl ConfigError {
    #[must_use]
    pub fn class(&self) -> crate::error::ErrorClass {
        crate::error::ErrorClass::Config
    }
}

/// Basic host[:port] validation. Accepts hostnames, IPv4, and bracketed IPv6.
fn is_valid_host_port(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }

    // Bracketed IPv6: [::1]:80 or [::1]
    if s.starts_with('[') {
        if let Some(bracket_end) = s.find(']') {
            let ip_part = &s[1..bracket_end];
            if ip_part.parse::<std::net::Ipv6Addr>().is_err() {
                return false;
            }
            let rest = &s[bracket_end + 1..];
            if rest.is_empty() {
                return true;
            }
            if let Some(port_str) = rest.strip_prefix(':') {
                return port_str.parse::<u16>().is_ok_and(|p| p > 0);
            }
        }
        return false;
    }

    // Split on last colon for host:port
    if let Some((host, port_str)) = s.rsplit_once(':') {
        if !is_valid_hostname(host) {
            return false;
        }
        return port_str.parse::<u16>().is_ok_and(|p| p > 0);
    }

    // Bare hostname or IPv4
    is_valid_hostname(s)
}

fn is_valid_hostname(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    if s.parse::<std::net::Ipv4Addr>().is_ok() {
        return true;
    }
    // Strip at most one trailing dot (absolute DNS name)
    let s = s.strip_suffix('.').unwrap_or(s);
    if s.is_empty() {
        return false;
    }
    // Total length limit: 253 bytes (RFC 1035)
    if s.len() > 253 {
        return false;
    }
    // Each label: 1-63 chars, alphanumeric at ends, hyphens only interior
    s.split('.').all(|label| {
        let len = label.len();
        len > 0
            && len <= 63
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            && !label.starts_with('-')
            && !label.ends_with('-')
    })
}
fn validate(config: &Config) -> Result<(), ConfigError> {
    let mut errs: Vec<String> = Vec::new();

    // auth.method
    if config.auth.method != "sha512" {
        errs.push("MD5 is not selectable; sha512 is mandatory (REQ 8.6)".to_string());
    }

    if config.device.instance.trim().is_empty() {
        errs.push("device.instance must not be empty".to_string());
    }
    // device.address — must be a valid host[:port]
    let addr = &config.device.address;
    if addr.is_empty() {
        errs.push("device.address must not be empty".to_string());
    } else if !is_valid_host_port(addr) {
        errs.push(format!(
            "device.address '{addr}' is not a valid host[:port]"
        ));
    }

    // device.scheme — http or https (REQ 3.8)
    match config.device.scheme.as_str() {
        "http" | "https" => {}
        other => errs.push(format!(
            "device.scheme must be \"http\" or \"https\", got '{other}'"
        )),
    }
    if config.device.tls_accept_invalid_certs && config.device.scheme != "https" {
        errs.push("device.tls_accept_invalid_certs requires device.scheme = \"https\"".to_string());
    }

    // server.listen — must not be unspecified
    let listen = &config.server.listen;
    if listen.ip().is_unspecified() {
        errs.push(format!(
            "listen {listen} must be loopback or a specific internal address"
        ));
    }

    // server.state_directory
    if config.server.state_directory.as_os_str().is_empty() {
        errs.push("server.state_directory must not be empty".to_string());
    }

    // auth files
    if config.auth.username_file.as_os_str().is_empty() {
        errs.push("auth.username_file must not be empty".to_string());
    }
    if config.auth.password_file.as_os_str().is_empty() {
        errs.push("auth.password_file must not be empty".to_string());
    }

    // request_timeout
    let rt = config.device.request_timeout;
    if rt < Duration::from_secs(1) || rt > Duration::from_secs(120) {
        errs.push(format!(
            "device.request_timeout must be 1s..=120s, got {rt:?}"
        ));
    }

    // max_concurrent_requests
    let mc = config.device.max_concurrent_requests;
    if !(1..=2).contains(&mc) {
        errs.push(format!(
            "device.max_concurrent_requests must be 1..=2, got {mc}"
        ));
    }

    let rt = config.device.request_timeout;

    // Validate each collector (always, even when disabled)
    validate_collector("device_info", &config.collectors.device_info, rt, &mut errs);
    validate_collector("optical", &config.collectors.optical, rt, &mut errs);
    validate_collector("gpon", &config.collectors.gpon, rt, &mut errs);
    validate_collector("hosts", &config.collectors.hosts, rt, &mut errs);
    validate_collector_eth("ethernet", &config.collectors.ethernet, rt, &mut errs);
    validate_collector("selfview", &config.collectors.selfview, rt, &mut errs);

    // ethernet handoff_interface
    if config.collectors.ethernet.enabled && config.collectors.ethernet.handoff_interface.is_empty()
    {
        errs.push(
            "collectors.ethernet.handoff_interface must not be empty when enabled".to_string(),
        );
    }

    if config.observations.enabled {
        if config.observations.directory.as_os_str().is_empty() {
            errs.push(
                "observations.directory is required when observations are enabled".to_string(),
            );
        }
        if config.observations.max_records_per_file == 0 {
            errs.push("observations.max_records_per_file must be greater than zero".to_string());
        }
        if config.observations.max_open_duration == Duration::ZERO {
            errs.push("observations.max_open_duration must be greater than zero".to_string());
        }
        if config.observations.emergency_max_age == Duration::ZERO {
            errs.push("observations.emergency_max_age must be greater than zero".to_string());
        }
        if config.observations.emergency_max_bytes < 1024 * 1024 {
            errs.push("observations.emergency_max_bytes must be at least 1 MiB".to_string());
        }
        if !config.observations.staging_suffix.starts_with('.')
            || !config.observations.sealed_suffix.starts_with('.')
            || config.observations.staging_suffix == config.observations.sealed_suffix
        {
            errs.push("observation suffixes must be distinct and start with '.'".to_string());
        }
    }

    if !errs.is_empty() {
        return Err(ConfigError { errors: errs });
    }
    Ok(())
}

fn validate_collector(
    name: &str,
    entry: &CollectorEntry,
    request_timeout: Duration,
    errs: &mut Vec<String>,
) {
    let interval = entry.interval;
    let timeout = entry.timeout;

    if interval < Duration::from_secs(5) {
        errs.push(format!(
            "collectors.{name}.interval must be >= 5s, got {interval:?}"
        ));
    }
    if interval > Duration::from_secs(86400) {
        errs.push(format!(
            "collectors.{name}.interval must be <= 24h, got {interval:?}"
        ));
    }
    if timeout > interval {
        errs.push(format!(
            "collectors.{name}.timeout ({timeout:?}) must not exceed interval ({interval:?})"
        ));
    }
    if timeout < request_timeout {
        errs.push(format!(
            "collectors.{name}.timeout ({timeout:?}) must be >= device.request_timeout ({request_timeout:?})"
        ));
    }
}

fn validate_collector_eth(
    name: &str,
    entry: &EthernetCollectorEntry,
    request_timeout: Duration,
    errs: &mut Vec<String>,
) {
    let interval = entry.interval;
    let timeout = entry.timeout;

    if interval < Duration::from_secs(5) {
        errs.push(format!(
            "collectors.{name}.interval must be >= 5s, got {interval:?}"
        ));
    }
    if interval > Duration::from_secs(86400) {
        errs.push(format!(
            "collectors.{name}.interval must be <= 24h, got {interval:?}"
        ));
    }
    if timeout > interval {
        errs.push(format!(
            "collectors.{name}.timeout ({timeout:?}) must not exceed interval ({interval:?})"
        ));
    }
    if timeout < request_timeout {
        errs.push(format!(
            "collectors.{name}.timeout ({timeout:?}) must be >= device.request_timeout ({request_timeout:?})"
        ));
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn temp_config(toml: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, toml).unwrap();
        (dir, path)
    }

    fn minimal_config() -> String {
        r#"
[server]
state_directory = "/tmp/gh"

[device]
address = "192.168.2.1"

[auth]
method = "sha512"
username_file = "/tmp/u"
password_file = "/tmp/p"
"#
        .to_string()
    }

    #[test]
    fn parses_minimal_config() {
        let (_dir, path) = temp_config(&minimal_config());
        let config = load(&path).unwrap();
        assert_eq!(
            config.server.listen,
            SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(127, 0, 0, 1), 9343))
        );
        assert_eq!(config.auth.method, "sha512");
        assert_eq!(
            config.collectors.device_info.interval,
            Duration::from_secs(300)
        );
    }

    #[test]
    fn parses_compound_and_fractional_durations() {
        let toml = minimal_config()
            + "\n[collectors.optical]\ninterval = \"1h 1h\"\ntimeout = \"1m 500ms\"\n";
        let (_dir, path) = temp_config(&toml);
        let config = load(&path).unwrap();
        assert_eq!(
            config.collectors.optical.interval,
            Duration::from_secs(7200)
        );
        assert_eq!(
            config.collectors.optical.timeout,
            Duration::from_millis(60_500)
        );
    }

    #[test]
    fn rejects_md5_method() {
        let toml = minimal_config().replace("sha512", "md5");
        let (_dir, path) = temp_config(&toml);
        let err = load(&path).unwrap_err();
        assert!(err.errors.iter().any(|e| e.contains("MD5")));
    }

    #[test]
    fn rejects_empty_device_address() {
        let toml = minimal_config().replace("192.168.2.1", "");
        let (_dir, path) = temp_config(&toml);
        let err = load(&path).unwrap_err();
        assert!(err.errors.iter().any(|e| e.contains("empty")));
    }

    #[test]
    fn hostname_device_address_accepted() {
        let toml = minimal_config().replace("192.168.2.1", "gigahub.local");
        let (_dir, path) = temp_config(&toml);
        let config = load(&path).unwrap();
        assert_eq!(config.device.address, "gigahub.local");
    }

    #[test]
    fn accepts_absolute_hostname_with_trailing_dot() {
        let toml = minimal_config().replace("192.168.2.1", "gigahub.local.");
        let (_dir, path) = temp_config(&toml);
        let config = load(&path).unwrap();
        assert_eq!(config.device.address, "gigahub.local.");
    }

    #[test]
    fn accepts_hostname_with_port() {
        let toml = minimal_config().replace("192.168.2.1", "gigahub.local:8080");
        let (_dir, path) = temp_config(&toml);
        let config = load(&path).unwrap();
        assert_eq!(config.device.address, "gigahub.local:8080");
    }

    #[test]
    fn rejects_double_dot_hostname() {
        let toml = minimal_config().replace("192.168.2.1", "router..example");
        let (_dir, path) = temp_config(&toml);
        let err = load(&path).unwrap_err();
        assert!(err.errors.iter().any(|e| e.contains("host")));
    }

    #[test]
    fn rejects_trailing_double_dot() {
        let toml = minimal_config().replace("192.168.2.1", "router.example..");
        let (_dir, path) = temp_config(&toml);
        let err = load(&path).unwrap_err();
        assert!(err.errors.iter().any(|e| e.contains("host")));
    }

    #[test]
    fn accepts_absolute_hostname_with_port() {
        let toml = minimal_config().replace("192.168.2.1", "router.example.:80");
        let (_dir, path) = temp_config(&toml);
        let config = load(&path).unwrap();
        assert_eq!(config.device.address, "router.example.:80");
    }

    #[test]
    fn rejects_dot_only() {
        let toml = minimal_config().replace("192.168.2.1", ".");
        let (_dir, path) = temp_config(&toml);
        let err = load(&path).unwrap_err();
        assert!(
            err.errors
                .iter()
                .any(|e| e.contains("host") || e.contains("empty"))
        );
    }

    #[test]
    fn trims_whitespace_from_address() {
        let toml = minimal_config().replace("192.168.2.1", " 192.168.2.1 ");
        let (_dir, path) = temp_config(&toml);
        let config = load(&path).unwrap();
        assert_eq!(config.device.address, "192.168.2.1");
    }

    #[test]
    fn accepts_253_byte_hostname() {
        // 63 + 1 + 63 + 1 + 63 + 1 + 61 = 253
        let label63 = "a".repeat(63);
        let label61 = "b".repeat(61);
        let host = format!("{label63}.{label63}.{label63}.{label61}");
        assert_eq!(host.len(), 253);
        let toml = minimal_config().replace("192.168.2.1", &host);
        let (_dir, path) = temp_config(&toml);
        let config = load(&path).unwrap();
        assert_eq!(config.device.address, host);
    }

    #[test]
    fn rejects_254_byte_hostname() {
        let label63 = "a".repeat(63);
        let label62 = "b".repeat(62);
        let host = format!("{label63}.{label63}.{label63}.{label62}");
        assert_eq!(host.len(), 254);
        let toml = minimal_config().replace("192.168.2.1", &host);
        let (_dir, path) = temp_config(&toml);
        let err = load(&path).unwrap_err();
        assert!(err.errors.iter().any(|e| e.contains("host")));
    }

    #[test]
    fn rejects_unspecified_listen() {
        let toml = minimal_config().replace(
            "[server]\nstate_directory = \"/tmp/gh\"",
            "[server]\nlisten = \"0.0.0.0:9343\"\nstate_directory = \"/tmp/gh\"",
        );
        let (_dir, path) = temp_config(&toml);
        let err = load(&path).unwrap_err();
        let msgs = err.errors.join(" ");
        assert!(
            msgs.contains("unspecified") || msgs.contains("loopback"),
            "expected unspecified/loopback in: {msgs}"
        );
    }

    #[test]
    fn scheme_defaults_to_http_with_tls_knob_off() {
        let (_dir, path) = temp_config(&minimal_config());
        let config = load(&path).unwrap();
        assert_eq!(config.device.scheme, "http");
        assert!(!config.device.tls_accept_invalid_certs);
    }

    #[test]
    fn accepts_https_scheme() {
        let toml = minimal_config().replace(
            "address = \"192.168.2.1\"",
            "address = \"192.168.2.1\"\nscheme = \"https\"\ntls_accept_invalid_certs = true",
        );
        let (_dir, path) = temp_config(&toml);
        let config = load(&path).unwrap();
        assert_eq!(config.device.scheme, "https");
        assert!(config.device.tls_accept_invalid_certs);
    }

    #[test]
    fn rejects_bogus_scheme() {
        let toml = minimal_config().replace(
            "address = \"192.168.2.1\"",
            "address = \"192.168.2.1\"\nscheme = \"ftp\"",
        );
        let (_dir, path) = temp_config(&toml);
        let err = load(&path).unwrap_err();
        assert!(err.errors.iter().any(|e| e.contains("device.scheme")));
    }

    #[test]
    fn rejects_tls_knob_with_http_scheme() {
        let toml = minimal_config().replace(
            "address = \"192.168.2.1\"",
            "address = \"192.168.2.1\"\ntls_accept_invalid_certs = true",
        );
        let (_dir, path) = temp_config(&toml);
        let err = load(&path).unwrap_err();
        assert!(
            err.errors
                .iter()
                .any(|e| e.contains("tls_accept_invalid_certs"))
        );
    }

    #[test]
    fn rejects_empty_state_directory() {
        let toml = minimal_config().replace("\"/tmp/gh\"", "\"\"");
        let (_dir, path) = temp_config(&toml);
        let err = load(&path).unwrap_err();
        assert!(err.errors.iter().any(|e| e.contains("state_directory")));
    }

    #[test]
    fn rejects_empty_username_file() {
        let toml = minimal_config().replace("\"/tmp/u\"", "\"\"");
        let (_dir, path) = temp_config(&toml);
        let err = load(&path).unwrap_err();
        assert!(err.errors.iter().any(|e| e.contains("username_file")));
    }

    #[test]
    fn rejects_interval_too_short() {
        let toml = minimal_config() + "\n[collectors.optical]\ninterval = \"2s\"\n";
        let (_dir, path) = temp_config(&toml);
        let err = load(&path).unwrap_err();
        let msgs = err.errors.join(" ");
        assert!(
            msgs.contains("optical") && msgs.contains("interval"),
            "expected optical+interval in: {msgs}"
        );
    }

    #[test]
    fn rejects_timeout_gt_interval() {
        let toml =
            minimal_config() + "\n[collectors.optical]\ninterval = \"30s\"\ntimeout = \"60s\"\n";
        let (_dir, path) = temp_config(&toml);
        let err = load(&path).unwrap_err();
        let msgs = err.errors.join(" ");
        assert!(
            msgs.contains("timeout") && msgs.contains("exceed"),
            "expected timeout+exceed in: {msgs}"
        );
    }

    #[test]
    fn rejects_empty_handoff_interface() {
        let toml = minimal_config() + "\n[collectors.ethernet]\nhandoff_interface = \"\"\n";
        let (_dir, path) = temp_config(&toml);
        let err = load(&path).unwrap_err();
        assert!(err.errors.iter().any(|e| e.contains("handoff_interface")));
    }

    #[test]
    fn unknown_key_rejected() {
        let toml = minimal_config() + "\nunknown_key = 1\n";
        let (_dir, path) = temp_config(&toml);
        let err = load(&path).unwrap_err();
        assert!(err.errors.iter().any(|e| e.contains("unknown")));
    }

    #[test]
    fn credential_trim_newline() {
        let dir = tempfile::tempdir().unwrap();
        let u = dir.path().join("u");
        let p = dir.path().join("p");
        fs::write(&u, "admin\n").unwrap();
        fs::write(&p, "secret\r\n").unwrap();

        let auth = AuthConfig {
            method: "sha512".into(),
            username_file: u,
            password_file: p,
        };
        let creds = load_credentials(&auth).unwrap();
        assert_eq!(creds.username, "admin");
        assert_eq!(creds.password(), "secret");
    }

    #[test]
    fn credential_empty_file_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let u = dir.path().join("u");
        let p = dir.path().join("p");
        fs::write(&u, "admin\n").unwrap();
        fs::write(&p, "").unwrap();

        let auth = AuthConfig {
            method: "sha512".into(),
            username_file: u,
            password_file: p,
        };
        let err = load_credentials(&auth).unwrap_err();
        assert!(err.errors.iter().any(|e| e.contains("empty")));
    }

    #[test]
    fn validates_timing_when_disabled() {
        let toml =
            minimal_config() + "\n[collectors.optical]\nenabled = false\ninterval = \"2s\"\n";
        let (_dir, path) = temp_config(&toml);
        let err = load(&path).unwrap_err();
        let msgs = err.errors.join(" ");
        assert!(
            msgs.contains("optical") && msgs.contains("interval"),
            "expected optical+interval in: {msgs}"
        );
    }

    #[test]
    fn rejects_timeout_below_request_timeout() {
        let toml = minimal_config() + "\n[collectors.optical]\ntimeout = \"5s\"\n";
        let (_dir, path) = temp_config(&toml);
        let err = load(&path).unwrap_err();
        let msgs = err.errors.join(" ");
        assert!(
            msgs.contains("timeout") && msgs.contains("request_timeout"),
            "expected timeout+request_timeout in: {msgs}"
        );
    }

    #[test]
    fn default_timeout_is_min_of_interval_and_30s() {
        // Set request_timeout low enough that the default doesn't conflict
        let toml = minimal_config().replace(
            "address = \"192.168.2.1\"",
            "address = \"192.168.2.1\"\nrequest_timeout = \"5s\"",
        ) + "\n[collectors.optical]\ninterval = \"10s\"\n";
        let (_dir, path) = temp_config(&toml);
        let config = load(&path).unwrap();
        assert_eq!(config.collectors.optical.timeout, Duration::from_secs(10));
    }
}
