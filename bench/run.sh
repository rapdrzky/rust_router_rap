#!/usr/bin/env bash
# End-to-end benchmark run for RapRouter.
#
#   ./bench/run.sh
#
# Builds (if needed) the release binary, seeds a throwaway SQLite database in
# /tmp, starts bench/mock_upstream.py and the gateway, runs the non-streaming
# and streaming load scenarios plus the same load against the mock directly,
# then collects static/resource measurements. Everything is torn down by the
# EXIT trap.
#
# Outputs (bench/out by default):
#   gateway-nonstream.json, direct-nonstream.json,
#   gateway-stream.json, direct-stream.json,
#   measure.json, measure.md, report.json, report.md, logs/
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO"

BENCH="$REPO/bench"
OUT="${BENCH_OUT:-$REPO/bench/out}"
GW_PORT="${GW_PORT:-28900}"
MOCK_PORT="${MOCK_PORT:-28901}"
CONCURRENCY="${CONCURRENCY:-8}"
DURATION="${DURATION:-10}"
WARMUP="${WARMUP:-2}"
MOCK_LATENCY_MS="${MOCK_LATENCY_MS:-25}"
TTFT_MS="${TTFT_MS:-40}"
CHUNKS="${CHUNKS:-10}"
CHUNK_DELAY_MS="${CHUNK_DELAY_MS:-5}"
STREAMS="${STREAMS:-500}"
DB_REQUESTS="${DB_REQUESTS:-2000}"
COLD_REPEATS="${COLD_REPEATS:-3}"
SKIP_MEASURE="${SKIP_MEASURE:-0}"
THROUGHPUT="${THROUGHPUT:-1}"
TP_CONCURRENCY="${TP_CONCURRENCY:-256}"
API_KEY="sk-bench-0123456789abcdef"
PROVIDER="mockup"
MODEL="bench-model"
TARGET_MODEL="$PROVIDER/$MODEL"
BENCH_TARGET_DIR="${BENCH_TARGET_DIR:-/tmp/rr-bench-target}"

STATE="$(mktemp -d /tmp/rr-bench-state-XXXXXX)"
mkdir -p "$OUT/logs"
rm -f "$OUT"/*.json "$OUT"/*.md

GW_PID=""
MOCK_PID=""

cleanup() {
  for pid in "$GW_PID" "$MOCK_PID"; do
    if [[ -n "$pid" ]] && kill -0 "$pid" 2>/dev/null; then
      kill -TERM "$pid" 2>/dev/null || true
    fi
  done
  for pid in "$GW_PID" "$MOCK_PID"; do
    if [[ -n "$pid" ]]; then
      for _ in $(seq 1 40); do
        kill -0 "$pid" 2>/dev/null || break
        sleep 0.1
      done
      kill -KILL "$pid" 2>/dev/null || true
    fi
  done
  rm -rf "$STATE"
}
trap cleanup EXIT INT TERM

log() { printf '[bench] %s\n' "$*" >&2; }

# ---------------------------------------------------------------- binary ----
pick_binary() {
  if [[ -n "${RAPROUTER_BIN:-}" ]]; then
    BIN="$RAPROUTER_BIN"
  elif [[ -x "$REPO/target/release/raprouter" ]]; then
    BIN="$REPO/target/release/raprouter"
  elif [[ -x "$BENCH_TARGET_DIR/release/raprouter" ]]; then
    BIN="$BENCH_TARGET_DIR/release/raprouter"
  else
    log "release binary missing; building with CARGO_TARGET_DIR=$BENCH_TARGET_DIR"
    local start
    start=$(date +%s)
    CARGO_TARGET_DIR="$BENCH_TARGET_DIR" cargo build --release -p server --bin raprouter \
      >"$OUT/logs/build.log" 2>&1
    log "build took $(( $(date +%s) - start ))s"
    BIN="$BENCH_TARGET_DIR/release/raprouter"
  fi
  [[ -x "$BIN" ]] || { log "binary not executable: $BIN"; exit 1; }
}
pick_binary

# ----------------------------------------------------------- helpers -------
http_status() { # url -> status code or 000
  python3 - "$1" <<'PY'
import sys, urllib.request, urllib.error
url = sys.argv[1]
try:
    with urllib.request.urlopen(url, timeout=1) as r:
        print(r.status)
except urllib.error.HTTPError as e:
    print(e.code)
except Exception:
    print("000")
PY
}

wait_health() { # url timeout_s
  local url="$1" deadline=$(( $(date +%s) + ${2:-30} ))
  while (( $(date +%s) < deadline )); do
    if [[ "$(http_status "$url")" == "200" ]]; then
      return 0
    fi
    sleep 0.1
  done
  return 1
}

gateway_env() {
  export RAPROUTER_HOME="$REPO"
  export RAPROUTER_STATE_DIR="$STATE"
  export RAPROUTER_HOST="127.0.0.1"
  export RAPROUTER_PORT="$GW_PORT"
  export RAPROUTER_ALLOW_PRIVATE_UPSTREAM=1
}

# ------------------------------------------------------------ gateway init -
gateway_env
log "state dir: $STATE"
"$BIN" >"$OUT/logs/gateway-init.log" 2>&1 &
GW_PID=$!
if ! wait_health "http://127.0.0.1:$GW_PORT/health" 30; then
  log "gateway failed to start; log tail:"
  tail -n 40 "$OUT/logs/gateway-init.log" >&2 || true
  exit 1
fi
kill -TERM "$GW_PID" 2>/dev/null || true
wait "$GW_PID" 2>/dev/null || true
GW_PID=""

python3 "$BENCH/seed_db.py" \
  --db "$STATE/data.db" \
  --base-url "http://127.0.0.1:$MOCK_PORT" \
  --api-key "$API_KEY" \
  --provider-name "$PROVIDER" \
  --model "$MODEL" \
  --alias "$MODEL" \
  --price

# ------------------------------------------------------------ start stack ---
python3 "$BENCH/mock_upstream.py" \
  --port "$MOCK_PORT" \
  --latency-ms "$MOCK_LATENCY_MS" \
  --ttft-ms "$TTFT_MS" \
  --chunks "$CHUNKS" \
  --chunk-delay-ms "$CHUNK_DELAY_MS" \
  >"$OUT/logs/mock.log" 2>&1 &
MOCK_PID=$!
if ! wait_health "http://127.0.0.1:$MOCK_PORT/healthz" 15; then
  log "mock upstream failed to start"
  exit 1
fi

gateway_env
"$BIN" >"$OUT/logs/gateway.log" 2>&1 &
GW_PID=$!
if ! wait_health "http://127.0.0.1:$GW_PORT/health" 30; then
  log "gateway failed to start; log tail:"
  tail -n 60 "$OUT/logs/gateway.log" >&2 || true
  exit 1
fi
log "gateway up on 127.0.0.1:$GW_PORT, mock on 127.0.0.1:$MOCK_PORT"

# ------------------------------------------------------------- scenarios ----
run_loadgen() { # name url [extra args...]
  local name="$1" url="$2"
  shift 2
  log "loadgen: $name"
  python3 "$BENCH/loadgen.py" \
    --url "$url" \
    --name "$name" \
    --concurrency "$CONCURRENCY" \
    --duration "$DURATION" \
    --warmup "$WARMUP" \
    --output "$OUT/$name.json" \
    "$@" >/dev/null
}

run_loadgen gateway-nonstream "http://127.0.0.1:$GW_PORT/v1/chat/completions" \
  --api-key "$API_KEY" --model "$TARGET_MODEL" --tag bench-nonstream
run_loadgen direct-nonstream "http://127.0.0.1:$MOCK_PORT/v1/chat/completions" \
  --model "$MODEL"
run_loadgen gateway-stream "http://127.0.0.1:$GW_PORT/v1/chat/completions" \
  --api-key "$API_KEY" --model "$TARGET_MODEL" --stream --tag bench-stream
run_loadgen direct-stream "http://127.0.0.1:$MOCK_PORT/v1/chat/completions" \
  --model "$MODEL" --stream

# ------------------------------------------------------------ throughput ----
# Restart the mock with zero latency so the throughput test measures gateway
# capacity instead of the mock's own added delay.
if [[ "$THROUGHPUT" == "1" ]]; then
  kill -TERM "$MOCK_PID" 2>/dev/null || true
  wait "$MOCK_PID" 2>/dev/null || true
  python3 "$BENCH/mock_upstream.py" \
    --port "$MOCK_PORT" \
    --latency-ms 0 \
    --ttft-ms 0 \
    --chunks "$CHUNKS" \
    --chunk-delay-ms 0 \
    >"$OUT/logs/mock-throughput.log" 2>&1 &
  MOCK_PID=$!
  if ! wait_health "http://127.0.0.1:$MOCK_PORT/healthz" 15; then
    log "mock upstream failed to restart for throughput test"
    exit 1
  fi
  log "throughput: concurrency=$TP_CONCURRENCY, mock latency 0"
  run_loadgen gateway-throughput "http://127.0.0.1:$GW_PORT/v1/chat/completions" \
    --api-key "$API_KEY" --model "$TARGET_MODEL" --concurrency "$TP_CONCURRENCY" \
    --tag bench-throughput
  run_loadgen direct-throughput "http://127.0.0.1:$MOCK_PORT/v1/chat/completions" \
    --model "$MODEL" --concurrency "$TP_CONCURRENCY"
fi

# ------------------------------------------------------------- resources ----
if [[ "$SKIP_MEASURE" != "1" ]]; then
  log "static/resource measurements"
  # Free the benchmark ports/state before measure.py starts its own stack.
  kill -TERM "$GW_PID" "$MOCK_PID" 2>/dev/null || true
  wait "$GW_PID" 2>/dev/null || true
  wait "$MOCK_PID" 2>/dev/null || true
  GW_PID=""; MOCK_PID=""
  python3 "$BENCH/measure.py" \
    --bin "$BIN" \
    --outdir "$OUT" \
    --streams "$STREAMS" \
    --requests "$DB_REQUESTS" \
    --cold-repeats "$COLD_REPEATS" \
    >/dev/null
fi

python3 "$BENCH/report.py" --dir "$OUT" >/dev/null
log "results: $OUT/report.md ($OUT/report.json)"

# Leave the benchmark stack stopped even before the trap runs.
if [[ -n "$GW_PID" ]]; then kill -TERM "$GW_PID" 2>/dev/null || true; fi
if [[ -n "$MOCK_PID" ]]; then kill -TERM "$MOCK_PID" 2>/dev/null || true; fi
GW_PID=""; MOCK_PID=""

cat "$OUT/report.md"
