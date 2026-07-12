# GigaHub Exporter — Product Requirements

**Status:** Draft 3 (committed scope — verified surface ships v1, Bell-side cross-check on by default; 2026-07-12)
**Project:** `gigahub-exporter`
**Primary environment:** Aether homelab
**Target device:** Bell GigaHub (Sagemcom F@st 5690, ModelNumber `SagemcomFast5689E_Bell`)

## 1. Product summary

`gigahub-exporter` is a read-only telemetry and observation service for the Bell GigaHub — the home WAN-upstream device (ONT/appliance) that terminates the Bell fibre GPON link and hands off to the VyOS router over Ethernet. It turns GigaHub-specific operational state into two useful data products:

1. **Prometheus metrics** for optical health, GPON registration, Ethernet handoff status, device health, and host presence on the GigaHub-side rack segment.
2. **Structured temporal observations** for optical performance history, device identity, and GPON state transitions.

Unlike `vyos-exporter`, which runs directly on the VyOS router scraping local sources, `gigahub-exporter` runs on the Aether `monitoring-stack` VM (`10.0.2.3`) and scrapes the GigaHub **remotely** over HTTP at `192.168.2.1`. The GigaHub is a closed consumer appliance with no shell, no local process access, and no user-installable software. All collection happens through the device's Sagemcom `/cgi/json-req` authenticated HTTP API.

Device responses are slow (typically 5–10 seconds per request). The exporter therefore maintains a **snapshot cache**: each collector fetches on its own schedule, caches the parsed result, and serves `/metrics` from cache. Prometheus scrapes never block on a live device round-trip.

The exporter owns one authenticated session to the device. It performs the Sagemcom SHA-512 nonce handshake once, reuses the session for all subsequent `getValue` calls, and does not fight the web UI for session slots.

The project is narrower than `vyos-exporter`. The GigaHub is not a general-purpose router — it is an optical network terminal and residential gateway. Its observable value concentrates in the physical optical layer, GPON registration, the Ethernet handoff to VyOS, and the limited host-presence data visible on the 192.168.2.0/24 rack segment. Routing, firewalling, NAT, PPPoE, VLAN identity, and per-uplink throughput belong to VyOS and `vyos-exporter`, not to this exporter.

## 1a. Evidence taxonomy

Capability claims are tagged by how far they were verified: **[R]** reachable, **[S]** schema-verified, **[U]** units-calibrated, **[M]** counter semantics (monotonicity/reset/reboot), **[C]** cardinality-bounded. These tags are a **per-item build checklist**, not a gate on whether a capability ships: everything in §7.1–§7.2 is committed, and the tags only say what work remains to emit each value *correctly* — capture the redacted fixture, calibrate the unit, confirm the counter reset. Where a level is not yet met, the value still ships in its safe form (raw gauge before `[M]`, unit-suffixed metric only once `[U]`). Note: several §8 findings rest on a **single sample** — optical calibration, `CurrentBitRate` (assumed Mbps), `UpTime` (assumed seconds), and `RebootCount` (assumed monotonic) are **[R][S] but not yet [U]/[M]**; their units/semantics are confirmed by repeated + raw-integer fixtures during the build — a calibration task, not an inclusion gate.

## 2. Vision

The GigaHub is the single point where Bell's optical network enters the homelab. Its health determines whether the entire WAN path is viable. A loss of optical signal, GPON deregistration, or transceiver degradation can cause outages that are invisible to VyOS-side monitoring until they manifest as PPPoE drops or route loss.

The desired end state is:

- Operators can see optical signal levels (RX and TX), transceiver temperature, voltage, bias current, and GPON registration state at all times.
- Optical degradation is visible and alertable before it causes service loss.
- The Ethernet handoff link status and counters are observable from the monitoring stack.
- The OLT identity and ONU registration details are available for diagnosis.
- Host presence on the GigaHub rack segment is visible, with the understanding that only the 192.168.2.0/24 segment is visible (VLAN clients are NAT'd behind VyOS and invisible to the GigaHub).
- Aether's Grafana dashboards show optical health alongside VyOS WAN state, giving a complete picture of the upstream path.
- The exporter is a trusted, quiet part of Aether: reproducibly deployed, quiet when healthy, loud when stale or failing.

## 3. Product principles

### 3.1 Remote collection with snapshot caching

The exporter runs on `monitoring-stack`, not on the device. Device HTTP responses take 5–10 seconds. Every collector fetches on its own independent schedule, caches the parsed result, and serves `/metrics` from the most recent snapshot cache. Prometheus scrapes are served instantly from cache. A stale snapshot is better than a blocked scrape.

### 3.2 Metrics for aggregates, observations for identity

Prometheus is for bounded-cardinality numeric data: optical levels, counters, temperatures, link states. IP addresses, MAC addresses, hostnames, and OLT/ONU identifiers belong in structured observation payloads or downstream tables rather than metric labels. This carries forward the estate principle from `vyos-exporter` and Argos.

### 3.3 One authenticated session

The GigaHub supports a limited number of concurrent authenticated sessions. The exporter shall authenticate once and reuse the session for all collector requests. It shall not create new sessions on every scrape cycle. Session health, nonce freshness, and re-authentication are owned by the exporter's session manager.

### 3.4 Independent collectors

Each collector shall fail, recover, and report health independently. A timeout fetching optical data shall not prevent the Ethernet collector from publishing its cached state. Collector execution shall not overlap with itself.

### 3.5 Read-only operation

The exporter observes the GigaHub. It calls only `logIn` (authentication) and `getValue` (read) methods. It shall never call `setValue`, `addObject`, `deleteObject`, or any other mutation method. It does not modify device configuration, restart services, reboot the device, or apply remediations.

### 3.6 Operational discipline from Argos

The exporter shall carry forward the parts of Argos and `vyos-exporter` that make a small infrastructure service trustworthy:

- One narrow, compiled long-running service rather than runtime plugins or a collection framework.
- A `check` command that validates production contracts **read-only** without starting the service. `check` **does contact the device** (reachability, authentication, one read per enabled collector) but never mutates it — see §13. It does not open the metrics listener or run scheduled collection.
- Explicit startup gates, systemd readiness notification, watchdog heartbeats, and graceful shutdown.
- Independent, non-overlapping work loops with bounded concurrency, deadlines, retry budgets, and backoff.
- Fatal treatment for invalid configuration; visible retry for transient dependencies.
- Injected time rather than business logic reading the wall clock unpredictably.
- Coarse, bounded telemetry error categories; raw errors, identifiers, source output, and secrets never become metric attributes.
- A strict repository boundary: this project owns its application and data contracts; Aether owns production deployment and policy.

### 3.7 Useful without ClickHouse

Prometheus collection must remain useful without ClickHouse or observation delivery. Observations are additive. The exporter must not become unhealthy because the downstream observation store is unavailable.

### 3.8 Transport security

The Sagemcom `/cgi/json-req` API is reached over the network from `monitoring-stack` across the `192.168.2.0/24` segment, which **bypasses the VyOS firewall**. The SHA-512 handshake authenticates but does **not** encrypt the transport, and the request/response bodies carry session material. The exporter shall use **HTTPS if the GigaHub exposes it** (to be verified during build) and, regardless of transport, a host/network ACL shall restrict GigaHub management access to `monitoring-stack`. Plaintext session material shall not traverse an unrestricted path in production.

### 3.9 Credential delivery and least privilege

Credentials (`gigahub.admin_username`, `gigahub.admin_password` in SOPS) shall be delivered at runtime via the estate path **SOPS → OpenBao → vault-agent → root-owned systemd credential file**. The exporter reads the final credential file and **never decrypts SOPS itself**. Secrets never appear in Git, process arguments, logs, metrics, or observation attributes. The Bell PPPoE credentials under `Device/PPP` are never read (§8.8, §9.10).


## 4. System context

```text
                         +---------------------------+
                         |     monitoring-stack       |
                         |     10.0.2.3               |
                         |                            |
                         |  gigahub-exporter          |
                         |  snapshot cache + /metrics |
                         |  + Prometheus scrape       |
                         |  + Grafana dashboards      |
                         +-------------+--------------+
                                       |
                          HTTP POST /cgi/json-req
                          (authenticated session)
                          (5-10s per request)
                                       |
                         +-------------v--------------+
                         |     Bell GigaHub            |
                         |     192.168.2.1             |
                         |                            |
                         |  Sagemcom F@st 5690        |
                         |  GPON ONT / Residential GW |
                         |                            |
                         |  Optical (veip0)           |
                         |  Ethernet handoff (eth4)   |
                         |  Hosts (192.168.2.0/24)    |
                         +-------------+--------------+
                                       |
                                   GPON fibre
                                       |
                         +-------------v--------------+
                         |     Bell OLT               |
                         |     (Nokia/Alcatel ALCL)   |
                         +----------------------------+
```

The GigaHub connects to VyOS via a 10Gbps Ethernet handoff on `eth4`. VyOS handles PPPoE, routing, firewalling, NAT, and VLAN switching for the entire homelab. The GigaHub's `Device/Hosts` table only sees devices on the 192.168.2.0/24 rack segment — VLAN clients behind VyOS are invisible.

## 5. Users and use cases

### 5.1 Network operator

- See whether the GPON optical link is healthy: signal levels, transceiver temperature, voltage, bias current.
- Alert on optical signal degradation, GPON deregistration, or Ethernet handoff link loss.
- View OLT identity and ONU registration details for ISP troubleshooting.
- See uptime and device resource state.
- Correlate GigaHub optical health with VyOS WAN/PPPoE state for end-to-end path visibility.

### 5.2 Security operator

- Observe which devices are present on the GigaHub rack segment.
- Correlate MAC addresses and hostnames with DHCP lease data from `vyos-exporter`.
- Note: the GigaHub's host table is limited to 192.168.2.0/24; VLAN client identity is not available here.

### 5.3 Aether platform maintainer

- Deploy one small service on `monitoring-stack` with declarative configuration.
- Scrape conventional Prometheus metrics.
- Manage credentials through Aether SOPS and systemd credential delivery.
- Upgrade through a pinned, reproducible artifact.
- Keep the service quiet when healthy, loud when failing.

## 6. Goals

1. Export high-value GigaHub operational state using Prometheus conventions.
2. Cover the physical optical layer, GPON registration, and Ethernet handoff — the signals that only the GigaHub can authoritatively provide.
3. Enable alerting on optical degradation before it causes WAN outages.
4. Provide a collector framework that can grow to additional GigaHub subsystems as they are verified.
5. Make collection failures, authentication drift, and device unreachability visible and diagnosable.
6. Ship as a reproducible service suitable for long-running systemd deployment on `monitoring-stack`.

## 7. Scope

### 7.1 Initial product scope

- Exporter runtime, configuration, health endpoints, and self-observability.
- Sagemcom authenticated session management with SHA-512 nonce handshake.
- Snapshot-cache architecture for slow device responses.
- Device information collector (model, firmware, uptime, reboot count, memory).
- Optical interface collector (signal levels, transceiver diagnostics, byte/packet counters, error counters).
- GPON registration collector (G988 state, ONU mode, OLT identity, registration details).
- Ethernet interface collector (link status, speed, duplex, counters for the live handoff port).
- Host presence collector (DHCP/presence entries on the 192.168.2.0/24 segment).
- Prometheus output with snapshot-cache serving.
- Per-collector independent health, last-success, and error classification.
- Read-only `check`/preflight command.
- Systemd service with readiness notification and watchdog.

### 7.2 Verified-populated Bell-side cross-check (on by default)

The following are **verified populated** (§8.8) and reflect the GigaHub's *own* Bell-side / rack-segment view. VyOS / `vyos-exporter` remain **authoritative** for the Aether network's PPPoE, routing, NAT, DNS, and DHCP — this is a **cross-check, not a replacement** — but the collector is **on by default** (no hiding: the GigaHub's own WAN view is worth having), reading only non-secret session state:

- `Device/PPP` (session state only — **never the Bell credentials**), `Device/IP`, `Device/DNS`, `Device/NAT`, `Device/DHCPv4`.

### 7.3 Expansion — probe-to-ship and genuinely-deferred

- Optical threshold alerting using device-reported Lower/Upper limits — sentinel/unset on the verified device (§22.2); thresholds are derived independently in Grafana rather than read from the device. This stays off **on the merits**, not as a hedge.
- `Device/WiFi`, `Device/Firewall`, `Device/Routing`, `Device/Services`, `Device/USB`, and deeper `Device/Optical`/`G988` PON detail — structurally present but **unprobed**. These are **probe-to-ship**: probed during the build and added as collectors if the device serves useful data. Their only gate is what the device actually exposes, not evidence discipline.

Evidence discipline (§1a) governs *how* a value is emitted (units/semantics confirmed before they are trusted), not whether a probe-reachable capability ships.

## 8. Verified live findings

All device-capability claims in this document are grounded in the following verified read-only probe of the real GigaHub device on the Aether network (firmware `2.14.2`). Claims beyond these findings are labeled speculative or candidate.

### 8.1 Device/DeviceInfo

- **ModelName:** `5690` (Giga Hub)
- **ModelNumber:** `SagemcomFast5689E_Bell`
- **SoftwareVersion:** `2.14.2`
- **UpTime:** ~53 days
- **RebootCount:** 30
- **CrashHistory.NumberOfCrash:** 0
- **MemoryStatus:** ~1013 MB total, ~449 MB free

### 8.2 Device/Optical

Single optical interface: `veip0` / Alias `OPTICAL0`, Status **UP**.

Raw integer values require unit calibration:

| Field | Raw value | Calibrated value | Calibration |
|---|---|---|---|
| OpticalSignalLevel (RX) | -22518 | -22.52 dBm | ÷ 1000 |
| TransmitOpticalLevel (TX) | 4610 | +4.61 dBm | ÷ 1000 |
| Temperature | 40472 | 40.5 °C | ÷ 1000 |
| Voltage | 3290300 | 3.29 V | ÷ 1,000,000 |
| BIASCurrent | 16926 | 16.9 mA | ÷ 1000 |

- **Alarm:** `NONE`
- **Lower/Upper optical thresholds and transmit-power thresholds:** Present but sentinel/unset. The exporter shall **not** alert on these values. Optical alerting thresholds shall be derived independently by the operator.

**Optical statistics (counters):**

- BytesSent, BytesReceived
- PacketsSent, PacketsReceived
- ErrorsSent = 0, ErrorsReceived = 0
- DiscardChecksumReceived = 0, DiscardSequenceNumberReceived = 0
- UnicastSent/Received, MulticastSent/Received, BroadcastSent/Received
- LastChange

**Optical PON / transceiver detail (verified populated):**

- **PonStats:** 7 GEM ports + 1 T-CONT. Each GEM port: Id, Index, TcontIndex, FlowType (e.g. `OMCI`), Direction (`BIDIRECTION`), BytesSent, BytesReceived, PacketsSent, PacketsReceived, DiscardedPacketsSent, DiscardedPacketsReceived. T-CONT: AllocId, GemPacketsSent, Index.
- **RogueOnu:** `{RogueOnuDetectionEnable: false, RogueOnuStatus: "NO_ROGUE", RogueOnuCount: 0, RogueOnuOccurrences: []}`.
- **CATV:** `{Status: "OFF", RfRxOpticalPower: 0, RfVoltage: 0, Alarm: "NONE"}` — present but inactive on this fibre plan.
- **SupportedSFPs:** transceiver inventory (vendor MACOM; types GPON / XGSPON).
- **LastStatsReset:** present (counter-reset context for the optical Stats).

### 8.3 Device/Optical/G988 (GPON registration)

- **GponState:** `OPERATIONAL`
- **OnuMode:** `RG_VEIP`
- **RegId:** Present (value not logged)
- **EquipmentManagement.OnuG.Version:** `Fast5689EBell`
- **EquipmentManagement.OnuG.VendorId:** Present
- **General.OltG.OltVendorId:** `414c434c` (hex encoding of `ALCL` = Nokia/Alcatel OLT)
- **General.OltG.EquipmentId:** Present
- **General.OltG.Version:** Present

### 8.4 Device/Ethernet

Multiple Ethernet interfaces. **`eth4`** is the live 10Gbps handoff to the VyOS router (Status **UP**, large byte/packet counters, 0 errors). All other interfaces are DORMANT or DOWN.

Per-interface fields: Status, Enable, CurrentBitRate, DuplexMode, Diagnostics.CableStatus, MACAddress, Role, Statistics (BytesSent/Received, PacketsSent/Received, ErrorsSent/Received, DiscardsSent/Received).

### 8.5 Device/Hosts

DHCP/presence entries **only** for the 192.168.2.0/24 gigahub/rack segment. No VLAN (10.0.x) clients — they are NAT'd behind VyOS and invisible to the GigaHub.

Per-host fields: HostName, IPAddress, PhysAddress (MAC), AddressSource (DHCP/STATIC), Active, LeaseTimeRemaining, InterfaceType, Layer3Interface, History.

### 8.6 Auth and transport (verified)

- **Endpoint:** `POST http://192.168.2.1/cgi/json-req`
- **Content-Type:** `application/x-www-form-urlencoded; charset=UTF-8`
- **Body:** `req=` + URL-encoded JSON
- **Auth handshake:**
  1. `logIn` with `session-id: -1`, `id: 0` → returns `serverNonce` + session `id`
  2. `passwordHash = sha512_hex(password)`
  3. `credentialHash = sha512_hex(username + ':' + serverNonce + ':' + passwordHash)`
  4. Per-request: `authKey = sha512_hex(credentialHash + ':' + requestId + ':' + cnonce + ':JSON:/cgi/json-req')`
  5. `requestId` increments per request; `cnonce` is fresh random per request.
- **Subsequent actions:** `method: 'getValue'` with `xpath` parameter.
- **MD5 is rejected.** The API also supports MD5 authentication; SHA-512 is mandatory and MD5 shall not be selectable at runtime. The exact `logIn`/`getValue` JSON envelope (field order, hash hex-casing, nonce/cnonce encoding, `requestId` type and initial value, and the authentication-error response shape) must be captured as a **redacted wire fixture + deterministic test vector** before build — a successful live login does not verify these invariants.

### 8.7 Verified XPaths

Only the following XPaths are verified as populated on the live device:

- `Device/DeviceInfo`
- `Device/Optical`
- `Device/Optical/G988`
- `Device/Ethernet`
- `Device/Hosts`

### 8.8 GigaHub self-view endpoints (verified populated, default-on cross-check)

The following paths are **verified populated** on the current firmware and reflect the GigaHub's *own* Bell-side / rack-segment view. VyOS / `vyos-exporter` stay authoritative for the Aether network's PPPoE, routing, NAT, DNS, and DHCP; these are collected by the **default-on cross-check collector (§9.10)** as a complementary WAN signal, never as a replacement:

- `Device/PPP` — PPP Interfaces[1] (GigaHub's own PPP session). **Contains the Bell PPPoE Username/Password — MUST NEVER be read, stored, or exposed.**
- `Device/IP` — IP Interfaces[6].
- `Device/DNS` — DNS resolver state (object).
- `Device/NAT` — PortMappings[1].
- `Device/DHCPv4` — Server.Pools[3] (GigaHub DHCP for 192.168.2.0/24).

Endpoints still unprobed (WiFi, Firewall, Routing, Services, USB, deeper G988/PON detail) are probe-to-ship expansion (§7.3) — probed during the build, added if populated.

## 9. Functional requirements

### 9.1 Exporter runtime

The service shall:

- Run continuously under systemd on the `monitoring-stack` VM.
- Run as a dedicated unprivileged account.
- Load and validate a configuration file at startup.
- Start collectors on independent schedules with configurable intervals, timeouts, and jitter.
- Serve Prometheus metrics from snapshot cache via HTTP, responding within normal Prometheus scrape timeouts regardless of device responsiveness.
- Shut down gracefully, completing or cancelling in-flight work within a configured deadline.
- Emit structured logs suitable for the Aether logging pipeline.
- Expose build version, commit, and runtime self-metrics.
- Notify systemd of readiness only after configuration validation, device reachability confirmation, successful authentication, listener binding, and enabled collector initialization.
- Send systemd watchdog heartbeats from the responsive outer supervisor loop rather than from individual collectors.

The production CLI shall remain deliberately small:

```text
gigahub-exporter                 # run the service
gigahub-exporter check           # read-only production preflight
gigahub-exporter --version       # build and source compatibility metadata
```

`check` shall validate configuration, credential availability, device reachability (TCP connect), authentication (one `logIn` cycle), and XPath compatibility. It shall not start the HTTP listener, begin collection cycles, mutate device state, or acquire the production process lock.

### 9.2 Session management

The exporter shall maintain exactly one authenticated session to the GigaHub:

- Authenticate once at startup (or after session expiry) using the SHA-512 nonce handshake.
- Reuse the session ID for all subsequent `getValue` calls across all collectors.
- Increment `requestId` monotonically and generate a fresh random `cnonce` per request.
- Detect session expiry (auth failure on a `getValue` call) and re-authenticate transparently with capped exponential backoff.
- Not create parallel sessions or fight the GigaHub web UI for session slots.
- Log session lifecycle events (auth, expiry, re-auth, failure) at structured levels.
- Expose session state as self-observability metrics (authenticated, last auth time, consecutive auth failures, current session age).

### 9.3 Snapshot cache

Given that device responses take 5–10 seconds:

- Each collector shall fetch on its own independent schedule and cache the parsed result.
- `/metrics` shall always serve from cache, never block on a live device round-trip.
- A cached snapshot shall carry a timestamp indicating when it was last successfully fetched.
- If a collector has never completed successfully, its metrics shall be absent rather than fabricated.
- Stale snapshots shall be servable (last-known-good) with explicit freshness metrics so Prometheus and Grafana can visualize staleness.
- Collector fetches shall use a configurable per-collector timeout. A timeout shall update error metrics and preserve the previous cached snapshot.

### 9.4 Collector framework

Every collector shall implement a common lifecycle:

1. Send an authenticated `getValue` request with the appropriate XPath.
2. Parse the JSON response into typed domain records.
3. Validate required fields and apply unit calibration.
4. Publish bounded-cardinality metrics from the cached snapshot.
5. Record duration, success, error class, and last-success time.

Collectors shall be independently enabled and configured. One collector failure shall not prevent other collectors from publishing. Collector execution shall not overlap with itself.

### 9.5 Device information collector

Source XPath: `Device/DeviceInfo`

This collector shall export:

- Device model name, model number, and software/firmware version.
- Device uptime in seconds.
- Reboot count (monotonic counter).
- Crash history count.
- Memory total and free bytes.
- A `gigahub_device_info` info metric carrying model, firmware, and hardware revision as labels (bounded cardinality — one device).

### 9.6 Optical interface collector

Source XPath: `Device/Optical`

This collector shall export for the optical interface (`veip0`):

**Gauges (calibrated from raw integers):**

- Receive optical power in dBm (`OpticalSignalLevel` ÷ 1000).
- Transmit optical power in dBm (`TransmitOpticalLevel` ÷ 1000).
- Transceiver temperature in degrees Celsius (`Temperature` ÷ 1000).
- Supply voltage in volts (`Voltage` ÷ 1,000,000).
- Laser bias current in milliamperes (`BIASCurrent` ÷ 1000).

**Interface state:**

- Operational status (UP/DOWN).
- Interface name and alias.

**Traffic counters (monotonic):**

- Bytes sent and received.
- Packets sent and received.
- Errors sent and received.
- Discards: checksum received, sequence number received.
- Unicast, multicast, and broadcast sent and received.
- Last-change timestamp (uptime-relative seconds since interface state change).

**Alarm state:**

- Current alarm status as a **bounded-enum** value: known states (`NONE` and documented alarm strings) mapped to a fixed set, any unrecognized value collapsed to `other`. A raw device alarm string shall never be used directly as a label.

**What this collector shall NOT do:**

- Alert on device-reported Lower/Upper optical thresholds or transmit-power thresholds. These are sentinel/unset on the verified device. Optical alerting thresholds shall be independently configured in Grafana/Alertmanager by the operator.

**PON flow and transceiver detail (verified populated):**

- Per-GEM-port and per-T-CONT counters (bytes / packets / discards) with bounded `gem_port` / `tcont` labels. Cardinality is capped at a hard maximum (observed 7 GEM + 1 T-CONT; cap at, e.g., 16 GEM ports). If a device ever exceeds the cap, the collector shall emit these as observations rather than unbounded metric series.
- Rogue-ONU status as a numeric gauge (`1` = `NO_ROGUE`, `0` = rogue detected) plus a `rogue_onu_count` gauge; alert when status is not `NO_ROGUE` or count > 0.
- Transceiver inventory (`SupportedSFPs`: vendor, type) as an info metric / observation, not a high-cardinality label.
- CATV fields collected opportunistically; no alert while `Status = OFF`.

### 9.7 GPON registration collector

Source XPath: `Device/Optical/G988`

This collector shall export:

- GPON state as a label value (e.g., `OPERATIONAL`).
- ONU mode (e.g., `RG_VEIP`).
- OLT vendor ID (decoded from hex, e.g., `ALCL` for Nokia/Alcatel).
- OLT equipment ID and version.
- ONU equipment version and vendor ID.

The GPON state shall also be represented as a numeric gauge (`1` for `OPERATIONAL`, `0` for other states) to enable alerting on deregistration.

Identity values (OLT vendor, equipment ID, registration ID) shall appear in observation payloads, not as metric labels, to preserve the metrics-for-aggregates principle. Only the GPON state string and ONU mode are acceptable labels (bounded cardinality).

### 9.8 Ethernet interface collector

Source XPath: `Device/Ethernet`

This collector shall export for each Ethernet interface:

- Operational status (UP/DOWN/DORMANT).
- Administrative enable state.
- Current bit rate (Mbps).
- Duplex mode.
- Cable diagnostics status.
- MAC address (observation payload, not metric label).
- Interface role.

**Per-interface traffic counters (monotonic):**

- Bytes sent and received.
- Packets sent and received.
- Errors sent and received.
- Discards sent and received.

Configuration shall identify which interface is the live handoff to VyOS (verified: `eth4`). Non-handoff interfaces shall still be collected but may use lower-frequency schedules. The exporter shall not label metrics with MAC addresses or free-form role strings; interface name and bounded status values are acceptable labels.

### 9.9 Host presence collector

Source XPath: `Device/Hosts`

This collector shall export:

- Count of active hosts on the GigaHub rack segment (192.168.2.0/24).
- Count of hosts by address source (DHCP vs STATIC).
- Count of hosts by interface type (where bounded).

**Per-host observations (not metric labels):**

- Hostname, IP address, MAC address, address source, active state, lease time remaining, interface type, Layer3 interface.

Host identity fields (IP, MAC, hostname) shall appear in observation payloads, not as Prometheus metric labels. This preserves bounded cardinality and carries forward the metrics-for-aggregates principle.

**Scope limitation:** The GigaHub's host table only contains devices on the 192.168.2.0/24 rack segment. VLAN clients (10.0.x) are NAT'd behind VyOS and are invisible. Observations from this collector therefore have **limited identity value** compared to `vyos-exporter`'s DHCP and neighbor collectors. This is a secondary identity source, not a primary one.

### 9.10 GigaHub self-view / Bell-side WAN cross-check collector (on by default)

**On by default.** This collector reads the GigaHub's *own* view of the Bell-side WAN and rack segment as a **cross-check** against VyOS — never as a replacement for VyOS ownership. Verified-populated sources (§8.8): `Device/PPP`, `Device/IP`, `Device/DNS`, `Device/NAT`, `Device/DHCPv4`. It can be disabled, but the default is on — the GigaHub's WAN view is not hidden behind a flag.

It shall export only **non-secret session / operational state**:

- GigaHub PPP session state: connection status (up/down), uptime, last error, session id — numeric gauge + bounded labels.
- IP interface operational states.
- GigaHub DHCP pool utilization for 192.168.2.0/24 (pool size, leases in use).
- NAT mapping count.

Value: surface Bell-side session flaps or GPON-adjacent issues the GigaHub sees before they manifest as VyOS PPPoE drops — a complementary WAN signal for correlation.

**Hard rule:** this collector MUST NEVER read, store, or expose the Bell PPPoE `Username` / `Password` fields under `Device/PPP`. Only non-secret session state is permitted; those credential fields shall never be deserialized into exported records or observations.

## 10. Metrics vs. observations

### 10.1 Principle

Prometheus metrics are for bounded-cardinality numeric aggregates. Identity data, addresses, hostnames, and structured records belong in observation payloads and downstream storage. This is the same principle as `vyos-exporter` and Argos.

### 10.2 Metrics (Prometheus)

Metrics shall include:

- Optical power levels (dBm), transceiver temperature (°C), voltage (V), bias current (mA) — all gauges.
- Optical traffic counters — monotonic counters.
- GPON state gauge (numeric encoding of registration state).
- Ethernet link status gauges and traffic counters per interface.
- Host count gauges (total, by address source).
- Device info (model, firmware as labels — bounded, one device).
- Self-observability metrics (see Section 12).

### 10.3 Observations

Observations shall include:

- Optical performance snapshots with calibrated values and timestamp.
- GPON registration state and OLT identity.
- Host presence records with identity fields.
- Ethernet handoff state and MAC address.

Observations are a future-delivery concern. The initial release focuses on Prometheus metrics. When observation delivery is added, it shall follow the same append-only NDJSON or OTLP pattern as `vyos-exporter`, adapted for the remote-collection model (observations produced on `monitoring-stack`, not on-device).

### 10.4 Identity limitations

The GigaHub's `Device/Hosts` table only contains entries for the 192.168.2.0/24 rack segment. This is a consequence of the network topology: the GigaHub sits upstream of VyOS, and all VLAN clients (10.0.x) are NAT'd behind VyOS's PPPoE connection. The GigaHub never sees them.

Therefore:

- Host identity observations from this exporter are **secondary** and **limited in scope**.
- `vyos-exporter`'s DHCP and neighbor collectors remain the **primary** identity sources for the Aether estate.
- The GigaHub host table is useful for rack-segment device inventory and correlation, not for comprehensive device identity.

## 11. Security requirements

### 11.1 Read-only by design

- The exporter calls only `logIn` and `getValue` methods. No mutation API calls shall be made.
- The exporter does not modify device configuration, restart services, or trigger operational actions.
- All XPath queries are hardcoded in compiled collectors, not user-supplied.

### 11.2 Credential management

- GigaHub credentials (`gigahub.admin_username`, `gigahub.admin_password`, `gigahub.auth_method`) shall be stored in Aether SOPS (`secrets/secrets.yml`) and delivered to the service via systemd credentials or a password file.
- Credentials shall never appear in configuration files committed to Git, process arguments, logs, metrics, or observation attributes.
- The exporter shall not log the session ID, nonce values, auth keys, or password hashes.
- SHA-512 is the required authentication method. MD5 is documented as a fallback in the Sagemcom API but shall not be the default.

### 11.3 Network exposure

- The exporter HTTP listener shall bind to the `monitoring-stack` loopback or internal address only.
- It shall not be reachable from the GigaHub's LAN segment, VLAN clients, or WAN.
- The exporter makes outbound HTTP requests only to `192.168.2.1` (the GigaHub). No other outbound network access is required.

### 11.4 Session isolation

- The exporter maintains exactly one session. It shall not create parallel sessions.
- It shall detect and recover from session expiry without leaking credentials.
- If the web UI is in use and the session slot is occupied, the exporter shall retry with backoff rather than forcing a session disconnect.

## 12. Health, readiness, and self-observability

### 12.1 HTTP endpoints

| Path | Description |
|---|---|
| `/metrics` | Prometheus/OpenMetrics exposition (served from snapshot cache) |
| `/healthz` | Process liveness; succeeds while the service can run |
| `/readyz` | Readiness; 200 after successful auth + first collector cycle; 503 during startup or shutdown |
| `/` | Small human-readable service page with version and endpoint links |

### 12.2 Self-observability metrics

The baseline self-metric set shall include:

```text
gigahub_exporter_build_info{version,revision}
gigahub_exporter_up                                    # 1 if device is reachable and session is valid
gigahub_exporter_session_authenticated                 # 1 if session is currently valid
gigahub_exporter_session_last_auth_timestamp_seconds
gigahub_exporter_session_consecutive_auth_failures
gigahub_exporter_session_age_seconds

gigahub_exporter_collector_runs_total{collector,result}
gigahub_exporter_collector_duration_seconds{collector}
gigahub_exporter_collector_last_success_timestamp_seconds{collector}
gigahub_exporter_collector_consecutive_failures{collector}
gigahub_exporter_collector_cache_age_seconds{collector}  # time since last successful fetch
gigahub_exporter_collector_timeout_total{collector}

gigahub_exporter_request_duration_seconds               # device HTTP request latency
gigahub_exporter_request_errors_total{error_class}      # bounded: auth, timeout, http, parse, session
```

### 12.3 Error classification

Error classes shall be bounded and enumerated:

- `auth` — authentication failure (nonce expired, invalid credentials, session conflict).
- `timeout` — device response exceeded the configured deadline.
- `http` — non-200 HTTP status or connection failure.
- `parse` — response JSON did not match expected schema.
- `session` — session expired mid-cycle, re-authentication required.
- `config` — configuration or XPath validation error (fatal at startup).

Raw error messages, stack traces, and device response bodies shall not appear in metric labels. They may appear in structured logs at debug level with redaction of credentials.

## 13. `check` — read-only preflight

`gigahub-exporter check` shall validate:

1. Configuration file parses and all required fields are present.
2. Credential source (SOPS file or systemd credential) is readable.
3. Device is reachable (TCP connect to 192.168.2.1:80 within a short timeout).
4. Authentication succeeds (one `logIn` round-trip).
5. Each enabled collector's XPath returns a parseable response with expected fields.
6. Unit calibration produces sane values (e.g., optical power in a plausible dBm range).

`check` shall NOT:

- Start the HTTP listener.
- Begin collection cycles.
- Acquire the production process lock.
- Modify device state.
- Persist any state.

Exit 0 if all checks pass; exit non-zero with structured diagnostic output if any fail.

## 14. Reliability and failure behavior

### 14.1 Metrics continuity

- Self-metrics shall always be exposed while the process is alive.
- On collector failure, `collector_last_success` shall retain its prior timestamp and failure metrics shall update.
- Metrics whose source has not completed successfully during the current process lifetime shall be absent rather than fabricated.
- Cached snapshot values may be served for a bounded staleness window, accompanied by `collector_cache_age_seconds`.

### 14.2 Device unreachability

- If the GigaHub is unreachable, all collectors shall fail independently and update their error metrics.
- Cached snapshots from before the outage shall continue to be served with increasing cache age.
- The `gigahub_exporter_up` metric shall flip to 0.
- Reconnection shall use capped exponential backoff with jitter.
- The exporter itself shall remain healthy (ready) during device outages. The device being down is not the exporter being down.

### 14.3 Session expiry

- Session expiry shall be detected by an authentication error on a `getValue` call.
- The session manager shall re-authenticate transparently.
- If re-authentication fails, the collector shall update auth error metrics and retry on its next scheduled cycle.
- The exporter shall not crash on session expiry.

### 14.4 Parser and schema drift

- If the device firmware changes and the response schema drifts, the affected collector shall report a parse error class.
- Parsers shall return typed, diagnosable errors rather than panic.
- The exporter shall report detected firmware version and parser compatibility.

## 15. Configuration

Configuration shall reference credentials through files or systemd credential delivery rather than embedding secrets.

Example shape (format TBD by implementation):

```text
[server]
listen = "127.0.0.1:9343"
shutdown_timeout = "15s"

[device]
address = "192.168.2.1"
request_timeout = "15s"
max_concurrent_requests = 1

[auth]
method = "sha512"
username_file = "/etc/gigahub-exporter/username"
password_file = "/etc/gigahub-exporter/password"

[collectors.device_info]
enabled = true
interval = "5m"

[collectors.optical]
enabled = true
interval = "30s"

[collectors.gpon]
enabled = true
interval = "30s"

[collectors.ethernet]
enabled = true
interval = "30s"
handoff_interface = "eth4"

[collectors.hosts]
enabled = true
interval = "5m"
```

Startup validation shall reject unknown fields, invalid intervals, unreachable credential files, and incompatible collector configurations with actionable errors.

## 16. Performance and cadence

Initial defaults:

| Collector | Default interval | Rationale |
|---|---|---|
| Optical, GPON, Ethernet | 30 seconds | Fast detection of link/state changes |
| Device information | 5 minutes | Slowly changing data |
| Host presence | 5 minutes | Slowly changing on the rack segment |

Performance constraints:

- At most one concurrent device request at any time (the GigaHub is a slow consumer appliance).
- `/metrics` response shall always complete within a normal Prometheus scrape timeout (served from cache).
- Negligible sustained CPU and memory. Initial target: ≤64 MiB resident memory.
- The exporter shall not materially impact the GigaHub's responsiveness to the web UI or other clients.
- Device request cadence and latency shall be validated during soak testing.

## 17. Non-functional requirements

### 17.1 Reproducible artifact

The project shall produce a single, self-contained compiled binary (or equivalent reproducible artifact) for `x86_64-linux`. The build shall be reproducible and pinned. The binary shall have minimal runtime dependencies.

### 17.2 Low footprint

The exporter runs on `monitoring-stack` alongside Prometheus, Grafana, Loki, Tempo, ClickHouse, and other services. It shall not consume disproportionate resources. Initial target: ≤64 MiB RSS, negligible CPU outside collection bursts.

### 17.3 Graceful shutdown

The service shall complete or cancel in-flight device requests within a configured deadline. Cached snapshots shall be preserved in memory until the process exits. Systemd notification of stopping state shall be sent.

### 17.4 Systemd supervision

The service shall be deployed as a `Type=notify` systemd unit with:

- Readiness notification after full initialization.
- Watchdog heartbeats from the outer supervisor loop.
- Restart policy (on-failure with backoff).
- Dedicated user account.
- Hardening: private tmp, restricted capabilities, read-only filesystem where possible.

### 17.5 Implementation language: Rust

The implementation language is **Rust**, chosen for consistency with the sibling `vyos-exporter` (same network-exporter family, shared structural blueprint: session manager, snapshot cache, `check`, sd-notify, collector framework), a zero-runtime single static binary, tiny footprint, and strict typed-evidence/state modeling. The Sagemcom SHA-512 handshake is ported from the verified probe (reference: the upstream Go client). Rust provides:

- Compiled, self-contained artifacts for `x86_64-linux`.
- HTTP client and server.
- JSON parsing and generation.
- SHA-512 hashing.
- Systemd notification (direct or via library).
- Structured logging.

## 18. Scope boundaries — what this exporter does NOT own

These are explicit non-goals. They belong to other components of the Aether estate.

### 18.1 Owned by VyOS / vyos-exporter

- PPPoE session state, WAN address, and reconnection history.
- Routing table, default route, and route convergence.
- Firewall rules, NAT rules, and conntrack state.
- VLAN identity, DHCP leases on VLAN segments, and per-VLAN host identity.
- DNS forwarding and NTP synchronization.
- Per-uplink throughput measurement.
- Suricata operational health.

### 18.2 Owned by host node-exporter

- Per-interface throughput counters on the VyOS router or monitoring-stack host.
- CPU, memory, disk, and filesystem metrics for any host.
- Network interface statistics at the OS level.

### 18.3 Owned by Aether (deployment concern, not exporter)

- Installation, systemd unit, credential delivery, and upgrade lifecycle.
- Prometheus scrape configuration.
- Grafana dashboards and alert rules.
- ClickHouse schema and retention for observations (when observation delivery is added).
- SOPS credential management.

### 18.4 Complementary data sources

| Signal | Primary source | GigaHub exporter contribution |
|---|---|---|
| WAN connectivity | vyos-exporter (PPPoE, routes) | Optical link health, GPON state |
| Optical physical layer | **This exporter** (sole source) | Signal levels, transceiver diagnostics |
| Ethernet handoff link | **This exporter** (GigaHub side) + vyos-exporter (VyOS side) | Both sides of the handoff |
| Device identity | vyos-exporter (DHCP, ARP) | Secondary: 192.168.2.0/24 rack segment only |
| Throughput measurement | Host node-exporter | Optical byte/packet counters (directional, not throughput) |

## 19. Aether deployment expectations

These are requirements on Aether's deployment infrastructure, not on the exporter codebase:

### 19.1 Placement

The exporter shall run on the `monitoring-stack` VM (`10.0.2.3`). It shall not run on the VyOS router, on a Kubernetes pod, or on any device that would require the GigaHub to be reachable over a VLAN.

### 19.2 Prometheus scrape

Aether shall configure a Prometheus scrape job targeting the exporter's `/metrics` endpoint on `monitoring-stack`. Scrape interval shall be at least as long as the fastest collector interval.

### 19.3 Grafana dashboards

Aether shall provide Grafana dashboards for:

- Optical health: signal levels, transceiver diagnostics, trend over time.
- GPON state: registration state, OLT identity, state-change history.
- Ethernet handoff: link status, counters, error rates.
- Device health: uptime, memory, reboot history.
- Host presence: count, address source breakdown.
- Exporter health: collector success/failure, cache freshness, session state, request latency.

### 19.4 Alert rules

Initial alerts:

- Optical receive power below operator-configured threshold (e.g., < -28 dBm).
- Optical receive power above operator-configured threshold (e.g., > -8 dBm — possible receiver saturation).
- GPON state not `OPERATIONAL`.
- Ethernet handoff link down.
- Exporter down or not ready.
- Collector stale (no successful fetch within N × interval).
- Session authentication failures sustained.
- Device unreachable for extended period.
- Transceiver temperature above operator-configured threshold.
- Rogue ONU detected (`RogueOnuStatus` != `NO_ROGUE` or `RogueOnuCount` > 0).

### 19.5 Observations (OPTIONAL, future)

When observation delivery is implemented, Aether may route observations into ClickHouse for historical analysis. This is not required for the initial release.

### 19.6 Credentials

Aether shall manage GigaHub credentials in SOPS and deliver them via systemd credential files or password files. Credentials shall be rotated without exporter code changes.

## 20. Dashboards and alerts

### 20.1 Exporter health dashboard

- Collector success rate, duration, last-success time, and consecutive failures.
- Snapshot cache age per collector.
- Session state (authenticated, age, re-auth count).
- Device request latency and error classification.
- Exporter CPU, memory, restart count, and build information.

### 20.2 Optical and GPON dashboard

- Receive optical power (dBm) over time.
- Transmit optical power (dBm) over time.
- Transceiver temperature, voltage, and bias current over time.
- Optical alarm state.
- GPON registration state and state-change timeline.
- OLT identity (vendor, equipment ID, version).
- Optical byte/packet/error counters.

### 20.3 Ethernet and device dashboard

- Handoff link status and speed.
- Handoff traffic counters (bytes, packets, errors, discards).
- Non-handoff interface states.
- Device uptime, reboot count, memory utilization.
- Host count on rack segment.

### 20.4 Initial alerts

See Section 19.4 for the initial alert set.

## 21. Milestones

### M0 — Foundation

- Service skeleton with configuration, HTTP server, logging, and shutdown.
- Sagemcom session manager with SHA-512 nonce handshake.
- Snapshot-cache architecture.
- Device information collector.
- `/metrics`, `/healthz`, `/readyz` endpoints.
- Read-only `check` preflight command.
- Systemd service with readiness and watchdog.
- Reproducible build.

### M1 — Optical and GPON collectors

- Optical interface collector with unit calibration.
- GPON registration collector.
- Initial Grafana dashboards for optical health and GPON state.
- Deployment on `monitoring-stack` with Prometheus scrape.

### M2 — Ethernet and hosts

- Ethernet interface collector.
- Host presence collector.
- Ethernet and device dashboards.
- Initial alert rules.

### M3 — Hardening and release

- Multi-day soak test on `monitoring-stack`.
- Schema drift detection and parser compatibility verification.
- Performance and device-impact validation.
- Security review: credential handling, log redaction, listener restriction.
- Versioned metric contract documentation.
- First stable release pinned by Aether.

## 22. Open questions

1. **Endpoint probe completed (2026-07-12):** `Device/PPP`, `Device/IP`, `Device/DNS`, `Device/NAT`, `Device/DHCPv4` are **verified populated** (§8.8) and read by the **default-on cross-check collector (§9.10)**; `Device/Optical` PON detail (`PonStats`, `RogueOnu`, `CATV`, `SupportedSFPs`) is verified and folded into §8.2 / §9.6. Endpoints still unprobed (WiFi, Firewall, Routing, Services, USB, deeper G988) are **probe-to-ship** expansion (§7.3).

2. **Optical thresholds:** The device-reported Lower/Upper optical thresholds and transmit-power thresholds are sentinel/unset on the verified device. Should the exporter attempt to read them for informational purposes, or ignore them entirely? Current recommendation: ignore; derive thresholds independently in Grafana.

3. **Session slot pressure:** How many concurrent sessions does the GigaHub firmware support? The exporter assumes limited slots and maintains exactly one. Verification needed.

4. **Firmware upgrade behavior:** Does a GigaHub firmware upgrade invalidate the session, change XPath structure, or alter unit calibration? The exporter shall detect and report schema drift, but the upgrade contract needs verification.

5. **MD5 fallback:** The Sagemcom API supports MD5 authentication. SHA-512 is the required default. Under what circumstances, if any, should MD5 be permitted? Current recommendation: document, do not enable.

6. **Observation delivery model:** The initial release focuses on Prometheus metrics. When observations are added, should they use the same sealed-NDJSON + OTel filelog model as `vyos-exporter`, or is OTLP push from `monitoring-stack` to the central Collector sufficient?

7. **Rate limiting:** Does the GigaHub rate-limit API requests? If so, what are the limits? The exporter's 30-second default interval and single-session design should be conservative, but verification is needed.

8. **Device restart behavior:** The verified device has 30 reboot counts. Does the API become available immediately after reboot, or is there a startup delay? The exporter shall handle unreachability gracefully, but the expected recovery window is useful for alert tuning.

## 23. Product decisions

| Topic | Decision |
|---|---|
| Project shape | Standalone `gigahub-exporter` repository |
| Language | **Rust** (see §17.5; twins with `vyos-exporter`) |
| Runtime location | `monitoring-stack` VM (`10.0.2.3`) — remote from the device |
| Device interaction | Read-only HTTP POST to `/cgi/json-req`; `logIn` + `getValue` only |
| Authentication | SHA-512 nonce handshake; one reused session |
| Collection model | Remote HTTP with per-collector snapshot cache |
| Network exposure | Metrics/health on loopback or monitoring-stack internal address |
| Operational output | Prometheus/OpenMetrics `/metrics` served from cache |
| Credential delivery | Aether SOPS → systemd credential/password file |
| Scope boundary | Optical + GPON + Ethernet handoff + device health + rack-segment hosts + default-on Bell-side WAN cross-check (GigaHub's own non-secret view) |
| Non-goals | Owning PPPoE, routing, firewall, NAT, VLAN identity, per-uplink throughput (all VyOS-authoritative) — the default-on cross-check reads only the GigaHub's *own* non-secret view (§9.10), never Bell credentials |
| Complementary | vyos-exporter owns WAN/routing/identity; host node-exporter owns throughput |
| Infrastructure ownership | Deployment, systemd, Prometheus scrape, Grafana, alerts, SOPS live in Aether |

## 24. Definition of done

The project is done for its first stable release when it operates as an ordinary, trusted part of Aether: it is reproducibly deployed on `monitoring-stack`, quiet when healthy, loud when stale or failing, accurately represents GigaHub optical and device operational state, and gives the operator a complete view of the upstream fibre path from OLT through optical transceiver through Ethernet handoff to VyOS.
