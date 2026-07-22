# Changelog

## Unreleased

Initial implementation: a read-only Prometheus exporter for the Bell GigaHub
(Sagemcom F@st 5690) GPON gateway, scraped remotely over HTTP.

### Added (post-v0.1.0)

- HTTPS transport (REQ §3.8): `[device] scheme = "https"` with
  `tls_accept_invalid_certs` for the GigaHub's self-signed certificate
  (`CN=self-signedkey` — hostname verification cannot succeed, so the knob
  trades authentication for confidentiality; the network ACL remains the
  authentication layer). reqwest gains the pure-Rust `rustls-tls` backend;
  the release binary stays musl-static. Default-port selection (80/443),
  the TCP reachability gates, and the `check` https-probe message follow
  the configured scheme. Defaults preserve v0.1.0 behavior exactly.
- Structured host observations: `Device/Hosts` snapshots are sealed as
  replay-safe schema-v1 NDJSON with MAC, IP, hostname, active state, lease data,
  and normalized interface type. Delivery uses owner-only staging files,
  fsync plus atomic rename, startup quarantine, emergency disk bounds, control
  records, and observation self-metrics.
- `gigahub_hosts_active_by_interface_type` exposes active Ethernet, Wi-Fi, and
  other host counts without identity labels.

### Added

- Sagemcom SHA-512 session manager: `logIn` hash chain, monotonic request ids,
  fresh cnonces, transparent re-authentication on session expiry, and bounded
  backoff on auth failure.
- Snapshot-cache architecture: lock-free `CachedSnapshot<T>` served to scrapes,
  with last-known-good semantics during device outages.
- Six collectors, each on an independent schedule: `device_info`, `optical`,
  `gpon`, `ethernet`, `hosts`, and `selfview` (Bell-side WAN cross-check, on by
  default). Domain series are absent until a collector's first successful cycle.
- Prometheus HTTP surface: `/metrics` (OpenMetrics), `/healthz`, `/readyz`, and
  `/` (build version). Custom collector for absence semantics.
- Self-observability metrics: build info, up, session state/age, per-collector
  run/duration/last-success/failure/timeout/cache-age, and device request
  duration/errors.
- `check` preflight: read-only config/credentials/reachability/https/auth/xpath/
  calibration checks; contacts the device only via `logIn` + `getValue`.
- Runtime supervisor: device gate with visible retry, process lock, jittered
  collector scheduler, systemd watchdog/notify, and bounded graceful shutdown.
- Injected `Clock` throughout for deterministic time and age metrics.
- Docs (`docs/metrics.md`), annotated example config, Nix flake (package +
  devShell), `deny.toml`, GitLab CI, and an RSS/scrape-latency smoke script.

### Fixed

Wire contract corrected against a live Bell GigaHub (firmware 2.14.2); all
fixtures and DTOs are now verified rather than hand-authored:

- Accept the device's action/callback-level success code `16777238`
  (`XMO_NO_ERR`) in addition to the reply-level `16777216`; every `getValue`
  was previously misclassified as a device error.
- Unwrap the xpath's trailing segment from `parameters.value` (the device wraps
  the subtree under its leaf key, e.g. `Device/Optical/G988` → `{"G988": …}`).
- Decode large byte/packet counters encoded as JSON strings (optical/ethernet
  `Stats`, GEM ports) via a shared `u64_flex` deserializer.
- Optical: `Stats` cast counters are `{Unicast,Multicast,Broadcast}PacketsSent/
  Received`; last-change is the interface-level `LastChange`; SFP identity is
  `VendorName`/`Type`; `GemPorts[].TcontIndex` may be `-1`.
- Ethernet: statistics live under `Stats` (not `Statistics`) with
  `DiscardPacketsSent/Received`; the interface label and `handoff_interface`
  match now key on `IfcName` (e.g. `eth4`), falling back to `Alias` then `Name`.
- Hosts: the `Device/Hosts` subtree is an object; the host table is its `Hosts`
  array.
- Selfview: PPP uptime is the interface `LastChange` and session id is
  `PPPoE.SessionID`; IP interface status is the interface-level `Status`; DNS
  servers are under `Client.Servers`; DHCP pool size is derived from the
  `MinAddress`..`MaxAddress` range and leases from active `Clients`.

### Security

- PPP credentials reported by the device are never captured or exported.
- Device-reported optical thresholds and OLT identity labels are intentionally
  not exported; credentials are read from files and never logged.
