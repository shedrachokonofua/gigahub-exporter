//! Bell-side WAN cross-check collector.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use prometheus_client::collector::Collector as PrometheusCollector;
use prometheus_client::encoding::{DescriptorEncoder, EncodeLabelSet};
use prometheus_client::metrics::MetricType;
use serde::Deserialize;

use crate::collectors::{Collector as FrameworkCollector, CollectorCtx, CollectorError};
use crate::error::ErrorClass;
use crate::outputs::prometheus::CachedSnapshot;

const PPP_XPATH: &str = "Device/PPP";
const IP_XPATH: &str = "Device/IP";
const DNS_XPATH: &str = "Device/DNS";
const NAT_XPATH: &str = "Device/NAT";
const DHCPV4_XPATH: &str = "Device/DHCPv4";

/// Snapshot of the Bell-side WAN state.
#[derive(Debug, Clone)]
pub struct SelfViewSnapshot {
    /// PPP state, when the PPP endpoint returned a complete response.
    pub ppp: Option<Ppp>,
    /// `(interface_name, is_up)` tuples from the IP endpoint.
    pub ip_interfaces: Vec<(String, bool)>,
    /// Number of configured DNS servers, when the DNS endpoint succeeded.
    pub dns_servers: Option<u64>,
    /// Number of NAT port mappings, when the NAT endpoint succeeded.
    pub nat_mappings: Option<u64>,
    /// DHCP pools from the DHCPv4 endpoint.
    pub dhcp_pools: Vec<Pool>,
}

/// Bell PPP session state.
///
/// Deliberately contains no username or password field. Device responses may
/// include those fields, but serde ignores unknown fields while deserializing
/// this type and the consumed response is never retained.
#[derive(Debug, Clone, Deserialize)]
#[serde(from = "PppWire")]
pub struct Ppp {
    /// Device-reported connection status.
    pub status: String,
    /// Session uptime in seconds, from the interface `LastChange`
    /// (uptime-relative value as reported by the device).
    pub uptime_seconds: i64,
    /// Device-reported last connection error.
    pub last_error: String,
    /// PPPoE session identifier (`PPPoE.SessionID`).
    pub session_id: i64,
}

/// Wire shape for a PPP interface. Deliberately contains no username or
/// password field; serde drops the device's `Username`/`Password` while
/// deserializing and the consumed response is never retained.
#[derive(Debug, Clone, Deserialize)]
struct PppWire {
    #[serde(rename = "ConnectionStatus")]
    connection_status: String,
    #[serde(rename = "LastChange", default)]
    last_change: i64,
    #[serde(rename = "LastConnectionError", default)]
    last_connection_error: String,
    #[serde(rename = "PPPoE", default)]
    pppoe: PppoeWire,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct PppoeWire {
    #[serde(rename = "SessionID", default)]
    session_id: i64,
}

impl From<PppWire> for Ppp {
    fn from(wire: PppWire) -> Self {
        Self {
            status: wire.connection_status,
            uptime_seconds: wire.last_change,
            last_error: wire.last_connection_error,
            session_id: wire.pppoe.session_id,
        }
    }
}

/// A DHCPv4 address pool.
#[derive(Debug, Clone)]
pub struct Pool {
    /// Alias/name used as the metric label.
    pub name: String,
    /// Number of addresses in the pool.
    pub size: i64,
    /// Number of active leases in the pool.
    pub leases: i64,
}

#[derive(Debug, Deserialize)]
struct PppResponse {
    #[serde(rename = "Interfaces")]
    interfaces: Vec<Ppp>,
}

#[derive(Debug, Deserialize)]
struct IpResponse {
    #[serde(rename = "Interfaces")]
    interfaces: Vec<IpInterface>,
}

#[derive(Debug, Deserialize)]
struct IpInterface {
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "Status")]
    status: String,
}

#[derive(Debug, Deserialize)]
struct DnsResponse {
    #[serde(rename = "Client")]
    client: DnsClient,
}

#[derive(Debug, Deserialize)]
struct DnsClient {
    #[serde(rename = "Servers", default)]
    servers: Vec<DnsServer>,
}

#[derive(Debug, Deserialize)]
struct DnsServer {
    #[allow(dead_code)]
    #[serde(rename = "DNSServer")]
    address: String,
}

#[derive(Debug, Deserialize)]
struct NatResponse {
    #[serde(rename = "PortMappings")]
    port_mappings: Vec<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct DhcpResponse {
    #[serde(rename = "Server")]
    server: DhcpServer,
}

#[derive(Debug, Deserialize)]
struct DhcpServer {
    #[serde(rename = "Pools")]
    pools: Vec<DhcpPool>,
}

#[derive(Debug, Deserialize)]
struct DhcpPool {
    #[serde(rename = "Alias")]
    alias: Option<String>,
    #[serde(rename = "Name")]
    name: Option<String>,
    /// First address in the pool range (for example `192.168.2.10`).
    #[serde(rename = "MinAddress", default)]
    min_address: String,
    /// Last address in the pool range (for example `192.168.2.200`).
    #[serde(rename = "MaxAddress", default)]
    max_address: String,
    /// Known clients; active entries are the pool's live leases.
    #[serde(rename = "Clients", default)]
    clients: Vec<DhcpClient>,
}

#[derive(Debug, Deserialize)]
struct DhcpClient {
    #[serde(rename = "Active", default)]
    active: bool,
}

/// Collector for the Bell-side PPP/IP/DNS/NAT/DHCP cross-check.
#[derive(Clone)]
pub struct SelfViewCollector {
    /// Last-known-good snapshot served to scrapes.
    pub snapshot: Arc<CachedSnapshot<SelfViewSnapshot>>,
    interval: Duration,
    timeout: Duration,
}

impl fmt::Debug for SelfViewCollector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SelfViewCollector")
            .field("interval", &self.interval)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl SelfViewCollector {
    /// Creates an empty self-view collector.
    pub fn new(interval: Duration, timeout: Duration) -> Self {
        Self {
            snapshot: Arc::new(CachedSnapshot::new()),
            interval,
            timeout,
        }
    }

    fn parse<T: serde::de::DeserializeOwned>(
        value: serde_json::Value,
        xpath: &'static str,
    ) -> Result<T, CollectorError> {
        serde_json::from_value(value)
            .map_err(|error| CollectorError::new(ErrorClass::Parse, format!("{xpath}: {error}")))
    }

    fn remember_first(first: &mut Option<CollectorError>, error: CollectorError) {
        if first.is_none() {
            *first = Some(error);
        }
    }

    async fn fetch_ppp(ctx: &CollectorCtx) -> Result<Option<Ppp>, CollectorError> {
        let value = ctx
            .client
            .get_value(PPP_XPATH)
            .await
            .map_err(CollectorError::from_device)?;
        let response: PppResponse = Self::parse(value, PPP_XPATH)?;
        Ok(response.interfaces.into_iter().next())
    }

    async fn fetch_ip(ctx: &CollectorCtx) -> Result<Vec<(String, bool)>, CollectorError> {
        let value = ctx
            .client
            .get_value(IP_XPATH)
            .await
            .map_err(CollectorError::from_device)?;
        let response: IpResponse = Self::parse(value, IP_XPATH)?;
        Ok(response
            .interfaces
            .into_iter()
            .map(|interface| (interface.name, interface.status.eq_ignore_ascii_case("UP")))
            .collect())
    }

    async fn fetch_dns(ctx: &CollectorCtx) -> Result<u64, CollectorError> {
        let value = ctx
            .client
            .get_value(DNS_XPATH)
            .await
            .map_err(CollectorError::from_device)?;
        let response: DnsResponse = Self::parse(value, DNS_XPATH)?;
        Ok(response.client.servers.len() as u64)
    }

    async fn fetch_nat(ctx: &CollectorCtx) -> Result<u64, CollectorError> {
        let value = ctx
            .client
            .get_value(NAT_XPATH)
            .await
            .map_err(CollectorError::from_device)?;
        let response: NatResponse = Self::parse(value, NAT_XPATH)?;
        Ok(response.port_mappings.len() as u64)
    }

    async fn fetch_dhcp(ctx: &CollectorCtx) -> Result<Vec<Pool>, CollectorError> {
        let value = ctx
            .client
            .get_value(DHCPV4_XPATH)
            .await
            .map_err(CollectorError::from_device)?;
        let response: DhcpResponse = Self::parse(value, DHCPV4_XPATH)?;
        Ok(response
            .server
            .pools
            .into_iter()
            .enumerate()
            .map(|(index, pool)| Pool {
                name: pool
                    .alias
                    .or(pool.name)
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| index.to_string()),
                size: pool_range_size(&pool.min_address, &pool.max_address),
                leases: pool.clients.iter().filter(|client| client.active).count() as i64,
            })
            .collect())
    }

    /// Probes every selfview source XPath in order and returns one named
    /// result per source. Used by the `check` preflight, which requires all
    /// five sources to parse (unlike `run_cycle`'s partial-success semantics).
    /// No snapshot is stored.
    pub async fn probe_sources(
        ctx: &CollectorCtx,
    ) -> Vec<(&'static str, Result<(), CollectorError>)> {
        vec![
            (PPP_XPATH, Self::fetch_ppp(ctx).await.map(|_| ())),
            (IP_XPATH, Self::fetch_ip(ctx).await.map(|_| ())),
            (DNS_XPATH, Self::fetch_dns(ctx).await.map(|_| ())),
            (NAT_XPATH, Self::fetch_nat(ctx).await.map(|_| ())),
            (DHCPV4_XPATH, Self::fetch_dhcp(ctx).await.map(|_| ())),
        ]
    }
}

#[async_trait]
impl FrameworkCollector for SelfViewCollector {
    fn name(&self) -> &'static str {
        "selfview"
    }

    fn interval(&self) -> Duration {
        self.interval
    }

    fn timeout(&self) -> Duration {
        self.timeout
    }

    async fn run_cycle(&self, ctx: &CollectorCtx) -> Result<(), CollectorError> {
        let mut first_error = None;
        let mut successes = 0_u8;

        // Keep these requests in the documented order. In particular, PPP is
        // consumed into the credential-free Ppp struct immediately.
        let ppp = match Self::fetch_ppp(ctx).await {
            Ok(value) => {
                successes += 1;
                value
            }
            Err(error) => {
                Self::remember_first(&mut first_error, error);
                None
            }
        };

        let ip_interfaces = match Self::fetch_ip(ctx).await {
            Ok(value) => {
                successes += 1;
                value
            }
            Err(error) => {
                Self::remember_first(&mut first_error, error);
                Vec::new()
            }
        };

        let dns_servers = match Self::fetch_dns(ctx).await {
            Ok(value) => {
                successes += 1;
                Some(value)
            }
            Err(error) => {
                Self::remember_first(&mut first_error, error);
                None
            }
        };

        let nat_mappings = match Self::fetch_nat(ctx).await {
            Ok(value) => {
                successes += 1;
                Some(value)
            }
            Err(error) => {
                Self::remember_first(&mut first_error, error);
                None
            }
        };

        let dhcp_pools = match Self::fetch_dhcp(ctx).await {
            Ok(value) => {
                successes += 1;
                value
            }
            Err(error) => {
                Self::remember_first(&mut first_error, error);
                Vec::new()
            }
        };

        if successes == 0 {
            if let Some(error) = first_error {
                return Err(error);
            }
            return Err(CollectorError::new(
                ErrorClass::Parse,
                "selfview: all sources failed".to_string(),
            ));
        }

        let snapshot = SelfViewSnapshot {
            ppp,
            ip_interfaces,
            dns_servers,
            nat_mappings,
            dhcp_pools,
        };
        self.snapshot.store_at(ctx.clock.monotonic(), snapshot);
        Ok(())
    }
}

#[derive(Debug, EncodeLabelSet)]
struct StateLabels {
    state: String,
}

#[derive(Debug, EncodeLabelSet)]
struct ErrorLabels {
    error: String,
}

#[derive(Debug, EncodeLabelSet)]
struct InterfaceLabels {
    interface: String,
}

#[derive(Debug, EncodeLabelSet)]
struct PoolLabels {
    pool: String,
}

fn encode_gauge(
    encoder: &mut DescriptorEncoder<'_>,
    name: &'static str,
    help: &'static str,
    value: f64,
) -> Result<(), fmt::Error> {
    let mut metric = encoder.encode_descriptor(name, help, None, MetricType::Gauge)?;
    metric.encode_gauge(&value)
}

fn ppp_state(raw: &str) -> &'static str {
    if raw.eq_ignore_ascii_case("CONNECTED") {
        "connected"
    } else if raw.eq_ignore_ascii_case("DISCONNECTED") {
        "disconnected"
    } else if raw.eq_ignore_ascii_case("CONNECTING") {
        "connecting"
    } else {
        "other"
    }
}

fn ppp_error_state(raw: &str) -> &'static str {
    if raw.eq_ignore_ascii_case("ERROR_NONE") {
        "none"
    } else {
        "other"
    }
}

/// Number of IPv4 addresses in the inclusive `[min, max]` pool range.
///
/// The GigaHub reports pool capacity only as its address bounds, so the size
/// is derived here. Unparseable or empty bounds (a disabled pool reports blank
/// addresses) yield 0.
fn pool_range_size(min: &str, max: &str) -> i64 {
    match (parse_ipv4(min), parse_ipv4(max)) {
        (Some(lo), Some(hi)) if hi >= lo => i64::from(hi - lo + 1),
        _ => 0,
    }
}

/// Parse a dotted-quad IPv4 address into its 32-bit host-order value.
fn parse_ipv4(text: &str) -> Option<u32> {
    let mut octets = [0u32; 4];
    let mut count = 0;
    for part in text.split('.') {
        if count == 4 {
            return None;
        }
        octets[count] = part.parse::<u8>().ok()? as u32;
        count += 1;
    }
    if count != 4 {
        return None;
    }
    Some((octets[0] << 24) | (octets[1] << 16) | (octets[2] << 8) | octets[3])
}

impl PrometheusCollector for SelfViewCollector {
    fn encode(&self, mut encoder: DescriptorEncoder<'_>) -> Result<(), fmt::Error> {
        let Some(snapshot) = self.snapshot.load_full() else {
            return Ok(());
        };
        let snapshot = &snapshot.1;

        if let Some(ppp) = &snapshot.ppp {
            let state = ppp_state(&ppp.status);
            encode_gauge(
                &mut encoder,
                "gigahub_ppp_up",
                "Whether the PPP session is connected",
                f64::from((state == "connected") as u8),
            )?;

            let mut status_metric = encoder.encode_descriptor(
                "gigahub_ppp_status",
                "PPP connection status",
                None,
                MetricType::Gauge,
            )?;
            for known in ["connected", "disconnected", "connecting", "other"] {
                let labels = StateLabels {
                    state: known.to_string(),
                };
                let mut family = status_metric.encode_family(&labels)?;
                family.encode_gauge(&f64::from((state == known) as u8))?;
            }

            encode_gauge(
                &mut encoder,
                "gigahub_ppp_uptime_seconds",
                "PPP session uptime in seconds",
                ppp.uptime_seconds as f64,
            )?;

            let error_state = ppp_error_state(&ppp.last_error);
            let mut error_metric = encoder.encode_descriptor(
                "gigahub_ppp_last_error_state",
                "PPP last connection error",
                None,
                MetricType::Gauge,
            )?;
            for known in ["none", "other"] {
                let labels = ErrorLabels {
                    error: known.to_string(),
                };
                let mut family = error_metric.encode_family(&labels)?;
                family.encode_gauge(&f64::from((error_state == known) as u8))?;
            }

            encode_gauge(
                &mut encoder,
                "gigahub_ppp_session_id",
                "PPP session identifier",
                ppp.session_id as f64,
            )?;
        }

        if !snapshot.ip_interfaces.is_empty() {
            let mut interface_metric = encoder.encode_descriptor(
                "gigahub_ip_interface_up",
                "Whether an IP interface is up",
                None,
                MetricType::Gauge,
            )?;
            for (name, up) in &snapshot.ip_interfaces {
                let labels = InterfaceLabels {
                    interface: name.clone(),
                };
                let mut family = interface_metric.encode_family(&labels)?;
                family.encode_gauge(&f64::from(*up as u8))?;
            }
        }

        if let Some(servers) = snapshot.dns_servers {
            encode_gauge(
                &mut encoder,
                "gigahub_dns_servers",
                "Number of configured DNS servers",
                servers as f64,
            )?;
        }

        if let Some(mappings) = snapshot.nat_mappings {
            encode_gauge(
                &mut encoder,
                "gigahub_nat_port_mappings",
                "Number of NAT port mappings",
                mappings as f64,
            )?;
        }

        if !snapshot.dhcp_pools.is_empty() {
            let mut size_metric = encoder.encode_descriptor(
                "gigahub_dhcp_pool_size",
                "DHCP pool address capacity",
                None,
                MetricType::Gauge,
            )?;
            for pool in &snapshot.dhcp_pools {
                let labels = PoolLabels {
                    pool: pool.name.clone(),
                };
                let mut family = size_metric.encode_family(&labels)?;
                family.encode_gauge(&(pool.size as f64))?;
            }

            let mut leases_metric = encoder.encode_descriptor(
                "gigahub_dhcp_pool_leases",
                "DHCP pool active leases",
                None,
                MetricType::Gauge,
            )?;
            for pool in &snapshot.dhcp_pools {
                let labels = PoolLabels {
                    pool: pool.name.clone(),
                };
                let mut family = leases_metric.encode_family(&labels)?;
                family.encode_gauge(&(pool.leases as f64))?;
            }
        }

        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn ppp_ignores_credentials() {
        let payload: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/device_ppp.json")).unwrap();
        let response: PppResponse = serde_json::from_value(payload).unwrap();
        let debug = format!("{response:?}");
        assert!(!debug.contains("bell_user@example.com"));
        assert!(!debug.contains("super_secret_password_123"));
        let ppp = response.interfaces.into_iter().next().unwrap();
        let ppp_debug = format!("{ppp:?}");
        assert!(!ppp_debug.contains("bell_user@example.com"));
        assert!(!ppp_debug.contains("super_secret_password_123"));
    }

    #[test]
    fn ppp_ignores_credentials_in_metrics() {
        let payload: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/device_ppp.json")).unwrap();
        let response: PppResponse = serde_json::from_value(payload).unwrap();
        let ppp = response.interfaces.into_iter().next().unwrap();
        let collector = SelfViewCollector::new(Duration::from_secs(120), Duration::from_secs(90));
        collector.snapshot.store(SelfViewSnapshot {
            ppp: Some(ppp),
            ip_interfaces: Vec::new(),
            dns_servers: None,
            nat_mappings: None,
            dhcp_pools: Vec::new(),
        });
        let mut registry = prometheus_client::registry::Registry::default();
        registry.register_collector(Box::new(collector));
        let mut rendered = String::new();
        prometheus_client::encoding::text::encode(&mut rendered, &registry).unwrap();
        assert!(!rendered.contains("bell_user@example.com"));
        assert!(!rendered.contains("super_secret_password_123"));
    }

    #[test]
    fn dns_fixture_has_two_servers() {
        let payload: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/device_dns.json")).unwrap();
        let response: DnsResponse = serde_json::from_value(payload).unwrap();
        assert_eq!(response.client.servers.len(), 2);
    }

    #[test]
    fn ppp_maps_uptime_and_session_id_from_wire() {
        // Verified wire shape: uptime from interface LastChange, session id
        // from the nested PPPoE object.
        let payload: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/device_ppp.json")).unwrap();
        let response: PppResponse = serde_json::from_value(payload).unwrap();
        let ppp = response.interfaces.into_iter().next().unwrap();
        assert_eq!(ppp.status, "CONNECTED");
        assert_eq!(ppp.uptime_seconds, 4_000_000);
        assert_eq!(ppp.session_id, 12345);
        assert_eq!(ppp.last_error, "ERROR_NONE");
    }

    #[test]
    fn dhcp_pool_size_from_range_and_leases_from_active_clients() {
        let payload: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/device_dhcpv4.json")).unwrap();
        let response: DhcpResponse = serde_json::from_value(payload).unwrap();
        let default = &response.server.pools[0];
        // 192.168.2.1 .. 192.168.2.254 inclusive = 254 addresses.
        assert_eq!(
            pool_range_size(&default.min_address, &default.max_address),
            254
        );
        let active = default.clients.iter().filter(|c| c.active).count();
        assert_eq!(active, 3);
    }

    #[test]
    fn dhcp_pool_range_size_handles_blank_bounds() {
        // A disabled pool reports empty address bounds.
        assert_eq!(pool_range_size("", ""), 0);
        assert_eq!(pool_range_size("192.168.2.10", ""), 0);
    }
}
