"""Compare fixed mutator workloads and synchronous full GC in fresh native processes."""
import argparse
from decimal import Decimal, InvalidOperation
import os
from pathlib import Path
import platform
import statistics
import subprocess
import tempfile

here = Path(__file__).resolve().parent
runtime = here.parents[1] / "runtime"
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--collector", action="store_true", help="time one complete GC with all or half of the graph live")
parser.add_argument("--source", type=Path, metavar="NAVIARY", help="also compile and run main.navi with this compiler")
parser.add_argument("--check-goals", action="store_true", help="fail if the measured Naviary source graph misses a roadmap pause or throughput goal")
parser.add_argument("--go-binary", type=Path, help="run a prebuilt main.go for the measurement host")
parser.add_argument("--mib", type=int, nargs="+", default=[100, 1024], help="payload sizes in MiB")
parser.add_argument("--trials", type=int, default=3, help="fresh processes per mode and implementation")
options = parser.parse_args()
if options.check_goals and not options.source:
    parser.error("--check-goals requires --source NAVIARY")
if options.trials < 1 or any(mib < 1 or mib > 8192 for mib in options.mib):
    parser.error("trials must be positive and payload sizes must be 1..8192 MiB")
environment = {**os.environ, "GOMAXPROCS": "2", "GOGC": "100", "NAVIARY_GC_THRESHOLD": "1M"}
with tempfile.TemporaryDirectory() as tmp:
    extension = ".exe" if os.name == "nt" else ""
    programs = {"Naviary": Path(tmp) / ("naviary" + extension), "Go": Path(tmp) / ("go" + extension)}
    subprocess.run([os.environ.get("CLANG", "clang"), "-std=c11", "-O2", "-pthread",
                    runtime / "heap_bench.c", runtime / "naviary.c", "-lm", "-o", programs["Naviary"]], check=True)
    if options.go_binary:
        programs["Go"] = options.go_binary.resolve(strict=True)
    else:
        subprocess.run(["go", "build", "-o", programs["Go"], here / "main.go"], check=True)
    if options.source:
        programs["Naviary source"] = Path(tmp) / ("source" + extension)
        subprocess.run([options.source.resolve(), "build", here / "main.navi", "--link", here / "metrics.c",
                        "-o", programs["Naviary source"]], check=True)
    modes = ["collect-live", "collect-half"] if options.collector else ["deferred", "scheduled", "forced"]
    samples = {}
    host = f"{platform.system()}-{platform.machine()}"
    limits = {"max_pause_us": 500, "max_mark_start_us": 100, "max_mark_end_us": 100}
    peaks = {}
    failures = []
    invalid = []
    for trial in range(options.trials):
        offset = trial % len(modes)
        for mib in options.mib:
            for mode in modes[offset:] + modes[:offset]:
                for name in (list(programs) if trial % 2 == 0 else reversed(programs)):
                    run = f"platform={host} payload_MiB={mib} mode={mode} round={trial + 1}"
                    metrics = {}
                    try:
                        raw = subprocess.check_output([programs[name], str(mib), mode],
                            env={**environment, "NAVIARY_BENCH_MIB": str(mib), "NAVIARY_BENCH_MODE": mode}, text=True)
                        print(f"round={trial + 1} impl={name} {' '.join(raw.split())}", flush=True)
                        values = dict(word.split("=", 1) for word in raw.split() if "=" in word)
                        if values["mode"] != mode or int(values["payload_MiB"]) != mib:
                            raise ValueError("reported mode or payload size differs from request")
                        if options.collector:
                            count = mib * 256 // (2 if mode == "collect-half" else 1)
                            work = "retained"
                            reclaimed = int(values["reclaimed_bytes"])
                            if mode == "collect-half" and reclaimed < count * 4096:
                                raise ValueError(f"reclaimed_bytes={reclaimed}, expected >= {count * 4096}")
                        else:
                            count = mib * 1024
                            work = "operations"
                            major = int(values["cycles" if name == "Go" else "timed_major"])
                            minor = 0 if name == "Go" else int(values["timed_minor"])
                            if (min(major, minor) < 0 or (mode == "forced" and major == 0)
                                    or (mode == "deferred" and (major or minor))):
                                raise ValueError(f"unexpected collection counts (major={major}, minor={minor})")
                        for field, expected in ((work, count), ("checksum", count * 4096)):
                            if int(values[field]) != expected:
                                raise ValueError(f"{field}={values[field]}, expected {expected}")
                        elapsed = Decimal(values["elapsed_ms"])
                        if options.check_goals and name == "Naviary source":
                            elapsed = Decimal(int(values["elapsed_ns"])) / 1_000_000
                            metrics = {metric: Decimal(values[metric]) for metric in limits}
                            for metric, value in metrics.items():
                                if not value.is_finite() or value < 0:
                                    raise ValueError(f"invalid {metric}={value}")
                            metrics["elapsed_ms"] = elapsed
                        if not elapsed.is_finite() or elapsed <= 0:
                            raise ValueError(f"invalid elapsed_ms={elapsed}")
                    except (subprocess.CalledProcessError, KeyError, ValueError, InvalidOperation) as error:
                        invalid.append(f"ERROR {run} impl={name} invalid sample: {error}")
                        continue
                    for metric, value in metrics.items():
                        if metric not in peaks or value > peaks[metric][0]:
                            peaks[metric] = (value, run)
                        if metric in limits and value >= limits[metric]:
                            failures.append(f"{run} {metric}={value:.3f} required < {limits[metric]}")
                    samples.setdefault((mib, name, mode), []).append(elapsed)
    if invalid:
        print(*invalid, sep="\n", flush=True)
        for reason in failures:
            print(f"FAIL {reason}")
        raise SystemExit(2)
    for mib in options.mib:
        if options.collector:
            for mode in modes:
                go = statistics.median(samples[mib, "Go", mode])
                for name in programs:
                    if name != "Go":
                        navi = statistics.median(samples[mib, name, mode])
                        print(f"{mib} MiB {mode}: {name} {navi:.3f} ms, Go {go:.3f} ms, ratio {navi/go:.2f}x")
        else:
            for name in programs:
                baseline = statistics.median(samples[mib, name, "deferred"])
                for mode in ("scheduled", "forced"):
                    measured = statistics.median(samples[mib, name, mode])
                    print(f"{name} {mib} MiB {mode}: {measured:.3f} ms vs {baseline:.3f} ms deferred, "
                          f"{(measured / baseline - 1) * 100:+.1f}% elapsed time")
            if options.check_goals:
                baseline = statistics.median(samples[mib, "Naviary source", "deferred"])
                for mode in modes:
                    measured = statistics.median(samples[mib, "Naviary source", mode])
                    go = statistics.median(samples[mib, "Go", mode])
                    run = f"platform={host} payload_MiB={mib} mode={mode}"
                    print(f"{run} source_median_ms={measured:.6f} Go_median_ms={go:.6f} "
                          f"source_to_Go_elapsed={measured / go:.3f}x")
                    if mode != "deferred":
                        loss = (1 - baseline / measured) * 100
                        print(f"{run} source_throughput_loss={loss:.3f}%")
                        if baseline * 10 <= measured * 9:
                            failures.append(f"{run} source_throughput_loss={loss:.3f}% required < 10% "
                                            f"(deferred={baseline:.6f} ms, measured={measured:.6f} ms)")
    if options.check_goals:
        for metric, (value, run) in peaks.items():
            print(f"worst {run} {metric}={value:.6f}")
        for reason in failures:
            print(f"FAIL {reason}")
        print(f"Measured Naviary source graph goals: {'FAIL' if failures else 'PASS'}", flush=True)
        if failures:
            raise SystemExit(1)
