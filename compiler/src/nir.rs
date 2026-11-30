mod constructors;
mod coverage;
pub(crate) const DEFAULT_NIL: usize = usize::MAX - 2;
pub(crate) const DEFAULT_ARRAY: usize = usize::MAX - 3;
mod closures;
use crate::ast::{self, *};
use crate::numeric::Numeric;
use closures::{CapturedBindings, Closure, Inference};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::{cell::RefCell, rc::Rc};

/// The syntax owns every expression referenced by these lowering tables.
pub struct Program {
    pub(crate) implicit_shapes: HashMap<usize, Type>,
    pub(crate) parameter_tests: HashSet<usize>,
    pub(crate) reified: HashMap<usize, Vec<Type>>,
    pub(crate) ancestors: HashMap<String, Vec<Type>>,
    pub(crate) known_tests: HashSet<usize>,
    pub(crate) runtime_shapes: bool,
    pub(crate) public_fields: HashMap<String, BTreeMap<String, Type>>,
    pub(crate) initialized_prefix: HashMap<usize, usize>,
    pub(crate) closures: HashMap<usize, Closure>,
    pub(crate) bound_methods: HashMap<usize, Target>,
    pub(crate) immutable_reads: HashSet<usize>,
    pub(crate) boxed: HashSet<usize>,
    pub(crate) ast: Box<ast::Program>,
    pub(crate) types: HashMap<usize, Type>,
    pub(crate) spread_shapes: HashMap<usize, Vec<(usize, usize, Type)>>,
    pub(crate) spread_widths: HashMap<usize, Vec<Option<Numeric>>>,
    pub(crate) intermediate_widths: HashMap<usize, Numeric>,
    pub(crate) patterns: HashMap<usize, Type>,
    pub(crate) calls: HashMap<usize, Call>,
    pub(crate) fields: HashMap<usize, usize>,
    pub(crate) classes: BTreeMap<String, Layout>,
}

#[derive(Clone, Debug)]
pub(crate) struct Layout {
    /// An inherited field retains its slot. Constructor parameters reusing an inherited name share it.
    pub(crate) fields: Vec<Field>,
    /// Concrete implementation owner by method name. Missing bodies on interfaces are declarations.
    pub(crate) methods: BTreeMap<String, String>,
}

#[derive(Clone, Debug)]
pub(crate) struct Field {
    pub(crate) name: String,
    pub(crate) owner: String,
    pub(crate) ty: Type,
    pub(crate) mutable: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Call {
    pub(crate) target: Target,
    /// Source argument indices in parameter order. Evaluate in source order before reordering.
    pub(crate) order: Vec<usize>,
}

#[derive(Clone, Debug)]
pub(crate) enum Target {
    Closure,
    Curried(Box<Target>),
    Function(String),
    Constructor(String),
    Secondary(String, usize),
    Method(String),
    DirectMethod(String, String),
    Builtin(String),
}

impl Program {
    pub(crate) fn ty(&self, expr: &Expr) -> &Type {
        &self.types[&(expr as *const Expr as usize)]
    }
    pub(crate) fn call(&self, expr: &Expr) -> &Call {
        &self.calls[&(expr as *const Expr as usize)]
    }
    pub(crate) fn field(&self, expr: &Expr) -> usize {
        self.fields[&(expr as *const Expr as usize)]
    }
}

pub(crate) const PACK: usize = usize::MAX - 1;
pub(crate) const EXPAND: usize = usize::MAX - 4;
type Checked<T> = Result<T, String>;
type Vars = HashMap<String, Type>;
// In unconstrained inference, retain the declared optional of a value proved
// by a new flow rule. Existing collections and generic calls keep their type.
static INFERRED_VALUE: std::sync::LazyLock<Type> =
    std::sync::LazyLock::new(|| Type::named("$inferred"));

impl Type {
    pub(crate) fn substitute(&self, vars: &Vars) -> Type {
        match self {
            Self::Named(n, args) => vars.get(n).cloned().unwrap_or_else(|| {
                Self::Named(n.clone(), args.iter().map(|t| t.substitute(vars)).collect())
            }),
            Self::Record(fields) => Self::Record(
                fields
                    .iter()
                    .map(|(k, t)| (k.clone(), t.substitute(vars)))
                    .collect(),
            ),
            Self::Array(t) => Self::Array(Box::new(t.substitute(vars))),
            Self::Optional(t) => Self::Optional(Box::new(t.substitute(vars))),
            Self::Tuple(items) => Self::Tuple(
                items
                    .iter()
                    .map(|(n, t)| (n.clone(), t.substitute(vars)))
                    .collect(),
            ),
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Named(n, args)
                if matches!(n.as_str(), "$func" | "$varfunc") && !args.is_empty() =>
            {
                let (result, params) = args.split_last().unwrap();
                format!(
                    "func({}) -> {}",
                    params
                        .iter()
                        .map(Type::label)
                        .collect::<Vec<_>>()
                        .join(", "),
                    result.label()
                )
            }
            Self::Named(n, args) if args.is_empty() => n.clone(),
            Self::Named(n, args) => format!(
                "{n}<{}>",
                args.iter().map(Type::label).collect::<Vec<_>>().join(", ")
            ),
            Self::Record(fields) => format!(
                "{{{}}}",
                fields
                    .iter()
                    .map(|(k, t)| format!("{k}: {}", t.label()))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::Array(t) => format!("{}[]", t.label()),
            Self::Optional(t) => format!("{}?", t.label()),
            Self::Tuple(items) => format!(
                "({})",
                items
                    .iter()
                    .map(|(n, t)| n
                        .as_ref()
                        .map_or_else(|| t.label(), |n| format!("{n}: {}", t.label())))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }

    fn is(&self, name: &str) -> bool {
        matches!(self, Self::Named(n,args) if n == name && args.is_empty())
    }

    fn contains(&self, name: &str) -> bool {
        match self {
            Type::Named(n, ts) => n == name || ts.iter().any(|t| t.contains(name)),
            Type::Array(t) | Type::Optional(t) => t.contains(name),
            Type::Tuple(ts) => ts.iter().any(|(_, t)| t.contains(name)),
            Type::Record(fields) => fields.values().any(|t| t.contains(name)),
        }
    }

    pub(crate) fn items(&self) -> Option<&Type> {
        match self {
            Self::Array(item) => Some(item),
            Self::Named(name, args) if name == "List" && args.len() == 1 => args.first(),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
struct Arguments<'a> {
    call: usize,
    types: &'a [Type],
    values: &'a [(Option<String>, Expr)],
    expected: Option<&'a Type>,
}

#[derive(Default)]
struct Checker<'a> {
    projected_input: Option<(usize, Option<Type>, Scope)>,
    implicit_shapes: HashMap<usize, Type>,
    parameter_tests: HashSet<usize>,
    reified: HashMap<usize, Vec<Type>>,
    known_tests: HashSet<usize>,
    record_targets: HashSet<Type>,
    initialized_prefix: HashMap<usize, usize>,
    enums: Cow<'a, BTreeMap<String, Vec<(String, String)>>>,
    patterns: HashMap<usize, Type>,
    inference: RefCell<Inference>,
    closures: HashMap<usize, Closure>,
    bound_methods: HashMap<usize, Target>,
    immutable_reads: HashSet<usize>,
    boxed: Cow<'a, HashSet<usize>>,
    functions: Cow<'a, HashMap<&'a str, &'a Function>>,
    declarations: Cow<'a, HashMap<&'a str, &'a Class>>,
    classes: Cow<'a, BTreeMap<String, Layout>>,
    types: HashMap<usize, Type>,
    spread_shapes: HashMap<usize, Vec<(usize, usize, Type)>>,
    spread_widths: HashMap<usize, Vec<Option<Numeric>>>,
    intermediate_widths: HashMap<usize, Numeric>,
    calls: HashMap<usize, Call>,
    fields: HashMap<usize, usize>,
    globals: Cow<'a, Vars>,
}

#[derive(Clone, Default)]
struct Scope {
    // Only a private signature lookup may recover from provisional expression errors.
    project_receiver: bool,
    prepared_input: Option<(usize, Type)>,

    origins: HashMap<String, (usize, usize)>,
    non_nil: HashSet<usize>,
    // Traditional if-branch refinements also exclude optional-only operations.
    // Facts first proved by a loop guard or a terminating branch preserve them.
    branch_non_nil: HashSet<usize>,
    inferred_in_loop: HashSet<usize>,
    loop_check: Option<Rc<RefCell<LoopCheck>>>,
    // The most recently checked nil comparison, keyed by expression identity.
    nil_guard: Option<(usize, usize, bool)>,
    capture_stack: Vec<Rc<RefCell<CapturedBindings>>>,
    locals: HashMap<String, (Type, bool)>,
    bounds: HashMap<String, Vec<Type>>,
    owner: Option<Type>,
    result: Option<Type>,
    loop_edges: Option<Rc<RefCell<LoopEdges>>>,
    unreachable: bool,
    initialized_fields: Option<HashSet<String>>,
    constructing: bool,
}

#[derive(Default)]
struct LoopEdges {
    continues: Vec<HashSet<usize>>,
    breaks: Vec<HashSet<usize>>,
}

// Only expressions from the current loop need to be lowered again when a
// back edge invalidates a proof. Earlier functions and layouts stay intact.
#[derive(Default)]
struct LoopCheck {
    nodes: Vec<usize>,
    provisional: usize,
}

pub fn check(ast: ast::Program) -> Checked<Program> {
    let ast = Box::new(ast);
    let mut checker = Checker {
        enums: Cow::Borrowed(&ast.enums),
        ..Checker::default()
    };
    let mut names = HashSet::new();
    for (name, span) in ast
        .classes
        .iter()
        .map(|c| (&c.name, c.span))
        .chain(ast.functions.iter().map(|f| (&f.name, f.span)))
        .chain(ast.constants.iter().map(|b| (&b.name, b.span)))
    {
        if !names.insert(name) {
            return Err(ast.diagnostic(name, span, format!("duplicate declaration '{name}'")));
        }
    }
    for c in &ast.classes {
        if matches!(
            c.name.rsplit('.').next().unwrap_or(&c.name),
            "int"
                | "float"
                | "i8"
                | "i16"
                | "i32"
                | "i64"
                | "f32"
                | "f64"
                | "string"
                | "bool"
                | "void"
                | "Result"
                | "Map"
                | "Set"
                | "Range"
                | "Task"
                | "nil"
                | "this"
                | "super"
        ) {
            return Err(ast.diagnostic(
                &c.name,
                c.span,
                format!("reserved type name '{}'", c.name),
            ));
        }
        checker.declarations.to_mut().insert(&c.name, c);
    }
    ast.functions.iter().for_each(|f| {
        checker.functions.to_mut().insert(&f.name, f);
    });
    for c in &ast.classes {
        checker
            .layout(c, &mut HashSet::new())
            .map_err(|e| ast.diagnostic(&c.name, c.span, format!("class {}: {e}", c.name)))?;
    }
    // Resolve all signatures before any initializer or body can use them.
    for (name, t) in &ast.aliases {
        checker
            .validate_value(
                &t.expanded(&ast.aliases, &mut HashSet::new())?,
                &Scope::default(),
            )
            .map_err(|e| ast.diagnostic(name, crate::source::span::Span::new(0, 0), e))?;
    }
    for c in &ast.classes {
        for (parent, _) in &c.bases {
            if let Type::Named(name, _) = parent
                && let Some(variants) = ast.enums.get(name)
                && !variants.iter().any(|(_, n)| n == &c.name)
            {
                return Err(ast.diagnostic(
                    &c.name,
                    c.span,
                    format!("cannot extend sealed enum '{name}'"),
                ));
            }
        }
    }
    for c in &ast.classes {
        let mut scope = Scope::default();
        let class_error = |e| ast.diagnostic(&c.name, c.span, format!("class {}: {e}", c.name));
        checker
            .generics(&c.generics, &mut scope)
            .map_err(class_error)?;
        for (base, _) in &c.bases {
            checker.validate_value(base, &scope).map_err(class_error)?;
        }
        for field in &checker.classes[&c.name].fields {
            checker
                .validate_value(&field.ty, &scope)
                .map_err(class_error)?;
        }
        for m in &c.methods {
            checker.signature(m, scope.clone()).map_err(|e| {
                ast.diagnostic(
                    &c.name,
                    m.span,
                    format!("method {}.{}: {e}", c.name, m.name),
                )
            })?;
        }
    }
    for f in &ast.functions {
        checker
            .signature(f, Scope::default())
            .map_err(|e| ast.diagnostic(&f.name, f.span, format!("function {}: {e}", f.name)))?;
    }
    let mut globals = Scope::default();
    for b in &ast.constants {
        let ty = checker
            .binding(b, &mut globals, false)
            .map_err(|e| ast.diagnostic(&b.name, b.span, format!("{}: {e}", b.name)))?;
        checker.globals.to_mut().insert(b.name.clone(), ty);
    }
    for c in &ast.classes {
        checker
            .class(c)
            .map_err(|e| ast.diagnostic(&c.name, c.span, format!("class {}: {e}", c.name)))?;
    }
    let mut c_symbols = HashMap::new();
    for f in &ast.functions {
        if let Some(symbol) = ast.foreign.get(&f.name) {
            if symbol == "main" || symbol.starts_with("na_") || !symbol.is_ascii() {
                return Err(ast.diagnostic(
                    &f.name,
                    f.span,
                    "foreign symbols require an ASCII C identifier outside the runtime namespace"
                        .into(),
                ));
            }
            if matches!(
                symbol.as_str(),
                "auto"
                    | "break"
                    | "case"
                    | "char"
                    | "const"
                    | "continue"
                    | "default"
                    | "do"
                    | "double"
                    | "else"
                    | "enum"
                    | "extern"
                    | "float"
                    | "for"
                    | "goto"
                    | "if"
                    | "inline"
                    | "int"
                    | "long"
                    | "register"
                    | "restrict"
                    | "return"
                    | "short"
                    | "signed"
                    | "sizeof"
                    | "static"
                    | "struct"
                    | "switch"
                    | "typedef"
                    | "union"
                    | "unsigned"
                    | "void"
                    | "volatile"
                    | "while"
                    | "_Alignas"
                    | "_Alignof"
                    | "_Atomic"
                    | "_Bool"
                    | "_Complex"
                    | "_Generic"
                    | "_Imaginary"
                    | "_Noreturn"
                    | "_Static_assert"
                    | "_Thread_local"
            ) {
                return Err(ast.diagnostic(
                    &f.name,
                    f.span,
                    format!("'{symbol}' is a reserved C keyword"),
                ));
            }
            if !f.generics.is_empty()
                || f.params
                    .iter()
                    .any(|p| p.ty.c_type().is_none() || p.ty.is("void"))
                || f.result.c_type().is_none()
            {
                return Err(ast.diagnostic(
                    &f.name,
                    f.span,
                    "C signatures support bool, numeric types, UTF-8 string, and void return"
                        .into(),
                ));
            }
            let signature = (
                f.params.iter().map(|p| &p.ty).collect::<Vec<_>>(),
                &f.result,
            );
            if let Some((previous, defined)) = c_symbols.get(symbol)
                && (*previous != signature || (*defined && f.body.is_some()))
            {
                return Err(ast.diagnostic(
                    &f.name,
                    f.span,
                    format!("conflicting C declarations for '{symbol}'"),
                ));
            }
            let defined = f.body.is_some() || c_symbols.get(symbol).is_some_and(|(_, x)| *x);
            c_symbols.insert(symbol, (signature, defined));
            if f.body.is_none() {
                continue;
            }
        }
        checker
            .function(f, Scope::default(), None)
            .map_err(|e| ast.diagnostic(&f.name, f.span, format!("function {}: {e}", f.name)))?;
    }
    if ast.library {
        if !ast
            .functions
            .iter()
            .any(|f| f.body.is_some() && ast.foreign.contains_key(&f.name))
        {
            return Err("library needs an exported C function".into());
        }
    } else if ast.test_entries.is_empty() {
        let main = checker.functions.get("main").ok_or_else(|| {
            ast.diagnostic(
                "",
                crate::source::span::Span::new(0, 0),
                "missing entry point 'func main()'".into(),
            )
        })?;
        if !main.params.is_empty()
            || !main.generics.is_empty()
            || !(main.result.is("void") || main.result.is("int"))
        {
            return Err(ast.diagnostic(
                "main",
                main.span,
                "main must take no arguments and return void or int".into(),
            ));
        }
    } else {
        for name in &ast.test_entries {
            let f = &checker.functions[name.as_str()];
            if !f.params.is_empty()
                || !f.generics.is_empty()
                || !(f.result.is("void") || f.result.is("int") || f.result.is("bool"))
            {
                return Err(ast.diagnostic(
                    name,
                    f.span,
                    "test functions take no arguments and return void, bool or int".into(),
                ));
            }
        }
    }
    {
        let inference = checker.inference.borrow();
        for (op, a, b) in &inference.operations {
            checker.operator(
                op,
                &inference.resolve(a, true),
                &inference.resolve(b, true),
                &Scope::default(),
            )?;
        }
        checker
            .reified
            .values_mut()
            .flatten()
            .for_each(|ty| *ty = inference.resolve(ty, true));
        checker
            .spread_shapes
            .values_mut()
            .flatten()
            .for_each(|(_, _, ty)| *ty = inference.resolve(ty, true));
        checker
            .implicit_shapes
            .values_mut()
            .for_each(|ty| *ty = inference.resolve(ty, true));
        checker
            .types
            .values_mut()
            .for_each(|ty| *ty = inference.resolve(ty, true));
        checker
            .closures
            .values_mut()
            .flat_map(|c| c.captures.values_mut())
            .for_each(|(ty, _)| *ty = inference.resolve(ty, true));
    }
    checker.implicit_shapes.retain(|id, target| {
        // Lifting this Result to an optional preserves both concrete payload types.
        if let Type::Optional(inner) = target
            && let Type::Named(name, args) = inner.as_ref()
            && name == "Result"
            && checker.types.get(id) == Some(inner)
            && args.iter().all(|arg| {
                arg.numeric().is_some() || arg.is("bool") || arg.is("string")
                    || matches!(arg, Type::Named(name, params) if params.is_empty() && checker.classes.contains_key(name))
            })
        {
            return false;
        }
        let Type::Record(required) = target else {
            return true;
        };
        let Some(Type::Named(name, args)) = checker.types.get(id) else {
            return true;
        };
        let Some(layout) = checker.classes.get(name) else {
            return true;
        };
        // A nominal, immutable scalar field retains its declared type through every alias.
        !args.is_empty()
            || required.is_empty()
            || !required.iter().all(|(key, ty)| {
                (ty.numeric().is_some() || ty.is("string") || ty.is("bool"))
                    && layout.fields.iter().any(|field| {
                        &field.name == key
                            && !field.mutable
                            && &field.ty == ty
                            && checker.declarations[field.owner.as_str()]
                                .access
                                .get(key)
                                .copied()
                                .unwrap_or_default()
                                == Visibility::Public
                    })
            })
    });
    let runtime_shapes = !checker.record_targets.is_empty()
        || !checker.parameter_tests.is_empty()
        || !checker.implicit_shapes.is_empty()
        || !checker.spread_shapes.is_empty();
    let public_fields = if runtime_shapes {
        ast.classes
            .iter()
            .map(|c| {
                let ty = checker.class_type(c);
                let fields = checker.classes[&c.name]
                    .fields
                    .iter()
                    .filter_map(|f| {
                        checker
                            .structural_field(&ty, &f.name)
                            .map(|t| (f.name.clone(), t))
                    })
                    .collect();
                (c.name.clone(), fields)
            })
            .collect()
    } else {
        HashMap::new()
    };
    let ancestors = ast
        .classes
        .iter()
        .map(|c| (c.name.clone(), checker.ancestors(&checker.class_type(c))))
        .collect();
    let Checker {
        implicit_shapes,
        parameter_tests,
        reified,
        known_tests,
        initialized_prefix,
        immutable_reads,
        boxed,
        closures,
        bound_methods,
        classes,
        patterns,
        types,
        spread_shapes,
        spread_widths,
        intermediate_widths,
        calls,
        fields,
        ..
    } = checker;
    Ok(Program {
        implicit_shapes,
        parameter_tests,
        reified,
        ancestors,
        known_tests,
        runtime_shapes,
        public_fields,
        initialized_prefix,
        immutable_reads,
        boxed: boxed.into_owned(),
        closures,
        bound_methods,
        classes: classes.into_owned(),
        ast,
        patterns,
        types,
        spread_shapes,
        spread_widths,
        intermediate_widths,
        calls,
        fields,
    })
}

impl<'a> Checker<'a> {
    fn class_type(&self, c: &Class) -> Type {
        Type::Named(
            c.name.clone(),
            c.generics.iter().map(|g| Type::named(&g.name)).collect(),
        )
    }

    fn ancestors(&self, ty: &Type) -> Vec<Type> {
        let mut result = vec![ty.clone()];
        let mut at = 0;
        while at < result.len() {
            if let Type::Named(name, args) = &result[at]
                && let Some(c) = self.declarations.get(name.as_str())
            {
                let vars = c
                    .generics
                    .iter()
                    .zip(args)
                    .map(|(g, t)| (g.name.clone(), t.clone()))
                    .collect();
                let bases: Vec<_> = c.bases.iter().map(|(b, _)| b.substitute(&vars)).collect();
                bases.into_iter().for_each(|base| {
                    if !result.contains(&base) {
                        result.push(base);
                    }
                });
            }
            at += 1;
        }
        result
    }

    fn layout(&mut self, c: &'a Class, pending: &mut HashSet<String>) -> Checked<Layout> {
        if let Some(layout) = self.classes.get(&c.name) {
            return Ok(layout.clone());
        }
        if !pending.insert(c.name.clone()) {
            return Err("inheritance cycle".into());
        }
        let mut layout = Layout {
            fields: Vec::new(),
            methods: BTreeMap::new(),
        };
        let mut parent = false;
        let mut interface_methods = BTreeMap::new();
        let mut base_names = HashSet::new();
        let mut own_fields = HashSet::new();
        for (base, args) in &c.bases {
            let Type::Named(name, types) = base else {
                return Err("expected a named base class or interface".into());
            };
            let class = self
                .declarations
                .get(name.as_str())
                .copied()
                .ok_or_else(|| format!("unknown base '{name}'"))?;
            if !base_names.insert(name) {
                return Err(format!("duplicate base '{name}'"));
            }
            if class.generics.len() != types.len() {
                return Err(format!("wrong number of type arguments for '{name}'"));
            }
            let inherited = self.layout(class, pending)?;
            if class.interface {
                if !args.is_empty() {
                    return Err("interfaces have no constructor".into());
                }
                interface_methods.extend(inherited.methods);
                continue;
            }
            if c.interface || parent {
                return Err("only a class may extend a single concrete base".into());
            }
            parent = true;
            let vars = class
                .generics
                .iter()
                .zip(types)
                .map(|(g, t)| (g.name.clone(), t.clone()))
                .collect();
            layout.fields = inherited
                .fields
                .into_iter()
                .map(|mut f| {
                    f.ty = f.ty.substitute(&vars);
                    f
                })
                .collect();
            layout.methods = inherited.methods;
        }
        if c.interface && (!c.params.is_empty() || !c.fields.is_empty()) {
            return Err("interface cannot declare fields".into());
        }
        for (name, ty, mutable, is_param) in c
            .params
            .iter()
            .map(|p| (&p.name, Some(p.ty.clone()), p.mutable, true))
            .chain(c.fields.iter().map(|f| {
                (
                    &f.name,
                    f.ty.clone()
                        .or_else(|| f.value.as_ref().and_then(Self::literal_type)),
                    f.mutable,
                    false,
                )
            }))
        {
            if matches!(name.as_str(), "this" | "super") {
                return Err(format!("reserved field name '{name}'"));
            }
            if !own_fields.insert(name) {
                return Err(format!("duplicate field '{name}'"));
            }
            let ty = ty.ok_or_else(|| {
                format!("field '{name}' requires an explicit type for this initializer")
            })?;
            if let Some(inherited) = layout.fields.iter().find(|f| &f.name == name) {
                if !is_param || inherited.ty != ty || (mutable && !inherited.mutable) {
                    return Err(format!("field '{name}' conflicts with inherited field"));
                }
            } else {
                layout.fields.push(Field {
                    owner: c.name.clone(),
                    name: name.clone(),
                    ty,
                    mutable,
                });
            }
        }
        let mut methods = HashSet::new();
        for m in &c.methods {
            if !methods.insert(&m.name) {
                return Err(format!("duplicate method '{}'", m.name));
            }
            if layout.fields.iter().any(|f| f.name == m.name) {
                return Err(format!("method '{}' conflicts with a field", m.name));
            }
            if let Some(owner) = layout
                .methods
                .get(&m.name)
                .or_else(|| interface_methods.get(&m.name))
            {
                let inherited = self.declarations[owner.as_str()]
                    .access
                    .get(&m.name)
                    .copied()
                    .unwrap_or_default();
                if inherited == Visibility::Private
                    || c.access.get(&m.name).copied().unwrap_or_default() < inherited
                {
                    return Err(format!(
                        "method '{}' conflicts with inherited visibility",
                        m.name
                    ));
                }
            }
            let inherited_class_method = layout
                .methods
                .get(&m.name)
                .is_some_and(|name| !self.declarations[name.as_str()].interface);
            let inherited =
                layout.methods.contains_key(&m.name) || interface_methods.contains_key(&m.name);
            if (m.is_override && !inherited) || (!m.is_override && inherited_class_method) {
                return Err(format!("incorrect override declaration for '{}'", m.name));
            }
            layout.methods.insert(m.name.clone(), c.name.clone());
        }
        for (name, owner) in interface_methods {
            layout.methods.entry(name).or_insert(owner);
        }
        pending.remove(&c.name);
        self.classes.to_mut().insert(c.name.clone(), layout.clone());
        Ok(layout)
    }

    fn literal_type(e: &Expr) -> Option<Type> {
        match &e.kind {
            ExprKind::Int(_) => Some(Type::named("int")),
            ExprKind::Float(_) => Some(Type::named("float")),
            ExprKind::String(_) | ExprKind::Interpolate(_) => Some(Type::named("string")),
            ExprKind::Bool(_) => Some(Type::named("bool")),
            ExprKind::Array(es) if !es.is_empty() => {
                let t = Self::literal_type(&es[0])?;
                es.iter()
                    .all(|e| Self::literal_type(e).as_ref() == Some(&t))
                    .then(|| Type::Array(Box::new(t)))
            }
            _ => None,
        }
    }

    fn accepts(&self, to: &Type, from: &Type, scope: &Scope, allow_unknown_fields: bool) -> bool {
        if to == from || from.is("$never") {
            return true;
        }
        match (to, from) {
            (Type::Optional(inner), Type::Optional(value)) => self.accepts(inner, value, scope, allow_unknown_fields),
            (Type::Optional(inner), _) => from.is("nil") || self.accepts(inner, from, scope, allow_unknown_fields),
            (Type::Named(n, ts), Type::Named(m, us)) if n == "Result" && n == m => {
                ts.iter().zip(us).all(|(t, u)| self.accepts(t, u, scope, allow_unknown_fields))
            }
            (Type::Record(fields), _)
                if matches!(from, Type::Record(_))
                    || matches!(from,Type::Named(n,_) if self.classes.contains_key(n)) =>
            {
                fields.iter().all(|(name, ty)| {
                    self.structural_field(from, name)
                        .map_or_else(|| {
                            matches!(ty, Type::Optional(_)) && (allow_unknown_fields || matches!(from,Type::Named(owner,_) if self.declarations.values()
                                .filter(|class| !class.interface && !class.is_abstract)
                                .all(|class| {
                                    let actual=self.class_type(class);
                                    !self.ancestors(&actual).iter().any(|base| matches!(base,Type::Named(n,_) if n==owner))
                                        || self.structural_field(&actual,name).is_none_or(|field|self.accepts(ty,&field,scope,false))
                                })))
                        }, |actual| self.accepts(ty, &actual, scope, allow_unknown_fields))
                })
            }
            (Type::Tuple(ts), Type::Tuple(us)) => {
                ts.len() == us.len()
                    && ts.iter().zip(us).all(|((n, t), (m, u))| {
                        (n.is_none() || n == m) && self.accepts(t, u, scope, allow_unknown_fields)
                    })
            }
            (_, Type::Named(n, args)) if args.is_empty() && scope.bounds.contains_key(n) => scope
                .bounds[n]
                .iter()
                .any(|bound| self.ancestors(bound).contains(to)),
            _ => self.ancestors(from).contains(to),
        }
    }

    fn expect(&self, to: &Type, from: &Type, scope: &Scope) -> Checked<()> {
        if self.inference.borrow().next != 0 {
            self.inference.borrow_mut().constrain(to, from)?;
            let (a, b) = {
                let inf = self.inference.borrow();
                (inf.resolve(to, false), inf.resolve(from, false))
            };
            if &a != to || &b != from {
                return self.expect(&a, &b, scope);
            }
        }
        if self.accepts(to, from, scope, true) {
            Ok(())
        } else {
            Err(format!("expected {}, found {}", to.label(), from.label()))
        }
    }

    fn validate(&self, ty: &Type, scope: &Scope) -> Checked<()> {
        match ty {
            Type::Named(name, args) if name == "Range" => {
                if args.len() > 1
                    || args
                        .first()
                        .is_some_and(|t| !matches!(t.numeric(), Some(Numeric::Signed(_))))
                {
                    return Err("Range requires a signed integer element type".into());
                }
                Ok(())
            }
            Type::Named(name, ts) if name == "Task" => {
                if ts.len() != 1 {
                    return Err("Task requires one result type".into());
                }
                self.validate(&ts[0], scope)
            }
            Type::Named(name, ts) if matches!(name.as_str(), "$func" | "$varfunc") => {
                let (result, params) = ts.split_last().ok_or("missing function result")?;
                params
                    .iter()
                    .try_for_each(|p| self.validate_value(p, scope))?;
                self.validate(result, scope)
            }

            Type::Array(t) | Type::Optional(t) => self.validate_value(t, scope),
            Type::Record(fields) => fields
                .values()
                .try_for_each(|t| self.validate_value(t, scope)),
            Type::Tuple(ts) => {
                let mut seen = HashSet::new();
                ts.iter().try_for_each(|(n, t)| {
                    if n.as_ref().is_some_and(|n| !seen.insert(n)) {
                        return Err("duplicate tuple field".into());
                    }
                    self.validate_value(t, scope)
                })
            }
            Type::Named(n, ts) => {
                let generics = self.declarations.get(n.as_str()).map(|c| &c.generics);
                let arity = match (generics, n.as_str()) {
                    (Some(gs), _) => gs.len(),
                    (
                        _,
                        "int" | "float" | "i8" | "i16" | "i32" | "i64" | "f32" | "f64" | "string"
                        | "bool" | "void",
                    ) => 0,
                    (_, "Map" | "Result") => 2,
                    (_, "List" | "Set") => 1,
                    _ if scope.bounds.contains_key(n) => 0,
                    _ => return Err(format!("unknown type '{n}'")),
                };
                if ts.len() != arity {
                    return Err(format!(
                        "{n} requires {arity} type arguments, got {}",
                        ts.len()
                    ));
                }
                ts.iter().try_for_each(|t| self.validate_value(t, scope))?;
                if let Some(gs) = generics {
                    self.constraints(
                        gs,
                        &gs.iter()
                            .zip(ts)
                            .map(|(g, t)| (g.name.clone(), t.clone()))
                            .collect(),
                        scope,
                    )?;
                }
                Ok(())
            }
        }
    }

    fn validate_value(&self, ty: &Type, scope: &Scope) -> Checked<()> {
        if ty.is("void") {
            return Err("void cannot be used as a value type".into());
        }
        self.validate(ty, scope)
    }

    fn constraints(&self, gs: &[Generic], vars: &Vars, scope: &Scope) -> Checked<()> {
        for g in gs {
            let ty = vars
                .get(&g.name)
                .ok_or_else(|| format!("cannot infer type parameter '{}'", g.name))?;
            if ty.contains("void") {
                return Err(format!(
                    "void cannot instantiate type parameter '{}'",
                    g.name
                ));
            }
            for bound in &g.constraints {
                self.expect(&bound.substitute(vars), ty, scope)
                    .map_err(|_| {
                        format!(
                            "{} does not satisfy constraint {} on {}",
                            ty.label(),
                            bound.label(),
                            g.name
                        )
                    })?;
            }
        }
        Ok(())
    }

    fn generics(&self, gs: &[Generic], scope: &mut Scope) -> Checked<()> {
        for g in gs {
            if self.declarations.contains_key(g.name.as_str())
                || [
                    "int", "float", "string", "bool", "void", "Map", "List", "Set", "Result", "i8",
                    "i16", "i32", "i64", "f32", "f64", "Range", "Task", "this", "super",
                ]
                .contains(&g.name.as_str())
                || scope
                    .bounds
                    .insert(g.name.clone(), g.constraints.clone())
                    .is_some()
            {
                return Err(format!("duplicate or reserved type parameter '{}'", g.name));
            }
        }
        gs.iter()
            .flat_map(|g| &g.constraints)
            .try_for_each(|bound| {
                self.validate_value(bound, scope)?;
                if !matches!(bound,Type::Named(n,_) if self.declarations.contains_key(n.as_str())) {
                    return Err("expected a class or interface constraint".into());
                }
                Ok(())
            })
    }

    fn vars_for(&self, receiver: &Type, owner: &str) -> Vars {
        self.ancestors(receiver)
            .iter()
            .find_map(|t| match t {
                Type::Named(name, ts) if name == owner => Some(
                    self.declarations[owner]
                        .generics
                        .iter()
                        .zip(ts)
                        .map(|(g, t)| (g.name.clone(), t.clone()))
                        .collect(),
                ),
                _ => None,
            })
            .unwrap_or_default()
    }

    fn class(&mut self, c: &'a Class) -> Checked<()> {
        let this = self.class_type(c);
        let mut scope = Scope {
            owner: Some(this.clone()),
            ..Scope::default()
        };
        self.generics(&c.generics, &mut scope)?;
        c.params
            .iter()
            .try_for_each(|p| self.validate_value(&p.ty, &scope))?;
        for p in &c.params {
            scope
                .origins
                .insert(p.name.clone(), (0, p as *const _ as usize));
            scope.locals.insert(p.name.clone(), (p.ty.clone(), false));
        }
        for (base, args) in &c.bases {
            self.validate_value(base, &scope)?;
            let Type::Named(name, _) = base else {
                unreachable!()
            };
            let parent = self.declarations[name.as_str()];
            if !parent.interface {
                if args.len() != parent.params.len() {
                    return Err(format!(
                        "base constructor '{name}' expects {} arguments",
                        parent.params.len()
                    ));
                }
                let vars = self.vars_for(&this, name);
                for (arg, p) in args.iter().zip(&parent.params) {
                    let expected = p.ty.substitute(&vars);
                    let ty = self.expression(arg, &mut scope, Some(&expected))?;
                    self.expect(&expected, &ty, &scope)?;
                }
            }
        }
        scope.initialized_fields = Some(
            self.classes[&c.name]
                .fields
                .iter()
                .filter(|f| f.owner != c.name || c.params.iter().any(|p| p.name == f.name))
                .map(|f| f.name.clone())
                .collect(),
        );
        for field in &c.fields {
            self.binding(field, &mut scope, true)?;
            scope
                .initialized_fields
                .as_mut()
                .unwrap()
                .insert(field.name.clone());
        }
        scope.initialized_fields = None;
        scope.locals.clear();
        scope.origins.clear();
        scope.non_nil.clear();
        let ancestors = self.ancestors(&this);
        let mut inherited_types = HashSet::new();
        for base in ancestors.iter().skip(1) {
            let Type::Named(name, _) = base else {
                unreachable!()
            };
            if !inherited_types.insert(name) {
                return Err(format!("conflicting specializations of base '{name}'"));
            }
            let parent = self.declarations[name.as_str()];
            for required in &parent.methods {
                let Some(owner) = self.classes[&c.name].methods.get(&required.name) else {
                    return Err(format!(
                        "missing implementation of {name}.{}",
                        required.name
                    ));
                };
                let found = self.declarations[owner.as_str()]
                    .methods
                    .iter()
                    .find(|m| m.name == required.name)
                    .unwrap();
                if !c.interface && !c.is_abstract && found.body.is_none() {
                    return Err(format!(
                        "missing implementation of {name}.{}",
                        required.name
                    ));
                }
                let mut from = self.vars_for(&this, name);
                let to = self.vars_for(&this, owner);
                for (a, b) in required.generics.iter().zip(&found.generics) {
                    from.insert(a.name.clone(), Type::named(&b.name));
                }
                if parent
                    .access
                    .get(&required.name)
                    .copied()
                    .unwrap_or_default()
                    > self.declarations[owner.as_str()]
                        .access
                        .get(&found.name)
                        .copied()
                        .unwrap_or_default()
                {
                    return Err(format!(
                        "method '{}' conflicts with inherited visibility",
                        found.name
                    ));
                }
                if required.params.len() != found.params.len()
                    || required.generics.len() != found.generics.len()
                    || required.is_static != found.is_static
                    || required.result.substitute(&from) != found.result.substitute(&to)
                    || required.params.iter().zip(&found.params).any(|(a, b)| {
                        a.variadic != b.variadic || a.ty.substitute(&from) != b.ty.substitute(&to)
                    })
                    || required.generics.iter().zip(&found.generics).any(|(a, b)| {
                        a.constraints
                            .iter()
                            .map(|t| t.substitute(&from))
                            .ne(b.constraints.iter().map(|t| t.substitute(&to)))
                    })
                {
                    return Err(format!(
                        "method '{}' does not match {} signature",
                        required.name, name
                    ));
                }
            }
        }
        for ctor in &c.constructors {
            self.check_constructor(c, ctor, &scope)
                .map_err(|e| format!("byte {}: {e}", ctor.span.start()))?;
        }
        for m in &c.methods {
            self.function(m, scope.clone(), Some(c))
                .map_err(|e| format!("byte {}: {}: {e}", m.span.start(), m.name))?;
        }
        Ok(())
    }

    fn signature(&self, f: &Function, mut scope: Scope) -> Checked<Scope> {
        if f.is_static {
            scope.bounds.clear();
        }
        self.generics(&f.generics, &mut scope)?;
        self.validate(&f.result, &scope)?;
        scope.result = Some(f.result.clone());
        if !f.is_static
            && let Some(ty) = scope.owner.clone()
        {
            scope.locals.insert("this".into(), (ty, false));
        }
        for p in &f.params {
            if matches!(p.name.as_str(), "this" | "super") {
                return Err(format!("reserved parameter name '{}'", p.name));
            }
            self.validate_value(&p.ty, &scope)?;
            scope
                .origins
                .insert(p.name.clone(), (0, p as *const _ as usize));
            if scope
                .locals
                .insert(p.name.clone(), (p.ty.clone(), p.mutable))
                .is_some()
            {
                return Err(format!("duplicate parameter '{}'", p.name));
            }
        }
        Ok(scope)
    }

    fn function(&mut self, f: &Function, scope: Scope, owner: Option<&Class>) -> Checked<()> {
        let mut scope = self.signature(f, scope)?;
        if let Some(b) = &f.body {
            if owner.is_some_and(|c| c.interface) {
                return Err("interface methods cannot have bodies".into());
            }
            let discarded = Type::named("$discard");
            let ret = self.block(
                b,
                &mut scope,
                Some(if f.result.is("void") {
                    &discarded
                } else {
                    &f.result
                }),
            )?;
            if !f.result.is("void") {
                self.expect(&f.result, &ret, &scope)
                    .map_err(|err| match b.last() {
                        Some(Stmt::Expr(e)) => format!("byte {}: {err}", e.span.start()),
                        _ => err,
                    })?;
            }
        } else if !owner.is_some_and(|c| c.interface || c.is_abstract) {
            return Err(format!("missing body for '{}'", f.name));
        }
        Ok(())
    }

    fn binding(&mut self, b: &Binding, scope: &mut Scope, field: bool) -> Checked<Type> {
        if matches!(b.name.as_str(), "this" | "super") {
            return Err(format!("reserved variable name '{}'", b.name));
        }
        if let Some(t) = &b.ty {
            self.validate_value(t, scope)?;
        }
        let mut inferred_alias = None;
        let ty = if let Some(value) = &b.value {
            let hint = b
                .ty
                .as_ref()
                .or_else(|| (!matches!(value.kind, ExprKind::Name(_))).then_some(&*INFERRED_VALUE));
            let actual = self.expression(value, scope, hint)?;
            if let Some(t) = &b.ty {
                self.expect(t, &actual, scope)?;
                t.clone()
            } else {
                if actual.is("nil") || actual.is("void") {
                    return Err(format!("cannot infer value type for '{}'", b.name));
                }
                if !field
                    && let ExprKind::Name(name) = &value.kind
                    && !matches!(actual, Type::Optional(_))
                    && let Some((_, id)) = scope.origins.get(name)
                    && (scope.loop_check.is_some() || !scope.branch_non_nil.contains(id))
                    && let Some((declared @ Type::Optional(_), _)) = scope.locals.get(name)
                {
                    // The parser uses an immutable temporary for optional chaining.
                    // A regular alias keeps its existing declaration when a new flow
                    // fact makes the initializer safe to use as a non-optional.
                    let strict = scope.branch_non_nil.contains(id);
                    if strict {
                        scope.loop_check.as_ref().unwrap().borrow_mut().provisional += 1;
                    }
                    if !b.name.starts_with("$optional") {
                        inferred_alias = Some(strict);
                    }
                    declared.clone()
                } else {
                    actual
                }
            }
        } else {
            match &b.ty {
                Some(t @ Type::Optional(_)) if b.mutable || field => t.clone(),
                Some(t @ Type::Array(_)) if field => t.clone(),
                _ => return Err(format!("'{}' requires an initializer", b.name)),
            }
        };
        if !field {
            scope.origins.insert(
                b.name.clone(),
                (scope.capture_stack.len(), b as *const _ as usize),
            );
            scope.locals.insert(b.name.clone(), (ty.clone(), b.mutable));
            if let Some(strict) = inferred_alias {
                let id = b as *const _ as usize;
                scope.non_nil.insert(id);
                if strict {
                    scope.branch_non_nil.insert(id);
                    scope.inferred_in_loop.insert(id);
                }
            }
        }
        Ok(ty)
    }

    fn block(&mut self, b: &[Stmt], outer: &mut Scope, hint: Option<&Type>) -> Checked<Type> {
        let mut scope = outer.clone();
        let mut names = HashSet::new();
        let mut result = Type::named("void");
        let mut terminated = false;
        for (i, s) in b.iter().enumerate() {
            result = match s {
                Stmt::Defer(cleanup) => {
                    self.expression(cleanup, &mut scope, None)?;
                    Type::named("void")
                }
                Stmt::Bind(v) => {
                    if !names.insert(&v.name) {
                        return Err(format!("duplicate local '{}'", v.name));
                    }
                    self.binding(v, &mut scope, false)
                        .map_err(|e| format!("byte {}: {e}", v.span.start()))?;
                    Type::named("void")
                }
                Stmt::Expr(e) => {
                    let discarded = Type::named("$discard");
                    self.expression(
                        e,
                        &mut scope,
                        if i + 1 == b.len() {
                            hint
                        } else {
                            Some(&discarded)
                        },
                    )?
                }
                Stmt::Return(v) => {
                    let ret = scope.result.clone().ok_or("return outside a function")?;
                    let actual = match v {
                        Some(e) => self.expression(e, &mut scope, Some(&ret))?,
                        None => Type::named("void"),
                    };
                    self.expect(&ret, &actual, &scope).map_err(|err| match v {
                        Some(e) => format!("byte {}: {err}", e.span.start()),
                        None => err,
                    })?;
                    Type::named("$never")
                }
                Stmt::While(_, body) | Stmt::For(_, _, body) => {
                    let item = if let Stmt::For(name, items, _) = s {
                        if matches!(name.as_str(), "this" | "super") {
                            return Err(format!("reserved variable name '{name}'"));
                        }
                        let collection = self.expression(items, &mut scope, None)?;
                        let item = if let Type::Named(name, arguments) = &collection
                            && name == "Range"
                        {
                            arguments
                                .first()
                                .cloned()
                                .unwrap_or_else(|| Type::named("int"))
                        } else {
                            self.element(&collection)
                                .ok_or_else(|| format!("cannot iterate {}", collection.label()))?
                                .clone()
                        };
                        Some((name, item))
                    } else {
                        None
                    };
                    let mut header = scope.clone();
                    if let Some((name, item)) = item {
                        header.origins.insert(
                            name.clone(),
                            (header.capture_stack.len(), name as *const _ as usize),
                        );
                        header.locals.insert(name.clone(), (item, false));
                    }
                    // A later iteration can reach the condition and the first statement
                    // through either the end of the body or a continue. Only earlier
                    // proofs that survive every such edge are valid at the loop header.
                    let mutable_options: HashSet<_> = scope
                        .origins
                        .iter()
                        .filter_map(|(name, (_, id))| {
                            (scope.locals.get(name).is_some_and(|(ty, mutable)| {
                                *mutable && matches!(ty, Type::Optional(_))
                            }) && !self.boxed.contains(id))
                            .then_some(*id)
                        })
                        .collect();
                    header.non_nil.retain(|id| !self.boxed.contains(id));
                    let outermost = header.loop_check.is_none() && !mutable_options.is_empty();
                    if outermost {
                        header.loop_check = Some(Rc::default());
                    }
                    let journal = header.loop_check.clone();
                    let (nodes, provisional) = journal
                        .as_ref()
                        .map(|check| {
                            let check = check.borrow();
                            (check.nodes.len(), check.provisional)
                        })
                        .unwrap_or_default();
                    let outer_edges = scope.loop_edges.as_ref().map(|edges| {
                        let edges = edges.borrow();
                        (edges.continues.len(), edges.breaks.len())
                    });
                    let inference =
                        (!mutable_options.is_empty()).then(|| self.inference.borrow().clone());
                    let mut boxed = HashSet::new();
                    loop {
                        let mut inner = header.clone();
                        let mut exit = None;
                        if let Stmt::While(test, _) = s {
                            let t =
                                self.expression(test, &mut inner, Some(&Type::named("bool")))?;
                            self.expect(&Type::named("bool"), &t, &inner)?;
                            inner.unreachable |= matches!(test.kind, ExprKind::Bool(false));
                            if !matches!(test.kind, ExprKind::Bool(true)) {
                                exit = Some(inner.non_nil.clone());
                            }
                            if let Some((node, id, positive)) = inner.nil_guard
                                && node == test as *const _ as usize
                            {
                                if positive {
                                    inner.non_nil.insert(id);
                                } else if let Some(facts) = &mut exit {
                                    facts.insert(id);
                                }
                            }
                        } else {
                            exit = Some(inner.non_nil.clone());
                        }
                        inner.loop_edges = Some(Rc::default());
                        let ty = self.block(body, &mut inner, Some(&Type::named("$discard")))?;
                        let mut edges = inner.loop_edges.as_ref().unwrap().borrow_mut();
                        if !ty.is("$never") && !inner.unreachable {
                            edges.continues.push(inner.non_nil);
                        }
                        let previous = header.non_nil.len();
                        let previously_boxed = boxed.len();
                        if !edges.continues.is_empty() {
                            boxed.extend(mutable_options.intersection(&self.boxed).copied());
                            header.non_nil.retain(|id| {
                                !boxed.contains(id)
                                    && edges.continues.iter().all(|edge| edge.contains(id))
                            });
                        }
                        header
                            .branch_non_nil
                            .retain(|id| header.non_nil.contains(id));
                        let changed =
                            previous != header.non_nil.len() || boxed.len() != previously_boxed;
                        let confirm = outermost
                            && header
                                .loop_check
                                .as_ref()
                                .is_some_and(|check| check.borrow().provisional > provisional);
                        if changed || confirm {
                            let mut check = journal.as_ref().unwrap().borrow_mut();
                            check.provisional = provisional;
                            for id in check.nodes.drain(nodes..) {
                                self.implicit_shapes.remove(&id);
                                self.parameter_tests.remove(&id);
                                self.reified.remove(&id);
                                self.known_tests.remove(&id);
                                self.bound_methods.remove(&id);
                                self.types.remove(&id);
                                self.spread_shapes.remove(&id);
                                self.spread_widths.remove(&id);
                                self.intermediate_widths.remove(&id);
                                self.calls.remove(&id);
                                self.fields.remove(&id);
                                self.closures.remove(&id);
                            }
                            *self.inference.borrow_mut() = inference.as_ref().unwrap().clone();
                            if let Some((continues, breaks)) = outer_edges {
                                let mut edges = scope.loop_edges.as_ref().unwrap().borrow_mut();
                                edges.continues.truncate(continues);
                                edges.breaks.truncate(breaks);
                            }
                            // Inference and lowering must use the final header. Revisit
                            // any operation that needed an optional on a tentative pass
                            // under the original type and diagnostic rules.
                            header.loop_check = if changed { journal.clone() } else { None };
                            continue;
                        }
                        for edge in edges.breaks.drain(..) {
                            if let Some(facts) = &mut exit {
                                facts.retain(|id| edge.contains(id));
                            } else {
                                exit = Some(edge);
                            }
                        }
                        break if let Some(facts) = exit {
                            scope.branch_non_nil.retain(|id| facts.contains(id));
                            scope.non_nil = facts;
                            Type::named("void")
                        } else {
                            Type::named("$never")
                        };
                    }
                }
                Stmt::Break | Stmt::Continue => {
                    let edges = scope
                        .loop_edges
                        .as_ref()
                        .ok_or("loop control outside a loop")?;
                    if !scope.unreachable {
                        let mut edges = edges.borrow_mut();
                        if matches!(s, Stmt::Break) {
                            edges.breaks.push(scope.non_nil.clone());
                        } else {
                            edges.continues.push(scope.non_nil.clone());
                        }
                    }
                    Type::named("$never")
                }
            };
            terminated |= result.is("$never");
            scope.unreachable |= terminated;
        }
        // Local names may shadow an outer binding. Only its original identity can
        // carry a proof out of this lexical block.
        scope.non_nil.retain(|id| {
            outer.non_nil.contains(id) || outer.origins.values().any(|(_, origin)| origin == id)
        });
        outer
            .branch_non_nil
            .retain(|id| scope.branch_non_nil.contains(id));
        outer.non_nil = scope.non_nil;
        Ok(if terminated {
            Type::named("$never")
        } else {
            result
        })
    }

    fn element<'t>(&self, t: &'t Type) -> Option<&'t Type> {
        if matches!(t, Type::Named(n,_) if self.declarations.contains_key(n.as_str())) {
            None
        } else {
            t.items()
        }
    }

    fn common(&self, a: &Type, b: &Type, scope: &Scope) -> Checked<Type> {
        if let (Some(left), Some(right)) = (a.numeric(), b.numeric()) {
            return Ok(if left.promotes(right) { left } else { right }.ty());
        }
        if self.accepts(a, b, scope, true) {
            return Ok(a.clone());
        }
        if self.accepts(b, a, scope, true) {
            return Ok(b.clone());
        }
        if let (Type::Optional(x), Type::Optional(y)) = (a, b) {
            return self
                .common(x, y, scope)
                .map(|t| Type::Optional(Box::new(t)));
        }
        if let (Type::Optional(x), y) | (y, Type::Optional(x)) = (a, b) {
            return self
                .common(x, y, scope)
                .map(|t| Type::Optional(Box::new(t)));
        }
        if let (Type::Tuple(xs), Type::Tuple(ys)) = (a, b)
            && xs.len() == ys.len()
        {
            let fields = xs
                .iter()
                .zip(ys)
                .map(|((n, x), (m, y))| {
                    Ok((
                        if n == m { n.clone() } else { None },
                        self.common(x, y, scope)?,
                    ))
                })
                .collect::<Checked<_>>()?;
            return Ok(Type::Tuple(fields));
        }
        if a.is("nil") || b.is("nil") {
            let value = if a.is("nil") { b } else { a };
            if !value.is("void") {
                return Ok(Type::Optional(Box::new(value.clone())));
            }
        }
        if let (Type::Named(na, ta), Type::Named(nb, tb)) = (a, b) {
            if na == "Result" && nb == "Result" {
                let ts = ta
                    .iter()
                    .zip(tb)
                    .map(|(x, y)| self.common(x, y, scope))
                    .collect::<Checked<Vec<_>>>()?;
                let ret = Type::Named(na.clone(), ts);
                if self.accepts(&ret, a, scope, true) && self.accepts(&ret, b, scope, true) {
                    return Ok(ret);
                }
            }
            if let Some(base) = self
                .ancestors(a)
                .into_iter()
                .find(|parent| self.accepts(parent, b, scope, true))
            {
                return Ok(base);
            }
        }
        Err(format!(
            "incompatible types {} and {}",
            a.label(),
            b.label()
        ))
    }

    fn structural_field(&self, ty: &Type, name: &str) -> Option<Type> {
        match ty {
            Type::Record(fields) => fields.get(name).cloned(),
            Type::Named(n, _) => {
                let field = self
                    .classes
                    .get(n)?
                    .fields
                    .iter()
                    .find(|f| f.name == name)?;
                if self.declarations[field.owner.as_str()]
                    .access
                    .get(name)
                    .copied()
                    .unwrap_or_default()
                    != Visibility::Public
                {
                    return None;
                }
                Some(field.ty.substitute(&self.vars_for(ty, n)))
            }
            _ => None,
        }
    }

    fn field_type(
        &mut self,
        e: &Expr,
        base: &Type,
        name: &str,
        scope: &Scope,
    ) -> Checked<(Type, bool)> {
        if let Type::Record(fields) = base {
            return fields
                .get(name)
                .cloned()
                .map(|t| (t, false))
                .ok_or_else(|| format!("unknown record field '{name}'"));
        }
        if let Type::Tuple(ts) = base {
            let (index, (_, ty)) = ts
                .iter()
                .enumerate()
                .find(|(i, (n, _))| n.as_deref() == Some(name) || i.to_string() == name)
                .ok_or_else(|| format!("unknown tuple field '{name}'"))?;
            self.fields.insert(e as *const _ as usize, index);
            return Ok((ty.clone(), false));
        }
        let (class, ty) = self
            .receiver(base, scope, name, false)
            .ok_or_else(|| format!("{} has no field '{name}'", base.label()))?;
        let (index, field) = self.classes[&class.name]
            .fields
            .iter()
            .enumerate()
            .find(|(_, f)| f.name == name)
            .unwrap();
        self.member_access(&field.owner, name, scope)?;
        let vars = self.vars_for(&ty, &class.name);
        self.fields.insert(e as *const _ as usize, index);
        Ok((field.ty.substitute(&vars), field.mutable))
    }

    fn receiver(
        &self,
        base: &Type,
        scope: &Scope,
        name: &str,
        method: bool,
    ) -> Option<(&'a Class, Type)> {
        let Type::Named(n, _) = base else { return None };
        std::iter::once(base)
            .chain(scope.bounds.get(n).into_iter().flatten())
            .find_map(|ty| {
                let Type::Named(n, _) = ty else { return None };
                let c = self.declarations.get(n.as_str())?;
                let layout = &self.classes[&c.name];
                (if method {
                    layout.methods.contains_key(name)
                } else {
                    layout.fields.iter().any(|f| f.name == name)
                })
                .then(|| (*c, ty.clone()))
            })
    }

    fn expression(&mut self, e: &Expr, scope: &mut Scope, hint: Option<&Type>) -> Checked<Type> {
        if let Some((id, wanted, entry)) = &mut self.projected_input
            && *id == e as *const _ as usize
        {
            if let Some(t) = hint.filter(|t| !t.is("$inferred") && !t.is("$discard")) {
                *wanted = Some(t.clone());
                self.types.insert(*id, t.clone());
                return Ok(t.clone());
            }
            // A generic call tries the input's own type before borrowing a hint from later arguments.
            let mut entry = entry.clone();
            *id = usize::MAX;
            let actual = self.expression(e, &mut entry, hint);
            self.projected_input.as_mut().unwrap().0 = e as *const _ as usize;
            return actual;
        }
        if let Some((id, ty)) = &scope.prepared_input
            && *id == e as *const _ as usize
        {
            return Ok(ty.clone());
        }
        // The precedence parser builds a left spine for chains such as a+b+c.
        // Check each node with its original type context and source position.
        let entry = e;
        let destination = hint;
        let mut first = e;
        let mut parents = Vec::new();
        while let ExprKind::Binary(_, left, _) = &first.kind
            && matches!(left.kind, ExprKind::Binary(..))
        {
            if let Some(check) = &scope.loop_check {
                check.borrow_mut().nodes.push(first as *const _ as usize);
            }
            parents.push(first);
            first = left;
        }
        if let Some(check) = &scope.loop_check {
            check.borrow_mut().nodes.push(first as *const _ as usize);
        }
        let mut previous = None;
        for e in std::iter::once(first).chain(parents.into_iter().rev()) {
            let hint = if std::ptr::eq(e, entry) {
                destination
            } else {
                None
            };
            let inferred = hint.is_some_and(|t| t.is("$inferred"));
            let hint = hint.filter(|t| {
                (!t.is("$discard") && !inferred)
                    || matches!(
                        e.kind,
                        ExprKind::If(..)
                            | ExprKind::Block(..)
                            | ExprKind::Match(..)
                            | ExprKind::PipeCall(_, _, _, Some(_))
                    )
            });
            let ty = match (previous.take(), &e.kind) {
                (Some(left), ExprKind::Binary(op, a, b)) => {
                    self.binary(op, a, b, scope, hint, left)
                }
                _ => self.expr_kind(e, scope, hint),
            }
            .or_else(|err| {
                if scope.project_receiver {
                    Ok(self.inference.borrow_mut().variable())
                } else {
                    Err(err)
                }
            })
            .map_err(|s| {
                if s.starts_with("byte ") {
                    s
                } else {
                    format!("byte {}: {s}", e.span.start())
                }
            })?;
            let ty = if inferred
                && let ExprKind::Name(name) = &e.kind
                && let Some((_, id)) = scope.origins.get(name)
                && scope.non_nil.contains(id)
                && !scope.branch_non_nil.contains(id)
                && let Some((declared @ Type::Optional(_), _)) = scope.locals.get(name)
            {
                declared.clone()
            } else {
                ty
            };
            let wanted = match hint {
                Some(Type::Optional(inner)) => Some(inner.as_ref()),
                other => other,
            };
            let id = e as *const _ as usize;
            self.intermediate_widths.remove(&id);
            if let ExprKind::Int(n) = e.kind
                && wanted.and_then(Type::numeric).is_none()
                && !Numeric::Signed(usize::BITS).fits(n)
            {
                return Err(format!(
                    "byte {}: integer literal exceeds int",
                    e.span.start()
                ));
            }
            let mut intermediate = None;
            let ty = if let (Some(to), Some(from)) = (wanted.and_then(Type::numeric), ty.numeric())
            {
                let literal = match &e.kind {
                    ExprKind::Int(n) => Some(*n),
                    ExprKind::Unary(sign, value) if sign == "-" => match value.kind {
                        ExprKind::Int(n) => n.checked_neg(),
                        _ => None,
                    },
                    _ => None,
                };
                if literal.is_some_and(|n| !to.fits(n)) {
                    return Err(format!(
                        "byte {}: integer literal exceeds {}",
                        e.span.start(),
                        to.ty().label()
                    ));
                }
                let float_literal = matches!(e.kind, ExprKind::Float(_))
                    || matches!(&e.kind,ExprKind::Unary(op,v) if (op=="-" || op=="+") && matches!(v.kind, ExprKind::Float(_)));
                if to.promotes(from)
                    || literal.is_some()
                    || (float_literal && matches!(to, Numeric::Float(_)))
                {
                    if from != to && literal.is_none() && !float_literal {
                        intermediate = Some(from);
                    }
                    to.ty()
                } else {
                    ty
                }
            } else if let (Some(Type::Optional(target)), Type::Optional(source)) = (hint, &ty)
                && let (Some(to), Some(from)) = (target.numeric(), source.numeric())
                && to.promotes(from)
            {
                if from != to {
                    intermediate = Some(from);
                }
                Type::Optional(Box::new(to.ty()))
            } else {
                ty
            };
            // Calls and operators produce their declared width before a contextual conversion.
            // Literals adopt their destination width directly, and a nil optional stays nil.
            if let Some(width @ (Numeric::Signed(8 | 16 | 32) | Numeric::Float(32))) = intermediate
            {
                self.intermediate_widths.insert(id, width);
            }
            self.types.insert(id, ty.clone());
            self.implicit_shapes.remove(&id);
            // An inferred join converts each chosen value, just like an annotated binding.
            let mut conversions = Vec::new();
            match &e.kind {
                ExprKind::If(_, yes, no) => {
                    for block in [yes, no] {
                        if let Some(Stmt::Expr(value)) = block.last() {
                            conversions.push((value, ty.clone()));
                        }
                    }
                }
                ExprKind::Match(_, arms) => {
                    conversions.extend(arms.iter().map(|arm| (&arm.value, ty.clone())))
                }
                ExprKind::Array(items) => {
                    if let Some(item_type) = self.element(&ty) {
                        conversions.extend(items.iter().map(|item| {
                            (
                                item,
                                if matches!(item.kind, ExprKind::Spread(_)) {
                                    ty.clone()
                                } else {
                                    item_type.clone()
                                },
                            )
                        }));
                    }
                }
                ExprKind::Binary(op, left, right) if op == "??" => {
                    conversions.push((left.as_ref(), Type::Optional(Box::new(ty.clone()))));
                    conversions.push((right.as_ref(), ty.clone()));
                }
                _ => {}
            }
            if let Some(target) = hint {
                conversions.push((e, target.clone()));
            }
            for (value, target) in conversions {
                let id = value as *const _ as usize;
                let Some(actual) = self.types.get(&id) else {
                    continue;
                };
                let (source, dest) = if matches!(value.kind, ExprKind::Spread(_)) {
                    let (Some(from), Some(to)) = (self.element(actual), self.element(&target))
                    else {
                        continue;
                    };
                    (from, to)
                } else {
                    (actual, &target)
                };
                let mut inner = dest;
                while let Type::Optional(t) = inner {
                    inner = t;
                }
                if dest != source
                    && !source.is("nil")
                    && !source.is("$never")
                    && (matches!(inner, Type::Record(_) | Type::Tuple(_))
                        || matches!(inner,Type::Named(n,_) if n=="Result"))
                    && self.accepts(dest, source, scope, true)
                {
                    self.implicit_shapes.insert(id, target);
                }
            }
            previous = Some(ty);
        }
        Ok(previous.unwrap())
    }

    fn expr_kind(&mut self, e: &Expr, scope: &mut Scope, hint: Option<&Type>) -> Checked<Type> {
        use ExprKind::*;
        let value_hint = match hint {
            Some(Type::Optional(inner)) => Some(inner.as_ref()),
            _ => hint,
        };
        match &e.kind {
            Int(_) => Ok(Type::named("int")),
            Float(_) => Ok(Type::named("float")),
            Bool(_) => Ok(Type::named("bool")),
            String(_) => Ok(Type::named("string")),
            Nil => Ok(Type::named("nil")),
            Interpolate(es) => {
                for item in es {
                    if self.expression(item, scope, None)?.is("void") {
                        return Err("void cannot be interpolated".into());
                    }
                }
                Ok(Type::named("string"))
            }
            Lambda(params, result, body) => {
                self.lambda(e, params, result.as_ref(), body, scope, value_hint)
            }
            Name(n) => {
                if n == "this" && scope.initialized_fields.is_some() {
                    return Err("cannot use this before initialization finishes".into());
                }
                if scope.locals.get(n).is_some_and(|(_, mutable)| !mutable) {
                    self.immutable_reads.insert(e as *const _ as usize);
                }
                scope.capture(n);
                if scope.locals.get(n).is_some_and(|(_, mutable)| *mutable)
                    && let Some((depth, id)) = scope.origins.get(n)
                    && *depth < scope.capture_stack.len()
                {
                    self.boxed.to_mut().insert(*id);
                }
                if let Some((_, id)) = scope.origins.get(n)
                    && scope.non_nil.contains(id)
                    && (!self.boxed.contains(id) || scope.inferred_in_loop.contains(id))
                    && let Some((Type::Optional(inner), _)) = scope.locals.get(n)
                {
                    return Ok(self.inference.borrow().resolve(inner, false));
                }
                if let Some(ty) = scope
                    .locals
                    .get(n)
                    .map(|(ty, _)| ty)
                    .or_else(|| self.globals.get(n))
                {
                    Ok(self.inference.borrow().resolve(ty, false))
                } else if let Some(f) = self.functions.get(n.as_str()) {
                    if f.params.is_empty()
                        && self
                            .enums
                            .values()
                            .flatten()
                            .any(|(variant, _)| variant == n)
                        && !matches!(value_hint,Some(Type::Named(name,_)) if name=="$func")
                    {
                        let mut vars = Vars::new();
                        if let Some(hint) = value_hint {
                            self.infer(&f.result, hint, &f.generics, &mut vars, scope, false);
                        }
                        self.constraints(&f.generics, &vars, scope)?;
                        self.reified.insert(
                            e as *const _ as usize,
                            f.generics.iter().map(|g| vars[&g.name].clone()).collect(),
                        );
                        self.calls.insert(
                            e as *const _ as usize,
                            self::Call {
                                target: Target::Function(n.clone()),
                                order: vec![],
                            },
                        );
                        return Ok(f.result.substitute(&vars));
                    }
                    let mut signature = f.params.iter().map(|p| p.ty.clone()).collect::<Vec<_>>();
                    signature.push(f.result.clone());
                    let function_type = if f.params.last().is_some_and(|p| p.variadic)
                        && !matches!(value_hint,Some(Type::Named(n,_)) if n=="$func")
                    {
                        "$varfunc"
                    } else {
                        "$func"
                    };
                    let mut ty = Type::Named(function_type.into(), signature);
                    if !f.generics.is_empty() {
                        let expected =
                            value_hint.ok_or("generic function value requires a function type")?;
                        let mut vars = Vars::new();
                        self.infer(&ty, expected, &f.generics, &mut vars, scope, false);
                        self.constraints(&f.generics, &vars, scope)?;
                        self.reified.insert(
                            e as *const _ as usize,
                            f.generics.iter().map(|g| vars[&g.name].clone()).collect(),
                        );
                        ty = ty.substitute(&vars);
                    }
                    Ok(ty)
                } else {
                    Err(format!("undefined variable '{n}'"))
                }
            }
            Spread(inner) => {
                let t = self.expression(inner, scope, value_hint)?;
                self.element(&t).ok_or("spread requires an array")?;
                Ok(t)
            }
            Array(es) => {
                let expected = value_hint.and_then(|t| self.element(t)).cloned();
                let mut elem = expected.clone();
                for item in es {
                    let t = if matches!(item.kind, ExprKind::Spread(_)) {
                        let hint = expected.as_ref().map(|t| Type::Array(Box::new(t.clone())));
                        let t = self.expression(item, scope, hint.as_ref())?;
                        self.element(&t).unwrap().clone()
                    } else {
                        self.expression(item, scope, expected.as_ref().or(Some(&INFERRED_VALUE)))?
                    };
                    elem = Some(if let Some(expected) = &expected {
                        self.expect(expected, &t, scope)?;
                        expected.clone()
                    } else if let Some(prev) = elem {
                        self.common(&prev, &t, scope)?
                    } else {
                        t
                    });
                }
                let elem = elem.ok_or("empty array requires an element type")?;
                if elem.is("void") || elem.is("nil") {
                    return Err("array requires a concrete element type".into());
                }
                Ok(Type::Array(Box::new(elem)))
            }
            Unpack(value, count) => {
                let ty = self.expression(value, scope, None)?;
                if matches!(&ty,Type::Tuple(fields) if fields.len()==*count) {
                    Ok(ty)
                } else {
                    Err(format!("destructuring expects a tuple of {count} elements"))
                }
            }
            Record(named, fields) => {
                let expected = named.as_ref().or(value_hint);
                let mut shape = BTreeMap::new();
                for (name, value) in fields {
                    let hint = expected.and_then(|ty| self.structural_field(ty, name));
                    if named.is_some() && hint.is_none() {
                        return Err(format!("unknown initializer field '{name}'"));
                    }
                    let actual =
                        self.expression(value, scope, hint.as_ref().or(Some(&INFERRED_VALUE)))?;
                    if actual.is("void") {
                        return Err("record field cannot be void".into());
                    }
                    if let Some(t) = &hint {
                        self.expect(t, &actual, scope)?;
                    }
                    if shape.insert(name.clone(), hint.unwrap_or(actual)).is_some() {
                        return Err(format!("duplicate record field '{name}'"));
                    }
                }
                if let Some(Type::Named(n, ts)) = named {
                    let class = self
                        .declarations
                        .get(n.as_str())
                        .ok_or_else(|| format!("unknown type '{n}'"))?;
                    if class.is_abstract || class.interface {
                        return Err(format!("cannot instantiate '{n}'"));
                    }
                    let params = class.params.clone();
                    // Record expressions live in the AST. Use their checked types directly for ordering.
                    let mut order = vec![];
                    for p in params {
                        order.push(
                            fields
                                .iter()
                                .position(|(n, _)| *n == p.name)
                                .ok_or_else(|| format!("missing initializer field '{}'", p.name))?,
                        );
                    }
                    if order.len() != fields.len() {
                        return Err("named initialization supports constructor fields".into());
                    }
                    self.calls.insert(
                        e as *const _ as usize,
                        self::Call {
                            target: Target::Constructor(n.clone()),
                            order,
                        },
                    );
                    self.validate(&Type::Named(n.clone(), ts.clone()), scope)?;
                    Ok(Type::Named(n.clone(), ts.clone()))
                } else {
                    let ty = Type::Record(shape);
                    if let Some(t) = named {
                        self.expect(t, &ty, scope)?;
                        Ok(t.clone())
                    } else {
                        Ok(ty)
                    }
                }
            }
            Tuple(items) => {
                let mut seen = HashSet::new();
                Ok(Type::Tuple(
                    items
                        .iter()
                        .enumerate()
                        .map(|(i, (n, x))| {
                            if n.as_ref().is_some_and(|n| !seen.insert(n)) {
                                return Err("duplicate tuple field".into());
                            }
                            let expected = match value_hint {
                                Some(Type::Tuple(ts)) => ts.get(i).map(|(_, t)| t),
                                _ => None,
                            };
                            let ty =
                                self.expression(x, scope, expected.or(Some(&INFERRED_VALUE)))?;
                            if ty.is("void") {
                                return Err("tuple field cannot be void".into());
                            }
                            Ok((n.clone(), ty))
                        })
                        .collect::<Checked<_>>()?,
                ))
            }
            Member(recv, MemberAccess::Static(n)) => {
                if let Name(owner) = &recv.kind
                    && !scope.locals.contains_key(owner)
                    && let Some(c) = self.declarations.get(owner.as_str())
                {
                    return self.method_value(e, &self.class_type(c), n, scope, true, value_hint);
                }
                Err(format!("static access '::{n}' requires a type receiver"))
            }
            Member(recv, MemberAccess::Instance(n)) => {
                if let Name(owner) = &recv.kind
                    && !scope.locals.contains_key(owner)
                    && let Some(c) = self.declarations.get(owner.as_str())
                {
                    return self.method_value(e, &self.class_type(c), n, scope, true, value_hint);
                }
                let t = if let Some(initialized) = &scope.initialized_fields
                    && matches!(&recv.kind,Name(id) if id=="this")
                {
                    if !initialized.contains(n) {
                        return Err(format!("field '{n}' read before initialization"));
                    }
                    let t = scope.owner.clone().unwrap();
                    for captures in &scope.capture_stack {
                        captures
                            .borrow_mut()
                            .insert("this".into(), (t.clone(), false));
                    }
                    self.types
                        .insert(recv.as_ref() as *const _ as usize, t.clone());
                    t
                } else {
                    self.expression(recv, scope, None)?
                };
                if self.receiver(&t, scope, n, false).is_none()
                    && self.receiver(&t, scope, n, true).is_some()
                {
                    return self.method_value(e, &t, n, scope, false, value_hint);
                }
                Ok(self.field_type(e, &t, n, scope)?.0)
            }
            Index(recv, key) => {
                let t = self.expression(recv, scope, None)?;
                let int = Type::named("int");
                let (key_type, result) = if let Some(item) = self.element(&t) {
                    (&int, item.clone())
                } else if let Type::Named(n, ts) = &t
                    && n == "Map"
                    && !self.declarations.contains_key("Map")
                {
                    (&ts[0], Type::Optional(Box::new(ts[1].clone())))
                } else {
                    return Err(format!("{} is not indexable", t.label()));
                };
                let k = self.expression(key, scope, Some(key_type))?;
                self.expect(key_type, &k, scope)?;
                Ok(result)
            }
            TypeOp(value, target, test) => {
                self.validate_value(target, scope)?;
                let src = self.expression(value, scope, None)?;
                if src.is("void") {
                    return Err("a void expression has no runtime type".into());
                }
                let mut source = &src;
                while let Type::Optional(t) = source {
                    source = t;
                }
                let mut dest = target;
                while let Type::Optional(t) = dest {
                    dest = t;
                }
                let parameter = |t: &Type| matches!(t,Type::Named(n,ts) if ts.is_empty() && scope.bounds.contains_key(n));
                let dynamic = parameter(source) || parameter(dest);
                if dynamic {
                    self.parameter_tests.insert(e as *const _ as usize);
                }
                // A narrower static view can omit a public field with an incompatible type.
                let known =
                    !matches!(dest, Type::Record(_)) && self.accepts(dest, source, scope, true);
                if known {
                    self.known_tests.insert(e as *const _ as usize);
                } else {
                    self.known_tests.remove(&(e as *const _ as usize));
                }
                let structural = matches!(dest, Type::Record(_))
                    && (matches!(source, Type::Record(_))
                        || matches!(source,Type::Named(n,_) if self.classes.contains_key(n)));
                let applicable = dynamic
                    || structural
                    || known
                    || self.accepts(source, dest, scope, true)
                    || source.numeric().zip(dest.numeric()).is_some()
                    || (src.is("nil") && matches!(target, Type::Optional(_)))
                    || matches!((source,dest), (Type::Named(a,_),Type::Named(b,_)) if
                        self.declarations.get(a.as_str()).is_some_and(|c|c.interface) && self.declarations.contains_key(b.as_str()));
                if !test && !applicable {
                    return Err(format!("cannot cast {} to {}", src.label(), target.label()));
                }
                if matches!(dest, Type::Record(_)) && !known {
                    self.record_targets.insert(dest.clone());
                }
                Ok(if *test {
                    Type::named("bool")
                } else {
                    target.clone()
                })
            }
            Unary(op, arg) => {
                let t = self.expression(arg, scope, None)?;
                if matches!(&t,Type::Named(n,_) if n.starts_with("$lambda")) {
                    if op == "!" {
                        self.expect(&Type::named("bool"), &t, scope)?;
                        return Ok(Type::named("bool"));
                    }
                    let constraint = if op == "~" { "&" } else { "-" };
                    self.inference.borrow_mut().operations.push((
                        constraint.into(),
                        t.clone(),
                        t.clone(),
                    ));
                    return Ok(t);
                }
                match op.as_str() {
                    "!" if t.is("bool") => Ok(t),
                    "+" | "-" if t.numeric().is_some() => Ok(t),
                    "~" if matches!(t.numeric(), Some(Numeric::Signed(_))) => Ok(t),
                    _ => Err(format!("invalid unary operator '{op}' for {}", t.label())),
                }
            }
            Binary(op, a, b)
                if matches!(op.as_str(), "==" | "!=")
                    && let (Name(name), Nil) | (Nil, Name(name)) = (&a.kind, &b.kind)
                    && let Some((Type::Optional(_), _)) = scope.locals.get(name)
                    && let Some((_, id)) = scope.origins.get(name).copied() =>
            {
                let left = self.expression(a, scope, None)?;
                let right = self.expression(b, scope, None)?;
                if let Err(err) = self.operator(op, &left, &right, scope)
                    && scope.branch_non_nil.contains(&id)
                {
                    if let Some(check) = &scope.loop_check {
                        check.borrow_mut().provisional += 1;
                    } else {
                        return Err(err);
                    }
                }
                if !self.boxed.contains(&id) {
                    scope.nil_guard = Some((e as *const _ as usize, id, op == "!="));
                }
                Ok(Type::named("bool"))
            }
            Binary(op, a, b) => {
                let left = self.expression(a, scope, None)?;
                self.binary(op, a, b, scope, hint, left)
            }
            PipeCall(callee, types, args, receiver) => {
                let input = &args[0].1;
                let input_id = input as *const _ as usize;
                let value_hint = value_hint.filter(|t| !t.is("$discard") && !t.is("$inferred"));
                let ready = matches!(input.kind, Int(_) | Float(_) | String(_) | Bool(_) | Nil)
                    || matches!(&input.kind, Unary(op, inner) if matches!(op.as_str(), "-" | "+") && matches!(inner.kind, Int(_) | Float(_)))
                    || matches!(&input.kind, Name(n) if n != "this" && scope.locals.get(n).is_some_and(|(t, _)| !matches!(t, Type::Optional(_))));
                // Only an outer optional binding or unfinished constructor can carry a
                // flow-sensitive fact from the input into its receiver.
                let ordered_flow = !ready
                    && (scope.initialized_fields.is_some()
                        || scope
                            .locals
                            .values()
                            .any(|(t, _)| matches!(t, Type::Optional(_))));
                let actual = if !ordered_flow || self.projected_input.is_some() {
                    None
                } else {
                    let input_hint = if scope.project_receiver {
                        None
                    } else {
                        // Looking up the parameter must not commit captures, loop edges or
                        // diagnostics from a receiver that has not run yet.
                        let mut projection = Checker {
                            functions: Cow::Borrowed(&self.functions),
                            declarations: Cow::Borrowed(&self.declarations),
                            classes: Cow::Borrowed(&self.classes),
                            globals: Cow::Borrowed(&self.globals),
                            enums: Cow::Borrowed(&self.enums),
                            boxed: Cow::Borrowed(&self.boxed),
                            inference: self.inference.clone(),
                            ..Checker::default()
                        };
                        let mut probe = scope.clone();
                        probe.loop_edges = scope.loop_edges.as_ref().map(|_| Rc::default());
                        probe.loop_check = scope.loop_check.as_ref().map(|_| Rc::default());
                        probe.capture_stack = (0..probe.capture_stack.len())
                            .map(|_| Rc::default())
                            .collect();
                        let mut receiver_probe = probe.clone();
                        receiver_probe.project_receiver = true;
                        let dynamic_receiver = match (&callee.kind, receiver) {
                            (_, Some(binding)) => {
                                !matches!(binding.value.as_ref().map(|e| &e.kind), Some(Name(_)))
                            }
                            (Member(owner, _), None) => !matches!(owner.kind, Name(_)),
                            (Name(_), None) => false,
                            _ => true,
                        };
                        if dynamic_receiver {
                            // The input's writes or guards can even change a generic receiver's
                            // inferred type, such as Cage(x) when the input assigns x = nil.
                            let _ = projection.expression(input, &mut receiver_probe, None);
                        }
                        projection.projected_input = Some((input_id, None, probe.clone()));
                        if let Some(receiver) = receiver {
                            if let Ok(ty) = projection.binding(receiver, &mut receiver_probe, false)
                            {
                                let inner = match ty {
                                    Type::Optional(t) => *t,
                                    t => t,
                                };
                                let id = receiver.as_ref() as *const _ as usize;
                                probe
                                    .origins
                                    .insert(receiver.name.clone(), (probe.capture_stack.len(), id));
                                probe.locals.insert(receiver.name.clone(), (inner, false));
                            }
                        } else {
                            let target = match &callee.kind {
                                Member(base, _) => Some(base.as_ref()),
                                Name(_) => None,
                                _ => Some(callee.as_ref()),
                            };
                            if let Some(target) = target
                                && let Ok(ty) =
                                    projection.expression(target, &mut receiver_probe, None)
                            {
                                probe.prepared_input = Some((target as *const _ as usize, ty));
                            }
                        }
                        probe.non_nil = receiver_probe.non_nil;
                        probe.branch_non_nil = receiver_probe.branch_non_nil;
                        let _ =
                            projection.invocation(e, callee, types, args, &mut probe, value_hint);
                        let inference = projection.inference.into_inner();
                        self.inference.borrow_mut().next = inference.next;
                        projection
                            .projected_input
                            .unwrap()
                            .1
                            .map(|t| inference.resolve(&t, false))
                    };
                    Some(self.expression(input, scope, input_hint.as_ref())?)
                };
                if let Some(receiver) = receiver {
                    let mut present = scope.clone();
                    let ty = self.binding(receiver, &mut present, false)?;
                    let Type::Optional(_) = ty else {
                        return Err("optional access requires an optional receiver".into());
                    };
                    scope.non_nil.clone_from(&present.non_nil);
                    scope.branch_non_nil.clone_from(&present.branch_non_nil);
                    let id = receiver.as_ref() as *const _ as usize;
                    present.non_nil.insert(id);
                    present.branch_non_nil.insert(id);
                    if let Some(ty) = actual {
                        present.prepared_input = Some((input_id, ty));
                    }
                    let result =
                        self.invocation(e, callee, types, args, &mut present, value_hint)?;
                    scope.non_nil.retain(|id| present.non_nil.contains(id));
                    scope
                        .branch_non_nil
                        .retain(|id| present.branch_non_nil.contains(id));
                    if hint.is_some_and(|ty| ty.is("$discard")) {
                        return Ok(Type::named("void"));
                    }
                    self.common(&result, &Type::named("nil"), scope)
                } else {
                    let outer = std::mem::replace(
                        &mut scope.prepared_input,
                        actual.map(|ty| (input_id, ty)),
                    );
                    let result = self.invocation(e, callee, types, args, scope, value_hint);
                    scope.prepared_input = outer;
                    result
                }
            }
            Call(callee, types, args) => self.invocation(e, callee, types, args, scope, value_hint),
            If(cond, yes, no) => {
                let t = self.expression(cond, scope, Some(&Type::named("bool")))?;
                self.expect(&Type::named("bool"), &t, scope)?;
                let mut yes_scope = scope.clone();
                let mut no_scope = scope.clone();
                if let Some((node, id, positive)) = scope.nil_guard
                    && node == cond.as_ref() as *const _ as usize
                {
                    if positive {
                        yes_scope.non_nil.insert(id);
                        yes_scope.branch_non_nil.insert(id);
                    } else {
                        no_scope.non_nil.insert(id);
                        no_scope.branch_non_nil.insert(id);
                    }
                }
                let a = self.block(yes, &mut yes_scope, hint)?;
                let b = if no.is_empty() {
                    Type::named("void")
                } else {
                    self.block(no, &mut no_scope, hint)?
                };
                scope.branch_non_nil.retain(|id| {
                    yes_scope.branch_non_nil.contains(id) && no_scope.branch_non_nil.contains(id)
                });
                scope.non_nil = if a.is("$never") {
                    no_scope.non_nil
                } else if b.is("$never") {
                    yes_scope.non_nil
                } else {
                    yes_scope.non_nil.retain(|id| no_scope.non_nil.contains(id));
                    yes_scope.non_nil
                };
                if a.is("$never") && b.is("$never") {
                    return Ok(Type::named("$never"));
                }
                if no.is_empty() {
                    return Ok(Type::named("void"));
                }
                if hint.is_some_and(|t| t.is("$discard")) {
                    return Ok(Type::named("void"));
                }
                if let Some(ty) = hint
                    && self.accepts(ty, &a, scope, true)
                    && self.accepts(ty, &b, scope, true)
                {
                    return Ok(ty.clone());
                }
                self.common(&a, &b, scope)
            }
            Block(b) => self.block(b, scope, hint),
            Match(value, arms) => self.match_expr(value, arms, scope, hint),
            Launch(call, receiver) => {
                let expected = match hint {
                    Some(Type::Named(n, ts)) if n == "Task" => ts.first(),
                    _ => None,
                };
                let result = if let Some(receiver) = receiver {
                    let mut present = scope.clone();
                    let ty = self.binding(receiver, &mut present, false)?;
                    if !matches!(ty, Type::Optional(_)) {
                        return Err("optional access requires an optional receiver".into());
                    }
                    scope
                        .initialized_fields
                        .clone_from(&present.initialized_fields);
                    scope.non_nil.clone_from(&present.non_nil);
                    scope.branch_non_nil.clone_from(&present.branch_non_nil);
                    let id = receiver.as_ref() as *const _ as usize;
                    present.non_nil.insert(id);
                    present.branch_non_nil.insert(id);
                    let value_hint = match expected {
                        Some(Type::Optional(inner)) => Some(inner.as_ref()),
                        _ => expected,
                    };
                    let result = self.expression(call, &mut present, value_hint)?;
                    scope.non_nil.retain(|id| present.non_nil.contains(id));
                    scope
                        .branch_non_nil
                        .retain(|id| present.branch_non_nil.contains(id));
                    if result.is("void") {
                        result
                    } else {
                        self.common(&result, &Type::named("nil"), scope)?
                    }
                } else {
                    self.expression(call, scope, expected)?
                };
                Ok(Type::Named("Task".into(), vec![result]))
            }
            Try(value) => {
                let ret = scope
                    .result
                    .as_ref()
                    .ok_or("result propagation outside a function")?
                    .clone();
                let Type::Named(name, r) = ret else {
                    return Err("? requires enclosing Result return type".into());
                };
                if name != "Result" {
                    return Err("? requires enclosing Result return type".into());
                }
                let mut operand = self.expression(value, scope, None)?;
                if let Type::Optional(item) = &operand
                    && let Some(call) = self
                        .calls
                        .get_mut(&(value.as_ref() as *const Expr as usize))
                    && matches!(&call.target, Target::Builtin(n) if n=="Map.get")
                {
                    call.target = Target::Builtin("Map.require".into());
                    operand =
                        Type::Named("Result".into(), vec![*item.clone(), Type::named("string")]);
                    self.types
                        .insert(value.as_ref() as *const Expr as usize, operand.clone());
                }
                let Type::Named(n, ts) = operand else {
                    return Err("? requires a Result operand".into());
                };
                if n != "Result" {
                    return Err("? requires a Result operand".into());
                }
                self.expect(&r[1], &ts[1], scope)?;
                Ok(ts[0].clone())
            }
        }
    }

    fn binary(
        &mut self,
        op: &str,
        a: &Expr,
        b: &Expr,
        scope: &mut Scope,
        hint: Option<&Type>,
        left: Type,
    ) -> Checked<Type> {
        let assignment =
            op == "=" || (op.ends_with('=') && !matches!(op, "==" | "!=" | "<=" | ">=" | "..="));
        if assignment {
            let target = match &a.kind {
                ExprKind::Name(n) if scope.locals.get(n).is_some_and(|(_, m)| *m) => {
                    if op == "=" {
                        scope.locals[n].0.clone()
                    } else {
                        left
                    }
                }
                ExprKind::Member(recv, MemberAccess::Instance(n)) => {
                    let base = self.types[&(recv.as_ref() as *const _ as usize)].clone();
                    let (ty, mutable) = self.field_type(a, &base, n, scope)?;
                    let initializing = scope.constructing
                        && matches!(&recv.kind,ExprKind::Name(id) if id=="this")
                        && matches!(&scope.owner, Some(Type::Named(owner,_)) if self.classes[owner].fields.iter().any(|f|f.name==*n && &f.owner==owner));
                    if !mutable && !initializing {
                        return Err(format!("immutable field '{n}'"));
                    }
                    ty
                }
                ExprKind::Index(recv, _) => {
                    match &self.types[&(recv.as_ref() as *const _ as usize)] {
                        Type::Named(n, _) if n == "Map" && op != "=" => return Err(
                            "compound map assignment requires an existing value; use get and ??"
                                .into(),
                        ),
                        Type::Named(n, ts) if n == "Map" => ts[1].clone(),
                        _ => left,
                    }
                }
                _ => return Err("assignment requires a mutable variable, field, or index".into()),
            };
            let rhs = self.expression(b, scope, Some(&target))?;
            if op == "=" {
                self.expect(&target, &rhs, scope)?;
            } else {
                let result = self.operator(&op[..op.len() - 1], &target, &rhs, scope)?;
                self.expect(&target, &result, scope)?;
            }
            if op == "="
                && (rhs.is("nil") || matches!(rhs, Type::Optional(_)))
                && let ExprKind::Name(name) = &a.kind
                && let Some((_, id)) = scope.origins.get(name)
            {
                scope.non_nil.remove(id);
                scope.branch_non_nil.remove(id);
            }
            return Ok(target);
        }
        let skipped = matches!(op, "??" | "&&" | "||").then(|| scope.non_nil.clone());
        let result = if op == "??" {
            let inner = match &left {
                Type::Optional(t) => Some(t.as_ref()),
                _ if left.is("nil") => hint,
                _ if let ExprKind::Name(name) = &a.kind
                    && let Some((_, id)) = scope.origins.get(name)
                    && (scope.loop_check.is_some() || !scope.branch_non_nil.contains(id))
                    && let Some((Type::Optional(inner), _)) = scope.locals.get(name) =>
                {
                    if scope.branch_non_nil.contains(id) {
                        scope.loop_check.as_ref().unwrap().borrow_mut().provisional += 1;
                    }
                    Some(inner.as_ref())
                }
                _ => return Err("left operand of ?? must be optional".into()),
            };
            let inner = inner.cloned();
            let rhs = self.expression(b, scope, inner.as_ref())?;
            if let Some(t) = inner {
                self.common(&t, &rhs, scope)
            } else {
                Ok(rhs)
            }
        } else {
            let literal_hint = match (&b.kind, left.numeric()) {
                (ExprKind::Int(_), Some(Numeric::Signed(_)))
                | (ExprKind::Float(_), Some(Numeric::Float(_))) => Some(&left),
                _ => None,
            };
            let right = self.expression(b, scope, literal_hint)?;
            self.operator(op, &left, &right, scope)
        };
        if let Some(facts) = skipped {
            scope.non_nil.retain(|id| facts.contains(id));
        }
        result
    }

    fn operator(&self, op: &str, a: &Type, b: &Type, scope: &Scope) -> Checked<Type> {
        let unknown = |t: &Type| matches!(t,Type::Named(n,_) if n.starts_with("$lambda"));
        if unknown(a) || unknown(b) {
            let mut inf = self.inference.borrow_mut();
            inf.constrain(a, b)?;
            if matches!(op, "&&" | "||") {
                inf.constrain(a, &Type::named("bool"))?;
            }
            inf.operations.push((op.into(), a.clone(), b.clone()));
            return Ok(match op {
                "==" | "!=" | "<" | ">" | "<=" | ">=" | "&&" | "||" => Type::named("bool"),
                ".." | "..=" => Type::Named("Range".into(), vec![inf.resolve(a, false)]),
                _ => inf.resolve(a, false),
            });
        }
        let numeric = a.numeric().zip(b.numeric());
        let signed = matches!(numeric, Some((Numeric::Signed(_), Numeric::Signed(_))));
        match op {
            "==" | "!="
                if !a.is("void")
                    && (numeric.is_some()
                        || self.accepts(a, b, scope, true)
                        || self.accepts(b, a, scope, true)) =>
            {
                Ok(Type::named("bool"))
            }
            "&&" | "||" if a.is("bool") && b == a => Ok(a.clone()),
            "<" | ">" | "<=" | ">=" if numeric.is_some() || a.is("string") && a == b => {
                Ok(Type::named("bool"))
            }
            "+" if a.is("string") && a == b => Ok(a.clone()),
            "+" | "-" | "*" | "/" | "**" if numeric.is_some() => self.common(a, b, scope),
            "%" | "&" | "|" | "^" if signed => self.common(a, b, scope),
            "<<" | ">>" | ">>>" if signed => Ok(a.clone()),
            ".." | "..=" if signed => {
                Ok(Type::Named("Range".into(), vec![self.common(a, b, scope)?]))
            }
            _ => Err(format!(
                "operator '{op}' does not accept {} and {}",
                a.label(),
                b.label()
            )),
        }
    }

    fn invocation(
        &mut self,
        e: &Expr,
        callee: &Expr,
        types: &[Type],
        args: &[(Option<String>, Expr)],
        scope: &mut Scope,
        hint: Option<&Type>,
    ) -> Checked<Type> {
        let id = e as *const _ as usize;
        self.spread_shapes.remove(&id);
        self.spread_widths.remove(&id);
        let site = Arguments {
            call: id,
            types,
            values: args,
            expected: hint,
        };
        let (target, order, result) = match &callee.kind {
            ExprKind::Name(n) if scope.locals.contains_key(n) || self.globals.contains_key(n) => {
                return self.closure_call(e, callee, site, scope);
            }
            ExprKind::Name(n) if self.functions.contains_key(n.as_str()) => {
                let f = self.functions[n.as_str()];
                return self.function_invocation(
                    e,
                    f,
                    Target::Function(n.clone()),
                    Vars::new(),
                    site,
                    scope,
                );
            }
            ExprKind::Name(n) if self.declarations.contains_key(n.as_str()) => {
                let c = self.declarations[n.as_str()];
                if c.interface || c.is_abstract {
                    return Err(format!("cannot instantiate abstract type '{n}'"));
                }
                self.choose_constructor(c, site, scope)?
            }
            ExprKind::Member(base, access) => {
                let (name, static_access) = match access {
                    MemberAccess::Instance(name) => (name, false),
                    MemberAccess::Static(name) => (name, true),
                };
                if let ExprKind::Name(n) = &base.kind {
                    if n == "super" && !static_access {
                        if scope.initialized_fields.is_some() {
                            return Err(
                                "cannot call super methods before initialization finishes".into()
                            );
                        }
                        scope.capture("this");
                        let owner = scope
                            .owner
                            .as_ref()
                            .filter(|_| scope.locals.contains_key("this"))
                            .ok_or("super requires an instance method")?;
                        let Type::Named(owner_name, _) = owner else {
                            unreachable!()
                        };
                        let superclass = self.declarations[owner_name.as_str()].bases.iter()
                            .map(|(base,_)|base)
                            .find(|base| matches!(base,Type::Named(n,_) if !self.declarations[n.as_str()].interface))
                            .ok_or("super requires a base class")?.clone();
                        return self.method(e, &superclass, name, site, scope, Some(false));
                    }
                    if !scope.locals.contains_key(n) && self.declarations.contains_key(n.as_str()) {
                        let recv = self.class_type(self.declarations[n.as_str()]);
                        return self.method(e, &recv, name, site, scope, Some(true));
                    }
                    if !scope.locals.contains_key(n)
                        && name == "new"
                        && ["List", "Map", "Set"].contains(&n.as_str())
                    {
                        return self.builtin(e, n, None, site, scope);
                    }
                }
                if static_access {
                    return Err(format!("static access '::{name}' requires a type receiver"));
                }
                let recv = self.expression(base, scope, None)?;
                if self.receiver(&recv, scope, name, true).is_some() {
                    return self.method(e, &recv, name, site, scope, None);
                }
                if self.receiver(&recv, scope, name, false).is_some()
                    || matches!(&recv,Type::Record(fields) if fields.contains_key(name))
                    || matches!(&recv,Type::Tuple(items) if items.iter().enumerate().any(|(i,(n,_))| n.as_deref()==Some(name) || i.to_string()==*name))
                {
                    return self.closure_call(e, callee, site, scope);
                }
                return self.builtin(e, name, Some(&recv), site, scope);
            }
            ExprKind::Name(n) => {
                if let Some(owner) = scope.owner.clone()
                    && scope.locals.contains_key("this")
                    && self.receiver(&owner, scope, n, true).is_some()
                {
                    if scope.initialized_fields.is_some() {
                        return Err(
                            "cannot call methods on this before initialization finishes".into()
                        );
                    }
                    scope.capture("this");
                    return self.method(e, &owner, n, site, scope, None);
                }
                return self.builtin(e, n, None, site, scope);
            }
            _ => return self.closure_call(e, callee, site, scope),
        };
        if let Type::Named(_, args) = &result
            && !args.is_empty()
        {
            self.reified.insert(e as *const _ as usize, args.clone());
        }
        self.calls
            .insert(e as *const _ as usize, Call { target, order });
        Ok(result)
    }

    fn method(
        &mut self,
        e: &Expr,
        recv: &Type,
        n: &str,
        site: Arguments<'_>,
        scope: &mut Scope,
        direct: Option<bool>,
    ) -> Checked<Type> {
        let (class, actual) = self
            .receiver(recv, scope, n, true)
            .ok_or_else(|| format!("{} has no method '{n}'", recv.label()))?;
        let owner = self.classes[&class.name].methods[n].clone();
        self.member_access(&owner, n, scope)?;
        let f = self.declarations[owner.as_str()]
            .methods
            .iter()
            .find(|m| m.name == n)
            .unwrap();
        if f.is_static != direct.unwrap_or(false) {
            return Err(format!("invalid static or instance access to '{n}'"));
        }
        if direct.is_some() && f.body.is_none() {
            return Err(format!("direct call to abstract method '{n}'"));
        }
        let vars = if f.is_static {
            Vars::new()
        } else {
            self.vars_for(&actual, &owner)
        };
        let target = if direct.is_some() {
            Target::DirectMethod(owner, n.into())
        } else {
            Target::Method(n.into())
        };
        self.function_invocation(e, f, target, vars, site, scope)
    }

    fn function_invocation(
        &mut self,
        e: &Expr,
        f: &Function,
        target: Target,
        vars: Vars,
        site: Arguments<'_>,
        scope: &mut Scope,
    ) -> Checked<Type> {
        let args = site.values;
        let curried = matches!(e.kind, ExprKind::PipeCall(..))
            && args.len() == f.params.len() + 1
            && matches!(&f.result,Type::Named(n,s) if n=="$func" && s.len()==2)
            && !f.params.last().is_some_and(|p| p.variadic)
            && args
                .iter()
                .all(|(_, a)| !matches!(a.kind, ExprKind::Spread(_)));
        let (call, result) = if curried {
            let Type::Named(_, inner) = &f.result else {
                unreachable!()
            };
            let hint = inner[0].substitute(&vars);
            let arg = self.expression(
                &args[0].1,
                scope,
                (!f.generics.iter().any(|g| hint.contains(&g.name))).then_some(&hint),
            )?;
            let result = site
                .expected
                .cloned()
                .unwrap_or_else(|| self.inference.borrow_mut().variable());
            let expected = Type::Named("$func".into(), vec![arg, result]);
            let partial = Arguments {
                call: site.call,
                types: site.types,
                values: &args[1..],
                expected: Some(&expected),
            };
            let (order, result, instantiation) =
                self.arguments(&f.params, &f.result, &f.generics, vars, partial, scope)?;
            self.reified.insert(e as *const _ as usize, instantiation);
            let Type::Named(_, signature) = result else {
                unreachable!()
            };
            let input = self.expression(&args[0].1, scope, Some(&signature[0]))?;
            self.expect(&signature[0], &input, scope)?;
            let order = std::iter::once(0)
                .chain(order.into_iter().map(|i| i + 1))
                .collect();
            (
                Call {
                    target: Target::Curried(Box::new(target)),
                    order,
                },
                signature[1].clone(),
            )
        } else {
            let (order, result, instantiation) =
                self.arguments(&f.params, &f.result, &f.generics, vars, site, scope)?;
            self.reified.insert(e as *const _ as usize, instantiation);
            (Call { target, order }, result)
        };
        self.calls.insert(e as *const _ as usize, call);
        Ok(result)
    }

    fn infer(
        &self,
        pattern: &Type,
        actual: &Type,
        gs: &[Generic],
        vars: &mut Vars,
        scope: &Scope,
        widen: bool,
    ) {
        match (pattern, actual) {
            (Type::Named(n, ts), _)
                if ts.is_empty()
                    && gs.iter().any(|g| &g.name == n)
                    && !actual.is("nil")
                    && !actual.is("$never") =>
            {
                if let Some(previous) = vars.get(n) {
                    if widen && let Ok(common) = self.common(previous, actual, scope) {
                        vars.insert(n.clone(), common);
                    }
                } else {
                    vars.insert(n.clone(), actual.clone());
                }
            }
            (Type::Named(n, ts), Type::Named(_, _)) => {
                if let Some(Type::Named(_, us)) = self
                    .ancestors(actual)
                    .into_iter()
                    .find(|ty| matches!(ty, Type::Named(m,_) if m==n))
                {
                    ts.iter()
                        .zip(&us)
                        .for_each(|(a, b)| self.infer(a, b, gs, vars, scope, widen));
                }
            }
            (Type::Array(t), Type::Array(u)) | (Type::Optional(t), Type::Optional(u)) => {
                self.infer(t, u, gs, vars, scope, widen)
            }
            (Type::Optional(t), _) => self.infer(t, actual, gs, vars, scope, widen),
            (Type::Record(fields), _) => {
                for (name, ty) in fields {
                    if let Some(other) = self.structural_field(actual, name) {
                        self.infer(ty, &other, gs, vars, scope, widen);
                    }
                }
            }
            (Type::Tuple(ts), Type::Tuple(us)) => ts
                .iter()
                .zip(us)
                .for_each(|((_, t), (_, u))| self.infer(t, u, gs, vars, scope, widen)),
            _ => {}
        }
    }

    fn arguments(
        &mut self,
        params: &[Param],
        result: &Type,
        gs: &[Generic],
        vars: Vars,
        site: Arguments<'_>,
        scope: &mut Scope,
    ) -> Checked<(Vec<usize>, Type, Vec<Type>)> {
        let args = site.values;
        if args
            .iter()
            .any(|(_, arg)| matches!(arg.kind, ExprKind::Spread(_)))
        {
            return self.spread_arguments(params, result, gs, vars, site, scope);
        }
        if let Some(last) = params.last().filter(|p| p.variadic) {
            let fixed = params.len() - 1;
            if args.len() < fixed {
                return Err(format!(
                    "expected at least {fixed} arguments, found {}",
                    args.len()
                ));
            }
            let mut expanded = params[..fixed].to_vec();
            let Type::Array(element) = &last.ty else {
                unreachable!()
            };
            for (n, (label, _)) in args[fixed..].iter().enumerate() {
                if label.is_some() {
                    return Err("variadic values must be positional".into());
                }
                expanded.push(Param {
                    name: format!("$arg{n}"),
                    mutable: false,
                    variadic: false,
                    ty: *element.clone(),
                });
            }
            let (mut order, ret, instantiation) =
                self.fixed_arguments(&expanded, result, gs, vars, site, scope)?;
            order.insert(fixed, PACK);
            return Ok((order, ret, instantiation));
        }
        self.fixed_arguments(params, result, gs, vars, site, scope)
    }

    fn fixed_arguments(
        &mut self,
        params: &[Param],
        result: &Type,
        gs: &[Generic],
        mut vars: Vars,
        site: Arguments<'_>,
        scope: &mut Scope,
    ) -> Checked<(Vec<usize>, Type, Vec<Type>)> {
        let Arguments {
            types,
            values: args,
            expected: hint,
            ..
        } = site;
        if params.len() != args.len() {
            return Err(format!(
                "expected {} arguments, found {}",
                params.len(),
                args.len()
            ));
        }
        if !types.is_empty() && gs.len() != types.len() {
            return Err(format!(
                "expected {} type arguments, found {}",
                gs.len(),
                types.len()
            ));
        }
        for (g, t) in gs.iter().zip(types) {
            self.validate_value(t, scope)?;
            vars.insert(g.name.clone(), t.clone());
        }
        // Input types drive inference. A concrete expected result supplies otherwise unconstrained parameters.
        let mut order = vec![usize::MAX; args.len()];
        let mut parameters = Vec::with_capacity(args.len());
        let mut named = false;
        for (i, (name, _)) in args.iter().enumerate() {
            let j = if let Some(n) = name {
                named = true;
                params
                    .iter()
                    .position(|p| &p.name == n)
                    .ok_or_else(|| format!("unknown parameter '{n}'"))?
            } else if named {
                return Err("positional argument follows a named argument".into());
            } else {
                i
            };
            if order[j] != usize::MAX {
                return Err(format!("duplicate argument '{}'", params[j].name));
            }
            order[j] = i;
            parameters.push(&params[j].ty);
        }
        let mut actual = vec![None; args.len()];
        let mut pending = (0..args.len()).collect::<Vec<_>>();
        // Empty literals and calls can need type information from a later argument.
        while !pending.is_empty() {
            let mut deferred = Vec::new();
            let mut first_error = None;
            for &i in &pending {
                let param = parameters[i];
                let mut hints = vars.clone();
                if let Some(ret) = hint {
                    self.infer(result, ret, gs, &mut hints, scope, false);
                }
                let unresolved = gs
                    .iter()
                    .any(|g| !hints.contains_key(&g.name) && param.contains(&g.name));
                let callback =
                    matches!(param,Type::Named(n,_) if matches!(n.as_str(),"$func"|"$varfunc"));
                if unresolved && callback {
                    for g in gs {
                        if !hints.contains_key(&g.name) {
                            hints.insert(g.name.clone(), self.inference.borrow_mut().variable());
                        }
                    }
                }
                let expected = param.substitute(&hints);
                let value = &args[i].1;
                let t = match self.expression(
                    value,
                    scope,
                    Some(if !unresolved || callback {
                        &expected
                    } else {
                        &INFERRED_VALUE
                    }),
                ) {
                    // A literal can exceed the T suggested by an earlier argument.
                    Err(_)
                        if types.is_empty()
                            && gs.iter().any(|g| param.is(&g.name))
                            && (matches!(value.kind, ExprKind::Int(_))
                                || matches!(&value.kind, ExprKind::Unary(op, v) if op == "-" && matches!(v.kind,ExprKind::Int(_)))) =>
                    {
                        self.expression(value, scope, None)?
                    }
                    Ok(t) => t,
                    Err(err) if unresolved => {
                        first_error.get_or_insert(err);
                        deferred.push(i);
                        continue;
                    }
                    Err(err) => return Err(err),
                };
                if t.is("void") {
                    return Err("void cannot be passed as an argument".into());
                }
                if types.is_empty() {
                    self.infer(param, &t, gs, &mut vars, scope, true);
                }
                actual[i] = Some(t);
            }
            if deferred.len() == pending.len() {
                return Err(first_error.unwrap());
            }
            pending = deferred;
        }
        if let Some(ret) = hint {
            self.infer(result, ret, gs, &mut vars, scope, false);
        }
        self.constraints(gs, &vars, scope)?;
        for (p, &i) in params.iter().zip(&order) {
            let formal = p.ty.substitute(&vars);
            let mut actual = actual[i].take().unwrap();
            let mut dest = &formal;
            while let Type::Optional(t) = dest {
                dest = t;
            }
            let src = match &actual {
                Type::Optional(t) if matches!(formal, Type::Optional(_)) => t.as_ref(),
                t => t,
            };
            if let Some((to, from)) = dest.numeric().zip(src.numeric())
                && to != from
                && to.promotes(from)
            {
                // Later arguments may widen an inferred parameter after this expression was checked.
                let id = &args[i].1 as *const _ as usize;
                if matches!(from, Numeric::Signed(8 | 16 | 32) | Numeric::Float(32)) {
                    self.intermediate_widths.entry(id).or_insert(from);
                }
                actual = if matches!(actual, Type::Optional(_)) {
                    formal.clone()
                } else {
                    to.ty()
                };
                self.types.insert(id, actual.clone());
            }
            self.expect(&formal, &actual, scope)?;
            if formal != actual
                && !actual.is("nil")
                && (matches!(dest, Type::Record(_) | Type::Tuple(_))
                    || matches!(dest,Type::Named(n, _) if n=="Result"))
            {
                self.implicit_shapes
                    .insert(&args[i].1 as *const _ as usize, formal);
            }
        }
        Ok((
            order,
            result.substitute(&vars),
            gs.iter().map(|g| vars[&g.name].clone()).collect(),
        ))
    }

    fn builtin(
        &mut self,
        e: &Expr,
        name: &str,
        recv: Option<&Type>,
        site: Arguments<'_>,
        scope: &mut Scope,
    ) -> Checked<Type> {
        let Arguments {
            types,
            values: args,
            expected: hint,
            ..
        } = site;
        if matches!(name, "map" | "filter" | "forEach" | "reduce" | "sum")
            && (recv.is_none() || recv.is_some_and(|r| self.element(r).is_some()))
        {
            return self.collection_call(e, name, recv, site, scope);
        }
        if args.iter().any(|(n, _)| n.is_some()) {
            return Err("builtins take positional arguments".into());
        }
        let int = Type::named("int");
        let string = Type::named("string");
        let boolean = Type::named("bool");
        let float = Type::named("float");
        let void = Type::named("void");
        let mut inputs = vec![];
        let (runtime, ret) = if let Some(receiver) = recv {
            if !types.is_empty() {
                return Err(format!("'{name}' takes no type arguments"));
            }
            if let Some(t) = self.element(receiver) {
                match name {
                    "enumerate" => (
                        "Array.enumerate".into(),
                        Type::Array(Box::new(Type::Tuple(vec![
                            (None, t.clone()),
                            (None, int.clone()),
                        ]))),
                    ),
                    "length" => ("Array.length".into(), int.clone()),
                    "append" => {
                        inputs.push(t.clone());
                        ("Array.append".into(), void)
                    }
                    "get" => {
                        inputs.push(int.clone());
                        ("Array.get".into(), Type::Optional(Box::new(t.clone())))
                    }
                    _ => return Err(format!("{} has no method '{name}'", receiver.label())),
                }
            } else if receiver.is("string") {
                match name {
                    "at" => {
                        inputs.push(int.clone());
                        ("string.at".into(), string.clone())
                    }
                    "length" => (format!("string.{name}"), int.clone()),
                    "trim" | "toUpper" | "toLower" => (format!("string.{name}"), string.clone()),
                    "contains" => {
                        inputs.push(string.clone());
                        (format!("string.{name}"), boolean)
                    }
                    "split" => {
                        inputs.push(string.clone());
                        (
                            format!("string.{name}"),
                            Type::Array(Box::new(string.clone())),
                        )
                    }
                    _ => return Err(format!("string has no method '{name}'")),
                }
            } else if let Type::Named(n, ts) = receiver {
                if self.declarations.contains_key(n.as_str()) {
                    return Err(format!("{} has no method '{name}'", receiver.label()));
                }
                let r = match (n.as_str(), name) {
                    ("Task", "await") => ts[0].clone(),
                    ("Map" | "Set", "length") => int,
                    ("Map" | "Set", "contains") => {
                        inputs.push(ts[0].clone());
                        boolean
                    }
                    ("Set", "add") => {
                        inputs.push(ts[0].clone());
                        void
                    }
                    ("Map", "get") => {
                        inputs.push(ts[0].clone());
                        Type::Optional(Box::new(ts[1].clone()))
                    }
                    ("Map", "require") => {
                        inputs.push(ts[0].clone());
                        Type::Named("Result".into(), vec![ts[1].clone(), Type::named("string")])
                    }
                    ("Map", "set") => {
                        inputs.extend(ts.iter().cloned());
                        void
                    }
                    _ => return Err(format!("{} has no method '{name}'", receiver.label())),
                };
                (format!("{n}.{name}"), r)
            } else {
                return Err(format!("{} has no method '{name}'", receiver.label()));
            }
        } else if matches!(name, "List" | "Map" | "Set") {
            let ts = if types.is_empty() {
                match hint {
                    Some(Type::Named(n, ts)) if n == name => ts.clone(),
                    _ => types.to_vec(),
                }
            } else {
                types.to_vec()
            };
            let t = Type::Named(name.into(), ts);
            self.validate_value(&t, scope)?;
            (format!("{name}.new"), t)
        } else if matches!(name, "Ok" | "Err" | "Error") {
            if args.len() != 1 {
                return Err(format!("{name} expects a payload"));
            }
            if !types.is_empty() {
                return Err(format!("{name} does not take explicit type arguments"));
            }
            let slot = usize::from(name != "Ok");
            let mut ts = match hint {
                Some(Type::Named(n, ts)) if n == "Result" => ts.clone(),
                _ => vec![Type::named("$never"); 2],
            };
            let h = (!ts[slot].is("$never")).then_some(&ts[slot]);
            let t = self.expression(&args[0].1, scope, h)?;
            if t.is("void") {
                return Err("Result payload cannot be void".into());
            }
            if let Some(h) = h {
                self.expect(h, &t, scope)?;
            } else {
                ts[slot] = t;
            }
            self.calls.insert(
                e as *const _ as usize,
                Call {
                    target: Target::Builtin(if slot == 0 {
                        "Ok".into()
                    } else {
                        "Error".into()
                    }),
                    order: vec![0],
                },
            );
            return Ok(Type::Named("Result".into(), ts));
        } else {
            if !types.is_empty() {
                return Err(format!("{name} takes no type arguments"));
            }
            let r = match name {
                "print" => {
                    if args.len() != 1 {
                        return Err("print expects one value".into());
                    }
                    if self.expression(&args[0].1, scope, None)?.is("void") {
                        return Err("cannot print void".into());
                    }
                    self.calls.insert(
                        e as *const _ as usize,
                        Call {
                            target: Target::Builtin("print".into()),
                            order: vec![0],
                        },
                    );
                    return Ok(void);
                }
                "panic" => {
                    inputs.push(string.clone());
                    Type::named("$never")
                }
                "std.bootstrap.input" => string.clone(),
                "std.bootstrap.character" => {
                    inputs.push(string.clone());
                    int.clone()
                }
                "std.bootstrap.resolvePath" => {
                    inputs.extend([string.clone(), string.clone(), int.clone()]);
                    string.clone()
                }
                "std.io.readFile" => {
                    inputs.push(string.clone());
                    Type::Named("Result".into(), vec![string.clone(), string.clone()])
                }
                "std.io.writeFile" => {
                    inputs.extend(vec![string.clone(); 2]);
                    Type::Named("Result".into(), vec![boolean, string.clone()])
                }
                "std.math.sin" | "std.math.cos" | "std.math.sqrt" | "std.math.floor"
                | "std.math.ceil" => {
                    inputs.push(float.clone());
                    float.clone()
                }
                "std.math.pow" => {
                    inputs.extend(vec![float.clone(); 2]);
                    float.clone()
                }
                "std.math.abs" | "std.math.min" | "std.math.max" => {
                    let count = if name == "std.math.abs" { 1 } else { 2 };
                    if args.len() != count {
                        return Err(format!("{name} expects {count} arguments"));
                    }
                    let ty = self.expression(&args[0].1, scope, None)?;
                    if ty.numeric().is_none() {
                        return Err(format!("{name} requires numbers"));
                    }
                    for (_, arg) in args.iter().skip(1) {
                        let t = self.expression(arg, scope, Some(&ty))?;
                        self.expect(&ty, &t, scope)?;
                    }
                    self.calls.insert(
                        e as *const _ as usize,
                        Call {
                            target: Target::Builtin(name.into()),
                            order: (0..count).collect(),
                        },
                    );
                    return Ok(ty);
                }
                "std.strings.join" => {
                    inputs.extend([Type::Array(Box::new(string.clone())), string.clone()]);
                    string.clone()
                }
                "hasDecorator" => {
                    if args.len() != 2 {
                        return Err("hasDecorator requires an object and a decorator name".into());
                    }
                    let obj = self.expression(&args[0].1, scope, None)?;
                    if !matches!(&obj,Type::Named(n,_) if self.declarations.contains_key(n.as_str()))
                    {
                        return Err("hasDecorator requires a class instance".into());
                    }
                    inputs.extend([obj, string.clone()]);
                    boolean
                }
                "toString" => {
                    if args.len() != 1 {
                        return Err("toString expects one value".into());
                    }
                    let ty = self.expression(&args[0].1, scope, None)?;
                    if ty.is("void") {
                        return Err("toString requires a value".into());
                    }
                    inputs.push(ty);
                    string.clone()
                }
                "std.strings.trim" | "std.strings.toUpper" | "std.strings.toLower" => {
                    inputs.push(string.clone());
                    string.clone()
                }
                "std.strings.length" => {
                    inputs.push(string.clone());
                    int
                }
                "std.strings.contains" => {
                    inputs.extend(vec![string.clone(); 2]);
                    boolean
                }
                "std.strings.split" => {
                    inputs.extend(vec![string.clone(); 2]);
                    Type::Array(Box::new(string.clone()))
                }
                _ => return Err(format!("unknown function or class '{name}'")),
            };
            (name.to_owned(), r)
        };
        if inputs.len() != args.len() {
            return Err(format!(
                "{name} expects {} arguments, found {}",
                inputs.len(),
                args.len()
            ));
        }
        for (expected, (_, arg)) in inputs.iter().zip(args) {
            let ty = self.expression(arg, scope, Some(expected))?;
            self.expect(expected, &ty, scope)?;
        }
        self.calls.insert(
            e as *const _ as usize,
            Call {
                target: Target::Builtin(runtime),
                order: (0..args.len()).collect(),
            },
        );
        Ok(ret)
    }

    fn match_expr(
        &mut self,
        value: &Expr,
        arms: &[Arm],
        scope: &mut Scope,
        hint: Option<&Type>,
    ) -> Checked<Type> {
        let ty = self.expression(value, scope, None)?;
        let mut covered_ty = &ty;
        let mut pattern_ty = None;
        let mut provisional_type = None;
        if let ExprKind::Name(name) = &value.kind
            && let Some((_, id)) = scope.origins.get(name)
            && scope.non_nil.contains(id)
            && let Some((declared @ Type::Optional(_), _)) = scope.locals.get(name)
            && ty != *declared
        {
            while let Type::Optional(inner) = covered_ty {
                covered_ty = inner;
            }
            if !scope.branch_non_nil.contains(id) {
                pattern_ty = Some(declared.clone());
            } else if let Some(check) = &scope.loop_check {
                check.borrow_mut().provisional += 1;
                provisional_type = Some(declared.clone());
            }
        }
        let mut result = Type::named("$never");
        let mut fallthrough: Option<HashSet<usize>> = None;
        for arm in arms {
            let mut inner = scope.clone();
            let bindings = arm.pattern.bindings()?;
            self.pattern(&arm.pattern, pattern_ty.as_ref().unwrap_or(&ty), &mut inner)?;
            if let Some(declared) = &provisional_type {
                // A loop back edge may widen a whole-subject binding on the next pass.
                for name in bindings {
                    let mut pending = vec![&arm.pattern];
                    while let Some(pattern) = pending.pop() {
                        match pattern {
                            Pattern::Bind(n) | Pattern::Alias(_, n) if *n == name => {}
                            Pattern::Alias(p, _) => pending.push(p),
                            Pattern::Alternative(choices) => pending.extend(choices),
                            _ => break,
                        }
                        if pending.is_empty() {
                            inner.locals.get_mut(&name).unwrap().0 = declared.clone();
                            inner.non_nil.insert(inner.origins[&name].1);
                        }
                    }
                }
            }
            if let Some(guard) = &arm.guard {
                let t = self.expression(guard, &mut inner, Some(&Type::named("bool")))?;
                self.expect(&Type::named("bool"), &t, &inner)?;
                // A false guard can still have performed writes before the next arm.
                scope.non_nil.retain(|id| inner.non_nil.contains(id));
            }
            let actual = self.expression(&arm.value, &mut inner, hint)?;
            if !actual.is("$never") {
                if let Some(facts) = &mut fallthrough {
                    facts.retain(|id| inner.non_nil.contains(id));
                } else {
                    fallthrough = Some(inner.non_nil);
                }
            }
            if hint.is_some_and(|t| t.is("$discard")) {
                if !actual.is("$never") {
                    result = Type::named("void");
                }
                continue;
            }
            if let Some(t) = hint
                && self.accepts(t, &actual, scope, true)
                && self.accepts(t, &result, scope, true)
            {
                result = t.clone();
                continue;
            }
            result = self.common(&result, &actual, scope)?;
        }
        let covering = arms
            .iter()
            .filter(|a| a.guard.is_none())
            .map(|a| &a.pattern)
            .collect::<Vec<_>>();
        if !self.covered(covered_ty, &covering) {
            return Err(format!("non-exhaustive match on {}", covered_ty.label()));
        }
        if let Some(facts) = fallthrough {
            scope.non_nil = facts;
            Ok(result)
        } else {
            Ok(Type::named("$never"))
        }
    }

    fn pattern(&mut self, pat: &Pattern, ty: &Type, scope: &mut Scope) -> Checked<()> {
        let mut base = ty;
        let mut nullable = ty;
        while let Type::Optional(inner) = base {
            nullable = base;
            base = inner;
        }
        let ty = match pat {
            Pattern::Variant(..) => base,
            Pattern::Array(..)
            | Pattern::Record(..)
            | Pattern::Literal(_)
            | Pattern::Range(..)
            | Pattern::OpenRange(_) => nullable,
            _ => ty,
        };
        self.patterns.insert(pat as *const _ as usize, ty.clone());
        // A floating subject compares against the original integer, including beyond 2^53.
        let integer = Numeric::Signed(64).ty();
        let ty = match pat {
            Pattern::Literal(x) | Pattern::OpenRange(x) | Pattern::Range(x, ..)
                if matches!(base.numeric(), Some(Numeric::Float(_)))
                    && Self::pattern_int(x).is_some() =>
            {
                &integer
            }
            _ => ty,
        };
        match pat {
            Pattern::Alias(p, n) => {
                if matches!(n.as_str(), "this" | "super") {
                    return Err("reserved pattern alias".into());
                }
                self.pattern(p, ty, scope)?;
                scope.locals.insert(n.clone(), (ty.clone(), false));
                scope.origins.insert(
                    n.clone(),
                    (scope.capture_stack.len(), n as *const _ as usize),
                );
                Ok(())
            }
            Pattern::Alternative(arms) => {
                let names = arms[0].bindings()?;
                let mut first = scope.clone();
                self.pattern(&arms[0], ty, &mut first)?;
                for arm in &arms[1..] {
                    let mut other = scope.clone();
                    self.pattern(arm, ty, &mut other)?;
                    if names.iter().any(|n| first.locals[n] != other.locals[n]) {
                        return Err("alternative binding types differ".into());
                    }
                }
                for name in names {
                    scope
                        .locals
                        .insert(name.clone(), first.locals[&name].clone());
                    let origin = first.origins[&name];
                    scope.origins.insert(name, origin);
                }
                Ok(())
            }
            Pattern::Payload(parts) => {
                let Type::Tuple(types) = ty else {
                    return Err("wrong enum pattern arity".into());
                };
                if types.len() != parts.len() {
                    return Err("wrong enum pattern arity".into());
                }
                parts
                    .iter()
                    .zip(types)
                    .try_for_each(|(p, (_, t))| self.pattern(p, t, scope))
            }
            Pattern::Array(head, rest, tail) => {
                let base = if let Type::Optional(t) = ty {
                    t.as_ref()
                } else {
                    ty
                };
                let item = self
                    .element(base)
                    .ok_or("array pattern expects an array")?
                    .clone();
                for p in head.iter().chain(tail) {
                    self.pattern(p, &item, scope)?;
                }
                if let Some(p) = rest {
                    self.pattern(p, &Type::Array(Box::new(item)), scope)?;
                }
                Ok(())
            }
            Pattern::Record(named, fields) => {
                let base = if let Type::Optional(t) = ty {
                    t.as_ref()
                } else {
                    ty
                };
                let target = named.as_ref().unwrap_or(base);
                if named.is_some() {
                    self.validate_value(target, scope)?;
                    if (matches!(target, Type::Record(_))
                        && !self.accepts(target, base, scope, true))
                        || (!self.accepts(base, target, scope, true)
                            && !self.accepts(target, base, scope, true))
                    {
                        return Err("unrelated record pattern type".into());
                    }
                }
                if !matches!(target, Type::Record(_))
                    && !matches!(target,Type::Named(n,_) if self.classes.contains_key(n))
                {
                    return Err("record pattern requires a class or record".into());
                }
                if let Some(ty @ Type::Record(_)) = named {
                    self.record_targets.insert(ty.clone());
                }
                let mut seen = HashSet::new();
                for (name, p) in fields {
                    if !seen.insert(name) {
                        return Err(format!("duplicate pattern field '{name}'"));
                    }
                    let field = self
                        .structural_field(target, name)
                        .ok_or_else(|| format!("unknown pattern field '{name}'"))?;
                    self.pattern(p, &field, scope)?;
                }
                Ok(())
            }
            Pattern::OpenRange(a) => {
                let x = self.expression(a, scope, Some(ty))?;
                if Self::pattern_int(a).is_none()
                    && !matches!(&a.kind,ExprKind::String(s) if s.chars().count()==1)
                {
                    return Err("open range requires an integer or character literal".into());
                }
                self.expect(ty, &x, scope)
            }
            Pattern::Any => Ok(()),
            Pattern::Bind(n) => {
                if matches!(n.as_str(), "this" | "super") {
                    return Err(format!("reserved pattern name '{n}'"));
                }
                scope.origins.insert(
                    n.clone(),
                    (scope.capture_stack.len(), n as *const _ as usize),
                );
                scope.locals.insert(n.clone(), (ty.clone(), false));
                Ok(())
            }
            Pattern::Literal(e) => {
                if !matches!(
                    e.kind,
                    ExprKind::Int(_)
                        | ExprKind::Float(_)
                        | ExprKind::Bool(_)
                        | ExprKind::Nil
                        | ExprKind::String(_)
                ) && Self::pattern_int(e).is_none()
                {
                    return Err("expected a literal pattern".into());
                }
                let t = self.expression(e, scope, Some(ty))?;
                if t.is("nil")
                    && !self.accepts(ty, &t, scope, true)
                    && let Some(check) = &scope.loop_check
                {
                    check.borrow_mut().provisional += 1;
                    return Ok(());
                }
                self.expect(ty, &t, scope)
            }
            Pattern::Range(a, b, inclusive) => {
                if let (ExprKind::String(x), ExprKind::String(y)) = (&a.kind, &b.kind) {
                    if x.chars().count() != 1
                        || y.chars().count() != 1
                        || x > y
                        || (x == y && !inclusive)
                    {
                        return Err("invalid character range".into());
                    }
                    self.expression(a, scope, None)?;
                    self.expression(b, scope, None)?;
                    return self.expect(ty, &Type::named("string"), scope);
                }
                let x = Self::pattern_int(a).ok_or("range patterns require integer literals")?;
                let y = Self::pattern_int(b).ok_or("range patterns require integer literals")?;
                if x > y || (x == y && !inclusive) {
                    return Err("empty pattern range".into());
                }
                let t = self.expression(a, scope, Some(ty))?;
                self.expression(b, scope, Some(ty))?;
                self.expect(ty, &t, scope)
            }
            Pattern::Variant(n, p) => {
                let Type::Named(t, ts) = ty else {
                    return Err(format!("{n} pattern expects a Result"));
                };
                if t != "Result" {
                    let (_, class_name) = self
                        .enums
                        .get(t)
                        .and_then(|vs| vs.iter().find(|(tag, _)| tag == n))
                        .ok_or_else(|| format!("unknown variant '{n}' of {}", ty.label()))?;
                    let class = self.declarations[class_name.as_str()];
                    let vars = class
                        .generics
                        .iter()
                        .zip(ts)
                        .map(|(g, t)| (g.name.clone(), t.clone()))
                        .collect();
                    return self.pattern(p, &class.params[0].ty.substitute(&vars), scope);
                }
                let slot = match n.as_str() {
                    "Ok" => 0,
                    "Error" | "Err" => 1,
                    _ => return Err(format!("unknown Result variant '{n}'")),
                };
                self.pattern(p, &ts[slot], scope)
            }
        }
    }

    fn pattern_int(e: &Expr) -> Option<i64> {
        match &e.kind {
            ExprKind::Int(v) => Some(*v),
            ExprKind::Unary(op, x) if op == "-" => Self::pattern_int(x)?.checked_neg(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_polymorphism_generics_and_exhaustive_results() {
        let src = r#"
            interface Named { func text() -> string }
            abstract class Animal: Named { abstract func text() -> string }
            class Bird(name: string): Animal { override func text() -> string { this.name } }
            func label<T: Named>(a: T) -> string { a.text() }
            func choose(v: Result<bool, string>) -> string {
                match v { Ok(true) => "yes", Ok(false) => "no", Error(e) => e }
            }
            func main() { let r = label(Bird("macaw")) print(choose(Ok(true))) }
        "#;
        let program = check(crate::parser::parse(src).unwrap()).unwrap();
        assert_eq!(program.classes["Bird"].methods["text"], "Bird");
    }

    #[test]
    fn infers_value_types_across_calls_and_control_flow() {
        let src = r#"
            class Animal {}
            class Bird: Animal {}
            func choose<T>(a:T,b:T)->T { a }
            func last<T>(a:T[],value:T)->T { value }
            func pair()->(x:Animal,y:int?) { (x:Bird(), y:2) }
            func up(x:Result<Bird,string>)->Result<Animal,string> { x }
            func fallback(a:Bird?,b:Animal?)->Animal? { a ?? b }
            func decide(flag:bool)->(Animal,int?) {
                if flag { (Bird(),nil) } else { (Animal(),2) }
            }
            func main(){
                let a=choose(Bird(),Animal())
                let b=last([],3)
                let r=if true { Ok(a) } else { Error("missing") }
                match r { Ok(x)=>print(x),Error(e)=>print(e) }
            }
        "#;
        check(crate::parser::parse(src).unwrap()).unwrap();
    }

    #[test]
    fn reports_the_failing_binding_in_its_source() {
        let text = "func main() {\n    print(\"앵무새\")\n    let n: int = \"새\"\n}".to_string();
        let mut tree = crate::parser::parse(&text).unwrap();
        tree.sources.insert(
            "main".into(),
            std::rc::Rc::new(ast::Source {
                path: "flock.navi".into(),
                text,
            }),
        );
        let err = check(tree).err().unwrap();
        assert!(err.starts_with("flock.navi:3:5:"), "{err}");
    }

    #[test]
    fn rejects_unsafe_calls_and_incomplete_patterns() {
        for (program, error) in [
            ("func main() { const x = 1 x = 2 }", "mutable"),
            (
                "class Box<T>(x:T) {} func main() { Box(print(1)) }",
                "void cannot be passed",
            ),
            (
                "func make<T>()->T {panic(\"bad\")} func main(){ return make() }",
                "void cannot instantiate",
            ),
            (
                "interface Sink<T> {func set(x:T)} class S:Sink<string>{func set(x:string){}} func f(x:Sink<int>) {} func main(){f(S())}",
                "expected Sink<int>",
            ),
            (
                "class A{} class B:A{} func f(x:A[]){} func main(){let b:B[]=[B()] f(b)}",
                "expected A[]",
            ),
            (
                "func f(m:Map<string,int?>){} func main(){f(Map<string,int>())}",
                "expected Map<string, int?>",
            ),
            (
                "func pick<T>(a:T,b:T)->T{a} class A{} class B:A{} func main(){pick<B>(B(),A())}",
                "expected B",
            ),
            (
                "func test(x:Result<bool,string>)->int { match x {Ok(true)=>1,Error(_)=>2, Ok(false) if false=>3} } func main(){}",
                "non-exhaustive",
            ),
            (
                "class Base { virtual func f()->int } func main() { Base() }",
                "abstract type",
            ),
            (
                "abstract class A { abstract func f() } class B: A {} func main() {}",
                "missing implementation",
            ),
            (
                "class A { virtual func f()->int } class B: A { override func f()->int { super.f() } } func main() {}",
                "direct call to abstract",
            ),
            (
                "class B { let n: int = this.next let next: int = 1 } func main() {}",
                "before initialization",
            ),
            (
                "class B { let n: int = this.size() func size()->int {1} } func main() {}",
                "cannot use this before initialization",
            ),
            (
                "class B { let n: int = size() func size()->int {1} } func main() {}",
                "unknown function",
            ),
            (
                "class B { let n: int = 1 let m: int = n } func main() {}",
                "undefined variable 'n'",
            ),
            ("func main() { let this = 1 }", "reserved variable"),
            (
                "func alias<Range>(value: Range) {} func main() {}",
                "reserved type parameter",
            ),
            ("class Result {} func main() {}", "reserved type name"),
            ("class Map {} func main() {}", "reserved type name"),
            (
                "func first<T>(a: T[]) -> T { a[0] } func main() { let a = first([]) }",
                "empty array",
            ),
            (
                "func bad() -> Result<int> { Ok(1) } func main() { match bad() { Error(x) => x, _ => 1 } }",
                "requires 2",
            ),
            (
                "interface I<T> {} interface A: I<int> {} interface B: I<string> {} class C: A, B {} func main() {}",
                "conflicting specializations",
            ),
            (
                "class B<T> { static func make(x: T) -> T { x } } func main() {}",
                "unknown type",
            ),
            (
                "func main() { let a: int[] = [1] a.append(true) }",
                "expected int",
            ),
            (
                "func test(x: bool) -> int { match x { true => 1, false if x => 2 } } func main() {}",
                "non-exhaustive",
            ),
            (
                "class Parent { func get() -> int { 1 } } class Child: Parent { override func get() -> bool { true } } func main() {}",
                "signature",
            ),
            (
                "interface I { func f() } class C: I {} func main() {}",
                "missing implementation",
            ),
            (
                "interface I {} func needs<T: I>(x: T) {} func main() { needs(1) }",
                "constraint",
            ),
            (
                "class A: B {} class B: A {} func main() {}",
                "inheritance cycle",
            ),
        ] {
            let parsed = crate::parser::parse(program).unwrap();
            assert!(check(parsed).err().unwrap().contains(error), "{program}");
        }
    }
}
