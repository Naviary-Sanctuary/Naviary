use compiler::driver::BuildDir;
use std::{env, fs, process::Command};

#[test]
fn every_roadmap_example_compiles_and_runs_natively() {
    let specifications = include_str!("../../spec/roadmap.md").replace("\r\n", "\n");
    let examples: Vec<_> = specifications
        .split("```navi\n")
        .skip(1)
        .map(|rest| {
            rest.split_once("```")
                .expect("unterminated roadmap example")
                .0
        })
        .collect();
    // Provide a caller where the roadmap shows a declaration or standalone expression.
    let cases = [
        ("", "", "3\n"),
        ("", "", "Hello, Alice\n"),
        (
            "",
            r#"func voice(a: Animal) -> string { a.speak() }
            func main() { print(voice(Dog("Pip", "Labrador"))) }"#,
            "Woof!\n",
        ),
        (
            "",
            "func draw(d: Drawable) { d.draw() }\nfunc main() { draw(Button()); print(\"drawn\") }",
            "drawn\n",
        ),
        (
            "func classify(value: int) -> string {",
            "result }\nfunc main() { print(classify(0)); print(classify(9)); print(classify(10)) }",
            "zero\nsmall\nlarge\n",
        ),
        (
            "",
            "func main() { const list = List<int>(); list.add(5); print(list.items.length()); print(list.items[0]) }",
            "1\n5\n",
        ),
        (
            "",
            "func main() { const p = Point(4, 6); print(p.x + p.y) }",
            "10\n",
        ),
        ("", "func main() { print(Circle(2.0).area()) }", "12.56\n"),
        (
            "",
            r#"class Pup: Dog { override func speak() -> string { "bark" } }
            func voice(a: Animal) -> string { a.speak() }
            func main() { print(voice(Pup())) }"#,
            "bark\n",
        ),
    ];
    assert_eq!(
        examples.len(),
        cases.len(),
        "each roadmap example needs a native assertion"
    );
    let dir = BuildDir::create(&env::temp_dir()).unwrap();
    for (i, (example, (before, after, expected))) in examples.iter().zip(cases).enumerate() {
        let path = dir.path().join(format!("example_{}.navi", i + 1));
        fs::write(&path, format!("{before}\n{example}\n{after}")).unwrap();
        let run = Command::new(env!("CARGO_BIN_EXE_naviary"))
            .args(["run"])
            .arg(&path)
            .current_dir(dir.path())
            .env("NAVIARY_GC_THRESHOLD", "1")
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}\n{}",
            example,
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(
            String::from_utf8(run.stdout).unwrap(),
            expected,
            "{example}"
        );
    }
}
