"""Run feature probes for spec/README.md against the public Naviary executable."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("compiler", type=Path)
parser.add_argument("--bootstrap-report", nargs=2, metavar=("RUNTIME", "OUTPUT"), type=Path,
                    help="inventory the standalone stage using its C runtime and save every result")
options = parser.parse_args()
cli = options.compiler.resolve(strict=True)
if options.bootstrap_report:
    runtime, report = (p.resolve() for p in options.bootstrap_report)
    log = report.open("w", encoding="utf-8", newline="\n")
else:
    log = sys.stdout
readme = (Path(__file__).resolve().parents[2] / "spec/README.md").read_text(encoding="utf-8")
blocks = re.findall(r"^`{3}(?:naviary)?\n(.*?)^`{3}$", readme, re.MULTILINE | re.DOTALL)
builder, chain = blocks[28].split("// Usage")
person, person_usage = blocks[23].split("// Usage")
animals, animals_usage = blocks[24].split("// Polymorphism")
result, result_usage = blocks[32].split("// Usage")
pipeline, pipeline_usage = blocks[37].split("// Custom pipeline-compatible functions")[1].split("getData()")
graphics = "func drawRect(x:int,y:int,w:int,h:int){} func drawText(s:string,x:int,y:int){}"
resources = """
class Data{} class Error{}
class File {func close(){print("close")} func read()->Result<Data,Error>{Ok(Data())}}
class Lock {func release(){print("unlock")}}
class Transaction {func rollback(){print("rollback")} func execute(stmt:string){} func commit(){print("commit")}}
class DB {func begin()->Transaction{Transaction()}}
const db:DB=DB()
func openFile(path:string)->Result<File,Error>{Ok(File())}
func acquireLock()->Lock{Lock()}
func processData(value:Data)->Result<Data,Error>{Ok(value)}
"""
# Each ID starts with the ordinal of its code block in the language specification.
# Run each feature separately so one syntax error cannot mask another feature.
cases = [
    ("01.literals", "", "print(42 + 0xFF + 0b1010 + 0o755); print(3.5)", "800\n3.5\n"),
    *[(f"01.{t}", "", f"let value: {t} = {v}; print(value)", f"{v}\n")
      for t, v in [("i8","3"), ("i16","3"), ("i32","3"), ("i64","3"), ("f32","1.5"), ("f64","1.5")]],
    ("02.bool", "", "let b: bool = true; print(b && !false)", "true\n"),
    ("03.string", "", r'const name = "Rio"; print("안녕, {name}! \"Rio\""); print("line' + '\nbreak")', '안녕, Rio! "Rio"\nline\nbreak\n'),
    ("03.unicode-transform", "", 'let s="\u00a0İ𐐨\u202f".trim(); print(s.toLower()); print(s.toUpper()); print("ß".toUpper()); print("\u200b".trim().length())', "i𐐨\nİ𐐀\nß\n1\n"),
    ("04.nil", "", "let name: string?; print(name == nil)", "true\n"),
    ("05.array", "class Bird(name:string) {}", 'let grid:int[][]=[[1,2],[3,4]]; let birds:Bird[]=[Bird("Rio")]; print(grid[1][0]); print(birds[0].name)', "3\nRio\n"),
    ("06.map", "", 'let m=Map::new<string,int>(); m["a"]=2; m.set("b",3); let value=m.get("b"); print(m["a"]); print(m["b"])', "2\n3\n"),
    ("06.map-literal", "", 'let m=Map::new<string,int>{"a":2}; print(m["a"])', "2\n"),
    ("06.map-propagation-example", 'func read(m:Map<string,int>)->Result<int,string>{Ok(m.get("a")?)}', 'let m=Map<string,int>();m.set("a",2);if let Ok(n)=read(m){print(n)}', "2\n"),
    ("07.tuple", 'func bird()->(age:int,name:string){ (age:2,name:"Rio") }', "let p=bird(); print(p.age); print(p.name)", "2\nRio\n"),
    ("07.destructure", "", 'let (age,name)=(age:2,name:"Rio"); print(age); print(name)', "2\nRio\n"),
    ("08.record", "", 'let p={name:"Rio",age:2}; print(p.name)', "Rio\n"),
    ("08.alias", 'type Bird={name:string, age?:int}', 'let p:Bird={name:"Rio"}; print(p.name)', "Rio\n"),
    ("09.narrow", """
        func guarded(r:Result<int,string>?)->int {
            if r==nil {return 0}
            match r {Ok(v)=>v,Err(_)=>-1}
        }
        type MaybeResult=Result<int,string>?
        func optional(r:MaybeResult?)->int {match r {nil=>0,Ok(v)=>v,Err(_)=>-1}}
    """, """
        let n:int?=4; if n != nil { print(n+1) }; let empty:int?; print(empty ?? 7)
        print(guarded(nil)); print(guarded(Ok(4))); print(guarded(Err("retry")))
        print(optional(nil)); print(optional(Ok(5))); print(optional(Err("retry")))
    """, "5\n7\n0\n4\n-1\n0\n5\n-1\n"),
    ("09.chain", 'class Bird(name:string) {}', 'let b:Bird?=Bird("Rio"); print(b?.name?.length() ?? 0); b=nil; print(b?.name?.length() ?? 0)', "3\n0\n"),
    ("10.variables", "", "count := 0; count += 2; let score:float=1.5; const name=\"Rio\"; print(count); print(score); print(name)", "2\n1.5\nRio\n"),
    ("11.default", "", 'let s:string?; print(s ?? "empty")', "empty\n"),
    ("12.decorator", "@Service\nclass UserService {}", "const s=UserService(); print(1)", "1\n"),
    ("13.function", blocks[12], 'printMessage("x"); const p=divMod(9,4); print(p.0); print(p.1); print(safeDivide(3,0) ?? 8); print(addNumbers(2,3))', "x\n2\n1\n8\n5\n"),
    ("14.typed-lambda", "", "let double=(x:int)->int=>x*2; print(double(3))", "6\n"),
    ("14.inferred-lambda", "", "let add=(a,b)=>a+b; print(add(2,3))", "5\n"),
    ("14.block-lambda", "", 'let f=(s:string)->string=>{let t=s.trim(); t.toUpper()}; print(f(" a "))', "A\n"),
    ("14.map-filter", "", "print([1,2,3].map(x=>x*2).filter(x=>x>2).length())", "2\n"),
    ("14.map-method", "func twice(x:int)->int{x*2}", "let v=[2].map(twice);print(v[0])", "4\n"),
    ("14.filter-method", "func positive(x:int)->bool{x>0}", "print([0,1].filter(positive).length())", "1\n"),
    ("15.parameters", "func n(a:int,b:int,c:int)->int{100*a+10*b+c}", "print(n(1,2,3)); print(n(c:3,a:1,b:2)); print(n(1,2,c:3))", "123\n123\n123\n"),
    ("16.structural-param", 'func greet(x:{name:string})->string{x.name}', 'print(greet({name:"Rio",age:2}))', "Rio\n"),
    ("17.arithmetic", "", "print(3+2); print(5-2); print(3*2); print(6/2); print(7%3); print(2**3); print(-5)", "5\n3\n6\n3\n1\n8\n-5\n"),
    ("18.comparison", "", "print(1==1 && 1!=2 && 1<2 && 2>1 && 1<=1 && 2>=2)", "true\n"),
    ("19.logical", "", 'print(true || (panic("bad") == 0)); print(false && (1 / 0 == 0)); print(!true)', "true\nfalse\nfalse\n"),
    ("20.bitwise", "", "print(5&3); print(5|3); print(5^3); print(~5); print(5<<2); print(20>>2); print((-1>>>1)>0); const a:i32=-1; const b:i64=-1; print(a>>>31); print(b>>>63)", "1\n7\n6\n-6\n20\n5\ntrue\n1\n1\n"),
    ("21.assign", "", "let x=1; x=3; x+=2; x-=1; x*=2; x/=4; x%=3; x**=3; x&=15; x|=3; x^=1; x<<=2; x>>=1; print(x)", "20\n"),
    ("22.spread-array", "", "let a=[1,2]; let b=[...a,3]; print(b.length())", "3\n"),
    ("22.variadic", 'func first(...args:int)->int {args[0]}', "print(first(7,8))", "7\n"),
    ("23.precedence", "", "print(-2**2); print(1+2*3); print(1+2<<2); print(true||false&&false); print(2**3**2)", "4\n7\n12\ntrue\n512\n"),
    ("23.is", 'class Bird {}', 'print(Bird() is Bird)', "true\n"),
    ("23.as", 'class Bird {} class Parrot:Bird {}', 'let b:Bird=Parrot(); let p=b as Parrot; print(p is Parrot)', "true\n"),
    ("24.class", 'class Bird(name:string,mut age:int,email:string?){func grow(){this.age+=1} static func create(n:string)->Bird{ Bird(n,0,nil) } }', 'let b=Bird::create("Rio"); b.grow(); print("{b.name}:{b.age}")', "Rio:1\n"),
    ("24.secondary", 'class Bird(name:string,age:int){constructor(name:string){this.name=name;this.age=0}}', 'print(Bird("Rio").age)', "0\n"),
    ("24.protected", 'class Bird(mut age:int){protected func grow(){this.age+=1} func next(){this.grow()}}', 'let b=Bird(2); b.next(); print(b.age)', "3\n"),
    ("24.omitted-optional", 'class Bird(name:string,age:int,email:string?){}', 'let b=Bird("Rio",2); print(b.email == nil)', "true\n"),
    ("25.inheritance", 'class Bird(name:string){func text()->string{this.name}} class Parrot(name:string):Bird(name){override func text()->string{super.text()+"!"}}', 'let a:Bird[]=[Parrot("Rio"),Bird("Pip")]; for b in a {print(b.text())}', "Rio!\nPip\n"),
    ("25.secondary-super", 'class Bird(name:string){} class Parrot(name:string):Bird(name){constructor(){super("Rio")}}', 'print(Parrot().name)', "Rio\n"),
    ("26.abstract", 'abstract class Shape{abstract func area()->float} class A:Shape{override func area()->float{3.5}}', "let x:Shape=A(); print(x.area())", "3.5\n"),
    ("26.private", 'class C{private func inner()->int{5} func value()->int{this.inner()}}', "print(C().value())", "5\n"),
    ("26.mixed-number", "", "print(2 * 1.5)", "3\n"),
    ("27.interface", 'interface A{func a()->int} interface B{func b()->int} class C:A,B{func a()->int{1}func b()->int{2}} func a(v:A)->int{v.a()} func b(v:B)->int{v.b()}', "let c=C(); print(a(c)+b(c))", "3\n"),
    ("27.interface-source", "class Rectangle(x:int,y:int,width:int,height:int){} func drawRect(x:int,y:int,w:int,h:int){} func drawText(s:string,x:int,y:int){}\n" + blocks[26], 'let button=Button(0,0,"A",50,50); let d:Drawable=button; let c:Clickable=button; d.draw(); c.onClick(2,3); print(d.getBounds().width)', "Button A clicked at (2, 3)\n50\n"),
    ("28.generics", 'class Box<T>(mut items:T[]){func add(v:T){this.items.append(v)} func get(i:int)->T?{this.items.get(i)} func echo<U>(u:U)->U{u}}', 'let b=Box<int>([]); b.add(4); print(b.get(0) ?? 0); print(b.echo<string>("x"))', "4\nx\n"),
    ("28.function-param", 'func apply<T,U>(x:T,f:func(T)->U)->U{f(x)} func double(x:int)->int{x*2}', 'print(apply(2,double))', "4\n"),
    ("28.empty-constructor-example", 'class Container<T>(mut items:T[]){}', 'let b=Container<int>();print(b.items.length())', "0\n"),
    ("29.chain", 'class Text(mut s:string){func add(t:string)->Text{this.s+=t;this} func value()->string{this.s}}', 'print(Text("").add("A").add("B").value())', "AB\n"),
    ("29.chain-source", builder, chain + "\nprint(result)", "Hello World!\n\n"),
    ("30.conditional-source", 'class User{func isValid()->bool{true}} func process(u:User){print("valid")}', "let score=78; let user=User();\n" + blocks[29] + "\nprint(grade)", "valid\nC\n"),
    ("30.condition", "", 'let n=75; let grade=if n>=90 {"A"} else if n>=70 {"C"} else {"F"}; if grade=="C" {print(grade)}', "C\n"),
    ("31.loops", "", "let x=0; for i in 0..3{x+=i}; for i in 0..=2{x+=i}; for v in [2,3]{x+=v}; while x<12{x+=1}; loop{if x==13{break}; x+=1}; print(x)", "13\n"),
    ("31.enumerate", "", 'for v,i in ["a","b"].enumerate(){print("{i}:{v}")}', "0:a\n1:b\n"),
    ("31.while-let", 'func pull(n:int)->Result<int,string>{if n==0 {Error("end")} else {Ok(n)}}', "let n=2; while let Ok(v)=pull(n){print(v);n-=1}", "2\n1\n"),
    ("32.pattern", 'func label(x:int)->string{match x {0=>"zero", 1..3=>"low", 3..=4=>"middle", y if y>4=>"high", _=>"other"}}', "for n in [0,1,3,5,-1]{print(label(n))}", "zero\nlow\nmiddle\nhigh\nother\n"),
    ("32.if-let", 'func value()->Result<int,string>{Ok(5)}', "if let Ok(n)=value(){print(n)}", "5\n"),
    ("32.named-pattern", 'class Bird(age:int){}', 'print(match Bird(3){Bird{age,..} if age>2=>"adult",_=>"other"})', "adult\n"),
    ("32.record-pattern", "", 'let p={name:"Rio",age:3}; print(match p {{name:"Rio",...}=>"found",_=>"other"})', "found\n"),
    ("32.record-pattern-only", 'class Bird(name:string){}', 'print(match Bird("Rio"){{name:"Rio",...}=>"found",_=>"other"})', "found\n"),
    ("32.array-pattern", "", "print(match [1,2,3]{[first,...rest]=>first+rest.length(),_=>0})", "3\n"),
    ("32.array-middle", "", "print(match [1,2,3,4]{[first,...middle,last]=>first+middle.length()+last,_=>0})", "7\n"),
    ("32.char-range", "", """print(match 'b'{'a'..'z'=>"letter",_=>"other"})""", "letter\n"),
    ("32.open-range", "", 'print(match 27{20.. => "adult",_=>"child"})', "adult\n"),
    ("32.alias", "", "print(match 15{13..20 as n=>n,_=>0})", "15\n"),
    ("32.alternative", "", 'print(match "hi"{"hello" as s | "hi" as s=>s,_=>""})', "hi\n"),
    ("32.alternative-only", "", 'print(match "hi"{"hello" | "hi"=>"yes",_=>"no"})', "yes\n"),
    ("33.result", 'func divide(a:int,b:int)->Result<int,string>{if b==0{Error("zero")}else{Ok(a/b)}}', "for b in [0,2]{match divide(6,b){Ok(x)=>print(x), Error(e)=>print(e)}}", "zero\n3\n"),
    ("33.enum-declaration", "enum Result<T,E>{Ok(T),Error(E)}", "print(1)", "1\n"),
    ("34.try", 'func d(x:int)->Result<int,string>{if x==0{Error("zero")}else{Ok(x)}} func next(x:int)->Result<int,string>{let n=d(x)?;Ok(n+1)}', "for x in [0,4]{match next(x){Ok(n)=>print(n),Err(s)=>print(s)}}", "zero\n5\n"),
    ("34.match-return", 'func pass(v:Result<int,string>)->Result<int,string>{let n=match v{Ok(n)=>n,Err(e)=>return Err(e)};Ok(n)}', 'match pass(Error("bad")){Ok(n)=>print(n),Err(e)=>print(e)}', "bad\n"),
    ("36.defer", 'func f(){defer print("3");defer print("2");defer print("1");print("0")}', "f()", "0\n1\n2\n3\n"),
    ("36.defer-error", 'func source()->Result<int,string>{Error("bad")} func f()->Result<int,string>{defer print("close");let n=source()?;Ok(n)}', "match f(){Ok(n)=>print(n),Err(e)=>print(e)}", "close\nbad\n"),
    ("36.defer-if", 'func f(){let ok=false;defer if !ok {print("undo")};ok=true;print("saved")}', "f()", "saved\n"),
    ("37.async", "func fetch(n:int)->int{n}", "let t=async fetch(3); print(t.await())", "3\n"),
    ("37.task-type", "func join(t:Task<int>)->int{t.await()}", "print(1)", "1\n"),
    ("38.pipeline", 'func twice(x:int)->int{x*2} func sub(x:int,y:int)->int{x-y}', 'print(5 |> twice |> sub(3))', "7\n"),
    ("38.pipe-lambda", "", 'print(5 |> (x=>x+1))', "6\n"),
    ("38.pipe-match", 'func value()->Result<int,string>{Ok(3)}', 'value() |> match {Ok(n)=>print(n),Err(e)=>print(e)}', "3\n"),
    ("38.curry", "", 'let add=x=>y=>x+y; print(5 |> add(3))', "8\n"),
    ("38.string-pipe", 'import std.strings.{toUpper,split,join};', 'print("hello world" |> toUpper |> split(" ") |> join("-"))', "HELLO-WORLD\n"),
    ("38.aggregate", "", 'let data=[1,2]; print(data.sum())', "3\n"),
    ("38.reduce", "func add(a:int,b:int)->int{a+b}", 'print([1,2] |> reduce(add,0))', "3\n"),
    ("39.pipe-rules", 'func id<T>(x:T)->T{x} func twice(x:int)->int{x*2}', '1+2 |> id |> twice |> print', "6\n"),
    ("39.pipe-right-add", 'func twice(x:int)->int{x*2}', 'print(1 |> twice + 2)', "4\n"),
    ("40.module-path", 'import models.bird as bird;', 'print(bird.twice(7))', "14\n"),
    ("41.exports", 'import facades.public_api as api;', 'print(api.value(2) + api.ANSWER); print(api.Bird("R").name)', "46\nR\n"),
    ("41.wildcard-and-module", 'import facades.stars.*; import facades.via as api;', 'print(twice(3)); print(api.bird.ANSWER)', "6\n42\n"),
    ("41.bare-fields", 'class Vector{x:float,y:float}', 'print(Vector(1.0,2.0).x)', "1\n"),
    ("41.std-trig", 'import std.math.{sin,cos};', 'print(sin(0.0)+cos(0.0))', "1\n"),
    ("42.imports", 'import {models.bird.{twice,ANSWER}, models.bird.Bird as Pet};', 'print(twice(3)+ANSWER); print(Pet("Rio").name)', "48\nRio\n"),
    ("42.plain-import", 'import models.bird;', 'print(bird.twice(2));print(models.bird.twice(3))', "4\n6\n"),
    ("12.metadata", blocks[11], 'print(hasDecorator(UserService(),"Service"));print(hasDecorator(UserService(),"Missing"))', "true\nfalse\n"),
    ("22.spread-values", "func sum(...xs:int)->int {xs.sum()} func apply(f:func(...int)->int)->int{f(1,2,3)}", "let f=sum;let xs=[2,4];print(f(1,...xs));print(apply(f))", "7\n6\n"),
    ("23.reified-optional", "interface I{} class Box<T>(v:T):I{} func make<T>(v:T)->I{Box(v)}", "let i:I=make(1);let n:I?;print(i is Box<string>?);print(i is Box<int>);print(n is Box<string>?);print((i as Box<int>).v)", "false\ntrue\ntrue\n1\n"),
    ("23.structural-cast", "class Bird(name:string){} interface I{} class Box<T>(v:T):I{}", 'let n: {id:int}={id:1,name:"Rio"};print(n is {name:string, id:int});print((n as {id:int,name:string}).name);print((Bird("Pip") as {name:string}).name);let b:I=Box(3);print(b is {v:int});print(b is {v:string})', "true\nRio\nPip\ntrue\nfalse\n"),
    ("24.class-source", person, person_usage+'\nprint(greeting);print(anonymous.greet())', "Hello, I'm Alice\nHello, I'm Anonymous\n"),
    ("25.inheritance-source", animals, animals_usage, "Woof!\nSome sound\n"),
    ("26.shape-source", blocks[25], 'let s:Shape=Rectangle(1,2,3,4);s.move(2,1);print(s.getPosition().0);print(s.area());print(s.perimeter())', "3\n12\n14\n"),
    ("27.shapes-and-interfaces", blocks[25]+graphics+blocks[26], 'let b=Button(0,0,"A",50,50);let d:Drawable=b;let c:Clickable=b;d.draw();c.onClick(2,3);print(d.getBounds().area())', "Button A clicked at (2, 3)\n2500\n"),
    ("28.container-source", blocks[27], 'let c=Container<int>();c.add(2);c.add(3);let m=c.map(x=>toString(x*2));m.forEach(x=>print(x));print(m.get(9)??"empty")', "4\n6\nempty\n"),
    ("32.pattern-source", 'class User(name:string,age:int){} class Point(x:int,y:int){} func tryOperation()->Result<int,string>{Ok(7)} func process(head:int,tail:int[])->string{"{head}:{tail.length()}"}', blocks[31]+"""
        print(description); print(role); print(sign); print(ageGroup); print(processed); print(position);
        print(elements); print(kind); print(pointDescription); print(listDescription); print(salutation); print(ageDescription); print(startsWithOne)
    """, "Success: 7\nsmall\nAdministrator\npositive even\nadult\n1:2\nother\nfirst: 1, middle: 1, last: 3\nlowercase\ny-axis point at 2\nlist starting with 1, length 3\ngreeting: hi\nadult of age 20\none\n"),
    ("40.both-extensions", "import models.wings; import models.bird;", "print(wings.count()+bird.twice(1))", "4\n"),
    ("33.result-source", result, result_usage, "Result: 5\nSuccess: 5\n"),
    ("36.resource-source", resources+blocks[35], 'if let Ok(data)=processFile("test"){print("done")};example();transaction()', "unlock\nclose\ndone\n0\n1\n2\n3\ncommit\n"),
    ("38.summary-source", 'class Summary(total:int,average:int,count:int){} func getData()->int[]{[1,-2,3]} func display(s:Summary){print(s.total);print(s.average);print(s.count)}'+pipeline, "getData()"+pipeline_usage, "4\n1\n3\n"),
    ("38.global-curry", "func subtract(x:int)->func(int)->int{y=>x-y}", "print(5 |> subtract(3))", "-2\n"),
    ("38.inferred-callback", "", 'let twice=(f,x)=>f(f(x));print(twice(s=>s+"!","a"))', "a!!\n"),
]

# These programs are invalid by the written rule; require the relevant diagnostic.
invalid = [
    ("03.immutable-string", "", 'let s="bird"; s[0]="B"', "indexable"),
    ("06.invariance", "class Bird{} class Parrot:Bird{} func fill(m:Map<string,Bird>){}", 'let m=Map<string,Parrot>(); fill(m)', "expected Map<string"),
    ("22.static-access", 'class Bird{func label()->string{"Rio"}}', 'print(Bird()::label())', "static"),
    ("10.const", "", "const n=1; n=2", "mutable"),
    ("10.annotated", "", 'let n:int="x"', "expected int"),
    ("11.nonoptional", "", "let n:int", "initializer"),
    ("11.const-default", "", "const n:string?", "initializer"),
    ("26.abstract-new", "abstract class A{abstract func f()}", "let a=A()", "cannot instantiate abstract type"),
    ("32.exhaustive", "", 'print(match true {true=>1})', "non-exhaustive"),
    ("34.optional-try", 'func f(n:int?)->Result<int,string>{Ok(n?)}', "print(1)", "Result operand"),
    ("34.outside-result", "func f()->Result<int,string>{Ok(1)}", "let n=f()?", "enclosing Result"),
    ("39.nonfunction", "", "let n=3 |> 10", "function"),
    ("42.visibility", "import models.bird.internal;", "print(internal(2))", "does not export"),
    ("24.partial-self", "class Bird(v:int){constructor(){this.v=inspect(this)}} func inspect(b:Bird)->int{b.v}", "", "before initialization"),
    ("24.partial-capture", "class Bird(v:int){constructor(){this.v=inspect(()=>this)}} func inspect(f:func()->Bird)->int{f().v}", "", "before initialization"),
    ("24.partial-super", "class Base(n:int){} class Bird(n:int):Base(n){constructor(){super(this.n)}}", "", "before initialization"),
    ("24.partial-method", "class Bird(v:int){constructor(){this.v=this.read()} func read()->int{this.v}}", "", "before initialization"),
    ("26.inherited-visibility", "interface Runner{func run()->int} class Parent{private func run()->int{1}} class Child:Parent,Runner{}", "", "visibility"),
]

with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp) / "src"
    (root / "models").mkdir(parents=True)
    (root / "facades").mkdir()
    (root / "models/wings.nv").write_text("export func count()->int{2}", encoding="utf-8")
    (root / "models/bird.navi").write_text("""
        export class Bird(name:string){}
        export const ANSWER=42
        func twice(n:int)->int{n*2}
        export { twice };
        func internal(n:int)->int{n+1}
    """, encoding="utf-8")
    (root / "facades/public_api.navi").write_text("""
        export models.bird.twice as value;
        export {models.bird.{ANSWER,Bird}};
    """, encoding="utf-8")
    (root / "facades/stars.navi").write_text("export models.bird.*;", encoding="utf-8")
    (root / "facades/via.navi").write_text("export models.bird;", encoding="utf-8")
    source = root / "main.navi"
    failures = 0
    diagnostics = {entry[0] for entry in invalid}
    runtime_errors = [
        ("35.panic", blocks[34], 'assertPositive(-1); print("unreachable")', "Expected positive number, got -1"),
        ("23.generic-cast", "interface I{} class Box<T>():I{}", 'let erased:I=Box<int>();print(erased as Box<string>)', "invalid type cast"),
        ("23.nil-numeric-cast", "", "let maybe:int?;let n=maybe as int;print(n)", "invalid type cast"),
    ]
    errors = {entry[0] for entry in runtime_errors}
    if {int(entry[0][:2]) for entry in [*cases, *invalid, *runtime_errors]} != set(range(1, len(blocks) + 1)):
        sys.exit("The conformance suite must exercise every source block in the language specification")
    run_options = dict(cwd=root, capture_output=True, encoding="utf-8",
                       env={**os.environ, "NAVIARY_GC_THRESHOLD": "1"}, timeout=20)
    for name, declarations, body, expected in [*cases, *invalid, *runtime_errors]:
        source.write_text(declarations + "\nfunc main(){\n" + body + "\n}\n", encoding="utf-8")
        command = "check" if name in diagnostics else "run"
        try:
            if options.bootstrap_report:
                result = subprocess.run([cli], input=source.read_text(encoding="utf-8"), **run_options)
                # The stage writes generated C to stdout, including partial output on a rejected source.
                if command == "check" or result.returncode:
                    result.stdout = ""
                if name in errors and result.returncode:
                    failures += 1
                    print("GAP ", name, f"rejected before execution: {result.stderr.strip()}", file=log)
                    continue
                if command == "run" and result.returncode == 0:
                    # A timed-out compiler driver can leave its linker finishing the previous probe.
                    app = Path(tmp) / (name + (".exe" if os.name == "nt" else ""))
                    link = ["-Wl,-Bstatic,-lwinpthread,-Bdynamic"] if os.name == "nt" else []
                    native = subprocess.run([os.environ.get("CLANG") or os.environ.get("CC") or "clang",
                                             "-std=c11", "-O2", "-Wall", "-Werror", "-I"+str(runtime),
                                             "-x", "c", "-", "-x", "none", runtime/"libnaviary_runtime.a",
                                             *link, "-pthread", "-lm", "-o", app], input=result.stdout, **run_options)
                    if native.returncode:
                        failures += 1
                        print("GAP ", name, f"native build failed: {native.stderr.strip()}", file=log)
                        continue
                    result = subprocess.run([app], **run_options)
            elif name in errors:
                checked = subprocess.run([cli, "check", source], **run_options)
                if checked.returncode:
                    failures += 1
                    detail = checked.stderr.strip().replace(str(root.resolve()) + "/", "")
                    print("GAP ", name, f"rejected before execution: {detail}", file=log)
                    continue
            if not options.bootstrap_report:
                result = subprocess.run([cli, command, source], **run_options)
        except subprocess.TimeoutExpired as error:
            failures += 1
            print("GAP ", name, f"{Path(error.cmd[0]).name} timed out after {error.timeout} seconds", file=log)
            continue
        if name in diagnostics or name in errors:
            passed = result.returncode == 1 and expected in result.stderr and not result.stdout
        else:
            passed = result.returncode == 0 and result.stdout == expected
        if passed:
            print("PASS", name, file=log)
        else:
            failures += 1
            detail = result.stderr.strip().replace(str(root.resolve()) + "/", "")
            if not detail and name in diagnostics:
                detail = "checker accepted a program that should be rejected"
            print("GAP ", name, detail or f"exit {result.returncode}, stdout {result.stdout!r}, expected {expected!r}", file=log)
    total = len(cases) + len(invalid) + len(runtime_errors)
    print(f"{total} probes, {failures} gaps", file=log)
    if options.bootstrap_report:
        log.close()
        print(f"Self-hosted conformance inventory recorded {total} probes and {failures} gaps.")
        if failures:
            for line in report.read_text(encoding="utf-8").splitlines():
                if line.startswith("GAP "):
                    print(line, file=sys.stderr)
    sys.exit(1 if failures else 0)
