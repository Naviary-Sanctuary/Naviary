"""Compare seed and bootstrap diagnostics for identical input bytes."""
from pathlib import Path
import subprocess
import sys

if sys.argv[1] == "--failure":
    expected = sys.argv[2].encode()
    for executable in sys.argv[3:]:
        result = subprocess.run([executable], capture_output=True, timeout=30)
        if (result.returncode, result.stdout, result.stderr.strip()) != (1, b"", expected):
            sys.exit(f"Unexpected runtime error result from {executable}: {result!r}")
    print(f"Both executables reported the expected runtime error: {sys.argv[2]}.")
    sys.exit(0)

seed, bootstrap, work = sys.argv[1:]
source = Path(work) / "invalid.navi"
# The tested executable can target a different pointer width from this Python process.
source.write_bytes(b'func main(){print((-1) >>> 31)}\n')
width = subprocess.run([seed, "run", source], capture_output=True, timeout=30)
observed = width.stdout.strip()
if width.returncode or observed not in (b"1", b"8589934591"):
    sys.exit(f"Could not determine the compiler's int width: {width!r}")
type_names = {b"{i32}": b"int" if observed == b"1" else b"i32",
              b"{i64}": b"i64" if observed == b"1" else b"int"}
control = b'class Bird(name: string) {} func main() {let x: Bird? = Bird("x"); print(x?.name ?? "absent")}\r\n'
(Path(work) / "startup_dependency.nv").write_bytes(b'export const value=3 print(value)\r\n')
(Path(work) / "foreign_peer.nv").write_bytes(b"export extern func bird_name(x:i32)->i32{x}\n")
cases = [("control", 0, b"", b"", control)]
for group in ("foreign", "generic-class", "generic-function", "field", "task", "enum", "pattern", "interface", "inheritance", "startup", "callback", "text", "global", "defer", "class", "optional", "numeric", "result", "collection", "tuple", "argument", "record", "lambda", "unicode"):
    fixture = Path(__file__).with_name(f"{group}-errors.txt")
    rows = fixture.read_bytes().splitlines(keepends=True)
    if not rows:
        sys.exit(f"The {group} diagnostic fixture is empty")
    cases.extend((group, number, *line.split(b"\t", 2)) for number, line in enumerate(rows, 1))

for group, number, seed_error, stage_error, program in cases:
    for marker, name in type_names.items():
        seed_error = seed_error.replace(marker, name)
        stage_error = stage_error.replace(marker, name)
    source.write_bytes(program)
    reference = subprocess.run([seed, "check", source], capture_output=True, timeout=30)
    stage = subprocess.run([bootstrap], input=program, cwd=source.parent, capture_output=True, timeout=30)
    if group == "control":
        if reference.returncode == stage.returncode == 0 and b"int main(void)" in stage.stdout:
            continue
        sys.exit(f"Valid class and optional control failed, seed={reference.returncode} {reference.stderr!r}, "
                 f"bootstrap={stage.returncode} {stage.stderr!r}")
    if (reference.returncode != 1 or not reference.stderr.startswith(b"naviary: ")
            or seed_error not in reference.stderr or reference.stdout):
        sys.exit(f"Seed diagnostic mismatch on {group} case {number}, exit {reference.returncode}, "
                 f"expected {seed_error!r}, stderr {reference.stderr!r}, source {program!r}")
    if stage.returncode != 1 or stage.stderr.rstrip(b"\r\n") != b"Naviary panic: " + stage_error:
        sys.exit(f"Bootstrap diagnostic mismatch on {group} case {number}, exit {stage.returncode}, "
                 f"expected {stage_error!r}, stderr {stage.stderr!r}, source {program!r}")

print(f"Both compilers accepted the valid control and diagnosed all {len(cases)-1} invalid sources.")

for invalid in (b"\xc0\x80", b"\xed\xa0\x80", b"\xf4\x90\x80\x80", b"\xe2\x82"):
    program = b'// ' + invalid
    source.write_bytes(program)
    reference = subprocess.run([seed, "check", source], capture_output=True, timeout=30)
    stage = subprocess.run([bootstrap], input=program, cwd=source.parent, capture_output=True, timeout=30)
    if (reference.returncode != 1 or b"UTF-8" not in reference.stderr
            or stage.returncode != 1 or b"invalid UTF-8 source" not in stage.stderr):
        sys.exit(f"Invalid UTF-8 {invalid.hex()}, seed {reference.returncode} {reference.stderr!r}, "
                 f"bootstrap {stage.returncode} {stage.stderr!r}")
print("Both compilers rejected malformed UTF-8 in the source stream.")
