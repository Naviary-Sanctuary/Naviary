use compiler::driver::BuildDir;
use std::{env, fs, process::Command};

#[test]
fn formatting_preserves_character_literals_inside_interpolations() {
    let dir = BuildDir::create(&env::temp_dir()).unwrap();
    let path = dir.path().join("main.navi");
    let cli = env!("CARGO_BIN_EXE_naviary");
    let literal = r#""새{'{'}{same<string>('"')}{8 >>> 1}{'}' + "끝"}""#;
    fs::write(
        &path,
        format!("func same<T>(x:T)->T{{x}} func main(){{print({literal})}}"),
    )
    .unwrap();
    let original = Command::new(cli).arg("run").arg(&path).output().unwrap();
    assert!(original.status.success(), "{:?}", original.stderr);
    assert_eq!(original.stdout, "새{\"4}끝\n".as_bytes());
    for args in [&["fmt"][..], &["fmt", "--check"], &["check"]] {
        let checked = Command::new(cli).args(args).arg(&path).output().unwrap();
        assert!(checked.status.success(), "{:?}", checked.stderr);
    }
    assert!(fs::read_to_string(&path).unwrap().contains(literal));
    let formatted = Command::new(cli).arg("run").arg(&path).output().unwrap();
    assert!(formatted.status.success(), "{:?}", formatted.stderr);
    assert_eq!(formatted.stdout, original.stdout);
}

#[test]
fn local_packages_formatter_and_isolated_test_processes_share_the_public_cli() {
    let dir = BuildDir::create(&env::temp_dir()).unwrap();
    let path = dir.path();
    let cli = env!("CARGO_BIN_EXE_naviary");
    for name in ["birds", "flock"] {
        let result = Command::new(cli)
            .current_dir(path)
            .args(["pkg", "init", name])
            .output()
            .unwrap();
        assert!(result.status.success(), "{:?}", result.stderr);
    }
    let app = path.join("flock");
    fs::write(path.join("birds/src/lib.nv"), "export func age()->int{7}").unwrap();
    fs::write(
        app.join("src/main.nv"),
        "import birds;\nclass Flock{}\nfunc newFlock()->Flock{Flock{}}\n// birds stay\n/*/ block contents stay */\nlet n=birds.age()\nprint(\"age={n}\")\nprint(newFlock() is Flock)\n",
    )
    .unwrap();
    for args in [
        &["pkg", "add", "../birds"][..],
        &["pkg", "check"],
        &["fmt", "src"],
    ] {
        let r = Command::new(cli)
            .current_dir(&app)
            .args(args)
            .output()
            .unwrap();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    }
    let source = fs::read_to_string(app.join("src/main.nv")).unwrap();
    assert!(
        source.contains("let n = birds.age()")
            && source.contains("// birds stay")
            && source.contains("/*/ block contents stay */")
    );
    assert!(
        Command::new(cli)
            .current_dir(&app)
            .args(["fmt", "--check"])
            .status()
            .unwrap()
            .success()
    );
    let r = Command::new(cli)
        .current_dir(&app)
        .args(["run", "src/main.nv"])
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    assert_eq!(r.stdout, b"age=7\ntrue\n");
    fs::create_dir(app.join("tests")).unwrap();
    fs::write(
        app.join("tests/ages.nv"),
        "import birds; func test_age()->bool{birds.age()==7} func test_fail()->int{4}",
    )
    .unwrap();
    let r = Command::new(cli)
        .current_dir(&app)
        .arg("test")
        .output()
        .unwrap();
    assert!(!r.status.success());
    assert!(
        String::from_utf8_lossy(&r.stdout).contains("PASS")
            && String::from_utf8_lossy(&r.stdout).contains("FAIL"),
        "{}",
        String::from_utf8_lossy(&r.stderr)
    );
    assert!(
        Command::new(cli)
            .current_dir(&app)
            .args(["test", "--filter", "test_age"])
            .status()
            .unwrap()
            .success()
    );
    fs::write(path.join("birds/Naviary.pkg"), "package birds 0.2.0\n").unwrap();
    let r = Command::new(cli)
        .current_dir(&app)
        .args(["check", "src/main.nv"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&r.stderr).contains("stale"));
    assert!(
        Command::new(cli)
            .current_dir(&app)
            .args(["pkg", "lock"])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new(cli)
            .current_dir(&app)
            .args(["check", "src/main.nv"])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        !Command::new(cli)
            .current_dir(&app)
            .args(["build", "src/main.nv", "-o", "src/main.nv"])
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn c_imports_and_exported_library_round_trip_numbers_and_utf8() {
    let dir = BuildDir::create(&env::temp_dir()).unwrap();
    let root = dir.path();
    let cli = env!("CARGO_BIN_EXE_naviary");
    let parent = root.join("long-unicode-directory-경로-for-linked-sources/".repeat(8));
    let bridge = parent.join("bridge");
    fs::create_dir_all(&bridge).unwrap();
    fs::write(
        parent.join("base.h"),
        "#include <stdint.h>\n#define BIRD_NAME \"앵무새\"\n",
    )
    .unwrap();
    let source = bridge.join("새.c");
    fs::write(&source,"#include \"../base.h\"\nint32_t increment(int32_t a){return a + 1;} const char *bird_name(void){return BIRD_NAME;}").unwrap();
    fs::write(
        root.join("birds.nv"),
        r#"extern func increment(n:i32)->i32
extern func bird_name()->string
export extern func next(n:i32)->i32{increment(n)}
export extern func label(prefix:string)->string{prefix+bird_name()}
"#,
    )
    .unwrap();
    let lib = if cfg!(target_os = "macos") {
        "libbirds.dylib"
    } else if cfg!(windows) {
        "libbirds.dll"
    } else {
        "libbirds.so"
    };
    let r = Command::new(cli)
        .current_dir(root)
        .args(["lib", "birds.nv", "--link"])
        .arg(source)
        .args(["-o", lib])
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    fs::write(root.join("host.c"),"#include \"libbirds.h\"\n#include <string.h>\n#include <stdlib.h>\nint main(void){char*s=label(\"Rio \");int ok=next(41)==42 && !strcmp(s,\"Rio 앵무새\");free(s);\n#ifdef _WIN32\nok=ok && na_library_shutdown();\n#endif\nreturn !ok;}").unwrap();
    let mut args = vec!["host.c", "-L.", "-lbirds"];
    if !cfg!(windows) {
        args.push("-Wl,-rpath,.");
    }
    args.extend(["-o", "host"]);
    let r = Command::new(env::var_os("CLANG").unwrap_or_else(|| "clang".into()))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let r = Command::new(root.join("host"))
        .current_dir(root)
        .env("NAVIARY_GC_THRESHOLD", "1")
        .output()
        .unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    fs::write(
        root.join("bad.nv"),
        "extern func bad(values:int[])->int; func main(){}",
    )
    .unwrap();
    let r = Command::new(cli)
        .current_dir(root)
        .args(["check", "bad.nv"])
        .output()
        .unwrap();
    assert!(!r.status.success());
    assert!(String::from_utf8_lossy(&r.stderr).contains("C signatures"));
}

#[test]
fn foreign_exports_require_a_usable_c_header() {
    let dir = BuildDir::create(&env::temp_dir()).unwrap();
    for (name, message) in [
        ("switch", "reserved C keyword"),
        ("int32_t", "int32_t"),
        ("INT64_C", "C macro conflicts"),
    ] {
        fs::write(
            dir.path().join("foreign.nv"),
            format!("export extern func {name}(x:i32)->i32{{x}}"),
        )
        .unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_naviary"))
            .current_dir(dir.path())
            .args(["lib", "foreign.nv", "-o", "output.so"])
            .output()
            .unwrap();
        assert!(!out.status.success(), "accepted {name}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(message),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!dir.path().join("output.so").exists() && !dir.path().join("output.h").exists());
    }
}
