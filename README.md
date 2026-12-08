# Bell GigaHub exporter

`gigahub-exporter` collects read-only Prometheus metrics and host-presence
records from the Bell GigaHub (Sagemcom F@st 5690). It runs on a separate
monitoring host and polls the gateway's JSON API. Firmware **2.14.2** has
been validated on hardware.

**Sample scrape.** These four series, taken from the
[end-to-end fixture](tests/e2e_metrics.rs), distinguish optical signal level,
GPON registration, Ethernet handoff, and PPP session state:

```text
gigahub_optical_rx_power_dbm -22.518
gigahub_gpon_operational 1
gigahub_ethernet_status{interface="eth4",state="up"} 1
gigahub_ppp_up 1.0
```

Check collector age alongside these values: a reachable `/metrics` endpoint
can still serve a cached reading.

## Contents

- [Install and first scrape](#install-and-first-scrape)
- [Transport and security](#transport-and-security)
- [Metrics](#metrics)
- [Host observations](#host-observations)
- [Validation and limitations](#validation-and-limitations)
- [Development and references](#development-and-references)

## Install and first scrape

Build from this repository on a supported Rust toolchain (Rust 1.96.1 per
`Cargo.toml`), or use the pinned Nix package:

```bash
nix develop
cargo build --release
# Binary: target/release/gigahub-exporter

# Alternatively, on x86_64 Linux:
nix build .#packages.x86_64-linux.default
# Binary: result/bin/gigahub-exporter
```

The Nix package is also built by CI as a 30-day artifact. Aether pins its
deployment version; see [CHANGELOG.md](CHANGELOG.md) for release history.

Copy the [annotated configuration](examples/gigahub-exporter.toml), edit the
device address, and supply readable username and password files. The example
enables observations; set `[observations] enabled = false` for metrics only.
Set the state directory to a writable directory and create it with appropriate
permissions. The service account needs access to the credential files, state
directory and, if enabled, observation directory; it does not need root merely
to collect metrics. Restrict credential files and observation access to the
service account and authorized consumers.

```bash
gigahub-exporter check --config /etc/gigahub-exporter/config.toml
gigahub-exporter --config /etc/gigahub-exporter/config.toml
# In another terminal, using the example's default listen address:
curl -fsS http://127.0.0.1:9343/readyz
curl -fsS http://127.0.0.1:9343/metrics
```

Use the binary path from the build if it is not on `PATH`. The exporter binds
the configured listener and retries its device gate until authentication and a
read succeed. `/readyz` returns 200 after that gate, not after every collector
has completed; `/healthz` is liveness, `/metrics` is OpenMetrics, and `/` reports
build identity. Wait for collector cycles before expecting domain metrics.
`check` performs config, credentials, TCP reachability, informational HTTPS,
authentication, enabled XPath parsing and optical calibration checks; it
uses only `logIn` and `getValue`, does not start the listener or persist state,
and exits nonzero on a failed check.

## Transport and security

The default device transport is HTTP. For HTTPS set `scheme = "https"` and
`tls_accept_invalid_certs = true` under `[device]` for the tested gateway's
self-signed certificate. This encrypts traffic but **does not authenticate the
peer**: an attacker on the path can impersonate the gateway. Use a trusted,
access-controlled network; the opt-in is accepted only with HTTPS. Default
ports are 80 and 443 respectively. The exporter listener is separate from the
device connection; restrict its network exposure as appropriate.

Credentials are read from files and are not logged or exported. PPP usernames
and passwords reported by the device are not captured. Host MACs, IPs and
hostnames are excluded from metric labels but are sensitive data in optional
observation files. Interface names and bounded device/module inventory labels
are exported; protect metrics and logs according to your environment.

## Metrics

The [metric contract](docs/metrics.md) describes types, labels, sources,
conversion and absence semantics. Domain series appear only after a successful
cycle. Failed cycles retain the last good snapshot indefinitely; use
`gigahub_exporter_collector_cache_age_seconds` and collector failures to detect
staleness. Self-view's five sources can succeed independently, so a partially
successful cycle can omit families from failed sources.

| Collector | Device source | Operational use |
|---|---|---|
| `device_info` | `Device/DeviceInfo` | Firmware, uptime, reboots, crashes, memory |
| `optical` | `Device/Optical` | Fiber power, module health, errors and PON statistics |
| `gpon` | `Device/Optical/G988` | Registration and ONU mode |
| `ethernet` | `Device/Ethernet` | Interface and configured handoff state |
| `hosts` | `Device/Hosts` | Aggregate presence and optional identity observations |
| `selfview` | `Device/PPP`, `Device/IP`, `Device/DNS`, `Device/NAT`, `Device/DHCPv4` | PPP and gateway-side network state |

<details>
<summary>All metric family names</summary>

Counters are shown with their rendered `_total` suffix. Histogram base names
have OpenMetrics bucket, sum and count samples.

- Device: `gigahub_device_info`, `gigahub_device_uptime_seconds`, `gigahub_device_reboots_total`, `gigahub_device_crashes_total`, `gigahub_device_memory_bytes`.
- Optical: `gigahub_optical_up`, `gigahub_optical_rx_power_dbm`, `gigahub_optical_tx_power_dbm`, `gigahub_optical_temperature_celsius`, `gigahub_optical_voltage_volts`, `gigahub_optical_bias_current_milliamps`, `gigahub_optical_alarm_state`, `gigahub_optical_bytes_total`, `gigahub_optical_packets_total`, `gigahub_optical_errors_total`, `gigahub_optical_discards_total`, `gigahub_optical_cast_packets_total`, `gigahub_optical_last_change_seconds`, `gigahub_optical_last_stats_reset`, `gigahub_optical_sfp_info`.
- PON: `gigahub_gem_bytes_total`, `gigahub_gem_packets_total`, `gigahub_gem_discarded_packets_total`, `gigahub_tcont_gem_packets_sent_total`, `gigahub_rogue_onu_ok`, `gigahub_rogue_onu_count`, `gigahub_catv_on`, `gigahub_catv_alarm_state`, `gigahub_gpon_operational`, `gigahub_gpon_state_info`.
- Ethernet: `gigahub_ethernet_status`, `gigahub_ethernet_enabled`, `gigahub_ethernet_speed_mbps`, `gigahub_ethernet_duplex_state`, `gigahub_ethernet_cable_status`, `gigahub_ethernet_handoff`, `gigahub_ethernet_bytes_total`, `gigahub_ethernet_packets_total`, `gigahub_ethernet_errors_total`, `gigahub_ethernet_discards_total`.
- Hosts: `gigahub_hosts_total`, `gigahub_hosts_active`, `gigahub_hosts_by_source`, `gigahub_hosts_by_interface_type`, `gigahub_hosts_active_by_interface_type`.
- Gateway self-view: `gigahub_ppp_up`, `gigahub_ppp_status`, `gigahub_ppp_uptime_seconds`, `gigahub_ppp_last_error_state`, `gigahub_ppp_session_id`, `gigahub_ip_interface_up`, `gigahub_dns_servers`, `gigahub_nat_port_mappings`, `gigahub_dhcp_pool_size`, `gigahub_dhcp_pool_leases`.
- Exporter: `gigahub_exporter_build_info`, `gigahub_exporter_up`, `gigahub_exporter_session_authenticated`, `gigahub_exporter_session_last_auth_timestamp_seconds`, `gigahub_exporter_session_consecutive_auth_failures`, `gigahub_exporter_session_age_seconds`, `gigahub_exporter_collector_runs_total`, `gigahub_exporter_collector_duration`, `gigahub_exporter_collector_last_success_timestamp_seconds`, `gigahub_exporter_collector_consecutive_failures`, `gigahub_exporter_collector_timeout_total`, `gigahub_exporter_collector_cache_age_seconds`, `gigahub_exporter_request_duration`, `gigahub_exporter_request_errors_total`.
- Observation delivery: `gigahub_exporter_observations_total`, `gigahub_exporter_observation_records_written_total`, `gigahub_exporter_observation_file_bytes`, `gigahub_exporter_observation_last_write_timestamp_seconds`, `gigahub_exporter_observation_rotations_total`, `gigahub_exporter_observation_sealed_files`, `gigahub_exporter_observation_sealed_bytes`, `gigahub_exporter_observation_oldest_sealed_age_seconds`, `gigahub_exporter_observation_emergency_deletions_total`, `gigahub_exporter_observation_data_loss_records_total`, `gigahub_exporter_observation_staging_quarantined_total`, `gigahub_exporter_observation_write_failures_total`, `gigahub_exporter_observation_last_seal_timestamp_seconds`, `gigahub_exporter_observation_staging_files`.

</details>

## Host observations

Observations are disabled by default. When enabled, each successful host cycle
produces a schema-v1 snapshot with one `source_type="gigahub_host"`,
`kind="host_presence"` record per host and a `snapshot_complete` control
record. Host records have no `event` value; they carry optional MAC, IP and
hostname, normalized interface, `network_segment="gigahub"`, `active` or
`inactive` state, authoritative confidence, and attributes `address_source`,
`lease_time_remaining`, `interface_type`, `interface_type_raw`, and
`layer3_interface`. Snapshot and observation IDs support replay-safe consumption.
No host count cap is applied by the collector.

Files are staged owner-only, fsynced and atomically sealed as NDJSON for an
external filelog/OTel consumer. Orphaned staging files are quarantined at
startup. Emergency age and byte limits can delete uncollected files; monitor
the delivery and data-loss metrics. Delivery failure does not invalidate metric
freshness. Treat files and downstream copies as sensitive host inventories.

## Validation and limitations

The authentication chain, collector parsing, optical calibration gate and a
live metrics scrape were validated on a Bell F@st 5690 with firmware 2.14.2;
other models and firmware are not established by that test. See
[CHANGELOG.md](CHANGELOG.md) and [REQUIREMENTS.md](REQUIREMENTS.md) for scope
and remaining verification. `LastStatsReset` units remain unverified; the
metric contract identifies other calibration caveats. Values and field shapes
may differ across firmware.

For an optical link-down snapshot only `gigahub_optical_up 0` is emitted from
that collector. RX, TX, temperature and bias use raw values divided by 1,000;
voltage uses 1,000,000. Device optical thresholds and OLT identity are not
exported as metrics. GEM and T-CONT inventories are capped at 16 and 4,
respectively. Device counters are exported as reported, without monotonicity
repair. Missing metrics are not necessarily zero.

## Development and references

The [example configuration](examples/gigahub-exporter.toml) documents all
settings and collector intervals. The [metric contract](docs/metrics.md) is the
detailed reference. Fixtures under `tests/fixtures/` support development; the
`fixtures` feature and `GIGAHUB_EXPORTER_FIXTURES_DIR` select the fixture
client for local smoke testing, not release artifacts. See
[CHANGELOG.md](CHANGELOG.md) for verified wire-shape corrections.

Licensed under MIT OR Apache-2.0.
