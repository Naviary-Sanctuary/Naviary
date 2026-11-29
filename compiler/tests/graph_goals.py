"""Exercise the graph goal checker with deterministic timings across three fresh trials."""
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
import runpy
import subprocess
import sys
from unittest import TestCase
from unittest.mock import patch

runner = Path(__file__).resolve().parents[1] / "benches" / "graph" / "compare.py"
check = TestCase()
for scenario in ("source-required", "below-limits", "at-limits", "collector-pass", "collector-fail",
                 "report-only", "bad-counters", "collector-bad-counters", "bad-default"):
    collector = scenario.startswith("collector-")
    arguments = [str(runner), "--mib", "1", "--trials", "3"]
    if scenario not in ("report-only", "bad-default"):
        arguments.append("--check-goals")
    if scenario != "source-required":
        arguments.extend(["--source", str(runner)])
    if collector:
        arguments.append("--collector")
    modes = ["collect-live", "collect-half"] if collector else ["deferred", "scheduled", "forced"]
    runs = []
    for trial in range(3):
        offset = trial % len(modes)
        for mode in modes[offset:] + modes[:offset]:
            count = 128 if mode == "collect-half" else 256 if collector else 1024
            workload = "retained" if collector else "operations"
            # Only the source reports these counters. C and Go need no native build here.
            for impl in (("native", "Go", "source") if trial % 2 == 0 else ("source", "Go", "native")):
                ns = 90 if mode == "deferred" else 99
                if scenario in ("at-limits", "report-only") and mode != "deferred":
                    ns = 100 if mode == "scheduled" else 101
                if collector and mode == "collect-half":
                    ns = 10_000
                pause, start, end = "499.999", "99.999", "99.999"
                if trial == 1 and mode == modes[-1] and scenario in ("at-limits", "collector-fail", "report-only"):
                    pause, start, end = "500", "100", "100.001"
                metrics = (f"elapsed_ns={ns} max_pause_us={pause} max_mark_start_us={start} max_mark_end_us={end}"
                           if impl == "source" else "")
                major, minor, items = int(mode == "forced"), 0, count
                checksum = reclaimed = count * 4096
                if trial == 0 and scenario in ("bad-counters", "bad-default", "collector-bad-counters"):
                    if mode == "forced" and impl == "Go": major = 0
                    if mode == "deferred" and impl == "source": minor = 1
                    if mode in ("scheduled", "collect-live") and impl == "native": items -= 1
                    if mode in ("scheduled", "collect-live") and impl == "source": checksum -= 1
                    if mode == "collect-half" and impl == "source": reclaimed -= 1
                runs.append(f"mode={mode} payload_MiB=1 {workload}={items} checksum={checksum} reclaimed_bytes={reclaimed} "
                            f"cycles={major} timed_major={major} timed_minor={minor} "
                            f"elapsed_ms={ns / 1_000_000 if impl == 'source' else 0.000001} {metrics}")
    log = StringIO()
    with (patch.object(sys, "argv", arguments), patch.object(subprocess, "run"),
          patch.object(subprocess, "check_output", side_effect=runs) as execute,
          redirect_stdout(log), redirect_stderr(log)):
        try:
            runpy.run_path(str(runner), run_name="__main__")
        except SystemExit as error:
            status = error.code
        else:
            status = 0
    output = log.getvalue()
    if scenario == "source-required":
        check.assertEqual((status, execute.call_count), (2, 0))
        check.assertIn("requires --source", output)
    else:
        check.assertEqual(execute.call_count, len(runs))
        if scenario in ("bad-counters", "bad-default", "collector-bad-counters"):
            check.assertEqual(status, 2)
            check.assertIn("invalid sample: checksum=", output)
            check.assertNotIn("graph goals: PASS", output)
            check.assertIn("invalid sample: retained=" if collector else "invalid sample: operations=", output)
            check.assertIn("invalid sample: reclaimed_bytes=" if collector else "major=0, minor=1", output)
            if not collector:
                check.assertIn("major=0, minor=0", output)
        elif scenario in ("at-limits", "collector-fail"):
            check.assertEqual(status, 1)
            check.assertTrue(output.rstrip().endswith("FAIL"))
            check.assertIn(f"mode={modes[-1]} round=2 max_pause_us=500.000", output)
            check.assertIn("max_mark_start_us=100.000 required < 100", output)
            check.assertIn("max_mark_end_us=100.001 required < 100", output)
            if collector:
                check.assertNotIn("source_throughput_loss", output)
            else:
                check.assertIn("source_throughput_loss=10.000% required < 10%", output)
                check.assertIn("source_throughput_loss=10.891% required < 10%", output)
        elif scenario == "report-only":
            check.assertEqual(status, 0)
            check.assertNotIn("Measured Naviary source graph goals", output)
        else:
            check.assertEqual(status, 0)
            check.assertTrue(output.rstrip().endswith("PASS"))
            check.assertIn("worst platform=", output)
            check.assertIn("max_pause_us=499.999", output)
    print(f"{scenario} passed")
