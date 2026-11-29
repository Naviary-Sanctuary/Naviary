# Self-hosting the Naviary bootstrap compiler

`compiler.navi` reads an entry module from standard input, loads its imports from the current working directory, checks the program and writes C to standard output. Its lexer lives in the imported [lexer module](lexer.nv). The module loader, declaration pass, Pratt expression parser, type checker and code generator are written in Naviary. Clang's LLVM backend turns the emitted C into a native executable. Generated programs use the same C runtime and garbage collector as the Rust compiler.

From the repository root run

```sh
cargo build --manifest-path compiler/Cargo.toml
compiler/bootstrap/verify.sh
```

The script can also take the path to an installed `naviary` executable. Set `CC` to choose the native C compiler. The verifier uses Python 3 for the shared class diagnostic fixtures. Set `NAVIARY_PYTHON` to its executable if needed. The build requires a C11 toolchain supporting GNU-style symbol labels and pthreads.

On Windows, place the LLVM-MinGW toolchain on `PATH` and run `compiler\bootstrap\verify.cmd C:\path\to\naviary.exe` from Command Prompt. Set `CLANG` to select another LLVM-MinGW executable. This check compares the generated C, PE executables and sample output byte for byte. The linker omits PE timestamps and each generated entry point opens its standard streams in binary mode, preserving input and output bytes through redirection.

The Rust compiler provides the stage 0 executable and runtime archive. Each stage compiles both `compiler.navi` and its imported `lexer.nv` from the bootstrap directory. The verifier compares the C output and native executables byte for byte with the same C toolchain, flags, source path and output name. Stage 3 builds each sample with both compilers and compares their output and the two expected runtime errors. The numeric fixture checks signed 8-, 16-, 32- and 64-bit arithmetic, target-sized `int`, contextual literals, array elements, casts before widening, signed and unsigned shifts, bitwise operations and right-associative exponentiation. It also checks integer literals in multiple bases, range widths, loop scope and bounds. The floating-point fixture covers decimal literals and exponents, IEEE rounding and casts, mixed numeric comparisons, nullable values, arrays, fields and the C float and double calling conventions. On POSIX both compilers reject fourteen invalid type, binding and literal programs. The class fixture exercises the specification’s Person and StringBuilder classes, overloaded secondary constructors, named arguments, a cyclic object graph and field mutation under a one-byte GC threshold. Both verifiers pass the same source bytes to both compilers, check a valid control and require the expected exit status and diagnostic for every source in the shared diagnostic fixtures. Each fixture stores the seed diagnostic fragment, bootstrap diagnostic and source in three tab-separated columns. The POSIX verifier additionally checks that each class program reports completed major collections. The optional fixture retains an old object and a newly assigned child under major and minor GC thresholds, and checks call side effects on both sides of nil guards. It also checks shadowing and reads after non-null and nullable writes in nested branches. A module fixture compares eleven output lines and a written file between the two compilers. It uses two source extensions, shared dependencies, private declarations with the same name in different modules, grouped imports, aliases, namespace and wildcard re-exports, local shadowing and both branches of file I/O results and two distinct exported classes named Bird. Both compilers also reject eleven invalid module and Result programs. Stages 1 through 3 consume no Rust compiler output other than the shared C runtime archive and its header.

## Bootstrap language

The bootstrap compiler builds itself with the following constructs.

- Single-character UTF-8 literals, escaped characters and block comments.
- User-defined enums with sealed variants, optional or multiple payloads, exported constructors, and exhaustive matches including recursive payloads.
- Exhaustive match expressions with guarded literals, ranges, aliases, alternatives, nested Result payloads and record, class and array patterns. Array rests can appear between fixed elements.
- Class metadata with named decorators and `hasDecorator` on a concrete instance.
- First-class functions, bound methods and static methods, typed callback parameters and results, array `enumerate`, and `map`, `filter`, `reduce` and `forEach` with named callbacks and closures.
- Pipeline expressions that insert the input as the first argument, call returned functions and pass a result into a match. Piped arrays receive their element types from the receiving parameter.
- `func` declarations, forward calls, recursion, typed parameters, explicit returns and implicit returns of a final expression
- Named calls, variadic parameters and positional spread arguments to functions, methods and constructors. A spread snapshots its source before later arguments run. Dynamic arity is checked before entering the callee.
- `int`, `i8`, `i16`, `i32`, `i64`, `f32`, `f64` (`float`), `bool`, `string`, `void`, recursively nested array types and decimal, hexadecimal, binary and octal integer literals with underscore separators
- Anonymous and named records, exported type aliases and structural views of public class fields. Record fields are immutable. Optional fields may be absent. Structural casts and type tests retain the original runtime record shape or class identity.
- Named and positional tuples, nested tuple types, positional or named field reads, tuple returns, and destructuring in local declarations and array iteration. Tuple fields are immutable.
- Module constants with inferred or explicit types initialized with expressions from the bootstrap dialect, including calls, blocks and other previously declared constants, scoped `let` and `const` bindings, local type inference including `:=`, array reads and writes
- Nominal classes, primary constructor fields (including body declarations of the form `name: Type`), overloaded secondary constructors, required-field initialization, `mut` fields, positional and named arguments, default `nil` or fresh arrays for omitted constructor arguments
- Initialized class fields use declaration order after the base constructor. Optional and array fields can receive defaults.
- Single concrete base classes, abstract classes and methods, virtual dispatch, explicit overrides, calls to base methods and leading `super(...)` initialization in secondary constructors. A class reference preserves its dynamic type through an upcast, and nominal type tests and checked downcasts use its runtime class.
- Interfaces support multiple nominal bases, inherited implementations, abstract implementers, signature and visibility checks, named calls through interface references, checked cross-casts and dynamic method dispatch.
- Public, protected and private members, `this`, instance methods, static methods accessed through `::`, method chaining and string interpolation
- Optional type annotations, assignment of a value or `nil`, equality comparisons, right-associative nil coalescing (`??`) and optional field access or method invocation (`?.`). A nil receiver skips arguments, and a present left operand skips the default expression.
- Direct comparisons of local optional bindings with literal `nil` refine the non-nil branch of an `if`. Nested scopes retain the refinement for the same binding. Assigning a possibly nil value invalidates it until another guard. At a loop header, an outer refinement survives when every path that starts another iteration preserves it. Writes before `break` affect the state after the loop. A path that returns from the function contributes to neither point. A direct non-nil comparison in a `while` condition refines its body on each iteration. The false edge of a nil-equality guard can refine the code after a loop. A reachable `break` must establish the same fact. An `if` guard followed by `return` or loop control can also refine its surviving path. These derived facts preserve explicit optional access, coalescing and nil checks on the original binding.
- Arithmetic including right-associative `**`, bitwise operators, shifts checked against the left operand’s width, compound assignments, comparisons, short-circuit boolean operators, assignment, parentheses and numeric `as` casts
- `if` expressions with block results, optional `else if` branches and implicit returns, `while`, `loop`, `break` and `continue`, and single-binding `for` loops over arrays and integer ranges. Ranges preserve the common endpoint width, with exclusive `..` and inclusive `..=` end bounds
- Executable statements in the entry module run in source order before the explicit main body, sharing its locals, return type and deferred actions. Without an explicit main, the statements form a void entry point. Dependencies may contain declarations and global initializers.
- Global initialization follows dependency-module order and then declaration order. A function may read a later global during initialization. Its initializer runs once, and reading a global that is still initializing reports a cycle. The global value stays rooted through cleanup and program execution.
- Function-scope `defer`, including conditional expressions and cleanup blocks. Each visit registers an action. The function evaluates its return value before running actions in reverse registration order. A cleanup reads immutable captures by value and shares mutable bindings with other actions.
- `print`, `panic`, `toString`, array `append`, string and array `length`, string `at`, `contains`, `split`, `trim`, `toUpper` and `toLower`
- Public and private functions and constants, grouped and nested imports, module and item aliases, wildcard imports, group exports and transitive re-exports
- Typed List, Set and Map constructors and imports from `std.collections`, map literals, indexed reads and writes, membership, counts, optional and checked map lookups, and array spread and numeric sum
- All nine `std.math` functions. `abs`, `min` and `max` preserve the first operand’s numeric type. `sin`, `cos`, `sqrt`, `pow`, `floor` and `ceil` return `float`.
- All seven `std.strings` operations, including scalar length, Unicode case conversion and joining a string array
- `std.io.readFile` and `std.io.writeFile`, typed `Result<T, E>` parameters and returns, nested Result construction, propagation with `?`, `if let` and `while let` variant bindings, and exhaustive Result or boolean matches
- `extern func` declarations using the supported scalar types and C strings

For a project under `src`, run the bootstrap executable from that directory, for example `(cd src && /absolute/path/to/stage3 < app.navi) > app.c`. An import such as `nest.bird.next` loads the longest matching module file from that root and resolves any remaining names through its exports. The loader caches shared imports and diagnoses cycles, conflicting names, missing exports and ambiguous `.nv`/`.navi` files.

Source files use UTF-8. Strings and line comments accept Unicode text. A literal preserves line breaks, embedded NULs and escaped braces, and supports interpolation. Identifiers in the bootstrap dialect use ASCII. Each generated function roots its boxed values across safe points. Each class supplies a precise field-reference bitmap to the runtime. Field writes use the GC write barrier. The C output is usable only after the compiler exits successfully.

The Rust frontend remains the implementation for the complete toolchain. The bootstrap dialect currently excludes generic declarations and package manifests. The fixed-point test exercises self-hosted compiler development on this dialect. Full frontend and toolchain parity would require porting the remaining grammar, checker passes and CLI commands to Naviary.

The tuple fixture checks nominal references through nested tuples during collection, numeric contexts, field labels, immutability and positional destructuring. Both stage verifiers check the corresponding `tuple-errors.txt` inputs.

Set `NAVIARY_BOOTSTRAP_REPORT` to an absolute output path when running either verifier to inventory all public language probes with stage 3. The UTF-8 report records each result and the number of gaps. The native qualification workflow compares three reports per host.

The lambda fixture checks contextual and monomorphic inference, nested mutable captures, escaping method receivers, per-call defer cleanup, variadic invocation and collection callbacks in two modules. Both verifiers run it at one-byte and 16 KiB collection thresholds.

The task fixture launches receiver, closure and variadic calls, exercises nested tasks and multiple waiters, and checks captured references under both collection thresholds. A task result becomes available through an explicit `await()`.
