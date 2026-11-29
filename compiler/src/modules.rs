use crate::{
    ast::*,
    nir,
    package::{Package, Packages},
    parser,
};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

type Checked<T> = Result<T, String>;
type Names = BTreeMap<String, Symbol>;

#[derive(Clone, PartialEq, Eq)]
enum Symbol {
    Item(String),
    Module(Rc<Names>),
}

impl Symbol {
    fn module(items: impl IntoIterator<Item = (String, Symbol)>) -> Self {
        Self::Module(Rc::new(items.into_iter().collect()))
    }

    fn standard() -> Self {
        Self::module(
            [
                (
                    "math",
                    &[
                        "abs", "min", "max", "sqrt", "pow", "ceil", "floor", "sin", "cos",
                    ][..],
                ),
                ("io", &["readFile", "writeFile"]),
                ("bootstrap", &["input", "character", "resolvePath"]),
                (
                    "strings",
                    &[
                        "trim", "toUpper", "toLower", "contains", "split", "length", "join",
                    ],
                ),
                ("collections", &["List", "Map", "Set"]),
            ]
            .into_iter()
            .map(|(module, names)| {
                let entries = names.iter().map(|name| {
                    let canonical = if module == "collections" {
                        (*name).into()
                    } else {
                        format!("std.{module}.{name}")
                    };
                    ((*name).into(), Self::Item(canonical))
                });
                (module.into(), Self::module(entries))
            }),
        )
    }

    fn member(&self, name: &str, path: &str) -> Checked<Self> {
        match self {
            Self::Module(exports) => exports
                .get(name)
                .cloned()
                .ok_or_else(|| format!("'{path}' does not export '{name}'")),
            Self::Item(_) => Err(format!("'{path}' is not a module")),
        }
    }
}

pub fn load(path: &Path) -> Checked<Program> {
    let path = path
        .canonicalize()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if !matches!(
        path.extension().and_then(|s| s.to_str()),
        Some("navi" | "nv")
    ) {
        return Err(format!(
            "{}: expected a .navi or .nv source file",
            path.display()
        ));
    }
    let directory = path.parent().ok_or("entry file has no parent directory")?;
    let root = directory
        .ancestors()
        .find(|p| p.file_name().is_some_and(|s| s == "src"))
        .unwrap_or(directory);
    let packages = Package::discover(directory)
        .map(Packages::resolve)
        .transpose()?;
    if let Some(graph) = &packages {
        graph.check_lock()?;
    }
    let mut loader = Loader {
        packages,
        root,
        entry: &path,
        cache: BTreeMap::new(),
        pending: vec![],
        program: Program::default(),
    };
    loader.file(&path)?;
    Ok(loader.program)
}

pub fn check(path: &Path) -> Checked<nir::Program> {
    let mut program = load(path)?;
    program.library = !program.functions.iter().any(|f| f.name == "main")
        && program
            .functions
            .iter()
            .any(|f| f.body.is_some() && program.foreign.contains_key(&f.name));
    nir::check(program)
}

struct Loader<'a> {
    packages: Option<Packages>,
    root: &'a Path,
    entry: &'a Path,
    cache: BTreeMap<PathBuf, Symbol>,
    pending: Vec<PathBuf>,
    program: Program,
}

impl Loader<'_> {
    fn file(&mut self, path: &Path) -> Checked<Symbol> {
        if let Some(module) = self.cache.get(path) {
            return Ok(module.clone());
        }
        if let Some(i) = self.pending.iter().position(|p| p == path) {
            let cycle = self.pending[i..]
                .iter()
                .map(PathBuf::as_path)
                .chain(std::iter::once(path))
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(" -> ");
            return Err(format!("cyclic imports: {cycle}"));
        }
        self.pending.push(path.to_owned());
        let source = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut ast = parser::parse(&source).map_err(|e| format!("{}:{e}", path.display()))?;
        if !ast.startup.is_empty() {
            if path != self.entry {
                return Err(format!(
                    "{}: executable statements belong in the entry module",
                    path.display()
                ));
            }
            let mut startup = std::mem::take(&mut ast.startup);
            if let Some(main) = ast.functions.iter_mut().find(|f| f.name == "main") {
                let body = main.body.as_mut().ok_or("entry point requires a body")?;
                startup.append(body);
                *body = startup;
            } else {
                let mut entry = parser::parse("func main() {}")?.functions.remove(0);
                entry.body = Some(startup);
                ast.functions.push(entry);
            }
        }
        let file = Rc::new(Source {
            path: path.to_owned(),
            text: source,
        });
        if path == self.entry {
            self.program.sources.insert(String::new(), file.clone());
        }
        let module = self
            .resolve(path, ast, file)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        self.pending.pop();
        self.cache.insert(path.to_owned(), module.clone());
        Ok(module)
    }

    fn resolve(&mut self, path: &Path, mut ast: Program, source: Rc<Source>) -> Checked<Symbol> {
        let root = self
            .packages
            .as_ref()
            .map(|graph| graph.owner(path).dir.as_path())
            .unwrap_or(self.root);
        let relative = path
            .strip_prefix(root)
            .map_err(|e| e.to_string())?
            .with_extension("");
        let mut module = relative
            .iter()
            .map(|p| p.to_string_lossy())
            .collect::<Vec<_>>()
            .join(".");
        if let Some(graph) = &self.packages {
            module = format!("@{}.{}", graph.owner(path).name, module);
        }
        let mut scope = Resolver {
            names: Names::new(),
            entry: path == self.entry,
            aliases: BTreeMap::new(),
            variants: BTreeMap::new(),
        };
        for (name, is_fn) in ast
            .functions
            .iter()
            .map(|f| (&f.name, true))
            .chain(ast.classes.iter().map(|c| (&c.name, false)))
            .chain(ast.aliases.keys().map(|name| (name, false)))
            .chain(ast.constants.iter().map(|b| (&b.name, false)))
        {
            let canonical = if scope.entry && is_fn && name == "main" {
                "main".into()
            } else {
                format!("{module}.{name}")
            };
            self.program
                .sources
                .insert(canonical.clone(), source.clone());
            if scope
                .names
                .insert(name.clone(), Symbol::Item(canonical))
                .is_some()
            {
                return Err(format!("duplicate declaration '{name}'"));
            }
        }
        let mut exports = Names::new();
        for import in ast
            .imports
            .iter()
            .filter(|i| !i.reexport)
            .chain(ast.imports.iter().filter(|i| i.reexport))
        {
            let wildcard = import.path.last().is_some_and(|p| p == "*");
            let parts = &import.path[..import.path.len() - usize::from(wildcard)];
            if parts.is_empty() {
                return Err("wildcard import needs a module path".into());
            }
            let full = parts.join(".");
            let symbol = if import.reexport && parts.len() == 1 && scope.names.contains_key(&full) {
                scope.names[&full].clone()
            } else {
                self.import(path, parts)?
            };
            let bindings = if wildcard {
                if import.alias.is_some() {
                    return Err("a wildcard import cannot have an alias".into());
                }
                let Symbol::Module(names) = symbol else {
                    return Err(format!("'{full}' is not a module"));
                };
                names.as_ref().clone()
            } else {
                let alias = import
                    .alias
                    .as_ref()
                    .unwrap_or(parts.last().unwrap())
                    .clone();
                if import.alias.is_none() && full != alias {
                    scope.bind(full, symbol.clone())?;
                }
                Names::from([(alias, symbol)])
            };
            for (name, symbol) in bindings {
                scope.bind(name.clone(), symbol.clone())?;
                if import.reexport {
                    exports.insert(name, symbol);
                }
            }
        }
        for name in &ast.exports {
            let symbol = scope
                .names
                .get(name)
                .cloned()
                .ok_or_else(|| format!("cannot export unknown declaration '{name}'"))?;
            exports.insert(name.clone(), symbol);
        }
        scope
            .variants
            .extend(self.program.enums.values().flatten().cloned());
        for (name, variants) in ast.enums {
            let variants: Vec<_> = variants
                .iter()
                .map(|(v, c)| (scope.decl(v), scope.decl(c)))
                .collect();
            scope.variants.extend(variants.iter().cloned());
            self.program.enums.insert(scope.decl(&name), variants);
        }
        for (name, mut ty) in ast.aliases {
            scope.ty(&mut ty, &HashSet::new())?;
            self.program.aliases.insert(scope.decl(&name), ty);
        }
        scope.aliases.clone_from(&self.program.aliases);
        for t in scope.aliases.values() {
            t.expanded(&scope.aliases, &mut HashSet::new())?;
        }
        self.program.foreign.extend(
            ast.foreign
                .into_iter()
                .map(|(name, symbol)| (scope.decl(&name), symbol)),
        );
        for f in &mut ast.functions {
            scope.function(f, &HashSet::new())?;
            f.name = scope.decl(&f.name);
        }
        for b in &mut ast.constants {
            scope.binding(b, &HashSet::new(), &HashSet::new())?;
            b.name = scope.decl(&b.name);
        }
        for class in &mut ast.classes {
            scope.class(class)?;
            class.name = scope.decl(&class.name);
        }
        self.program.functions.extend(ast.functions);
        self.program.classes.extend(ast.classes);
        self.program.constants.extend(ast.constants);
        Ok(Symbol::Module(Rc::new(exports)))
    }

    fn import(&mut self, from: &Path, parts: &[String]) -> Checked<Symbol> {
        let (mut symbol, consumed) = if parts[0] == "std" {
            (Symbol::standard(), 1)
        } else {
            let mut base = self.root.to_owned();
            let mut skip = 0;
            if let Some(graph) = &self.packages {
                let owner = graph.owner(from);
                let dependency = graph.dependency(owner, &parts[0]);
                base = dependency.unwrap_or(owner).dir.join("src");
                skip = usize::from(dependency.is_some());
            }
            let mut file = None;
            let mut path = base.clone();
            for n in skip..=parts.len() {
                let stem = if n == skip {
                    if skip == 0 {
                        continue;
                    }
                    base.join("lib")
                } else {
                    path.push(&parts[n - 1]);
                    path.clone()
                };
                let long = stem.with_extension("navi");
                let short = stem.with_extension("nv");
                match (long.is_file(), short.is_file()) {
                    (true, true) => {
                        return Err(format!(
                            "ambiguous module: both {} and {} exist",
                            long.display(),
                            short.display()
                        ));
                    }
                    (true, false) => file = Some((long, n)),
                    (false, true) => file = Some((short, n)),
                    _ => {}
                }
            }
            let (path, n) =
                file.ok_or_else(|| format!("cannot find module '{}'", parts.join(".")))?;
            (self.file(&path)?, n)
        };
        for (i, part) in parts[consumed..].iter().enumerate() {
            symbol = symbol.member(part, &parts[..consumed + i].join("."))?;
        }
        Ok(symbol)
    }
}

struct Resolver {
    aliases: BTreeMap<String, Type>,
    variants: BTreeMap<String, String>,
    names: Names,
    entry: bool,
}

impl Resolver {
    fn bind(&mut self, name: String, symbol: Symbol) -> Checked<()> {
        if self.names.get(&name).is_some_and(|old| old != &symbol) {
            return Err(format!("conflicting declarations or imports for '{name}'"));
        }
        self.names.insert(name, symbol);
        Ok(())
    }

    fn decl(&self, name: &str) -> String {
        let Symbol::Item(canonical) = &self.names[name] else {
            unreachable!()
        };
        canonical.clone()
    }

    fn path(&self, parts: &[&str]) -> Checked<Option<(Symbol, usize)>> {
        let Some((mut symbol, mut n)) = (1..=parts.len()).rev().find_map(|n| {
            self.names
                .get(&parts[..n].join("."))
                .cloned()
                .map(|s| (s, n))
        }) else {
            return Ok(None);
        };
        while n < parts.len() && matches!(symbol, Symbol::Module(_)) {
            symbol = symbol.member(parts[n], &parts[..n].join("."))?;
            n += 1;
        }
        Ok(Some((symbol, n)))
    }

    fn ty(&self, ty: &mut Type, generics: &HashSet<String>) -> Checked<()> {
        match ty {
            Type::Named(name, args) => {
                args.iter_mut().try_for_each(|t| self.ty(t, generics))?;
                let parts: Vec<_> = name.split('.').collect();
                if !generics.contains(parts[0]) {
                    match self.path(&parts)? {
                        Some((Symbol::Item(symbol), n)) if n == parts.len() => *name = symbol,
                        Some(_) => return Err(format!("'{name}' is not a type")),
                        None if parts.len() > 1 => return Err(format!("unknown type '{name}'")),
                        None => {}
                    }
                }
                if self.aliases.contains_key(name) {
                    *ty = ty.expanded(&self.aliases, &mut HashSet::new())?;
                }
                Ok(())
            }
            Type::Record(fields) => fields.values_mut().try_for_each(|t| self.ty(t, generics)),
            Type::Array(v) | Type::Optional(v) => self.ty(v, generics),
            Type::Tuple(items) => items.iter_mut().try_for_each(|(_, t)| self.ty(t, generics)),
        }
    }

    fn generics(&self, list: &mut [Generic], outer: &HashSet<String>) -> Checked<HashSet<String>> {
        let names = outer
            .iter()
            .cloned()
            .chain(list.iter().map(|g| g.name.clone()))
            .collect();
        list.iter_mut()
            .flat_map(|g| &mut g.constraints)
            .try_for_each(|t| self.ty(t, &names))?;
        Ok(names)
    }

    fn function(&self, f: &mut Function, outer: &HashSet<String>) -> Checked<()> {
        let types = self.generics(&mut f.generics, outer)?;
        f.params
            .iter_mut()
            .try_for_each(|p| self.ty(&mut p.ty, &types))?;
        self.ty(&mut f.result, &types)?;
        let locals = f.params.iter().map(|p| p.name.clone()).collect();
        if let Some(body) = &mut f.body {
            self.block(body, &locals, &types)?;
        }
        Ok(())
    }

    fn class(&self, class: &mut Class) -> Checked<()> {
        let types = self.generics(&mut class.generics, &HashSet::new())?;
        class
            .params
            .iter_mut()
            .try_for_each(|p| self.ty(&mut p.ty, &types))?;
        for ctor in &mut class.constructors {
            for p in &mut ctor.params {
                self.ty(&mut p.ty, &types)?;
            }
            let locals = ctor.params.iter().map(|p| p.name.clone()).collect();
            if let Some(base) = &mut ctor.base {
                for e in base {
                    self.expr(e, &locals, &types)?;
                }
            }
            self.block(&mut ctor.body, &locals, &types)?;
        }
        let locals = class.params.iter().map(|p| p.name.clone()).collect();
        for (base, args) in &mut class.bases {
            self.ty(base, &types)?;
            args.iter_mut()
                .try_for_each(|e| self.expr(e, &locals, &types))?;
        }
        class
            .fields
            .iter_mut()
            .try_for_each(|b| self.binding(b, &locals, &types))?;
        class
            .methods
            .iter_mut()
            .try_for_each(|f| self.function(f, &types))
    }

    fn binding(
        &self,
        b: &mut Binding,
        locals: &HashSet<String>,
        types: &HashSet<String>,
    ) -> Checked<()> {
        if let Some(ty) = &mut b.ty {
            self.ty(ty, types)?;
        }
        if let Some(e) = &mut b.value {
            self.expr(e, locals, types)?;
        }
        Ok(())
    }

    fn block(
        &self,
        body: &mut Block,
        outer: &HashSet<String>,
        types: &HashSet<String>,
    ) -> Checked<()> {
        let mut locals = outer.clone();
        for stmt in body {
            match stmt {
                Stmt::Bind(b) => {
                    self.binding(b, &locals, types)?;
                    locals.insert(b.name.clone());
                }
                Stmt::Defer(e) | Stmt::Expr(e) | Stmt::Return(Some(e)) => {
                    self.expr(e, &locals, types)?
                }
                Stmt::For(name, seq, body) => {
                    self.expr(seq, &locals, types)?;
                    let mut inner = locals.clone();
                    inner.insert(name.clone());
                    self.block(body, &inner, types)?;
                }
                Stmt::While(e, body) => {
                    self.expr(e, &locals, types)?;
                    self.block(body, &locals, types)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn pattern(
        &self,
        p: &mut Pattern,
        names: &mut HashSet<String>,
        types: &HashSet<String>,
    ) -> Checked<()> {
        match p {
            Pattern::Bind(n) => {
                let parts = n.split('.').collect::<Vec<_>>();
                if let Some((Symbol::Item(f), used)) = self.path(&parts)?
                    && used == parts.len()
                    && self.variants.contains_key(&f)
                {
                    *p = Pattern::Variant(f, Box::new(Pattern::Payload(vec![])));
                } else {
                    names.insert(n.clone());
                }
            }
            Pattern::Variant(n, v) => {
                let parts = n.split('.').collect::<Vec<_>>();
                if let Some((Symbol::Item(f), used)) = self.path(&parts)?
                    && used == parts.len()
                    && self.variants.contains_key(&f)
                {
                    *n = f;
                }
                self.pattern(v, names, types)?;
            }
            Pattern::Alias(v, n) => {
                self.pattern(v, names, types)?;
                names.insert(n.clone());
            }
            Pattern::Alternative(ps) | Pattern::Payload(ps) => {
                for p in ps {
                    self.pattern(p, names, types)?;
                }
            }
            Pattern::Array(head, rest, tail) => {
                for p in head.iter_mut().chain(tail) {
                    self.pattern(p, names, types)?;
                }
                if let Some(p) = rest {
                    self.pattern(p, names, types)?;
                }
            }
            Pattern::Record(ty, fields) => {
                if let Some(t) = ty {
                    self.ty(t, types)?;
                }
                for (_, p) in fields {
                    self.pattern(p, names, types)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn expr(&self, e: &mut Expr, locals: &HashSet<String>, types: &HashSet<String>) -> Checked<()> {
        let mut names = vec![];
        let mut base = &*e;
        while let ExprKind::Member(parent, MemberAccess::Instance(field)) = &base.kind {
            names.push(field.as_str());
            base = parent;
        }
        if let ExprKind::Name(name) = &base.kind {
            if locals.contains(name) || matches!(name.as_str(), "this" | "super") {
                return Ok(());
            }
            names.push(name);
            names.reverse();
            match self.path(&names)? {
                Some((Symbol::Item(symbol), n)) => {
                    let remaining = names.len() - n;
                    let mut node = e;
                    for _ in 0..remaining {
                        let ExprKind::Member(parent, _) = &mut node.kind else {
                            unreachable!()
                        };
                        node = parent;
                    }
                    node.kind = ExprKind::Name(symbol);
                }
                Some((Symbol::Module(_), _)) => {
                    return Err(format!("module '{}' used as a value", names.join(".")));
                }
                None if !self.entry && name == "main" => return Err("unknown name 'main'".into()),
                None => {}
            }
            return Ok(());
        }
        let mut inner;
        let locals = if let ExprKind::PipeCall(_, _, _, Some(binding))
        | ExprKind::Launch(_, Some(binding)) = &mut e.kind
        {
            self.expr(binding.value.as_mut().unwrap(), locals, types)?;
            inner = locals.clone();
            inner.insert(binding.name.clone());
            &inner
        } else {
            locals
        };
        match &mut e.kind {
            ExprKind::TypeOp(value, ty, _) => {
                self.ty(ty, types)?;
                self.expr(value, locals, types)
            }
            ExprKind::Spread(obj)
            | ExprKind::Launch(obj, _)
            | ExprKind::Member(obj, _)
            | ExprKind::Try(obj)
            | ExprKind::Unary(_, obj) => self.expr(obj, locals, types),
            ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) => {
                let mut pending = Vec::new();
                for operand in [a, b] {
                    let mut next = operand.as_mut();
                    loop {
                        match next {
                            Expr {
                                kind:
                                    ExprKind::Binary(_, left, right) | ExprKind::Index(left, right),
                                ..
                            } => {
                                pending.push(right.as_mut());
                                next = left.as_mut();
                            }
                            leaf => {
                                self.expr(leaf, locals, types)?;
                                let Some(right) = pending.pop() else { break };
                                next = right;
                            }
                        }
                    }
                }
                Ok(())
            }
            ExprKind::Call(callee, args, values) | ExprKind::PipeCall(callee, args, values, _) => {
                self.expr(callee, locals, types)?;
                args.iter_mut().try_for_each(|t| self.ty(t, types))?;
                values
                    .iter_mut()
                    .try_for_each(|(_, v)| self.expr(v, locals, types))
            }
            ExprKind::Lambda(params, result, body) => {
                let mut inner = locals.clone();
                for (name, ty) in params {
                    if let Some(ty) = ty {
                        self.ty(ty, types)?;
                    }
                    inner.insert(name.clone());
                }
                if let Some(ty) = result {
                    self.ty(ty, types)?;
                }
                self.block(body, &inner, types)
            }
            ExprKind::Unpack(v, _) => self.expr(v, locals, types),
            ExprKind::Record(ty, fields) => {
                if let Some(t) = ty {
                    self.ty(t, types)?;
                }
                fields
                    .iter_mut()
                    .try_for_each(|(_, v)| self.expr(v, locals, types))
            }
            ExprKind::Tuple(values) => values
                .iter_mut()
                .try_for_each(|(_, v)| self.expr(v, locals, types)),
            ExprKind::Interpolate(values) | ExprKind::Array(values) => values
                .iter_mut()
                .try_for_each(|v| self.expr(v, locals, types)),
            ExprKind::If(cond, yes, no) => {
                self.expr(cond, locals, types)?;
                self.block(yes, locals, types)?;
                self.block(no, locals, types)
            }
            ExprKind::Block(body) => self.block(body, locals, types),
            ExprKind::Match(value, arms) => {
                self.expr(value, locals, types)?;
                for arm in arms {
                    let mut scope = locals.clone();
                    self.pattern(&mut arm.pattern, &mut scope, types)?;
                    if let Some(guard) = &mut arm.guard {
                        self.expr(guard, &scope, types)?;
                    }
                    self.expr(&mut arm.value, &scope, types)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_access_requires_a_type_receiver() {
        let dir = crate::driver::BuildDir::create(&std::env::temp_dir()).unwrap();
        fs::write(
            dir.path().join("birds.navi"),
            r#"export class Bird(mut age:int) {
                static func hatch()->Bird { Bird(1) }
                func grow() { this.age += 1 }
            }"#,
        )
        .unwrap();
        let app = dir.path().join("app.navi");
        let imports = "import birds; import birds.Bird as Parrot;";
        fs::write(
            &app,
            format!(
                "{imports} func main() {{
                let bird = birds.Bird::hatch()
                bird.grow()
                print(bird.age)
                print(Parrot::hatch().age)
                let map = Map::new<string,int>()
                map.set(\"a\", 1)
            }}"
            ),
        )
        .unwrap();
        check(&app).unwrap();
        for body in [
            "Parrot(2)::grow()",
            "let bird=Parrot(2); bird::grow()",
            "let Parrot=birds.Bird(2); Parrot::hatch()",
            "let bird=Parrot(2); print(bird::age)",
            "let bird=Parrot(2); bird::age=3",
            "let xs=[1]; xs::length()",
            "Parrot::grow()",
            "let bird=Parrot(2); bird.hatch()",
        ] {
            fs::write(&app, format!("{imports} func main() {{ {body} }}")).unwrap();
            let error = check(&app).err().unwrap();
            assert!(error.contains("static"), "{body}: {error}");
        }
    }

    #[test]
    fn links_namespaces_reexports_and_shadowed_locals_once() {
        let root = std::env::temp_dir().join(format!("naviary-module-link-{}", std::process::id()));
        fs::create_dir_all(root.join("birds")).unwrap();
        fs::write(
            root.join("birds/model.navi"),
            r#"
            export class Bird(name: string) {}
            func internal() -> int { 0 }
            export func label(p: Bird) -> string { p.name }
        "#,
        )
        .unwrap();
        fs::write(
            root.join("birds.navi"),
            "export birds.model; export birds.model.Bird as Parrot;",
        )
        .unwrap();
        let app = root.join("app.navi");
        fs::write(
            &app,
            r#"
            import birds as api;
            import birds.model.{label};
            import std.math as math;
            const scale = 4
            func describe(scale: int) -> int { scale }
            func main() {
                let p: api.Parrot = api.model.Bird("Kiwi")
                print(label(p))
                print(math.sqrt(4.0))
            }
        "#,
        )
        .unwrap();
        let ast = load(&app).unwrap();
        assert_eq!(ast.classes.len(), 1);
        assert_eq!(ast.classes[0].name, "birds.model.Bird");
        let describe = ast
            .functions
            .iter()
            .find(|f| f.name == "app.describe")
            .unwrap();
        assert!(
            matches!(&describe.body.as_ref().unwrap()[0],Stmt::Expr(Expr {kind:ExprKind::Name(n),..}) if n=="scale")
        );
        let body = ast
            .functions
            .iter()
            .find(|f| f.name == "main")
            .unwrap()
            .body
            .as_ref()
            .unwrap();
        let Stmt::Bind(b) = &body[0] else { panic!() };
        assert_eq!(b.ty, Some(Type::named("birds.model.Bird")));
        let ExprKind::Call(target, _, _) = &b.value.as_ref().unwrap().kind else {
            panic!()
        };
        assert!(matches!(&target.kind,ExprKind::Name(n) if n=="birds.model.Bird"));
        fs::write(&app, "import birds.model; func main(){ model.internal() }").unwrap();
        assert!(
            load(&app)
                .unwrap_err()
                .contains("does not export 'internal'")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reports_the_cycle_and_source_path() {
        let root =
            std::env::temp_dir().join(format!("naviary-module-cycle-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("a.navi"), "import b;").unwrap();
        fs::write(root.join("b.navi"), "import a;").unwrap();
        let err = load(&root.join("a.navi")).unwrap_err();
        assert!(err.contains("cyclic imports") && err.contains("a.navi") && err.contains("b.navi"));
        fs::write(root.join("b.navi"), "\nfunc (){}").unwrap();
        assert!(
            load(&root.join("a.navi"))
                .unwrap_err()
                .contains("b.navi:2:")
        );
        fs::write(root.join("a.navi"), "import b; func main(){}").unwrap();
        fs::write(
            root.join("b.navi"),
            "export func bad() -> int {\n  let 새 = 1; 혼동\n}",
        )
        .unwrap();
        let err = check(&root.join("a.navi")).err().unwrap();
        assert!(err.contains("b.navi:2:14:"), "{err}");
        fs::remove_dir_all(root).unwrap();
    }
}
