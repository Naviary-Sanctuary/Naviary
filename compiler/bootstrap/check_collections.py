"""Run both builds of a bootstrap fixture through the requested GC phase."""
import os
import subprocess
import sys

fixture, threshold, *executables = sys.argv[1:]
if threshold not in ("1", "16K") or len(executables) != 2:
    sys.exit("Expected a fixture, threshold 1 or 16K and both executables")

phase = "minor" if threshold == "16K" else "major"
environment = {**os.environ, "NAVIARY_GC_THRESHOLD": threshold, "NAVIARY_GC_VERBOSE": "1"}
environment.pop("NAVIARY_GC_FIRST", None)
expected = None
for side, executable in zip(("seed", "bootstrap"), executables):
    for policy in ("adaptive", phase):
        options = environment if policy == "adaptive" else {**environment, "NAVIARY_GC_FIRST": phase}
        run = subprocess.run([executable], env=options, capture_output=True)
        lines = [line for line in run.stderr.splitlines() if line.startswith(b"Naviary GC: ")]
        if run.returncode or len(lines) != 1:
            sys.stderr.buffer.write(run.stderr)
            sys.exit(f"{fixture} failed with {side} (exit {run.returncode})")
        if expected is None:
            expected = run.stdout
        elif run.stdout != expected:
            sys.exit(f"{fixture} output differed with {side}: expected {expected!r}, got {run.stdout!r}")
        stats = dict(pair.split("=", 1) for pair in lines[0].decode("ascii").split()[2:])
        if int(stats["live_bytes"]):
            sys.exit(f"{fixture} retained managed bytes with {side}: {lines[0].decode()}")
        if int(stats[phase]) > 0:
            if policy != "adaptive":
                print(f"{fixture} {side} {policy}: {lines[0].decode()}", file=sys.stderr)
            break
        print(f"{fixture} {side} {policy}: {lines[0].decode()}", file=sys.stderr)
        # Short programs can exit after a handoff while a major collection is still active.
        activity = any(int(stats[key]) for key in ("minor", "major", "escalated_minor", "major_in_progress"))
        if policy != "adaptive" or not activity:
            sys.exit(f"{fixture} failed to exercise a {phase} collection with {side}")
