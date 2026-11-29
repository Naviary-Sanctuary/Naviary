use compiler::driver::BuildDir;
use std::{env, fs, process::Command};

#[test]
fn language_values_keep_their_width_identity_and_evaluation_order() {
    let dir = BuildDir::create(&env::temp_dir()).unwrap();
    let input = dir.path().join("contracts.navi");
    fs::write(
        &input,
        r#"
        @Service
        class Bird(name:string,age:int){
            constructor(name:string){this.name=name;this.age=4}
            protected func label()->string{this.name}
            func withSuffix(s:string)->string{this.name+s}
        }
        class Chick(name:string):Bird(name,0){
            constructor(){super("Rio",1)}
            func describe()->string{this.label()}
        }
        class Counter(mut n:int){func bump()->string{this.n+=1;"!"}}
        func widen(x:i64)->i64{x}
        func lookup(m:Map<string,int?>,k:string)->Result<int?,string>{Ok(m.get(k)?)}
        func main(){
            let counter=Counter(0)
            let maybe:Bird?
            print(maybe?.withSuffix(counter.bump()) ?? "absent")
            maybe=Bird("x")
            print(maybe?.withSuffix(counter.bump()) ?? "absent")
            print(counter.n)
            let bird:Bird=Chick()
            print(bird is Chick)
            print((bird as Chick).describe())
            print(hasDecorator(Bird("a"),"Service"))
            print(Bird("a").age)
            let small:i8=127
            small+=1
            print(small)
            print(small>>>1)
            let exact:f32=16777216.0
            exact+=1.0
            print(exact==16777216.0)
            let f:float=small
            print(f+0.5)
            let optional:i8?=small
            let widened:float?=optional
            print((widened ?? 0.0)+0.5)
            optional=nil
            widened=optional
            print(widened==nil)
            let edge:i64=-0x8000_0000_0000_0000
            print(edge)
            print(edge / (-1))
            print(edge % (-1))
            let adjacent:i64=9007199254740993
            let power:f64=9007199254740992.0
            if !(adjacent>power && power<adjacent && adjacent!=power) {panic("mixed numeric ordering")}
            let top:i8=127
            let wide:i64=top+1
            print(wide==widen(top+1) && wide == -128)
            let neg:i64= -small
            print(neg == -128)
            let factor:i16=2
            print(top*factor==254 && top<factor*100)
            let rounded:f64=exact+1.0
            print(rounded==16777216.0)
            let start:i64=2147483648
            let range:Range<i64>=start..=(start+1)
            for item in range { print(item) }
            let bytes:i8[]=[127,127]
            let total:i64=bytes.sum()
            let optional_total:i64?=bytes.sum()
            print(total)
            print(widen(bytes.sum()))
            print(optional_total ?? 0)
            let singles:f32[]=[16777216.0,1.0,-16777216.0]
            let sum:f64=singles.sum()
            print(sum)
            let m=Map::new<string,int?>{"nil":nil}
            if let Ok(value)=lookup(m,"nil"){print(value==nil)}
            if let Err(message)=lookup(m,"absent"){print(message)}
        }
    "#,
    )
    .unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_naviary"))
        .arg("run")
        .arg(&input)
        .env("NAVIARY_GC_THRESHOLD", "1")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8(run.stdout).unwrap(),
        "absent\nx!\n1\ntrue\nRio\ntrue\n4\n-128\n64\ntrue\n-127.5\n-127.5\ntrue\n-9223372036854775808\n-9223372036854775808\n0\ntrue\ntrue\ntrue\ntrue\n2147483648\n2147483649\n-2\n-2\n-2\n0\ntrue\nmap key not found\n"
    );
}

#[test]
fn pending_tasks_share_results_and_preserve_suspended_gc_frames() {
    let dir = BuildDir::create(&env::temp_dir()).unwrap();
    let input = dir.path().join("tasks.navi");
    fs::write(
        &input,
        r#"
        class Reading(id:int){}
        class Counter(mut n:int){func next()->int{this.n+=1;this.n}}
        func work(id:int)->Reading{
            let first=Reading(id)
            let count=0
            for i in 0..180 {let temporary=Reading(i);count+=temporary.id%2}
            Reading(first.id+count)
        }
        func reader(t:Task<Reading>)->int{t.await().id}
        func main(){
            let count=Counter(0)
            let jobs:Task<Reading>[]=[]
            for i in 0..12{jobs.append(async work(count.next()))}
            print(count.n)
            let reads:Task<int>[]=[]
            for t in jobs{reads.append(async reader(t));reads.append(async reader(t))}
            let sum=0
            for t in reads{sum+=t.await()}
            print(sum)
            print(jobs[0].await().id)
            let unused=async work(99)
        }
    "#,
    )
    .unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_naviary"))
        .arg("run")
        .arg(input)
        .env("NAVIARY_GC_THRESHOLD", "1")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"12\n2316\n91\n");
}

#[test]
fn static_checks_reject_invalid_calls_casts_and_initializations() {
    let dir = BuildDir::create(&env::temp_dir()).unwrap();
    let input = dir.path().join("invalid.navi");
    for (program, diagnostic) in [
        ("func main(){let n:i8=128}", "exceeds i8"),
        ("func main(){let n:i8=-129}", "exceeds i8"),
        (
            "func main(){let wide:i16?=100; let small:i8?=wide}",
            "expected i8?",
        ),
        ("func main(){let n=3;let x:i8=n}", "expected i8"),
        (
            "class A{private func secret(){}} func main(){A().secret()}",
            "inaccessible",
        ),
        (
            "class A{protected func secret(){}} func main(){A().secret()}",
            "inaccessible",
        ),
        (
            "class A(v:int){constructor(){}} func main(){A()}",
            "initialize",
        ),
        (
            "func f()->int{1} func main(){let n:int=async f()}",
            "expected int",
        ),
        ("func main(){let t=async 5}", "requires a call"),
        (
            "class A{} class B{} func main(){let x=A() as B}",
            "cannot cast",
        ),
    ] {
        fs::write(&input, program).unwrap();
        let error = compiler::modules::check(&input).err().expect(program);
        assert!(error.contains(diagnostic), "{program}: {error}");
    }
}

#[cfg(unix)]
#[test]
fn file_tasks_finish_across_fifo_and_cancel_on_shutdown() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let dir = BuildDir::create(&env::temp_dir()).unwrap();
    let fifo = dir.path().join("channel");
    assert!(
        Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    fs::write(dir.path().join("invalid"), [0xffu8]).unwrap();
    let input = dir.path().join("fifo.navi");
    fs::write(
        &input,
        r#"
        import std.io.{readFile,writeFile};
        class State(mut started:bool){}
        func read(path:string)->string {
            match readFile(path) {Ok(text)=>text,Err(message)=>message}
        }
        func send(path:string,text:string)->bool {
            match writeFile(path,text) {Ok(ok)=>ok,Err(e)=>false}
        }
        func block(path:string,state:State)->string {
            state.started=true;
            read(path)
        }
        func main(){
            let reader=async read("channel");
            let writer=async send("channel","새");
            print(reader.await()); print(reader.await()); print(writer.await());
            let second=async send("channel","done");
            print(read("channel")); print(second.await());
            let invalid=async read("invalid"); print(invalid.await());
            let state=State(false);
            let detached=async block("channel",state);
            while !state.started {}
        }
    "#,
    )
    .unwrap();
    let binary = dir.path().join("fifo-test");
    let build = Command::new(env!("CARGO_BIN_EXE_naviary"))
        .arg("build")
        .arg(&input)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let mut child = Command::new(&binary)
        .current_dir(dir.path())
        .env("NAVIARY_GC_THRESHOLD", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            child.kill().unwrap();
            let output = child.wait_with_output().unwrap();
            panic!(
                "FIFO tasks or shutdown stalled: {}",
                String::from_utf8_lossy(&output.stdout)
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "새\n새\ntrue\ndone\ntrue\nfile contains invalid UTF-8\n"
    );
}
