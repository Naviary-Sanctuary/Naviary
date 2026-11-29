# Self-hosting the Naviary bootstrap compiler

`compiler.navi` reads an entry module from standard input, loads its imports from the current working directory, checks the program and writes C to standard output. Its lexer lives in the imported [lexer module](lexer.nv). The module loader, declaration pass, Pratt expression parser, type checker and code generator are written in Naviary. Clang's LLVM backend turns the emitted C into a native executable. Generated programs use the same C runtime and garbage collector as the Rust compiler.

From the repository root run

```sh
cargo build --manifest-path compiler/Cargo.toml
compiler/bootstrap/verify.sh
```

The script can also take the path to an installed `naviary` executable. Set `CC` to choose the native C compiler. The verifier uses Python 3 for the shared class diagnostic fixtures. Set `NAVIARY_PYTHON` to its executable if needed. The build requires a C11 toolchain supporting GNU-style symbol labels and pthreads.

On Windows, place the LLVM-MinGW toolchain on `PATH` and run `compiler\bootstrap\verify.cmd C:\path\to\naviary.exe` from Command Prompt. Set `CLANG` to select another LLVM-MinGW executable. This check compares the generated C, PE executables and sample output byte for byte. The linker omits PE timestamps and each generated entry point opens its standard streams in binary mode, preserving input and output bytes through redirection.

The Rust compiler provides the stage 0 executable and runtime archive. Each stage compiles both `compiler.navi` and its imported `lexer.nv` from the bootstrap directory. The verifier compares the C output and native executables byte for byte with the same C toolchain, flags, source path and output name. Stage 3 builds `flock.navi`, `width.navi`, `classes.navi`, `strings.navi` and `optionals.navi` and reproduces the Rust compiler's output. The numeric fixture checks signed 8-, 16-, 32- and 64-bit arithmetic, target-sized `int`, contextual literals, array elements, casts before widening, signed and unsigned shifts, bitwise operations and right-associative exponentiation. On POSIX both compilers reject fourteen invalid type, binding and literal programs. The class fixture exercises the specification’s Person and StringBuilder classes, overloaded secondary constructors, named arguments, a cyclic object graph and field mutation under a one-byte GC threshold. Both verifiers pass the same source bytes to both compilers, check a valid control and require the expected exit status and diagnostic for every source in `class-errors.txt` and `optional-errors.txt`. Each fixture stores the seed diagnostic fragment, bootstrap diagnostic and source in three tab-separated columns. The POSIX verifier additionally checks that each class program reports completed major collections. The optional fixture retains an old object and a newly assigned child under major and minor GC thresholds, and checks call side effects on both sides of nil guards. A module fixture compares eleven output lines and a written file between the two compilers. It uses two source extensions, shared dependencies, private declarations with the same name in different modules, grouped imports, aliases, namespace and wildcard re-exports, local shadowing and both branches of file I/O results and two distinct exported classes named Bird. Both compilers also reject eleven invalid module and Result programs. Stages 1 through 3 consume no Rust compiler output other than the shared C runtime archive and its header.

## Bootstrap language

The bootstrap compiler builds itself with the following constructs.

- `func` declarations, forward calls, recursion, typed parameters, explicit returns and implicit returns of a final expression
- `int`, `i8`, `i16`, `i32`, `i64`, `bool`, `string`, `void`, recursively nested array types and decimal integers
- Module constants with inferred or explicit types initialized with literal values or arrays of literals, scoped `let` and `const` bindings, local type inference including `:=`, array reads and writes
- Nominal classes, primary constructor fields (including body declarations of the form `name: Type`), overloaded secondary constructors, required-field initialization, `mut` fields, positional and named arguments, default `nil` or fresh arrays for omitted constructor arguments
- Public, protected and private members, `this`, instance methods, static methods accessed through `::`, method chaining and string interpolation
- Optional type annotations, assignment of a value or `nil`, equality comparisons, right-associative nil coalescing (`??`) and optional field access or method invocation (`?.`). A nil receiver skips arguments, and a present left operand skips the default expression.
- Arithmetic including right-associative `**`, bitwise operators, shifts checked against the left operand’s width, compound assignments, comparisons, short-circuit boolean operators, assignment, parentheses and integer `as` casts
- `if` and `else` statements, `while`, `break` and `continue`
- `print`, `panic`, `toString`, array `append`, string and array `length`, string `at`, `contains`, `split`, `trim`, `toUpper` and `toLower`
- Public and private functions and constants, grouped and nested imports, module and item aliases, wildcard imports, group exports and transitive re-exports
- All seven `std.strings` operations, including scalar length, Unicode case conversion and joining a string array
- `std.io.readFile` and `std.io.writeFile`, typed `Result<T, E>` parameters and returns, exhaustive expression matches with `Ok`, `Err`, `Error` and wildcard arms
- `extern func` declarations using the supported scalar types and C strings

For a project under `src`, run the bootstrap executable from that directory, for example `(cd src && /absolute/path/to/stage3 < app.navi) > app.c`. An import such as `nest.bird.next` loads the longest matching module file from that root and resolves any remaining names through its exports. The loader caches shared imports and diagnoses cycles, conflicting names, missing exports and ambiguous `.nv`/`.navi` files.

Source files use UTF-8. Strings and line comments accept Unicode text. A literal preserves line breaks, embedded NULs and escaped braces, and supports interpolation. Identifiers in the bootstrap dialect use ASCII. Each generated function roots its boxed values across safe points. Each class supplies a precise field-reference bitmap to the runtime. Field writes use the GC write barrier. The C output is usable only after the compiler exits successfully.

The Rust frontend remains the implementation for the complete toolchain. The bootstrap dialect currently excludes class inheritance, abstract and virtual declarations, interfaces, initialized `let` and `const` fields in class bodies, bound method values, generic declarations, package manifests, closures, flow-sensitive optional narrowing, maps, pattern matching beyond the supported Result arms and task concurrency. The fixed-point test exercises self-hosted compiler development on this dialect. Full frontend and toolchain parity would require porting the remaining grammar, checker passes and CLI commands to Naviary.
