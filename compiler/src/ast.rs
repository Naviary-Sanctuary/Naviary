use crate::source::span::Span;
use std::{collections::BTreeMap, path::PathBuf, rc::Rc};

#[derive(Debug, Clone, Default)]
pub struct Program {
    pub startup: Block,
    pub(crate) foreign: BTreeMap<String, String>,
    pub library: bool,
    pub(crate) test_entries: Vec<String>,
    pub functions: Vec<Function>,
    pub classes: Vec<Class>,
    pub imports: Vec<Import>,
    pub exports: Vec<String>,
    pub constants: Vec<Binding>,
    pub aliases: BTreeMap<String, Type>,
    pub enums: BTreeMap<String, Vec<(String, String)>>,
    pub(crate) sources: BTreeMap<String, Rc<Source>>,
}

#[derive(Debug)]
pub(crate) struct Source {
    pub path: PathBuf,
    pub text: String,
}

impl Program {
    pub(crate) fn diagnostic(&self, name: &str, span: Span, message: String) -> String {
        let Some(source) = self.sources.get(name) else {
            return message;
        };
        let mut offset = span.start();
        let detail = message
            .split(": ")
            .filter(|s| {
                if let Some(byte) = s
                    .strip_prefix("byte ")
                    .and_then(|n| n.parse::<usize>().ok())
                {
                    offset = byte;
                    false
                } else {
                    true
                }
            })
            .collect::<Vec<_>>()
            .join(": ");
        let prefix = &source.text[..offset];
        let line = prefix.bytes().filter(|b| *b == b'\n').count() + 1;
        let column = prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1;
        format!("{}:{line}:{column}: {detail}", source.path.display())
    }
}

#[derive(Debug, Clone)]
pub struct Import {
    pub path: Vec<String>,
    pub alias: Option<String>,
    pub reexport: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    Named(String, Vec<Type>),
    Array(Box<Type>),
    Optional(Box<Type>),
    Tuple(Vec<(Option<String>, Type)>),
    Record(BTreeMap<String, Type>),
}

impl Type {
    pub(crate) fn expanded(
        &self,
        aliases: &BTreeMap<String, Type>,
        path: &mut std::collections::HashSet<String>,
    ) -> Result<Self, String> {
        Ok(match self {
            Type::Named(name, args) if aliases.contains_key(name) => {
                if !args.is_empty() {
                    return Err(format!("type alias '{name}' takes no arguments"));
                }
                if !path.insert(name.clone()) {
                    return Err(format!("cyclic type alias '{name}'"));
                }
                let t = aliases[name].expanded(aliases, path)?;
                path.remove(name);
                t
            }
            Type::Named(n, args) => Type::Named(
                n.clone(),
                args.iter()
                    .map(|t| t.expanded(aliases, path))
                    .collect::<Result<_, _>>()?,
            ),
            Type::Array(t) => Type::Array(Box::new(t.expanded(aliases, path)?)),
            Type::Optional(t) => Type::Optional(Box::new(t.expanded(aliases, path)?)),
            Type::Tuple(fields) => Type::Tuple(
                fields
                    .iter()
                    .map(|(n, t)| Ok((n.clone(), t.expanded(aliases, path)?)))
                    .collect::<Result<_, String>>()?,
            ),
            Type::Record(fields) => Type::Record(
                fields
                    .iter()
                    .map(|(n, t)| Ok((n.clone(), t.expanded(aliases, path)?)))
                    .collect::<Result<_, String>>()?,
            ),
        })
    }
    pub fn named(name: &str) -> Self {
        Self::Named(name.to_owned(), Vec::new())
    }
}

#[derive(Debug, Clone)]
pub struct Generic {
    pub name: String,
    pub constraints: Vec<Type>,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub variadic: bool,
    pub name: String,
    pub ty: Type,
    pub mutable: bool,
}

#[derive(Debug, Clone)]
pub struct Function {
    pub name: String,
    pub generics: Vec<Generic>,
    pub params: Vec<Param>,
    pub result: Type,
    pub body: Option<Block>,
    pub is_override: bool,
    pub is_static: bool,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Visibility {
    Private,
    Protected,
    #[default]
    Public,
}

#[derive(Debug, Clone)]
pub struct Constructor {
    pub params: Vec<Param>,
    pub base: Option<Vec<Expr>>,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Class {
    pub decorators: Vec<String>,
    pub access: BTreeMap<String, Visibility>,
    pub constructors: Vec<Constructor>,
    pub name: String,
    pub generics: Vec<Generic>,
    pub params: Vec<Param>,
    pub fields: Vec<Binding>,
    pub bases: Vec<(Type, Vec<Expr>)>,
    pub methods: Vec<Function>,
    pub interface: bool,
    pub is_abstract: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Binding {
    pub name: String,
    pub ty: Option<Type>,
    pub value: Option<Expr>,
    pub mutable: bool,
    pub span: Span,
}

pub type Block = Vec<Stmt>;

#[derive(Debug, Clone)]
pub enum Stmt {
    Defer(Expr),
    Bind(Binding),
    Expr(Expr),
    Return(Option<Expr>),
    While(Expr, Block),
    For(String, Expr, Block),
    Break,
    Continue,
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    Bool(bool),
    String(String),
    Interpolate(Vec<Expr>),
    Lambda(Vec<(String, Option<Type>)>, Option<Type>, Block),
    Nil,
    Name(String),
    Array(Vec<Expr>),
    Spread(Box<Expr>),
    Tuple(Vec<(Option<String>, Expr)>),
    Record(Option<Type>, Vec<(String, Expr)>),
    Unpack(Box<Expr>, usize),
    TypeOp(Box<Expr>, Type, bool), // true for is, false for as
    Unary(String, Box<Expr>),
    Binary(String, Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Type>, Vec<(Option<String>, Expr)>),
    PipeCall(
        Box<Expr>,
        Vec<Type>,
        Vec<(Option<String>, Expr)>,
        Option<Box<Binding>>,
    ),
    Member(Box<Expr>, MemberAccess),
    Index(Box<Expr>, Box<Expr>),
    If(Box<Expr>, Block, Block),
    Match(Box<Expr>, Vec<Arm>),
    Block(Block),
    Try(Box<Expr>),
    Launch(Box<Expr>, Option<Box<Binding>>),
}

#[derive(Debug, Clone)]
pub enum MemberAccess {
    Instance(String),
    Static(String),
}

#[derive(Debug, Clone)]
pub struct Arm {
    pub pattern: Pattern,
    pub guard: Option<Expr>,
    pub value: Expr,
}

#[derive(Debug, Clone)]
pub enum Pattern {
    Any,
    Bind(String),
    Literal(Expr),
    Range(Expr, Expr, bool),
    OpenRange(Expr),
    Alias(Box<Pattern>, String),
    Alternative(Vec<Pattern>),
    Record(Option<Type>, Vec<(String, Pattern)>),
    Array(Vec<Pattern>, Option<Box<Pattern>>, Vec<Pattern>),
    Variant(String, Box<Pattern>),
    Payload(Vec<Pattern>),
}

impl Pattern {
    pub(crate) fn bindings(&self) -> Result<std::collections::BTreeSet<String>, String> {
        use std::collections::BTreeSet;
        let mut names = BTreeSet::new();
        let children: Vec<&Pattern> = match self {
            Self::Bind(n) => {
                names.insert(n.clone());
                vec![]
            }
            Self::Alias(p, n) => {
                names.insert(n.clone());
                vec![p]
            }
            Self::Alternative(arms) => {
                let expected = arms[0].bindings()?;
                for p in &arms[1..] {
                    if p.bindings()? != expected {
                        return Err("alternative patterns must bind the same names".into());
                    }
                }
                return Ok(expected);
            }
            Self::Variant(_, p) => vec![p],
            Self::Payload(parts) => parts.iter().collect(),
            Self::Array(head, rest, tail) => {
                head.iter().chain(rest.as_deref()).chain(tail).collect()
            }
            Self::Record(_, fields) => fields.iter().map(|(_, p)| p).collect(),
            _ => vec![],
        };
        for p in children {
            for n in p.bindings()? {
                if !names.insert(n.clone()) {
                    return Err(format!("duplicate pattern binding '{n}'"));
                }
            }
        }
        Ok(names)
    }
}
