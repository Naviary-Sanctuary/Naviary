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
