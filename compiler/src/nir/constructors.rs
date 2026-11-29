use super::*;

impl<'a> Checker<'a> {
    pub(super) fn member_access(&self, owner: &str, member: &str, scope: &Scope) -> Checked<()> {
        let visibility = self.declarations[owner]
            .access
            .get(member)
            .copied()
            .unwrap_or_default();
        let allowed = match visibility {
            Visibility::Public => true,
            Visibility::Private => matches!(&scope.owner,Some(Type::Named(n,_)) if n==owner),
            Visibility::Protected => scope.owner.as_ref().is_some_and(|t| {
                self.ancestors(t)
                    .iter()
                    .any(|b| matches!(b,Type::Named(n,_) if n==owner))
            }),
        };
        if allowed {
            Ok(())
        } else {
            Err(format!(
                "{visibility:?} member '{owner}.{member}' is inaccessible"
            ))
        }
    }

    pub(super) fn check_constructor(
        &mut self,
        c: &Class,
        ctor: &Constructor,
        outer: &Scope,
    ) -> Checked<()> {
        let mut scope = outer.clone();
        scope.locals.clear();
        scope.constructing = true;
        let this = self.class_type(c);
        scope.locals.insert("this".into(), (this.clone(), false));
        for p in &ctor.params {
            self.validate_value(&p.ty, &scope)?;
            scope
                .origins
                .insert(p.name.clone(), (0, p as *const _ as usize));
            if p.name == "super"
                || scope
                    .locals
                    .insert(p.name.clone(), (p.ty.clone(), p.mutable))
                    .is_some()
            {
                return Err(format!(
                    "invalid or duplicate constructor parameter '{}'",
                    p.name
                ));
            }
        }
        scope.initialized_fields = Some(HashSet::new());
        let parent = c.bases.iter().find(
            |(t, _)| matches!(t,Type::Named(n,_) if !self.declarations[n.as_str()].interface),
        );
        if let Some((Type::Named(n, _), args)) = parent {
            let args = ctor.base.as_ref().unwrap_or(args);
            let params = &self.declarations[n.as_str()].params;
            if args.len() != params.len() {
                return Err(format!(
                    "base constructor '{n}' expects {} arguments",
                    params.len()
                ));
            }
            let vars = self.vars_for(&this, n);
            for (e, p) in args.iter().zip(params) {
                let t = p.ty.substitute(&vars);
                let value = self.expression(e, &mut scope, Some(&t))?;
                self.expect(&t, &value, &scope)?;
            }
        } else if ctor.base.is_some() {
            return Err("super initialization requires a base class".into());
        }
        let mut required: HashSet<_> = c
            .params
            .iter()
            .filter(|p| {
                !matches!(p.ty, Type::Optional(_) | Type::Array(_))
                    && self.classes[&c.name]
                        .fields
                        .iter()
                        .any(|f| f.owner == c.name && f.name == p.name)
                    && !ctor.params.iter().any(|q| q.name == p.name && q.ty == p.ty)
            })
            .map(|p| p.name.clone())
            .collect();
        let mut body = ctor.body.as_slice();
        while !required.is_empty() {
            let Some((
                Stmt::Expr(Expr {
                    kind: ExprKind::Binary(op, l, r),
                    ..
                }),
                rest,
            )) = body.split_first()
            else {
                return Err(format!(
                    "constructor must initialize fields {required:?} before executing statements"
                ));
            };
            let ExprKind::Member(owner, MemberAccess::Instance(name)) = &l.kind else {
                return Err("constructor must initialize its required fields first".into());
            };
            if op != "=" || !matches!(&owner.kind,ExprKind::Name(n) if n=="this") {
                return Err("expected field initialization".into());
            }
            let (field_ty, _) = self.field_type(l, &this, name, &scope)?;
            self.types
                .insert(owner.as_ref() as *const _ as usize, this.clone());
            self.types
                .insert(l.as_ref() as *const _ as usize, field_ty.clone());
            scope.initialized_fields = Some(
                self.classes[&c.name]
                    .fields
                    .iter()
                    .filter(|f| {
                        (f.owner != c.name || c.params.iter().any(|p| p.name == f.name))
                            && !required.contains(&f.name)
                    })
                    .map(|f| f.name.clone())
                    .collect(),
            );
            let rhs = self.expression(r, &mut scope, Some(&field_ty))?;
            self.expect(&field_ty, &rhs, &scope)?;
            if let Stmt::Expr(e) = &body[0] {
                self.types.insert(e as *const _ as usize, field_ty);
            }
            required.remove(name);
            body = rest;
        }
        self.initialized_prefix
            .insert(ctor as *const _ as usize, ctor.body.len() - body.len());
        scope.initialized_fields = None;
        self.block(body, &mut scope, None)?;
        Ok(())
    }

    pub(super) fn choose_constructor(
        &mut self,
        c: &'a Class,
        site: Arguments<'_>,
        scope: &mut Scope,
    ) -> Checked<(Target, Vec<usize>, Type)> {
        let mut last_error = None;
        for (index, params) in c
            .constructors
            .iter()
            .enumerate()
            .map(|(i, k)| (Some(i), k.params.as_slice()))
            .chain(std::iter::once((None, c.params.as_slice())))
        {
            if params.last().is_some_and(|p| p.variadic)
                || site
                    .values
                    .iter()
                    .any(|(_, e)| matches!(e.kind, ExprKind::Spread(_)))
            {
                match self.arguments(
                    params,
                    &self.class_type(c),
                    &c.generics,
                    Vars::new(),
                    site,
                    scope,
                ) {
                    Ok((order, t, _)) => {
                        return Ok((
                            index.map_or_else(
                                || Target::Constructor(c.name.clone()),
                                |i| Target::Secondary(c.name.clone(), i),
                            ),
                            order,
                            t,
                        ));
                    }
                    Err(err) => {
                        last_error = Some(err);
                        continue;
                    }
                }
            }
            let mut supplied = vec![false; params.len()];
            for (i, (label, _)) in site.values.iter().enumerate() {
                let position = label
                    .as_ref()
                    .map_or(Some(i), |n| params.iter().position(|p| &p.name == n));
                if let Some(j) = position
                    && j < params.len()
                {
                    supplied[j] = true;
                }
            }
            let omissions = params.iter().enumerate().filter(|(i, _)| !supplied[*i]);
            if omissions
                .clone()
                .any(|(_, p)| !matches!(p.ty, Type::Optional(_) | Type::Array(_)))
            {
                continue;
            }
            let actual: Vec<_> = params
                .iter()
                .zip(&supplied)
                .filter(|(_, present)| **present)
                .map(|(p, _)| p.clone())
                .collect();
            match self.arguments(
                &actual,
                &self.class_type(c),
                &c.generics,
                Vars::new(),
                site,
                scope,
            ) {
                Ok((order, t, _)) => {
                    let mut args = order.into_iter();
                    let order = params
                        .iter()
                        .zip(&supplied)
                        .map(|(p, present)| {
                            if *present {
                                args.next().unwrap()
                            } else if matches!(p.ty, Type::Array(_)) {
                                DEFAULT_ARRAY
                            } else {
                                DEFAULT_NIL
                            }
                        })
                        .collect();
                    return Ok((
                        index.map_or_else(
                            || Target::Constructor(c.name.clone()),
                            |i| Target::Secondary(c.name.clone(), i),
                        ),
                        order,
                        t,
                    ));
                }
                Err(e) => last_error = Some(e),
            }
        }
        Err(last_error
            .unwrap_or_else(|| format!("constructor '{}' expects its required arguments", c.name)))
    }
}
