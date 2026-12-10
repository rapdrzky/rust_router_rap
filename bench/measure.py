#!/usr/bin/env python3
"""Static + resource measurements for RapRouter on the current machine.

Measures, against a freshly seeded temporary SQLite database:
  * release binary size
  * cold start: spawn -> GET /health returns 200 (fresh state dir and reused DB)
  * idle RSS of the gateway
  * RSS while N (default 500) SSE streams are in flight through the gateway
  * database growth after N non-streaming requests (main db + WAL), plus
    usage_logs row count and accumulated cost column

Everything runs under /tmp; the gateway and mock are stopped on exit.
Emits bench/out/measure.json and bench/out/measure.md.
"""
import argparse
import asyncio
import json
import os
import shutil
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent
sys.path.insert(0, str(HERE))
import seed_db  # noqa: E402

API_KEY = "sk-bench-0123456789abcdef"
PROVIDER = "mockup"
MODEL = "bench-model"


def log(msg):
    print(f"[measure] {msg}", file=sys.stderr, flush=True)


def proc_rss_kb(pid):
    try:
        with open(f"/proc/{pid}/status", encoding="utf-8") as fh:
            for line in fh:
                if line.startswith("VmRSS:"):
                    return int(line.split()[1])
    except OSError:
        return None
    return None


def proc_hwm_kb(pid):
    try:
        with open(f"/proc/{pid}/status", encoding="utf-8") as fh:
            for line in fh:
                if line.startswith("VmHWM:"):
                    return int(line.split()[1])
    except OSError:
        return None
    return None


def http_ok(url, timeout=0.5):
    try:
        with urllib.request.urlopen(url, timeout=timeout) as resp:
            return resp.status == 200
    except Exception:
        return False


class Stack:
    """Owns the mock + gateway subprocesses for one measurement session."""

    def __init__(self, binary, state_dir, port, mock_port, mock_args, log_dir):
        self.binary = binary
        self.state_dir = Path(state_dir)
        self.port = port
        self.mock_port = mock_port
        self.mock_args = mock_args
        self.log_dir = Path(log_dir)
        self.mock = None
        self.gateway = None
        self.gateway_start_s = None

    @property
    def health_url(self):
        return f"http://127.0.0.1:{self.port}/health"

    @property
    def base_url(self):
        return f"http://127.0.0.1:{self.mock_port}"

    def start_mock(self):
        self.log_dir.mkdir(parents=True, exist_ok=True)
        out = open(self.log_dir / "mock.log", "w")
        self.mock = subprocess.Popen(
            [sys.executable, str(HERE / "mock_upstream.py"), "--port", str(self.mock_port)]
            + self.mock_args,
            stdout=out,
            stderr=subprocess.STDOUT,
        )
        deadline = time.time() + 10
        while time.time() < deadline:
            if http_ok(f"{self.base_url}/healthz"):
                return
            time.sleep(0.05)
        raise RuntimeError("mock upstream did not become healthy")

    def start_gateway(self, timeout=60.0):
        self.log_dir.mkdir(parents=True, exist_ok=True)
        out = open(self.log_dir / "gateway.log", "w")
        env = os.environ.copy()
        env.update(
            {
                "RAPROUTER_HOME": str(REPO),
                "RAPROUTER_STATE_DIR": str(self.state_dir),
                "RAPROUTER_HOST": "127.0.0.1",
                "RAPROUTER_PORT": str(self.port),
                "RAPROUTER_ALLOW_PRIVATE_UPSTREAM": "1",
                "RAPROUTER_JSON_LOGS": "1",
            }
        )
        t0 = time.perf_counter()
        self.gateway = subprocess.Popen(
            [str(self.binary)], stdout=out, stderr=subprocess.STDOUT, env=env
        )
        while time.perf_counter() - t0 < timeout:
            if self.gateway.poll() is not None:
                raise RuntimeError(
                    f"gateway exited during startup (code {self.gateway.returncode}); "
                    f"see {self.log_dir / 'gateway.log'}"
                )
            if http_ok(self.health_url):
                self.gateway_start_s = time.perf_counter() - t0
                return self.gateway_start_s
            time.sleep(0.01)
        raise RuntimeError("gateway /health did not return 200 in time")

    def seed(self):
        seed_db.seed(
            str(self.state_dir / "data.db"),
            self.base_url,
            API_KEY,
            PROVIDER,
            MODEL,
            MODEL,
            price=True,
        )

    def _stop_one(self, proc, name):
        if proc is None or proc.poll() is not None:
            return
        proc.send_signal(signal.SIGTERM)
        try:
            proc.wait(timeout=8)
        except subprocess.TimeoutExpired:
            proc.kill()
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                log(f"{name} refused to die")

    def stop_gateway(self):
        self._stop_one(self.gateway, "gateway")
        self.gateway = None

    def stop(self):
        self.stop_gateway()
        self._stop_one(self.mock, "mock")
        self.mock = None


def cold_start_once(binary, port, mock_port, mock_args, root, fresh):
    state = Path(tempfile.mkdtemp(prefix="rr-cold-", dir=root))
    stack = Stack(binary, state, port, mock_port, mock_args, state)
    stack.start_mock()
    try:
        if not fresh:
            # initialize schema + secrets once, seed, then time a warm boot
            stack.start_gateway()
            stack.stop_gateway()
            seed_db.seed(
                str(state / "data.db"),
                stack.base_url,
                API_KEY,
                PROVIDER,
                MODEL,
                MODEL,
            )
        elapsed = stack.start_gateway()
        time.sleep(0.2)
        rss = proc_rss_kb(stack.gateway.pid)
        return elapsed, rss
    finally:
        stack.stop()
        shutil.rmtree(state, ignore_errors=True)


async def hold_streams(host, port, count, batch=100, timeout=30.0):
    """Open `count` SSE requests through the gateway and hold them open.

    Returns (writers, failures). All connections are closed by the caller.
    """
    req_headers = (
        f"POST /v1/chat/completions HTTP/1.1\r\n"
        f"Host: {host}:{port}\r\n"
        "Content-Type: application/json\r\n"
        "Accept: text/event-stream\r\n"
        "Authorization: Bearer {key}\r\n"
        "X-No-Cache: 1\r\n"
        "Connection: keep-alive\r\n"
        "Content-Length: {len}\r\n\r\n"
    )
    payload = json.dumps(
        {
            "model": f"{PROVIDER}/{MODEL}",
            "messages": [{"role": "user", "content": "hold"}],
            "stream": True,
        }
    ).encode()

    writers = []
    failures = 0

    async def one(i):
        nonlocal failures
        try:
            reader, writer = await asyncio.open_connection(host, port, limit=1 << 20)
            head = req_headers.format(key=API_KEY, len=len(payload)).encode() + payload
            writer.write(head)
            await writer.drain()
            status_line = await asyncio.wait_for(reader.readuntil(b"\r\n"), timeout=timeout)
            if b"200" not in status_line:
                failures += 1
                writer.close()
                return None
            # wait for the response headers, then the first forwarded SSE bytes
            await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), timeout=timeout)
            await asyncio.wait_for(reader.read(4096), timeout=timeout)
            return writer
        except Exception:
            failures += 1
            return None

    for start in range(0, count, batch):
        chunk = await asyncio.gather(
            *(one(i) for i in range(start, min(start + batch, count)))
        )
        writers.extend(w for w in chunk if w is not None)
    return writers, failures


async def measure_streams(gateway_pid, host, port, count):
    t0 = time.perf_counter()
    writers, failures = await hold_streams(host, port, count)
    opened = len(writers)
    await asyncio.sleep(2.0)  # steady state: every stream has fired its first chunk
    rss = proc_rss_kb(gateway_pid)
    hwm = proc_hwm_kb(gateway_pid)
    elapsed = time.perf_counter() - t0
    for w in writers:
        try:
            w.close()
        except Exception:
            pass
    await asyncio.sleep(0.5)
    return {
        "requested": count,
        "opened": opened,
        "failures": failures,
        "rss_kb": rss,
        "rss_hwm_kb": hwm,
        "wall_s": round(elapsed, 2),
    }


def db_stats(db_path):
    path = Path(db_path)
    total = 0
    parts = {}
    for suffix in ("", "-wal", "-shm"):
        p = Path(str(path) + suffix)
        if p.exists():
            size = p.stat().st_size
            parts[p.name] = size
            total += size
    rows = None
    cost = None
    try:
        conn = sqlite3.connect(f"file:{path}?mode=ro", uri=True, timeout=5)
        rows = conn.execute("SELECT COUNT(*) FROM usage_logs").fetchone()[0]
        cost = conn.execute("SELECT COALESCE(SUM(cost_micro_usd),0) FROM usage_logs").fetchone()[0]
        conn.close()
    except sqlite3.Error as exc:
        log(f"db read failed: {exc}")
    return {"bytes": total, "parts": parts, "usage_log_rows": rows, "cost_micro_usd": cost}


def run_burst(port, requests, concurrency, stream, out_path):
    cmd = [
        sys.executable,
        str(HERE / "loadgen.py"),
        "--url",
        f"http://127.0.0.1:{port}/v1/chat/completions",
        "--api-key",
        API_KEY,
        "--model",
        f"{PROVIDER}/{MODEL}",
        "--concurrency",
        str(concurrency),
        "--requests",
        str(requests),
        "--duration",
        "600",
        "--warmup",
        "0",
        "--name",
        "db-burst",
        "--output",
        str(out_path),
    ]
    if stream:
        cmd.append("--stream")
    result = subprocess.run(cmd, capture_output=True, text=True)
    if result.returncode != 0:
        log(f"loadgen failed: {result.stderr[-2000:]}")
    try:
        return json.loads(Path(out_path).read_text())
    except Exception:
        return {"error": "loadgen produced no json", "stderr": result.stderr[-2000:]}


def markdown(report):
    lines = []
    lines.append("## Static measurements\n")
    lines.append("| Metric | Value |")
    lines.append("|---|---|")
    lines.append(f"| Binary size (release profile, strip=true) | {report['binary_bytes'] / 1048576:.2f} MiB |")
    cs = report["cold_start"]
    lines.append(
        f"| Cold start, fresh DB, median of {len(cs['fresh_ms'])} | {cs['fresh_median_ms']:.0f} ms |"
    )
    lines.append(
        f"| Cold start, existing DB, median of {len(cs['warm_ms'])} | {cs['warm_median_ms']:.0f} ms |"
    )
    lines.append(f"| Idle RSS | {report['rss_idle_kb'] / 1024:.1f} MiB |")
    st = report["streams"]
    lines.append(
        f"| RSS with {st['opened']}/{st['requested']} live SSE streams | {st['rss_kb'] / 1024:.1f} MiB "
        f"(peak {st['rss_hwm_kb'] / 1024:.1f} MiB) |"
    )
    db = report["db"]
    lines.append(
        f"| DB after {db['requests']} non-stream requests | {db['after']['bytes'] / 1024:.0f} KiB "
        f"({db['bytes_per_request']:.0f} B/request) |"
    )
    lines.append(
        f"| usage_logs rows / cost added by burst | {db.get('usage_log_rows_delta')} rows / "
        f"{db.get('cost_micro_usd_delta')} micro-USD |"
    )
    return "\n".join(lines) + "\n"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", default=None)
    ap.add_argument("--port", type=int, default=28950)
    ap.add_argument("--mock-port", type=int, default=28951)
    ap.add_argument("--streams", type=int, default=500)
    ap.add_argument("--requests", type=int, default=2000)
    ap.add_argument("--burst-concurrency", type=int, default=32)
    ap.add_argument("--cold-repeats", type=int, default=3)
    ap.add_argument("--outdir", default=str(HERE / "out"))
    args = ap.parse_args()

    binary = args.bin or os.environ.get("RAPROUTER_BIN")
    if not binary:
        for candidate in (
            REPO / "target" / "release" / "raprouter",
            Path("/tmp/rr-bench-target/release/raprouter"),
        ):
            if candidate.exists():
                binary = str(candidate)
                break
    if not binary or not Path(binary).exists():
        raise SystemExit("release binary not found; pass --bin or set RAPROUTER_BIN")
    binary = str(Path(binary).resolve())
    outdir = Path(args.outdir)
    outdir.mkdir(parents=True, exist_ok=True)
    log_dir = outdir / "logs"
    root = Path(tempfile.mkdtemp(prefix="rr-measure-", dir="/tmp"))

    import resource

    soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    fd_cap = soft
    streams_target = args.streams
    if fd_cap < streams_target + 200:
        streams_target = max(1, fd_cap - 200)
        log(f"RLIMIT_NOFILE={soft}; capping stream count to {streams_target}")

    report = {
        "machine": {
            "cpu_count": os.cpu_count(),
            "mem_total_kb": int(
                next(
                    line.split()[1]
                    for line in open("/proc/meminfo", encoding="utf-8")
                    if line.startswith("MemTotal:")
                )
            ),
            "python": sys.version.split()[0],
            "rlimit_nofile": soft,
        },
        "binary": binary,
        "binary_bytes": Path(binary).stat().st_size,
    }

    mock_hold_args = [
        "--ttft-ms",
        "20",
        "--chunks",
        "40",
        "--chunk-delay-ms",
        "500",
    ]

    # --- cold start -------------------------------------------------------
    fresh_ms, warm_ms, fresh_rss = [], [], []
    for _ in range(args.cold_repeats):
        try:
            elapsed, rss = cold_start_once(
                binary, args.port, args.mock_port, mock_hold_args, root, fresh=True
            )
            fresh_ms.append(elapsed * 1000)
            if rss:
                fresh_rss.append(rss)
        except Exception as exc:
            log(f"fresh cold start failed: {exc}")
        try:
            elapsed, _ = cold_start_once(
                binary, args.port, args.mock_port, mock_hold_args, root, fresh=False
            )
            warm_ms.append(elapsed * 1000)
        except Exception as exc:
            log(f"warm cold start failed: {exc}")
    report["cold_start"] = {
        "fresh_ms": [round(v, 1) for v in fresh_ms],
        "warm_ms": [round(v, 1) for v in warm_ms],
        "fresh_median_ms": round(sorted(fresh_ms)[len(fresh_ms) // 2], 1) if fresh_ms else None,
        "warm_median_ms": round(sorted(warm_ms)[len(warm_ms) // 2], 1) if warm_ms else None,
    }

    # --- main stack -------------------------------------------------------
    state = Path(tempfile.mkdtemp(prefix="rr-res-", dir=root))
    stack = Stack(binary, state, args.port, args.mock_port, mock_hold_args, log_dir)
    stack.start_mock()
    try:
        # schema init, then seed, then a normal start
        stack.start_gateway()
        stack.stop_gateway()
        stack.seed()
        start_ms = stack.start_gateway()
        time.sleep(1.5)
        report["start_seeded_ms"] = round(start_ms * 1000, 1)
        report["rss_idle_kb"] = proc_rss_kb(stack.gateway.pid)
        report["rss_idle_hwm_kb"] = proc_hwm_kb(stack.gateway.pid)

        # --- live streams -------------------------------------------------
        report["streams"] = asyncio.run(
            measure_streams(stack.gateway.pid, "127.0.0.1", args.port, streams_target)
        )
        time.sleep(1.0)
        report["rss_after_streams_kb"] = proc_rss_kb(stack.gateway.pid)

        # --- DB growth ----------------------------------------------------
        db_path = state / "data.db"
        before = db_stats(db_path)
        burst = run_burst(
            args.port,
            args.requests,
            args.burst_concurrency,
            False,
            outdir / "burst.json",
        )
        time.sleep(3.0)  # let the usage batch writer flush
        after = db_stats(db_path)
        rows_delta = None
        cost_delta = None
        if before.get("usage_log_rows") is not None and after.get("usage_log_rows") is not None:
            rows_delta = after["usage_log_rows"] - before["usage_log_rows"]
        if before.get("cost_micro_usd") is not None and after.get("cost_micro_usd") is not None:
            cost_delta = after["cost_micro_usd"] - before["cost_micro_usd"]
        report["db"] = {
            "requests": args.requests,
            "before": before,
            "after": after,
            "usage_log_rows_delta": rows_delta,
            "cost_micro_usd_delta": cost_delta,
            "delta_bytes": after["bytes"] - before["bytes"],
            "bytes_per_request": round(
                (after["bytes"] - before["bytes"]) / max(args.requests, 1), 2
            ),
            "burst_result": {
                k: burst.get(k)
                for k in ("completed", "rps", "errors", "statuses", "latency_ms")
                if k in burst
            },
        }
    finally:
        stack.stop()
        db_after_stop = db_stats(state / "data.db")
        report["db_after_shutdown"] = db_after_stop
        shutil.rmtree(root, ignore_errors=True)

    (outdir / "measure.json").write_text(json.dumps(report, indent=2) + "\n")
    md = markdown(report)
    (outdir / "measure.md").write_text(md)
    print(md)
    return 0


if __name__ == "__main__":
    sys.exit(main())
