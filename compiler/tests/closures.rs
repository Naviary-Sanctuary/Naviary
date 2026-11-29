use compiler::driver::BuildDir;
use std::{env, fs, process::Command};

#[test]
fn closures_and_deferred_actions_keep_shared_values_alive() {
    let dir = BuildDir::create(&env::temp_dir()).unwrap();
    let path = dir.path().join("closures.navi");
    fs::write(
        &path,
        r#"
        class Bird(label: string) {}
        func makeCounter() -> func() -> int {
            let i = 0;
            () => { i += 1; i }
        }
        func apply<T,U>(x:T, f:func(T)->U)->U { f(x) }
        func sum(...items:int)->int { items.sum() }
        func first<T>(...values:T)->T {values[0]}
        func floats(head:f64,...tail:f32)->f64 {head-tail.sum()}
        func difference(a:int,b:int)->int { a-b }
        func mutate(xs:int[])->int {xs.append(20); 4}
        interface Label { func label()->string }
        class Named(text:string): Label {func label()->string {this.text}}
        func method(x:Label)->func()->string {x.label}
        func read()->Result<Bird,string> { Error("failed") }
        func guarded(bird:Bird)->Result<Bird,string> {
            defer print("last");
            for i in 0..3 { defer print(i) }
            let finished=false;
            defer if !finished { print(bird.label) }
            let value=read()?;
            finished=true;
            Ok(value)
        }
        func returnBird()->Bird {
            defer { for i in 0..32 { let temp=Bird("discard") } }
            return Bird("alive")
        }
        func main() {
            let optional:int?=7;
            if optional!=nil {optional=nil}; if optional!=nil {panic("narrowed binding kept stale value")}
            let count=makeCounter();
            print(count()); print(count());
            let add=x=>y=>x+y;
            print(5 |> add(3));
            let accumulator=0;
            [1,2,3].filter(x=>x>1).map(x=>x*2).forEach(x=>{accumulator+=x});
            print(accumulator);
            let xs=[2,3]; print(sum(1,...xs,4)); print(sum());
            print(apply("Rio",x=>x.length()));
            print(difference(...xs)); print(sum(...xs,mutate(xs)));
            print(method(Named("bound"))());
            let callbacks = {triple:(x:int)=>x*3}; print(callbacks.triple(2));

            if let Err(e)=guarded(Bird("cleanup")) { print(e) }
            print(returnBird().label)
            let small:i8=7; let larger:i16=9
            print(first(small,larger))
            print(first(small,128))
            let byte_values:i8[]=[7,9]
            print(first(...byte_values,128))
            print(floats(...byte_values))
            print(first(...byte_values,1.5)+0.5)
            print(byte_values[0])
        }
    "#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_naviary"))
        .arg("run")
        .arg(&path)
        .env("NAVIARY_GC_THRESHOLD", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "1\n2\n8\n10\n10\n0\n3\n-1\n9\nbound\n6\ncleanup\n2\n1\n0\nlast\nfailed\nalive\n7\n7\n7\n-2\n7.5\n7\n"
    );
}

#[test]
fn rejects_incompatible_callbacks_and_illegal_function_values() {
    let dir = BuildDir::create(&env::temp_dir()).unwrap();
    let path = dir.path().join("invalid.navi");
    for body in [
        "let f:func(int)->int=x=>true",
        "let n:int?=1;if n!=nil {if true {n=nil};print(n+1)}",
        "let clear:func()=()=>{};let n:int?=1;let f=()=>{if n!=nil {clear();print(n+1)}};clear=()=>{n=nil};f()",
        "let f=(x:int)->int=>x; f()",
        "let xs=[1,2].filter(x=>x+1)",
        "let xs=[1].map(x=>print(x))",
        "let f=(a,b)=>a-b;f(\"a\",\"b\")",
        "let n=3;n()",
        "let xs:i8[]=[1];let f=(x:i16[])->int=>0;f(xs)",
        "let xs:i16[]=[1];let f=(x:i8)->int=>0;f(...xs)",
        "let xs:i8?[]=[nil];let f=(x:float)->int=>0;f(...xs)",
        "let f=()=>{break}",
        "let n:int?=1; let clear=()=>{n=nil}; if n!=nil {clear(); print(n+1)}",
        "let n:int?=1; if n!=nil {let read=()=>n+1; n=nil; read()}",
    ] {
        fs::write(&path, format!("func main(){{{body}}}")).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_naviary"))
            .arg("check")
            .arg(&path)
            .output()
            .unwrap();
        assert!(!out.status.success(), "unexpectedly accepted {body}");
    }
}

#[test]
fn optional_narrowing_checks_reachable_loop_edges() {
    let dir = BuildDir::create(&env::temp_dir()).unwrap();
    let path = dir.path().join("loop.navi");
    for body in [
        "while i<2 {print(x+1);x=nil;i+=1}",
        "while x+1>0 {x=nil}",
        "for j in 0..2 {print(x+1);x=maybe()}",
        "loop {print(x+1);x=nil;continue}",
        "for j in 0..2 {print(x+1);if i==0{x=nil;continue};break}",
        "for j in 0..2 {print(x+1);loop{x=nil;break}}",
        "for j in 0..2 {print(x+1);x=nil;let x=1;print(x)}",
        "for j in 0..2 {x=nil;break};print(x+1)",
        "for j in 0..2 {print(x+1);match j{0=>{x=nil;continue},_=>{break}}}",
        "let y:int?=1;if y!=nil {for j in 0..3 {print(x+1);x=y;y=nil}}",
        "let clear:func()=()=>{};for j in 0..2 {if x!=nil {clear();print(x+1)};clear=()=>{x=nil}}",
        "x=nil;true||{x=2;true};print(x+1)",
    ] {
        fs::write(
            &path,
            format!(
                "func maybe()->int?{{nil}} func main(){{let x:int?=1;let i=0;if x!=nil{{{body}}}}}"
            ),
        )
        .unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_naviary"))
            .arg("check")
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            !out.status.success()
                && String::from_utf8_lossy(&out.stderr)
                    .contains("operator '+' does not accept int? and int"),
            "{body}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    for (body, diagnostic) in [
        (
            "for j in 0..2 {print(x??0)}",
            "left operand of ?? must be optional",
        ),
        (
            "for j in 0..2 {if x!=nil{print(x)}}",
            "operator '!=' does not accept int and nil",
        ),
        ("for j in 0..2 {let y=x;y=nil}", "expected int, found nil"),
    ] {
        fs::write(
            &path,
            format!("func main(){{let x:int?=1;if x!=nil{{{body}}}}}"),
        )
        .unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_naviary"))
            .arg("check")
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains(diagnostic),
            "{body}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    fs::write(
        &path,
        r#"
        class Bird(n:int) {}
        func id<T>(x:T)->T { x }
        func visit(stop:bool) {
            let x:int?=1; let i=0
            if x!=nil {
                for j in 0..2 {print(x+1); x=j+2}
                while i<2 {print(x+1); if stop{x=nil;return}; i+=1}
                for x in 5..6 {print(x+1)}
                loop {let x:int?=nil;break}
                for j in 0..2 {print(x+1);if j==0{x=nil;break}}
                for j in 0..2 {if nil==x {continue}; print(x+1)}
            }
        }
        func main() {
            visit(false); visit(true)
            let bird:Bird?=Bird(11)
            while bird!=nil {
                print(bird.n); print(bird?.n??0); print((bird??Bird(0)).n)
                let alias=bird; alias=nil; print(alias==nil)
                let birds=[bird]; birds[0]=nil; print(birds[0]==nil)
                let inferred=id(bird); inferred=nil; print(inferred==nil)
                match bird {nil=>print(0), v=>print((v??Bird(0)).n)}
                bird=nil
            }
            let x:int?=3; if x!=nil {
                while x!=nil {print(x+1);x=nil}
                x=7; loop {if x==nil{break};print(x+1);x=nil;continue}
            }
        }
    "#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_naviary"))
        .arg("run")
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "2\n3\n4\n4\n6\n4\n2\n3\n4\n11\n11\n11\ntrue\ntrue\ntrue\n11\n4\n8\n"
    );
}

#[test]
fn pipelines_check_the_input_before_the_receiver_and_conditional_arguments() {
    let dir = BuildDir::create(&env::temp_dir()).unwrap();
    let path = dir.path().join("pipeline.navi");
    let declarations = r#"
        class B {func add(a:int,b:int)->int{a+b} func take(a:int[])->int{a.length()}}
        class Cage<T>(v:T){func count(items:T[])->int{items.length()}}
        func choose<T>(a:T,b:T)->T{a}
    "#;
    fs::write(
        &path,
        format!(
            r#"{declarations}
        func main() {{
          let x:int?=4; const b=B(); const maybe:B?=b; const empty:B?=nil;
          if x!=nil {{print((x+1 |> {{x=nil;maybe}}?.add(2))??0)}}
          print(({{if x==nil{{x=4}};[]}} |> {{maybe}}?.take())??2)
          x=4; if x!=nil {{ print(({{x=nil;[]}} |> Cage(x).count)) }}
          let trace=0;
          print(({{trace=1;1}} |> {{trace=trace*10+2;empty}}?.add({{trace=99;1}}))??0);
          print(trace);
          let narrow:i8=2; print((if true {{200}} else {{201}}) |> choose(narrow))
        }}
    "#
        ),
    )
    .unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_naviary"))
        .arg("run")
        .arg(&path)
        .env("NAVIARY_GC_THRESHOLD", "1")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        String::from_utf8(result.stdout).unwrap(),
        "7\n0\n0\n0\n12\n200\n"
    );
    for call in [
        "{x=nil;1} |> {print(x+2);b}.add(2)",
        "{x=nil;1} |> {print(x+2);maybe}?.add(2)",
        "{x+1} |> {x=nil;maybe}?.add(x+2)",
        "{x=nil;1} |> maybe?.add(2);print(x+2)",
    ] {
        fs::write(&path,format!("{declarations} func main(){{let x:int?=4;const b=B();const maybe:B?=b;if x!=nil{{{call}}}}}")).unwrap();
        let diagnostic = compiler::modules::check(&path).err().expect(call);
        assert!(
            diagnostic.contains("operator '+' does not accept int? and int"),
            "{diagnostic}"
        );
    }
}
