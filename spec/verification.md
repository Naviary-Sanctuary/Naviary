# Roadmap verification

The Rust compiler accepts `.navi` and `.nv` source, resolves a module graph and checks a typed NIR before emitting native code through Clang and LLVM. The nine Naviary snippets in the roadmap are compiled from the Markdown itself. Each declaration-only snippet gets an entry point, and the test asserts the executable's output. See the [roadmap test](../compiler/tests/roadmap.rs). The [language conformance audit](conformance.md) covers the separate language specification. The [current GC comparison](performance.md) records the latest performance measurements.

| Version | Implemented behavior | Verification |
| --- | --- | --- |
| 0.0.1 | Lexing, parsing, AST, NIR, IR and separate GC metadata | The first roadmap program prints `3`. Both emitted IR modules pass LLVM's verifier and link to the exported runtime. |
| 0.0.2 | Classes, instance methods, strings, precise stack roots, mark and sweep | The greeting program prints `Hello, Alice`. C tests keep live references across bitmap-word boundaries and reclaim cycles. |
| 0.0.3 | Local inference, static annotations, boolean operators, loops, branches and safepoints | Type errors fail before output replacement. Native tests exercise evaluation order, short-circuiting, loop exits and back edges. |
| 0.0.4–0.0.5 | Single inheritance, overrides, `super`, abstract methods, vtables and multiple interfaces | Dynamic calls through base classes and interfaces select the derived implementation. Constructor tests check inherited field initialization. |
| 0.0.6 | Growable arrays, append, length, page bitmaps, size classes and free-page lists | Array mutation and map rehashing are exercised during collection. The runtime checks all surviving elements. |
| 0.0.7–0.0.8 | Optional types, nil coalescing, named tuples, Result propagation, pattern matching, guards and exhaustiveness | Tests cover both Result paths, nil in a range match, guarded cases, nested variants and rejection of incomplete matches. |
| 0.0.9 | Generic classes and functions, argument inference and constraints | The roadmap's `List<T>` stores and reads an integer. The flock example calls an interface method on a constrained type parameter. Negative tests reject invalid substitutions. |
| 0.1.0 | File-based modules, visibility, re-exports and collections, string, math and file I/O modules | Tests cover private imports, aliases, cycles, Unicode strings, successful file round trips and I/O errors. |
| 0.2.0 | Nursery, survivor promotion, mature generation and old-to-young write barriers | The runtime test mutates arrays, maps and sets across collections. The native test retains a linked graph across loop safepoints. |
| 0.3.0 | Background tri-color marking and sweeping, with root handshakes on the application thread | The large-heap workload updates cross-links while marking, verifies every retained node and drops all roots before checking reclamation. |

## Current verification results

At `66b5ed7c`, 6/6 native runners completed three rounds of language and roadmap verification. The graph, isolated collection and 300-second service gates passed on 1/6, 5/6 and 1/6 hosts. [Platform measurements](measurements/README.md) · [Compiler and runtime checks](measurements/bootstrap-66b5ed7c.zip)

At `75efd43a`, 6/6 native runners completed three rounds of language and roadmap verification. The graph, isolated collection and 300-second service gates passed on 0/6, 6/6 and 1/6 hosts. [Platform measurements](https://github.com/Naviary-Sanctuary/Naviary/blob/7121420990737c7e0c5458222c44b42582dc24eb/spec/measurements/README.md) · [Compiler and runtime checks](measurements/bootstrap-75efd43a.zip)

At `5d6dfb8a`, 6/6 native runners passed three language and roadmap rounds. The graph, isolated collection, and 300-second service gates passed on 0/6, 6/6, and 2/6 hosts. All six native platforms exercised automatic nursery collection in queues of 8,192 and 65,536 tasks, including suspended waiters, recently allocated handles and the final empty heap. [Per-host results](https://github.com/Naviary-Sanctuary/Naviary/blob/08726855d9b09f7d6dd8fb484ba7aa8c9e5b26c5/spec/measurements/README.md) · [Compiler and ABI evidence](measurements/bootstrap-5d6dfb8a.zip)

At `77c14b49`, 6/6 native runners passed three language and roadmap rounds. The graph, isolated collection, and 300-second service gates passed on 1/6, 5/6, and 2/6 hosts. Both compilers exercised the updated Map key rules. The class runtime checks include pointer fields at ordinals 575 and 1152, retained across minor and concurrent major collections. [Per-host results](https://github.com/Naviary-Sanctuary/Naviary/blob/6a0769ee7912e526559ae2a45ee61b87fae68519/spec/measurements/README.md) · [Compiler and ABI evidence](measurements/bootstrap-77c14b49.zip)

At `e36dd930`, 6/6 native runners passed three language and roadmap rounds. The graph, isolated collection, and 300-second service gates passed on 0/6, 6/6, and 2/6 hosts. All six native runners exercised both a queue of 32,768 unstarted tasks and one with eight suspended waiters. The tests verified the captured values, task count, collection of the unreachable object, and the final empty heap. [Per-host results](https://github.com/Naviary-Sanctuary/Naviary/blob/939895045832531e89599636b7bb8680e308935a/spec/measurements/README.md) · [Compiler and ABI evidence](measurements/bootstrap-e36dd930.zip)

At `0277497d`, 6/6 native runners completed three rounds of the language and roadmap checks. Local macOS and Linux ARM64 each passed three full rounds, including 65 Rust tests, 138 public programs with each compiler, 515 rejected programs, 47 module and package cases, shared library hosts, asynchronous tasks and managed-root lifetimes. Three self-hosted stages generated identical C and executable bytes on local macOS. Additional Linux ARMv7 and Windows i686 programs exercised structural conversions and GC observations. [Machine records](measurements/bootstrap-0277497d.zip) · [Hosted runs](https://github.com/Naviary-Sanctuary/Naviary/actions/runs/46360839843)

The two compilers omit the dynamic conversion check for immutable public scalar fields whose declarations exactly match the requested record. The focused matrix compiled 12 programs with the previous and current versions of both compilers. The full suite also checked 95 structural programs with three GC thresholds and repeated 209 language and lifetime programs and 136 ordered-call cases three times. [Input programs, expected results and actual output](measurements/bootstrap-0277497d.zip)

The verbose collector now records the path of the longest elapsed pause and splits the most CPU-expensive nursery escalation at entry to major collection. The last deadline check identifies where the collector noticed its budget had elapsed. Earlier work also contributes to the recorded time. Independent clock and heap tests covered all five check locations and zero-CPU ties. The graph, isolated collection and 300-second service targets passed on 0/6, 6/6 and 1/6 hosts. [Native data](measurements/native-gc-46360839843.zip) · [Previous verification](https://github.com/Naviary-Sanctuary/Naviary/blob/5e9a6ac2db22fa05b60bed92230b30b2a21ef7f3/spec/verification.md)

### Earlier 49848070 verification

On `49848070`, the release build passed all three functional rounds on 5 of six native 64-bit hosts. The following jobs ended during the functional verification step and skipped their performance samples: ubuntu-24.04-arm. On the completed hosts, Unix ran 63 Rust tests per round and Windows ran 62. Every completed round passed all 138 public probes with both compiler frontends. The standalone stages compiled their three Naviary source modules and matched the seed on 483 diagnostic fixtures, malformed UTF-8 and package resolution. The official execution recorded 6 additional PE32 heap program runs. [Qualification run](https://github.com/Naviary-Sanctuary/Naviary/actions/runs/46300842716/attempts/1) · [Raw observations and independent check](measurements/native-gc-46300842716.zip)

A separate Ubuntu 24.04 ARM64 release run completed all 138 standalone probes and the fixture suite with the same compiler revision. The public job log ended without naming the failing fixture, so the cause of that hosted failure is unresolved.

The local default debug run stopped on both macOS ARM64 and Linux ARM64 during the Rust integration test that checks generated code for a 160-term arithmetic expression. The test thread exhausted its stack while checking the source. The same public debug CLI compiled and ran the program and printed `21`, `1726640` and `5`. The three local rounds for this revision are incomplete. [Test source](../compiler/tests/native.rs) · [Bootstrap evidence](measurements/bootstrap-49848070.zip)

The Linux ARM64 retry of `49848070` completed three functional rounds, all 90 graph samples and three 300-second services. Every service reclaimed all managed memory. On this retry 3 of three services met all pause limits. Together, the first attempt on five platforms and the retry on Linux ARM64 account for the six platforms. The original early exit on the first Linux ARM64 job had no diagnostic identifying its cause. [Linux ARM64 retry](https://github.com/Naviary-Sanctuary/Naviary/actions/runs/46300842716/attempts/2) · [Independent verification](measurements/native-gc-46300842716-attempt2.zip)

### Earlier 88e32a69 verification


On `88e32a69`, all six 64-bit hosts completed three independent functional rounds. Every Unix round passed 61 Rust tests, every Windows round passed 60, and every round passed all 138 public CLI probes and all nine roadmap examples. Three self-hosted stages produced identical C and executable bytes on each host. The two compilers rejected the 419 shared invalid programs and malformed UTF-8 inputs. The standalone stage matched 130 of 138 public probes in every round. [Run and host logs](https://github.com/Naviary-Sanctuary/Naviary/actions/runs/46295903717) · [Qualification archive](measurements/native-gc-46295903717.zip)

The additional PE32 bootstrap on Windows x86-64 stopped during C generation. The remaining two PE32 heap programs and this host's graph mutation measurements were skipped. The collector-only graph and three 300-second service trials on this host did run. All 18 services across the six hosts ended with zero managed bytes. The graph mutation gate passed on 1 of five measured hosts, the collector-only gate on 5 of six and all three service trials on 1 of six. [GC measurements](performance.md)

### Earlier c2d5d668 verification

On `c2d5d6683413`, all six native runners completed three rounds. Each round passed all 138 Rust CLI fixtures and nine native roadmap examples. Unix hosts passed 60 Rust tests per round and Windows hosts passed 59. Every host compiled the self-hosted compiler through three stages and checked generated C and executable bytes. Windows hosts also ran the DLL lifecycle checks. The x86-64 Windows host compiled and executed an additional 32-bit bootstrap and ran six PE32 graph/service processes through WOW64. [Workflow and job logs](https://github.com/Naviary-Sanctuary/Naviary/actions/runs/46287751260)

All 18 standalone inventories matched 63 of 117 normal outputs, 11 of 18 compile diagnostics and 2 of 3 runtime errors. Both compilers rejected all 204 shared invalid inputs and four malformed UTF-8 streams. On local ARM64 macOS and Linux, three additional rounds covered debug, release and clean release builds and the complete public suite. Separate final-build differential tests covered 98 Result flow cases, 90 collection cases, 62 array spread and sum cases, and 157 variadic call cases. The standalone compiler allocates large shadow frames on the heap, retaining their return values through cleanup. [Standalone stages and differential tests](measurements/bootstrap-c2d5d668.zip)

The native jobs failed their performance targets. Of six hosts, zero passed graph mutation, five passed standalone collection and three passed all three 300-second service trials. The checksums of all 18 services matched and every service finished with zero managed bytes. [Measurements, host details and three trials per host](performance.md) · [Native logs and independent phase inventories](measurements/native-gc-46287751260.zip)

### Earlier f62a2a03 verification

On `f62a2a035c64`, each of the six native macOS, Linux and Windows runners completed three functional rounds. Each Unix round passed 60 Rust and integration tests, and each Windows round passed 59. Each round passed 138 Rust CLI probes, all nine roadmap examples and the three-stage compiler checks. Windows x86-64 also checked the PE32/I386 headers of the compiler and two applications, and ran three WOW64 processes per application. The independent local macOS and Linux ARM64 verification each passed three rounds using debug, release and clean release builds. The final 32-bit Windows compiler also passed three independent bootstrap runs under Wine, matching C and PE bytes and the output of six programs. Both compilers rejected all 108 shared invalid sources and four malformed UTF-8 inputs. [Six native runners](https://github.com/Naviary-Sanctuary/Naviary/actions/runs/46281518325) · [32-bit output and standalone compiler evidence](measurements/bootstrap-f62a2a03.zip)

All 540 graph processes produced valid workload data. Of six hosts, 0 passed graph mutation, 5 passed standalone collection and 2 passed the service in all three fresh processes. All 18 services verified their request checksum and ended with zero managed bytes. The standalone Naviary compiler matched 52 of 138 public fixtures on macOS ARM64 in each of three runs, including 42 of 117 successful programs, 8 of 18 compile diagnostics and 2 of 3 runtime errors. The loop checker now accounts for the paths that actually return to the loop header, leave the loop, or exit the function. In 15 alternating macOS ARM64 pairs the Rust check time increased by 1.8% on the real bootstrap source and by 8.4% on a generated 4,000-loop source. [Per-host measurement and service rounds](performance.md) · [Compiler experiments and reproduction](measurements/bootstrap-f62a2a03.zip)

On `a8cf5ca21636`, all six native hosts passed their three Rust CLI rounds, 138 probes and nine roadmap examples per round. The bootstrap compiled five shared fixtures and matched the seed on 50 explicit invalid sources, including 14 optional-access cases. Windows x86-64 ran the 32-bit compiler and six WOW64 graph processes. All 540 graph measurements met the sample validity checks. Linux ARM64 met all three performance gates, and both Linux architectures met the five-minute service gate. Each of the six services ended with zero managed bytes. The independent macOS ARM64 standalone bootstrap audit matched 32/117 outputs, 8/18 required compile diagnostics and 1/3 runtime errors in each of three passes. [Native run](https://github.com/Naviary-Sanctuary/Naviary/actions/runs/46274930732) · [Graph and service data](measurements/native-gc-46274930732.zip) · [Standalone compiler results](measurements/bootstrap-a8cf5ca2.zip)

The six native runners for `64da22a5e68f` each completed three functional rounds. macOS and Ubuntu on both architectures passed 59 Rust and integration tests per round. Windows x86-64 and ARM64 passed 58 per round. Every runner passed all 138 public probes and nine roadmap examples in each round, the three-stage bootstrap comparison and the runtime checks. Windows x86-64 verified the I386/PE32 binaries and ran all six WOW64 graph checks. All 540 native graph samples passed the data-integrity checks, and all six 300-second services finished with zero managed bytes. The graph mutation performance limits passed on 0/6 hosts, standalone collection on 4/6, and service pause and reclamation on 2/6. Mutation exceeded the throughput loss limit on all six hosts and the maximum pause limit on macOS ARM64. [Six-runner workflow](https://github.com/Naviary-Sanctuary/Naviary/actions/runs/46272859223) · [Native measurements](measurements/native-gc-46272859223.zip) · [Platform and workload breakdown](performance.md)

On `64da22a5e68f`, macOS ARM64 and Linux ARM64 each passed three complete local rounds, including 59 Rust and integration tests, all 138 public probes, the nine roadmap examples, and the C runtime with three allocation thresholds. Each round compared three self-hosted native executables and their C byte for byte, and compared all four compiled sample programs against the Rust compiler. The class verifier preserves the original bytes, checks a valid control and requires both the seed and the final stage to emit the expected diagnostics for 36 invalid inputs. Four malformed UTF-8 source streams were rejected by both compilers. In an earlier Windows verifier, Wine's command shell altered the input before compilation. The byte-preserving verifier rejected all 12 deliberately incorrect test expectations across macOS and Windows ARM64 under Wine. [Shared diagnostic verifier](../compiler/bootstrap/check_diagnostics.py) · [Bootstrap verification data](measurements/bootstrap-64da22a5.zip)

For the `64da22a5` C runtime, independent Linux AddressSanitizer, UndefinedBehaviorSanitizer and ThreadSanitizer runs exercised the C API and mutable-frame replacement at allocation thresholds of 1 byte, 16 KiB and 1 MiB. Every sanitizer ran forced collection on a 16 MiB graph and a two-second service with 16 tasks. Mutable-frame tests moved roots, masked a stale slot, allocated new objects during marking, checked the transitive children and verified zero managed bytes on completion. [GC data and reproduction](measurements/gc-async-roots-2026-11-29.zip)

On the public qualification branch, x86-64 and ARM64 machines for macOS, Ubuntu and Windows built both `bff4e288` and `1305d995`. In each run, every machine passed all 138 public language probes and nine roadmap examples three times. Each macOS and Ubuntu pass also ran 59 Rust and integration tests. Each Windows pass ran 58. On `1305d995`, each host rebuilt the self-hosted compiler through three stages three times and compared the generated C and executables. The two native Windows compilers also passed DLL lifecycle tests. [First six-runner verification](https://github.com/Naviary-Sanctuary/Naviary/actions/runs/46264422189) · [Signed-width compiler verification](https://github.com/Naviary-Sanctuary/Naviary/actions/runs/46267101616)

The x64 Windows runner also built an i686 compiler, ran its three bootstrap stages through WOW64 and tested its DLL. It read the compiler and both generated benchmark executables' PE headers and required I386 and PE32. The allocation and 1 GiB live-graph programs each ran three times. Every process had to produce the expected checksum on standard output and its final GC statistics on standard error had to report zero live bytes. The graph comparison uses separate exit statuses for invalid measurements and for exceeded performance limits. [Native verification workflow](../.github/workflows/native-performance.yml) · [Measured GC limits](performance.md)

| macOS arm64 pass | Compiler and native toolchain | Rust and integration tests | Public CLI specification probes | Roadmap examples |
| --- | --- | ---: | ---: | ---: |
| 1 | Debug, Clang 20.1.8 | 59/59 | 138/138 | 9/9 |
| 2 | Release, Apple Clang 17.0.0 | 59/59 | 138/138 | 9/9 |
| 3 | Fresh release build, Clang 20.1.8 | 59/59 | 138/138 | 9/9 |

The nine roadmap examples execute inside one integration test. All 138 individual probe outcomes agreed across passes. Each pass checked formatting and Clippy, verified both LLVM modules, compared two independently linked executables with the expected output, and passed the C runtime suite at 1 byte, 16 KiB and 1 MiB allocation thresholds. Each run also checked the 1,024-frame root checksum at three thresholds, completed all five graph modes at 4 MiB and ran a 16-task Naviary service for one second. The service checks every request's payload checksum, the total latency sample count and zero managed bytes after collection. All three bootstrap stages produced identical C and native binaries. Stage 3 compiled the flock and integer-width examples. Both compilers rejected fourteen invalid bootstrap programs and agreed on the target-specific integer boundary diagnostics. The Rust seed and the self-hosted compiler also agreed on an imported module and file-I/O fixture, and rejected eleven additional invalid programs.

Linux AArch64 passed all three rounds with Clang and LLVM 14, including 59 Rust and integration tests, 138 public CLI probes and all nine roadmap snippets in each round. Each macOS and Linux round also exercised the performance checker against nine deterministic cases, including measurements exactly at the roadmap limits and invalid work counters. Separate AddressSanitizer, UndefinedBehaviorSanitizer and ThreadSanitizer builds ran the C runtime suite, a forced collection in a 16 MiB graph and a 16-task service workload. AddressSanitizer ran with leak detection and stack-use-after-return detection. macOS passed the C regression suite with UndefinedBehaviorSanitizer at all three allocation thresholds. The [performance report](performance.md) gives the measured pause, throughput and memory results for larger and longer workloads.

Three independent x86-64 macOS builds ran under Rosetta on the same host. Each passed 59 Rust and integration tests, all 138 public CLI probes, and all nine roadmap examples. The debug build used Apple Clang. Two release builds used Clang 20, including one empty target directory.

## Windows and Unicode

Windows x86, x86-64 and ARM64 compilers generated PE executables and DLLs under Wine 10 on Linux. The ARM64 compiler, LLVM-MinGW tools, native Python and test programs ran as ARM64 PE processes. Each of three independent ARM64 runs passed 138 public CLI probes and nine roadmap examples, compared the three bootstrap stages, and ran the DLL host and 16-task service. The DLL host tests repeated load, shutdown and unload, 1,200 concurrent calls per run, reentrant calls, UTF-8 file I/O and cancellation of blocked reads. It also checks a calling thread that already owns a fiber. A separate ARM64 run passed all 58 Rust and integration tests as eight PE binaries. Wine emitted one page-fault diagnostic alongside a successful one-byte-threshold runtime test. Seven repeats of that binary returned status zero with empty stderr. The evidence archive retains the original transcript. [Windows host test](../compiler/tests/windows_host.c) · [Bootstrap verification](../compiler/bootstrap/verify.cmd)

Linked C sources on long Unicode paths can include headers from a parent directory. A 392-code-unit linked path passed under Wine 10 ARM64. Wine 10's implementation of `GetFinalPathNameByHandleW` returned error 234 for a long entry module. On Wine 11 x64, the same compiler successfully checked and ran a 371-code-unit Korean entry path directly, through a local UNC path, through Windows file and directory symbolic links, and through a junction. These runs cover local files. Wine can expose a host Unix symlink as an ordinary file, which changes the directory used to resolve relative imports. Naviary's module aliases preserve nominal type identity; distinct import paths are separate module names. [Wine long-path fix and regression test](https://github.com/wine-mirror/wine/commit/e76a49ae4e056123eaf42febac98f3be298e51fb)

Three x86-64 Windows builds under Wine each passed 58 Rust and integration tests, all 138 public CLI probes, the nine roadmap examples, the three-stage bootstrap, and the DLL host. One of two concurrently launched Wine DLL harnesses returned a nonzero status without a diagnostic. Running the affected harness in its own temporary directory passed. All three final specification transcripts agreed with ARM64 and macOS after normalizing line endings.

The x86 compiler and both programs it built had PE32 i386 headers. Three churn runs produced `2457075200`. Three live-graph runs verified 262,144 linked objects with a 1 GiB payload and returned `34359607296`. Each process reclaimed all managed bytes on shutdown. The benchmarks accumulate into explicit `i64` values on 32-bit targets. [Churn](../compiler/benches/churn.navi) · [Live graph](../compiler/benches/live.navi)

A separate oracle read the Unicode 17.0 data files independently of the table generator. It compared both simple case conversions and whitespace trimming for all 1,112,064 Unicode scalars and 54 mixed inputs per run. All 66,724,650 checks matched across macOS arm64, Linux AArch64 and the three Windows targets under Wine. Each target ran under three locale selections. Linux maps POSIX to C. The UCD file hashes in the generator pin the checked-in table; rebuilding the compiler needs no network access. [Unicode tables and generator](../compiler/runtime/unicode_tables.py) · [String contract](README.md#L67)

The qualification workflow runs on demand or on pushes to the dedicated branch. An early run on both Windows targets found that two Rust roadmap tests assumed LF-only Markdown. Both tests now accept CRLF. Two subsequent Windows ARM64 runs found Go samples that reported zero elapsed time. The final comparison uses Go's standard benchmark timer and records elapsed milliseconds to six decimal places. Graph comparisons run in three fresh processes for every payload size, implementation and mode. The current workflow starts three independent five-minute services per host with 16 tasks each. [First Windows build logs](https://github.com/Naviary-Sanctuary/Naviary/actions/runs/46262732862) · [Earlier timing logs](https://github.com/Naviary-Sanctuary/Naviary/actions/runs/46263544968) · [Native performance workflow](../.github/workflows/native-performance.yml)

## Self-hosted integer arithmetic

The Rust compiler and the self-hosted stages agree on wrapping integer arithmetic, the signed minimum, contextual `i32` literals, array assignment, call and return types, and cast precedence in the bootstrap dialect. For example, the original 32-bit bootstrap stage printed `2147483648` for `2147483647 + 1`. The corrected PE32 stage prints `-2147483648`, consistent with the Rust seed and the target-width `int` contract. On 64-bit targets, an `i32` operand can also supply the width of an unannotated literal on its right. [Shared regression program](../compiler/bootstrap/width.navi) · [Bootstrap dialect](../compiler/bootstrap/README.md)

A differential suite covered 32 macOS arm64 programs and 18 Windows i686 programs. The rejection results and the outputs of accepted programs matched the Rust seed. An additional 351 combinations of bounds, parentheses and casts matched on macOS, including the outputs of all 259 accepted combinations. macOS arm64 and Windows i686 each reproduced the three-stage fixed point in three independent runs. Linux AArch64 and Windows ARM64 and x64 under Wine also reproduced the fixed point.

The self-hosted compiler also supports decimal signed integers at 8, 16, 32 and 64 bits, and target-width `int`. A second differential suite tested 100 standalone programs on both targets. On macOS arm64 both compilers accepted the same 74 programs and produced the same 193 output lines. On Windows i686 under Wine they agreed on 66 acceptances and 177 lines. The programs cover literal bounds, arithmetic, arrays, implicit widening, explicit casts and the signed C ABI. Each target ran three independent three-stage bootstraps. The previous self-hosted compiler could also build the extended compiler from source.

The signed-width bootstrap produced the specified output on 7 of the full language's 117 positive CLI fixtures. Adding classes in `f00217316930` brought that to 18, including the specification's Person and StringBuilder examples. Commit `64da22a5e68f` adds integer operators, short declarations, UTF-8 text, multiline interpolation and the seven `std.strings` operations. The original bootstrap emitted the C escape `\07` for a Naviary NUL followed by the digit seven, producing a one-character string. Both compilers now produce two characters. On Windows, native executables open standard input and output in binary mode, preserving CRLF bytes inside a multiline literal. [String fixture](../compiler/bootstrap/strings.navi) · [Integer fixture](../compiler/bootstrap/width.navi)

The stage 3 compiler from `64da22a5` received all 138 public fixtures in three independent macOS runs. All transcripts agreed. Of the 117 positive programs, 24 compiled and produced the specified output. Stage 3 rejected all 18 invalid programs, with seven matching the diagnostic fragment expected by the public suite. That count includes the abstract-class fixture, for which rejection occurs while parsing the declaration. One of three runtime errors occurred at the specified phase with the specified message. The generic and optional numeric casts in the two other runtime cases were rejected during compilation. In total, 32 of 138 probes matched. Each fixture exercises a whole program. Inheritance, interfaces, generic declarations, closures, optional chaining, tasks and the developer CLI remain among the Rust-only features. [Bootstrap coverage and limits](../compiler/bootstrap/README.md) · [Full language fixtures](../compiler/tests/spec_conformance.py)

The integer differential suite compared 578 normal outputs, 62 runtime errors and 21 source rejections separately on 64-bit macOS and 32-bit Windows PE through Wine. Another 270 expressions combined operators with different precedence on macOS. Source tests exercised multibyte UTF-8 in both the entry module and imports, NUL, supplementary characters, C trigraph spellings, literal line breaks and malformed byte sequences. On Windows ARM64 through Wine, both compilers produced the same 105 bytes for the CRLF checkout of the string fixture. [Differential fixtures and results](measurements/bootstrap-64da22a5.zip)

## Native representation

The collector uses an explicit shadow stack. At each collection point it follows registered frames and checks bitmap-selected tagged values. Each class has field metadata, a reference bitmap and a vtable. Class and frame maps live in `*_gc_meta.ll`. The roadmap also illustrates a PC-offset stack map and inline LLVM structs. The native suite runs on x86-64 and ARM64 on macOS, Linux and Windows. Linux ARMv7 and x86-64 compilers and their generated executables also run under QEMU.

On macOS arm64 with Clang 20.1.8, the release compiler exported a 102,288-byte runtime archive. Building `func main(){print("Rio")}` produced a 104,608-byte Mach-O executable including its linked runtime. The compiler's ordinary build command removes unused native code at link time on macOS and Linux. These file sizes exclude system libraries loaded by the operating system.

## Reproducing the checks

From the repository root, run the full three-pass check with the compiler's supported Rust toolchain, Clang, LLVM `opt`, Python 3 and a POSIX shell.

```sh
compiler/tests/verify.sh
# Example with a second Clang installation on macOS
CLANG_SECONDARY=/usr/bin/clang compiler/tests/verify.sh
```

Each pass compiles and executes the tests, checks the specification probes and builds all three stages of the self-hosted bootstrap compiler. The script runs the LLVM verifier on the program and metadata, links the exported archive and compares the resulting executable's stdout with the ordinary build. It runs the C collector tests and the compiled 1,024-frame stack workload at three allocation thresholds each. It also checks every link and checksum in the source graph's five modes at 4 MiB. The third pass builds into an empty target directory. Individual checks can also be run as follows.

```sh
cargo test --manifest-path compiler/Cargo.toml --locked
cargo test --release --manifest-path compiler/Cargo.toml --locked
cargo fmt --manifest-path compiler/Cargo.toml -- --check
cargo clippy --manifest-path compiler/Cargo.toml --all-targets -- -D warnings
cargo build --release --manifest-path compiler/Cargo.toml
NAVIARY_GC_VERBOSE=1 compiler/target/release/naviary run compiler/benches/live.navi
python3 compiler/benches/compare.py compiler/target/release/naviary
python3 compiler/benches/graph/compare.py
python3 compiler/benches/graph/compare.py --collector
python3 compiler/tests/spec_conformance.py compiler/target/release/naviary

mkdir -p build/verification
clang -std=c11 -O2 -Wall -Wextra -Werror -pthread \
    compiler/runtime/naviary.c compiler/runtime/heap_bench.c -lm -o build/verification/heap
build/verification/heap 100
build/verification/heap 1024
```

The conformance command exits with status 1 when any observed result differs from the expected behavior or diagnostic. Each probe prints its own result. Cargo regression tests report their own exit status.

## ARMv7 and the native ABI

The cross check used Debian Bookworm on AArch64, Rust 1.95, Clang 14, the GNU ARM hard-float linker and QEMU user-mode emulation. Both the compiler and its output were ARM32 executables. A native program printed `-2147483648` after adding one to the largest target `int`, and `2147483649` after returning an `i64` from an awaited task. An unannotated literal of `2147483648` was rejected on that target. A `Range<i64>` preserved both `2147483648` and `2147483649` through iteration. A generic instance passed through an interface retained its 64-bit type argument and its value when projected to a structural record. The standalone C collector test passed at a one-byte allocation threshold. A separate ARM32 C host linked a generated shared library, checked 32-bit and 64-bit integer returns, and freed a returned UTF-8 string after verifying its contents.

The ARMv7 graph ran in all five modes at both 1 MiB and 513 MiB. Three passes checked 90 executions across Naviary source, the C runtime and Go. The 16-task Naviary service also ran three times on ARMv7 and three times on x86-64 under QEMU. Each execution checked the request checksum, histogram count and zero remaining managed bytes.

With the ARMv7 Rust standard library and Debian cross toolchain installed, point `CLANG` at a wrapper that runs `clang --target=arm-linux-gnueabihf --gcc-toolchain=/usr "$@"`. The following commands use a scratch Cargo target directory and run both stages under QEMU.

```sh
export CARGO_TARGET_DIR=/tmp/naviary-arm-build
export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABIHF_LINKER=arm-linux-gnueabihf-gcc
cargo build --release --locked --target armv7-unknown-linux-gnueabihf --manifest-path compiler/Cargo.toml
cat > /tmp/word.navi <<'NAVI'
func next(n: i64) -> i64 { n + 1 }
func main() {
    let word: int = 2147483647
    print(word + 1)
    let job = async next(2147483648)
    print(job.await())
}
NAVI
qemu-arm -L /usr/arm-linux-gnueabihf "$CARGO_TARGET_DIR/armv7-unknown-linux-gnueabihf/release/naviary" build /tmp/word.navi -o /tmp/word32
readelf -h /tmp/word32
NAVIARY_GC_THRESHOLD=1 qemu-arm -L /usr/arm-linux-gnueabihf /tmp/word32
```

## Linux x86-64 and the native ABI

On the same Debian host, QEMU x86-64 7.2.22 ran a Rust 1.95 x86-64 build of the compiler. Clang 14 and the GNU 12.2 cross linker produced ELF64 executables and an ELF64 shared library. The compiled flock example matched the expected output. A separate program running with a one-byte GC trigger checked `i8` and `i32` wraparound, a 64-bit `int` returned from an awaited task, `f32` rounding and generic identity. An x86-64 C process verified the shared library's integer and UTF-8 string results and freed the returned string. The x86-64 C runtime suite passed at 16 KiB. QEMU runs establish executable and ABI compatibility. The performance report uses measurements from macOS arm64 and an AArch64 Linux VM.

With the x86-64 Rust standard library, cross libc and GNU cross linker installed, set `CLANG` to a wrapper invoking `clang --target=x86_64-linux-gnu --gcc-toolchain=/usr "$@"`. From the repository root, run

```sh
export CARGO_TARGET_DIR=/tmp/naviary-x64-build
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=x86_64-linux-gnu-gcc
cargo build --release --locked --target x86_64-unknown-linux-gnu --manifest-path compiler/Cargo.toml
qemu-x86_64 -L /usr/x86_64-linux-gnu "$CARGO_TARGET_DIR/x86_64-unknown-linux-gnu/release/naviary" build examples/flock/main.navi -o /tmp/flock-x64
NAVIARY_GC_THRESHOLD=1 qemu-x86_64 -L /usr/x86_64-linux-gnu /tmp/flock-x64
```

## Historical baseline before the language and task implementation

Three passes on the final compiler used a macOS debug build with Clang 20.1.8, a release build with Apple Clang 17.0.0 and a fresh release target directory with Clang 20.1.8. Each passed all 44 Rust and integration tests, including native execution of all nine roadmap examples. Each also verified both emitted LLVM modules with `opt`, linked and ran them against the exported archive, compared their output with the integrated build, and passed the standalone C runtime test at GC thresholds of 1 byte, 16 KiB and 1 MiB. Formatting and Clippy passed with warnings treated as errors. The independent language specification audit returned the same result for every individual probe across all three runs. Of the 114 probes, 54 matched the specified behavior or diagnostic and 60 exposed gaps.

The review caught two correctness bugs. The parser discarded the distinction between `.` and `::`, allowing instance values in a static access. The checker now rejects those calls and field accesses, including through a locally shadowed type name. In native code, `break` and `continue` in a nested `while` condition could clear an enclosing loop's GC roots and jump to the wrong loop. The emitter now uses the same loop identity for the jump and the root cleanup. Both behaviors have regression coverage. [Static access](../compiler/src/modules.rs) · [Native control flow](../compiler/tests/native.rs)

GC regression tests cover reuse of slots during concurrent collection, partially occupied string pages, multiple live generations, and Unicode and embedded NULs across the inline and external string representations. The collector skips field traversal for empty objects and classes with a single reference-bitmap word containing zero. Native tests exercise an empty descriptor, a scalar class, an unknown bitmap and a reference in field 65 through promotion and full GC. Independent Linux AArch64 builds exercised AddressSanitizer with leak detection, UndefinedBehaviorSanitizer and ThreadSanitizer on the runtime tests and an 8 MiB concurrent mutation workload. A 16 MiB alternating-survivor graph also passed ASan and UBSan. The Linux Clang 14 release suite passed all 44 Rust and integration tests. [C runtime tests](../compiler/runtime/test.c) · [Graph workload](../compiler/runtime/heap_bench.c)

## Earlier validation before GC and code generation changes

Three checks of the final tree used a debug build with Homebrew Clang 20.1.8, a release build with Apple Clang 17.0.0 and a fresh release target directory with Clang 20.1.8. Each pass ran all 42 Rust and integration tests, including nine compile-and-run checks from the roadmap. Each also verified both LLVM modules with `opt -passes=verify`, manually linked and ran the flock program, and ran the standalone runtime test at allocation thresholds of 1 byte, 4 KiB and 1 MiB. Formatting, Clippy with warnings treated as errors and `git diff --check` passed.

The reviews found and corrected failures in optional range matching on nil, generic inference accepting `void`, inherited constructor fields overwriting values computed by the parent, and the publication order of a concurrent mark bitmap. Runtime regressions move the only reference to each of 512 objects between two mature arrays over twelve major cycles and check each object's identity after the move.

The Linux AArch64 release suite also passed all 42 tests with Rust 1.95.0, Debian Bookworm, Clang 14.0.6 and NPTL 2.36. Separate Linux AArch64 builds exercised AddressSanitizer, UndefinedBehaviorSanitizer and ThreadSanitizer on the native runtime and concurrent graph. The macOS runtime passed UBSan and a native leak check. Reachable objects, shutdown cleanup and explicit reclamation before shutdown are checked separately.

## Earlier performance baseline

Measurements used an Apple M3 Pro with 36 GiB RAM on macOS 26.6.2. The compiled Naviary [live-heap program](../compiler/benches/live.navi) retained 262,144 linked observations with distinct 4,097-byte UTF-8 strings. Each of three runs checked every link and returned the checksum `34359607296`. Peak managed allocation was 1.18 GB. Its maximum safepoint pauses were 71, 26 and 89 µs.

The graph comparison constructed the same logical graph in fresh processes, performed the same fixed number of rewrites and verified a checksum. Each size and mode ran three times with rotated execution order. Deferred mode suppresses collection during the timed interval. Scheduled mode uses normal allocation triggers. Forced mode requests one extra full collection and includes the time until completion. Timings are medians. Each percentage is the change in elapsed time relative to the median deferred run. Go 1.26.1 ran with `GOMAXPROCS=2` for this comparison.

| Runtime and payload | Deferred | Scheduled | Forced | Scheduled time change | Forced time change |
| --- | ---: | ---: | ---: | ---: | ---: |
| Naviary, 100 MiB | 2.460 ms | 2.424 ms | 3.429 ms | −1.5% | +39.4% |
| Naviary, 1 GiB | 106.265 ms | 106.550 ms | 122.528 ms | +0.3% | +15.3% |
| Go, 100 MiB | 0.385 ms | 0.374 ms | 1.789 ms | −2.9% | +364.7% |
| Go, 1 GiB | 5.871 ms | 5.808 ms | 12.150 ms | −1.1% | +106.9% |

The 1 GiB Naviary graph had 524,289 managed objects and 1,178,861,696 live managed bytes. Two minor collections occurred during each scheduled 1 GiB timed interval. Both runtimes completed the scheduled 100 MiB timed interval without triggering collection. Explicit full collection outside the timed interval took up to 44.81 ms on the 1 GiB test. Managed byte counts exclude allocator and operating system overhead.

| 1 GiB graph run | Maximum safepoint pause | Mark start | Mark end | Maximum mutator heap-lock wait |
| --- | ---: | ---: | ---: | ---: |
| 1 | 53 µs | 9 µs | 6 µs | 202 µs |
| 2 | 47 µs | 8 µs | 6 µs | 1,449 µs |
| 3 | 48 µs | 8 µs | 7 µs | 575 µs |

Each row takes the maximum from setup, mutation and validation across its three modes. The graph used three stack roots. This measures a wide heap and short root enumeration. The separate allocation benchmark created 2.4 million class instances while retaining 1,024. Over seven timed runs the complete Naviary executable took 50.42 ms with collection enabled and 83.69 ms with collection deferred. Go took 20.99 ms and 21.08 ms. These figures include process startup and shutdown.

The scheduled workload met the 10% time-overhead target in the measured runs. Forced full collection exceeded it at both sizes. Safepoint pauses met the 500 µs target in these workloads. Heap-lock waits stalled the application for longer in two runs. Go completed both workloads faster in absolute time. General Go-level performance and a worst-case 500 µs application stall remain open roadmap targets.

A follow-up instrumented the contested lock during graph construction. The longest reproduced baseline wait was 955 µs while appending to the root array. The collector spent 2 µs scanning under that lock, and 954 µs elapsed between the end of the scan and the application thread's return from the lock call. A separate 48-process paired trial tested a bounded 15 µs spin before parking. Tail latency improved in one mode and regressed in another, so the measured release keeps the original lock behavior.
