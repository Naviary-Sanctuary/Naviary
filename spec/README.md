# Naviary

## Core Philosophy

High developer productivity, stable, powerful, and syntactically elegant language

## Goals

1. Compile to native binaries through LLVM
2. Provide strong static typing with ergonomic inference
3. Support anonymous records / structural object types
4. Keep syntax simple and low-friction
5. Support self-hosting compiler development
6. Provide object-oriented programming by default with functional composition tools
7. Support Result-based error handling, optional types, and pattern matching
8. Offer predictable performance with a small native runtime
9. Provide lightweight task-based concurrency as a runtime feature
10. Interoperate with C ABI and native system libraries
11. Ship with formatter, test runner, package manager, and diagnostics-first tooling

## Types

### Numeric Types

```
// integer types
i8, i16, i32, i64
// float types
f32, f64

// aliases (convenience)
int     // alias decided by build target (i64 on 64-bit targets; i32 on 32-bit)
float   // alias to f64

// Literals
let a = 42          // int
let b = 3.14        // float
let c = 0xFF        // int (hexadecimal)
let d = 0b1010      // int (binary)
let e = 0o755       // int (octal)
```

Signed integer arithmetic wraps at its result width. An annotated integer literal must fit its destination. Widening integers and converting an integer to a floating-point argument are implicit. A conversion preserves the value computed at the original width. For example, with `x: i8 = 127`, assigning `x + 1` to an `i64` stores `-128`. An `f32` expression rounds to single precision before promotion to `f64`. Converting an integer to `f32` rounds the integer directly to single precision. In arithmetic with an `f32` and an integer, the integer converts to `f32` before the operation. Comparisons between an integer and a floating-point value use their original values. An explicit `as` conversion selects a narrower numeric width.

For floating-point values, `std.math.min` chooses −0 and `std.math.max` chooses +0 when their arguments are opposite signed zeros, in either order.

An integer range retains the common width of its endpoints. For example, iterating a `Range<i64>` yields `i64` even on a 32-bit target. Its length must fit the target's `int`.

### Boolean

```
bool // true or false
```

### String

```
string  // UTF-8, immutable

let name = "Naviary"
let message = "Hello, {name}!"  // Interpolation expressions can contain string and character literals.
let multiline = "
    This is a
    multiline string
    "
let escaped = "\"Mr.arthur\" is good man"
```

String length and indexing count Unicode scalar values. The standard `trim` operation removes the Unicode 17.0 `White_Space` property from both ends. `toUpper` and `toLower` apply that version's simple, single-scalar case mappings. For example, `İ` maps to `i` in lowercase, and `ß` keeps its value in uppercase. These operations use the same tables on every target. [Unicode character properties](https://www.unicode.org/Public/17.0.0/ucd/PropList.txt) · [Unicode character mappings](https://www.unicode.org/Public/17.0.0/ucd/UnicodeData.txt)

### Special Types

```
nil // null value, default for all optional types
```

### Array (Dynamic Array)

```
int[]               // Array of integers
string[][]          // 2D array of strings
User[]              // Array of User objects

let numbers = [1, 2, 3, 4, 5]
let matrix = [[1, 2], [3, 4]]
```

Array and list indexing uses the target's `int` type. An index expression of a narrower signed integer type widens to `int` on reads and writes.

### Map (HashMap)

```
// Invariant by default
Map<string, int>    // String key, int value
Map<int, User>      // Integer key, User value

let scores = Map::new<string, int>{
    "Math": 95,
    "Science": 87
}

scores["English"] = 92
let math = scores["Math"]
scores.set("History", 50)
let value = scores.get("History")?
```

Map literals, indexing, and method calls use the declared key type for the key expression. A map index or plain `get(key)` returns `V?`. Checked lookup uses `require(key) -> Result<V,string>`. Direct `get(key)?` uses checked lookup in a Result-returning function. A present key carrying nil succeeds when the map value type is optional.

### Tuple

```
(age:int, name:string) // Named tuple

let person = (age:10, name:"arthur") // Named tuple
let (age, name) = person // Destructuring
```

### Anonymous Struct

```
// Object literal - structure fixed at compile time
let person = {
    name: "Alice",
    age: 30
}
// Type: { name: string, age: int }
// person.email = "..." // Error! Cannot add fields

// Type alias definition
type Person = {
    name: string
    age: int
    email?: string  // Optional field
}
```

A structural view reads the public fields of the original value. A missing optional field reads as `nil`. A present field must have a compatible declared type, even when its current value is `nil`. For example, an object whose public field is declared `int?` fails an `is {label: string?}` test when that field is named `label`. A checked cast or implicit conversion through an interface raises a runtime type error on that mismatch. A structural view preserves object identity and follows changes made through other references. A later read of a nested view checks the replacement value against the requested type.
When an existing view is converted to a narrower structural type, the conversion checks the selected fields against their current values. A writable alias may have replaced a nested value since the view was created. An incompatible argument raises a type error before control enters the called function.


### Optional

```
int?                // nil or int
string?             // nil or string
User?               // nil or User

let maybe: int? = nil
let surely: int? = 42

// nil check
if maybe != nil {
    print(maybe)    // Auto-unwrapped
}

// Nil-coalescing operator
let value = maybe ?? 0

// Optional chaining
let name = user?.name
let length = user?.name?.length()

// Nil-coalescing operator (??) provides a default value when nil
let value = nothing ?? 0 // nothing is nil, so value is 0
```

Testing a local optional against `nil` narrows its type in the branch where it has a value. A `while x != nil` condition tests the binding again before each iteration. Inside a loop, an earlier guard remains valid across an iteration only when every path returning to the loop preserves the non-nil value. A nullable assignment on a path that breaks out of the loop can affect uses after the loop. A fact derived from a loop guard or a branch that exits early lets an expression use the present value. An unannotated copy of the binding still infers its declared optional type, and the binding continues to accept optional access and coalescing. A mutable binding shared with a closure requires a fresh value whose type can be checked independently. After a nil guard exits the function, the `Ok` and `Err` arms cover a present `Result<T,E>`. If the subject can still be nil, an exhaustive match also covers `nil` or uses a catch-all arm. Applying `?` to an optional type alias still has one observable `nil` value.

### Variables

```
// Short mutable local declaration with type inference
counter := 0
counter += 1

// Mutable declaration
let score: float = 0.0

// Immutable constants
const pi = 3.14159
const name = "Alice"
const maxSize = 1000
const version = "1.0.0"

// Type annotation
let age: int = 30
```

### Default

naviary has no default value assignment if there is no optional operator.

```naviary
let x: string? // x == nil
let x: string // Compile Error: non-optional variables require an initializer.
const x: string // Compile Error: constants require an initializer.
```

### Decorator

```naviary
@Service
class UserService {}
```

A class decorator is a named metadata annotation. `hasDecorator(instance, "Service")` queries the annotation on the concrete class.

### Functions

#### Basic Functions

```
// Function declaration
func addNumbers(a: int, b: int) -> int {
    a + b  // Last expression is automatically returned
}

// Function with no return value
func printMessage(msg: string) {
    print(msg)
}

// Multiple return values
func divMod(a: int, b: int) -> (int, int) {
    (a / b, a % b)
}

// Early return
func safeDivide(a: int, b: int) -> int? {
    if b == 0 {
        return nil
    }
    a / b
}
```

#### Arrow Functions (Lambdas)

```
// Single expression
let double = (x: int) -> int => x * 2
let add = (a, b) => a + b  // Type inference

// Multiple statements
let process = (data: string) -> string => {
    let trimmed = data.trim()
    let upper = trimmed.toUpper()
    upper  // Last expression returned
}

// In higher-order functions
numbers.map(x => x * 2)
      .filter(x => x > 10)
```

#### Parameter Specification

```
func createConnection(host: string, port: int, timeout: int) -> Connection {
    // ...
}

// Various calling methods
let conn1 = createConnection("localhost", 8080, 30)  // Positional

let conn2 = createConnection(
    host: "localhost",
    port: 8080,
    timeout: 30
)  // Named parameters

let host = "localhost"
let port = 8080
let conn3 = createConnection(host, port, timeout: 30)  // Mixed
```

#### Accepting Anonymous Objects

```naviary
func greet(x: { name: string }) -> string {
    "hello, {x.name}!"
}
```

### Operators

#### Arithmetic Operators

```naviary
// Basic arithmetic
+   // Addition: 3 + 2 = 5
-   // Subtraction: 5 - 2 = 3
*   // Multiplication: 3 * 2 = 6
/   // Division: 6 / 2 = 3
%   // Modulus: 7 % 3 = 1
**  // Exponentiation: 2 ** 3 = 8

// Unary operators
-x  // Negation: -5
```

#### Comparison Operators

```naviary
==  // Equal: a == b
!=  // Not equal: a != b
<   // Less than: a < b
>   // Greater than: a > b
<=  // Less than or equal: a <= b
>=  // Greater than or equal: a >= b
```

#### Logical Operators

```naviary
&&  // AND: true && false = false
||  // OR: true || false = true
!   // NOT: !true = false
```

#### Bitwise Operators

```naviary
&   // AND: 5 & 3 = 1
|   // OR: 5 | 3 = 7
^   // XOR: 5 ^ 3 = 6
~   // NOT: ~5 = -6
<<  // Left shift: 5 << 2 = 20
>>  // Right shift: 20 >> 2 = 5
>>> // Unsigned right shift
```

#### Assignment Operators

```naviary
=   // Basic assignment: x = 5

// Compound assignment
+=  // x += 3  (x = x + 3)
-=  // x -= 3  (x = x - 3)
*=  // x *= 3  (x = x * 3)
/=  // x /= 3  (x = x / 3)
%=  // x %= 3  (x = x % 3)
**= // x **= 3 (x = x ** 3)

// Bitwise compound assignment
&=  // x &= 3
|=  // x |= 3
^=  // x ^= 3
<<= // x <<= 3
>>= // x >>= 3
```

#### Special Operators

```naviary
// Optional-related
?   // Optional type: int?
?.  // Optional chaining: user?.name
??  // Nil-coalescing: value ?? defaultValue

// Range
..  // Exclusive range: 0..10 (0 to 9)
..= // Inclusive range: 0..=10 (0 to 10)

// Member access
.   // Member access: object.field
::  // Static access: Class::method()

// Functional
|>  // Pipeline: value |> func
=>  // Arrow function: x => x * 2

// Pattern matching
_   // Wildcard: match x { _ => "default" }

// Spread
... // Variadic arguments, spread: func(...args), [...arr]
```

A positional spread supplies its array elements in order. Generic calls infer type arguments from the element type. A call checks the expanded argument count at runtime when the length is unknown during compilation.

#### Operator Precedence

```naviary
1.  ()  []  .  ?.  ::           // Grouping, access
2.  !  ~  -  +                  // Unary
3.  **                          // Exponentiation
4.  *  /  %                     // Multiplication, division
5.  +  -                        // Addition, subtraction
6.  <<  >>  >>>                 // Shift
7.  ..  ..=                     // Range
8.  <  >  <=  >=                // Comparison
9.  ==  !=                      // Equality
10. &                           // Bitwise AND
11. ^                           // Bitwise XOR
12. |                           // Bitwise OR
13. is  as                      // Type
14. &&                          // Logical AND
15. ||                          // Logical OR
16. ??                          // Nil-coalescing
17. |>                          // Pipeline
18. =  +=  -=  *=  etc.         // Assignment

// Examples
a + b * c    // (a + (b * c))
x || y && z  // (x || (y && z))
```

### Classes

#### Basic Class

```naviary
class Person(
    name: string
    mut age: int        // Mutable field
    email: string?      // Optional field
) {
    // secondary constructor
    constructor(name: string, age: int, email: string?) {
        this.name = name
        this.age = age
        this.email = email
    }

    // Method, public by default
    func greet() -> string {
        "Hello, I'm {this.name}"
    }

    protected func birthday() {
        this.age += 1
    }

    // Static method
    static func create(name: string) -> Person {
        Person(name, 0, nil)
    }
}

// Usage
let person = Person("Alice", 30)
let greeting = person.greet()
let anonymous = Person::create("Anonymous")
```

Constructor arguments of optional type may be omitted and default to nil. An omitted array argument receives a new empty array. The initial value rule for a nonoptional local still applies. Constructor fields require `mut` for writes after construction. A secondary constructor can initialize read-only fields and can explicitly initialize its concrete base with a leading `super(...)`.

#### Inheritance

```naviary
class Animal(name: string) {
    func speak() -> string {
        "Some sound"
    }

    func move() {
        print("{this.name} is moving")
    }
}

class Dog(name:string, breed: string): Animal(name) {

    // secondary constructor
    constructor(name: string, breed: string) {
        super(name)
        this.breed = breed
    }

    // Method override
    override func speak() -> string {
        "Woof!"
    }

    func wagTail() {
        print("{this.name} is wagging tail")
    }
}

// Polymorphism
let animals: Animal[] = [
    Dog("Buddy", "Golden"),
    Animal("Generic")
]

for animal in animals {
    print(animal.speak())
}
```

#### Abstract Class

```naviary
abstract class Shape(mut x: int, mut y: int) {
    // Abstract methods
    abstract func area() -> float
    abstract func perimeter() -> float

    // Regular method
    func move(dx: int, dy: int) {
        this.x += dx
        this.y += dy
    }

    func getPosition() -> (int, int) {
        (this.x, this.y)
    }
}

class Circle(x:int, y:int, radius: float): Shape(x,y) {
    override func area() -> float {
        this.getPI() * this.radius * this.radius
    }

    override func perimeter() -> float {
        2 * this.getPI() * this.radius
    }

    private func getPI() -> float {
        3.14159
    }
}

class Rectangle(x: int, y: int, width: float, height: float): Shape(x,y) {
    override func area() -> float {
        this.width * this.height
    }

    override func perimeter() -> float {
        2 * (this.width + this.height)
    }
}
```

#### Interface

```naviary
interface Drawable {
    func draw()
    func getBounds() -> Rectangle
}

interface Clickable {
    func onClick(x: int, y: int)
}

// Interface implementation
class Button(x: int, y: int, label: string, width:int, height:int): Drawable, Clickable {
    func draw() {
        // Access fields using this
        drawRect(this.x, this.y, this.width, this.height)
        drawText(this.label, this.x + 10, this.y + 15)
    }

    func getBounds() -> Rectangle {
        Rectangle(this.x, this.y, this.width, this.height)
    }

    func onClick(x: int, y: int) {
        if this.contains(x, y) {
            print("Button {this.label} clicked at ({x}, {y})")
        }
    }

    func contains(x: int, y: int) -> bool {
        x >= this.x && x <= this.x + this.width &&
        y >= this.y && y <= this.y + this.height
    }
}
```

#### Generic Class

Class, interface, enum, function and method declarations share the same rules for type parameter names. The built-in names `bool`, `string`, `void`, `int`, `float`, `i8`, `i16`, `i32`, `i64`, `f32`, `f64`, `Map`, `List`, `Set`, `Range`, `Result` and `Task`, and the receiver names `this` and `super`, are reserved even when the declaration never uses that parameter.

```naviary
class Container<T>(mut items: T[]) {
    func add(item: T) {
        this.items.append(item)
    }

    func get(index: int) -> T? {
        if index < this.items.length() {
            this.items[index]
        } else {
            nil
        }
    }

    func map<U>(transform: func(T) -> U) -> Container<U> {
        let result = Container<U>()
        for item in this.items {
            result.add(transform(item))
        }
        result
    }

    func forEach(action: func(T)) {
        for item in this.items {
            action(item)
        }
    }
}
```

#### Method Chaining

```naviary
class StringBuilder(mut buffer: string) {
    func append(text: string) -> StringBuilder {
        this.buffer += text
        this  // Return this for chaining
    }

    func appendLine(text: string) -> StringBuilder {
        this.buffer += text + "\n"
        this
    }

    func toString() -> string {
        this.buffer
    }
}

// Usage
let result = StringBuilder("")
    .append("Hello")
    .append(" ")
    .append("World")
    .appendLine("!")
    .toString()
```

### Control Flow

#### Conditionals

```naviary
// if-else chain
let grade = if score >= 90 {
    "A"
} else if score >= 80 {
    "B"
} else if score >= 70 {
    "C"
} else {
    "F"
}

// Regular if statement
if user.isValid() {
    process(user)
}
```

#### Loops

```naviary
// for loop
for i in 0..10 {        // 0 to 9
    print(i)
}

for i in 0..=10 {       // 0 to 10 (inclusive)
    print(i)
}

// Collection iteration
for item in items {
    process(item)
}

// With index
for value, index in items.enumerate() {
    print("{index}: {value}")
}

// while
while condition {
    doWork()
}

// while let evaluates the subject once per iteration and binds names in the loop body.
while let Ok(value) = someOperation() {
    doWork()
}

// Infinite loop
loop {
    if shouldStop() {
        break
    }
}
```

#### Pattern Matching

A floating-point subject can match integer literals and integer ranges. Bounds use the same mixed integer and floating-point comparisons as the comparison operators, including for integers beyond the exact precision of the floating-point type. A NaN subject proceeds to the next arm when tested against an integer literal or range. A match expression takes its type from the arms that produce a value. An arm that returns from the enclosing function contributes no value to the match.

```naviary
// Each match has one statically typed subject.
let value = 2
let user = User("admin", 30)
let array = [1, 2, 3]
let point = Point(0, 2)
let character = "z"
let greeting = "hi"
let age = 20

let description = match value {
    0 => "zero",
    1..10 => "small",
    10..=100 => "medium",
    _ => "large"
}

// Struct matching
let role = match user {
    { name: "admin", ... } => "Administrator",
    { age: 0..18, ... } => "Minor",
    { age: 65.., ... } => "Senior",
    _ => "Regular"
}

// if let accepts the patterns used by match. Bindings are local to the successful branch.
if let Ok(value) = tryOperation() {
    print("Success: {value}")
}

let sign = match value {
    x if x > 0 && x % 2 == 0 => "positive even",
    x if x > 0 => "positive odd",
    x if x < 0 => "negative",
    _ => "zero"
}

// Struct and guard
let ageGroup = match user {
    User{age, ..} if age >= 18 => "adult",
    User{age, ..} if age >= 13 => "teenager",
    User{..} => "child"
}

let processed = match array {
    [first, ...rest] => process(first, rest),
    [] => "empty"
}

let position = match point {
    {x, y, ...} if x > 0 => "positive x at {y}",
    _ => "other"
}

// Array patterns
let elements = match array {
    [] => "empty",
    [single] => "one element: {single}",
    [first, second] => "two elements: {first}, {second}",
    [first, ...middle, last] => "first: {first}, middle: {middle.length()}, last: {last}",
}

// Character ranges
let kind = match character {
    'a'..='z' => "lowercase",
    'A'..='Z' => "uppercase",
    '0'..='9' => "digit",
    _ => "other"
}

// An alias binds the complete matched value.
let pointDescription = match point {
    Point{x: 0, ..} as p => "y-axis point at {p.y}",
    _ => "other point"
}
let listDescription = match array {
    [1, ..] as list => "list starting with 1, length {list.length()}",
    _ => "other list"
}
let salutation = match greeting {
    "hello" as s | "hi" as s => "greeting: {s}",
    _ => "other greeting"
}

let ageDescription = match age {
    13..20 as teen => "teenager of age {teen}",
    20.. as adult => "adult of age {adult}",
    _ => "child"
}

let startsWithOne = match array {
    [1 as one, ...] if one == 1 => "one",
    _ => "other"
}
```

### Error Handling

#### Result Type

```naviary
enum Result<T, E> {
    Ok(T),    // Success value
    Error(E)    // Error value
}

// Basic usage
func divide(a: int, b: int) -> Result<int, string> {
    if b == 0 {
        Error("Division by zero")
    } else {
        Ok(a / b)
    }
}

// Usage
let result = divide(10, 2)

// Handle with pattern matching
match result {
    Ok(value) => print("Result: {value}"),
    Error(error) => print("Error: {error}")
}

// Simplified with if let
if let Ok(value) = divide(10, 2) {
    print("Success: {value}")
}
```

#### ? Operator (Error Propagation)

- Propagates only for Result types, not allowed otherwise.

```naviary
func calculate() -> Result<int, string> {
    let x = divide(10, 2)?  // Returns immediately if error
    let y = divide(x, 2)?
    Ok(y * 10)
}

// ? operator is equivalent to
let x = match divide(10, 2) {
    Ok(v) => v,
    Err(e) => return Err(e)
}
```

The failure variant accepts both spellings, `Error` and `Err`.

### Panic

```naviary
// panic - terminates the program immediately
func assertPositive(x: int) {
    if x <= 0 {
        panic("Expected positive number, got {x}")
    }
}
```

### Defer

```naviary
// defer - executes at function exit (LIFO order)
func processFile(path: string) -> Result<Data, Error> {
    let file = openFile(path)?
    defer file.close()  // Executes at function exit

    let lock = acquireLock()
    defer lock.release()  // Executes before close()

    // defer executes even if error occurs
    processData(file.read()?)
}

// Multiple defers - stack order (LIFO)
func example() {
    defer print("3")  // Third to execute
    defer print("2")  // Second to execute
    defer print("1")  // First to execute
    print("0")        // Executes immediately
}
// Output: 0 1 2 3

// defer if
func transaction() {
    let tx = db.begin()
    let success = false

    defer if !success {
        tx.rollback()
    }

    // Perform operations
    tx.execute("...")
    success = true
    tx.commit()
}
```

### Concurrency

All functions in Naviary are declared synchronous. Concurrency is a call-site choice.  
The language introduces a single keyword `async` (call-site only) and a standard library type `Task<T>`.  
The receiver and arguments are evaluated in source order when the task is started. A task result requires an explicit `await()`. Calling it suspends the caller until the result is available. An optional call such as `async bird?.feed(amount())` always returns a task. A nil receiver skips the arguments and produces a completed task whose await result is nil. A present receiver captures the arguments at launch and invokes its method in the task. A void method produces a `Task<void>`. Multiple callers can await the same result. Tasks share an application thread and yield at safepoints. While a standard file operation waits, other runnable tasks can proceed. A synchronous foreign C call occupies the application thread for its duration. Await a task before program exit when its completion matters.

```naviary
let t = async fetch(3) // act like goroutine
let u2 = t.await()
```

### Pipeline Operator

```naviary
// Basic pipeline
let result = value |> function

// Equivalent to
let result = function(value)

// Chaining
let result = getData()
    |> filter(x => x > 0)
    |> map(x => x * 2)
    |> reduce((a, b) => a + b, 0)

// With partial application
let addOne = x => x + 1
let double = x => x * 2

5 |> addOne |> double  // 12

// With lambdas
getData()
    |> (data => data.filter(x => x > 0))
    |> (filtered => filtered.map(x => x * 2))

// Multi-argument functions
let divide = (x, y) => x / y
10 |> divide(2)  // divide(10, 2) = 5

// Curried functions
let add = x => y => x + y
5 |> add(3)  // 8

// Mixed with methods
"hello world"
    |> toUpper
    |> split(" ")
    |> join("-")  // "HELLO-WORLD"

// With error handling
readFile("data.txt")
    |> parseJson
    |> validate
    |> match {
        Ok(data) => process(data),
        Err(e) => handleError(e)
    }

// Custom pipeline-compatible functions
func transform(data: int[]) -> int[] {
    data.map(x => x * 2)
}

func summarize(data: int[]) -> Summary {
    Summary{
        total: data.sum(),
        average: data.sum() / data.length(),
        count: data.length()
    }
}

getData()
    |> transform
    |> summarize
    |> display
```

An immediately following arithmetic operation on a bare pipeline target applies to the result, so `1 |> double + 2` means `(1 |> double) + 2`. For an ordinary function with arguments, the pipeline inserts the input first. A curried one-argument function may instead return the next callable, which is applied to the input in the curried form.

A pipeline evaluates its input once, then evaluates the call target. In `input |> receiver?.method(arg)`, a nil receiver yields nil and skips `arg` and the call. A present receiver receives the saved input first, followed by the explicit arguments in source order. Changes made by the input are visible when evaluating the receiver.

#### Pipeline Operator Rules

```naviary
// 1. Left value becomes the first argument of the right function
x |> f         // f(x)
x |> f(y)      // f(x, y)
x |> f(y, z)   // f(x, y, z)

// 2. Low precedence (evaluated after most operators)
1 + 2 |> double    // (1 + 2) |> double = 6
1 |> double + 2    // (1 |> double) + 2 = 4

// 3. Non-function values cause an error
let x = 5
x |> 10  // ❌ Compile error: "10 is not a function"

// 4. Void functions are allowed (ends chaining)
getData()
    |> process
    |> save
    |> print  // void return

// 5. Type inference
// Compiler infers types across the entire pipeline
let result = 5           // int
    |> double            // int -> int
    |> toString          // int -> string
    |> toUpper          // string -> string
// result: string
```

### Module System

#### Structure

```naviary
// File path determines module path
// src/math.nv → math module
// src/utils/strings.nv → utils.strings module
// src/models/user.nv → models.user module

// Both .nv and .navi source files are accepted.
// No package declaration - file location determines module
```

#### Export

```naviary
// Direct export
export func add(a: int, b: int) -> int { a + b }
export class Vector { x: float, y: float }
export const PI = 3.14159

// Group export
func multiply(a: int, b: int) -> int { a * b }
export { multiply, divide }

// Re-export (same syntax as import)
export geometry;
export std.math.{sin, cos};
export models.user.User as UserModel;

// Composite re-export
export {
    utils.strings.*,
    utils.arrays.{sort, filter},
    models.user.User as UserModel
};
```

#### Import

```naviary
// Basic import
import math;
import utils.strings;
import models.user;

// Selective import
import math.{add, Vector, PI};
import utils.strings.{toUpper, toLower};

// Use all exports through the imported namespace
import math;
import utils.strings;
// Use import math.* to introduce each exported name into the current scope.

// Alias
import math.Vector as Vec;
import utils.strings as str;

// Nested import
import {
    math.{add, multiply},
    utils.strings,
    models.{user.User, product.Product}
};

// Usage
func main() {
    // Regular import
    let sum = math.add(1, 2);

    // Selective import
    let v = Vector(3, 4);

    // Alias
    let text = str.toUpper("hello");
}
```
