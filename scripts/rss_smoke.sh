#!/usr/bin/env bash
# Resident-memory + scrape-latency smoke test (Linux only).
#
# Builds the release binary with the `fixtures` feature, runs it against the
# repo fixtures with all collectors on short intervals and an ephemeral listener,
# then after a warm-up asserts:
#   - VmRSS < 30 MiB (from /proc/<pid>/status)
#   - mean /metrics wall time over 100 scrapes < 10 ms
#
# Requires: cargo, curl, awk. Exits non-zero on any breach.
set -euo pipefail

if [[ "$(uname -s)" != "Linux" ]]; then
  echo "rss_smoke: Linux only (needs /proc); skipping on $(uname -s)" >&2
  exit 0
fi

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

RSS_LIMIT_KIB=$((30 * 1024)) # 30 MiB
WARMUP_SECS="${WARMUP_SECS:-60}"
SCRAPES="${SCRAPES:-100}"
MEAN_LIMIT_MS="${MEAN_LIMIT_MS:-10}"

workdir="$(mktemp -d)"
state_dir="$workdir/state"
u="$workdir/u"
p="$workdir/p"
printf 'admin\n' >"$u"
printf 'secret\n' >"$p"

# An ephemeral listen port and a dummy device-gate target (fixtures client skips
# the TCP probe, but a valid address is still required by config validation).
listen="127.0.0.1:19343"

cat >"$workdir/config.toml" <<EOF
[server]
listen = "$listen"
state_directory = "$state_dir"

[device]
address = "127.0.0.1:1"
request_timeout = "2s"

[auth]
method = "sha512"
username_file = "$u"
password_file = "$p"

[collectors.device_info]
enabled = true
interval = "5s"
timeout = "5s"
[collectors.optical]
enabled = true
interval = "5s"
timeout = "5s"
[collectors.gpon]
enabled = true
interval = "5s"
timeout = "5s"
[collectors.ethernet]
enabled = true
interval = "5s"
timeout = "5s"
handoff_interface = "eth4"
[collectors.hosts]
enabled = true
interval = "5s"
timeout = "5s"
[collectors.selfview]
enabled = true
interval = "5s"
timeout = "5s"
EOF

echo "rss_smoke: building release binary (fixtures)..."
cargo build --release --features fixtures --bin gigahub-exporter

bin="$ROOT/target/release/gigahub-exporter"

cleanup() {
  [[ -n "${pid:-}" ]] && kill "$pid" 2>/dev/null || true
  rm -rf "$workdir"
}
trap cleanup EXIT

GIGAHUB_EXPORTER_FIXTURES_DIR="$ROOT/tests/fixtures" \
  "$bin" --config "$workdir/config.toml" &
pid=$!

echo "rss_smoke: warming up for ${WARMUP_SECS}s (pid $pid)..."
sleep "$WARMUP_SECS"

if ! kill -0 "$pid" 2>/dev/null; then
  echo "rss_smoke: exporter exited during warm-up" >&2
  exit 1
fi

vmrss_kib="$(awk '/^VmRSS:/ {print $2}' "/proc/$pid/status")"
echo "rss_smoke: VmRSS = ${vmrss_kib} KiB (limit ${RSS_LIMIT_KIB} KiB)"
if (( vmrss_kib >= RSS_LIMIT_KIB )); then
  echo "rss_smoke: FAIL RSS ${vmrss_kib} KiB >= ${RSS_LIMIT_KIB} KiB" >&2
  exit 1
fi

echo "rss_smoke: measuring ${SCRAPES} scrapes of /metrics..."
total_ms=0
for _ in $(seq 1 "$SCRAPES"); do
  t="$(curl -s -o /dev/null -w '%{time_total}' "http://$listen/metrics")"
  ms="$(awk -v t="$t" 'BEGIN { printf "%.3f", t * 1000 }')"
  total_ms="$(awk -v a="$total_ms" -v b="$ms" 'BEGIN { printf "%.3f", a + b }')"
done
mean_ms="$(awk -v tot="$total_ms" -v n="$SCRAPES" 'BEGIN { printf "%.3f", tot / n }')"
echo "rss_smoke: mean /metrics wall time = ${mean_ms} ms (limit ${MEAN_LIMIT_MS} ms)"

over="$(awk -v m="$mean_ms" -v lim="$MEAN_LIMIT_MS" 'BEGIN { print (m >= lim) ? 1 : 0 }')"
if [[ "$over" == "1" ]]; then
  echo "rss_smoke: FAIL mean ${mean_ms} ms >= ${MEAN_LIMIT_MS} ms" >&2
  exit 1
fi

echo "rss_smoke: PASS"
