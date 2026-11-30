use super::*;
use std::cell::RefCell;

pub(super) type CapturedBindings = BTreeMap<String, (Type, bool)>;

#[derive(Clone, Debug)]
pub(crate) struct Closure {
    pub(crate) captures: CapturedBindings,
}

#[derive(Clone, Default)]
pub(super) struct Inference {
    pub(super) next: usize,
    bindings: Vars,
    pub(super) operations: Vec<(String, Type, Type)>,
}

impl Inference {
    pub(super) fn variable(&mut self) -> Type {
        self.next += 1;
        Type::named(&format!("$lambda{}", self.next))
    }

    pub(super) fn resolve(&self, t: &Type, finish: bool) -> Type {
        match t {
            Type::Named(n, args) if n.starts_with("$lambda") && args.is_empty() => {
                match self.bindings.get(n) {
                    Some(t) => self.resolve(t, finish),
                    None if finish => Type::named("int"),
                    None => t.clone(),
                }
            }
            Type::Named(n, ts) => Type::Named(
                n.clone(),
                ts.iter().map(|t| self.resolve(t, finish)).collect(),
            ),
            Type::Array(v) => Type::Array(Box::new(self.resolve(v, finish))),
            Type::Optional(v) => Type::Optional(Box::new(self.resolve(v, finish))),
            Type::Record(fields) => Type::Record(
                fields
                    .iter()
                    .map(|(n, t)| (n.clone(), self.resolve(t, finish)))
                    .collect(),
            ),
            Type::Tuple(ts) => Type::Tuple(
                ts.iter()
                    .map(|(n, t)| (n.clone(), self.resolve(t, finish)))
                    .collect(),
            ),
        }
    }

    pub(super) fn constrain(&mut self, a: &Type, b: &Type) -> Checked<()> {
        let a = self.resolve(a, false);
        let b = self.resolve(b, false);
        if a == b {
            return Ok(());
        }
        match (&a, &b) {
            (Type::Named(n, _), t) if n.starts_with("$lambda") => {
                if t.contains(n) {
                    return Err("recursive inferred function type".into());
                }
                self.bindings.insert(n.clone(), t.clone());
            }
            (t, Type::Named(n, _)) if n.starts_with("$lambda") => {
                if t.contains(n) {
                    return Err("recursive inferred function type".into());
                }
                self.bindings.insert(n.clone(), t.clone());
            }
            (Type::Array(a), Type::Array(b)) | (Type::Optional(a), Type::Optional(b)) => {
                self.constrain(a, b)?
            }
            (Type::Named(n, a), Type::Named(m, b)) if n == m && a.len() == b.len() => {
                a.iter()
                    .zip(b)
                    .try_for_each(|(a, b)| self.constrain(a, b))?;
            }
            (Type::Tuple(a), Type::Tuple(b)) if a.len() == b.len() => {
                a.iter()
                    .zip(b)
                    .try_for_each(|((_, a), (_, b))| self.constrain(a, b))?;
            }
            _ => {}
        }
        Ok(())
    }
}

impl Scope {
    pub(super) fn capture(&self, name: &str) {
        let Some((ty, mutable)) = self.locals.get(name) else {
            return;
        };
        let depth = self.origins.get(name).map_or(0, |(d, _)| *d);
        let ty = if !*mutable
            && self
                .origins
                .get(name)
                .is_some_and(|(_, id)| self.non_nil.contains(id))
            && let Type::Optional(inner) = ty
        {
            inner.as_ref()
        } else {
            ty
        };
        for captures in self.capture_stack.iter().skip(depth) {
            captures
                .borrow_mut()
                .insert(name.to_owned(), (ty.clone(), *mutable));
        }
    }
}

impl Checker<'_> {
    pub(super) fn lambda(
        &mut self,
        e: &Expr,
        params: &[(String, Option<Type>)],
        result: Option<&Type>,
        body: &Block,
        scope: &Scope,
        hint: Option<&Type>,
    ) -> Checked<Type> {
        let hinted = match hint {
            Some(Type::Named(name, ts)) if matches!(name.as_str(), "$func" | "$varfunc") => {
                Some(ts.as_slice())
            }
            _ => None,
        };
        if hinted.is_some_and(|ts| ts.len() != params.len() + 1) {
            return Err("lambda parameter count differs from expected function type".into());
        }
        let mut inner = scope.clone();
        inner.loop_edges = None;
        inner.unreachable = false;
        inner.constructing = false;
        let captures = std::rc::Rc::new(RefCell::new(BTreeMap::new()));
        inner.capture_stack.push(captures.clone());
        let mut signature = Vec::new();
        let mut names = HashSet::new();
        for (i, (name, annotation)) in params.iter().enumerate() {
            if !names.insert(name) || matches!(name.as_str(), "this" | "super") {
                return Err(format!("invalid or duplicate lambda parameter '{name}'"));
            }
            let t = annotation
                .as_ref()
                .or_else(|| hinted.map(|ts| &ts[i]))
                .cloned()
                .unwrap_or_else(|| self.inference.borrow_mut().variable());
            if let Some(annotation) = annotation {
                self.validate_value(annotation, scope)?;
            }
            if let Some(ts) = hinted {
                self.expect(&ts[i], &t, scope)?;
            }
            inner.locals.insert(name.clone(), (t.clone(), false));
            inner.origins.insert(
                name.clone(),
                (inner.capture_stack.len(), name as *const _ as usize),
            );
            signature.push(t);
        }
        if let Some(t) = result {
            self.validate(t, scope)?;
        }
        let expected = result
            .or_else(|| hinted.and_then(|ts| ts.last()))
            .cloned()
            .unwrap_or_else(|| self.inference.borrow_mut().variable());
        inner.result = Some(expected.clone());
        let actual = self.block(body, &mut inner, Some(&expected))?;
        if !actual.is("$never") && !expected.is("void") {
            self.expect(&expected, &actual, scope)?;
        }
        let signature_result = self.inference.borrow().resolve(&expected, false);
        signature.push(signature_result);
        let captures = captures.borrow().clone();
        for (name, (_, mutable)) in &captures {
            if *mutable && let Some((_, id)) = scope.origins.get(name) {
                self.boxed.to_mut().insert(*id);
            }
        }
        self.closures
            .insert(e as *const _ as usize, Closure { captures });
        let kind = if matches!(hint,Some(Type::Named(n,_)) if n=="$varfunc") {
            "$varfunc"
        } else {
            "$func"
        };
        Ok(Type::Named(kind.into(), signature))
    }

    pub(super) fn closure_call(
        &mut self,
        e: &Expr,
        callee: &Expr,
        site: Arguments<'_>,
        scope: &mut Scope,
    ) -> Checked<Type> {
        if !site.types.is_empty() || site.values.iter().any(|(name, _)| name.is_some()) {
            return Err("function values take positional arguments".into());
        }
        let mut ty = self.expression(callee, scope, None)?;
        if matches!(&ty,Type::Named(n,_) if n.starts_with("$lambda")) {
            let mut inference = self.inference.borrow_mut();
            let mut signature: Vec<_> = site.values.iter().map(|_| inference.variable()).collect();
            signature.push(
                site.expected
                    .cloned()
                    .unwrap_or_else(|| inference.variable()),
            );
            let function = Type::Named("$func".into(), signature);
            inference.constrain(&ty, &function)?;
            ty = function;
        }
        let Type::Named(name, parts) = ty else {
            return Err("expected a function value".into());
        };
        if name != "$func" && name != "$varfunc" {
            return Err(format!("expected a function, found {name}"));
        }
        let (result, params) = parts.split_last().unwrap();
        if name == "$varfunc"
            || site
                .values
                .iter()
                .any(|(_, v)| matches!(v.kind, ExprKind::Spread(_)))
        {
            let parameters: Vec<_> = params
                .iter()
                .enumerate()
                .map(|(i, ty)| Param {
                    name: format!("arg{i}"),
                    ty: ty.clone(),
                    mutable: false,
                    variadic: name == "$varfunc" && i + 1 == params.len(),
                })
                .collect();
            let (order, ret, _) =
                self.arguments(&parameters, result, &[], Vars::new(), site, scope)?;
            self.calls.insert(
                e as *const _ as usize,
                Call {
                    target: Target::Closure,
                    order,
                },
            );
            return Ok(ret);
        }
        let curried = matches!(e.kind, ExprKind::PipeCall(..))
            && site.values.len() == params.len() + 1
            && matches!(result, Type::Named(n,ts) if n=="$func" && ts.len()==2);
        if site.values.len() != params.len() && !curried {
            return Err(format!(
                "function expects {} arguments, found {}",
                params.len(),
                site.values.len()
            ));
        }
        let skip = usize::from(curried);
        for ((_, arg), ty) in site.values[skip..].iter().zip(params) {
            let actual = self.expression(arg, scope, Some(ty))?;
            self.expect(ty, &actual, scope)?;
        }
        let ret = if curried {
            let Type::Named(_, ts) = result else {
                unreachable!()
            };
            let actual = self.expression(&site.values[0].1, scope, Some(&ts[0]))?;
            self.expect(&ts[0], &actual, scope)?;
            ts[1].clone()
        } else {
            result.clone()
        };
        self.calls.insert(
            e as *const _ as usize,
            Call {
                target: if curried {
                    Target::Curried(Box::new(Target::Closure))
                } else {
                    Target::Closure
                },
                order: (0..site.values.len()).collect(),
            },
        );
        Ok(self.inference.borrow().resolve(&ret, false))
    }
}

impl Checker<'_> {
    pub(super) fn collection_call(
        &mut self,
        e: &Expr,
        name: &str,
        receiver: Option<&Type>,
        site: Arguments<'_>,
        scope: &mut Scope,
    ) -> Checked<Type> {
        let args = site.values;
        if !site.types.is_empty() || args.iter().any(|(n, _)| n.is_some()) {
            return Err(format!("{name} takes positional arguments"));
        }
        let offset = usize::from(receiver.is_none());
        let arity = match name {
            "sum" => 0,
            "reduce" => 2,
            _ => 1,
        };
        if args.len() != offset + arity {
            return Err(format!("{name} expects {} arguments", offset + arity));
        }
        let array = match receiver {
            Some(receiver) => receiver.clone(),
            None => self.expression(&args[0].1, scope, None)?,
        };
        let element = self
            .element(&array)
            .ok_or_else(|| format!("{name} requires an array"))?
            .clone();
        let ret = if name == "sum" {
            if element.numeric().is_none() {
                return Err("sum requires numeric items".into());
            }
            element
        } else {
            let mut params = Vec::new();
            let seed = if name == "reduce" {
                let t = self.expression(&args[offset + 1].1, scope, site.expected)?;
                params.push(t.clone());
                Some(t)
            } else {
                None
            };
            params.push(element.clone());
            let ret = match name {
                "filter" => Type::named("bool"),
                "forEach" => Type::named("void"),
                "reduce" => seed.unwrap(),
                _ => site
                    .expected
                    .and_then(|t| self.element(t))
                    .cloned()
                    .unwrap_or_else(|| self.inference.borrow_mut().variable()),
            };
            params.push(ret.clone());
            let callback = Type::Named("$func".into(), params);
            let actual = self.expression(&args[offset].1, scope, Some(&callback))?;
            self.inference.borrow_mut().constrain(&callback, &actual)?;
            self.expect(&callback, &actual, scope)?;
            match name {
                "map" => {
                    let result = self.inference.borrow().resolve(&ret, false);
                    if result.is("void") {
                        return Err("map callback must return a value".into());
                    }
                    Type::Array(Box::new(result))
                }
                "filter" => Type::Array(Box::new(element)),
                _ => ret,
            }
        };
        let runtime = match (name, ret.numeric()) {
            ("sum", Some(Numeric::Float(32))) => "Array.sumF32".into(),
            ("sum", Some(Numeric::Float(_))) => "Array.sumFloat".into(),
            _ => format!("Array.{name}"),
        };
        self.calls.insert(
            e as *const _ as usize,
            Call {
                target: Target::Builtin(runtime),
                order: (0..args.len()).collect(),
            },
        );
        Ok(ret)
    }
}

impl Checker<'_> {
    /// A spread of dynamic length must be valid at every formal position it can occupy.
    pub(super) fn spread_arguments(
        &mut self,
        params: &[Param],
        result: &Type,
        generics: &[Generic],
        mut vars: Vars,
        site: Arguments<'_>,
        scope: &mut Scope,
    ) -> Checked<(Vec<usize>, Type, Vec<Type>)> {
        if site.values.iter().any(|(label, _)| label.is_some()) {
            return Err("spread arguments must be positional".into());
        }
        let variadic = params.last().is_some_and(|p| p.variadic);
        let fixed = params.len() - usize::from(variadic);
        let ordinary = site
            .values
            .iter()
            .filter(|(_, v)| !matches!(v.kind, ExprKind::Spread(_)))
            .count();
        if !variadic && ordinary > fixed {
            return Err("too many arguments before spreading".into());
        }
        if !site.types.is_empty() && site.types.len() != generics.len() {
            return Err("incorrect type argument count".into());
        }
        for (g, t) in generics.iter().zip(site.types) {
            self.validate_value(t, scope)?;
            vars.insert(g.name.clone(), t.clone());
        }
        let mut before = 0;
        let mut variable_prefix = false;
        let mut checks = Vec::new();
        for (i, (_, arg)) in site.values.iter().enumerate() {
            let spread = matches!(arg.kind, ExprKind::Spread(_));
            let remaining = ordinary - before - usize::from(!spread);
            let variable_suffix = site.values[i + 1..]
                .iter()
                .any(|(_, v)| matches!(v.kind, ExprKind::Spread(_)));
            let min = if !variadic && !variable_suffix && !spread {
                fixed - remaining - 1
            } else {
                before.min(fixed)
            };
            let end = if !variable_prefix && !spread {
                min + 1
            } else if variadic {
                fixed + 1
            } else {
                fixed - remaining
            };
            let possible: Vec<_> = (min..end.min(params.len()))
                .map(|j| {
                    let p = &params[j];
                    if p.variadic {
                        self.element(&p.ty).unwrap()
                    } else {
                        &p.ty
                    }
                })
                .collect();
            let hinted = possible.first().map(|t| t.substitute(&vars)).filter(|t| {
                possible.iter().all(|p| p.substitute(&vars) == *t)
                    && !generics.iter().any(|g| t.contains(&g.name))
            });
            let expected = if spread {
                hinted.map(|t| Type::Array(Box::new(t)))
            } else {
                hinted
            };
            let ty = match self.expression(arg, scope, expected.as_ref()) {
                Err(_)
                    if site.types.is_empty()
                        && possible
                            .iter()
                            .any(|p| generics.iter().any(|g| p.is(&g.name)))
                        && (matches!(arg.kind, ExprKind::Int(_))
                            || matches!(&arg.kind, ExprKind::Unary(op, v) if op == "-" && matches!(v.kind,ExprKind::Int(_)))) =>
                {
                    self.expression(arg, scope, None)?
                }
                result => result?,
            };
            let ty = if spread {
                self.element(&ty).ok_or("spread requires an array")?.clone()
            } else {
                ty
            };
            if ty.is("void") {
                return Err("void cannot be passed as an argument".into());
            }
            for (slot, parameter) in (min..).zip(possible) {
                if site.types.is_empty() {
                    self.infer(parameter, &ty, generics, &mut vars, scope, true);
                }
                checks.push((i, slot, parameter, ty.clone()));
            }
            if spread {
                variable_prefix = true;
            } else {
                before += 1;
            }
        }
        if let Some(expected) = site.expected {
            self.infer(result, expected, generics, &mut vars, scope, false);
        }
        self.constraints(generics, &vars, scope)?;
        let mut widths = vec![None; params.len()];
        for (i, slot, formal, actual) in checks {
            let formal = formal.substitute(&vars);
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
                widths[slot] = Some(to);
            } else {
                self.expect(&formal, &actual, scope)?;
                let arg = &site.values[i].1;
                let already = self
                    .implicit_shapes
                    .get(&(arg as *const _ as usize))
                    .and_then(|ty| {
                        if matches!(arg.kind, ExprKind::Spread(_)) {
                            ty.items()
                        } else {
                            Some(ty)
                        }
                    });
                if actual != formal
                    && !actual.is("nil")
                    && already != Some(&formal)
                    && (matches!(dest, Type::Record(_) | Type::Tuple(_))
                        || matches!(dest, Type::Named(n,_) if n=="Result"))
                {
                    self.spread_shapes
                        .entry(site.call)
                        .or_default()
                        .push((i, slot, formal));
                }
            }
        }
        if widths.iter().any(Option::is_some) {
            self.spread_widths.insert(site.call, widths);
        }
        Ok((
            vec![EXPAND, fixed, usize::from(variadic)],
            result.substitute(&vars),
            generics.iter().map(|g| vars[&g.name].clone()).collect(),
        ))
    }
}

impl Checker<'_> {
    pub(super) fn method_value(
        &mut self,
        e: &Expr,
        recv: &Type,
        name: &str,
        scope: &Scope,
        static_method: bool,
        hint: Option<&Type>,
    ) -> Checked<Type> {
        let (class, instantiated) = self
            .receiver(recv, scope, name, true)
            .ok_or_else(|| format!("{} has no method '{name}'", recv.label()))?;
        let owner = self.classes[&class.name].methods[name].clone();
        self.member_access(&owner, name, scope)?;
        let method = self.declarations[owner.as_str()]
            .methods
            .iter()
            .find(|f| f.name == name)
            .unwrap();
        if method.is_static != static_method {
            return Err(format!("invalid static or instance access to '{name}'"));
        }
        let mut vars = if static_method {
            Vars::new()
        } else {
            self.vars_for(&instantiated, &owner)
        };
        let mut signature = method
            .params
            .iter()
            .map(|p| p.ty.clone())
            .collect::<Vec<_>>();
        signature.push(method.result.clone());
        let function_type = if method.params.last().is_some_and(|p| p.variadic)
            && !matches!(hint,Some(Type::Named(n,_)) if n=="$func")
        {
            "$varfunc"
        } else {
            "$func"
        };
        let mut ty = Type::Named(function_type.into(), signature).substitute(&vars);
        if !method.generics.is_empty() {
            let expected = hint.ok_or("generic method value requires a function type")?;
            self.infer(&ty, expected, &method.generics, &mut vars, scope, false);
            self.constraints(&method.generics, &vars, scope)?;
            self.reified.insert(
                e as *const _ as usize,
                method
                    .generics
                    .iter()
                    .map(|g| vars[&g.name].clone())
                    .collect(),
            );
            ty = ty.substitute(&vars);
        }
        self.bound_methods.insert(
            e as *const _ as usize,
            if static_method {
                Target::DirectMethod(owner, name.to_owned())
            } else {
                Target::Method(name.to_owned())
            },
        );
        Ok(ty)
    }
}
