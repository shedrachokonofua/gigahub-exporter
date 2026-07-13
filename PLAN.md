# gigahub-exporter — Full Implementation Plan

## Context

Implement the complete `gigahub-exporter` Rust service specified in `REQUIREMENTS.md` (repo root; the repo is otherwise empty). Scope is everything the repo owns per REQ §7.1/§7.2/§18.3: the exporter runtime, the Sagemcom SHA-512 session manager, the snapshot-cache architecture, all six collectors (device_info, optical, gpon, ethernet, hosts, selfview), the Prometheus HTTP surface, the read-only `check` CLI, docs, example config, Nix flake, and CI. Aether-side work (systemd unit installation, SOPS/OpenBao credential delivery, Prometheus scrape config, Grafana dashboards, alert rules, network ACLs) is out of scope; the repo ships reference documents only.

**Observation delivery is NOT in v1** (REQ §10.3: "The initial release focuses on Prometheus metrics"). No NDJSON writer, no delivery files, no state store, no ClickHouse/OTel contract. Domain parsers still capture identity fields (MACs, hostnames, OLT identity) into typed snapshot structs so a future observation layer plugs in without re-parsing, but nothing is written to disk and identity never becomes a metric label.

The sibling repo `../vyos-exporter` is the structural blueprint (REQ §17.5). If it is checked out next to this repo, mirror its patterns directly for: `runtime.rs` (startup gates, supervisor, watchdog, scheduler), `outputs/http.rs` (axum router), `outputs/prometheus.rs` (`SelfMetrics`, `CachedSnapshot`, `render`), `clock.rs`, `cli.rs`, and test harness layout. If it is not available, this plan is self-contained — every contract is restated below.

There is no requirement for live device access during implementation. All parsing is developed against hand-authored fixtures matching the shapes documented in REQ §8; fixtures are marked for replacement with redacted real captures. Everything must build and test on any host — no code may require Linux, systemd, or the device at test time. Items marked `unverified — confirm on device` are wire-shape guesses isolated in `src/device/protocol.rs` and per-collector serde structs; implement them exactly as written and never redesign around them.

## How to use this plan

- **First action on execution start (before Phase 0):** write this plan file (canonical source: `local://gigahub-exporter-plan.md`) verbatim into the repo root as `PLAN.md`. If the repo is not yet a git repository, `git init -b main`. Then `git add PLAN.md REQUIREMENTS.md && git commit -m "docs: add requirements and implementation plan"`. Thereafter commit at the end of every completed phase with a `<phase>: <summary>` message. Push only if a remote is configured; do not create one.
- Execute phases in order. After every phase: `cargo build && cargo test && cargo clippy --all-targets -- -D warnings && cargo fmt --check` must pass.
- Exact names given here (metrics, labels, config keys, error classes, file names, CLI forms) are the contract — do not rename them.
- Do not add features, endpoints, CLI flags, or config keys beyond those listed.
- Skip project-wide formatters/linters mid-phase; run the gate commands once per phase end.

## Performance & idiom standards — binding rules

**Toolchain & build**
- Latest stable Rust, edition **2024**. Modern features where they simplify: let-else, let-chains, inline format args, `impl Trait`, native `async fn` in non-dyn traits.
- Release profile in `Cargo.toml`, verbatim:
  ```toml
  [profile.release]
  opt-level = 3
  lto = "fat"
  codegen-units = 1
  strip = "symbols"
  panic = "unwind"   # deliberate: a panicking tokio task is caught at the JoinHandle;
                     # panic=abort would let one collector bug kill the whole exporter,
                     # violating REQ §3.4 collector independence. Do not change to abort.
  ```
- Default system allocator. No jemalloc/mimalloc.

**Runtime sizing**
- Tokio runtime built explicitly in `main.rs` — never `#[tokio::main]` defaults:
  ```rust
  tokio::runtime::Builder::new_multi_thread()
      .worker_threads(2)          // 6 mostly-sleeping collectors + HTTP; 2 workers is ample
      .max_blocking_threads(2)
      .thread_name("gigahub-exporter")
      .enable_all()
      .build()
  ```
- Measured targets, verified in Verification against the release artifact: stripped release binary ≤ 15 MiB; idle RSS ≤ 30 MiB on Linux (REQ §16 allows 64 MiB — our target is tighter); `/metrics` render < 10 ms. If a measurement misses, profile and fix the top contributor; never relabel the target.

**Allocation & data discipline**
- Never clone to satisfy the borrow checker; restructure or use `Arc`. Repeated shared strings (interface names in labels) are `Arc<str>` or `&'static str` where the set is fixed.
- Metric/label constants and error-class strings are `&'static str` end to end.
- Parse `serde_json::from_slice`/`from_value` directly — never convert payload bytes to `String` first. One representation per datum: deserialize into owned domain structs once.
- Pre-size collections when the count is known; iterator chains over intermediate `Vec`s.
- The `/metrics` handler renders into a `String` pre-sized from the previous render's length (`AtomicUsize` hint).
- Domain snapshot caches use `arc_swap::ArcSwapOption<T>` — scrapes are lock-free reads; collectors `store` a new `Arc` per cycle. No `RwLock` on the scrape path.
- No `regex` crate — every pattern here is a prefix/suffix/equality match.
- No `Box<dyn Error>` in library code; concrete `thiserror` enums.

**Dependency discipline**
- The dependency table below is closed: adding any crate requires removing the need first. Hand-rolled CLI parse — no `clap`; no `anyhow`; no `openssl`.
- `async-trait` only for the two dyn traits (`DeviceClient`, `Collector`); one boxed future per collector cycle is noise.
- `reqwest` (default-features = false) is the deliberate "boring" HTTP-client pick: connection reuse, timeouts, and form bodies without hand-rolling hyper plumbing. No TLS features — the device speaks plain HTTP (REQ §8.6); the HTTPS question is a deployment-time probe (see Assumptions).

**Idiom**
- Public items documented with `///` including invariants; modules with `//!` one-liners.
- Exhaustive `match` on internal enums (no `_` arm hiding new variants).
- No `unsafe` (`#![forbid(unsafe_code)]` in `lib.rs`).
- Never `panic!`/`unwrap()`/`expect()` on data derived from device responses, config, or the filesystem (clippy `unwrap_used`, `expect_used` denied in lib code; allowed in tests).

## Global conventions

- Workspace is a single binary crate named `gigahub-exporter` (lib `gigahub_exporter` + thin `src/main.rs`, so integration tests drive the runtime in-process).
- All timestamps UTC. All business logic takes time from an injected clock (REQ §3.6):
  ```rust
  pub trait Clock: Send + Sync + 'static {
      fn now(&self) -> chrono::DateTime<chrono::Utc>;
      fn monotonic(&self) -> std::time::Instant;
  }
  pub struct SystemClock;                                   // production
  pub struct FakeClock(/* Arc<Mutex<(DateTime<Utc>, Instant)>> with advance(Duration) */); // tests
  ```
- Bounded error-class vocabulary (REQ §12.3), used for the `result`/`error_class` labels — exactly these strings and no others:
  `ok`, `auth`, `timeout`, `http`, `parse`, `session`, `config`.
- Log via `tracing`; JSON output when stdout is not a TTY, pretty otherwise. **Redaction rules (REQ §11.2, hard):** never log — at any level — the password, password hash, credential hash, auth-key, session id, serverNonce, cnonce, or full request bodies (they embed the auth-key). Device *response* bodies may appear at `trace` only, truncated to 512 bytes — EXCEPT the `Device/PPP` response, which is never logged at any level (it contains Bell credentials, REQ §9.10).
- No metric label ever carries: IP address, MAC address, hostname, OLT/ONU identifier, registration ID, free-form device strings, or raw error text (REQ §3.2, §9.6–§9.10). Unrecognized enum values collapse to `other`.
- Counters are exported as the device-reported cumulative values (monotonic-as-reported); no client-side reset math. `gigahub_optical_last_stats_reset` provides reset context.
- Domain metrics are absent-until-first-success (REQ §9.3) and then served from last-known-good indefinitely for the process lifetime with `gigahub_exporter_collector_cache_age_seconds` exposing staleness (REQ §14.2 — snapshots continue to be served through device outages; the staleness *alert* is Grafana's job per §19.4). No age cutoff drops domain series.

## Dependencies (Cargo.toml) — closed set

Use latest compatible versions; these crates and no alternatives:

| Purpose | Crate |
|---|---|
| async runtime | `tokio` (features: `rt-multi-thread`, `macros`, `net`, `time`, `signal`, `sync`, `io-util`, `fs` — NOT `full`) |
| HTTP server | `axum` (default-features = false, features: `http1`, `tokio`) |
| HTTP client (device) | `reqwest` (default-features = false — plain HTTP/1.1, no TLS, no json feature; bodies built by hand) |
| serde | `serde` (features `derive`, `rc`), `serde_json`, `toml` |
| metrics | `prometheus-client` |
| lock-free snapshot cache | `arc-swap` |
| logging | `tracing`, `tracing-subscriber` (features `json`, `env-filter`) |
| errors | `thiserror` |
| time | `chrono` (default-features = false, features `clock`, `serde`, `std`) |
| hashing / hex | `sha2`, `hex` |
| systemd notify | `sd-notify` |
| file locking | `rustix` (features `fs`) |
| jitter / cnonce | `fastrand` |
| dyn async traits | `async-trait` |
| humantime durations in TOML | `humantime-serde` |
| percent-encoding of `req=` body | `percent-encoding` |
| test only (dev-deps) | `tempfile`, `reqwest` (same trim, for scraping our own listener in e2e) |

No `openssl`, no `regex`, no `clap`, no `anyhow`, no `ulid` (no observations in v1), no wiremock (the e2e stub device is an in-process axum server — axum is already a dependency).

**Version pinning:** in Phase 0 add each dependency with plain `cargo add <crate>` (latest stable), then commit `Cargo.lock` — the lockfile is the version contract; never run `cargo update` casually. Commit `rust-toolchain.toml` pinning the concrete stable version reported by `rustc --version`. If a named crate API shape differs slightly from this plan, adapt at the call site only — the design decision stands.

## Module layout (create exactly this tree)

```text
src/
  main.rs            # arg parse (run | check | --version), explicit runtime builder, dispatch
  lib.rs             # #![forbid(unsafe_code)] + pub mod declarations
  cli.rs             # hand-rolled arg parsing (3 forms only)
  config.rs          # typed Config + validation
  error.rs           # ErrorClass enum + per-layer errors
  clock.rs           # Clock trait, SystemClock, FakeClock
  runtime.rs         # startup gates, process lock, scheduler, watchdog, shutdown
  check.rs           # `check` subcommand
  device/
    mod.rs           # DeviceClient trait + DeviceError
    protocol.rs      # ALL Sagemcom wire shape: envelope literals, auth-key chain, reply parsing
    session.rs       # SessionManager: single session, re-auth w/ backoff, requestId/cnonce
    http.rs          # HttpDeviceClient: reqwest POST /cgi/json-req + session manager + semaphore
    fixtures.rs      # FixtureClient (cfg(any(test, feature = "fixtures"))), keyed by xpath
  collectors/
    mod.rs           # Collector trait, CollectorCtx, fetch helper, enum-mapping helpers
    device_info.rs
    optical.rs
    gpon.rs
    ethernet.rs
    hosts.rs
    selfview.rs      # Bell-side WAN cross-check (REQ §9.10), on by default
  outputs/
    mod.rs
    http.rs          # axum router: /metrics /healthz /readyz /
    prometheus.rs    # registry, SelfMetrics, CachedSnapshot, render()
tests/
  fixtures/          # per-xpath fixture files (see Phase 2)
  common/mod.rs      # shared e2e harness (runtime bring-up with FixtureClient / stub device)
  e2e_metrics.rs     # flat files: each is its own cargo integration-test target
  e2e_isolation.rs
  e2e_session.rs
  e2e_staleness.rs
  e2e_shutdown.rs
docs/
  metrics.md         # public metric contract
examples/
  gigahub-exporter.toml
```

---

## Phase 0 — Scaffold

1. `cargo init --name gigahub-exporter`; set `edition = "2024"`, `rust-version` to current stable, `license = "MIT OR Apache-2.0"`, `description = "Prometheus exporter for the Bell GigaHub (Sagemcom F@st 5690) GPON gateway"`.
2. `[lib] name = "gigahub_exporter", path = "src/lib.rs"`; `[[bin]] name = "gigahub-exporter", path = "src/main.rs"`. Add all dependencies from the closed table via `cargo add` with the exact feature trims; commit `Cargo.lock` and `rust-toolchain.toml`. Add the `[profile.release]` block verbatim. Add feature `fixtures = []` (enables `device::fixtures` outside tests; used by e2e and dev smoke).
3. `build.rs`: emit `GIGAHUB_EXPORTER_GIT_REV` from `git rev-parse --short=12 HEAD` (fallback `"unknown"`) and `GIGAHUB_EXPORTER_BUILD_VERSION` = `CARGO_PKG_VERSION`. `--version` output, exactly one line:
   ```text
   gigahub-exporter <version> (<git-rev>)
   ```
4. `rustfmt.toml`: empty (defaults). Workspace lints in `Cargo.toml`:
   ```toml
   [lints.clippy]
   unwrap_used = "deny"
   expect_used = "deny"
   dbg_macro = "deny"
   uninlined_format_args = "warn"
   redundant_clone = "warn"
   ```
   with `#[allow]` at test-module level. `lib.rs` starts with `#![forbid(unsafe_code)]`.
5. Create the empty module tree per the layout, each file with a `//!` one-liner, so the crate compiles.
6. `CHANGELOG.md` with `## Unreleased`; `README.md` stub (one paragraph + pointer to REQUIREMENTS.md and docs/metrics.md). `LICENSE-MIT`, `LICENSE-APACHE` standard texts. `.gitignore`: `/target`.

## Phase 1 — CLI, config, errors, clock

### cli.rs
Hand-rolled parsing of `std::env::args()`. Accepted forms only (REQ §9.1):
- `gigahub-exporter [--config <path>]` → Run
- `gigahub-exporter check [--config <path>]` → Check
- `gigahub-exporter --version` → Version
Default config path: `/etc/gigahub-exporter/config.toml`. Anything else → usage to stderr, exit 2.

### error.rs
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorClass { Ok, Auth, Timeout, Http, Parse, Session, Config }
impl ErrorClass { pub fn as_str(self) -> &'static str { /* "ok","auth","timeout","http","parse","session","config" */ } }
```
Every layer error type exposes `fn class(&self) -> ErrorClass`.

### clock.rs
The `Clock` trait, `SystemClock`, `FakeClock` from Global conventions. `FakeClock::advance(Duration)` moves both `now` and `monotonic` views.

### config.rs
Typed structs with `#[serde(deny_unknown_fields)]` on every table. Durations via `humantime_serde`. Full schema (defaults in parentheses — this completes REQ §15's example; the example config in `examples/` must parse):

```toml
[server]
listen = "127.0.0.1:9343"                 # SocketAddr (default "127.0.0.1:9343")
shutdown_timeout = "15s"                  # (15s)
state_directory = "/var/lib/gigahub-exporter"  # REQUIRED; holds only the process lock file

[device]
address = "192.168.2.1"                   # REQUIRED; host or host:port, port defaults to 80
request_timeout = "15s"                   # per device HTTP request (15s), 1s..=120s
max_concurrent_requests = 1               # (1), 1..=2 — the GigaHub is a slow appliance (REQ §16)

[auth]
method = "sha512"                         # ONLY accepted value; "md5" or anything else is a config error (REQ §8.6)
username_file = "/etc/gigahub-exporter/username"   # REQUIRED
password_file = "/etc/gigahub-exporter/password"   # REQUIRED

# every collector table: enabled (bool), interval (Duration), timeout (Duration)
# default timeout = min(interval, 30s) unless stated
[collectors.device_info]  # enabled=true, interval="5m"
[collectors.optical]      # enabled=true, interval="30s"
[collectors.gpon]         # enabled=true, interval="30s"
[collectors.ethernet]     # enabled=true, interval="30s", handoff_interface="eth4" (non-empty string)
[collectors.hosts]        # enabled=true, interval="5m"
[collectors.selfview]     # enabled=true, interval="2m", timeout="90s"  (5 sequential XPath reads; REQ §9.10 on-by-default)
```

Rationale recorded for the two values REQ §16 does not set: `selfview` reads 5 XPaths sequentially at 5–10 s each, so `interval="2m"`/`timeout="90s"` keeps it inside one interval without starving the 30 s collectors; `max_concurrent_requests` capped at 2 because the appliance owns one session and REQ §16 mandates conservative cadence.

Validation (fatal, aggregated into one error report listing all problems):
- Unknown keys anywhere; `auth.method != "sha512"` (message: `MD5 is not selectable; sha512 is mandatory (REQ 8.6)`); empty `device.address`; unparseable `address` as host[:port]; `server.listen` with an unspecified address (`0.0.0.0`/`::`) rejected with "listen must be loopback or a specific internal address" (REQ §11.3); empty `state_directory`; empty `username_file`/`password_file`; interval < 5s or > 24h; timeout > interval; timeout < `device.request_timeout`; `max_concurrent_requests` out of 1..=2; `request_timeout` out of 1s..=120s; `collectors.ethernet.enabled && handoff_interface` empty.
- Credential-file *readability* is NOT checked here (runtime/check-time behavior), only shape.

Credential loading helper `load_credentials(&AuthConfig) -> Result<Credentials, ConfigError>`: read each file, trim exactly one trailing `\n`/`\r\n` if present, reject empty result. `Credentials { username: String, password: Zeroizing-style private String }` — implement as a struct whose `Debug` impl prints `Credentials(REDACTED)` and which is never `Clone`/`Serialize` (no zeroize crate; the Debug redaction + no-serialize is the enforcement).

Tests: the full `examples/gigahub-exporter.toml` parses; each validation rule has a failing-case test; unknown key rejected; md5 rejected; credential trim + empty-file rejection.

## Phase 2 — Device layer: protocol, session, clients

This phase is the heart of the port. ALL wire-shape knowledge lives in `device/protocol.rs`; if a live capture later disagrees, only this file and fixtures change.

### device/mod.rs
```rust
/// A single getValue read. Returns the JSON subtree under the reply callback's
/// `parameters.value` — collectors deserialize it into typed structs.
#[async_trait]
pub trait DeviceClient: Send + Sync + 'static {
    async fn get_value(&self, xpath: &'static str) -> Result<serde_json::Value, DeviceError>;
}

#[derive(Debug, thiserror::Error)]
pub enum DeviceError {
    #[error("device request timed out")]           Timeout,               // -> ErrorClass::Timeout
    #[error("http error: {0}")]                    Http(String),          // connect/non-200 -> Http (message sanitized: status + io kind only)
    #[error("authentication failed")]              Auth,                  // logIn rejected -> Auth
    #[error("session expired")]                    Session,               // getValue auth error, re-auth also failed this cycle -> Session
    #[error("parse error: {0}")]                   Parse(&'static str),   // envelope/JSON shape -> Parse (static context string, never payload)
}
```

### device/protocol.rs — the Sagemcom wire contract

Constants: `pub const ENDPOINT_PATH: &str = "/cgi/json-req";` `pub const HASH_SUFFIX: &str = ":JSON:/cgi/json-req";`

**Hash chain (REQ §8.6 — verified, implement exactly):**
```rust
pub fn password_hash(password: &str) -> String;        // sha512_hex(password), lowercase hex
pub fn credential_hash(username: &str, server_nonce: &str, password_hash: &str) -> String;
                                                       // sha512_hex(username + ":" + server_nonce + ":" + password_hash)
pub fn auth_key(credential_hash: &str, request_id: u64, cnonce: &str) -> String;
                                                       // sha512_hex(credential_hash + ":" + request_id + ":" + cnonce + ":JSON:/cgi/json-req")
```
Feed `sha2::Sha512` incrementally per component (`update`), no concatenated String. Lowercase hex via `hex::encode`. Hex casing is `unverified — confirm on device` (REQ §8.6 requires a redacted wire fixture; lowercase is the documented Sagemcom convention).

**Request body building** — `fn build_login(username, cnonce, auth_key) -> String` and `fn build_get_value(session_id, request_id, xpath, cnonce, auth_key) -> String` produce the JSON, then the HTTP body is `"req=" + percent_encode(json, NON_ALPHANUMERIC)` sent as `Content-Type: application/x-www-form-urlencoded; charset=UTF-8` (REQ §8.6, verified). JSON envelopes (build with `serde_json::json!`; the whole envelope shape below is `unverified — confirm on device` except where REQ §8.6 pins it):

logIn (REQ-pinned: `session-id: -1`, `id: 0`; the rest is the documented Sagemcom XMO shape):
```json
{"request":{"id":0,"session-id":-1,"priority":true,
  "actions":[{"id":0,"method":"logIn","parameters":{
    "user":"<username>","persistent":"true",
    "session-options":{
      "nss":[{"name":"gtw","uri":"http://sagemcom.com/gateway-data"}],
      "language":"ident",
      "context-flags":{"get-content-name":true,"local-time":true},
      "capability-depth":2,
      "capability-flags":{"name":true,"default-value":false,"restriction":true,"description":false},
      "time-format":"ISO_8601"}}}],
  "cnonce":<cnonce-as-integer>,"auth-key":"<auth_key>"}}
```
For the logIn auth-key, the serverNonce is not yet known: use `credential_hash(username, "", password_hash)` (empty server nonce — documented client convention, `unverified — confirm on device`).

getValue (REQ-pinned: `method:"getValue"`, `xpath` parameter, monotonic `requestId`, fresh random `cnonce`):
```json
{"request":{"id":<request_id>,"session-id":<session_id>,"priority":false,
  "actions":[{"id":0,"method":"getValue","xpath":"<xpath>","options":null}],
  "cnonce":<cnonce-as-integer>,"auth-key":"<auth_key>"}}
```
`cnonce` = `fastrand::u32(..)` rendered as a JSON integer; the same decimal string feeds `auth_key` (`unverified — confirm on device`). `request_id` starts at 0 for logIn and increments by 1 per request thereafter (REQ §8.6 step 5).

**Reply parsing** — `fn parse_login_reply(&[u8]) -> Result<LoginReply, DeviceError>` and `fn parse_get_value_reply(&[u8]) -> Result<serde_json::Value, DeviceError>`. Expected shape (`unverified — confirm on device`):
```json
{"reply":{"uid":0,"id":<id>,"error":{"code":16777216,"description":"XMO_REQUEST_NO_ERR"},
  "actions":[{"uid":0,"id":0,"error":{"code":16777216,"description":"XMO_REQUEST_NO_ERR"},
    "callbacks":[{"uid":0,"result":{"id":0,"nonce":""},
      "xpath":"<xpath>","parameters":{ ... }}]}]}}
```
- logIn success: `LoginReply { session_id: i64, server_nonce: String }` from `reply.actions[0].callbacks[0].parameters.{id,nonce}`.
- getValue success: the `reply.actions[0].callbacks[0].parameters.value` subtree.
- `fn classify_reply_error(code: i64, description: &str) -> ErrorClass`: description containing `"AUTH"` (case-insensitive) OR `"SESSION"` → auth-domain (logIn context → `Auth`, getValue context → session-expired trigger); anything else non-success → `Parse` with static context `"device error reply"`. The success code/description literals and auth-error literals are `unverified — confirm on device`; keep them as two `const` slices at the top of the file.
- Malformed JSON, missing keys, wrong types → `DeviceError::Parse(<static context>)`. Never include payload bytes in the error.

Unit tests: hash-chain golden vectors — compute the expected sha512 hex strings once during implementation with `printf '%s' '<input>' | sha512sum` and pin them in the test (this guards regressions; initial-correctness proof against the real device is the deployment-time `check`). Envelope builders produce byte-exact JSON goldens; reply parsers round-trip the fixtures; error classification table test.

### device/session.rs — SessionManager

Owns the one authenticated session (REQ §3.3, §9.2). Internal state behind a `tokio::sync::Mutex`:
```rust
struct SessionState { session_id: i64, credential_hash: String, request_id: u64, authenticated_at: DateTime<Utc> }
pub struct SessionManager { state: Mutex<Option<SessionState>>, http: /* shared reqwest::Client + base url */, creds: Credentials, metrics: SessionMetrics, clock: Arc<dyn Clock> }
```
- `async fn ensure_session(&self) -> Result<(), DeviceError>`: if `None`, perform logIn (fresh cnonce, id 0, empty-nonce credential hash), on success store state with `credential_hash` recomputed from the returned `server_nonce` and `request_id = 1`. On failure return `Auth`.
- `async fn get_value(&self, xpath) -> Result<Value, DeviceError>`: `ensure_session`, take `request_id` (post-increment under the mutex), build + POST, parse. On an auth-classified getValue error: clear the session, increment `session` error metric, re-authenticate ONCE immediately, retry the getValue ONCE with the new session; if that fails, return `Session` (the collector's next scheduled cycle is the retry policy — no loops here, REQ §14.3).
- Re-auth backoff (REQ §9.2, §11.4): consecutive logIn failures gate the next logIn attempt behind capped exponential backoff — delays 1s, 2s, 4s, … capped 60s, each ± 20% jitter (`fastrand`). While in backoff, `ensure_session` fails fast with `Auth` (does not sleep the collector). State: `consecutive_auth_failures: u32, next_auth_allowed: Instant` inside the mutex; reset on success.
- Session metrics (owned handles into `SelfMetrics`, set here): `session_authenticated` (1/0), `session_last_auth_timestamp_seconds`, `session_consecutive_auth_failures`, `session_age_seconds` (computed at scrape time in the custom collector from `authenticated_at` — store the timestamp in an `arc_swap` cell readable by the metrics layer).
- Log session lifecycle at `info` (auth ok, re-auth), `warn` (expiry detected), `error` (auth failure) — fields: event, consecutive_failures. Never nonce/key/id values.

### device/http.rs — HttpDeviceClient
```rust
pub struct HttpDeviceClient { session: SessionManager, semaphore: tokio::sync::Semaphore /* max_concurrent_requests permits */ }
```
`impl DeviceClient`: acquire one permit, then `session.get_value(xpath)` wrapped in `tokio::time::timeout(device.request_timeout)` → `DeviceError::Timeout` (each collector's own outer timeout covers queue wait). The single shared `reqwest::Client` is built once: `Client::builder().timeout(request_timeout).pool_max_idle_per_host(1).build()`. Base URL `http://<address><ENDPOINT_PATH>`. Non-2xx status → `Http("status <code>")`. Every completed request records `request_duration_seconds` (histogram) and, on failure, `request_errors_total{error_class}`. Sets `gigahub_exporter_up` to 1 on any successful round-trip, 0 on `Timeout`/`Http`/`Auth`/`Session`.

### device/fixtures.rs — FixtureClient
`cfg(any(test, feature = "fixtures"))`. Root at `tests/fixtures/`; `get_value(xpath)` reads `<root>/<slug>.json` where slug = xpath lowercased with `/` → `_` (e.g. `Device/DeviceInfo` → `device_deviceinfo.json`), parses, returns the `Value`. Missing fixture → `DeviceError::Http("fixture missing")`. Per-test overrides: `with_value(xpath, Value)`, `with_error(xpath, DeviceError)`, `with_delay(xpath, Duration)`.

### Fixtures to author now (hand-written to REQ §8 shapes; every file is the bare `parameters.value` subtree, NOT the full reply envelope)
`tests/fixtures/`: `device_deviceinfo.json` (§8.1 fields incl. `MemoryStatus{Total,Free}`, `RebootCount: 30`, `CrashHistory{NumberOfCrash: 0}`), `device_optical.json` (§8.2: one interface `veip0`/`OPTICAL0`, raw integers exactly as tabled, Alarm NONE, full Stats block, `PonStats` with 7 GEM ports + 1 T-CONT, `RogueOnu`, `CATV`, `SupportedSFPs`, `LastStatsReset`), `device_optical_g988.json` (§8.3, `OltVendorId: "414c434c"`), `device_ethernet.json` (§8.4: 5 interfaces, `eth4` UP 10000 Mbps with counters, others DORMANT/DOWN), `device_hosts.json` (§8.5: 3 hosts, mixed DHCP/STATIC), `device_ppp.json` (Interfaces[1] with `ConnectionStatus`, `Uptime`, `LastConnectionError`, `SessionID` — AND decoy `Username`/`Password` fields that MUST NOT survive into any exported struct), `device_ip.json` (6 interfaces with Name + Status), `device_dns.json` (resolver object with a server list), `device_nat.json` (PortMappings[1]), `device_dhcpv4.json` (Server.Pools[3] with pool size + lease counts). Plus full-envelope fixtures for protocol tests: `wire_login_reply.json`, `wire_getvalue_reply.json`, `wire_auth_error_reply.json`.
Add `tests/fixtures/README.md`: "Hand-authored to REQUIREMENTS.md §8 shapes. Replace with redacted live captures (REQ §8.6 wire fixture task) before M3; field names/nesting are unverified until then."

Tests: FixtureClient round-trips; HttpDeviceClient session flow against an in-process axum stub device (`tests/common` provides `StubDevice`: axum server on an ephemeral port implementing `/cgi/json-req` — scripted responses: login reply, getValue replies, injectable auth-error-once; asserts received `request_id` monotonicity and fresh cnonce per request).

## Phase 3 — Metrics, HTTP, runtime skeleton

### outputs/prometheus.rs
Mirror `../vyos-exporter/src/outputs/prometheus.rs` structurally: typed `EncodeLabelSet` structs with `&'static str` fields, `SelfMetrics::new(&mut Registry)`, `CachedSnapshot<T>` = `ArcSwapOption<(Instant, T)>`, `fn render(registry, size_hint: &AtomicUsize) -> String` with content type `application/openmetrics-text; version=1.0.0; charset=utf-8`.

**Self-metrics** — exactly the REQ §12.2 set (register counters WITHOUT `_total`; prometheus-client appends it):
```text
gigahub_exporter_build_info{version,revision} 1
gigahub_exporter_up
gigahub_exporter_session_authenticated
gigahub_exporter_session_last_auth_timestamp_seconds
gigahub_exporter_session_consecutive_auth_failures
gigahub_exporter_session_age_seconds
gigahub_exporter_collector_runs_total{collector,result}      # result = error-class vocabulary
gigahub_exporter_collector_duration_seconds{collector}       # histogram, buckets [0.5,1,2.5,5,10,20,30,60,90,120]
gigahub_exporter_collector_last_success_timestamp_seconds{collector}
gigahub_exporter_collector_consecutive_failures{collector}
gigahub_exporter_collector_cache_age_seconds{collector}
gigahub_exporter_collector_timeout_total{collector}
gigahub_exporter_request_duration_seconds                    # histogram, buckets [0.5,1,2.5,5,7.5,10,15,20,30]
gigahub_exporter_request_errors_total{error_class}           # error_class = auth|timeout|http|parse|session
```
`session_age_seconds` and `collector_cache_age_seconds` are computed at scrape time inside a small custom `Collector` impl (from the stored auth timestamp / each `CachedSnapshot`'s `Instant`), so they tick without a background task.

**Domain metrics** — NOT pre-registered gauges. Each collector owns a `CachedSnapshot<TDomain>` and contributes a `prometheus_client::collector::Collector` impl registered via `registry.register_collector(...)`. Its `encode` loads the snapshot (`load_full()`); `None` → encode nothing (absence semantics, REQ §9.3/§14.1); otherwise encode every family. **Enum one-hot convention** (used by every `*_state`/`*_status` family below): encode a series per known state with value 1 for the current state and 0 for the rest, unknown device strings collapse to `other` — stable series sets, alert-friendly.

### outputs/http.rs
Axum router, mirror `../vyos-exporter/src/outputs/http.rs`:
- `GET /metrics` → 200, rendered registry (always served from cache — no device I/O on this path, REQ §3.1).
- `GET /healthz` → 200 `"ok"` always while serving.
- `GET /readyz` → 200 `"ready"` after the runtime sets the shared `AtomicBool`, else 503 `"starting"`; flips back to 503 during shutdown.
- `GET /` → 200 tiny static HTML: service name, version/rev, links to the three endpoints.
- Any other path → 404. No other routes ever.
Bind exactly `config.server.listen`; bind failure is fatal at startup.

### runtime.rs — supervisor
`Runtime::start(config, Arc<dyn DeviceClient>, Arc<dyn Clock>, collectors, registry, self_metrics) -> Result<RuntimeHandle, RuntimeError>`; `RuntimeHandle { local_addr, shutdown_tx: watch::Sender<bool>, supervisor: JoinHandle<()>, _lock: Option<std::fs::File> }` with `local_addr()`, `shutdown()`, `async wait()`. Mirror `../vyos-exporter/src/runtime.rs`. Startup gates, in order (REQ §9.1):
1. Config already validated by caller; credentials already loaded (fatal if unreadable — `config` class).
2. Create `state_directory` if missing (0700 on unix).
3. **Process lock**: `rustix::fs::flock(NonBlockingLockExclusive)` on `<state_directory>/lock`; failure → fatal "another instance holds the lock" (protects the device's session slots, REQ §11.4). cfg(unix); skip on non-unix (tests).
4. Bind the HTTP listener — do NOT spawn the serve task yet.
5. **Device gate with visible retry** (REQ §3.6 "visible retry for transient dependencies"): loop — TCP connect probe to the device host:port (2 s timeout), then one `logIn` via the session manager. On failure: log `warn` with attempt count, `sd_notify` `STATUS=waiting for device (<n> attempts)`, sleep capped exponential backoff (1s→60s, jitter), retry indefinitely. Config/credential errors do NOT reach this loop (already fatal). Success → proceed.
6. Spawn the HTTP server task, then one task per enabled collector (scheduler below).
7. Set ready flag; `sd_notify(READY=1)` + `STATUS=running`.
8. Supervisor loop (spawned task): `tokio::select!` over SIGTERM/SIGINT and — only when `WATCHDOG_USEC` is set — an `interval(usec/2)` tick sending `WATCHDOG=1` after verifying at least one collector task is alive (heartbeats from the supervisor only, REQ §9.1). On shutdown: `sd_notify(STOPPING=1)`, clear ready flag, send the watch signal, wait up to `shutdown_timeout` for collector tasks (each cycle future is dropped on cancel — in-flight reqwest requests abort on drop), then abort stragglers and stop HTTP.

Scheduler per collector task (sequential loop ⇒ no self-overlap by construction, REQ §3.4; at most one outstanding device request per collector ⇒ total queue depth bounded by collector count):
```text
sleep(uniform_jitter(0 .. min(interval, 30s)))
loop {
    result = tokio::time::timeout(collector.timeout, collector.run_cycle(&ctx)) 
    on Ok(Ok(_))  -> runs_total{ok}, last_success, consecutive_failures=0, snapshot Instant refreshed
    on Ok(Err(e)) -> runs_total{e.class()}, consecutive_failures+=1, warn log {collector, error_class}
    on Err(_)     -> runs_total{timeout}, collector_timeout_total+=1, consecutive_failures+=1
    record duration histogram
    sleep(interval)
}
```
A timed-out or failed cycle never touches the cached snapshot — previous data keeps serving (REQ §9.3).

Tests: gate ordering (lock conflict → error before listener binds); readyz flips both ways; graceful shutdown completes with an in-flight delayed fixture; scheduler no-overlap via atomic-counter fake collector; device-gate retry loop exits on stub-device recovery (use the StubDevice failing twice then succeeding).

## Phase 4 — Collector framework + device_info

### collectors/mod.rs
```rust
pub struct CollectorCtx { pub client: Arc<dyn DeviceClient>, pub clock: Arc<dyn Clock>, pub self_metrics: SelfMetrics }

#[async_trait]
pub trait Collector: Send + Sync + 'static {
    fn name(&self) -> &'static str;        // "device_info" | "optical" | "gpon" | "ethernet" | "hosts" | "selfview"
    fn interval(&self) -> Duration;
    fn timeout(&self) -> Duration;
    async fn run_cycle(&self, ctx: &CollectorCtx) -> Result<(), CollectorError>;
}
pub struct CollectorError(/* wraps DeviceError or parse context */);  // exposes class() -> ErrorClass
```
`pub fn build_collectors(config, &mut Registry) -> Vec<Arc<dyn Collector>>` — enabled-gated construction, each collector registering its render `Collector` impl at build time (mirror `../vyos-exporter/src/collectors/mod.rs::build_collectors`).

Shared helpers:
- `async fn fetch<T: DeserializeOwned>(ctx, xpath: &'static str) -> Result<T, CollectorError>` — `client.get_value(xpath)` then `serde_json::from_value`; deserialize failure → `parse` class with context `"<xpath>: <serde path>"` (serde's path, never payload values). Every domain struct uses `#[serde(rename = "...")]` per fixture field names and tolerates unknown fields (serde default) — REQ §14.4 drift lands as missing-required-field `parse` errors.
- **Shape gate:** each collector names one required field (e.g. `OpticalSignalLevel` for optical) whose absence in otherwise-valid JSON is the schema-drift signal; with serde this is simply a non-`Option` field — document per collector.
- `fn map_enum(raw: &str, known: &[(&str, &'static str)]) -> &'static str` — case-insensitive lookup, miss → `"other"`.
- Calibration helpers: `fn milli(raw: i64) -> f64 { raw as f64 / 1000.0 }`, `fn micro(raw: i64) -> f64 { raw as f64 / 1_000_000.0 }`.

Each collector below lists: **xpath(s)**, **domain struct**, **metrics** (exact rendered names/labels), **edges**. Every collector gets parser unit tests (normal fixture, empty/missing-list, malformed-field → parse class) and a metrics-encoding golden test (names/types/labels exact).

### 4.1 collectors/device_info.rs
XPath: `Device/DeviceInfo`. Shape gate: `SoftwareVersion`.
Domain: `DeviceInfoSnapshot { model_name, model_number, software_version, hardware_version: Option<String>, uptime_seconds: u64, reboot_count: u64, crash_count: u64, memory_total_kb: u64, memory_free_kb: u64 }` — `UpTime` assumed seconds, `MemoryStatus.{Total,Free}` assumed KB (`unverified — confirm on device`, REQ §1a).
Metrics:
```text
gigahub_device_info{model,model_number,firmware,hardware_version} 1   # hardware_version "unknown" when absent
gigahub_device_uptime_seconds
gigahub_device_reboots_total          # device-cumulative RebootCount; monotonicity unverified (REQ §1a) — counter as reported
gigahub_device_crashes_total
gigahub_device_memory_bytes{state}    # state = total|free ; KB × 1024
```
Edges: none beyond shape gate — single object, no lists.

## Phase 5 — Optical + GPON collectors

### 5.1 collectors/optical.rs
XPath: `Device/Optical`. Shape gate: the interface list with `OpticalSignalLevel` on the first UP interface. Parse the interface whose `Status == "UP"` (observed: `veip0`); zero UP interfaces → publish `gigahub_optical_up 0` only and succeed (link-down is data, not an error).
Domain: `OpticalSnapshot { up: bool, name, alias, rx_dbm, tx_dbm, temp_c, voltage_v, bias_ma, alarm: &'static str, stats: OpticalStats, gem_ports: Vec<GemPort>, tcont: Vec<Tcont>, rogue: RogueOnu, catv: Catv, sfps: Vec<Sfp>, last_stats_reset: i64 }`.
Calibration (REQ §8.2, verified single-sample — implement exactly): rx `OpticalSignalLevel`÷1000, tx `TransmitOpticalLevel`÷1000, temp `Temperature`÷1000, voltage `Voltage`÷1_000_000, bias `BIASCurrent`÷1000.
Metrics:
```text
gigahub_optical_up
gigahub_optical_rx_power_dbm
gigahub_optical_tx_power_dbm
gigahub_optical_temperature_celsius
gigahub_optical_voltage_volts
gigahub_optical_bias_current_milliamps
gigahub_optical_alarm_state{state}                    # one-hot; known set: none|other (only NONE verified, REQ §9.6)
gigahub_optical_bytes_total{direction}                # direction = sent|received
gigahub_optical_packets_total{direction}
gigahub_optical_errors_total{direction}
gigahub_optical_discards_total{reason}                # reason = checksum|sequence_number (received-side, REQ §8.2)
gigahub_optical_cast_packets_total{cast,direction}    # cast = unicast|multicast|broadcast
gigahub_optical_last_change_seconds                   # uptime-relative, as reported
gigahub_optical_last_stats_reset                      # raw value, units unverified (REQ §1a safe form)
gigahub_gem_bytes_total{gem_port,direction}           # gem_port = GEM Id as decimal string
gigahub_gem_packets_total{gem_port,direction}
gigahub_gem_discarded_packets_total{gem_port,direction}
gigahub_tcont_gem_packets_sent_total{tcont}           # tcont = AllocId as decimal string
gigahub_rogue_onu_ok                                  # 1 iff RogueOnuStatus == "NO_ROGUE"
gigahub_rogue_onu_count
gigahub_catv_on                                       # 1 iff CATV.Status != "OFF"
gigahub_catv_alarm_state{state}                       # one-hot: none|other
gigahub_optical_sfp_info{vendor,type} 1               # bounded inventory (REQ §9.6)
```
Cardinality cap (REQ §9.6): GEM ports sorted by Id, emit at most **16**; beyond the cap, drop the excess, log `warn` once per process (`AtomicBool` latch), and note in docs/metrics.md. Same cap 4 for T-CONTs.
Edges: **device-reported Lower/Upper thresholds and transmit-power thresholds are read into nothing and exported nowhere** (REQ §9.6 sentinel/unset — thresholds are Grafana's job); missing `PonStats`/`RogueOnu`/`CATV`/`SupportedSFPs` sub-objects → their families absent, cycle still ok (Option fields).

### 5.2 collectors/gpon.rs
XPath: `Device/Optical/G988`. Shape gate: `GponState`.
Domain: `GponSnapshot { state_raw: String, state: &'static str, onu_mode: &'static str, olt_vendor: String, olt_equipment_id: String, olt_version: String, onu_version: String, onu_vendor_id: String }`. `olt_vendor` decoded from the hex `OltVendorId` (`hex::decode` → ASCII, e.g. `414c434c` → `ALCL`; decode failure → keep raw string).
Metrics:
```text
gigahub_gpon_operational                    # 1 iff GponState == "OPERATIONAL" (REQ §9.7 alerting gauge)
gigahub_gpon_state_info{state,onu_mode} 1   # state one of operational|other (only OPERATIONAL verified); onu_mode rg_veip|other
```
OLT/ONU identity (vendor, equipment id, versions, RegId) is parsed into the domain snapshot and logged once at `info` on change (compare with previous snapshot) — it must NOT become a metric label (REQ §9.7); it ships to dashboards when observation delivery lands (out of v1). RegId is never logged (REQ §8.3 "value not logged") — exclude it from the struct entirely.
Edges: unknown `GponState` string → `state="other"`, `gigahub_gpon_operational 0` — that is the alert condition, not an error.

## Phase 6 — Ethernet, hosts, selfview collectors

### 6.1 collectors/ethernet.rs
XPath: `Device/Ethernet`. Shape gate: non-empty `Interfaces` list with `Status` per entry.
Domain: per interface `{ name, status, enabled: bool, bit_rate_mbps: i64, duplex, cable_status, mac: String /* snapshot only, never a label */, role: String /* snapshot only */, stats: EthStats }`.
Config: `handoff_interface` (validated non-empty; verified `eth4`).
Metrics (interface label = device interface name, bounded ~5):
```text
gigahub_ethernet_status{interface,state}        # one-hot: up|down|dormant|other (REQ §9.8)
gigahub_ethernet_enabled{interface}
gigahub_ethernet_speed_mbps{interface}          # CurrentBitRate; Mbps assumed (unverified — confirm on device, REQ §1a)
gigahub_ethernet_duplex_state{interface,duplex} # one-hot: full|half|auto|other (value set unverified)
gigahub_ethernet_cable_status{interface,status} # one-hot: ok|other (value set unverified)
gigahub_ethernet_handoff{interface}             # 1 for the configured handoff interface, 0 otherwise
gigahub_ethernet_bytes_total{interface,direction}
gigahub_ethernet_packets_total{interface,direction}
gigahub_ethernet_errors_total{interface,direction}
gigahub_ethernet_discards_total{interface,direction}
```
Edges: configured handoff interface not present in the response → still succeed, log `warn` once (latch); interfaces with missing `Statistics` → counters absent for that interface only. REQ §9.8's "non-handoff interfaces may use lower-frequency schedules" is intentionally NOT implemented — one XPath returns all interfaces, so there is nothing to save; note this in docs/metrics.md.

### 6.2 collectors/hosts.rs
XPath: `Device/Hosts`. Shape gate: the hosts list (may be empty — empty is a valid complete result).
Domain: `Vec<Host { hostname, ip, mac, address_source, active: bool, lease_time_remaining: i64, interface_type, layer3_interface }>` — identity fields stay in the snapshot for future observations; none become labels (REQ §9.9).
Metrics:
```text
gigahub_hosts_total
gigahub_hosts_active
gigahub_hosts_by_source{source}                 # source = dhcp|static|other ; counts, case-insensitive map
gigahub_hosts_by_interface_type{interface_type} # interface_type = ethernet|wifi|other (map "Ethernet"→ethernet, "802.11"/"WiFi"→wifi)
```
Edges: zero hosts → all gauges 0, success.

### 6.3 collectors/selfview.rs — Bell-side WAN cross-check (REQ §9.10, on by default)
XPaths, fetched sequentially in this order: `Device/PPP`, `Device/IP`, `Device/DNS`, `Device/NAT`, `Device/DHCPv4`. Per-xpath failure marks that sub-source absent and continues; the cycle fails only if ALL five fail (classify with the first error) — partial Bell-side view is better than none, and one flaky endpoint must not blank the rest.

**Hard rule (REQ §9.10):** the `Device/PPP` typed struct contains NO username/password fields — serde's ignore-unknown-fields drops them at deserialization; the raw `serde_json::Value` is dropped immediately after; the PPP response is excluded from even trace-level body logging (pass a `sensitive: bool` through the fetch helper — `true` only for this xpath — which suppresses the trace log line). Unit test: fixture `device_ppp.json` contains decoy `Username`/`Password`; assert the parsed struct's `Debug` output and every rendered metric line contain neither value.

Domain: `SelfViewSnapshot { ppp: Option<Ppp { status, uptime_seconds, last_error, session_id: i64 }>, ip_interfaces: Vec<(name, up: bool)>, dns_servers: Option<u64>, nat_mappings: Option<u64>, dhcp_pools: Vec<Pool { name, size: i64, leases: i64 }> }`. PPP field names (`ConnectionStatus`, `Uptime`, `LastConnectionError`, `SessionID`) and value sets `unverified — confirm on device`.
Metrics:
```text
gigahub_ppp_up                              # 1 iff status maps to connected
gigahub_ppp_status{state}                   # one-hot: connected|disconnected|connecting|other (unverified set)
gigahub_ppp_uptime_seconds
gigahub_ppp_last_error_state{error}         # one-hot: none|other ("ERROR_NONE"→none; unverified set)
gigahub_ppp_session_id
gigahub_ip_interface_up{interface}          # interface = device-reported name, bounded (6 observed)
gigahub_dns_servers                         # count of configured resolver servers (Device/DNS read per REQ §7.2; REQ §9.10 names no richer export)
gigahub_nat_port_mappings
gigahub_dhcp_pool_size{pool}                # pool = pool Alias/Name, else its list index as string
gigahub_dhcp_pool_leases{pool}
```
Edges: absent sub-source → its family absent (never 0-filled).

## Phase 7 — `check` command (check.rs)

`gigahub-exporter check` — read-only preflight (REQ §13). Prints one line per check: `ok: <name>` / `FAIL: <name>: <reason>` / `info: <name>: <detail>`; exit 0 iff no FAIL. **`check` DOES contact the device** (REQ §3.6/§13) but only `logIn` + `getValue`; it never mutates, never starts the listener beyond a bind-probe, never begins collection cycles, never acquires the process lock, never persists state. Checks in order:
1. `config` — parse + validate (aggregated errors in the FAIL reason).
2. `credentials` — `load_credentials` succeeds (values never printed).
3. `device-reachable` — TCP connect to `<address>:<port>` within 3 s.
4. `https-probe` — TCP connect to `<address>:443` within 2 s; reachable → `info: https-probe: port 443 open — investigate HTTPS transport (REQ 3.8)`; closed → `info: https-probe: no https listener`. Never a FAIL.
5. `authentication` — one `logIn` round-trip via the SessionManager.
6. `xpath-<collector>` — for each ENABLED collector, one `getValue` per xpath and a full parser run (results discarded). Selfview probes all five xpaths; per-xpath sub-result in the reason on failure.
7. `calibration` — from the optical fetch (when enabled + fetched ok): rx_dbm in [-40, -3], tx_dbm in [-5, +10], temp_c in [0, 110], voltage_v in [2.5, 4.0], bias_ma in [1, 100]; out-of-range → FAIL naming the value and range (REQ §13.6 sanity gate; ranges chosen around §8.2's calibrated sample with generous margins).
The device requests reuse ONE session (the same SessionManager), serialized. Tests: run `check` against FixtureClient + StubDevice variants; assert exit codes, output lines, no lock file created, no listener left bound.

## Phase 8 — main.rs wiring + e2e integration tests

`main.rs`: parse CLI → load config (+ validate) → init tracing → build the explicit 2-worker runtime → dispatch. `run` constructs `SystemClock`, credentials, `HttpDeviceClient`, registry + `SelfMetrics` + `build_collectors`, `Runtime::start`, awaits shutdown. With `--features fixtures`, env `GIGAHUB_EXPORTER_FIXTURES_DIR` swaps in `FixtureClient` (dev smoke only; feature never in release artifacts). Exit codes: 0 clean shutdown / check pass; 1 fatal startup or check FAIL; 2 usage. Mirror `../vyos-exporter/src/main.rs`.

Integration tests, flat files under `tests/` with shared `tests/common/mod.rs` harness (runtime bring-up on `listen = "127.0.0.1:0"`, tempdir state, FixtureClient or StubDevice, readyz-wait helper):
1. **e2e_metrics.rs** — FixtureClient with all fixtures. Assert `/metrics` contains ≥2 exactly-labeled series per collector (spot-check: `gigahub_optical_rx_power_dbm -22.518`, `gigahub_gpon_operational 1`, `gigahub_ethernet_status{interface="eth4",state="up"} 1`, `gigahub_hosts_active`, `gigahub_ppp_up`, `gigahub_device_info{...}`), all §12.2 self-metrics present, `/healthz` 200, `/` contains version.
2. **e2e_isolation.rs** — `with_error("Device/Optical", DeviceError::Timeout)`: optical cycle fails; ethernet + gpon series still served; `collector_runs_total{collector="optical",result="timeout"}` ≥ 1; no `gigahub_optical_*` domain series present (never succeeded ⇒ absent, REQ §9.3).
3. **e2e_session.rs** — StubDevice scripted: login ok → N getValues ok → one auth-error reply → login ok → getValue ok. Assert the collector cycle that hit the auth error still SUCCEEDS (transparent re-auth + retry, REQ §14.3), `session_consecutive_auth_failures` returns to 0, stub observed exactly 2 logins, `request_id` strictly monotonic within each session, cnonce differs per request.
4. **e2e_staleness.rs** — one successful optical cycle, then `with_error` permanently: optical series KEEP serving with prior values, `collector_cache_age_seconds{collector="optical"}` grows across scrapes, `gigahub_exporter_up` flips to 0, `/readyz` stays 200 (device down ≠ exporter down, REQ §14.2).
5. **e2e_shutdown.rs** — `with_delay` beyond shutdown trigger; assert clean exit within `shutdown_timeout`, readyz flips 503 before exit.

## Phase 9 — Docs, example config, flake, CI

- `examples/gigahub-exporter.toml` — full commented config matching the Phase 1 schema (REQ §15 shape completed), including a comment on selfview's 2m/90s rationale and the handoff_interface.
- `docs/metrics.md` — every exported metric: name, type, labels + allowed values, source xpath + field, calibration divisor, absence semantics, `unverified` calibration flags (CurrentBitRate, UpTime, memory KB, LastStatsReset). State the label prohibition (REQ §3.2) verbatim, the GEM/T-CONT caps, the last-known-good staleness rule, and the intentional omissions: device-reported optical thresholds (REQ §7.3/§22.2) and OLT identity labels (REQ §9.7, pending observation delivery).
- `README.md` — what it is, build (`cargo build --release` / `nix build`), run, check, config pointer, fixture disclaimer, live-device validation checklist pointer (Verification §4).
- `flake.nix` — inputs `nixpkgs`; `packages.x86_64-linux.default` via `rustPlatform.buildRustPackage` with `cargoLock.lockFile = ./Cargo.lock`, `doCheck = true`; `devShells.default` with rustc/cargo/clippy/rustfmt/cargo-deny. Commit `flake.lock`. (REQ §17.1 reproducible pinned artifact.)
- `deny.toml` — advisories deny; licenses allow `MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Unicode-3.0`, `Zlib`; `bans.multiple-versions = "warn"`.
- `.gitlab-ci.yml` — blocking jobs `fmt-check`, `clippy`, `unit-tests` (`cargo test --lib --bins`), `integration-tests` (`cargo test --tests --features fixtures`), `dependency-policy` (cargo-deny), `nix-package`. Mirror `../vyos-exporter/.gitlab-ci.yml` job structure minus its contract jobs.
- `scripts/rss_smoke.sh` — Linux-only: start the release binary with a fixtures-mode config (all collectors, 5s intervals, tempdir state, ephemeral listen), wait 60 s, read `VmRSS` from `/proc/<pid>/status`, assert < 30 MiB; curl `/metrics` 100× and assert mean wall time < 10 ms.
- Update `CHANGELOG.md`.

## Critical files & anchors

- `REQUIREMENTS.md` §8.6 + §9.2 — the auth handshake and session contract (hash chain is verbatim law).
- `REQUIREMENTS.md` §12.2–§12.3 — self-metric names and the bounded error-class vocabulary (verbatim contract).
- `REQUIREMENTS.md` §9.6/§9.10 — optical threshold prohibition and the PPP credential hard rule (the two easiest requirements to violate accidentally).
- `../vyos-exporter/src/runtime.rs` — supervisor/gates/scheduler pattern to mirror (gates run inline, supervisor spawned, watchdog from supervisor only).
- `../vyos-exporter/src/outputs/prometheus.rs` — `SelfMetrics` + `CachedSnapshot<T>` + custom-`Collector` absence-semantics pattern to mirror.

## Verification

All from repo root:
1. `cargo fmt --check && cargo clippy --all-targets --all-features -- -D warnings && cargo test --all-features` — green after every phase and at the end.
2. New-behavior checks (encoded as tests, runnable individually):
   - `cargo test --test e2e_metrics` — fixture-driven runtime serves exactly-valued domain series for all 6 collectors (e.g. `gigahub_optical_rx_power_dbm -22.518` proves the ÷1000 calibration end to end).
   - `cargo test --test e2e_session` — transparent re-auth: an injected auth-error mid-stream yields a SUCCESSFUL collector cycle and exactly 2 logins observed by the stub.
   - `cargo test --test e2e_staleness` — device outage: cached series persist, cache_age grows, `gigahub_exporter_up 0`, readyz stays 200.
   - `cargo test --test e2e_isolation` — one collector's failure leaves the others' series served.
   - PPP redaction unit test (Phase 6.3) — decoy credentials in the fixture appear in no struct Debug output and no rendered metric.
3. Performance spot checks against the RELEASE artifact: `cargo build --release && ls -lh target/release/gigahub-exporter` ≤ 15 MiB stripped; Linux: `scripts/rss_smoke.sh` (RSS < 30 MiB, mean scrape < 10 ms). Over target → find the top contributor and trim; never relabel.
4. Manual smoke (host, no device): `cargo run -- check --config examples/gigahub-exporter.toml` fails *gracefully* (per-check FAIL lines from `device-reachable` onward, exit 1); `cargo run -- --version` prints the one-line format; `GIGAHUB_EXPORTER_FIXTURES_DIR=tests/fixtures cargo run --features fixtures -- --config <tempconfig>` serves `/metrics` locally.
5. `nix build` (locally if nix installed; otherwise CI covers it).
6. **On-device validation (deferred to deployment, list verbatim in README):** capture the redacted wire fixture + replace hand-authored fixtures (REQ §8.6); confirm calibrations flagged `unverified` (CurrentBitRate Mbps, UpTime seconds, memory KB, RebootCount monotonicity — REQ §1a); run `gigahub-exporter check` against the live device; probe HTTPS (REQ §3.8); observe session-slot behavior with the web UI open (REQ §22.3); soak per REQ M3.

## Assumptions & contingencies

- **No observation pipeline in v1** (REQ §10.3 explicit). Domain snapshots retain identity fields so the future layer is additive. If the user wants NDJSON delivery now, lift `../vyos-exporter`'s `outputs/{observations,ndjson,delivery_files,state_store}.rs` pattern wholesale — the plan's snapshot structs are already shaped for it.
- **Wire envelope details** (session-options block, reply nesting, error codes/strings, cnonce encoding, hex casing) are the documented Sagemcom XMO shape, marked `unverified`; REQ §8.6 pins only the hash chain, `session-id: -1` login, endpoint, and content type. If the live capture disagrees, ONLY `device/protocol.rs` + wire fixtures change. If logIn is rejected with the full session-options block, retry with the minimal block `{nss, language, time-format}`.
- **Fixtures are hand-authored** to REQ §8 shapes (same accepted risk as vyos-exporter's plan); parser fixes after real captures are per-collector serde renames only.
- **Selfview cadence** (2m interval, 90s timeout) and `gigahub_dns_servers` as the sole Device/DNS export are plan decisions where REQ §16/§9.10 are silent; both are trivially retunable config defaults.
- **GPON/optical enum sets**: only `OPERATIONAL`, `RG_VEIP`, `NONE`, `NO_ROGUE`, `OFF` are verified values; every enum family therefore ships `verified-value|other`. New observed values extend the known set later without breaking series.
- **HTTP only in v1**; if the deployment-time HTTPS probe finds a listener, add reqwest `rustls-tls-native-roots` (self-signed device cert will additionally need a pinned-cert config knob) — isolated to `device/http.rs` + one `[device]` key. The §3.8 ACL is Aether's.
- **`gigahub_exporter_up` semantics**: set by the device-client layer on every request outcome (1 on success, 0 on timeout/http/auth/session) — the freshest signal available without a dedicated prober; no separate ping task.
- **Startup with device down**: gates retry auth indefinitely with visible STATUS updates rather than exiting (REQ §3.6 visible-retry vs §9.1 readiness gating reconciled: not-ready-yet, but alive). If Aether prefers fail-fast, bound the retry loop with a config key later.
- **prometheus-client custom-`Collector`**: if the trait proves awkward for a family, still render via the custom-collector path — re-registering/clearing regular metrics is NOT allowed; absence semantics are non-negotiable.
- **Expansion endpoints** (WiFi/Firewall/Routing/Services/USB, deeper G988 — REQ §7.3 probe-to-ship) are NOT scaffolded; each future collector is a new file + config table following the Phase 4 framework.
