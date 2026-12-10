#!/usr/bin/env python3
"""Combine loadgen JSON results into one markdown + JSON report.

Overhead per percentile is `gateway percentile - direct mock percentile` for
the same scenario, concurrency, duration, and mock delay. Both runs use the
same load generator and the same keep-alive client, so the difference is the
gateway's added cost (routing, auth lookup, request/response translation,
usage write).
"""
import argparse
import json
import subprocess
import time
from pathlib import Path

PAIRS = [
    ("nonstream", "gateway-nonstream", "direct-nonstream"),
    ("stream", "gateway-stream", "direct-stream"),
    ("throughput (0 ms mock)", "gateway-throughput", "direct-throughput"),
]


def pct(block, name, key):
    if not block:
        return None
    value = block.get(key)
    return value


def load(path):
    try:
        return json.loads(Path(path).read_text())
    except Exception:
        return None


def fmt(value, unit="ms"):
    if value is None:
        return "-"
    return f"{value:.2f} {unit}"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--dir", default=str(Path(__file__).resolve().parent / "out"))
    args = ap.parse_args()
    outdir = Path(args.dir)

    results = {}
    for name in (
        "gateway-nonstream",
        "direct-nonstream",
        "gateway-stream",
        "direct-stream",
        "gateway-throughput",
        "direct-throughput",
    ):
        results[name] = load(outdir / f"{name}.json")

    measure = load(outdir / "measure.json") or {}
    try:
        rev = subprocess.run(
            ["git", "rev-parse", "--short", "HEAD"],
            cwd=Path(__file__).resolve().parent.parent,
            capture_output=True,
            text=True,
            check=False,
        ).stdout.strip()
    except Exception:
        rev = ""

    lines = []
    lines.append("# RapRouter benchmark report\n")
    lines.append(f"- Generated: {time.strftime('%Y-%m-%d %H:%M:%S %Z')}")
    if rev:
        lines.append(f"- Commit: `{rev}`")
    if measure.get("machine"):
        m = measure["machine"]
        lines.append(
            f"- Machine: {m.get('cpu_count')} vCPU, "
            f"{m.get('mem_total_kb', 0) / 1048576:.1f} GiB RAM, Python {m.get('python')}"
        )
    lines.append("")

    # --- throughput / latency -------------------------------------------
    lines.append("## Gateway vs direct mock upstream\n")
    lines.append(
        "| Scenario | Target | Concurrency | RPS | p50 | p95 | p99 | TTFT p50 | TTFT p99 |"
    )
    lines.append("|---|---|---|---|---|---|---|---|---|")
    overhead = {}
    for label, gw_name, direct_name in PAIRS:
        gw = results.get(gw_name) or {}
        direct = results.get(direct_name) or {}
        for tag, res in (("gateway", gw), ("direct", direct)):
            lat = res.get("latency_ms") or {}
            ttft = res.get("ttft_ms") or {}
            if not res:
                lines.append(f"| {label} | {tag} | - | - | - | - | - | - | - |")
                continue
            lines.append(
                f"| {label} | {tag} | {res['config']['concurrency']} | {res['rps']} | "
                f"{fmt(lat.get('p50'))} | {fmt(lat.get('p95'))} | {fmt(lat.get('p99'))} | "
                f"{fmt(ttft.get('p50'))} | {fmt(ttft.get('p99'))} |"
            )
        if gw and direct:
            glat = gw.get("latency_ms") or {}
            dlat = direct.get("latency_ms") or {}
            gttft = gw.get("ttft_ms") or {}
            dttft = direct.get("ttft_ms") or {}
            entry = {}
            for key in ("p50", "p95", "p99", "mean"):
                if glat.get(key) is not None and dlat.get(key) is not None:
                    entry[f"latency_{key}_ms"] = round(glat[key] - dlat[key], 2)
            for key in ("p50", "p95", "p99", "mean"):
                if gttft.get(key) is not None and dttft.get(key) is not None:
                    entry[f"ttft_{key}_ms"] = round(gttft[key] - dttft[key], 2)
            if gw.get("rps") and direct.get("rps"):
                entry["gateway_rps"] = gw["rps"]
                entry["direct_rps"] = direct["rps"]
                entry["rps_ratio"] = round(gw["rps"] / direct["rps"], 3)
            overhead[label] = entry
    lines.append("")
    lines.append("### Overhead (gateway − direct mock, same load)\n")
    lines.append("| Scenario | Δ latency p50 | Δ latency p95 | Δ latency p99 | Δ TTFT p50 | Δ TTFT p99 | RPS ratio |")
    lines.append("|---|---|---|---|---|---|---|")
    for label, _gw, _direct in PAIRS:
        o = overhead.get(label, {})
        lines.append(
            f"| {label} | {fmt(o.get('latency_p50_ms'))} | {fmt(o.get('latency_p95_ms'))} | "
            f"{fmt(o.get('latency_p99_ms'))} | {fmt(o.get('ttft_p50_ms'))} | "
            f"{fmt(o.get('ttft_p99_ms'))} | {o.get('rps_ratio', '-')} |"
        )
    lines.append("")

    # --- static ----------------------------------------------------------
    if measure:
        lines.append((outdir / "measure.md").read_text().strip() + "\n")
        lines.append(
            f"- Binary: `{measure.get('binary')}` "
            f"({measure.get('binary_bytes', 0) / 1048576:.2f} MiB)"
        )
        cs = measure.get("cold_start", {})
        lines.append(
            f"- Cold start medians: fresh DB {cs.get('fresh_median_ms')} ms, "
            f"existing DB {cs.get('warm_median_ms')} ms"
        )
        st = measure.get("streams", {})
        lines.append(
            f"- Streams: opened {st.get('opened')}/{st.get('requested')}, "
            f"RSS {st.get('rss_kb')} kB, peak {st.get('rss_hwm_kb')} kB"
        )
        db = measure.get("db", {})
        lines.append(
            f"- DB growth: {db.get('bytes_per_request')} bytes/request over "
            f"{db.get('requests')} requests "
            f"({db.get('usage_log_rows_delta')} usage rows, "
            f"{db.get('cost_micro_usd_delta')} micro-USD)"
        )
        lines.append("")

    raw = {
        "generated_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "commit": rev,
        "results": results,
        "overhead": overhead,
        "measure": measure,
    }
    (outdir / "report.json").write_text(json.dumps(raw, indent=2) + "\n")
    md = "\n".join(lines)
    (outdir / "report.md").write_text(md + "\n")
    print(md)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
