use compiler::driver::BuildDir;
use std::{env, fs, path::Path, process::Command};

#[test]
fn roadmap_example_compiles_to_linkable_ir_and_runs_with_collection() {
    let temp = BuildDir::create(&env::temp_dir()).unwrap();
    let cli = env!("CARGO_BIN_EXE_naviary");
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/flock/main.navi");
    let dir = temp.path();
    for args in [
        vec![
            "compile".as_ref(),
            path.as_os_str(),
            "-o".as_ref(),
            "birds.ll".as_ref(),
        ],
        vec!["runtime".as_ref(), ".".as_ref()],
    ] {
        let out = Command::new(cli)
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    assert!(
        fs::read_to_string(dir.join("birds_gc_meta.ll"))
            .unwrap()
            .contains("@map_fn")
    );
    let link = Command::new(env::var_os("CLANG").unwrap_or_else(|| "clang".into()))
        .current_dir(dir)
        .args([
            "birds.ll",
            "birds_gc_meta.ll",
            "-L.",
            "-lnaviary_runtime",
            "-pthread",
            "-lm",
            "-o",
            "birds",
        ])
        .output()
        .unwrap();
    assert!(
        link.status.success(),
        "{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let run = Command::new(dir.join("birds"))
        .env("NAVIARY_GC_THRESHOLD", "1")
        .env("NAVIARY_GC_VERBOSE", "1")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"Parrot Rio\nmedium flock (8)\n");
    assert!(String::from_utf8_lossy(&run.stderr).contains("max_pause_us"));
}

#[test]
fn native_control_flow_preserves_order_roots_and_short_circuiting() {
    let temp = BuildDir::create(&env::temp_dir()).unwrap();
    let source = temp.path().join("case.navi");
    fs::write(
        &source,
        r#"
class Counter(mut n: int) {
    func next() -> int { this.n += 1; this.n }
}
func join(a: int, b: int) -> int { a * 10 + b }
func first(x: int) -> Result<int,string> {
    if x == 0 { return Error("zero") }
    Ok(x)
}
func second(x: int) -> Result<int,string> { Ok(first(x)? + 1) }
func main() -> int {
    const c = Counter(0)
    print(join(b: c.next(), a: c.next()))
    false && (c.next() == 0)
    true || (c.next() == 0)
    const value: int? = 3
    print(value ?? c.next())
    let sum = 0
    for i in 0..=5 {
        if i == 1 { continue }
        if i == 4 { break }
        sum += i
    }
    print(sum)
    match second(0) { Ok(n) => print(n), Error(s) => print(s) }
    let current = Counter(3)
    const first = current
    const next = Counter(7)
    print(current == { current = next; current })
    let alias = first
    alias = next
    const missing: Counter? = nil
    const selected = if alias.n == 7 { missing ?? first } else { alias }
    print(join(selected.n, alias.n))
    c.n
}
"#,
    )
    .unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_naviary"))
        .arg("run")
        .arg(source)
        .env("NAVIARY_GC_THRESHOLD", "1")
        .output()
        .unwrap();
    assert_eq!(
        run.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"21\n3\n5\nzero\nfalse\n37\n");
}

#[test]
fn invalid_program_does_not_replace_an_existing_executable() {
    let temp = BuildDir::create(&env::temp_dir()).unwrap();
    let source = temp.path().join("bad.navi");
    let binary = temp.path().join("old");
    fs::write(&source, "func main() { const age: int = \"young\" }").unwrap();
    fs::write(&binary, b"previous successful build").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_naviary"))
        .arg("build")
        .arg(&source)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("int"));
    assert_eq!(fs::read(binary).unwrap(), b"previous successful build");
}

#[test]
fn file_results_unicode_and_optional_range_patterns() {
    let dir = BuildDir::create(&env::temp_dir()).unwrap();
    let source = dir.path().join("files.navi");
    fs::write(&source,r#"
import std.io.{writeFile, readFile};
import std.strings.{trim, split};
func category(n: int?) -> string {
    match n { 1..=9 => "small", nil => "unknown", _ => "other" }
}
func save() -> Result<string,string> {
    const wrote = writeFile("flock.txt", "  금강앵무 Rio  ")?
    const data = readFile("flock.txt")?
    const words = split(trim(data), " ")
    Ok("{words[0].length()} {words[1].toUpper()}")
}
func main() {
    match save() { Ok(value) => print(value), Error(e) => panic(e) }
    match readFile("missing.txt") { Ok(_) => panic("unexpected file"), Error(_) => print("missing") }
    print(category(nil))
    print(category(7))
}
"#).unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_naviary"))
        .arg("run")
        .arg(source)
        .current_dir(dir.path())
        .env("NAVIARY_GC_THRESHOLD", "1")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"4 RIO\nmissing\nunknown\nsmall\n");
}

#[test]
fn rooted_graph_survives_loop_safepoints_and_parent_initialization() {
    let dir = BuildDir::create(&env::temp_dir()).unwrap();
    let source = dir.path().join("heap.navi");
    fs::write(
        &source,
        r#"
class Bird(name: string) {}
class Chick(name: string): Bird(name + "!") {}
class Node(id: int, mut next: Node?) {}
const seed = Chick("Rio")
func main() {
    let chain: Node? = nil
    for i in 0..20000 { chain = Node(i, chain) }
    let sum = 0
    while chain != nil {
        const node = chain ?? Node(0,nil)
        sum += node.id
        chain = node.next
    }
    print("{seed.name} {sum}")
}
"#,
    )
    .unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_naviary"))
        .arg("run")
        .arg(source)
        .env("NAVIARY_GC_THRESHOLD", "8K")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"Rio! 199990000\n");
}

#[test]
fn linked_runtime_preserves_gc_and_standard_library_invariants() {
    let dir = BuildDir::create(&env::temp_dir()).unwrap();
    let staging = BuildDir::create(dir.path()).unwrap();
    staging.install_runtime(dir.path()).unwrap();
    let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime");
    let binary = dir.path().join("runtime-test");
    let epoch = dir.path().join("runtime-epoch");
    for (source, output) in [("test.c", &binary), ("test_epoch.c", &epoch)] {
        let compiled = Command::new(env::var_os("CLANG").unwrap_or_else(|| "clang".into()))
            .args(["-std=c11", "-O2", "-Wall", "-Wextra", "-Werror"])
            .arg(runtime.join(source))
            .arg("-I")
            .arg(dir.path())
            .arg(dir.path().join("libnaviary_runtime.a"))
            .args(["-lm", "-pthread", "-o"])
            .arg(output)
            .output()
            .unwrap();
        assert!(
            compiled.status.success(),
            "{}",
            String::from_utf8_lossy(&compiled.stderr)
        );
    }
    let rolled = Command::new(&epoch).output().unwrap();
    assert!(
        rolled.status.success(),
        "{}",
        String::from_utf8_lossy(&rolled.stderr)
    );
    for phase in ["minor", "major"] {
        let selected = Command::new(&binary)
            .arg("first-collection")
            .env("NAVIARY_GC_FIRST", phase)
            .output()
            .unwrap();
        assert!(
            selected.status.success(),
            "{}",
            String::from_utf8_lossy(&selected.stderr)
        );
    }
    let invalid_first = Command::new(&binary)
        .env("NAVIARY_GC_FIRST", "unknown")
        .output()
        .unwrap();
    assert!(!invalid_first.status.success());
    assert!(String::from_utf8_lossy(&invalid_first.stderr).contains("invalid NAVIARY_GC_FIRST"));
    let invalid_task = Command::new(&binary)
        .arg("invalid-task-entry")
        .output()
        .unwrap();
    assert_eq!(invalid_task.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&invalid_task.stderr).contains("unexpected value type"));
    let invalid = Command::new(&binary)
        .arg("invalid-initial-field")
        .output()
        .unwrap();
    assert_eq!(invalid.status.code(), Some(1));
    assert_eq!(
        invalid.stderr,
        b"Naviary runtime error: reference assigned to a scalar field\n"
    );
    for threshold in ["1", "16K", "1M"] {
        let output = Command::new(&binary)
            .env("NAVIARY_GC_THRESHOLD", threshold)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "GC threshold {threshold}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.stdout, b"runtime checks passed\n", "{threshold}");
    }
}

#[test]
fn shadow_stack_reuses_dead_roots_and_keeps_outer_values_across_loop_exits() {
    let dir = BuildDir::create(&env::temp_dir()).unwrap();
    let path = dir.path().join("roots.navi");
    let mut metadata = Vec::new();
    for count in [1, 128] {
        let program = format!(
            r#"
class Bird(label: string) {{}}
extern func bench_collect()
func force() -> int {{
    bench_collect()
    for i in 0..96 {{ Bird("replacement") }}
    bench_collect()
    0
}}
func first(value: Bird, ignored: int) -> string {{ value.label }}
func main() {{
    const anchor = Bird("Rio")
    {}
    let total = 0
    for i in 0..8 {{
        const current = Bird("sighting")
        if i == 2 {{ continue }}
        if i == 5 {{ break }}
        total += current.label.length()
    }}
    let visits = 0
    let entered = 0
    for i in 0..4 {{
        const outer = Bird("scope")
        while {{
            entered += 1
            if i == 0 && entered == 1 {{ continue }}
            if i == 2 {{ break }}
            false
        }} {{ panic("unexpected iteration") }}
        visits += outer.label.length()
    }}
    let current = Bird("before")
    const remembered = current
    current = Bird("after")
    print(first(remembered, force()))
    print(first({{
        const unused = Bird("padding")
        const fromInner = Bird("returned")
        fromInner
    }}, force()))
    print("{{anchor.label}} {{total}} {{visits}} {{entered}}")
}}
"#,
            "Bird(\"temporary\"); 1 + 2 + 3\n".repeat(count)
        );
        fs::write(&path, program).unwrap();
        let checked = compiler::modules::check(&path).unwrap();
        let native = compiler::native::Native::lower(&checked);
        assert!(!native.program.contains("NaValue *const roots=calloc("));
        metadata.push(native.metadata);
    }
    assert_eq!(metadata[0], metadata[1]);
    let run = Command::new(env!("CARGO_BIN_EXE_naviary"))
        .arg("run")
        .arg(&path)
        .arg("--link")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("benches/graph/metrics.c"))
        .env("NAVIARY_GC_THRESHOLD", "1")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"before\nreturned\nRio 32 5 3\n");
}

#[test]
fn resolved_class_fields_and_reference_arrays_preserve_dynamic_values() {
    let dir = BuildDir::create(&env::temp_dir()).unwrap();
    let source = dir.path().join("typed.navi");
    fs::write(
        &source,
        r#"class Bird(id:int) {}
class Holder<T>(mut item:T, mut visits:int, title:string) {}
class Birds(initial:Bird):Holder<Bird>(initial,0,"앵무새") {}
class Numbers(initial:int):Holder<int>(initial,0,"numbers") {}
func put<T>(box:Holder<T>, item:T) { box.item = item; box.visits += 1 }
func bounded<T:Holder<Bird>>(box:T)->int { box.item.id }
func number(box:Numbers)->int { box.item += 1; box.item }
func main() {
    const birds = Birds(Bird(3))
    const base:Holder<Bird> = birds
    put<Bird>(base,Bird(9))
    print(bounded(birds))
    print(base.visits)
    print(birds.title.length())
    const numbers = Numbers(8)
    put<int>(numbers,10)
    print(number(numbers))
    let absent:Holder<Bird>? = nil
    print(absent?.visits ?? 72)
    absent = birds
    print(absent?.visits ?? 72)
    const xs:Bird?[] = [nil,birds.item]
    print(xs[0] == nil)
    xs[0] = Bird(22)
    print((xs[0] ?? panic("lost")).id)
    for item in xs {
        xs[0] = nil
        for i in 0..128 { Bird(i) }
        print((item ?? panic("lost iterator root")).id)
    }
    const visits = List<i8?>()
    visits.append(nil)
    visits.append(23)
    let total:i64 = 0
    for visit in visits {
        if visit == nil { visits.append(19) }
        total += visit ?? 0
    }
    print(total)
    const tuple = (left:3,right:4)
    print(tuple.right)
    const map = Map<string,int>()
    map["ok"] = 6
    print(map["ok"] ?? 0)
}
"#,
    )
    .unwrap();
    let cli = env!("CARGO_BIN_EXE_naviary");
    let run = Command::new(cli)
        .arg("run")
        .arg(&source)
        .env("NAVIARY_GC_THRESHOLD", "1")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        run.stdout,
        b"9\n1\n3\n11\n72\n1\ntrue\n22\n22\n9\n42\n4\n6\n"
    );
    for index in ["-1", "1"] {
        fs::write(
            &source,
            format!("class Bird{{}} func main(){{let xs:Bird?[]=[nil]; print(xs[{index}]==nil)}}"),
        )
        .unwrap();
        let run = Command::new(cli).arg("run").arg(&source).output().unwrap();
        assert_eq!(run.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&run.stderr).contains("index out of bounds"));
    }
}

#[test]
fn shifts_preserve_signed_width_and_reject_invalid_counts() {
    let dir = BuildDir::create(&env::temp_dir()).unwrap();
    let source = dir.path().join("shifts.navi");
    let binary = dir.path().join("shifts");
    let widths = [8u32, 16, 32, 64];
    let cases = widths.map(|width| {
        format!(
            "if width == {width} {{ let x:i{width} = -1; print(x >> count); print(x >>> count); x <<= count; print(x) }}"
        )
    });
    fs::write(&source, format!(
        "extern func getenv(key:string)->string\nextern func atoll(value:string)->i64\nfunc main() {{ const width=atoll(getenv(\"SHIFT_WIDTH\")); const count=atoll(getenv(\"SHIFT_COUNT\")); {} }}",
        cases.join("\n")
    )).unwrap();
    let build = Command::new(env!("CARGO_BIN_EXE_naviary"))
        .arg("build")
        .arg(&source)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    for width in widths {
        for count in [-1, 0, i64::from(width) - 1, i64::from(width), 128] {
            let run = Command::new(&binary)
                .env("SHIFT_WIDTH", width.to_string())
                .env("SHIFT_COUNT", count.to_string())
                .output()
                .unwrap();
            if count < 0 || count >= i64::from(width) {
                assert_eq!(run.status.code(), Some(1));
                assert_eq!(
                    run.stderr,
                    b"Naviary runtime error: shift count out of range\n"
                );
            } else {
                let expected = if count == 0 {
                    "-1\n-1\n-1\n".into()
                } else {
                    format!("-1\n1\n{}\n", i64::MIN >> (64 - width))
                };
                assert!(
                    run.status.success(),
                    "{}",
                    String::from_utf8_lossy(&run.stderr)
                );
                assert_eq!(String::from_utf8(run.stdout).unwrap(), expected);
            }
        }
    }
}

#[test]
fn large_native_frames_keep_roots_alive_through_deferred_and_early_returns() {
    let dir = compiler::driver::BuildDir::create(&std::env::temp_dir()).unwrap();
    let path = dir.path().join("frames.navi");
    let mut source = String::from(
        "class Bird(name:string){}\nfunc rec(depth:int, last:Bird)->Result<Bird,string>{\n",
    );
    for i in 0..280 {
        source.push_str(&format!("const bird{i}=Bird(toString(depth+{i}))\n"));
    }
    source.push_str(
        r#"defer {if depth==0 {print(bird0.name);print(bird279.name)}}
if depth==0 {return Ok(last)}
let keep=rec(depth-1,bird279)?
if depth==2 {return Err(keep.name)}
Ok(keep)
}
func main(){match rec(24,Bird("start")){Ok(b)=>print(b.name),Err(msg)=>print(msg)}}
"#,
    );
    fs::write(&path, source).unwrap();
    let checked = compiler::modules::check(&path).unwrap();
    let generated = compiler::native::Native::lower(&checked).program;
    assert!(generated.contains("NaValue *const roots=calloc("));
    assert!(generated.contains("NaValue roots["));
    let result = Command::new(env!("CARGO_BIN_EXE_naviary"))
        .arg("run")
        .arg(path)
        .env("NAVIARY_GC_THRESHOLD", "16K")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.stdout, b"0\n279\n280\n");
}

#[test]
fn recursive_calls_reuse_argument_storage_and_keep_integer_frames_bounded() {
    let temp = BuildDir::create(&env::temp_dir()).unwrap();
    let path = temp.path().join("recursive.navi");
    let mut source = String::from(
        "class Wing(length:int) {}\nfunc sum(a:int,b:int)->int{a+b}\nfunc count(n:int)->int{\n",
    );
    for i in 0..80 {
        source.push_str(&format!(
            "const wing{i}=Wing(n+{i})\nconst value{i}=n+{i}\n"
        ));
    }
    source.push_str("let previous=0\nif n>0 {previous=count(n-1)}\nreturn previous");
    for i in 0..80 {
        source.push_str(&format!("+wing{i}.length+value{i}"));
    }
    source.push_str(
        r#"
}
func forward(f:func(int,int)->int,a:int,b:int)->int {f(a,b)}
func main(){
    let carry=3
    const callback:func(int,int)->int=(a,b)=>{carry+=1;sum(b,a)+carry}
    defer {print(carry)}
    print(forward(callback,sum(1,2),forward(callback,4,5)))
    print(count(112))
}
"#,
    );
    fs::write(&path, source).unwrap();
    let generated =
        compiler::native::Native::lower(&compiler::modules::check(&path).unwrap()).program;
    let small = generated
        .split("extern const uint64_t map_fn0[];")
        .next()
        .unwrap();
    assert!(small.ends_with("#define NA_FRAME_ARGS(n,...) ((NaValue[]){__VA_ARGS__})\n"));
    let large = generated
        .split("extern const uint64_t map_fn1[];")
        .next()
        .unwrap();
    assert!(large.ends_with("#define NA_FRAME_ARGS(n,...) (memcpy(operands,(const NaValue[]){__VA_ARGS__},(n)*sizeof(*operands)),operands)\n"));
    assert!(generated.contains("NA_FRAME_ARGS(2,"));
    let intrinsic_only = temp.path().join("intrinsics.navi");
    fs::write(
        &intrinsic_only,
        format!(
            "func fill(xs:int[]){{{} }}func main(){{fill([])}}",
            "xs.append(2);".repeat(180)
        ),
    )
    .unwrap();
    let intrinsic_code =
        compiler::native::Native::lower(&compiler::modules::check(&intrinsic_only).unwrap())
            .program;
    assert!(!intrinsic_code.contains("NaValue *const operands="));
    let run = Command::new(env!("CARGO_BIN_EXE_naviary"))
        .arg("run")
        .arg(path)
        .env("NAVIARY_GC_THRESHOLD", "16K")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let total: i32 = (0..=112)
        .map(|depth| (0..80).map(|i| 2 * (depth + i)).sum::<i32>())
        .sum();
    assert_eq!(run.stdout, format!("21\n{total}\n5\n").as_bytes());
}

#[test]
fn long_boolean_chains_short_circuit_on_the_default_compiler_thread() {
    let temp = BuildDir::create(&env::temp_dir()).unwrap();
    let path = temp.path().join("boolean_chain.navi");
    let and = "&&counter.tick()".repeat(160);
    let or = "||counter.tick()".repeat(160);
    fs::write(
        &path,
        format!(
            "class Counter(mut hits:int){{func tick()->bool{{this.hits+=1;this.hits<5}}}}
             func main(){{const counter=Counter(0);print(true{and});print(counter.hits);
                          print(false{or});print(counter.hits)}}"
        ),
    )
    .unwrap();
    let program = compiler::modules::check(&path).unwrap();
    let _native = compiler::native::Native::lower(&program);
    let run = Command::new(env!("CARGO_BIN_EXE_naviary"))
        .arg("run")
        .arg(&path)
        .env("NAVIARY_GC_THRESHOLD", "1")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"false\n5\nfalse\n165\n");
}
