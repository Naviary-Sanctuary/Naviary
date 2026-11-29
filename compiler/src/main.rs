use compiler::{driver::BuildDir, modules, nir, tooling};
use std::{
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

const USAGE: &str = "Usage:
  naviary check SOURCE.navi
  naviary compile SOURCE.navi [-o PROGRAM.ll]
  naviary build SOURCE.navi [-o EXECUTABLE]
  naviary run SOURCE.navi [-- ARGS...]
  naviary lib SOURCE [-o LIBRARY] [--link FILE]
  naviary runtime DIRECTORY
  naviary fmt [--check] [FILE_OR_DIRECTORY]
  naviary test [FILE_OR_DIRECTORY] [--filter NAME] [--link FILE]
  naviary pkg init [DIRECTORY] | add PATH | lock | check | list
  build and run accept repeated --link FILE options before --";

fn main() -> ExitCode {
    match run(env::args_os().skip(1)) {
        Ok(code) => ExitCode::from(code),
        Err(msg) => {
            eprintln!("naviary: {msg}");
            ExitCode::FAILURE
        }
    }
}

fn run(mut args: impl Iterator<Item = OsString>) -> Result<u8, String> {
    let command = args.next().unwrap_or_default();
    if command == "-h" || command == "--help" {
        println!("{USAGE}");
        return Ok(0);
    }
    if command == "pkg" {
        tooling::package(&args.collect::<Vec<_>>())?;
        return Ok(0);
    }
    if command == "fmt" || command == "test" {
        let mut path = None;
        let mut check = false;
        let mut filter = None;
        let mut links = Vec::new();
        while let Some(arg) = args.next() {
            if command == "fmt" && arg == "--check" {
                check = true;
            } else if command == "test" && arg == "--filter" {
                filter = Some(
                    args.next()
                        .and_then(|s| s.into_string().ok())
                        .ok_or(USAGE)?,
                );
            } else if command == "test" && arg == "--link" {
                let link = PathBuf::from(args.next().ok_or(USAGE)?);
                #[cfg(windows)]
                let absolute = std::path::absolute(&link);
                #[cfg(not(windows))]
                let absolute = link.canonicalize();
                links.push(absolute.map_err(|e| format!("{}: {e}", link.display()))?);
            } else if path.is_none() && !arg.to_string_lossy().starts_with('-') {
                path = Some(PathBuf::from(arg));
            } else {
                return Err(USAGE.into());
            }
        }
        let path = path.unwrap_or_else(|| PathBuf::from("."));
        if command == "fmt" {
            tooling::format_files(&path, check)?;
        } else {
            tooling::test_files(&path, filter.as_deref(), &links)?;
        }
        return Ok(0);
    }
    let path = PathBuf::from(args.next().ok_or(USAGE)?);
    let mut rest = Vec::new();
    let mut links = Vec::new();
    while let Some(arg) = args.next() {
        if arg == "--" {
            rest.push(arg);
            rest.extend(args);
            break;
        }
        if arg == "--link" && (command == "build" || command == "run" || command == "lib") {
            let link = PathBuf::from(args.next().ok_or(USAGE)?);
            #[cfg(windows)]
            let absolute = std::path::absolute(&link);
            #[cfg(not(windows))]
            let absolute = link.canonicalize();
            links.push(absolute.map_err(|e| format!("{}: {e}", link.display()))?);
        } else {
            rest.push(arg);
        }
    }
    let io_err = |e: std::io::Error| e.to_string();
    match command.to_str() {
        Some("runtime") if rest.is_empty() => {
            fs::create_dir_all(&path).map_err(io_err)?;
            BuildDir::create(&path)
                .and_then(|d| d.install_runtime(&path))
                .map_err(io_err)?;
        }
        Some("check") if rest.is_empty() => {
            modules::check(&path)?;
        }
        Some("run") if rest.is_empty() || rest[0] == "--" => {
            let program = nir::check(modules::load(&path)?)?;
            let dir = BuildDir::create(&env::temp_dir()).map_err(io_err)?;
            let status = Command::new(dir.build_with(&program, &links, None)?)
                .args(rest.iter().skip(1))
                .status()
                .map_err(io_err)?;
            #[cfg(unix)]
            {
                use std::os::unix::process::ExitStatusExt;
                return Ok(status
                    .code()
                    .unwrap_or_else(|| 128 + status.signal().unwrap_or(1))
                    as u8);
            }
            #[cfg(not(unix))]
            return Ok(status.code().unwrap_or(1) as u8);
        }
        Some(action @ ("compile" | "build" | "lib")) => {
            let output = match rest.as_slice() {
                [] => path.with_extension(match action {
                    "compile" => "ll",
                    "lib" if cfg!(target_os = "macos") => "dylib",
                    "lib" if cfg!(windows) => "dll",
                    "lib" => "so",
                    "build" if cfg!(windows) => "exe",
                    _ => "",
                }),
                [flag, file] if flag == "-o" => PathBuf::from(file),
                _ => return Err(USAGE.into()),
            };
            if output.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("navi") || ext.eq_ignore_ascii_case("nv")
            }) || (action == "compile" && output.extension().is_none_or(|ext| ext != "ll"))
            {
                return Err(
                    "choose an executable output path or use a .ll filename for compile".into(),
                );
            }
            let mut ast = modules::load(&path)?;
            ast.library = action == "lib"
                || (action == "compile" && !ast.functions.iter().any(|f| f.name == "main"));
            let program = nir::check(ast)?;
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            let dir = BuildDir::create(parent).map_err(io_err)?;
            if action == "compile" {
                dir.compile(&program)?;
                let mut meta = output
                    .file_stem()
                    .ok_or("invalid output path")?
                    .to_os_string();
                meta.push("_gc_meta.ll");
                let meta = output.with_file_name(meta);
                dir.publish(parent, [("maps.ll", &meta), ("program.ll", &output)])
                    .map_err(io_err)?;
            } else if action == "lib" {
                let header = output.with_extension("h");
                if output
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("h"))
                {
                    return Err("the shared library cannot use the header's .h extension".into());
                }
                dir.build_with(
                    &program,
                    &links,
                    output.file_name().and_then(|v| v.to_str()),
                )?;
                let artifact = if cfg!(windows) { "app.dll" } else { "app" };
                dir.publish(parent, [(artifact, &output), ("exports.h", &header)])
                    .map_err(io_err)?;
            } else {
                fs::rename(dir.build_with(&program, &links, None)?, &output).map_err(io_err)?;
            }
        }
        _ => return Err(USAGE.into()),
    }
    Ok(0)
}
