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

## Install and first scrape

Build from this repository on a supported Rust toolchain (Rust 1.100.1 per
`Cargo.toml`), or use the pinned Nix package:

```bash
nix develop
cargo build --release
# Binary: target/release/gigahub-exporter

# Alternatively, on x86_64 Linux:
nix build .#packages.x86_64-linux.default
# Binary: result/bin/gigahub-exporter
```

The Nix package is also built by CI as a 30-day artifact. See
[CHANGELOG.md](CHANGELOG.md) for release history.

Create a configuration using the example below, set the device address and
credential paths, and supply readable username and password files. Observations
are disabled by default; enable them explicitly for host-presence files.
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

## Configuration

A minimal metrics-only configuration (replace the address and credential paths
for your gateway) is:

```toml
[server]
state_directory = "/var/lib/gigahub-exporter"

[device]
address = "192.0.2.1"

[auth]
method = "sha512"
username_file = "/run/secrets/gigahub-username"
password_file = "/run/secrets/gigahub-password"
```

Durations use humantime strings such as `30s` or `5m`. Unknown keys are
rejected. Settings not shown in the minimal example have these defaults:

| Setting | Default and behavior |
|---|---|
| `server.listen` | `127.0.0.1:9343`; loopback or a specific address, not an unspecified address. |
| `server.shutdown_timeout` | `15s` for collector and HTTP shutdown. |
| `server.state_directory` | Required writable directory; created with mode 0700 if missing. |
| `device.address` | Required hostname, IPv4 or bracketed IPv6, optionally with port. |
| `device.instance` | `gigahub`; non-empty stable source identity for observations. |
| `device.scheme` | `http`; `https` is also supported, defaulting to port 443 rather than 80. |
| `device.tls_accept_invalid_certs` | `false`; only allowed with HTTPS. See transport security below. |
| `device.request_timeout` | `15s`; allowed range `1s` to `120s`. |
| `device.max_concurrent_requests` | `1`; allowed values 1 or 2. |
| `auth.method` | Required `sha512`; MD5 is not selectable. |
| `auth.username_file`, `auth.password_file` | Required readable credential files, loaded at startup. |
| `observations.enabled` | `false`; enable explicitly for host-presence files. |
| `observations.directory` | Required when enabled; writable by the service. |
| `observations.staging_suffix`, `observations.sealed_suffix` | `.tmp`, `.ndjson`; distinct and both start with `.`. |
| `observations.max_records_per_file` | `5000`; positive data-record limit per file, excluding terminal control record. |
| `observations.max_open_duration` | `30s`; positive timeout for reserving writer capacity and awaiting snapshot delivery. A submitted write may still complete after the caller times out. |
| `observations.emergency_max_age` | `7d`; positive maximum sealed-file age before emergency deletion. |
| `observations.emergency_max_bytes` | `268435456` bytes; minimum 1 MiB. |

Every collector is enabled by default. Configure `[collectors.<name>]` with
`enabled`, `interval`, and `timeout`. Intervals are 5 seconds through 24 hours;
timeout must be at least the device request timeout and no greater than the
interval, including for disabled collectors. The default timeout is the lesser
of the interval and 30 seconds, except self-view uses 90 seconds. Default
intervals are:

| Collector | Interval | Source |
|---|---|---|
| `device_info` | `30s` | `Device/DeviceInfo` |
| `optical` | `30s` | `Device/Optical` |
| `gpon` | `5m` | `Device/Optical/G988` |
| `ethernet` | `30s` | `Device/Ethernet` |
| `hosts` | `5m` | `Device/Hosts` |
| `selfview` | `2m` | PPP, IP, DNS, NAT and DHCPv4 |

`collectors.ethernet.handoff_interface` defaults to `eth4`; set it to the
actual interface identifier. A missing handoff is warned about once and does
not suppress other interfaces. For example, to enable observations:

```toml
[observations]
enabled = true
directory = "/var/lib/gigahub-exporter/observations"

[collectors.hosts]
interval = "5m"
```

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

Domain series are absent until the collector's first successful cycle. A failed
or timed-out cycle retains its last good snapshot indefinitely, so monitor
`gigahub_exporter_collector_cache_age_seconds`, failures and timeouts rather
than interpreting a reachable endpoint as fresh data. Device counters are
reported as-is, without monotonicity repair. Histograms also expose bucket,
sum and count samples; their observations are in seconds. `none` in the labels
column means no labels. One-hot gauges emit all listed bounded states.

For optical link-down, only `gigahub_optical_up 0` is emitted. Ethernet interface
names fall back from `IfcName` to `Alias` to `Name`. GEM and T-CONT inventories
are sorted and capped at 16 and 4 respectively. Self-view fetches PPP, IP, DNS,
NAT and DHCPv4 independently: any successful source makes a new snapshot,
which omits failed sources; when all fail the previous snapshot is retained.
A successful empty host list emits zero counts and all bounded host label
values. Missing metrics are not necessarily zero.

Collector labels are `device_info`, `optical`, `gpon`, `ethernet`, `hosts` and
`selfview`. Device/interface names and bounded state or inventory labels are
exported; host IPs, MACs, names, OLT/ONU identity, raw errors and PPP
credentials are not metric labels.

### Device information

| Rendered metric | Type; labels (allowed values) | Source field / conversion | Absence semantics |
|---|---|---|---|
| `gigahub_device_info` | info; `model`, `model_number`, `firmware`, `hardware_version` (device model/version strings; hardware is `unknown` when absent) | `ModelName`, `ModelNumber`, `SoftwareVersion`, optional `HardwareVersion` | All device-information families are absent before the first successful `Device/DeviceInfo` cycle. |
| `gigahub_device_uptime_seconds` | gauge; none | `UpTime`; seconds (verified: the counter advanced ~1/second of wall time against a live device) | Absent with the domain snapshot. |
| `gigahub_device_reboots_total` | counter; none | `RebootCount`; exported as reported (counter monotonicity is unverified) | Absent with the domain snapshot. |
| `gigahub_device_crashes_total` | counter; none | `CrashHistory.NumberOfCrash`; exported as reported | Absent with the domain snapshot. |
| `gigahub_device_memory_bytes` | gauge; `state` = `total` or `free` | `MemoryStatus.Total` / `MemoryStatus.Free`, each multiplied by 1024. KB units confirmed plausible against a live device (`Total` ≈ 1 GB). | Absent with the domain snapshot; both state series are emitted after success. |

### Optical

| Rendered metric | Type; labels (allowed values) | Source field / conversion | Absence semantics |
|---|---|---|---|
| `gigahub_optical_up` | gauge; none | Selected interface `Status`: 1 for `UP`, 0 when no interface is `UP` | Absent before first successful cycle; present as 0 for a successful link-down snapshot. |
| `gigahub_optical_rx_power_dbm` | gauge; none | `Interfaces[].OpticalSignalLevel` ÷ 1000 (`milli`) | Only emitted for a successful `UP` snapshot; absent for link-down snapshots. |
| `gigahub_optical_tx_power_dbm` | gauge; none | `Interfaces[].TransmitOpticalLevel` ÷ 1000 (`milli`) | Only emitted for a successful `UP` snapshot; absent for link-down snapshots. |
| `gigahub_optical_temperature_celsius` | gauge; none | `Interfaces[].Temperature` ÷ 1000 (`milli`) | Only emitted for a successful `UP` snapshot; absent for link-down snapshots. |
| `gigahub_optical_voltage_volts` | gauge; none | `Interfaces[].Voltage` ÷ 1,000,000 (`micro`) | Only emitted for a successful `UP` snapshot; absent for link-down snapshots. |
| `gigahub_optical_bias_current_milliamps` | gauge; none | `Interfaces[].BIASCurrent` ÷ 1000 (`milli`) | Only emitted for a successful `UP` snapshot; absent for link-down snapshots. |
| `gigahub_optical_alarm_state` | gauge; `state` = `none` or `other` (one-hot) | `Interfaces[].Alarm`; `NONE` maps to `none`, all other values to `other` | Only emitted for a successful `UP` snapshot; both bounded state series are emitted. |
| `gigahub_optical_bytes_total` | counter; `direction` = `sent` or `received` | `Stats.BytesSent` / `Stats.BytesReceived` | Requires the selected interface's `Stats`; absent for link-down snapshots. |
| `gigahub_optical_packets_total` | counter; `direction` = `sent` or `received` | `Stats.PacketsSent` / `Stats.PacketsReceived` | Requires `Stats`; absent for link-down snapshots. |
| `gigahub_optical_errors_total` | counter; `direction` = `sent` or `received` | `Stats.ErrorsSent` / `Stats.ErrorsReceived` | Requires `Stats`; absent for link-down snapshots. |
| `gigahub_optical_discards_total` | counter; `reason` = `checksum` or `sequence_number` | `Stats.DiscardChecksumReceived` / `Stats.DiscardSequenceNumberReceived` | Requires `Stats`; absent for link-down snapshots. |
| `gigahub_optical_cast_packets_total` | counter; `cast` = `unicast`, `multicast`, or `broadcast`; `direction` = `sent` or `received` | `Stats.{Unicast,Multicast,Broadcast}PacketsSent/Received` | Requires `Stats`; absent for link-down snapshots. |
| `gigahub_optical_last_change_seconds` | gauge; none | `Interfaces[].LastChange` (interface-level); uptime-relative value as reported | Requires `Stats`; absent for link-down snapshots. |
| `gigahub_optical_last_stats_reset` | gauge; none | `LastStatsReset`; device units are **unverified** against a live device | Only emitted for a successful `UP` snapshot; absent for link-down snapshots. |
| `gigahub_gem_bytes_total` | counter; `gem_port` = decimal GEM Id (at most 16); `direction` = `sent` or `received` | `PonStats.GemPorts[].Id`, `.BytesSent`, `.BytesReceived` | Absent when `PonStats` is missing/empty, before success, or for link-down snapshots. |
| `gigahub_gem_packets_total` | counter; `gem_port` = decimal GEM Id (at most 16); `direction` = `sent` or `received` | `PonStats.GemPorts[].PacketsSent`, `.PacketsReceived` | Same `PonStats`/link-down absence rule. |
| `gigahub_gem_discarded_packets_total` | counter; `gem_port` = decimal GEM Id (at most 16); `direction` = `sent` or `received` | `PonStats.GemPorts[].DiscardedPacketsSent`, `.DiscardedPacketsReceived` | Same `PonStats`/link-down absence rule. |
| `gigahub_tcont_gem_packets_sent_total` | counter; `tcont` = decimal `AllocId` (at most 4) | `PonStats.Tconts[].AllocId`, `.GemPacketsSent` | Absent when there are no T-CONTs, when `PonStats` is missing, before success, or for link-down snapshots. |
| `gigahub_rogue_onu_ok` | gauge; none | `RogueOnu.RogueOnuStatus`; 1 iff `NO_ROGUE`, otherwise 0 | Family absent when `RogueOnu` is missing, or for link-down snapshots. |
| `gigahub_rogue_onu_count` | gauge; none | `RogueOnu.RogueOnuCount` | Family absent when `RogueOnu` is missing, or for link-down snapshots. |
| `gigahub_catv_on` | gauge; none | `CATV.Status`; 0 iff `OFF`, otherwise 1 | Family absent when `CATV` is missing, or for link-down snapshots. |
| `gigahub_catv_alarm_state` | gauge; `state` = `none` or `other` (one-hot) | `CATV.Alarm`; `NONE` maps to `none`, all other values to `other` | Family absent when `CATV` is missing, or for link-down snapshots. |
| `gigahub_optical_sfp_info` | gauge; `vendor`, `type` (bounded supported-module inventory) | `SupportedSFPs[].VendorName`, `SupportedSFPs[].Type`; value is 1 | Family absent when `SupportedSFPs` is missing/empty, or for link-down snapshots. |

### GPON registration

| Rendered metric | Type; labels (allowed values) | Source field / conversion | Absence semantics |
|---|---|---|---|
| `gigahub_gpon_operational` | gauge; none | `GponState`; 1 iff it maps from `OPERATIONAL` to `operational`, otherwise 0 | Both GPON families are absent before the first successful cycle and retained from the last good snapshot after failures. |
| `gigahub_gpon_state_info` | gauge; `state` = `operational` or `other`; `onu_mode` = `rg_veip` or `other` (one-hot cross-product) | `GponState` and `OnuMode`; one series for each of the four bounded combinations | Same snapshot absence/staleness rule. |

### Ethernet

| Rendered metric | Type; labels (allowed values) | Source field / conversion | Absence semantics |
|---|---|---|---|
| `gigahub_ethernet_status` | gauge; `interface` = device interface name (`IfcName`, e.g. `eth4`; falls back to `Alias`, then the full XPath `Name`); `state` = `up`, `down`, `dormant`, or `other` (one-hot) | `Interfaces[].Status`, case-insensitive bounded mapping | Family absent before first success; one-hot state series are emitted per cached interface. |
| `gigahub_ethernet_enabled` | gauge; `interface` = device interface name | `Interfaces[].Enable` | Absent before first success. |
| `gigahub_ethernet_speed_mbps` | gauge; `interface` = device interface name | `Interfaces[].CurrentBitRate`; interpreted as Mbps (verified `10000` on the UP handoff link) | Absent before first success. |
| `gigahub_ethernet_duplex_state` | gauge; `interface` = device interface name; `duplex` = `full`, `half`, `auto`, or `other` (one-hot) | `Interfaces[].DuplexMode`, case-insensitive bounded mapping | Absent before first success. |
| `gigahub_ethernet_cable_status` | gauge; `interface` = device interface name; `status` = `ok` or `other` (one-hot) | `Interfaces[].Diagnostics.CableStatus`, case-insensitive bounded mapping | Absent before first success. |
| `gigahub_ethernet_handoff` | gauge; `interface` = device interface name | 1 when the interface's identifier (`IfcName`, else `Alias`, else `Name`) equals configured `handoff_interface` (normally `eth4`), else 0 | Absent before first success; a missing configured handoff emits the other interfaces and logs a warning once. |
| `gigahub_ethernet_bytes_total` | counter; `interface` = device interface name; `direction` = `sent` or `received` | `Stats.BytesSent` / `Stats.BytesReceived` (device encodes these as decimal strings) | For an interface with no `Stats`, both direction series are absent; other interfaces are unaffected. |
| `gigahub_ethernet_packets_total` | counter; `interface` = device interface name; `direction` = `sent` or `received` | `Stats.PacketsSent` / `Stats.PacketsReceived` | Same per-interface missing-`Stats` rule. |
| `gigahub_ethernet_errors_total` | counter; `interface` = device interface name; `direction` = `sent` or `received` | `Stats.ErrorsSent` / `Stats.ErrorsReceived` | Same per-interface missing-`Stats` rule. |
| `gigahub_ethernet_discards_total` | counter; `interface` = device interface name; `direction` = `sent` or `received` | `Stats.DiscardPacketsSent` / `Stats.DiscardPacketsReceived` | Same per-interface missing-`Stats` rule. |

### Host presence

| Rendered metric | Type; labels (allowed values) | Source field / conversion | Absence semantics |
|---|---|---|---|
| `gigahub_hosts_total` | gauge; none | Number of entries in the `Device/Hosts` list | Absent before first success; a successful empty list emits 0. |
| `gigahub_hosts_active` | gauge; none | Count of entries whose `Active` is true | Absent before first success; a successful empty list emits 0. |
| `gigahub_hosts_by_source` | gauge; `source` = `dhcp`, `static`, or `other` | `AddressSource`; `DHCP` → `dhcp`, `STATIC` → `static`, all other strings → `other` | Absent before first success; all three bounded source series are emitted (zero when no hosts of that source). |
| `gigahub_hosts_by_interface_type` | gauge; `interface_type` = `ethernet`, `wifi`, or `other` | `InterfaceType`; `Ethernet` → `ethernet`, `802.11`/`WiFi` → `wifi`, all other strings → `other` | Absent before first success; all three bounded type series are emitted (zero when no hosts of that type). |
| `gigahub_hosts_active_by_interface_type` | gauge; `interface_type` = `ethernet`, `wifi`, or `other` | Count of entries whose `Active` is true, grouped by normalized `InterfaceType` | Absent before first success; all three bounded type series are emitted. |

### Gateway self-view

| Rendered metric | Type; labels (allowed values) | Source field / conversion | Absence semantics |
|---|---|---|---|
| `gigahub_ppp_up` | gauge; none | `PPP.Interfaces[0].ConnectionStatus`; 1 iff mapped state is `connected`, else 0 | Absent when the PPP sub-source failed or returned no first interface; also absent until a snapshot containing PPP succeeds. |
| `gigahub_ppp_status` | gauge; `state` = `connected`, `disconnected`, `connecting`, or `other` (one-hot) | `ConnectionStatus`; bounded case-insensitive mapping | Same PPP sub-source absence rule. |
| `gigahub_ppp_uptime_seconds` | gauge; none | `PPP.Interfaces[0].LastChange`; uptime-relative value as reported by the device | Same PPP sub-source absence rule. |
| `gigahub_ppp_last_error_state` | gauge; `error` = `none` or `other` (one-hot) | `PPP.Interfaces[0].LastConnectionError`; `ERROR_NONE` → `none`, all other values → `other` | Same PPP sub-source absence rule. |
| `gigahub_ppp_session_id` | gauge; none | `PPP.Interfaces[0].PPPoE.SessionID` | Same PPP sub-source absence rule. |
| `gigahub_ip_interface_up` | gauge; `interface` = device-reported IP interface name | `IP.Interfaces[].Name` and `IP.Interfaces[].Status`; 1 iff status is `UP`, otherwise 0 | Absent when the IP sub-source failed or returned an empty interface list. |
| `gigahub_dns_servers` | gauge; none | Count of `DNS.Client.Servers[]` | Absent when the DNS sub-source failed; a successful empty server list emits 0. |
| `gigahub_nat_port_mappings` | gauge; none | Count of `NAT.PortMappings[]` | Absent when the NAT sub-source failed; a successful empty list emits 0. |
| `gigahub_dhcp_pool_size` | gauge; `pool` = non-empty `DHCPv4.Server.Pools[].Alias`, else `Name`, else decimal list index | Count of IPv4 addresses in the inclusive `DHCPv4.Server.Pools[].MinAddress`..`MaxAddress` range; blank bounds (disabled pool) → 0 | Absent when the DHCPv4 sub-source failed or returned no pools. |
| `gigahub_dhcp_pool_leases` | gauge; `pool` = same bounded pool key as `gigahub_dhcp_pool_size` | Count of `DHCPv4.Server.Pools[].Clients[]` entries with `Active == true` | Absent when the DHCPv4 sub-source failed or returned no pools. |

### Exporter and observation delivery

| Rendered metric | Type; labels (allowed values) | Source / calculation | Absence semantics |
|---|---|---|---|
| `gigahub_exporter_build_info` | gauge; `version`, `revision` (build metadata) | Build/version and Git revision metadata; value 1 when populated | Family is registered at startup; a sample is emitted when build labels are populated. |
| `gigahub_exporter_up` | gauge; none | Latest device-client round trip: 1 on success; 0 on timeout, HTTP, auth, session, or parse failure | Registered with its default gauge value before the first request. |
| `gigahub_exporter_session_authenticated` | gauge; none | Session manager: 1 after successful log-in; 0 after auth failure or session invalidation | Registered with default 0 before authentication. |
| `gigahub_exporter_session_last_auth_timestamp_seconds` | gauge; none | UTC Unix timestamp recorded on successful session authentication | Registered with default 0 until a successful authentication. |
| `gigahub_exporter_session_consecutive_auth_failures` | gauge; none | Session manager's consecutive log-in failure count; reset on success | Registered with default 0. |
| `gigahub_exporter_session_age_seconds` | gauge; none | Scrape-time elapsed seconds from the stored successful-auth timestamp and injected clock | Absent until a session has authenticated; it is computed at scrape time rather than updated by a task. |
| `gigahub_exporter_collector_runs_total` | counter; `collector` = six collector names; `result` = `ok`, `auth`, `timeout`, `http`, `parse`, `session`, or `config` | Scheduler increments once per cycle outcome | A label series is created lazily when that outcome occurs. |
| `gigahub_exporter_collector_duration` | histogram; `collector` = six collector names; buckets: 0.5, 1, 2.5, 5, 10, 20, 30, 60, 90, 120 seconds | Scheduler duration around each collector cycle | A collector's histogram appears after its first attempted cycle. |
| `gigahub_exporter_collector_last_success_timestamp_seconds` | gauge; `collector` = six collector names | UTC Unix timestamp set after a successful cycle | Label series is absent until that collector succeeds once. |
| `gigahub_exporter_collector_consecutive_failures` | gauge; `collector` = six collector names | Scheduler failure streak; reset to 0 after success | Label series is created on the first attempted cycle. |
| `gigahub_exporter_collector_timeout_total` | counter; `collector` = six collector names | Scheduler increments when the outer collector timeout fires | Label series is absent until that collector times out. |
| `gigahub_exporter_collector_cache_age_seconds` | gauge; `collector` = six collector names | Scrape-time monotonic elapsed time since each collector's cached snapshot was stored | Each collector label is absent until that collector has a successful domain cycle; age grows while serving stale data. |
| `gigahub_exporter_request_duration` | histogram; none; buckets: 0.5, 1, 2.5, 5, 7.5, 10, 15, 20, 30 seconds | HTTP device-client duration for completed requests, including failures | Registered at startup; histogram count is zero before requests. |
| `gigahub_exporter_request_errors_total` | counter; `error_class` = `auth`, `timeout`, `http`, `parse`, or `session` | Device-client failures classified without raw error text | A label series is created lazily when that request error class occurs. |
| `gigahub_exporter_observations_total` | counter; `collector`, `kind`, `result` | Successful data/control records sealed by the delivery actor | Created lazily on the first record. |
| `gigahub_exporter_observation_records_written_total` | counter; `kind`, `result` | Successful NDJSON records | Created lazily on the first record. |
| `gigahub_exporter_observation_file_bytes` | gauge; none | Final file metadata after fsync | Registered at startup; zero before the first seal. |
| `gigahub_exporter_observation_last_write_timestamp_seconds` | gauge; none | Snapshot completion time | Zero before the first write. |
| `gigahub_exporter_observation_rotations_total` | counter; `result` = `ok` or `error` | Atomic staging-to-sealed publication | Created lazily on the first attempt. |
| `gigahub_exporter_observation_sealed_files` | gauge; none | Delivery-directory inventory | Zero when drained. |
| `gigahub_exporter_observation_sealed_bytes` | gauge; none | Delivery-directory inventory | Zero when drained. |
| `gigahub_exporter_observation_oldest_sealed_age_seconds` | gauge; none | Delivery-directory inventory | Zero when drained. |
| `gigahub_exporter_observation_emergency_deletions_total` | counter; none | Age/byte emergency bound enforcement | Zero until deletion. |
| `gigahub_exporter_observation_data_loss_records_total` | counter; none | Records counted before emergency deletion | Zero until loss. |
| `gigahub_exporter_observation_staging_quarantined_total` | counter; none | Startup directory recovery | Zero until recovery. |
| `gigahub_exporter_observation_write_failures_total` | counter; none | Failed staging, encoding, fsync, or seal | Zero until failure. |
| `gigahub_exporter_observation_last_seal_timestamp_seconds` | gauge; none | Successful seal completion | Zero before the first seal. |
| `gigahub_exporter_observation_staging_files` | gauge; none | Delivery-directory inventory | Normally zero between writes. |

Duration histogram buckets are 0.5, 1, 2.5, 5, 10, 20, 30, 60, 90 and
120 seconds for collectors, and 0.5, 1, 2.5, 5, 7.5, 10, 15, 20 and
30 seconds for requests. The source XPaths are `Device/DeviceInfo`,
`Device/Optical`, `Device/Optical/G988`, `Device/Ethernet`, `Device/Hosts`
and `Device/{PPP,IP,DNS,NAT,DHCPv4}` respectively; exporter metrics are local.
Optical threshold values and OLT identity are intentionally not exported as
metrics. Optical `LastStatsReset` units remain unverified.


## Host observations

With observations enabled (off by default), each hosts cycle that succeeds
emits one `host_presence` record per host, with no host-count cap. Compare
snapshots to detect arrivals or departures; the exporter does not emit
host-change events. The writer does emit a delivery event after data loss.

| Schema v1 record | Fields on the wire |
|---|---|
| All records | `schema_version` (integer `1`), `timestamp` (UTC RFC3339 string with milliseconds), `observation_id` (32 lowercase hex characters, for deduplication), `snapshot_id` (ULID string, shared across the cycle), `source_instance` (configured instance), `source_type` and `kind` (strings). |
| Host: `source_type="gigahub_host"`, `kind="host_presence"` | `valid_from` (cycle start), `confidence="authoritative"`, `state` (`active` or `inactive`), `network_segment="gigahub"`, `interface` (normalized type). `ip_address`, `mac_address` and `hostname` are strings omitted when empty. `attributes` contains `address_source`, `interface_type`, `interface_type_raw`, `layer3_interface` (strings) and `lease_time_remaining` (integer). |
| Delivery: `source_type="gigahub_exporter"`, `kind="event"` | `event="observation_delivery_gap"`, `valid_from` (cycle start), `confidence="strong"`. `attributes` contains `deleted_files` and `lost_records` (integers), plus `from` and `to` timestamps when known. The writer prepends this record to the next successful snapshot after emergency deletion. |
| Control: `kind="snapshot_complete"` | `collector` (string), `started_at`, `completed_at` (timestamps), `status` (`complete`, `partial` or `failed`), `record_count` (integer; all non-control records across the snapshot), `error_class` (string or explicit `null`) and `source_revision` (currently `null`). Only the **last** file of a split snapshot has this terminal record. |

Absent optional data fields are omitted, not written as `null`. In particular,
host records do not carry `event`, `pool` or `valid_until`. The [host collector](src/collectors/hosts.rs)
and [file writer](src/outputs/delivery_files.rs) define the payloads.

Files are staged owner-only, fsynced and atomically sealed as NDJSON for an
external filelog/OTel consumer. Orphaned staging files are quarantined at
startup. Emergency age and byte limits can delete uncollected files; monitor
the delivery and data-loss metrics. Delivery failure does not invalidate metric
freshness. Treat files and downstream copies as sensitive host inventories.

A minimal local consumer can inspect sealed files without touching staging
files, for example:

```sh
for file in /var/lib/gigahub-exporter/observations/*.ndjson; do
  [ -f "$file" ] || continue
  jq -c 'select(.kind == "host_presence" or .kind == "event" or .kind == "snapshot_complete")' "$file"
done
```

This is inspection, not an acknowledging receiver: it neither checkpoints nor
removes files. A production receiver should read only the configured sealed
suffix, persist its own position, handle replay idempotently using
`observation_id`, and remove a file only after durable downstream acceptance.
Group split files by `snapshot_id` and wait for `snapshot_complete`; a missing
file or control record means the snapshot cannot be treated as complete. Empty
host snapshots still have a terminal control record. Sealed filenames contain
the instance, cycle timestamp, snapshot ID and a sequence number; chunks are
published in order with the terminal chunk last.

The writer checks emergency age and byte bounds after successful writes and
periodically (every 60 seconds); it deletes oldest sealed files as needed, even
if a receiver has not consumed them. Deletions produce counters and a gap
event prepended to the next successfully written snapshot. Its `from` and `to`
are deleted files' modification timestamps, not exact observation bounds. Gap
state is held in memory, so a restart before that next write can lose the gap
notice. Delivery failures do not roll back a successful host metrics snapshot;
monitor write failures, backlog, oldest sealed age and data-loss counters.
Restrict access to both sealed and quarantined files and downstream copies.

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
