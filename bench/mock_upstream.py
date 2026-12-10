#!/usr/bin/env python3
"""Minimal OpenAI-compatible mock upstream for RapRouter benchmarks.

No third-party dependencies: raw asyncio TCP + HTTP/1.1 (keep-alive) so the
measured latency is dominated by the configured artificial delay, not by the
mock's own overhead.

Endpoints
  POST /v1/chat/completions  -> non-streaming JSON or SSE stream (body `stream`)
  GET  /healthz              -> "ok"
  GET  /stats                -> counters (total requests, rolling RPS, active streams)

Delay model
  non-stream: response is held for --latency-ms before the body is written.
  stream:     first SSE event after --ttft-ms, then --chunks events spaced
              --chunk-delay-ms apart, then a usage chunk and `[DONE]`.

The delay is applied before writing the first byte of the response body, so a
client measuring "time to first token" sees approximately --ttft-ms + gateway
translation overhead.
"""
import argparse
import asyncio
import json
import signal
import sys
import time
import uuid
from collections import deque

STATS = {
    "total": 0,
    "active": 0,
    "errors": 0,
    "started": time.time(),
    "completions": deque(),
}


def log(msg):
    print(f"[mock] {msg}", file=sys.stderr, flush=True)


def now_ms():
    return int(time.time() * 1000)


class HttpError(Exception):
    pass


async def read_request(reader):
    """Read one request; returns (method, path, headers, body) or None on EOF."""
    try:
        head = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), timeout=120)
    except (asyncio.IncompleteReadError, asyncio.TimeoutError, ConnectionError):
        return None
    lines = head.split(b"\r\n")
    if not lines or not lines[0]:
        return None
    try:
        method, target, _version = lines[0].decode("latin-1").split(" ", 2)
    except ValueError:
        return None
    headers = {}
    for raw in lines[1:]:
        if not raw:
            continue
        name, _, value = raw.partition(b":")
        headers[name.strip().lower().decode("latin-1")] = value.strip().decode("latin-1")
    body = b""
    length = int(headers.get("content-length", "0") or 0)
    if length:
        body = await reader.readexactly(length)
    elif headers.get("transfer-encoding", "").lower() == "chunked":
        chunks = []
        while True:
            size_line = await reader.readline()
            size = int(size_line.split(b";")[0].strip() or b"0", 16)
            if size == 0:
                await reader.readline()
                break
            chunks.append(await reader.readexactly(size))
            await reader.readexactly(2)
        body = b"".join(chunks)
    return method, target, headers, body


def response_bytes(status, content_type, body, close=False, extra=None):
    reason = {200: "OK", 400: "Bad Request", 404: "Not Found", 500: "Internal Server Error"}.get(
        status, "OK"
    )
    headers = [
        f"HTTP/1.1 {status} {reason}",
        f"Content-Type: {content_type}",
        f"Content-Length: {len(body)}",
        f"Connection: {'close' if close else 'keep-alive'}",
        f"Date: {time.strftime('%a, %d %b %Y %H:%M:%S GMT', time.gmtime())}",
    ]
    for k, v in (extra or {}).items():
        headers.append(f"{k}: {v}")
    return ("\r\n".join(headers) + "\r\n\r\n").encode("latin-1") + body


def chunk_frame(payload):
    return f"{len(payload):X}\r\n".encode("latin-1") + payload + b"\r\n"


def completion_payload(model, prompt_tokens, completion_tokens, text):
    return {
        "id": "chatcmpl-mock-" + uuid.uuid4().hex[:12],
        "object": "chat.completion",
        "created": now_ms() // 1000,
        "model": model,
        "choices": [
            {
                "index": 0,
                "message": {"role": "assistant", "content": text},
                "finish_reason": "stop",
            }
        ],
        "usage": {
            "prompt_tokens": prompt_tokens,
            "completion_tokens": completion_tokens,
            "total_tokens": prompt_tokens + completion_tokens,
        },
    }


async def handle(reader, writer, cfg):
    try:
        while True:
            req = await read_request(reader)
            if req is None:
                return
            method, target, headers, body = req
            path = target.split("?", 1)[0]
            if method == "GET" and path in ("/healthz", "/health"):
                writer.write(response_bytes(200, "text/plain", b"ok"))
                await writer.drain()
                continue
            if method == "GET" and path == "/stats":
                now = time.time()
                while STATS["completions"] and now - STATS["completions"][0] > 5.0:
                    STATS["completions"].popleft()
                payload = {
                    "total_requests": STATS["total"],
                    "rps_5s": round(len(STATS["completions"]) / 5.0, 2),
                    "active_streams": STATS["active"],
                    "errors": STATS["errors"],
                    "uptime_s": round(now - STATS["started"], 2),
                }
                writer.write(
                    response_bytes(200, "application/json", json.dumps(payload).encode())
                )
                await writer.drain()
                continue
            if method == "POST" and path in ("/v1/chat/completions", "/chat/completions"):
                try:
                    req_json = json.loads(body or b"{}")
                except json.JSONDecodeError:
                    STATS["errors"] += 1
                    writer.write(
                        response_bytes(400, "application/json", b'{"error":"bad json"}')
                    )
                    await writer.drain()
                    continue
                model = str(req_json.get("model", "mock-model"))
                stream = bool(req_json.get("stream"))
                prompt_tokens = int(cfg.prompt_tokens)
                completion_tokens = int(cfg.completion_tokens)
                text = cfg.text
                if stream:
                    STATS["active"] += 1
                    try:
                        await stream_response(
                            writer, cfg, model, prompt_tokens, completion_tokens, text
                        )
                    finally:
                        STATS["active"] -= 1
                else:
                    await asyncio.sleep(cfg.latency_ms / 1000.0)
                    payload = completion_payload(model, prompt_tokens, completion_tokens, text)
                    writer.write(
                        response_bytes(
                            200, "application/json", json.dumps(payload).encode()
                        )
                    )
                    await writer.drain()
                STATS["total"] += 1
                STATS["completions"].append(time.time())
                continue
            writer.write(response_bytes(404, "text/plain", b"not found", close=True))
            await writer.drain()
            return
    except (ConnectionError, asyncio.IncompleteReadError, BrokenPipeError):
        return
    except asyncio.CancelledError:
        raise
    except Exception as exc:  # noqa: BLE001 - benchmark mock keeps serving
        STATS["errors"] += 1
        log(f"handler error: {exc!r}")
    finally:
        try:
            writer.close()
            await writer.wait_closed()
        except Exception:
            pass


async def stream_response(writer, cfg, model, prompt_tokens, completion_tokens, text):
    head = (
        "HTTP/1.1 200 OK\r\n"
        "Content-Type: text/event-stream\r\n"
        "Cache-Control: no-cache\r\n"
        "X-Accel-Buffering: no\r\n"
        "Transfer-Encoding: chunked\r\n"
        "Connection: keep-alive\r\n"
        "\r\n"
    )
    writer.write(head.encode("latin-1"))
    await writer.drain()
    await asyncio.sleep(cfg.ttft_ms / 1000.0)
    chunks = max(1, cfg.chunks)
    piece = max(1, len(text) // chunks)
    sent = 0
    for i in range(chunks):
        if i == chunks - 1:
            segment = text[sent:]
        else:
            segment = text[sent : sent + piece]
        sent += len(segment)
        chunk = {
            "id": "chatcmpl-mock-stream",
            "object": "chat.completion.chunk",
            "created": now_ms() // 1000,
            "model": model,
            "choices": [
                {
                    "index": 0,
                    "delta": {"content": segment} if segment else {},
                    "finish_reason": None,
                }
            ],
        }
        writer.write(chunk_frame(b"data: " + json.dumps(chunk).encode() + b"\n\n"))
        await writer.drain()
        if i != chunks - 1:
            await asyncio.sleep(cfg.chunk_delay_ms / 1000.0)
    final = {
        "id": "chatcmpl-mock-stream",
        "object": "chat.completion.chunk",
        "created": now_ms() // 1000,
        "model": model,
        "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
    }
    writer.write(chunk_frame(b"data: " + json.dumps(final).encode() + b"\n\n"))
    usage = {
        "id": "chatcmpl-mock-stream",
        "object": "chat.completion.chunk",
        "created": now_ms() // 1000,
        "model": model,
        "choices": [],
        "usage": {
            "prompt_tokens": prompt_tokens,
            "completion_tokens": completion_tokens,
            "total_tokens": prompt_tokens + completion_tokens,
        },
    }
    if cfg.usage_chunk:
        writer.write(chunk_frame(b"data: " + json.dumps(usage).encode() + b"\n\n"))
    writer.write(chunk_frame(b"data: [DONE]\n\n"))
    writer.write(b"0\r\n\r\n")
    await writer.drain()


async def main_async(args):
    cfg = argparse.Namespace(
        latency_ms=args.latency_ms,
        ttft_ms=args.ttft_ms,
        chunks=args.chunks,
        chunk_delay_ms=args.chunk_delay_ms,
        prompt_tokens=args.prompt_tokens,
        completion_tokens=args.completion_tokens,
        usage_chunk=not args.no_usage_chunk,
        text=args.text,
    )
    server = await asyncio.start_server(
        lambda r, w: handle(r, w, cfg),
        host=args.host,
        port=args.port,
        backlog=2048,
        limit=1 << 20,
    )
    log(
        f"listening on http://{args.host}:{args.port} "
        f"latency={cfg.latency_ms}ms ttft={cfg.ttft_ms}ms chunks={cfg.chunks} "
        f"chunk_delay={cfg.chunk_delay_ms}ms"
    )
    stop = asyncio.Event()

    def _stop(*_):
        stop.set()

    loop = asyncio.get_running_loop()
    for sig in (signal.SIGINT, signal.SIGTERM):
        try:
            loop.add_signal_handler(sig, _stop)
        except NotImplementedError:
            signal.signal(sig, _stop)
    async with server:
        await stop.wait()
    log("shutting down")


def main():
    ap = argparse.ArgumentParser(description="Mock OpenAI-compatible upstream")
    ap.add_argument("--host", default="127.0.0.1")
    ap.add_argument("--port", type=int, default=28701)
    ap.add_argument("--latency-ms", type=int, default=25, help="fixed delay, non-stream")
    ap.add_argument("--ttft-ms", type=int, default=40, help="delay before first SSE event")
    ap.add_argument("--chunks", type=int, default=10, help="number of content chunks")
    ap.add_argument("--chunk-delay-ms", type=int, default=5, help="delay between chunks")
    ap.add_argument("--prompt-tokens", type=int, default=16)
    ap.add_argument("--completion-tokens", type=int, default=32)
    ap.add_argument("--no-usage-chunk", action="store_true")
    ap.add_argument("--text", default="ok " * 32)
    args = ap.parse_args()
    try:
        asyncio.run(main_async(args))
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
