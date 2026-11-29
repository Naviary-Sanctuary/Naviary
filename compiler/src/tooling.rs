use crate::{
    driver::BuildDir,
    format, modules, nir,
    package::{Package, Packages},
};
use std::{
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub fn sources(root: &Path, tests: bool) -> Result<Vec<PathBuf>, String> {
    let root = root
        .canonicalize()
        .map_err(|e| format!("{}: {e}", root.display()))?;
    let explicit = root.is_file();
    let mut pending = vec![root.clone()];
    let mut sources = Vec::new();
    while let Some(path) = pending.pop() {
        if path.is_dir() {
            let entries = fs::read_dir(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            for entry in entries {
                let entry = entry.map_err(|e| e.to_string())?;
                let ty = entry.file_type().map_err(|e| e.to_string())?;
                if ty.is_symlink() {
                    continue;
                }
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if ty.is_dir()
                    && (name.starts_with('.')
                        || matches!(name.as_ref(), "target" | "build" | "node_modules")
                        || entry.path().join(Package::MANIFEST).is_file())
                {
                    continue;
                }
                pending.push(entry.path());
            }
        } else if matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("navi" | "nv")
        ) && (explicit
            || !tests
            || path
                .strip_prefix(&root)
                .unwrap_or(&path)
                .components()
                .any(|c| c.as_os_str() == "tests")
            || root.file_name().is_some_and(|s| s == "tests")
            || path
                .file_stem()
                .is_some_and(|s| s.to_string_lossy().ends_with("_test")))
        {
            sources.push(path);
        }
    }
    sources.sort();
    if sources.is_empty() {
        return Err(if tests {
            "no test files found (use tests/ or *_test.navi)"
        } else {
            "no Naviary sources found"
        }
        .into());
    }
    Ok(sources)
}

pub fn format_files(path: &Path, check: bool) -> Result<(), String> {
    let mut updates = Vec::new();
    for source in sources(path, false)? {
        let original =
            fs::read_to_string(&source).map_err(|e| format!("{}: {e}", source.display()))?;
        let formatted =
            format::format(&original).map_err(|e| format!("{}:{e}", source.display()))?;
        if original != formatted {
            updates.push((source, original, formatted));
        }
    }
    if check {
        if updates.is_empty() {
            return Ok(());
        }
        return Err(format!(
            "formatting differs in:\n{}",
            updates
                .iter()
                .map(|(p, _, _)| p.display().to_string())
                .collect::<Vec<_>>()
                .join("\n")
        ));
    }
    for (path, original, formatted) in updates {
        let parent = path.parent().unwrap();
        #[cfg(windows)]
        let directory = fs::File::options()
            .read(true)
            .append(true)
            .create(true)
            .open(parent.join(".naviary-write.lock"));
        #[cfg(not(windows))]
        let directory = fs::File::open(parent);
        let directory = directory.map_err(|e| e.to_string())?;
        directory.lock().map_err(|e| e.to_string())?;
        if fs::read_to_string(&path).map_err(|e| e.to_string())? != original {
            return Err(format!("{} changed during formatting", path.display()));
        }
        let stage = BuildDir::create(parent).map_err(|e| e.to_string())?;
        let output = stage.path().join("formatted");
        fs::write(&output, formatted)
            .and_then(|_| fs::set_permissions(&output, fs::metadata(&path)?.permissions()))
            .and_then(|_| fs::rename(&output, &path))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        println!("{}", path.display());
    }
    Ok(())
}

pub fn test_files(path: &Path, filter: Option<&str>, links: &[PathBuf]) -> Result<(), String> {
    let mut passed = 0;
    let mut failed = 0;
    for path in sources(path, true)? {
        let mut program = match modules::load(&path) {
            Ok(program) => program,
            Err(e) => {
                eprintln!("{e}");
                failed += 1;
                continue;
            }
        };
        let mut entries: Vec<_> = program
            .functions
            .iter()
            .filter(|f| {
                f.name
                    .rsplit('.')
                    .next()
                    .is_some_and(|s| s.starts_with("test_"))
                    && program.sources.get(&f.name).is_some_and(|s| s.path == path)
            })
            .map(|f| f.name.clone())
            .collect();
        if entries.is_empty() && program.functions.iter().any(|f| f.name == "main") {
            entries.push("main".into());
        }
        if entries.is_empty() {
            eprintln!(
                "{}: no test functions (expected func test_name() or func main())",
                path.display()
            );
            failed += 1;
            continue;
        }
        if let Some(match_name) = filter {
            entries.retain(|name| name.contains(match_name));
        }
        if entries.is_empty() {
            continue;
        }
        program.test_entries.clone_from(&entries);
        let build = BuildDir::create(&env::temp_dir()).map_err(|e| e.to_string())?;
        let binary = match nir::check(program).and_then(|ir| build.build_with(&ir, links, None)) {
            Ok(path) => path,
            Err(e) => {
                eprintln!("{e}");
                failed += 1;
                continue;
            }
        };
        for (i, name) in entries.iter().enumerate() {
            let result = Command::new(&binary)
                .arg(i.to_string())
                .status()
                .map_err(|e| e.to_string())?;
            if result.success() {
                passed += 1;
            } else {
                failed += 1;
            }
            println!(
                "{} {} ({})",
                if result.success() { "PASS" } else { "FAIL" },
                name,
                path.display()
            );
        }
    }
    if failed > 0 {
        return Err(format!("{passed} passed, {failed} failed"));
    }
    if passed == 0 {
        return Err("no matching tests".into());
    }
    println!("{passed} passed");
    Ok(())
}

pub fn package(args: &[OsString]) -> Result<(), String> {
    let usage = "naviary pkg init [DIRECTORY] | add PATH | lock | check | list";
    let action = args.first().and_then(|s| s.to_str()).ok_or(usage)?;
    if action == "init" {
        if args.len() > 2 {
            return Err(usage.into());
        }
        let root = args
            .get(1)
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let root = root.canonicalize().map_err(|e| e.to_string())?;
        let name = root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("app")
            .replace('-', "_");
        if !name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            || name == "std"
        {
            return Err("choose a directory with a valid package name".into());
        }
        use std::io::Write;
        fs::create_dir_all(root.join("src")).map_err(|e| e.to_string())?;
        let manifest = root.join(Package::MANIFEST);
        let mut file =
            fs::File::create_new(&manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
        writeln!(file, "package {name} 0.1.0").map_err(|e| e.to_string())?;
        println!("{}", manifest.display());
        return Ok(());
    }
    let cwd = env::current_dir().map_err(|e| e.to_string())?;
    let root = Package::discover(&cwd).ok_or("no Naviary.pkg in this directory or its parents")?;
    if action == "list" || action == "check" {
        if args.len() != 1 {
            return Err(usage.into());
        }
        let graph = Packages::resolve(root)?;
        graph.check_lock()?;
        if action == "list" {
            for pkg in graph.items.values() {
                println!("{} {} {}", pkg.name, pkg.version, pkg.dir.display());
            }
        }
        return Ok(());
    }
    if !((action == "lock" && args.len() == 1) || (action == "add" && args.len() == 2)) {
        return Err(usage.into());
    }
    let guards = root.join(".naviary");
    fs::create_dir_all(&guards).map_err(|e| e.to_string())?;
    #[cfg(windows)]
    let guard = fs::File::options()
        .read(true)
        .append(true)
        .create(true)
        .open(guards.join("packages.lock"));
    #[cfg(not(windows))]
    let guard = fs::File::open(guards);
    let guard = guard.map_err(|e| e.to_string())?;
    guard.lock().map_err(|e| e.to_string())?;
    let stage = BuildDir::create(root).map_err(|e| e.to_string())?;
    let lock = root.join("Naviary.lock");
    if action == "lock" {
        let text = Packages::resolve(root)?.lockfile();
        fs::write(stage.path().join("lock"), text)
            .and_then(|_| fs::rename(stage.path().join("lock"), &lock))
            .map_err(|e| e.to_string())?;
    } else {
        let given = Path::new(&args[1]);
        let actual = cwd
            .join(given)
            .canonicalize()
            .map_err(|e| format!("{}: {e}", given.display()))?;
        let package = Package::read(&actual)?;
        let relative = if given.is_absolute() {
            actual.clone()
        } else {
            cwd.strip_prefix(root).unwrap().join(given)
        };
        let relative = relative
            .to_str()
            .filter(|p| !p.contains(['\n', '\r']))
            .ok_or("dependency path must be single-line UTF-8")?;
        let mut stored = relative.to_owned();
        #[cfg(windows)]
        if !given.is_absolute() {
            stored = stored.replace('\\', "/");
        }
        // The line-oriented manifest trims its path field. Keep significant whitespace
        // within components when the user selected a directory whose name contains it.
        if stored.starts_with(char::is_whitespace) {
            stored.insert_str(0, "./");
        }
        if stored.ends_with(char::is_whitespace) {
            stored.push_str("/.");
        }
        let graph = Packages::with_dependency(root, Some((&package.name, &stored)))?;
        let manifest = root.join(Package::MANIFEST);
        let old = fs::read_to_string(&manifest).map_err(|e| e.to_string())?;
        fs::write(
            stage.path().join("manifest"),
            format!("{}\npath {} {}\n", old.trim_end(), package.name, stored),
        )
        .and_then(|_| fs::write(stage.path().join("lock"), graph.lockfile()))
        .and_then(|_| stage.publish(root, [("manifest", &manifest), ("lock", &lock)]))
        .map_err(|e| e.to_string())?;
    }
    println!("{}", lock.display());
    Ok(())
}
