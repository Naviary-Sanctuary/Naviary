use crate::ast::*;
use crate::lexer::lexer::Lexer;
use crate::lexer::token::{Token, TokenKind};
use crate::source::span::Span;

pub fn parse(source: &str) -> Result<Program, String> {
    Parser::new(source, 0, source.len()).program()
}

struct Parser<'s> {
    source: &'s str,
    tokens: Vec<Token>,
    at: usize,
    // A nested type such as List<List<int>> consumes a closing angle at a time.
    skipped: usize,
    arm_arrow: Option<usize>,
}

impl<'s> Parser<'s> {
    fn new(source: &'s str, start: usize, end: usize) -> Self {
        let mut lexer = Lexer::new(&source[start..end]);
        let mut tokens = Vec::new();
        loop {
            let token = lexer.next_token();
            let span = token.span();
            tokens.push(Token::new(
                token.kind(),
                Span::new(start + span.start(), start + span.end()),
            ));
            if token.kind() == TokenKind::EndOfFile {
                break;
            }
        }
        Self {
            source,
            tokens,
            at: 0,
            skipped: 0,
            arm_arrow: None,
        }
    }

    fn span(&self) -> Span {
        let span = self.tokens[self.at].span();
        Span::new(span.start() + self.skipped, span.end())
    }

    fn word(&self) -> &'s str {
        let span = self.span();
        &self.source[span.start()..span.end()]
    }

    fn kind(&self) -> TokenKind {
        self.tokens[self.at].kind()
    }

    fn advance(&mut self) -> &'s str {
        let word = self.word();
        if self.kind() != TokenKind::EndOfFile {
            self.at += 1;
            self.skipped = 0;
        }
        word
    }

    fn take(&mut self, word: &str) -> bool {
        if self.word() != word {
            return false;
        }
        self.advance();
        true
    }

    fn expect(&mut self, word: &str) -> Result<(), String> {
        if self.take(word) {
            Ok(())
        } else {
            Err(self.error(format!("expected '{word}'")))
        }
    }

    fn close_angle(&mut self) -> Result<(), String> {
        if self.take(">") {
            return Ok(());
        }
        if self.word().starts_with('>') {
            self.skipped += 1;
            return Ok(());
        }
        Err(self.error("expected '>'"))
    }

    fn ident(&mut self) -> Result<String, String> {
        if self.kind() == TokenKind::Identifier {
            Ok(self.advance().to_owned())
        } else {
            Err(self.error("expected identifier"))
        }
    }

    fn error(&self, message: impl std::fmt::Display) -> String {
        let prefix = &self.source[..self.span().start()];
        let line = 1 + prefix.bytes().filter(|b| *b == b'\n').count();
        let column = 1 + prefix.rsplit('\n').next().unwrap_or("").chars().count();
        let word = self.word();
        let found = if word.is_empty() {
            "end of input".to_owned()
        } else {
            format!("{:?}", word.chars().take(50).collect::<String>())
        };
        format!("{line}:{column}: {message}, found {found}")
    }

    fn program(mut self) -> Result<Program, String> {
        let mut program = Program::default();
        while self.kind() != TokenKind::EndOfFile {
            if self.take(";") {
                continue;
            }
            let mut decorators = Vec::new();
            while self.take("@") {
                let tag = self.ident()?;
                if decorators.contains(&tag) {
                    return Err(self.error("duplicate decorator"));
                }
                decorators.push(tag);
            }
            let export = self.take("export");
            if !decorators.is_empty() && !matches!(self.word(), "class" | "abstract" | "interface")
            {
                return Err(self.error("class decorator requires a class or interface"));
            }
            if self.take("import") {
                if export {
                    return Err(self.error("use 'export path' to re-export"));
                }
                self.imports(&[], false, false, &mut program)?;
                continue;
            }
            let start = self.span();
            let name = match self.word() {
                "type" => {
                    self.advance();
                    let name = self.ident()?;
                    self.expect("=")?;
                    if program.aliases.insert(name.clone(), self.ty()?).is_some() {
                        return Err(self.error(format!("duplicate type alias '{name}'")));
                    }
                    name
                }
                "enum" => {
                    self.advance();
                    self.enum_declaration(&mut program, start, export)?;
                    continue;
                }
                "class" | "interface" | "abstract" => {
                    let mut class = self.class(start)?;
                    class.decorators = decorators;
                    let name = class.name.clone();
                    program.classes.push(class);
                    name
                }
                "extern" => {
                    self.advance();
                    let f = self.function(start, false, false, true)?;
                    if f.body.is_some() && !export {
                        return Err(self.error(
                            "a C-callable function definition requires 'export extern func'",
                        ));
                    }
                    let name = f.name.clone();
                    program.foreign.insert(name.clone(), name.clone());
                    program.functions.push(f);
                    name
                }
                "func" => {
                    let fun = self.function(start, false, false, false)?;
                    let name = fun.name.clone();
                    program.functions.push(fun);
                    name
                }
                "const" => {
                    let binding = self.binding()?;
                    let name = binding.name.clone();
                    program.constants.push(binding);
                    name
                }
                _ if export => {
                    self.imports(&[], true, false, &mut program)?;
                    continue;
                }
                _ => {
                    self.statement(&mut program.startup)?;
                    continue;
                }
            };
            if export {
                program.exports.push(name);
            }
        }
        Ok(program)
    }

    fn imports(
        &mut self,
        prefix: &[String],
        reexport: bool,
        grouped: bool,
        program: &mut Program,
    ) -> Result<(), String> {
        let mut path = prefix.to_vec();
        loop {
            if self.take("{") {
                if self.word() == "}" {
                    return Err(self.error("expected import name"));
                }
                loop {
                    self.imports(&path, reexport, true, program)?;
                    if !self.take(",") || self.word() == "}" {
                        break;
                    }
                }
                return self.expect("}");
            }
            if self.take("*") {
                path.push("*".into());
                break;
            }
            path.push(self.ident()?);
            if !self.take(".") {
                break;
            }
        }
        let alias = if self.take("as") {
            Some(self.ident()?)
        } else {
            None
        };
        if reexport && grouped && path.len() == 1 && alias.is_none() {
            program.exports.push(path.remove(0));
        } else {
            program.imports.push(Import {
                path,
                alias,
                reexport,
            });
        }
        Ok(())
    }

    fn generics(&mut self) -> Result<Vec<Generic>, String> {
        let mut list = Vec::new();
        if self.take("<") {
            loop {
                let name = self.ident()?;
                let mut constraints = Vec::new();
                if self.take(":") {
                    loop {
                        constraints.push(self.ty()?);
                        if !self.take("+") && !self.take("&") {
                            break;
                        }
                    }
                }
                list.push(Generic { name, constraints });
                if !self.take(",") {
                    break;
                }
            }
            self.close_angle()?;
        }
        Ok(list)
    }

    fn type_args(&mut self) -> Result<Vec<Type>, String> {
        let mut args = Vec::new();
        if self.take("<") {
            loop {
                args.push(self.ty()?);
                if !self.take(",") {
                    break;
                }
            }
            self.close_angle()?;
        }
        Ok(args)
    }

    fn ty(&mut self) -> Result<Type, String> {
        if self.take("func") {
            self.expect("(")?;
            let mut signature = Vec::new();
            let mut variadic = false;
            if !self.take(")") {
                loop {
                    variadic = self.take("...");
                    let ty = self.ty()?;
                    signature.push(if variadic {
                        Type::Array(Box::new(ty))
                    } else {
                        ty
                    });
                    if !self.take(",") {
                        break;
                    }
                    if variadic {
                        return Err(self.error("variadic parameter must be last"));
                    }
                }
                self.expect(")")?;
            }
            signature.push(if self.take("->") {
                self.ty()?
            } else {
                Type::named("void")
            });
            return Ok(Type::Named(
                if variadic { "$varfunc" } else { "$func" }.into(),
                signature,
            ));
        }
        let mut ty = if self.take("{") {
            let mut fields = std::collections::BTreeMap::new();
            while !self.take("}") {
                let name = self.ident()?;
                let optional = self.take("?");
                self.expect(":")?;
                let mut ty = self.ty()?;
                if optional {
                    ty = Type::Optional(Box::new(ty));
                }
                if fields.insert(name.clone(), ty).is_some() {
                    return Err(self.error(format!("duplicate record field '{name}'")));
                }
                if !self.take(",") && self.word() != "}" {
                    let end = self.tokens[self.at - 1].span().end();
                    if !self.source[end..self.span().start()].contains('\n') {
                        return Err(self.error("expected ',' between record fields"));
                    }
                }
            }
            Type::Record(fields)
        } else if self.take("(") {
            let mut items = Vec::new();
            while !self.take(")") {
                let name = self.label()?;
                items.push((name, self.ty()?));
                if !self.take(",") {
                    self.expect(")")?;
                    break;
                }
            }
            Type::Tuple(items)
        } else {
            let mut name = self.ident()?;
            while self.take(".") {
                name.push('.');
                name.push_str(&self.ident()?);
            }
            let mut args = self.type_args()?;
            if name == "Range" && args.is_empty() {
                args.push(Type::named("int"));
            }
            let ty = Type::Named(name, args);
            ty.numeric().map_or(ty, |n| n.ty())
        };
        loop {
            if self.take("?") {
                ty = Type::Optional(Box::new(ty));
            } else if self.take("[") {
                self.expect("]")?;
                ty = Type::Array(Box::new(ty));
            } else {
                break;
            }
        }
        Ok(ty)
    }

    fn params(&mut self, fields: bool) -> Result<Vec<Param>, String> {
        self.expect("(")?;
        let mut params = Vec::new();
        while !self.take(")") {
            let variadic = self.take("...");
            let mutable = self.take("mut");
            let name = self.ident()?;
            self.expect(":")?;
            let ty = self.ty()?;
            params.push(Param {
                variadic,
                name,
                ty: if variadic {
                    Type::Array(Box::new(ty))
                } else {
                    ty
                },
                mutable,
            });
            if variadic && self.word() != ")" {
                return Err(self.error("variadic parameter must be last"));
            }
            if self.take(",") {
                continue;
            }
            if fields && self.word() != ")" {
                let end = self.tokens[self.at - 1].span().end();
                if self.source[end..self.span().start()].contains('\n') {
                    continue;
                }
            }
            self.expect(")")?;
            break;
        }
        Ok(params)
    }

    fn function(
        &mut self,
        span: Span,
        is_override: bool,
        is_static: bool,
        signature_allowed: bool,
    ) -> Result<Function, String> {
        self.expect("func")?;
        let name = self.ident()?;
        let generics = self.generics()?;
        let params = self.params(false)?;
        let result = if self.take("->") {
            self.ty()?
        } else {
            Type::named("void")
        };
        let body = if signature_allowed && self.word() != "{" {
            None
        } else {
            Some(self.block()?)
        };
        Ok(Function {
            name,
            generics,
            params,
            result,
            body,
            is_override,
            is_static,
            span,
        })
    }

    fn class(&mut self, span: Span) -> Result<Class, String> {
        let mut is_abstract = self.take("abstract");
        let interface = if is_abstract {
            self.expect("class")?;
            false
        } else {
            self.advance() == "interface"
        };
        let name = self.ident()?;
        let generics = self.generics()?;
        let mut params = if !interface && self.word() == "(" {
            self.params(true)?
        } else {
            vec![]
        };
        let mut bases = Vec::new();
        if self.take(":") {
            loop {
                let base = self.ty()?;
                let args = if self.take("(") {
                    let mut args = Vec::new();
                    while !self.take(")") {
                        args.push(self.expr(0)?);
                        if !self.take(",") {
                            self.expect(")")?;
                            break;
                        }
                    }
                    args
                } else {
                    vec![]
                };
                bases.push((base, args));
                if !self.take(",") {
                    break;
                }
            }
        }
        let mut methods = Vec::new();
        let mut constructors = Vec::new();
        let mut access = std::collections::BTreeMap::new();
        let mut fields = Vec::new();
        if self.take("{") {
            while !self.take("}") {
                if self.take(";") {
                    continue;
                }
                let start = self.span();
                let visibility = match self.word() {
                    "private" => {
                        self.advance();
                        Visibility::Private
                    }
                    "protected" => {
                        self.advance();
                        Visibility::Protected
                    }
                    "public" => {
                        self.advance();
                        Visibility::Public
                    }
                    _ => Visibility::Public,
                };
                if interface && visibility != Visibility::Public {
                    return Err(self.error("interface members must be public"));
                }
                match self.word() {
                    "constructor" if !interface => {
                        self.advance();
                        let params = self.params(false)?;
                        let mut body = self.block()?;
                        let base = if matches!(body.first(), Some(Stmt::Expr(Expr{kind:ExprKind::Call(f,_,_),..})) if matches!(&f.kind,ExprKind::Name(n) if n=="super"))
                        {
                            let Stmt::Expr(Expr {
                                kind: ExprKind::Call(_, _, args),
                                ..
                            }) = body.remove(0)
                            else {
                                unreachable!()
                            };
                            if args.iter().any(|(n, _)| n.is_some()) {
                                return Err(
                                    self.error("base initialization takes positional arguments")
                                );
                            }
                            Some(args.into_iter().map(|(_, e)| e).collect())
                        } else {
                            None
                        };
                        if visibility != Visibility::Public {
                            return Err(self.error("secondary constructors must be public"));
                        }
                        constructors.push(Constructor {
                            params,
                            body,
                            base,
                            span: start,
                        });
                    }
                    "let" | "const" if !interface => {
                        let field = self.binding()?;
                        access.insert(field.name.clone(), visibility);
                        fields.push(field);
                    }
                    _ if !interface && self.next_is(":") => {
                        let name = self.ident()?;
                        self.expect(":")?;
                        let ty = self.ty()?;
                        access.insert(name.clone(), visibility);
                        params.push(Param {
                            name,
                            ty,
                            mutable: false,
                            variadic: false,
                        });
                        self.take(",");
                    }
                    _ => {
                        let mut is_override = false;
                        let mut is_static = false;
                        let mut virtual_method = false;
                        let mut abstract_method = false;
                        loop {
                            if self.take("override") {
                                is_override = true;
                            } else if self.take("static") {
                                is_static = true;
                            } else if self.take("abstract") {
                                abstract_method = true;
                            } else if self.take("virtual") {
                                virtual_method = true;
                            } else {
                                break;
                            }
                        }
                        let method = self.function(
                            start,
                            is_override,
                            is_static,
                            interface || virtual_method || abstract_method || is_override,
                        )?;
                        if (abstract_method || interface) && method.body.is_some() {
                            return Err(
                                self.error("abstract and interface methods cannot have bodies")
                            );
                        }
                        is_abstract |= !interface && method.body.is_none();
                        access.insert(method.name.clone(), visibility);
                        methods.push(method);
                    }
                }
            }
        } else if interface {
            return Err(self.error("expected interface body"));
        }
        Ok(Class {
            access,
            decorators: vec![],
            constructors,
            name,
            generics,
            params,
            fields,
            bases,
            methods,
            interface,
            is_abstract,
            span,
        })
    }

    fn binding(&mut self) -> Result<Binding, String> {
        let span = self.span();
        let mutable = self.advance() == "let";
        let name = self.ident()?;
        let ty = if self.take(":") {
            Some(self.ty()?)
        } else {
            None
        };
        let value = if self.take("=") {
            Some(self.expr(0)?)
        } else {
            None
        };
        if value.is_none() && (!mutable || ty.is_none()) {
            return Err(self.error("declaration requires an initializer"));
        }
        Ok(Binding {
            name,
            ty,
            value,
            mutable,
            span,
        })
    }

    fn statement(&mut self, body: &mut Block) -> Result<(), String> {
        let start = self.span();
        let stmt = match self.word() {
            "let" | "const" if self.next_is("(") => {
                let mutable = self.advance() == "let";
                self.expect("(")?;
                let mut names = vec![self.ident()?];
                while self.take(",") {
                    names.push(self.ident()?);
                }
                self.expect(")")?;
                self.expect("=")?;
                let value = self.expr(0)?;
                body.extend(Self::destructure(names, value, mutable, start));
                return Ok(());
            }
            "let" | "const" => Stmt::Bind(self.binding()?),
            "defer" => {
                self.advance();
                let cleanup = self.expr(0)?;
                Stmt::Defer(Expr {
                    span: start.join(cleanup.span),
                    kind: ExprKind::Lambda(
                        vec![],
                        Some(Type::named("void")),
                        vec![Stmt::Expr(cleanup)],
                    ),
                })
            }
            "return" => {
                self.advance();
                let end = start.end();
                let no_value = matches!(self.word(), "}" | ";")
                    || self.source[end..self.span().start()].contains('\n');
                Stmt::Return(if no_value { None } else { Some(self.expr(0)?) })
            }
            "while" => {
                self.advance();
                if self.take("let") {
                    let pattern = self.pattern()?;
                    self.expect("=")?;
                    let subject = self.expr(0)?;
                    let yes = Expr {
                        kind: ExprKind::Block(self.block()?),
                        span: start,
                    };
                    let done = Expr {
                        kind: ExprKind::Block(vec![Stmt::Break]),
                        span: start,
                    };
                    let arms = vec![
                        Arm {
                            pattern,
                            guard: None,
                            value: yes,
                        },
                        Arm {
                            pattern: Pattern::Any,
                            guard: None,
                            value: done,
                        },
                    ];
                    Stmt::While(
                        Expr {
                            kind: ExprKind::Bool(true),
                            span: start,
                        },
                        vec![Stmt::Expr(Expr {
                            kind: ExprKind::Match(Box::new(subject), arms),
                            span: start,
                        })],
                    )
                } else {
                    let condition = self.expr(0)?;
                    Stmt::While(condition, self.block()?)
                }
            }
            "for" => {
                self.advance();
                let name = self.ident()?;
                let mut names = vec![name];
                while self.take(",") {
                    names.push(self.ident()?);
                }
                self.expect("in")?;
                let seq = self.expr(0)?;
                let mut block = self.block()?;
                if names.len() == 1 {
                    Stmt::For(names.remove(0), seq, block)
                } else {
                    let name = format!("$iterator{}", start.start());
                    let item = Expr {
                        kind: ExprKind::Name(name.clone()),
                        span: start,
                    };
                    let mut bindings = Self::destructure(names, item, false, start);
                    bindings.append(&mut block);
                    Stmt::For(name, seq, bindings)
                }
            }
            "loop" => {
                self.advance();
                Stmt::While(
                    Expr {
                        kind: ExprKind::Bool(true),
                        span: start,
                    },
                    self.block()?,
                )
            }
            "break" => {
                self.advance();
                Stmt::Break
            }
            "continue" => {
                self.advance();
                Stmt::Continue
            }
            _ if self.kind() == TokenKind::Identifier && self.next_is(":=") => {
                let name = self.ident()?;
                self.advance();
                Stmt::Bind(Binding {
                    name,
                    ty: None,
                    value: Some(self.expr(0)?),
                    mutable: true,
                    span: start,
                })
            }
            _ => Stmt::Expr(self.expr(0)?),
        };
        body.push(stmt);
        Ok(())
    }

    fn destructure(names: Vec<String>, value: Expr, mutable: bool, span: Span) -> Block {
        let temporary = format!("$tuple{}", span.start());
        let value = Expr {
            kind: ExprKind::Unpack(Box::new(value), names.len()),
            span,
        };
        let mut bindings = vec![Stmt::Bind(Binding {
            name: temporary.clone(),
            ty: None,
            value: Some(value),
            mutable: false,
            span,
        })];
        bindings.extend(names.into_iter().enumerate().map(|(index, name)| {
            let tuple = Expr {
                kind: ExprKind::Name(temporary.clone()),
                span,
            };
            let field = Expr {
                kind: ExprKind::Member(Box::new(tuple), MemberAccess::Instance(index.to_string())),
                span,
            };
            Stmt::Bind(Binding {
                name,
                ty: None,
                value: Some(field),
                mutable,
                span,
            })
        }));
        bindings
    }

    fn block(&mut self) -> Result<Block, String> {
        self.expect("{")?;
        let mut body = Vec::new();
        while !self.take("}") {
            if self.take(";") {
                continue;
            }
            if self.kind() == TokenKind::EndOfFile {
                return Err(self.error("unclosed block"));
            }
            self.statement(&mut body)?;
        }
        Ok(body)
    }

    fn next_is(&self, word: &str) -> bool {
        self.tokens.get(self.at + 1).is_some_and(|token| {
            let span = token.span();
            &self.source[span.start()..span.end()] == word
        })
    }

    fn label(&mut self) -> Result<Option<String>, String> {
        if self.kind() != TokenKind::Identifier || !self.next_is(":") {
            return Ok(None);
        }
        let name = self.ident()?;
        self.expect(":")?;
        Ok(Some(name))
    }

    fn items(&mut self, end: &str, spread: bool) -> Result<Vec<(Option<String>, Expr)>, String> {
        let mut items = Vec::new();
        while !self.take(end) {
            let name = self.label()?;
            let value = if spread && self.take("...") {
                let value = self.expr(0)?;
                Expr {
                    span: value.span,
                    kind: ExprKind::Spread(Box::new(value)),
                }
            } else {
                self.expr(0)?
            };
            items.push((name, value));
            if !self.take(",") {
                self.expect(end)?;
                break;
            }
        }
        Ok(items)
    }
    fn expr(&mut self, min: u8) -> Result<Expr, String> {
        let span = self.span();
        let mut left = self.atom()?;
        loop {
            let mut types = Vec::new();
            if self.word() == "<" && matches!(left.kind, ExprKind::Name(_) | ExprKind::Member(_, _))
            {
                let cursor = (self.at, self.skipped);
                match self.type_args() {
                    Ok(args)
                        if self.word() == "("
                            || (self.word() == "{"
                                && matches!(&left.kind,
                        ExprKind::Member(base, MemberAccess::Static(n)) if n=="new" && matches!(&base.kind,ExprKind::Name(t) if t=="Map"))) =>
                    {
                        types = args
                    }
                    _ => (self.at, self.skipped) = cursor,
                }
            }
            let kind = if self.take("(") {
                ExprKind::Call(Box::new(left), types, self.items(")", true)?)
            } else if self.word() == "{"
                && types.is_empty()
                && matches!(&left.kind, ExprKind::Name(n) if n.chars().next().is_some_and(char::is_uppercase))
                && (self.tokens.get(self.at + 2).is_some_and(|t| {
                    let s = t.span();
                    &self.source[s.start()..s.end()] == ":"
                }) || (self.next_is("}") && left.span.end() == self.span().start()))
            {
                self.advance();
                let ExprKind::Name(name) = left.kind else {
                    unreachable!()
                };
                ExprKind::Record(Some(Type::named(&name)), self.record_values()?)
            } else if self.take("[") {
                let index = self.expr(0)?;
                self.expect("]")?;
                ExprKind::Index(Box::new(left), Box::new(index))
            } else if !types.is_empty() && self.take("{") {
                let temp = format!("$map{}", span.start());
                let constructor = Expr {
                    kind: ExprKind::Call(Box::new(left), types, vec![]),
                    span,
                };
                let mut body = vec![Stmt::Bind(Binding {
                    name: temp.clone(),
                    ty: None,
                    value: Some(constructor),
                    mutable: false,
                    span,
                })];
                while !self.take("}") {
                    let key = self.expr(0)?;
                    self.expect(":")?;
                    let value = self.expr(0)?;
                    let map = Expr {
                        kind: ExprKind::Name(temp.clone()),
                        span,
                    };
                    let place = Expr {
                        kind: ExprKind::Index(Box::new(map), Box::new(key)),
                        span,
                    };
                    body.push(Stmt::Expr(Expr {
                        kind: ExprKind::Binary("=".into(), Box::new(place), Box::new(value)),
                        span,
                    }));
                    if !self.take(",") {
                        self.expect("}")?;
                        break;
                    }
                }
                body.push(Stmt::Expr(Expr {
                    kind: ExprKind::Name(temp),
                    span,
                }));
                ExprKind::Block(body)
            } else if self.take("?.") {
                let temp = format!("$optional{}", self.span().start());
                let local = Expr {
                    kind: ExprKind::Name(temp.clone()),
                    span,
                };
                let field = self.ident()?;
                let member = Expr {
                    kind: ExprKind::Member(Box::new(local.clone()), MemberAccess::Instance(field)),
                    span,
                };
                let cursor = (self.at, self.skipped);
                let type_args = if self.word() == "<" {
                    match self.type_args() {
                        Ok(ts) if self.word() == "(" => ts,
                        _ => {
                            (self.at, self.skipped) = cursor;
                            vec![]
                        }
                    }
                } else {
                    vec![]
                };
                let access = if self.take("(") {
                    Expr {
                        kind: ExprKind::Call(Box::new(member), type_args, self.items(")", true)?),
                        span,
                    }
                } else {
                    member
                };
                let nil = Expr {
                    kind: ExprKind::Nil,
                    span,
                };
                let test = Expr {
                    kind: ExprKind::Binary("!=".into(), Box::new(local), Box::new(nil.clone())),
                    span,
                };
                ExprKind::Block(vec![
                    Stmt::Bind(Binding {
                        name: temp,
                        ty: None,
                        value: Some(left),
                        mutable: false,
                        span,
                    }),
                    Stmt::Expr(Expr {
                        kind: ExprKind::If(
                            Box::new(test),
                            vec![Stmt::Expr(access)],
                            vec![Stmt::Expr(nil)],
                        ),
                        span,
                    }),
                ])
            } else if matches!(self.word(), "." | "::") {
                let separator = self.advance();
                let field = if self.kind() == TokenKind::Integer {
                    self.advance().to_owned()
                } else {
                    self.ident()?
                };
                let access = if separator == "::" {
                    MemberAccess::Static(field)
                } else {
                    MemberAccess::Instance(field)
                };
                ExprKind::Member(Box::new(left), access)
            } else if min <= 6 && matches!(self.word(), "is" | "as") {
                let test = self.advance() == "is";
                ExprKind::TypeOp(Box::new(left), self.ty()?, test)
            } else if self.take("?") {
                ExprKind::Try(Box::new(left))
            } else {
                let op = self.word();
                let priority = match op {
                    "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "**=" | "&=" | "|=" | "^=" | "<<="
                    | ">>=" | ">>>=" => 1,
                    "|>" => 2,
                    "??" => 3,
                    "||" => 4,
                    "&&" => 5,
                    "|" => 7,
                    "^" => 8,
                    "&" => 9,
                    "==" | "!=" => 10,
                    "<" | "<=" | ">" | ">=" => 11,
                    ".." | "..=" => 12,
                    "<<" | ">>" | ">>>" => 13,
                    "+" | "-" => 14,
                    "*" | "/" | "%" => 15,
                    "**" => 16,
                    _ => break,
                };
                if priority < min {
                    break;
                }
                self.advance();
                if op == "|>" && self.take("match") {
                    let arms = self.match_arms()?;
                    left = Expr {
                        kind: ExprKind::Match(Box::new(left), arms),
                        span: span.join(self.tokens[self.at - 1].span()),
                    };
                    continue;
                }
                let mut right = self.expr(if op == "|>" {
                    17
                } else if priority == 1 || op == "**" || op == "??" {
                    priority
                } else {
                    priority + 1
                })?;
                if op == "|>" {
                    let call_span = right.span;
                    // Pull the terminal member out of the parser-created optional guard.
                    // The native call evaluates the pipeline input before this receiver.
                    let mut receiver = None;
                    if let ExprKind::Block(body) = &mut right.kind
                        && let [Stmt::Bind(binding), Stmt::Expr(guard)] = body.as_mut_slice()
                        && binding.name.starts_with("$optional")
                        && let ExprKind::If(_, present, _) = &mut guard.kind
                        && let [Stmt::Expr(member)] = present.as_mut_slice()
                    {
                        let target = std::mem::replace(&mut member.kind, ExprKind::Nil);
                        let Stmt::Bind(binding) = body.swap_remove(0) else {
                            unreachable!()
                        };
                        receiver = Some(Box::new(binding));
                        right.kind = target;
                    }
                    let (target, types, mut args) = match right.kind {
                        ExprKind::Call(f, types, args) => (f, types, args),
                        kind => (
                            Box::new(Expr {
                                kind,
                                span: call_span,
                            }),
                            vec![],
                            vec![],
                        ),
                    };
                    args.insert(0, (None, left));
                    ExprKind::PipeCall(target, types, args, receiver)
                } else {
                    ExprKind::Binary(op.into(), Box::new(left), Box::new(right))
                }
            };
            left = Expr {
                kind,
                span: span.join(self.tokens[self.at - 1].span()),
            };
        }
        Ok(left)
    }

    fn lambda(&mut self) -> Result<Option<ExprKind>, String> {
        let cursor = (self.at, self.skipped);
        let mut params = Vec::new();
        let mut result = None;
        if self.word() == "(" {
            self.advance();
            while self.word() != ")" {
                if self.kind() != TokenKind::Identifier {
                    (self.at, self.skipped) = cursor;
                    return Ok(None);
                }
                let name = self.ident()?;
                let ty = if self.take(":") {
                    match self.ty() {
                        Ok(t) => Some(t),
                        Err(_) => {
                            (self.at, self.skipped) = cursor;
                            return Ok(None);
                        }
                    }
                } else {
                    None
                };
                params.push((name, ty));
                if !self.take(",") {
                    break;
                }
            }
            if !self.take(")") {
                (self.at, self.skipped) = cursor;
                return Ok(None);
            }
            if self.take("->") {
                result = Some(self.ty()?);
            }
        } else if self.kind() == TokenKind::Identifier && self.next_is("=>") {
            params.push((self.ident()?, None));
        } else {
            return Ok(None);
        }
        if self.arm_arrow == Some(self.at) || !self.take("=>") {
            (self.at, self.skipped) = cursor;
            return Ok(None);
        }
        let body = if self.word() == "{" {
            self.block()?
        } else {
            vec![Stmt::Expr(self.expr(0)?)]
        };
        Ok(Some(ExprKind::Lambda(params, result, body)))
    }

    fn atom(&mut self) -> Result<Expr, String> {
        let span = self.span();
        if let Some(kind) = self.lambda()? {
            return Ok(Expr {
                kind,
                span: span.join(self.tokens[self.at - 1].span()),
            });
        }
        // Keep the sign with the literal so every radix can express the minimum integer.
        let negative_integer = self.word() == "-"
            && self
                .tokens
                .get(self.at + 1)
                .is_some_and(|t| t.kind() == TokenKind::Integer)
            && !self.tokens.get(self.at + 2).is_some_and(|t| {
                let suffix = t.span();
                matches!(
                    &self.source[suffix.start()..suffix.end()],
                    "." | "?." | "::" | "[" | "(" | "?"
                )
            });
        if negative_integer {
            self.advance();
        }
        let kind = match self.word() {
            "async" => {
                self.advance();
                let mut invocation = self.expr(17)?;
                let mut receiver = None;
                if let ExprKind::Block(body) = &mut invocation.kind
                    && let [Stmt::Bind(binding), Stmt::Expr(guard)] = body.as_mut_slice()
                    && binding.name.starts_with("$optional")
                    && let ExprKind::If(_, yes, _) = &mut guard.kind
                    && let [Stmt::Expr(member)] = yes.as_mut_slice()
                    && matches!(member.kind, ExprKind::Call(..))
                {
                    let call = std::mem::replace(&mut member.kind, ExprKind::Nil);
                    let Stmt::Bind(binding) = body.swap_remove(0) else {
                        unreachable!()
                    };
                    receiver = Some(Box::new(binding));
                    invocation.kind = call;
                }
                if !matches!(invocation.kind, ExprKind::Call(..)) {
                    return Err(self.error("async requires a call"));
                }
                ExprKind::Launch(Box::new(invocation), receiver)
            }
            "true" | "false" => ExprKind::Bool(self.advance() == "true"),
            "nil" => {
                self.advance();
                ExprKind::Nil
            }
            "-" | "+" | "!" | "~" => {
                let op = self.advance();
                ExprKind::Unary(op.into(), Box::new(self.expr(17)?))
            }
            "(" => {
                self.advance();
                if self.take(")") {
                    ExprKind::Tuple(vec![])
                } else {
                    let first = (self.label()?, self.expr(0)?);
                    if !self.take(",") {
                        self.expect(")")?;
                        if first.0.is_none() {
                            return Ok(first.1);
                        }
                        ExprKind::Tuple(vec![first])
                    } else {
                        let mut items = vec![first];
                        items.extend(self.items(")", false)?);
                        ExprKind::Tuple(items)
                    }
                }
            }
            "[" => {
                self.advance();
                let mut items = Vec::new();
                while !self.take("]") {
                    let spread = self.take("...");
                    let value = self.expr(0)?;
                    items.push(if spread {
                        Expr {
                            span: value.span,
                            kind: ExprKind::Spread(Box::new(value)),
                        }
                    } else {
                        value
                    });
                    if !self.take(",") {
                        self.expect("]")?;
                        break;
                    }
                }
                ExprKind::Array(items)
            }
            "{" if self.next_is("}")
                || self.tokens.get(self.at + 2).is_some_and(|t| {
                    let s = t.span();
                    &self.source[s.start()..s.end()] == ":"
                }) =>
            {
                self.advance();
                ExprKind::Record(None, self.record_values()?)
            }
            "{" => ExprKind::Block(self.block()?),
            "if" => {
                self.advance();
                let pattern = if self.take("let") {
                    let pattern = self.pattern()?;
                    self.expect("=")?;
                    Some(pattern)
                } else {
                    None
                };
                let condition = self.expr(0)?;
                let yes = self.block()?;
                let no = if self.take("else") {
                    if self.word() == "if" {
                        vec![Stmt::Expr(self.atom()?)]
                    } else {
                        self.block()?
                    }
                } else {
                    vec![]
                };
                if let Some(pattern) = pattern {
                    ExprKind::Match(
                        Box::new(condition),
                        vec![
                            Arm {
                                pattern,
                                guard: None,
                                value: Expr {
                                    kind: ExprKind::Block(yes),
                                    span,
                                },
                            },
                            Arm {
                                pattern: Pattern::Any,
                                guard: None,
                                value: Expr {
                                    kind: ExprKind::Block(no),
                                    span,
                                },
                            },
                        ],
                    )
                } else {
                    ExprKind::If(Box::new(condition), yes, no)
                }
            }
            "match" => {
                self.advance();
                let value = self.expr(0)?;
                let arms = self.match_arms()?;
                ExprKind::Match(Box::new(value), arms)
            }
            _ => match self.kind() {
                TokenKind::Integer => {
                    let word = self.word().replace('_', "");
                    let (digits, radix) = match word.get(..2) {
                        Some("0x") => (&word[2..], 16),
                        Some("0o") => (&word[2..], 8),
                        Some("0b") => (&word[2..], 2),
                        _ => (&word[..], 10),
                    };
                    let signed;
                    let digits = if negative_integer {
                        signed = format!("-{digits}");
                        &signed
                    } else {
                        digits
                    };
                    let n = i64::from_str_radix(digits, radix)
                        .map_err(|_| self.error("invalid integer or value outside int range"))?;
                    self.advance();
                    ExprKind::Int(n)
                }
                TokenKind::Float => {
                    let n = self
                        .word()
                        .replace('_', "")
                        .parse::<f64>()
                        .ok()
                        .filter(|n| n.is_finite())
                        .ok_or_else(|| self.error("invalid float or value outside float range"))?;
                    self.advance();
                    ExprKind::Float(n)
                }
                TokenKind::Character => {
                    let word = self.advance();
                    let literal = &word[1..word.len() - 1];
                    let ch = match literal {
                        "\\n" => '\n',
                        "\\r" => '\r',
                        "\\t" => '\t',
                        "\\0" => '\0',
                        "\\'" => '\'',
                        "\\\\" => '\\',
                        x if x.chars().count() == 1 => x.chars().next().unwrap(),
                        _ => return Err(self.error("invalid character escape")),
                    };
                    ExprKind::String(ch.to_string())
                }
                TokenKind::String => self.string()?,
                TokenKind::Identifier => ExprKind::Name(self.ident()?),
                TokenKind::Unknown if self.word().starts_with('"') => {
                    return Err(self.error("unclosed string or interpolation"));
                }
                TokenKind::Unknown if self.word().starts_with("/*") => {
                    return Err(self.error("unclosed block comment"));
                }
                _ => return Err(self.error("expected expression")),
            },
        };
        Ok(Expr {
            kind,
            span: span.join(self.tokens[self.at - 1].span()),
        })
    }

    fn string(&mut self) -> Result<ExprKind, String> {
        let span = self.span();
        let mut offset = span.start() + 1;
        let end = span.end() - 1;
        let mut first = offset;
        let mut text = String::new();
        let mut parts = Vec::new();
        while offset < end {
            let ch = self.source[offset..end].chars().next().unwrap();
            offset += ch.len_utf8();
            match ch {
                '\\' => {
                    let escaped = self.source[offset..end]
                        .chars()
                        .next()
                        .ok_or_else(|| self.error("incomplete string escape"))?;
                    offset += escaped.len_utf8();
                    text.push(match escaped {
                        'n' => '\n',
                        'r' => '\r',
                        't' => '\t',
                        '0' => '\0',
                        '\\' | '"' | '{' | '}' => escaped,
                        _ => return Err(self.error(format!("unknown string escape \\{escaped}"))),
                    });
                }
                '{' => {
                    if !text.is_empty() {
                        parts.push(Expr {
                            kind: ExprKind::String(std::mem::take(&mut text)),
                            span: Span::new(first, offset - 1),
                        });
                    }
                    let mut lexer = Lexer::new(&self.source[offset..end]);
                    let mut depth = 0;
                    let close = loop {
                        let tok = lexer.next_token();
                        match tok.kind() {
                            TokenKind::EndOfFile => {
                                return Err(self.error("unclosed interpolation"));
                            }
                            TokenKind::LeftBrace => depth += 1,
                            TokenKind::RightBrace if depth == 0 => {
                                break offset + tok.span().start();
                            }
                            TokenKind::RightBrace => depth -= 1,
                            _ => {}
                        }
                    };
                    let mut nested = Parser::new(self.source, offset, close);
                    parts.push(nested.expr(0)?);
                    if nested.kind() != TokenKind::EndOfFile {
                        return Err(nested.error("unexpected token in interpolation"));
                    }
                    offset = close + 1;
                    first = offset;
                }
                _ => text.push(ch),
            }
        }
        self.advance();
        if parts.is_empty() {
            Ok(ExprKind::String(text))
        } else {
            if !text.is_empty() {
                parts.push(Expr {
                    kind: ExprKind::String(text),
                    span: Span::new(first, end),
                });
            }
            Ok(ExprKind::Interpolate(parts))
        }
    }

    fn enum_declaration(
        &mut self,
        program: &mut Program,
        span: Span,
        export: bool,
    ) -> Result<(), String> {
        let name = self.ident()?;
        let generics = self.generics()?;
        self.expect("{")?;
        let mut variants = Vec::new();
        while !self.take("}") {
            let variant = self.ident()?;
            let mut args = vec![];
            if self.take("(") {
                while !self.take(")") {
                    args.push(self.ty()?);
                    if !self.take(",") {
                        self.expect(")")?;
                        break;
                    }
                }
            }
            if variants.iter().any(|(v, _)| v == &variant) {
                return Err(self.error("duplicate enum variant"));
            }
            variants.push((variant, args));
            if !self.take(",") && self.word() != "}" {
                return Err(self.error("expected ',' between variants"));
            }
        }
        if name == "Result" {
            if generics.len() != 2
                || variants.len() != 2
                || variants[0] != ("Ok".into(), vec![Type::named(&generics[0].name)])
                || !matches!(variants[1].0.as_str(), "Error" | "Err")
                || variants[1].1 != [Type::named(&generics[1].name)]
            {
                return Err(self.error("invalid redeclaration of built-in Result"));
            }
            return Ok(());
        }
        if variants.is_empty() {
            return Err(self.error("an enum needs at least one variant"));
        }
        let base = Type::Named(
            name.clone(),
            generics.iter().map(|g| Type::named(&g.name)).collect(),
        );
        let declaration = Class {
            access: Default::default(),
            constructors: vec![],
            decorators: vec![],
            name: name.clone(),
            generics: generics.clone(),
            params: vec![],
            fields: vec![],
            bases: vec![],
            methods: vec![],
            interface: false,
            is_abstract: true,
            span,
        };
        program.classes.push(declaration.clone());
        if export {
            program.exports.push(name.clone());
        }
        let mut constructors = vec![];
        for (variant, types) in variants {
            let class_name = format!("$variant_{variant}");
            let params: Vec<_> = types
                .iter()
                .enumerate()
                .map(|(i, t)| Param {
                    variadic: false,
                    name: format!("value{i}"),
                    ty: t.clone(),
                    mutable: false,
                })
                .collect();
            let mut values: Vec<_> = params
                .iter()
                .map(|p| {
                    (
                        None,
                        Expr {
                            kind: ExprKind::Name(p.name.clone()),
                            span,
                        },
                    )
                })
                .collect();
            let (payload, ty) = if values.len() == 1 {
                (values.pop().unwrap().1, types[0].clone())
            } else {
                (
                    Expr {
                        kind: ExprKind::Tuple(values),
                        span,
                    },
                    Type::Tuple(types.into_iter().map(|t| (None, t)).collect()),
                )
            };
            program.classes.push(Class {
                access: Default::default(),
                constructors: vec![],
                decorators: vec![],
                name: class_name.clone(),
                params: vec![Param {
                    name: "$payload".into(),
                    ty,
                    mutable: false,
                    variadic: false,
                }],
                bases: vec![(base.clone(), vec![])],
                is_abstract: false,
                ..declaration.clone()
            });
            let call = Expr {
                kind: ExprKind::Call(
                    Box::new(Expr {
                        kind: ExprKind::Name(class_name.clone()),
                        span,
                    }),
                    generics.iter().map(|g| Type::named(&g.name)).collect(),
                    vec![(None, payload)],
                ),
                span,
            };
            program.functions.push(Function {
                name: variant.clone(),
                generics: generics.clone(),
                params,
                result: base.clone(),
                body: Some(vec![Stmt::Expr(call)]),
                is_override: false,
                is_static: false,
                span,
            });
            if export {
                program.exports.push(variant.clone());
            }
            constructors.push((variant, class_name));
        }
        program.enums.insert(name, constructors);
        Ok(())
    }

    fn record_values(&mut self) -> Result<Vec<(String, Expr)>, String> {
        self.items("}", false)?
            .into_iter()
            .map(|(label, value)| {
                Ok((
                    label.ok_or_else(|| self.error("record fields require names"))?,
                    value,
                ))
            })
            .collect()
    }

    fn match_arms(&mut self) -> Result<Vec<Arm>, String> {
        self.expect("{")?;
        let mut arms = Vec::new();
        while !self.take("}") {
            let previous_arrow = self.arm_arrow;
            let mut depth = 0isize;
            self.arm_arrow = (self.at..self.tokens.len()).find(|&i| {
                let s = self.tokens[i].span();
                match &self.source[s.start()..s.end()] {
                    "(" | "[" | "{" => depth += 1,
                    ")" | "]" | "}" => depth -= 1,
                    "=>" if depth == 0 => return true,
                    _ => {}
                }
                false
            });
            let pattern = self.pattern()?;
            let guard = if self.take("if") {
                Some(self.expr(0)?)
            } else {
                None
            };
            self.arm_arrow = previous_arrow;
            self.expect("=>")?;
            arms.push(Arm {
                pattern,
                guard,
                value: if self.take("return") {
                    let span = self.tokens[self.at - 1].span();
                    let value = if matches!(self.word(), "," | "}") {
                        None
                    } else {
                        Some(self.expr(0)?)
                    };
                    Expr {
                        kind: ExprKind::Block(vec![Stmt::Return(value)]),
                        span,
                    }
                } else {
                    self.expr(0)?
                },
            });
            self.take(",");
        }
        Ok(arms)
    }

    fn pattern(&mut self) -> Result<Pattern, String> {
        let mut choices = Vec::new();
        loop {
            let mut pat = self.pattern_atom()?;
            if self.take("as") {
                pat = Pattern::Alias(Box::new(pat), self.ident()?);
            }
            choices.push(pat);
            if !self.take("|") {
                break;
            }
        }
        Ok(if choices.len() == 1 {
            choices.pop().unwrap()
        } else {
            Pattern::Alternative(choices)
        })
    }

    fn pattern_atom(&mut self) -> Result<Pattern, String> {
        if self.take("_") {
            return Ok(Pattern::Any);
        }
        if self.take("[") {
            let mut head = vec![];
            let mut tail = vec![];
            let mut rest = None;
            while !self.take("]") {
                if self.take("...") || self.take("..") {
                    if rest.is_some() {
                        return Err(self.error("duplicate array rest pattern"));
                    }
                    rest = Some(Box::new(if matches!(self.word(), "," | "]") {
                        Pattern::Any
                    } else {
                        self.pattern()?
                    }));
                } else if rest.is_some() {
                    tail.push(self.pattern()?);
                } else {
                    head.push(self.pattern()?);
                }
                if !self.take(",") {
                    self.expect("]")?;
                    break;
                }
            }
            return Ok(Pattern::Array(head, rest, tail));
        }
        let name = if self.kind() == TokenKind::Identifier {
            let mut path = self.ident()?;
            while self.take(".") {
                path.push('.');
                path.push_str(&self.ident()?);
            }
            Some(path)
        } else {
            None
        };
        if self.take("{") {
            let mut fields = vec![];
            while !self.take("}") {
                if self.take("...") || self.take("..") {
                    self.take(",");
                    self.expect("}")?;
                    break;
                }
                let field = self.ident()?;
                let value = if self.take(":") {
                    self.pattern()?
                } else {
                    Pattern::Bind(field.clone())
                };
                fields.push((field, value));
                if !self.take(",") {
                    self.expect("}")?;
                    break;
                }
            }
            return Ok(Pattern::Record(name.as_deref().map(Type::named), fields));
        }
        if let Some(name) = name {
            if !self.take("(") {
                return Ok(Pattern::Bind(name));
            }
            let mut payload = vec![];
            while !self.take(")") {
                payload.push(self.pattern()?);
                if !self.take(",") {
                    self.expect(")")?;
                    break;
                }
            }
            return Ok(Pattern::Variant(
                name,
                Box::new(if payload.len() == 1 {
                    payload.pop().unwrap()
                } else {
                    Pattern::Payload(payload)
                }),
            ));
        }
        let start = self.atom()?;
        if matches!(self.word(), ".." | "..=") {
            let inclusive = self.advance() == "..=";
            if !inclusive
                && matches!(
                    self.word(),
                    "as" | "=>" | "if" | "," | "}" | "]" | "|" | "=" | ")"
                )
            {
                Ok(Pattern::OpenRange(start))
            } else {
                Ok(Pattern::Range(start, self.atom()?, inclusive))
            }
        } else {
            Ok(Pattern::Literal(start))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_roadmap_examples_as_written() {
        let roadmap = include_str!("../../spec/roadmap.md").replace("\r\n", "\n");
        let mut count = 0;
        for example in roadmap.split("```navi\n").skip(1) {
            let sample = example.split("```").next().unwrap();
            let source = if sample.starts_with("const ") {
                format!("func main() {{ {sample} }}")
            } else {
                sample.to_owned()
            };
            parse(&source).unwrap_or_else(|e| panic!("{e}\n{source}"));
            count += 1;
        }
        assert_eq!(count, 9);
    }

    #[test]
    fn distinguishes_nested_type_arguments_from_comparisons_and_shifts() {
        let p = parse(
            "func main() { let xs: List<List<int>>=create<List<int>>()\n a < b && c >> 2 == 3 }",
        )
        .unwrap();
        let body = p.functions[0].body.as_ref().unwrap();
        let Stmt::Bind(b) = &body[0] else { panic!() };
        assert!(
            matches!(b.value.as_ref().unwrap().kind, ExprKind::Call(_,ref args,_) if args.len()==1)
        );
        assert!(
            matches!(body[1],Stmt::Expr(Expr { kind:ExprKind::Binary(ref op,..),.. }) if op=="&&")
        );
    }

    #[test]
    fn preserves_utf8_and_expression_locations_in_interpolation() {
        let source = r#"func main() { "새{if true { "α" } else { "β" }}\n\{" }"#;
        let p = parse(source).unwrap();
        let Stmt::Expr(Expr {
            kind: ExprKind::Interpolate(parts),
            ..
        }) = &p.functions[0].body.as_ref().unwrap()[0]
        else {
            panic!()
        };
        assert!(matches!(parts[0].kind,ExprKind::String(ref s) if s=="새"));
        let span = parts[1].span;
        assert_eq!(
            &source[span.start()..span.end()],
            r#"if true { "α" } else { "β" }"#
        );
        assert!(matches!(parts[2].kind,ExprKind::String(ref s) if s=="\n{"));
        assert!(
            parse("func main() {\n \"새{1+}\" }")
                .unwrap_err()
                .starts_with("2:7:")
        );
    }

    #[test]
    fn flattens_nested_imports_and_preserves_export_visibility() {
        let p = parse("import { math.{add, sub as minus}, models.user }; export func f(){} export { f }; export x.y as z;").unwrap();
        assert_eq!(p.imports[0].path, ["math", "add"]);
        assert_eq!(p.imports[1].alias.as_deref(), Some("minus"));
        assert_eq!(p.imports[2].path, ["models", "user"]);
        assert!(p.imports[3].reexport);
        assert_eq!(p.exports, ["f", "f"]);
    }

    #[test]
    fn reports_unterminated_and_malformed_input() {
        for source in [
            "func main() { 0xG }",
            "func main() { 1e }",
            "func main() { \"abc }",
            "func main() { /* truncated",
            "func main() { match n { _ 42 } }",
            "class A(name: List<int) {}",
            "func main() { for x in xs {",
        ] {
            assert!(parse(source).is_err(), "{source}");
        }
    }
}
