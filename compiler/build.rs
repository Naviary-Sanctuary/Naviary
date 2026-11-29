use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=runtime/naviary.c");
    println!("cargo:rerun-if-changed=runtime/naviary.h");
    println!("cargo:rerun-if-changed=runtime/unicode_tables.h");
    println!("cargo:rerun-if-env-changed=CLANG");
    println!("cargo:rerun-if-env-changed=AR");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let object = out.join("naviary.o");
    let compiler = env::var_os("CLANG").unwrap_or_else(|| "clang".into());
    let status = Command::new(compiler)
        .args([
            "-std=c11",
            "-O2",
            "-fPIC",
            "-pthread",
            "-c",
            "runtime/naviary.c",
            "-o",
        ])
        .arg(&object)
        .status()
        .expect("Clang is required to build the Naviary runtime");
    assert!(status.success(), "native runtime compilation failed");
    let status = Command::new(env::var_os("AR").unwrap_or_else(|| "ar".into()))
        .arg("rcs")
        .arg(out.join("libnaviary_runtime.a"))
        .arg(object)
        .status()
        .expect("ar is required to archive the Naviary runtime");
    assert!(status.success(), "native runtime archive creation failed");
}
