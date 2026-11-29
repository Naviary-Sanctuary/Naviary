"""Run shared libraries and a GC-instrumented native service from both compilers."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile

seed, stage, runtime = (Path(arg).resolve() for arg in sys.argv[1:])
sources = Path(__file__).resolve().parent
cc = os.environ.get("CLANG") or os.environ.get("CC") or "clang"
environment = dict(os.environ, NAVIARY_GC_THRESHOLD="1")
suffix = ".dll" if os.name == "nt" else ".dylib" if sys.platform == "darwin" else ".so"
archive = runtime / "libnaviary_runtime.a"
graph = sources.parent / "benches" / "graph"

with tempfile.TemporaryDirectory(prefix="naviary-foreign-") as temporary:
    for backend in ("seed", "standalone"):
        work = Path(temporary) / backend
        work.mkdir()
        library = work / ("birds" + suffix)
        if backend == "seed":
            subprocess.run([seed, "lib", sources / "foreign.navi", "-o", library], check=True, cwd=work)
        else:
            with (sources / "foreign.navi").open("rb") as source, (work / "program.c").open("wb") as generated:
                subprocess.run([stage], stdin=source, stdout=generated, check=True, cwd=sources)
            if os.name == "nt":
                link = ["-shared", "-Wl,--exclude-all-symbols", archive, "-Wl,-Bstatic,-lwinpthread,-Bdynamic"]
            elif sys.platform == "darwin":
                link = ["-dynamiclib", "-Xlinker", "-load_hidden", "-Xlinker", archive]
            else:
                link = ["-shared", "-Wl,--exclude-libs,ALL", archive]
            subprocess.run([cc, "-std=c11", "-O2", "-Wall", "-Werror", "-fPIC", "-fvisibility=hidden",
                            "-DNAVIARY_LIBRARY", "-I", runtime, "program.c", *link, "-pthread", "-lm",
                            "-o", library], check=True, cwd=work)
        host = work / ("host.exe" if os.name == "nt" else "host")
        host_flags = [] if os.name == "nt" else ["-Xlinker", "-rpath", "-Xlinker", str(work)]
        subprocess.run([cc, "-std=c11", "-O2", "-Wall", "-Werror", sources / "foreign_host.c",
                        library, *host_flags, "-o", host], check=True, cwd=work)
        subprocess.run([host], check=True, cwd=work, env=environment, timeout=45)
        for mode, message in (("null", b"null string"), ("utf8", b"invalid UTF-8 string"),
                              ("embedded", b"embedded NUL cannot cross the C string ABI")):
            result = subprocess.run([host, mode], cwd=work, env=environment, capture_output=True, timeout=30)
            if result.returncode != 1 or message not in result.stderr:
                sys.exit(f"{backend} {mode}: exit {result.returncode}, stderr {result.stderr!r}")

        for name, source in (("service", graph / "soak" / "main.navi"), ("root_lifetimes", sources / "root_lifetimes.navi")):
            program = work / (name + (".exe" if os.name == "nt" else ""))
            if backend == "seed":
                subprocess.run([seed, "build", source, "--link", graph / "metrics.c", "-o", program], check=True, cwd=work)
            else:
                c_source = work / (name + ".c")
                with source.open("rb") as entry, c_source.open("wb") as generated:
                    subprocess.run([stage], stdin=entry, stdout=generated, check=True, cwd=source.parent)
                subprocess.run([cc, "-std=c11", "-O2", "-Wall", "-Werror", "-I", runtime, c_source,
                                graph / "metrics.c", archive, "-pthread", "-lm", "-o", program], check=True, cwd=work)
            for threshold in (("1M",) if name == "service" else ("1", "16K")):
                result = subprocess.run([program], cwd=work, capture_output=True, timeout=60,
                                        env=dict(environment, NAVIARY_GC_THRESHOLD=threshold, NAVIARY_GC_VERBOSE="1",
                                                 NAVIARY_BENCH_SECONDS="1", NAVIARY_BENCH_MIB="4", NAVIARY_BENCH_TASKS="16"))
                lines = result.stdout.splitlines()
                if name == "service":
                    valid = lines.count(b"final_managed_bytes=0") == 1
                else:
                    valid = lines == (sources / "root_lifetimes.expected").read_bytes().splitlines()
                if result.returncode or not valid or b" live_bytes=0 " not in result.stderr:
                    sys.exit(f"{backend} {name} at {threshold}: exit {result.returncode}, stdout {result.stdout!r}, stderr {result.stderr!r}")
print("Both shared libraries passed the C host, GC, string ownership and invalid-input checks.")
print("Both task services verified their checksum and released all managed bytes.")
print("Both compilers preserved live roots and reclaimed expired temporaries at both GC thresholds.")
