"""Compare native executable wall times, including process startup and shutdown."""
from pathlib import Path
import os
import statistics
import subprocess
import sys
import tempfile
import time

bench = Path(__file__).resolve().parent
cli = Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory() as tmp:
    extension = ".exe" if os.name == "nt" else ""
    navi = Path(tmp) / ("navi" + extension)
    go = Path(tmp) / ("go" + extension)
    subprocess.run([cli, "build", bench / "churn.navi", "-o", navi], check=True)
    subprocess.run(["go", "build", "-o", go, bench / "churn.go"], check=True)
    runs = {
        "Naviary": (navi, {"NAVIARY_GC_THRESHOLD": "1M"}),
        "Naviary deferred GC": (navi, {"NAVIARY_GC_THRESHOLD": "512M"}),
        "Go": (go, {"GOGC": "100", "GOMAXPROCS": "2"}),
        "Go deferred GC": (go, {"GOGC": "off", "GOMAXPROCS": "2"}),
    }
    times = {name: [] for name in runs}
    expected = str(sum(range(2400000 - 1024, 2400000))).encode()
    # Confirm the baseline workload actually exercises both collectors.
    for executable, options, marker in [
        (navi, {"NAVIARY_GC_VERBOSE": "1", "NAVIARY_GC_THRESHOLD": "1M"}, "minor="),
        (go, {"GODEBUG": "gctrace=1", "GOGC": "100", "GOMAXPROCS": "2"}, "gc "),
    ]:
        run = subprocess.run([executable], env={**os.environ, **options}, capture_output=True, check=True, text=True)
        lines = [line for line in run.stderr.splitlines() if marker in line]
        if not lines or (executable == navi and "minor=0 major=0" in lines[-1]):
            raise SystemExit(f"{executable} did not exercise its GC")
        print(f"{executable.name}  {lines[-1]}")
    deferred = subprocess.run([navi], env={**os.environ, **runs["Naviary deferred GC"][1], "NAVIARY_GC_VERBOSE": "1"},
                              capture_output=True, check=True)
    if deferred.stdout.strip() != expected or b"minor=0 major=0 " not in deferred.stderr:
        raise SystemExit("deferred Naviary run must finish the same workload without collecting")
    for trial in range(8):
        # Alternate execution order, discard each executable's first run.
        for name in (list(runs) if trial % 2 else reversed(runs)):
            executable, options = runs[name]
            start = time.perf_counter_ns()
            output = subprocess.check_output([executable], env={**os.environ, **options})
            elapsed = (time.perf_counter_ns() - start) / 1e6
            if output.strip() != expected:
                raise SystemExit(f"{name} returned {output!r}, expected {expected!r}")
            if trial:
                times[name].append(elapsed)
    for name, samples in times.items():
        print(f"{name:22} median={statistics.median(samples):8.2f} ms  samples={[round(t, 2) for t in samples]}")
