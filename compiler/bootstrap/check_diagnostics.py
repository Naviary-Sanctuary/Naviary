"""Compare seed and bootstrap diagnostics for identical input bytes."""
from pathlib import Path
import subprocess
import sys

seed, bootstrap, work = sys.argv[1:]
source = Path(work) / "invalid.navi"
fixture = Path(__file__).with_name("class-errors.txt")
cases = [line.split(b"\t", 2) for line in fixture.read_bytes().splitlines(keepends=True)]
if not cases:
    sys.exit("The class diagnostic fixture is empty")

control = b'class Bird(name: string) {} func main() {print(Bird("x").name)}\r\n'
for number, (seed_error, stage_error, program) in enumerate([(b"", b"", control), *cases]):
    source.write_bytes(program)
    reference = subprocess.run([seed, "check", source], capture_output=True, timeout=30)
    stage = subprocess.run([bootstrap], input=program, capture_output=True, timeout=30)
    if number == 0:
        if reference.returncode == stage.returncode == 0 and b"int main(void)" in stage.stdout:
            continue
        sys.exit(f"Valid class control failed, seed={reference.returncode} {reference.stderr!r}, "
                 f"bootstrap={stage.returncode} {stage.stderr!r}")
    if (reference.returncode != 1 or not reference.stderr.startswith(b"naviary: ")
            or seed_error not in reference.stderr or reference.stdout):
        sys.exit(f"Seed diagnostic mismatch on class case {number}, exit {reference.returncode}, "
                 f"expected {seed_error!r}, stderr {reference.stderr!r}, source {program!r}")
    if stage.returncode != 1 or stage.stderr.rstrip(b"\r\n") != b"Naviary panic: " + stage_error:
        sys.exit(f"Bootstrap diagnostic mismatch on class case {number}, exit {stage.returncode}, "
                 f"expected {stage_error!r}, stderr {stage.stderr!r}, source {program!r}")

print(f"Both compilers accepted the valid class control and diagnosed all {len(cases)} invalid sources.")

for invalid in (b"\xc0\x80", b"\xed\xa0\x80", b"\xf4\x90\x80\x80", b"\xe2\x82"):
    program = b'// ' + invalid
    source.write_bytes(program)
    reference = subprocess.run([seed, "check", source], capture_output=True, timeout=30)
    stage = subprocess.run([bootstrap], input=program, capture_output=True, timeout=30)
    if (reference.returncode != 1 or b"UTF-8" not in reference.stderr
            or stage.returncode != 1 or b"invalid UTF-8 source" not in stage.stderr):
        sys.exit(f"Invalid UTF-8 {invalid.hex()}, seed {reference.returncode} {reference.stderr!r}, "
                 f"bootstrap {stage.returncode} {stage.stderr!r}")
print("Both compilers rejected malformed UTF-8 in the source stream.")
