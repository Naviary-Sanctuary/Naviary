#!/bin/sh
set -eu

base=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
seed_compiler=${1:-"$base/../target/debug/naviary"}
cc=${CC:-clang}
work=$(mktemp -d "${TMPDIR:-/tmp}/naviary-bootstrap.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM

"$seed_compiler" runtime "$work/runtime"
"$seed_compiler" build "$base/compiler.navi" -o "$work/stage0"

for stage in 1 2 3; do
    previous=$((stage-1))
    (cd "$base" && "$work/stage$previous" < compiler.navi) > "$work/stage$stage.c"
    "$cc" -std=c11 -O2 -Wall -Werror -I"$work/runtime" -x c - -x none \
        "$work/runtime/libnaviary_runtime.a" -pthread -lm -o "$work/compiler" < "$work/stage$stage.c"
    mv "$work/compiler" "$work/stage$stage"
    if [ "$stage" -gt 1 ]; then
        cmp "$work/stage$previous.c" "$work/stage$stage.c"
        cmp "$work/stage$previous" "$work/stage$stage"
    fi
done

for sample in unicode foreign generic_classes generic_functions field_initializers tasks enums patterns lambdas interfaces inheritance callbacks startup script arguments spread_length globals global_cycle defer flock width classes strings optionals floats results collections tuples records; do
    printf 'Checking %s with both compilers\n' "$sample"
    "$seed_compiler" build "$base/$sample.navi" -o "$work/reference"
    (cd "$base" && "$work/stage3" < "$sample.navi") > "$work/$sample.c"
    "$cc" -std=c11 -O2 -Wall -Werror -I"$work/runtime" "$work/$sample.c" \
        "$work/runtime/libnaviary_runtime.a" -pthread -lm -o "$work/$sample"
    if [ "$sample" = global_cycle ] || [ "$sample" = spread_length ]; then
        error="cyclic global initializer"
        if [ "$sample" = spread_length ]; then error="Naviary runtime error: incorrect number of spread arguments"; fi
        "${NAVIARY_PYTHON:-python3}" "$base/check_diagnostics.py" --failure "$error" "$work/reference" "$work/$sample"
        continue
    fi
    case "$sample" in
        unicode|foreign|generic_classes|generic_functions|field_initializers|tasks|enums|patterns|lambdas|interfaces|inheritance|classes|optionals|globals|defer|floats|results|collections|callbacks|records|tuples)
            NAVIARY_GC_THRESHOLD=1 NAVIARY_GC_VERBOSE=1 "$work/reference" > "$work/expected" 2> "$work/seed-gc" || { cat "$work/seed-gc" >&2; exit 1; }
            NAVIARY_GC_THRESHOLD=1 NAVIARY_GC_VERBOSE=1 "$work/$sample" > "$work/actual" 2> "$work/bootstrap-gc" || { cat "$work/bootstrap-gc" >&2; exit 1; }
            for side in seed bootstrap; do
                if ! grep -Eq 'major=[1-9][0-9]*' "$work/$side-gc"; then
                    printf '%s failed to exercise a major collection with %s\n' "$sample" "$side" >&2
                    cat "$work/$side-gc" >&2
                    exit 1
                fi
            done
            ;;
        *)
            "$work/reference" > "$work/expected"
            "$work/$sample" > "$work/actual"
            ;;
    esac
    if [ "$sample" = flock ]; then test "$(cat "$work/expected")" = "Flock total 42"; fi
    cmp "$work/expected" "$work/actual"
    case "$sample" in
        foreign|generic_classes|generic_functions|field_initializers|tasks|enums|patterns|lambdas|callbacks|records|tuples|optionals|globals|defer)
            NAVIARY_GC_THRESHOLD=16K NAVIARY_GC_VERBOSE=1 "$work/reference" > "$work/expected" 2> "$work/seed-gc" || { cat "$work/seed-gc" >&2; exit 1; }
            NAVIARY_GC_THRESHOLD=16K NAVIARY_GC_VERBOSE=1 "$work/$sample" > "$work/actual" 2> "$work/bootstrap-gc" || { cat "$work/bootstrap-gc" >&2; exit 1; }
            for side in seed bootstrap; do
                if ! grep -Eq 'minor=[1-9][0-9]*' "$work/$side-gc"; then
                    printf '%s failed to exercise a minor collection with %s\n' "$sample" "$side" >&2
                    cat "$work/$side-gc" >&2
                    exit 1
                fi
            done
            cmp "$work/expected" "$work/actual"
            ;;
    esac
done

"${NAVIARY_PYTHON:-python3}" "$base/check_diagnostics.py" "$seed_compiler" "$work/stage3" "$work"
"${NAVIARY_PYTHON:-python3}" "$base/check_packages.py" "$seed_compiler" "$work/stage3" "$work/runtime"
"${NAVIARY_PYTHON:-python3}" "$base/check_foreign.py" "$seed_compiler" "$work/stage3" "$work/runtime"

for test in type name arity totality mutation range upper lower small_upper small_lower short_upper short_lower wide_upper wide_lower; do
    case "$test" in
        type) source='func main() { let n: int = "bird" }'; diagnostic='expected int, found string' ;;
        name) source='func main() { print(unknown) }'; diagnostic='unknown variable unknown' ;;
        arity) source='func id(n: int) -> int {n} func main() { id() }'; diagnostic='wrong argument count for id' ;;
        totality) source='func missing(n: int) -> int { if n > 0 {return n} } func main() {}'; diagnostic='missing return in missing' ;;
        mutation) source='func main() { const n = 1; n = 2 }'; diagnostic='assignment requires a mutable variable' ;;
        small_upper) source='func main() { let n: i8 = 128; print(n) }'; diagnostic='integer literal out of range' ;;
        small_lower) source='func main() { let a: i8[] = [-129]; print(a[0]) }'; diagnostic='integer literal out of range' ;;
        short_upper) source='func f(n: i16) -> i16 {n} func main() { print(f(32768)) }'; diagnostic='integer literal out of range' ;;
        short_lower) source='func f() -> i16 {-32769} func main() { print(f()) }'; diagnostic='integer literal out of range' ;;
        wide_upper) source='func main() { let n: i64 = 9223372036854775808; print(n) }'; diagnostic='integer literal out of range' ;;
        wide_lower) source='func main() { let n: i64 = -9223372036854775809; print(n) }'; diagnostic='integer literal out of range' ;;
        upper) source='func main() { const n: i32 = 2147483648; print(n) }'; diagnostic='integer literal out of range' ;;
        lower) source='func main() { const n: i32 = -2147483649; print(n) }'; diagnostic='integer literal out of range' ;;
        range) source='func main() { print(9223372036854775808) }'; diagnostic='integer literal out of range' ;;
    esac
    printf '%s\n' "$source" > "$work/invalid.navi"
    if "$seed_compiler" check "$work/invalid.navi" > /dev/null 2>&1; then
        echo "seed accepted invalid $test program" >&2
        exit 1
    fi
    if printf '%s\n' "$source" | "$work/stage3" > /dev/null 2> "$work/error"; then
        echo "bootstrap accepted invalid $test program" >&2
        exit 1
    fi
    grep -Fq "$diagnostic" "$work/error"
done
# These programs change validity when int aliases i32.
for source in 'func main() { print(2147483648) }' 'func value(n: int) -> i32 {n} func main() {print(value(1))}' 'func first(a: i32[]) -> int {a[0]} func main() {let a: int[] = [1]; print(first(a))}'; do
    printf '%s\n' "$source" > "$work/target.navi"
    seed_status=0
    stage_status=0
    "$seed_compiler" check "$work/target.navi" > /dev/null 2>&1 || seed_status=$?
    "$work/stage3" < "$work/target.navi" > /dev/null 2>&1 || stage_status=$?
    test "$seed_status" -eq "$stage_status"
done
echo "Stages 1, 2 and 3 produced identical C and native binaries. All native samples matched the seed compiler. Class GC and rejection checks passed. Both compilers rejected fourteen invalid programs."

mkdir -p "$work/src/nest" "$work/reference-run" "$work/bootstrap-run"
cat > "$work/src/nest/bird.nv" <<'NAVI'
export class Bird(name: string) {}
export const count = 20
func secret() -> int { 1 }
func tone() -> string { "green" }
export { tone };
export func next() -> int { count + secret() }
NAVI
cat > "$work/src/labels.navi" <<'NAVI'
export class Bird(number: int) {}
func secret() -> string { "Rio" }
export func tag() -> string { secret() }
NAVI
cat > "$work/src/flock.nv" <<'NAVI'
export nest.bird;
export nest.bird.{next as weight, count};
export labels.*;
NAVI
cat > "$work/src/entry.navi" <<'NAVI'
import {flock as api, nest.bird.{next as score}, labels.*};
import nest.bird;
import std.io as io;
func identity(x: nest.bird.Bird) -> api.bird.Bird { x }
func read(path: string) -> Result<string, string> {io.readFile(path)}
func main() {
    print(score() + api.weight())
    print(nest.bird.tone() + bird.tone())
    print(api.bird.next())
    print(api.count)
    print(tag() + api.tag())
    print(identity(nest.bird.Bird("macaw")).name)
    print(Bird(7).number)
    let api = "abc"
    print(api.length())
    const written = io.writeFile("bird.txt", "Kiki")
    print(match written { Ok(ok) => ok, Error(reason) => false })
    print(match read("bird.txt") { Ok(text) => text, _ => "missing" })
    print(match read("absent.txt") { Err(reason) => true, Ok(text) => false })
    match read("absent.txt") { Ok(text) => text, Err(reason) => 0 }
}
NAVI
"$seed_compiler" build "$work/src/entry.navi" -o "$work/module-reference"
(cd "$work/src" && "$work/stage3" < entry.navi) > "$work/modules.c"
"$cc" -std=c11 -O2 -Wall -Werror -I"$work/runtime" "$work/modules.c" \
    "$work/runtime/libnaviary_runtime.a" -pthread -lm -o "$work/modules"
(cd "$work/reference-run" && "$work/module-reference") > "$work/module-seed.out"
(cd "$work/bootstrap-run" && "$work/modules") > "$work/module-stage.out"
printf '%s\n' 42 greengreen 21 20 RioRio macaw 7 3 true Kiki true > "$work/module-expected"
cmp "$work/module-expected" "$work/module-seed.out"
cmp "$work/module-expected" "$work/module-stage.out"
cmp "$work/reference-run/bird.txt" "$work/bootstrap-run/bird.txt"

printf '%s\n' 'import second;' > "$work/src/first.navi"
printf '%s\n' 'import first;' > "$work/src/second.nv"
printf '%s\n' 'export const same: int = 1' > "$work/src/twice.navi"
cp "$work/src/twice.navi" "$work/src/twice.nv"
for test in private absent cycle ambiguous conflict unknown_export mangled wildcard incomplete match_type module_value; do
    case "$test" in
        private) source='import nest.bird; func main() { bird.secret() }'; diagnostic='module does not export secret' ;;
        absent) source='import nowhere; func main() {}'; diagnostic='cannot find module nowhere' ;;
        cycle) source='import first; func main() {}'; diagnostic='cyclic imports' ;;
        ambiguous) source='import twice; func main() {}'; diagnostic='ambiguous module' ;;
        conflict) source='import nest.bird.next as label; import labels.tag as label; func main() {}'; diagnostic='conflicting declarations or imports' ;;
        unknown_export) source='export { labels }; func main() {}'; diagnostic='cannot export unknown declaration labels' ;;
        mangled) source='import labels; func main() { m1_secret() }'; diagnostic='unknown function m1_secret' ;;
        wildcard) source='import labels.tag.*; func main() {}'; diagnostic='invalid wildcard import' ;;
        incomplete) source='import std.io.readFile; func main() { match readFile("x") {Ok(v) => v} }'; diagnostic='non-exhaustive Result match' ;;
        match_type) source='import std.io.readFile; func main() { let text: string = match readFile("x") {Ok(v) => v,Err(e) => 0}; print(text) }'; diagnostic='expected string, found int' ;;
        module_value) source='import labels; func main() { print(labels) }'; diagnostic='module used as a value' ;;
    esac
    printf '%s\n' "$source" > "$work/src/invalid.nv"
    if (cd "$work/src" && "$work/stage3" < invalid.nv) > /dev/null 2> "$work/error"; then
        echo "bootstrap accepted invalid $test program" >&2
        exit 1
    fi
    grep -Fq "$diagnostic" "$work/error"
    if "$seed_compiler" check "$work/src/invalid.nv" > /dev/null 2>&1; then
        echo "seed compiler accepted invalid $test program" >&2
        exit 1
    fi
done
echo "The standalone stages compiled the compiler, lexer and package resolver. Module and file I/O outputs matched the seed. Both compilers rejected eleven additional invalid programs."

if [ -n "${NAVIARY_BOOTSTRAP_REPORT:-}" ]; then
    "${NAVIARY_PYTHON:-python3}" "$base/../tests/spec_conformance.py" "$work/stage3" --bootstrap-report "$work/runtime" "$NAVIARY_BOOTSTRAP_REPORT"
fi
