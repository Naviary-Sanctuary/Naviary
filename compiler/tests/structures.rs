use compiler::driver::BuildDir;
use std::{env, fs, process::Command};

#[test]
fn structural_projection_and_patterns_work_across_modules_and_collection() {
    let dir = BuildDir::create(&env::temp_dir()).unwrap();
    fs::write(
        dir.path().join("birds.navi"),
        r#"
export type Named = {name: string, city?: string}
export enum Observation<T> { One(T), Pair(T,T), Empty }
export class Bird(name: string, id: int) {}
"#,
    )
    .unwrap();
    let path = dir.path().join("main.navi");
    fs::write(
        &path,
        r#"
import birds.*;
func describe(x: Named) -> string { x.name + (x.city ?? "!") }
func total(x: Observation<int>) -> int {
    match x { One(v) => v, Pair(a,b) => a+b, Empty => 0 }
}
func main() {
    print(describe({id: 2, name: "Rio"}))
    print(describe(Bird("Pip", 5)))
    print(describe(Named{city: "?", name: "Jo"}))
    print(total(Pair(2,3)) + total(Empty))
    let data = [[1,2,3], [4]]
    let (a,b) = (4,5)
    for row, idx in data.enumerate() {
        print(match row { [x, ...mid, y] => x + mid.length() + y + idx, [x] => x, _ => 0 })
    }
    let mark = ""
    if a == 4 {mark = "ok"} else if b == 7 {print(b)}
    match a {4 => mark = mark+"!", _ => print(a)}
    print(mark)
    print(match '새' { '가'..='힣' => a+b, _ => 0 })
}
"#,
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_naviary"))
        .arg("run")
        .arg(&path)
        .env("NAVIARY_GC_THRESHOLD", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"Rio!\nPip!\nJo?\n5\n5\n4\nok!\n9\n");
    for invalid in [
        "func main(){let x = if true {1} else {false}}",
        "func main(){return if true {1} else {false}}",
        "type A=B type B=A func main(){}",
        "func main(){ let (a,b,c)=(2,3) }",
        "func main(){print(match [1] {[x] | [a,b] => 1, _=>2})}",
        "import birds.*; func f(v:Observation<int>)->int {match v {One(a)=>a}} func main(){}",
        "import birds.*; class Fake:Observation<int>{} func main(){}",
        "class Bird(){private let age:int=3} func f(x:{age:int}){} func main(){f(Bird())}",
    ] {
        fs::write(&path, invalid).unwrap();
        assert!(compiler::modules::check(&path).is_err(), "{invalid}");
    }
}

#[test]
fn an_optional_record_alias_keeps_its_concrete_shape() {
    let dir = BuildDir::create(&env::temp_dir()).unwrap();
    let path = dir.path().join("main.navi");
    fs::write(
        &path,
        r#"type OptionalBird = {age?: int}?
           func inspect(value: {name?: string}) {
               print(value is {name?: int, age?: int})
               print(value is {name?: int, age?: string})
           }
           func main() {let bird = OptionalBird{}; if bird != nil {inspect(bird)}}"#,
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_naviary"))
        .arg("run")
        .arg(path)
        .env("NAVIARY_GC_THRESHOLD", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"true\nfalse\n");
}

#[test]
fn generic_identity_survives_erasure_inheritance_and_callable_values() {
    let directory = BuildDir::create(&env::temp_dir()).unwrap();
    let path = directory.path().join("main.navi");
    fs::write(
        &path,
        r#"interface I {}
interface View<T>:I {}
class Box<T>(v:T):View<T> {}
class Phantom<T>():I {}
class Wrapped<X>(a:X):Box<X[]>([a]) {
    func copy() -> I { Phantom<X>() }
    func wrap<V>(item: V) -> I { Box<V>(item) }
}
class Fixed():View<int[]> {}
class Nest<T>(resident:T):Box<T[]>([resident]) {}
func make<T>(x:T)->I { Box<T>(x) }
func shadow<T>(x:T)->I {Phantom<T>()}
func deep<T>(x:T)->I { Wrapped(x) }
func checker<T>(x:I)->bool {x is Box<T>}
func isInstance<T>(x:I)->bool{x is T}
func choice<T>(v:T)->func()->I{()=>Phantom<T>()}
func main() {
   let x:I=make(1)
   print(x is Box<string>)
   print(x is Box<int>)
   print(checker<int>(x))
   print(checker<string>(x))
   let p:I=shadow("Hi")
   print(p is Phantom<string>?)
   let a:I=deep<int>(2)
   print(a is Box<int[]>)
   print(a is View<int[]>)
   print(a is View<string[]>)
   print(Fixed() is View<int[]>)
   let b=a as Wrapped<int>
   print(b.copy() is Phantom<int>)
   let f:func(string)->I=make
   print(f("bird") is Box<string>)
   let m:func(string)->I=b.wrap
   print(m("egg") is View<string>)
   print(isInstance<View<int[]>>(a))
   print(isInstance<View<string[]>>(a))
   print(choice(1)() is Phantom<int>)
   let nest:I=Nest(7)
   print(nest is {v:int[]})
   print(nest is {v:string[]})
   print((nest as {v:int[]}).v[0])
   print(match b {{v:[value]}=>value,_=>0})
}
"#,
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_naviary"))
        .arg("run")
        .arg(path)
        .env("NAVIARY_GC_THRESHOLD", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        output.stdout,
        b"false\ntrue\ntrue\nfalse\ntrue\ntrue\ntrue\nfalse\ntrue\ntrue\ntrue\ntrue\ntrue\nfalse\ntrue\ntrue\nfalse\n7\n2\n"
    );
}

#[test]
fn inferred_match_uses_the_type_of_arms_that_return_a_value() {
    let directory = BuildDir::create(&env::temp_dir()).unwrap();
    let path = directory.path().join("returning.navi");
    fs::write(
        &path,
        r#"func pick(n:int)->int{const y=if let 1=n{return 6}else{n+4};y}
func decide(n:int)->string{const text=match n{1=>return "before",2=>return "also",_=>"after"};text}
func main(){print(pick(1));print(pick(4));print(decide(1));print(decide(2));print(decide(4))}"#,
    )
    .unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_naviary"))
        .arg("run")
        .arg(&path)
        .output()
        .unwrap();
    assert!(run.status.success(), "{:?}", run.stderr);
    assert_eq!(run.stdout, b"6\n8\nbefore\nalso\nafter\n");
}

#[test]
fn match_coverage_preserves_correlations_in_nested_products() {
    let directory = BuildDir::create(&env::temp_dir()).unwrap();
    let path = directory.path().join("main.navi");
    let source = r#"enum Tree{Branch(Tree,Tree), Leaf(bool)}
enum Pair{P(bool,bool)}
func f(p:Pair)->int{match p {P(true,_)=>1,P(false,true)=>2,P(false,false)=>3}}
func read(t:Tree)->int{match t {Leaf(true)=>1,Leaf(false)=>2,Branch(_,_)=>3}}
func point(x:{a:bool,b:bool})->int{match x {{a:true,...}=>1,{a:false,b:true}=>2,{a:false,b:false}=>3}}
func lists(x:bool[])->int{match x {[]=>1,[true,...]=>2,[false,...[_ ,...]]=>3,[false]=>4}}
func byte(x:i8)->int{match x {-128..0=>0,0.. => 1}}
func main(){print(f(P(false,false)));print(read(Branch(Leaf(true),Leaf(false)))); print(point({a:false,b:true}));print(lists([false,true]));print(byte(-13))}
"#;
    fs::write(&path, source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_naviary"))
        .arg("run")
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"3\n3\n2\n3\n0\n");
    for arm in [
        ",P(false,false)=>3",
        ",Branch(_,_)=>3",
        ",{a:false,b:false}=>3",
        ",[false]=>4",
        ",0.. => 1",
    ] {
        fs::write(&path, source.replace(arm, "")).unwrap();
        assert!(
            compiler::modules::check(&path)
                .err()
                .unwrap()
                .contains("non-exhaustive"),
            "missing arm {arm}"
        );
    }
}

#[test]
fn dynamic_structural_casts_substitute_generic_fields_and_record_shapes() {
    let directory = BuildDir::create(&env::temp_dir()).unwrap();
    let path = directory.path().join("main.navi");
    let source = r#"interface I {}
interface View<T>:I {}
class Box<T>(v:T):View<T> {}
class Sub<U>(v:U[],id:int):Box<U[]>(v) {}
class Private<T>() : I {private let v:int=1}
type TextField={v?:string}
func shape<T>(b:I)->bool {print(b is {v:T?}); b is {v:T}}
func need<T>(b:I)->bool {b is T}
func build<T>(v:T)->{id:int} { return {id:1,v:v} }
func main(){
  let b:I=Box(3)
  print(shape<int>(b));print(shape<string>(b));print(need<{v:int?}>(b));print(b is {v:string?})
  let d:I=Sub([2],3);print(d is {v:int[],id:int});print(d is {v:string[]})
  let r=build("bird"); print(r is {v:string}); print((r as {v:string}).v);print(r is {v:int});print(r is {absent?:string})
  let nested:I=Box(Box(1));print(nested is {v:{v:int}});print(nested is {v:View<int>});print(nested is {v:{v:string}})
  let secret:I=Private<string>();print(secret is {v:int})
  let calls=0
  let subjects:I[]=[b,Box("bird"),secret]
  for subject in subjects {
    print(match subject {TextField{v} if {calls+=1;false}=>"wrong",TextField{v}=>v??"absent",_=>"skip"})
  }
  print(calls)
}
"#;
    fs::write(&path, source).unwrap();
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
    assert_eq!(
        run.stdout,
        b"true\ntrue\nfalse\nfalse\ntrue\nfalse\ntrue\nfalse\ntrue\nbird\nfalse\ntrue\ntrue\ntrue\nfalse\nfalse\nskip\nbird\nabsent\n2\n"
    );
    for cast in [
        "r as {v:int}",
        "b as {v:string?}",
        "b as {v:string?}?",
        "{let view:TextField=b;view.v}",
        "{let data:I[]=[b];let projected:TextField[]=[...data];projected[0].v}",
        "{let view:TextField={};let result=if true {b} else {view};result.v}",
        "{let value:Result<I,string>=Ok(b);let projected:Result<TextField,string>=value;projected}",
    ] {
        fs::write(
            &path,
            source.replace("print(r is {v:int})", &format!("print({cast})")),
        )
        .unwrap();
        let bad = Command::new(env!("CARGO_BIN_EXE_naviary"))
            .arg("run")
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            !bad.status.success()
                && String::from_utf8_lossy(&bad.stderr).contains("invalid type cast"),
            "{cast}"
        );
    }
    fs::write(&path, source.replace(r#",_=>"skip""#, "")).unwrap();
    assert!(
        compiler::modules::check(&path)
            .err()
            .unwrap()
            .contains("non-exhaustive")
    );
}

#[test]
fn lifting_results_into_optionals_keeps_structural_payload_checks() {
    let directory = BuildDir::create(&env::temp_dir()).unwrap();
    let path = directory.path().join("result.navi");
    fs::write(
        &path,
        r#"class Bird(name:string){}
func main(){let r:Result<Bird,string>=Ok(Bird("Rio"));let lifted:Result<Bird,string>?=r;print(lifted!=nil)}"#,
    )
    .unwrap();
    let program = compiler::modules::check(&path).unwrap();
    assert!(
        !compiler::native::Native::lower(&program)
            .program
            .contains("(void)parameter_cast(")
    );

    fs::write(
        &path,
        r#"interface Resident {}
class Named(name:string):Resident {}
class Counted(name:int):Resident {}
class Shelf(mut resident:Resident) {}
type Entry={resident:{name?:string}}
func main(){
    const shelf=Shelf(Named("Rio"))
    let view:Entry=shelf
    let r:Result<Entry,bool>=Ok(view)
    shelf.resident=Counted(4)
    let lifted:Result<Entry,bool>?=r
    print(lifted!=nil)
}"#,
    )
    .unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_naviary"))
        .arg("run")
        .arg(&path)
        .output()
        .unwrap();
    assert!(!run.status.success());
    assert!(run.stdout.is_empty());
    assert!(String::from_utf8_lossy(&run.stderr).contains("invalid type cast"));
}
