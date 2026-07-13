# Changelog

## Unreleased

Initial implementation: a read-only Prometheus exporter for the Bell GigaHub
(Sagemcom F@st 5690) GPON gateway, scraped remotely over HTTP.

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

### Security

- PPP credentials reported by the device are never captured or exported.
- Device-reported optical thresholds and OLT identity labels are intentionally
  not exported; credentials are read from files and never logged.
