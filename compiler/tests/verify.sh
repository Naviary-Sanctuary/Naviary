#!/bin/sh
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
cd "$root"
work=$(mktemp -d "${TMPDIR:-/tmp}/naviary-verification.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM
primary=${CLANG:-clang}
secondary=${CLANG_SECONDARY:-$primary}
opt=${LLVM_OPT:-opt}
manifest="$root/compiler/Cargo.toml"
export CARGO_TARGET_DIR="$work/target"

for round in 1 2 3; do
    profile=debug
    set --
    export CLANG="$primary"
    if [ "$round" -gt 1 ]; then
        profile=release
        set -- --release
    fi
    if [ "$round" -eq 2 ]; then export CLANG="$secondary"; fi
    if [ "$round" -eq 3 ]; then export CARGO_TARGET_DIR="$work/fresh-target"; fi
    out="$work/round-$round"
    mkdir "$out"
    printf 'Verification round %s (%s, %s)\n' "$round" "$profile" "$CLANG"
    cargo fmt --manifest-path "$manifest" -- --check
    cargo clippy --locked --manifest-path "$manifest" --all-targets -- -D warnings
    cargo test --locked --manifest-path "$manifest" "$@"
    python3 -O compiler/tests/graph_goals.py
    cargo build --locked --manifest-path "$manifest" "$@"
    compiler="$CARGO_TARGET_DIR/$profile/naviary"
    if ! python3 compiler/tests/spec_conformance.py "$compiler" > "$out/audit"; then
        cat "$out/audit"
        exit 1
    fi
    tail -n 1 "$out/audit"
    if [ "$round" -gt 1 ]; then cmp "$work/round-1/audit" "$out/audit"; fi
    NAVIARY_BOOTSTRAP_REPORT="$out/standalone.log" CC="$CLANG" compiler/bootstrap/verify.sh "$compiler"
    if [ "$round" -gt 1 ]; then cmp "$work/round-1/standalone.log" "$out/standalone.log"; fi
    sed "s/^/STANDALONE $round /" "$out/standalone.log"
    "$compiler" compile examples/flock/main.navi -o "$out/flock.ll"
    "$opt" -passes=verify -disable-output "$out/flock.ll"
    "$opt" -passes=verify -disable-output "$out/flock_gc_meta.ll"
    "$compiler" runtime "$out"
    "$CLANG" -O2 "$out/flock.ll" "$out/flock_gc_meta.ll" -L"$out" -lnaviary_runtime -pthread -lm -o "$out/flock"
    "$compiler" build examples/flock/main.navi -o "$out/direct"
    printf 'Parrot Rio\nmedium flock (8)\n' > "$out/expected"
    for executable in flock direct; do
        "$out/$executable" > "$out/output"
        cmp "$out/expected" "$out/output"
    done
    "$CLANG" -std=c11 -O2 -Wall -Wextra -Werror -pthread compiler/runtime/naviary.c compiler/runtime/test.c -lm -o "$out/runtime-test"
    for threshold in 1 16K 1M; do NAVIARY_GC_THRESHOLD="$threshold" "$out/runtime-test"; done
    "$compiler" build compiler/benches/roots.navi -o "$out/roots"
    printf '8603296\n' > "$out/expected-roots"
    for threshold in 256K 1M 2M; do
        NAVIARY_GC_THRESHOLD="$threshold" "$out/roots" > "$out/actual-roots"
        cmp "$out/expected-roots" "$out/actual-roots"
    done
    "$compiler" build compiler/benches/graph/main.navi --link compiler/benches/graph/metrics.c -o "$out/graph"
    for mode in deferred scheduled forced collect-live collect-half; do
        NAVIARY_GC_THRESHOLD=1M NAVIARY_BENCH_MIB=4 NAVIARY_BENCH_MODE="$mode" "$out/graph"
    done
    "$compiler" build compiler/benches/graph/soak/main.navi --link compiler/benches/graph/metrics.c -o "$out/service"
    NAVIARY_GC_THRESHOLD=16K NAVIARY_BENCH_MIB=4 NAVIARY_BENCH_TASKS=16 NAVIARY_BENCH_SECONDS=1 "$out/service"
    printf 'Verification round %s passed.\n' "$round"
done
