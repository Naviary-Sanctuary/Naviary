use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

/// A local package is identified by its declared name and version, independently of its checkout path.
pub struct Package {
    pub dir: PathBuf,
    pub name: String,
    pub version: String,
    dependencies: BTreeMap<String, String>,
}

impl Package {
    pub const MANIFEST: &'static str = "Naviary.pkg";

    pub fn discover(from: &Path) -> Option<&Path> {
        from.ancestors().find(|p| p.join(Self::MANIFEST).is_file())
    }

    pub fn read(dir: &Path) -> Result<Self, String> {
        let manifest = dir.join(Self::MANIFEST);
        let text =
            fs::read_to_string(&manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
        let mut package = Self {
            dir: dir.to_owned(),
            name: String::new(),
            version: String::new(),
            dependencies: BTreeMap::new(),
        };
        for (line, row) in text.lines().enumerate() {
            let row = row.trim();
            if row.is_empty() || row.starts_with('#') {
                continue;
            }
            let error = |message: &str| format!("{}:{}: {message}", manifest.display(), line + 1);
            let (key, rest) = row
                .split_once(char::is_whitespace)
                .ok_or_else(|| error("expected 'package NAME VERSION' or 'path NAME PATH'"))?;
            let (name, value) = rest
                .trim()
                .split_once(char::is_whitespace)
                .ok_or_else(|| error("missing value"))?;
            let value = value.trim();
            if !name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                || name == "std"
            {
                return Err(error(
                    "package names must be identifiers and cannot be 'std'",
                ));
            }
            match key {
                "package" if package.name.is_empty() => {
                    if value.split('.').count() != 3
                        || !value.split('.').all(|part| {
                            part.parse::<u32>().is_ok() && part.bytes().all(|b| b.is_ascii_digit())
                        })
                    {
                        return Err(error("expected numeric MAJOR.MINOR.PATCH version"));
                    }
                    package.name = name.into();
                    package.version = value.into();
                }
                "path" if !value.is_empty() => {
                    if package
                        .dependencies
                        .insert(name.into(), value.into())
                        .is_some()
                    {
                        return Err(error("duplicate dependency"));
                    }
                }
                _ => return Err(error("unexpected or duplicate manifest directive")),
            }
        }
        if package.name.is_empty() {
            return Err(format!(
                "{}: missing package declaration",
                manifest.display()
            ));
        }
        Ok(package)
    }
}

pub struct Packages {
    pub root: String,
    pub items: BTreeMap<String, Package>,
}

impl Packages {
    pub fn resolve(dir: &Path) -> Result<Self, String> {
        Self::with_dependency(dir, None)
    }

    pub fn with_dependency(dir: &Path, addition: Option<(&str, &str)>) -> Result<Self, String> {
        let mut graph = Self {
            root: String::new(),
            items: BTreeMap::new(),
        };
        // Visit dependencies on exit so cycles are diagnosed before a cached package is reused.
        let mut pending = vec![(None, dir.to_owned(), false)];
        let mut visiting = BTreeSet::new();
        while let Some((required, path, done)) = pending.pop() {
            let path = path
                .canonicalize()
                .map_err(|e| format!("{}: {e}", path.display()))?;
            if done {
                visiting.remove(&path);
                continue;
            }
            if visiting.contains(&path) {
                return Err(format!("cyclic package dependency at {}", path.display()));
            }
            let mut pkg = Package::read(&path)?;
            if let Some(name) = required {
                if name != pkg.name {
                    return Err(format!(
                        "{} declares package '{}' but dependency is named '{name}'",
                        path.display(),
                        pkg.name
                    ));
                }
            } else {
                graph.root = pkg.name.clone();
                if let Some((name, path)) = addition
                    && pkg.dependencies.insert(name.into(), path.into()).is_some()
                {
                    return Err(format!("dependency '{name}' already exists"));
                }
            }
            if let Some(prior) = graph.items.get(&pkg.name) {
                if prior.dir != pkg.dir {
                    return Err(format!(
                        "package '{}' resolves to both {} and {}",
                        pkg.name,
                        prior.dir.display(),
                        pkg.dir.display()
                    ));
                }
                continue;
            }
            visiting.insert(path.clone());
            pending.push((Some(pkg.name.clone()), path.clone(), true));
            pending.extend(
                pkg.dependencies
                    .iter()
                    .map(|(name, dependency)| (Some(name.clone()), path.join(dependency), false)),
            );
            graph.items.insert(pkg.name.clone(), pkg);
        }
        Ok(graph)
    }

    pub fn lockfile(&self) -> String {
        let mut out = String::from("# Naviary package lock v1\n");
        for p in self.items.values() {
            out.push_str(&format!("package {} {}\n", p.name, p.version));
            for (name, path) in &p.dependencies {
                out.push_str(&format!("path {} {} {}\n", p.name, name, path));
            }
        }
        out
    }

    pub fn check_lock(&self) -> Result<(), String> {
        let root = &self.items[&self.root];
        let path = root.dir.join("Naviary.lock");
        if !path.exists() && root.dependencies.is_empty() {
            return Ok(());
        }
        let saved = fs::read_to_string(&path)
            .map_err(|e| format!("{}: {e}; run 'naviary pkg lock'", path.display()))?;
        let expected = self.lockfile();
        if saved != expected && saved.replace("\r\n", "\n") != expected {
            return Err(format!(
                "{} is stale; run 'naviary pkg lock'",
                path.display()
            ));
        }
        Ok(())
    }

    pub fn owner(&self, path: &Path) -> &Package {
        self.items
            .values()
            .filter(|p| path.starts_with(&p.dir))
            .max_by_key(|p| p.dir.components().count())
            .unwrap_or(&self.items[&self.root])
    }

    pub fn dependency(&self, owner: &Package, name: &str) -> Option<&Package> {
        owner
            .dependencies
            .contains_key(name)
            .then(|| self.items.get(name))
            .flatten()
    }
}
