# Prometheus metrics

`gigahub-exporter` exposes the GigaHub's bounded operational state and exporter
self-observability at `/metrics` using OpenMetrics text. This page is the metric
family contract. Names below are the **rendered** names: Prometheus/OpenMetrics
adds `_total` to counter families. The `info` encoder adds `_info` to the
`gigahub_device` descriptor, while duration histograms retain the registered
base names (`gigahub_exporter_collector_duration` and
`gigahub_exporter_request_duration`); those histogram observations are seconds.

## Cardinality and identity policy

> high-cardinality/identity values (MACs, hostnames, OLT identity) are NEVER used as metric labels.

IP addresses, MAC addresses, hostnames, registration identifiers, OLT/ONU
identity, free-form device strings, and raw error text are never metric labels.
Host identities are emitted only in sealed structured observations. Device
interface names, the bounded state enums listed below, and bounded
DHCP-pool/SFP inventories are the explicit metric-label exceptions implemented
by the collectors. PPP credentials are never captured, logged, or exported.

## Snapshot, absence, and staleness semantics

Every domain collector publishes from a lock-free, last-known-good snapshot:

* A collector's domain series are **absent until its first successful cycle**.
* A failed or timed-out cycle never replaces a good snapshot. Once the first
  snapshot exists, its series continue to be served indefinitely during device
  outages. `gigahub_exporter_collector_cache_age_seconds` exposes the age of that
  snapshot; the cache age continues to grow and there is no age cutoff.
* Optional sub-objects and sub-XPath results have the more specific absence rules
  in their sections below. A successful empty result is still a successful
  snapshot and is rendered as the documented zero/empty behavior.

Counters are the device-reported cumulative values (monotonicity is not repaired
client-side). OpenMetrics counter families are shown with their rendered
`_total` suffix below.

## Device information collector

**Source XPath:** `Device/DeviceInfo`

The required `SoftwareVersion`, `CrashHistory`, and `MemoryStatus` fields are the
schema-drift gate. `HardwareVersion` is optional.

| Rendered metric | Type; labels (allowed values) | Help | Source field / conversion | Absence semantics |
|---|---|---|---|---|
| `gigahub_device_info` | info; `model`, `model_number`, `firmware`, `hardware_version` (device model/version strings; hardware is `unknown` when absent) | `Device identity information` | `ModelName`, `ModelNumber`, `SoftwareVersion`, optional `HardwareVersion` | All device-information families are absent before the first successful `Device/DeviceInfo` cycle. |
| `gigahub_device_uptime_seconds` | gauge; none | `Device uptime in seconds` | `UpTime`; seconds (verified: the counter advanced ~1/second of wall time against a live device) | Absent with the domain snapshot. |
| `gigahub_device_reboots_total` | counter; none | `Device-reported cumulative reboot count` | `RebootCount`; exported as reported (counter monotonicity is unverified) | Absent with the domain snapshot. |
| `gigahub_device_crashes_total` | counter; none | `Device-reported cumulative crash count` | `CrashHistory.NumberOfCrash`; exported as reported | Absent with the domain snapshot. |
| `gigahub_device_memory_bytes` | gauge; `state` = `total` or `free` | `Device memory in bytes` | `MemoryStatus.Total` / `MemoryStatus.Free`, each multiplied by 1024. KB units confirmed plausible against a live device (`Total` ≈ 1 GB). | Absent with the domain snapshot; both state series are emitted after success. |

## Optical collector

**Source XPath:** `Device/Optical`

The collector selects the first interface whose `Status` is `UP`. Its required
fields are `OpticalSignalLevel`, `TransmitOpticalLevel`, `Temperature`,
`Voltage`, `BIASCurrent`, and `Stats`. If no interface is `UP` (including an
empty interface list), that is a successful link-down snapshot: only
`gigahub_optical_up 0` is emitted. `PonStats`, `RogueOnu`, `CATV`, and
`SupportedSFPs` are optional sub-objects.

Calibration is applied exactly as implemented: `milli(raw)` divides by 1000 for
RX, TX, temperature, and bias. The implementation uses `micro(raw)` for
`Voltage`, dividing by 1,000,000 (the voltage divisor is not 1000). No optical
thresholds are exported (see [Intentional omissions](#intentional-omissions)).

| Rendered metric | Type; labels (allowed values) | Help | Source field / conversion | Absence semantics |
|---|---|---|---|---|
| `gigahub_optical_up` | gauge; none | `Optical interface state` | Selected interface `Status`: 1 for `UP`, 0 when no interface is `UP` | Absent before first successful cycle; present as 0 for a successful link-down snapshot. |
| `gigahub_optical_rx_power_dbm` | gauge; none | `Optical receive power` | `Interfaces[].OpticalSignalLevel` ÷ 1000 (`milli`) | Only emitted for a successful `UP` snapshot; absent for link-down snapshots. |
| `gigahub_optical_tx_power_dbm` | gauge; none | `Optical transmit power` | `Interfaces[].TransmitOpticalLevel` ÷ 1000 (`milli`) | Only emitted for a successful `UP` snapshot; absent for link-down snapshots. |
| `gigahub_optical_temperature_celsius` | gauge; none | `Optical module temperature` | `Interfaces[].Temperature` ÷ 1000 (`milli`) | Only emitted for a successful `UP` snapshot; absent for link-down snapshots. |
| `gigahub_optical_voltage_volts` | gauge; none | `Optical module voltage` | `Interfaces[].Voltage` ÷ 1,000,000 (`micro`) | Only emitted for a successful `UP` snapshot; absent for link-down snapshots. |
| `gigahub_optical_bias_current_milliamps` | gauge; none | `Optical module bias current` | `Interfaces[].BIASCurrent` ÷ 1000 (`milli`) | Only emitted for a successful `UP` snapshot; absent for link-down snapshots. |
| `gigahub_optical_alarm_state` | gauge; `state` = `none` or `other` (one-hot) | `Optical alarm state` | `Interfaces[].Alarm`; `NONE` maps to `none`, all other values to `other` | Only emitted for a successful `UP` snapshot; both bounded state series are emitted. |
| `gigahub_optical_bytes_total` | counter; `direction` = `sent` or `received` | `Optical bytes` | `Stats.BytesSent` / `Stats.BytesReceived` | Requires the selected interface's `Stats`; absent for link-down snapshots. |
| `gigahub_optical_packets_total` | counter; `direction` = `sent` or `received` | `Optical packets` | `Stats.PacketsSent` / `Stats.PacketsReceived` | Requires `Stats`; absent for link-down snapshots. |
| `gigahub_optical_errors_total` | counter; `direction` = `sent` or `received` | `Optical errors` | `Stats.ErrorsSent` / `Stats.ErrorsReceived` | Requires `Stats`; absent for link-down snapshots. |
| `gigahub_optical_discards_total` | counter; `reason` = `checksum` or `sequence_number` | `Optical received discards` | `Stats.DiscardChecksumReceived` / `Stats.DiscardSequenceNumberReceived` | Requires `Stats`; absent for link-down snapshots. |
| `gigahub_optical_cast_packets_total` | counter; `cast` = `unicast`, `multicast`, or `broadcast`; `direction` = `sent` or `received` | `Optical cast packets` | `Stats.{Unicast,Multicast,Broadcast}PacketsSent/Received` | Requires `Stats`; absent for link-down snapshots. |
| `gigahub_optical_last_change_seconds` | gauge; none | `Optical last interface change` | `Interfaces[].LastChange` (interface-level); uptime-relative value as reported | Requires `Stats`; absent for link-down snapshots. |
| `gigahub_optical_last_stats_reset` | gauge; none | `Optical statistics reset value` | `LastStatsReset`; device units are **unverified** against a live device | Only emitted for a successful `UP` snapshot; absent for link-down snapshots. |
| `gigahub_gem_bytes_total` | counter; `gem_port` = decimal GEM Id (at most 16); `direction` = `sent` or `received` | `GEM port bytes` | `PonStats.GemPorts[].Id`, `.BytesSent`, `.BytesReceived` | Absent when `PonStats` is missing/empty, before success, or for link-down snapshots. |
| `gigahub_gem_packets_total` | counter; `gem_port` = decimal GEM Id (at most 16); `direction` = `sent` or `received` | `GEM port packets` | `PonStats.GemPorts[].PacketsSent`, `.PacketsReceived` | Same `PonStats`/link-down absence rule. |
| `gigahub_gem_discarded_packets_total` | counter; `gem_port` = decimal GEM Id (at most 16); `direction` = `sent` or `received` | `Discarded GEM port packets` | `PonStats.GemPorts[].DiscardedPacketsSent`, `.DiscardedPacketsReceived` | Same `PonStats`/link-down absence rule. |
| `gigahub_tcont_gem_packets_sent_total` | counter; `tcont` = decimal `AllocId` (at most 4) | `T-CONT GEM packets sent` | `PonStats.Tconts[].AllocId`, `.GemPacketsSent` | Absent when there are no T-CONTs, when `PonStats` is missing, before success, or for link-down snapshots. |
| `gigahub_rogue_onu_ok` | gauge; none | `Rogue ONU status` | `RogueOnu.RogueOnuStatus`; 1 iff `NO_ROGUE`, otherwise 0 | Family absent when `RogueOnu` is missing, or for link-down snapshots. |
| `gigahub_rogue_onu_count` | gauge; none | `Rogue ONU count` | `RogueOnu.RogueOnuCount` | Family absent when `RogueOnu` is missing, or for link-down snapshots. |
| `gigahub_catv_on` | gauge; none | `CATV state` | `CATV.Status`; 0 iff `OFF`, otherwise 1 | Family absent when `CATV` is missing, or for link-down snapshots. |
| `gigahub_catv_alarm_state` | gauge; `state` = `none` or `other` (one-hot) | `CATV alarm state` | `CATV.Alarm`; `NONE` maps to `none`, all other values to `other` | Family absent when `CATV` is missing, or for link-down snapshots. |
| `gigahub_optical_sfp_info` | gauge; `vendor`, `type` (bounded supported-module inventory) | `Supported optical module` | `SupportedSFPs[].VendorName`, `SupportedSFPs[].Type`; value is 1 | Family absent when `SupportedSFPs` is missing/empty, or for link-down snapshots. |

GEM ports are sorted by Id and hard-capped at **16** (`GEM_PORT_LIMIT`); excess
entries are dropped. T-CONTs are sorted by allocation Id and hard-capped at
**4** (`TCONT_LIMIT`); excess entries are dropped. These caps are safety limits,
not a promise that a device has that many ports.

## GPON registration collector

**Source XPath:** `Device/Optical/G988`

`GponState`, `OnuMode`, and the nested OLT/ONU fields form the shape gate.
Unknown state strings map to `other`; unknown ONU modes map to `other`.

| Rendered metric | Type; labels (allowed values) | Help | Source field / conversion | Absence semantics |
|---|---|---|---|---|
| `gigahub_gpon_operational` | gauge; none | `Whether GPON is operational (1=yes, 0=no).` | `GponState`; 1 iff it maps from `OPERATIONAL` to `operational`, otherwise 0 | Both GPON families are absent before the first successful cycle and retained from the last good snapshot after failures. |
| `gigahub_gpon_state_info` | gauge; `state` = `operational` or `other`; `onu_mode` = `rg_veip` or `other` (one-hot cross-product) | `Current GPON operational state and ONU mode.` | `GponState` and `OnuMode`; one series for each of the four bounded combinations | Same snapshot absence/staleness rule. |

OLT vendor/equipment/version and ONU version/vendor are parsed for future
observation delivery and logged on identity change, but are deliberately not
metric labels. `RegId` is not represented. See [Intentional omissions](#intentional-omissions).

## Ethernet collector

**Source XPath:** `Device/Ethernet`

The shape gate requires a non-empty `Interfaces` list. Each interface's
`Status`, `Enable`, `CurrentBitRate`, `DuplexMode`, `Diagnostics.CableStatus`,
`Name`, and `Statistics` shape is parsed. `MACAddress` and `Role` stay out of
metrics.

| Rendered metric | Type; labels (allowed values) | Help | Source field / conversion | Absence semantics |
|---|---|---|---|---|
| `gigahub_ethernet_status` | gauge; `interface` = device interface name (`IfcName`, e.g. `eth4`; falls back to `Alias`, then the full XPath `Name`); `state` = `up`, `down`, `dormant`, or `other` (one-hot) | `Ethernet interface operational status` | `Interfaces[].Status`, case-insensitive bounded mapping | Family absent before first success; one-hot state series are emitted per cached interface. |
| `gigahub_ethernet_enabled` | gauge; `interface` = device interface name | `Whether the Ethernet interface is enabled` | `Interfaces[].Enable` | Absent before first success. |
| `gigahub_ethernet_speed_mbps` | gauge; `interface` = device interface name | `Current Ethernet interface bit rate in Mbps` | `Interfaces[].CurrentBitRate`; interpreted as Mbps (verified `10000` on the UP handoff link) | Absent before first success. |
| `gigahub_ethernet_duplex_state` | gauge; `interface` = device interface name; `duplex` = `full`, `half`, `auto`, or `other` (one-hot) | `Ethernet interface duplex state` | `Interfaces[].DuplexMode`, case-insensitive bounded mapping | Absent before first success. |
| `gigahub_ethernet_cable_status` | gauge; `interface` = device interface name; `status` = `ok` or `other` (one-hot) | `Ethernet interface cable status` | `Interfaces[].Diagnostics.CableStatus`, case-insensitive bounded mapping | Absent before first success. |
| `gigahub_ethernet_handoff` | gauge; `interface` = device interface name | `Whether the Ethernet interface is the configured handoff` | 1 when the interface's identifier (`IfcName`, else `Alias`, else `Name`) equals configured `handoff_interface` (normally `eth4`), else 0 | Absent before first success; a missing configured handoff emits the other interfaces and logs a warning once. |
| `gigahub_ethernet_bytes_total` | counter; `interface` = device interface name; `direction` = `sent` or `received` | `Ethernet interface bytes` | `Stats.BytesSent` / `Stats.BytesReceived` (device encodes these as decimal strings) | For an interface with no `Stats`, both direction series are absent; other interfaces are unaffected. |
| `gigahub_ethernet_packets_total` | counter; `interface` = device interface name; `direction` = `sent` or `received` | `Ethernet interface packets` | `Stats.PacketsSent` / `Stats.PacketsReceived` | Same per-interface missing-`Stats` rule. |
| `gigahub_ethernet_errors_total` | counter; `interface` = device interface name; `direction` = `sent` or `received` | `Ethernet interface errors` | `Stats.ErrorsSent` / `Stats.ErrorsReceived` | Same per-interface missing-`Stats` rule. |
| `gigahub_ethernet_discards_total` | counter; `interface` = device interface name; `direction` = `sent` or `received` | `Ethernet interface discards` | `Stats.DiscardPacketsSent` / `Stats.DiscardPacketsReceived` | Same per-interface missing-`Stats` rule. |

One `Device/Ethernet` read returns every interface, so non-handoff interfaces
are not put on a separate lower-frequency schedule.

## Host presence collector

**Source XPath:** `Device/Hosts`

The `Device/Hosts` subtree is an object; the host table is the `Hosts` array
within it (alongside device metadata the collector ignores) and may be empty.
Every returned host is retained in the snapshot. Identity fields (`HostName`,
`IPAddress`, `PhysAddress`, `Layer3Interface`) are additionally written to the
structured observation output when enabled; no exporter-side host cap or
truncation is applied.

| Rendered metric | Type; labels (allowed values) | Help | Source field / conversion | Absence semantics |
|---|---|---|---|---|
| `gigahub_hosts_total` | gauge; none | `Number of hosts reported by the gateway` | Number of entries in the `Device/Hosts` list | Absent before first success; a successful empty list emits 0. |
| `gigahub_hosts_active` | gauge; none | `Number of active hosts reported by the gateway` | Count of entries whose `Active` is true | Absent before first success; a successful empty list emits 0. |
| `gigahub_hosts_by_source` | gauge; `source` = `dhcp`, `static`, or `other` | `Number of hosts by address source` | `AddressSource`; `DHCP` → `dhcp`, `STATIC` → `static`, all other strings → `other` | Absent before first success; all three bounded source series are emitted (zero when no hosts of that source). |
| `gigahub_hosts_by_interface_type` | gauge; `interface_type` = `ethernet`, `wifi`, or `other` | `Number of hosts by interface type` | `InterfaceType`; `Ethernet` → `ethernet`, `802.11`/`WiFi` → `wifi`, all other strings → `other` | Absent before first success; all three bounded type series are emitted (zero when no hosts of that type). |
| `gigahub_hosts_active_by_interface_type` | gauge; `interface_type` = `ethernet`, `wifi`, or `other` | `Number of active hosts by interface type` | Count of entries whose `Active` is true, grouped by normalized `InterfaceType` | Absent before first success; all three bounded type series are emitted. |

### Host observation records

Each successful host cycle seals one schema-v1 snapshot. Every GigaHub host is
written as `source_type="gigahub_host"`, `kind="host_presence"` with MAC, IP,
hostname, normalized interface, `network_segment="gigahub"`, active/inactive
state, and authoritative confidence. `address_source`, raw and normalized
interface type, Layer-3 interface, and lease time remain bounded attributes.
The final line is a `snapshot_complete` control record. Files are staged,
fsynced, and atomically renamed to `.ndjson`; startup quarantines orphaned
staging files and emergency age/byte bounds are reported as data-loss metrics.

## GigaHub self-view collector

**Source XPaths, fetched sequentially:** `Device/PPP`, `Device/IP`,
`Device/DNS`, `Device/NAT`, `Device/DHCPv4`.

Only non-secret operational state is retained. The PPP type contains
`ConnectionStatus`, `Uptime`, `LastConnectionError`, and `SessionID`, and has
no username/password fields; decoy `Username`/`Password` response fields are
ignored and never exported.

Each source can fail independently. A successful source contributes its
sub-snapshot; a failed source's families are absent from the newly stored
snapshot. The cycle succeeds and stores a partial snapshot if at least one of
the five sources succeeds. If all five fail, the cycle fails and the previous
snapshot remains in service.

| Rendered metric | Type; labels (allowed values) | Help | Source field / conversion | Absence semantics |
|---|---|---|---|---|
| `gigahub_ppp_up` | gauge; none | `Whether the PPP session is connected` | `PPP.Interfaces[0].ConnectionStatus`; 1 iff mapped state is `connected`, else 0 | Absent when the PPP sub-source failed or returned no first interface; also absent until a snapshot containing PPP succeeds. |
| `gigahub_ppp_status` | gauge; `state` = `connected`, `disconnected`, `connecting`, or `other` (one-hot) | `PPP connection status` | `ConnectionStatus`; bounded case-insensitive mapping | Same PPP sub-source absence rule. |
| `gigahub_ppp_uptime_seconds` | gauge; none | `PPP session uptime in seconds` | `PPP.Interfaces[0].LastChange`; uptime-relative value as reported by the device | Same PPP sub-source absence rule. |
| `gigahub_ppp_last_error_state` | gauge; `error` = `none` or `other` (one-hot) | `PPP last connection error` | `PPP.Interfaces[0].LastConnectionError`; `ERROR_NONE` → `none`, all other values → `other` | Same PPP sub-source absence rule. |
| `gigahub_ppp_session_id` | gauge; none | `PPP session identifier` | `PPP.Interfaces[0].PPPoE.SessionID` | Same PPP sub-source absence rule. |
| `gigahub_ip_interface_up` | gauge; `interface` = device-reported IP interface name | `Whether an IP interface is up` | `IP.Interfaces[].Name` and `IP.Interfaces[].Status`; 1 iff status is `UP`, otherwise 0 | Absent when the IP sub-source failed or returned an empty interface list. |
| `gigahub_dns_servers` | gauge; none | `Number of configured DNS servers` | Count of `DNS.Client.Servers[]` | Absent when the DNS sub-source failed; a successful empty server list emits 0. |
| `gigahub_nat_port_mappings` | gauge; none | `Number of NAT port mappings` | Count of `NAT.PortMappings[]` | Absent when the NAT sub-source failed; a successful empty list emits 0. |
| `gigahub_dhcp_pool_size` | gauge; `pool` = non-empty `DHCPv4.Server.Pools[].Alias`, else `Name`, else decimal list index | `DHCP pool address capacity` | Count of IPv4 addresses in the inclusive `DHCPv4.Server.Pools[].MinAddress`..`MaxAddress` range; blank bounds (disabled pool) → 0 | Absent when the DHCPv4 sub-source failed or returned no pools. |
| `gigahub_dhcp_pool_leases` | gauge; `pool` = same bounded pool key as `gigahub_dhcp_pool_size` | `DHCP pool active leases` | Count of `DHCPv4.Server.Pools[].Clients[]` entries with `Active == true` | Absent when the DHCPv4 sub-source failed or returned no pools. |

## Exporter self-metrics

Self-metrics do not have a device XPath. They describe build identity, the
shared authenticated session, collector scheduling, snapshot freshness, and
device HTTP requests. Collector labels are limited to `device_info`, `optical`,
`gpon`, `ethernet`, `hosts`, and `selfview`. The `result` label uses the
bounded vocabulary `ok`, `auth`, `timeout`, `http`, `parse`, `session`, and
`config`. The request `error_class` label is limited to device request classes:
`auth`, `timeout`, `http`, `parse`, and `session`.

| Rendered metric | Type; labels (allowed values) | Help | Source / calculation | Absence semantics |
|---|---|---|---|---|
| `gigahub_exporter_build_info` | gauge; `version`, `revision` (build metadata) | `Build information` | Build/version and Git revision metadata; value 1 when populated | Family is registered at startup; a sample is emitted when build labels are populated. |
| `gigahub_exporter_up` | gauge; none | `Exporter health` | Latest device-client round trip: 1 on success; 0 on timeout, HTTP, auth, session, or parse failure | Registered with its default gauge value before the first request. |
| `gigahub_exporter_session_authenticated` | gauge; none | `Session authentication state` | Session manager: 1 after successful log-in; 0 after auth failure or session invalidation | Registered with default 0 before authentication. |
| `gigahub_exporter_session_last_auth_timestamp_seconds` | gauge; none | `Last successful auth timestamp` | UTC Unix timestamp recorded on successful session authentication | Registered with default 0 until a successful authentication. |
| `gigahub_exporter_session_consecutive_auth_failures` | gauge; none | `Consecutive auth failures` | Session manager's consecutive log-in failure count; reset on success | Registered with default 0. |
| `gigahub_exporter_session_age_seconds` | gauge; none | `Time in seconds since session was authenticated` | Scrape-time elapsed seconds from the stored successful-auth timestamp and injected clock | Absent until a session has authenticated; it is computed at scrape time rather than updated by a task. |
| `gigahub_exporter_collector_runs_total` | counter; `collector` = six collector names; `result` = `ok`, `auth`, `timeout`, `http`, `parse`, `session`, or `config` | `Collector cycle count by result` | Scheduler increments once per cycle outcome | A label series is created lazily when that outcome occurs. |
| `gigahub_exporter_collector_duration` | histogram; `collector` = six collector names; buckets: 0.5, 1, 2.5, 5, 10, 20, 30, 60, 90, 120 seconds | `Collector cycle duration` | Scheduler duration around each collector cycle | A collector's histogram appears after its first attempted cycle. |
| `gigahub_exporter_collector_last_success_timestamp_seconds` | gauge; `collector` = six collector names | `Last successful collector cycle` | UTC Unix timestamp set after a successful cycle | Label series is absent until that collector succeeds once. |
| `gigahub_exporter_collector_consecutive_failures` | gauge; `collector` = six collector names | `Consecutive collector failures` | Scheduler failure streak; reset to 0 after success | Label series is created on the first attempted cycle. |
| `gigahub_exporter_collector_timeout_total` | counter; `collector` = six collector names | `Collector timeout count` | Scheduler increments when the outer collector timeout fires | Label series is absent until that collector times out. |
| `gigahub_exporter_collector_cache_age_seconds` | gauge; `collector` = six collector names | `Time in seconds since collector cache was successfully updated` | Scrape-time monotonic elapsed time since each collector's cached snapshot was stored | Each collector label is absent until that collector has a successful domain cycle; age grows while serving stale data. |
| `gigahub_exporter_request_duration` | histogram; none; buckets: 0.5, 1, 2.5, 5, 7.5, 10, 15, 20, 30 seconds | `Device request duration` | HTTP device-client duration for completed requests, including failures | Registered at startup; histogram count is zero before requests. |
| `gigahub_exporter_request_errors_total` | counter; `error_class` = `auth`, `timeout`, `http`, `parse`, or `session` | `Device request errors by class` | Device-client failures classified without raw error text | A label series is created lazily when that request error class occurs. |
| `gigahub_exporter_observations_total` | counter; `collector`, `kind`, `result` | `Observation records by collector, kind, and result` | Successful data/control records sealed by the delivery actor | Created lazily on the first record. |
| `gigahub_exporter_observation_records_written_total` | counter; `kind`, `result` | `Observation records written by kind and result` | Successful NDJSON records | Created lazily on the first record. |
| `gigahub_exporter_observation_file_bytes` | gauge; none | `Byte size of the most recently sealed observation file` | Final file metadata after fsync | Registered at startup; zero before the first seal. |
| `gigahub_exporter_observation_last_write_timestamp_seconds` | gauge; none | `Epoch timestamp of the last observation record write` | Snapshot completion time | Zero before the first write. |
| `gigahub_exporter_observation_rotations_total` | counter; `result` = `ok` or `error` | `Observation file sealing operations by result` | Atomic staging-to-sealed publication | Created lazily on the first attempt. |
| `gigahub_exporter_observation_sealed_files` | gauge; none | `Sealed observation files awaiting collection` | Delivery-directory inventory | Zero when drained. |
| `gigahub_exporter_observation_sealed_bytes` | gauge; none | `Bytes in sealed observation files awaiting collection` | Delivery-directory inventory | Zero when drained. |
| `gigahub_exporter_observation_oldest_sealed_age_seconds` | gauge; none | `Age of the oldest sealed observation file` | Delivery-directory inventory | Zero when drained. |
| `gigahub_exporter_observation_emergency_deletions_total` | counter; none | `Emergency observation file deletions` | Age/byte emergency bound enforcement | Zero until deletion. |
| `gigahub_exporter_observation_data_loss_records_total` | counter; none | `Observation records lost to emergency deletion` | Records counted before emergency deletion | Zero until loss. |
| `gigahub_exporter_observation_staging_quarantined_total` | counter; none | `Leftover staging files quarantined on startup` | Startup directory recovery | Zero until recovery. |
| `gigahub_exporter_observation_write_failures_total` | counter; none | `Observation write failures` | Failed staging, encoding, fsync, or seal | Zero until failure. |
| `gigahub_exporter_observation_last_seal_timestamp_seconds` | gauge; none | `Epoch timestamp of the last sealed observation file` | Successful seal completion | Zero before the first seal. |
| `gigahub_exporter_observation_staging_files` | gauge; none | `Active observation staging files` | Delivery-directory inventory | Normally zero between writes. |

## Intentional omissions

* Device-reported optical lower/upper thresholds and transmit-power thresholds
  (REQ §7.3/§22.2) are read neither into metric labels nor exported metric
  values. Alerting thresholds belong to Grafana/Alertmanager configuration.
* OLT identity labels (vendor, equipment ID, versions, and registration
  identity) are **not exported** (REQ §9.7). They remain observation-side data
  pending observation delivery; GPON metric labels contain only the bounded
  state and ONU mode.
* PPP `Username` and `Password` are never captured or exported.

## Live-device calibration flags

The following wire units/calibrations are marked **unverified** and must be
confirmed against a live device: Ethernet `CurrentBitRate` as Mbps, device
`UpTime` as seconds, device memory `MemoryStatus.Total`/`Free` as KB, PPP
`Uptime` as seconds, and optical `LastStatsReset` units. The optical power,
temperature, and bias fields use `milli` (divide by 1000); optical voltage uses
the code's `micro` helper (divide by 1,000,000). 
