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
"$seed_compiler" build "$base/flock.navi" -o "$work/reference"
"$work/reference" > "$work/expected"
test "$(cat "$work/expected")" = "Flock total 42"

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

"$work/stage3" < "$base/flock.navi" > "$work/flock.c"
"$cc" -std=c11 -O2 -Wall -Werror -I"$work/runtime" "$work/flock.c" \
    "$work/runtime/libnaviary_runtime.a" -pthread -lm -o "$work/flock"
"$work/flock" > "$work/actual"
cmp "$work/expected" "$work/actual"

for test in type name arity totality mutation range; do
    case "$test" in
        type) source='func main() { let n: int = "bird" }'; diagnostic='expected int, found string' ;;
        name) source='func main() { print(unknown) }'; diagnostic='unknown variable unknown' ;;
        arity) source='func id(n: int) -> int {n} func main() { id() }'; diagnostic='wrong argument count for id' ;;
        totality) source='func missing(n: int) -> int { if n > 0 {return n} } func main() {}'; diagnostic='missing return in missing' ;;
        mutation) source='func main() { const n = 1; n = 2 }'; diagnostic='assignment requires a mutable variable' ;;
        range) source='func main() { print(9223372036854775808) }'; diagnostic='integer literal out of range' ;;
    esac
    if printf '%s\n' "$source" | "$work/stage3" > /dev/null 2> "$work/error"; then
        echo "bootstrap accepted invalid $test program" >&2
        exit 1
    fi
    grep -Fq "$diagnostic" "$work/error"
done
echo "Stages 1, 2 and 3 produced identical C and native binaries. The native sample matched the seed compiler. Six invalid programs were rejected."

mkdir -p "$work/src/nest" "$work/reference-run" "$work/bootstrap-run"
cat > "$work/src/nest/bird.nv" <<'NAVI'
export const count: int = 20
func secret() -> int { 1 }
func tone() -> string { "green" }
export { tone };
export func next() -> int { count + secret() }
NAVI
cat > "$work/src/labels.navi" <<'NAVI'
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
func read(path: string) -> Result<string, string> {io.readFile(path)}
func main() {
    print(score() + api.weight())
    print(nest.bird.tone() + bird.tone())
    print(api.bird.next())
    print(api.count)
    print(tag() + api.tag())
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
printf '%s\n' 42 greengreen 21 20 RioRio 3 true Kiki true > "$work/module-expected"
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
echo "The compiler compiled its own two source modules. Module and file I/O outputs matched the seed. Both compilers rejected eleven additional invalid programs."
