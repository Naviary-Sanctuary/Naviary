"""Measure CPU time at peak GC pauses in fresh, verbose Naviary graph processes."""
import argparse
import json
import math
import os
from pathlib import Path
import subprocess

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("graph", type=Path, help="compiled graph/main.navi executable")
parser.add_argument("--mib", type=int, nargs="+", default=[100, 1024])
args = parser.parse_args()
if any(size < 1 or size > 8192 for size in args.mib):
    parser.error("payload sizes must be 1..8192 MiB")

pause_paths = {
    "assist-phase-changed", "sweep-assist", "mark-assist", "mark-assist-handshake",
    "safepoint-no-work", "safepoint-major-start", "safepoint-minor", "minor-to-major",
    "safepoint-mark-handshake", "request-major-start", "request-already-active",
    "collect-mark-finish-rescan", "collect-mark-finish", "collect-major-start", "collect-minor",
}
graph = args.graph.resolve(strict=True)
for size in args.mib:
    for mode in ("scheduled", "forced", "collect-live", "collect-half"):
        env = {**os.environ, "NAVIARY_GC_VERBOSE": "1", "NAVIARY_GC_THRESHOLD": "1M",
               "NAVIARY_BENCH_MIB": str(size), "NAVIARY_BENCH_MODE": mode}
        run = subprocess.run([str(graph)], env=env, text=True, capture_output=True, check=True)
        output, = run.stdout.splitlines()
        summary, = (line for line in run.stderr.splitlines() if line.startswith("Naviary GC: "))
        app_fields = output.split()
        gc_fields = summary.removeprefix("Naviary GC: ").split()
        app = dict(field.split("=", 1) for field in app_fields)
        gc = dict(field.split("=", 1) for field in gc_fields)
        if len(app) != len(app_fields) or len(gc) != len(gc_fields):
            raise SystemExit(f"Duplicate diagnostic field: {output} / {summary}")

        nodes = size * 256
        if mode in ("collect-live", "collect-half"):
            expected = nodes if mode == "collect-live" else nodes // 2
            reclaimed = int(app["reclaimed_bytes"])
            valid = int(app["retained"]) == expected and reclaimed >= (expected * 4096 if mode == "collect-half" else 0)
        else:
            expected = nodes * 4
            valid = (int(app["operations"]) == expected and int(app["timed_minor"]) >= 0
                     and int(app["timed_major"]) >= (1 if mode == "forced" else 0))
        if (not valid or app["mode"] != mode or int(app["payload_MiB"]) != size
                or int(app["checksum"]) != expected * 4096 or int(app["elapsed_ns"]) <= 0
                or int(gc["live_bytes"]) != 0):
            raise SystemExit(f"Invalid diagnostic graph result: {output} / {summary}")
        if gc.get("path_at_max_pause_cpu") not in pause_paths:
            raise SystemExit(f"Unknown GC path for the measured graph: {summary}")
        for wall, cpu in (("max_pause_us", "cpu_at_worst_pause_us"),
                          ("wall_at_max_pause_cpu_us", "max_pause_cpu_us"),
                          ("max_mark_start_us", "cpu_at_worst_mark_start_us"),
                          ("max_mark_end_us", "cpu_at_worst_mark_end_us")):
            values = (float(gc[wall]), float(gc[cpu]))
            if not all(math.isfinite(value) and value >= 0 for value in values):
                raise SystemExit(f"Invalid diagnostic clock values: {summary}")
        print("GRAPH DIAGNOSTIC " + json.dumps({"graph": app, "gc": gc}), flush=True)
