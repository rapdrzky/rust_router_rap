#!/usr/bin/env python3
"""Closed-loop HTTP/1.1 load generator for RapRouter benchmarks.

Dependency-free asyncio client with keep-alive connections. Each of
`--concurrency` workers owns one connection and issues requests back to back,
so in-flight requests == concurrency and connection setup is excluded after the
first request of each worker (warmup covers it).

Measures:
  * end-to-end latency per request (write -> response body complete)
  * TTFT for streaming (write -> first SSE `data:` event)
  * completed request count, errors, RPS over the measured window
  * p50/p95/p99 (nearest-rank), mean, min, max

Can target the gateway (`--api-key`) or the mock upstream directly for the
baseline run (`--no-auth`). `X-No-Cache: 1` is always sent when `--api-key` is
present so the gateway response cache never short-circuits an upstream call.
"""
import argparse
import asyncio
import json
import math
import socket
import sys
import time

CLIENT_NAME = "bench-loadgen"


def percentile(sorted_values, p):
    if not sorted_values:
        return None
    if p <= 0:
        return sorted_values[0]
    idx = max(0, math.ceil(p / 100.0 * len(sorted_values)) - 1)
    return sorted_values[min(idx, len(sorted_values) - 1)]


def summarize(values, key):
    if not values:
        return {key: None}
    s = sorted(values)
    return {
        f"{key}_ms": {
            "count": len(s),
            "min": round(s[0], 3),
            "mean": round(sum(s) / len(s), 3),
            "p50": round(percentile(s, 50), 3),
            "p95": round(percentile(s, 95), 3),
            "p99": round(percentile(s, 99), 3),
            "p999": round(percentile(s, 99.9), 3),
            "max": round(s[-1], 3),
        }
    }


class Conn:
    def __init__(self, reader, writer):
        self.reader = reader
        self.writer = writer
        self.closed = False

    @classmethod
    async def open(cls, host, port):
        reader, writer = await asyncio.open_connection(host, port, limit=1 << 20)
        sock = writer.get_extra_info("socket")
        if sock is not None:
            try:
                sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            except OSError:
                pass
        return cls(reader, writer)

    def close(self):
        self.closed = True
        try:
            self.writer.close()
        except Exception:
            pass

    async def _read_head(self):
        head = await self.reader.readuntil(b"\r\n\r\n")
        lines = head.split(b"\r\n")
        parts = lines[0].split(b" ", 2)
        status = int(parts[1]) if len(parts) > 1 else 0
        headers = {}
        for raw in lines[1:]:
            if not raw:
                continue
            name, _, value = raw.partition(b":")
            headers[name.strip().lower()] = value.strip()
        return status, headers

    async def _iter_chunks(self):
        while True:
            size_line = await self.reader.readline()
            if not size_line:
                return
            size = int(size_line.split(b";")[0].strip() or b"0", 16)
            if size == 0:
                while True:
                    line = await self.reader.readline()
                    if line in (b"\r\n", b"\n", b""):
                        return
            data = await self.reader.readexactly(size)
            await self.reader.readexactly(2)
            yield data

    async def _read_chunked_all(self):
        total = 0
        async for data in self._iter_chunks():
            total += len(data)
        return total

    async def request(self, path, headers, body, stream, started):
        """Return (status, content_length, ttft_s or None, connection_reusable)."""
        self.writer.write(headers)
        self.writer.write(body)
        await self.writer.drain()
        status, resp_headers = await self._read_head()
        connection = resp_headers.get(b"connection", b"").lower()
        reusable = b"close" not in connection
        chunked = b"chunked" in resp_headers.get(b"transfer-encoding", b"").lower()
        length = int(resp_headers.get(b"content-length", b"0") or 0)
        ttft = None
        if stream:
            saw_data = False
            done = False
            body_len = 0
            if chunked:
                async for data in self._iter_chunks():
                    body_len += len(data)
                    if not saw_data and b"data:" in data:
                        saw_data = True
                        ttft = time.perf_counter() - started
                    if b"[DONE]" in data:
                        done = True
            elif length:
                data = await self.reader.readexactly(length)
                body_len = len(data)
                if b"data:" in data:
                    ttft = time.perf_counter() - started
                done = b"[DONE]" in data
            else:
                while True:
                    data = await self.reader.read(65536)
                    if not data:
                        break
                    body_len += len(data)
                    if not saw_data and b"data:" in data:
                        saw_data = True
                        ttft = time.perf_counter() - started
                    if b"[DONE]" in data:
                        done = True
            return status, body_len, ttft, reusable and done
        if chunked:
            body_len = await self._read_chunked_all()
        elif length:
            await self.reader.readexactly(length)
            body_len = length
        else:
            body_len = len(await self.reader.read())
        return status, body_len, None, reusable


async def run(args):
    host, port, path = args.target
    stream = args.stream
    payload = {
        "model": args.model,
        "messages": [
            {"role": "system", "content": "You are a benchmark target."},
            {"role": "user", "content": args.prompt},
        ],
        "stream": stream,
        "temperature": 0.0,
    }
    if stream:
        payload["stream_options"] = {"include_usage": True}
    body = json.dumps(payload).encode()
    base_headers = [
        f"POST {path} HTTP/1.1",
        f"Host: {host}:{port}",
        "Content-Type: application/json",
        "Accept: " + ("text/event-stream" if stream else "application/json"),
        f"User-Agent: {CLIENT_NAME}",
        f"Content-Length: {len(body)}",
        "Connection: keep-alive",
    ]
    if args.api_key:
        base_headers.append(f"Authorization: Bearer {args.api_key}")
        base_headers.append("X-No-Cache: 1")
    if args.tag:
        base_headers.append(f"X-Raprouter-Tag: {args.tag}")
    header_blob = ("\r\n".join(base_headers) + "\r\n\r\n").encode("latin-1")

    latencies = []
    ttfts = []
    errors = []
    statuses = {}
    completed = 0
    issued = 0
    lock = asyncio.Lock()
    deadline = time.perf_counter() + args.duration + args.warmup
    warmup_end = time.perf_counter() + args.warmup

    async def worker(_wid):
        nonlocal completed, issued
        conn = None
        try:
            while True:
                if time.perf_counter() >= deadline:
                    break
                if args.requests:
                    async with lock:
                        if issued >= args.requests:
                            break
                        issued += 1
                if conn is None or conn.closed:
                    try:
                        conn = await Conn.open(host, port)
                    except OSError as exc:
                        async with lock:
                            errors.append(f"connect: {exc}")
                        await asyncio.sleep(0.05)
                        continue
                t0 = time.perf_counter()
                try:
                    status, _blen, ttft, reusable = await conn.request(
                        path, header_blob, body, stream, t0
                    )
                    t1 = time.perf_counter()
                except (asyncio.IncompleteReadError, ConnectionError, OSError) as exc:
                    if conn:
                        conn.close()
                    conn = None
                    async with lock:
                        errors.append(f"{type(exc).__name__}: {exc}")
                    await asyncio.sleep(0.02)
                    continue
                if not reusable and conn:
                    conn.close()
                    conn = None
                measured = t0 >= warmup_end
                async with lock:
                    statuses[str(status)] = statuses.get(str(status), 0) + 1
                    if status != 200:
                        if len(errors) < 20:
                            errors.append(f"status {status}")
                        continue
                    completed += 1
                    if measured:
                        latencies.append((t1 - t0) * 1000.0)
                        if stream and ttft is not None:
                            ttfts.append(ttft * 1000.0)
        finally:
            if conn:
                conn.close()

    started_at = time.strftime("%Y-%m-%dT%H:%M:%S%z")
    t_start = time.perf_counter()
    await asyncio.gather(*(worker(i) for i in range(args.concurrency)))
    elapsed = time.perf_counter() - t_start

    measured_span = max(elapsed - args.warmup, 0.001)
    result = {
        "scenario": args.name,
        "target": f"http://{host}:{port}{path}",
        "config": {
            "concurrency": args.concurrency,
            "duration_s": args.duration,
            "warmup_s": args.warmup,
            "stream": stream,
            "model": args.model,
            "requests_limit": args.requests,
        },
        "started_at": started_at,
        "elapsed_s": round(elapsed, 3),
        "measured_window_s": round(measured_span, 3),
        "completed": len(latencies),
        "total_ok": completed,
        "rps": round(len(latencies) / measured_span, 2),
        "statuses": statuses,
        "errors": len(errors),
        "error_samples": errors[:10],
    }
    result.update(summarize(latencies, "latency"))
    if stream:
        result.update(summarize(ttfts, "ttft"))
    return result


def parse_target(raw):
    if not raw.startswith("http://"):
        raise SystemExit(f"only http:// targets supported, got {raw}")
    rest = raw[len("http://") :]
    hostport, _, path = rest.partition("/")
    if ":" in hostport:
        host, port_s = hostport.rsplit(":", 1)
        port = int(port_s)
    else:
        host, port = hostport, 80
    return host, port, "/" + path if path else "/"


def main():
    ap = argparse.ArgumentParser(description="RapRouter benchmark load generator")
    ap.add_argument(
        "--url",
        required=True,
        help="full endpoint URL, e.g. http://127.0.0.1:28900/v1/chat/completions",
    )
    ap.add_argument("--api-key", default=None, help="bearer token; omit for direct mock target")
    ap.add_argument("--model", default="mock/bench-model")
    ap.add_argument("--concurrency", type=int, default=8)
    ap.add_argument("--duration", type=float, default=10.0, help="measured seconds")
    ap.add_argument("--warmup", type=float, default=2.0)
    ap.add_argument("--requests", type=int, default=0, help="stop after N successful requests")
    ap.add_argument("--stream", action="store_true")
    ap.add_argument("--prompt", default="benchmark request")
    ap.add_argument("--tag", default="bench")
    ap.add_argument("--name", default="run")
    ap.add_argument("--output", default=None)
    args = ap.parse_args()
    args.target = parse_target(args.url)
    try:
        result = asyncio.run(run(args))
    except KeyboardInterrupt:
        return 130
    text = json.dumps(result, indent=2)
    if args.output:
        with open(args.output, "w", encoding="utf-8") as fh:
            fh.write(text + "\n")
    print(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
