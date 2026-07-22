# gigahub-exporter

A read-only telemetry exporter for the Bell GigaHub (Sagemcom F@st 5690) GPON
gateway.

Unlike `vyos-exporter`, which runs on the router scraping local sources,
`gigahub-exporter` runs on the Aether `monitoring-stack` VM and scrapes the
GigaHub **remotely** over HTTP, authenticating with the device's SHA-512
challenge/response session protocol. It turns GigaHub optical health, GPON
registration, Ethernet handoff status, device health, and host presence into
Prometheus metrics served at `/metrics`. When `[observations]` is enabled, the
host collector also seals replay-safe NDJSON snapshots containing each host's
MAC, IP, hostname, active state, lease data, and interface type.

Identity values remain out of Prometheus labels. Sealed observations are
designed for an external filelog/OTel consumer and do not affect metric
freshness when delivery is disabled or unavailable.

## Build

```bash
# From source (the Nix shell provides rustc, cargo, clippy, rustfmt, cargo-deny)
nix develop
cargo build --release

# Or via Nix (reproducible, pinned)
nix build .#packages.x86_64-linux.default
```

The `nix-package` CI job builds this reproducible package and retains the binary
as a 30-day artifact. Aether pins the package version for deployment.

## Run

```bash
gigahub-exporter --config /etc/gigahub-exporter/config.toml
```

The exporter loads and validates config, creates and probes the observation
directory when enabled, binds the configured HTTP listener, acquires a process
lock under `state_directory`, runs a device gate (one `logIn` + `getValue`,
retried with visible STATUS updates while the device is unreachable), then
spawns all enabled collectors and the single-writer observation actor.
`/readyz` flips to 200 once the gate succeeds; `/healthz` is always 200. Logs
are pretty on a TTY and JSON otherwise (journald).

## Check (preflight)

```bash
gigahub-exporter check --config /etc/gigahub-exporter/config.toml
```

Runs read-only checks in order: `config`, `credentials`, `device-reachable`
(TCP), `https-probe` (info only), `authentication` (one `logIn`),
`xpath-<collector>` (one `getValue` + parse per enabled collector, results
discarded), and `calibration` (optical sanity gate). It contacts the device
only via `logIn` + `getValue`; it never mutates device state, starts the
listener, begins collection cycles, acquires the lock, or persists state.
Prints one `ok:`/`FAIL:`/`info:` line per check; exit 0 iff no `FAIL`.

## Endpoints

| Path | Description |
|------|-------------|
| `/metrics` | OpenMetrics text (all `gigahub_*` families) |
| `/healthz` | Liveness (always 200) |
| `/readyz` | Readiness (200 after the device gate, 503 during shutdown) |
| `/` | Name + build version + git revision |

## Configuration

See [`examples/gigahub-exporter.toml`](examples/gigahub-exporter.toml) for a
complete annotated config. Credentials are read from files (deliver via
SOPS/OpenBao on Aether) and are never logged or exported.

## Documentation

- [Metric contract](docs/metrics.md) — every `gigahub_*` name, type, labels,
  source XPath, calibration divisor, and absence semantics.
- Sealed host observations use the shared schema-v1 contract documented by the
  annotated example configuration and `network.observations` consumer.

## Collectors

| Collector | Source XPath | Metrics |
|-----------|--------------|---------|
| device_info | `Device/DeviceInfo` | identity info, uptime, reboots, crashes, memory |
| optical | `Device/Optical` | rx/tx power, temperature, voltage, bias, alarm, stats, GEM/T-CONT |
| gpon | `Device/Optical/G988` | registration state, ONU mode |
| ethernet | `Device/Ethernet` | per-interface status, speed, duplex, cable, handoff, stats |
| hosts | `Device/Hosts` | host counts by source/interface, active counts by interface, sealed identity observations |
| selfview | `Device/{PPP,IP,DNS,NAT,DHCPv4}` | PPP session, IP interfaces, DNS, NAT, DHCP pools |

Optical calibration divides device milli-units by 1000. Device-reported optical
thresholds and OLT identity labels are intentionally NOT exported (see
[docs/metrics.md](docs/metrics.md)). PPP credentials reported by the device are
never captured or exported.

## Fixtures

Collector parsing is developed against hand-authored fixtures under
`tests/fixtures/`, matching documented Sagemcom F@st 5690 response shapes.
Building with `--features fixtures` and setting
`GIGAHUB_EXPORTER_FIXTURES_DIR` swaps in a fixture-backed device client for dev
smoke testing (never enabled in release artifacts). Replace fixtures with
sanitized captures from a real device before relying on the values.

## Live-device validation

On-device validation was performed against a live Bell GigaHub (Sagemcom F@st
5690, firmware 2.14.2): the auth hash chain, every collector's parse, and the
optical calibration gate all pass (`gigahub-exporter check` exits 0), and a live
`/metrics` scrape renders every family with real values. Fixtures and DTOs were
corrected to the verified wire shape (see `CHANGELOG.md`). `UpTime` (seconds)
and `MemoryStatus` (KB) are confirmed; `LastStatsReset` units remain unverified.
Remaining Aether-side tasks: probe-to-ship expansion endpoints and soak; see
`REQUIREMENTS.md` §Verification. HTTPS transport (REQ §3.8) is supported via
`[device] scheme = "https"` + `tls_accept_invalid_certs` (the device cert is
self-signed, so verification cannot succeed; the knob buys confidentiality).

## License

MIT OR Apache-2.0
