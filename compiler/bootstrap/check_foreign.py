"""Run shared libraries and a GC-instrumented native service from both compilers."""
import os
import re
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

        # A second module imports a locally defined C symbol that returns caller-owned
        # memory. An external C symbol still returns borrowed storage.
        (work / "producer.nv").write_text('export extern func bird_copy(s:string)->string{s}', encoding="utf-8")
        (work / "consumer.nv").write_text('extern func bird_copy(s:string)->string;extern func getenv(k:string)->string;'
            'export func call()->string{bird_copy(getenv("NAVIARY_BIRD_NAME"))}', encoding="utf-8")
        entry = work / "ownership.navi"
        entry.write_text('import producer;import consumer;func main(){for i in 0..3 {print(consumer.call())}}', encoding="utf-8")
        executable = work / ("ownership.exe" if os.name == "nt" else "ownership")
        if backend == "seed":
            ir = work / "ownership.ll"
            subprocess.run([seed, "compile", entry, "-o", ir], check=True)
            # Check that the actual C return pointer is used for both the managed copy and free.
            assembly=ir.read_text(encoding="utf-8")
            released=re.search(r"call[^\n]*@na_string_from_c\([^\n]*? (%[-\w.]+)\)[^\n]*\n\s*(?:tail )?call void @free\([^\n]*? \1\)", assembly)
            subprocess.run([seed, "build", entry, "-o", executable], check=True)
        else:
            generated=subprocess.run([stage], cwd=work, input=entry.read_bytes(), capture_output=True, check=True).stdout
            released=re.search(rb"na_string_from_c\((\w+)\);\s*free\(\1\)", generated)
            (work / "ownership.c").write_bytes(generated)
            flags=["-Wl,-Bstatic,-lwinpthread,-Bdynamic"] if os.name == "nt" else []
            subprocess.run([cc,"-std=c11","-O2","-Wall","-Werror","-I",runtime,work/"ownership.c",
                            archive,*flags,"-pthread","-lm","-o",executable],check=True)
        if not released:
            sys.exit(f"{backend}: a C string returned by a local export must be released after copying")
        run=subprocess.run([executable],env=dict(environment,NAVIARY_BIRD_NAME="Kea"),check=True,capture_output=True)
        if run.stdout.splitlines()!=[b"Kea"]*3:
            sys.exit(f"{backend}: incorrect owned/borrowed C string round-trip {run.stdout!r}")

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
