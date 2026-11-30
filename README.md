# Welcome to Naviary

<p align="center">
  <img src="public/naviary_lang_logo.svg" width="220" />
</p>

Naviary is a statically typed native language with classes, structural records, first-class functions and lightweight tasks.

## Running a program

Build the Rust compiler with C11 Clang, pthreads and an archiver. On Windows, use LLVM-MinGW with the Universal CRT and its bundled winpthreads. The compiler embeds its matching runtime archive. Set `CLANG` and `AR` to select the toolchain.

The compiler and its generated programs run on x86-64 and ARM64 on macOS, Linux and Windows. The latest [qualification run](https://github.com/Naviary-Sanctuary/Naviary/actions/runs/46329114576) completed three public language and roadmap rounds on 5 of six hosts. The Windows x64 runner also built and ran the 32-bit compiler and its output through WOW64. Additional 32-bit checks exercised Linux ARMv7 under QEMU and Windows x86 under Wine. Windows tasks use system fibers, and file operations use the wide Windows API for UTF-8 paths. See the [native runner results](spec/verification.md) and [GC performance measurements](spec/performance.md).

```sh
cargo build --release --manifest-path compiler/Cargo.toml
compiler/target/release/naviary run examples/flock/main.navi
```

On a Windows x86-64 host, add the LLVM-MinGW `bin` directory to `PATH` and run the following in PowerShell. On Windows ARM64, use `aarch64` in the Rust target, linker environment variable and Clang executable name.

```powershell
rustup target add x86_64-pc-windows-gnullvm
$env:CLANG = "x86_64-w64-mingw32-clang.exe"
$env:AR = "llvm-ar.exe"
$env:CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER = $env:CLANG
cargo build --release --manifest-path compiler/Cargo.toml --target x86_64-pc-windows-gnullvm
.\compiler\target\x86_64-pc-windows-gnullvm\release\naviary.exe run examples/flock/main.navi
```

The example loads a second module, dispatches through two interfaces, stores birds in a constrained generic collection and returns a survey report through `Result`. Running it prints the following lines.

```text
Parrot Rio
medium flock (8)
```

## Compiler commands

```sh
naviary check examples/flock/main.navi
naviary build examples/flock/main.navi -o flock
./flock

naviary compile examples/flock/main.navi -o flock.ll
naviary runtime build/runtime
clang flock.ll flock_gc_meta.ll -Lbuild/runtime -lnaviary_runtime -pthread -lm -o flock
```

`naviary` in these commands denotes the release executable above. The compiler checks the program in Rust and lowers the typed NIR to C11. `build` and `run` compile the program, GC metadata and runtime together so Clang can inline across them. `compile` emits separately linkable LLVM modules for the program and its GC metadata. A program enters through `func main()`. A declared `int` return becomes its process exit status.

Imports resolve from the nearest enclosing `src` directory, or from the entry file's directory. Modules expose declarations through `export`. Imports support dotted paths, aliases, selections, wildcards and re-exports. Circular imports produce a diagnostic with the dependency chain.

| Standard module | Exports |
| --- | --- |
| `std.collections` | `List<T>`, `Map<K,V>`, `Set<T>` |
| `std.strings` | `length`, `trim`, `toUpper`, `toLower`, `contains`, `split`, `join` |
| `std.math` | `abs`, `min`, `max`, `sqrt`, `pow`, `floor`, `ceil`, `sin`, `cos` |
| `std.io` | `readFile(path)` returns `Result<string,string>` and `writeFile(path,text)` returns `Result<bool,string>` |

String transformations use the bundled Unicode 17.0 simple case mappings and whitespace property. Builds and deployed binaries can run offline. The [table generator](compiler/runtime/unicode_tables.py) verifies the two source data files by SHA-256. [Unicode data license](compiler/runtime/UNICODE-LICENSE.txt)

## Garbage collection and tests

The runtime has one application thread and a concurrent collector thread. Native functions register precise tagged roots, and class descriptors identify fields that may contain references. `NAVIARY_GC_THRESHOLD` sets the allocation trigger in bytes or binary `K`, `M`, `G` units. `NAVIARY_GC_VERBOSE=1` prints collection and pause statistics to standard error.

Calling `async survey(bird)` evaluates the arguments immediately and queues a task. Tasks share the application thread and yield at compiler safepoints. Each call to `task.await()` retrieves the same result. Standard `std.io.readFile` and `std.io.writeFile` move blocking file operations to a worker while other tasks can run. Results, UTF-8 checks and GC allocations return to the application thread. A blocking user-declared `extern func` occupies that application thread, including when invoked inside an async task. Await tasks whose file effects are required before exit. Shutdown cancels unfinished standard file operations and joins their workers.

```sh
NAVIARY_GC_THRESHOLD=16K NAVIARY_GC_VERBOSE=1 ./flock
cargo test --manifest-path compiler/Cargo.toml
python3 compiler/benches/compare.py compiler/target/release/naviary
```

The Go comparison includes an isolated full collection and a graph mutation workload. The [GC performance report](spec/performance.md) gives reproduction commands, measured timings and memory use. The [language conformance audit](spec/conformance.md) covers all 42 language specification examples and the [roadmap verification](spec/verification.md) covers the nine roadmap programs.

Add the compiled Naviary source application to the C runtime and Go graph comparison with `python3 compiler/benches/graph/compare.py --source compiler/target/release/naviary`. Add `--collector` to measure a completed full collection with all or half the graph alive. `--mib 4 --trials 1` runs a small checksum and link verification. The source application constructs and traverses its own graph, updates links and times the same count of operations as the two reference programs.

The [self-hosted bootstrap compiler](compiler/bootstrap/README.md) compiles its parser, Unicode lexer and local package resolver from three Naviary modules. It reads manifests and lockfiles, checks dependency visibility and compiles generic types across modules. Its build compares the generated C and native executables across three stages. The final stage compiles the specification’s Person and StringBuilder examples, UTF-8 string programs, optional method and field access, nil coalescing, width-sensitive integer operations and IEEE floating-point conversions. It also compiles expression-valued branches, integer ranges and loops that traverse arrays or ranges. It compiles tuples, maps, sets, lists, spread and variadic calls, Result propagation, function-scope defer and dependency-ordered global initializers. At `e7314a21`, 6/6 native hosts completed all three 64-bit language rounds. The additional Windows x86-64 PE32 run recorded 3/3 complete paired language inventories. The current [verification report](spec/verification.md) records the individual results. A guarded record pattern now reads a missing optional class field as nil. Tests also exercise binary32 rounding, signed-zero comparisons, GC generation rollover and table entry tracing. The two compilers agree on module visibility, constructor calls and field mutation in the shared fixtures. Both generated programs retain cyclic objects through collection.

## Projects and developer tools

Both `.navi` and `.nv` are source extensions. Imports report an ambiguity when both extensions define the same module in one directory. Entry files can contain executable statements. They run in source order before an explicit `main`, or form the entry point when it is omitted. Imported modules use declarations.

```sh
naviary fmt src
naviary fmt --check .
naviary test
naviary test tests/birds.nv --filter test_hatch
```

The formatter preserves comments and multiline string contents. Directory arguments include both source extensions. The test runner discovers files in `tests/` and files ending in `_test.navi` or `_test.nv`. Each `func test_name()` runs in a separate native process. A void return passes, a boolean return must be true, and an integer return must be zero. A test file containing just an entry point runs as a single test. Panics, compiler errors, process failures and empty selections produce an unsuccessful exit status.

```sh
naviary pkg init birds
naviary pkg init flock
# Define exported library declarations in birds/src/lib.nv.
cd flock
naviary pkg add ../birds
naviary pkg list
naviary pkg check
```

`Naviary.pkg` records the package name, numeric version and dependencies. A line such as `package flock 0.1.0` declares the package. A line such as `path birds ../birds` makes `import birds` resolve to the dependency's `src/lib.nv` or `src/lib.navi`. `import birds.health` selects the dependency's `src/health` module. Relative paths resolve from the declaring manifest. Commit `Naviary.lock` with the manifest. It records every resolved package version and dependency edge. Local source edits are available immediately. Lockfiles accept LF and CRLF line endings, including when Git converts them on checkout. After changing manifest versions or dependency paths, run `naviary pkg lock`. Builds diagnose stale locks, conflicting identities and dependency cycles.

## Calling C and exporting a shared library

A foreign declaration uses the symbol's C name. Build and run accept repeated `--link FILE` inputs such as a C source file, object file or static library.

```naviary
extern func puts(message: string) -> i32

func main() {
    puts("Rio")
}
```

Use `export extern func` with a body to publish a C-callable function. For a source file named `birds.nv` containing the following function, `naviary lib birds.nv` writes a platform shared library and a sibling `birds.h` header. The `-o` flag chooses the library filename.

```naviary
export extern func greeting(name: string) -> string {
    "Hello, {name}"
}
```

Signed integers use their C fixed-width counterparts, `int` uses the target's pointer width, `f32` uses `float`, `f64` and `float` use `double`, and `bool` uses C `bool`. A Naviary string parameter corresponds to a borrowed, nonnull, NUL-terminated UTF-8 `const char *` for the duration of a call. Naviary copies strings returned by imported C functions. When an import resolves to a Naviary export in the same build, the compiler releases the owned C buffer after copying it. C callers own strings returned by exported Naviary functions and release them with `free` from the same C runtime. Embedded NULs, null string inputs and invalid incoming UTF-8 produce runtime diagnostics. Libraries serialize exported calls across host threads. A synchronous C callback may re-enter the library on the same thread. A callback from another host thread enters after the active call returns. A foreign function waiting for that thread to complete its callback would deadlock.

POSIX libraries initialize and finalize the runtime on load and unload. Windows DLLs initialize on their first exported call and hold a module reference while workers can execute. Call `bool na_library_shutdown(void)` from the generated header before `FreeLibrary`, while the host owns its DLL reference. A successful shutdown joins workers and releases the runtime's reference. Repeated shutdown succeeds, a call from inside an active callback returns `false`, and a later export reinitializes the library's globals. This keeps worker joins outside the Windows loader lock. [Windows C host test](compiler/tests/windows_host.c) · [Microsoft DLL lifecycle guidance](https://learn.microsoft.com/en-us/windows/win32/dlls/dynamic-link-library-best-practices)
