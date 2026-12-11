#!/usr/bin/env bash
# End-to-end harness: build what the gateway serves, boot an isolated instance,
# run Playwright against it, then tear the process down.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PORT="${E2E_PORT:-20228}"
STATE="${E2E_STATE_DIR:-/tmp/rr-e2e}"
STATIC="$ROOT/out/static/index.html"
BIN="$ROOT/target/debug/raprouter"
PASSWORD="${E2E_OWNER_PASSWORD:-e2e-owner-password}"

cd "$ROOT"

if [ ! -f "$STATIC" ]; then
  echo "[e2e] building dashboard and landing into out/static"
  npm run build
fi

echo "[e2e] building raprouter (no test-support features)"
cargo build -p server --bin raprouter

rm -rf "$STATE"
mkdir -p "$STATE/state"

# Store a verifier, never the plaintext, in RR_DASHBOARD_PASSWORD.
VERIFIER="$(printf '%s' "$PASSWORD" | "$BIN" --hash-dashboard-password)"
if [ -z "$VERIFIER" ]; then
  echo "[e2e] failed to hash the dashboard password" >&2
  exit 1
fi

export RAPROUTER_HOST=127.0.0.1
export RAPROUTER_PORT="$PORT"
export RAPROUTER_HOME="$ROOT/out"
export RAPROUTER_STATE_DIR="$STATE/state"
export RR_DASHBOARD_PASSWORD="$VERIFIER"
export E2E_BASE_URL="http://127.0.0.1:$PORT"
export E2E_OUTPUT_DIR="$STATE/test-results"

echo "[e2e] starting raprouter on $E2E_BASE_URL"
"$BIN" >"$STATE/server.log" 2>&1 &
SERVER_PID=$!

cleanup() {
  if kill -0 "$SERVER_PID" 2>/dev/null; then
    kill "$SERVER_PID" 2>/dev/null || true
    for _ in $(seq 1 50); do
      kill -0 "$SERVER_PID" 2>/dev/null || break
      sleep 0.1
    done
    kill -9 "$SERVER_PID" 2>/dev/null || true
  fi
}
trap cleanup EXIT INT TERM

echo "[e2e] waiting for /health"
ready=0
for _ in $(seq 1 100); do
  if curl -fsS "http://127.0.0.1:$PORT/health" >/dev/null 2>&1; then
    ready=1
    break
  fi
  if ! kill -0 "$SERVER_PID" 2>/dev/null; then
    break
  fi
  sleep 0.2
done

if [ "$ready" -ne 1 ]; then
  echo "[e2e] server did not become healthy; log follows" >&2
  cat "$STATE/server.log" >&2 || true
  exit 1
fi

echo "[e2e] running Playwright"
npx --no-install playwright test --config e2e/playwright.config.ts "$@"
