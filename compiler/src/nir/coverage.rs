use super::*;

static ANY: Pattern = Pattern::Any;

impl Checker<'_> {
    pub(super) fn covered(&self, ty: &Type, patterns: &[&Pattern]) -> bool {
        self.covered_product(
            std::slice::from_ref(ty),
            patterns.iter().map(|p| vec![*p]).collect(),
        )
    }

    // Specialize a pattern matrix one subject at a time. Rows stay intact so
    // that constraints on different payloads or record fields remain correlated.
    fn covered_product<'p>(&self, domains: &[Type], input: Vec<Vec<&'p Pattern>>) -> bool {
        let Some((ty, tail)) = domains.split_first() else {
            return !input.is_empty();
        };
        if input.is_empty() {
            return ty.is("$never");
        }
        if input.iter().any(|r| {
            r.iter()
                .all(|p| matches!(p, Pattern::Any | Pattern::Bind(_)))
        }) {
            return true;
        }
        let mut rows = Vec::new();
        let mut pending = input;
        while let Some(mut row) = pending.pop() {
            match row[0] {
                Pattern::Alternative(choices) => {
                    for choice in choices {
                        row[0] = choice;
                        pending.push(row.clone());
                    }
                }
                Pattern::Alias(inner, _) => {
                    row[0] = inner;
                    pending.push(row);
                }
                Pattern::Bind(_) => {
                    row[0] = &ANY;
                    rows.push(row);
                }
                _ => rows.push(row),
            }
        }
        let defaults = rows
            .iter()
            .filter(|r| matches!(r[0], Pattern::Any))
            .map(|r| r[1..].to_vec())
            .collect::<Vec<_>>();
        if defaults.len() == rows.len() {
            return self.covered_product(tail, defaults);
        }
        if !defaults.is_empty() && self.covered_product(tail, defaults) {
            return true;
        }
        let specialize =
            |mut types: Vec<Type>, project: &dyn Fn(&'p Pattern) -> Option<Vec<&'p Pattern>>| {
                let mut specialized = Vec::new();
                for row in &rows {
                    let mut fields = if matches!(row[0], Pattern::Any) {
                        vec![&ANY; types.len()]
                    } else if let Some(fields) = project(row[0]) {
                        fields
                    } else {
                        continue;
                    };
                    fields.extend_from_slice(&row[1..]);
                    specialized.push(fields);
                }
                types.extend_from_slice(tail);
                self.covered_product(&types, specialized)
            };
        if let Some(item) = self.element(ty) {
            // Nested rest patterns constrain the same slice and can be
            // flattened into its prefix, suffix and list of loose elements.
            let mut shapes = Vec::new();
            for row in &rows {
                let mut pending = vec![(vec![], Some(row[0]), vec![])];
                while let Some((head, rest, suffix)) = pending.pop() {
                    match rest {
                        Some(Pattern::Array(prefix, middle, postfix)) => {
                            let mut prefix_items = head;
                            prefix_items.extend(prefix);
                            let mut suffix_items = postfix.iter().collect::<Vec<_>>();
                            suffix_items.extend(suffix);
                            pending.push((prefix_items, middle.as_deref(), suffix_items));
                        }
                        Some(Pattern::Alternative(choices)) => pending.extend(
                            choices
                                .iter()
                                .map(|p| (head.clone(), Some(p), suffix.clone())),
                        ),
                        Some(Pattern::Alias(p, _)) => pending.push((head, Some(p), suffix)),
                        Some(Pattern::Any | Pattern::Bind(_)) | None => {
                            shapes.push((head, rest.is_some(), suffix, &row[1..]))
                        }
                        _ => {}
                    }
                }
            }
            let max_head = shapes.iter().map(|(h, _, _, _)| h.len()).max().unwrap_or(0);
            let max_tail = shapes.iter().map(|(_, _, t, _)| t.len()).max().unwrap_or(0);
            let max_exact = shapes
                .iter()
                .filter(|(_, rest, _, _)| !*rest)
                .map(|(h, _, t, _)| h.len() + t.len())
                .max()
                .unwrap_or(0);
            if !shapes.iter().any(|(_, rest, _, _)| *rest) {
                return false;
            }
            // Beyond the last exact length and prefix/suffix overlap, all
            // larger lengths have the same unconstrained middle positions.
            return (0..=(max_head + max_tail).max(max_exact + 1)).all(|len| {
                let matching = shapes
                    .iter()
                    .filter_map(|(h, rest, t, remaining)| {
                        let need = h.len() + t.len();
                        if len < need || !rest && len != need {
                            return None;
                        }
                        let mut parts = h.clone();
                        parts.resize(len - t.len(), &ANY);
                        parts.extend_from_slice(t);
                        parts.extend_from_slice(remaining);
                        Some(parts)
                    })
                    .collect();
                let mut types = vec![item.clone(); len];
                types.extend_from_slice(tail);
                self.covered_product(&types, matching)
            });
        }
        match ty {
            Type::Optional(inner) => {
                let mut present = inner.as_ref();
                while let Type::Optional(next) = present {
                    present = next;
                }
                specialize(vec![], &|p| {
                    matches!(
                        p,
                        Pattern::Literal(Expr {
                            kind: ExprKind::Nil,
                            ..
                        })
                    )
                    .then(Vec::new)
                }) && specialize(vec![present.clone()], &|p| {
                    (!matches!(
                        p,
                        Pattern::Literal(Expr {
                            kind: ExprKind::Nil,
                            ..
                        })
                    ))
                    .then_some(vec![p])
                })
            }
            Type::Tuple(fields) => specialize(
                fields.iter().map(|(_, t)| t.clone()).collect(),
                &|p| match p {
                    Pattern::Payload(parts) => Some(parts.iter().collect()),
                    _ => None,
                },
            ),
            Type::Named(n, _) if n == "bool" => [true, false].iter().all(|b| {
                specialize(vec![], &|p| {
                    matches!(p,Pattern::Literal(Expr{kind:ExprKind::Bool(x),..}) if x==b)
                        .then(Vec::new)
                })
            }),
            Type::Named(n, _) if n == "nil" => specialize(vec![], &|p| {
                matches!(
                    p,
                    Pattern::Literal(Expr {
                        kind: ExprKind::Nil,
                        ..
                    })
                )
                .then(Vec::new)
            }),
            Type::Named(n, ts) if n == "Result" => ts.iter().enumerate().all(|(index, t)| {
                specialize(vec![t.clone()], &|p| match p {
                    Pattern::Variant(n, part) if usize::from(n != "Ok") == index => {
                        Some(vec![part])
                    }
                    _ => None,
                })
            }),
            Type::Named(n, ts) if self.enums.contains_key(n) => {
                self.enums[n].iter().all(|(tag, name)| {
                    let c = self.declarations[name.as_str()];
                    let vars = c
                        .generics
                        .iter()
                        .zip(ts)
                        .map(|(g, t)| (g.name.clone(), t.clone()))
                        .collect();
                    specialize(vec![c.params[0].ty.substitute(&vars)], &|p| match p {
                        Pattern::Variant(n, part) if n == tag => Some(vec![part]),
                        _ => None,
                    })
                })
            }
            _ if matches!(ty.numeric(), Some(Numeric::Signed(_))) => {
                let Some(Numeric::Signed(bits)) = ty.numeric() else {
                    unreachable!()
                };
                let maximum = 1i128 << (bits - 1);
                let interval = |p: &Pattern| match p {
                    Pattern::Literal(x) => Self::pattern_int(x).map(|n| (n as i128, n as i128 + 1)),
                    Pattern::OpenRange(x) => Some((Self::pattern_int(x)? as i128, maximum)),
                    Pattern::Range(x, y, inclusive) => Some((
                        Self::pattern_int(x)? as i128,
                        Self::pattern_int(y)? as i128 + i128::from(*inclusive),
                    )),
                    _ => None,
                };
                let mut starts = vec![-maximum];
                for r in &rows {
                    if let Some((a, b)) = interval(r[0]) {
                        starts.push(a);
                        if b < maximum {
                            starts.push(b);
                        }
                    }
                }
                starts.sort_unstable();
                starts.dedup();
                starts.into_iter().all(|n| {
                    specialize(vec![], &|p| {
                        interval(p)
                            .is_some_and(|(a, b)| a <= n && n < b)
                            .then(Vec::new)
                    })
                })
            }
            Type::Named(_, _) | Type::Record(_)
                if rows.iter().any(|r| matches!(r[0], Pattern::Record(..))) =>
            {
                let applicable = |named: &Option<Type>| {
                    named
                        .as_ref()
                        .is_none_or(|n| self.accepts(n, ty, &Scope::default(), false))
                };
                let mut fields = std::collections::BTreeSet::new();
                for r in &rows {
                    if let Pattern::Record(t, parts) = r[0]
                        && applicable(t)
                    {
                        fields.extend(parts.iter().map(|(n, _)| n));
                    }
                }
                let types = fields
                    .iter()
                    .map(|n| {
                        self.structural_field(ty, n)
                            .unwrap_or_else(|| Type::named("nil"))
                    })
                    .collect();
                specialize(types, &|p| match p {
                    Pattern::Record(t, parts) if applicable(t) => Some(
                        fields
                            .iter()
                            .map(|n| parts.iter().find(|(k, _)| k == *n).map_or(&ANY, |(_, p)| p))
                            .collect(),
                    ),
                    _ => None,
                })
            }
            _ => false,
        }
    }
}
