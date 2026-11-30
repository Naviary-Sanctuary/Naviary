use super::*;

impl Symbols<'_> {
    /// Emit the canonical token for a type expression in the caller's generic scope.
    pub(super) fn type_token(&self, ty: &Type, vars: &BTreeMap<String, String>) -> String {
        if let Type::Named(n, args) = ty
            && args.is_empty()
            && let Some(value) = vars.get(n)
        {
            return value.clone();
        }
        let (head, children): (String, Vec<&Type>) = match ty {
            Type::Named(_, _) if ty.numeric().is_some() => {
                (format!("number/{:?}", ty.numeric().unwrap()), vec![])
            }
            Type::Named(n, ts) if n == "List" && !self.classes.contains_key("List") => {
                ("array".into(), ts.iter().collect())
            }
            Type::Named(n, ts) => (format!("named/{n}"), ts.iter().collect()),
            Type::Array(t) => ("array".into(), vec![t]),
            Type::Optional(t) => ("optional".into(), vec![t]),
            Type::Record(fields) => (
                format!("record/{:?}", fields.keys().collect::<Vec<_>>()),
                fields.values().collect(),
            ),
            Type::Tuple(items) => (
                format!(
                    "tuple/{:?}",
                    items.iter().map(|(n, _)| n).collect::<Vec<_>>()
                ),
                items.iter().map(|(_, t)| t).collect(),
            ),
        };
        let id = {
            let mut heads = self.type_heads.borrow_mut();
            let next = heads.len() + 1;
            *heads.entry(head).or_insert(next)
        };
        if let Type::Record(fields) = ty {
            self.record_heads
                .borrow_mut()
                .entry(id)
                .or_insert_with(|| fields.keys().cloned().collect());
            if fields.is_empty() {
                return format!("na_type_token({id},NULL,0)");
            }
        }
        if let Type::Tuple(items) = ty {
            self.tuple_heads
                .borrow_mut()
                .entry(id)
                .or_insert_with(|| items.iter().map(|(name, _)| name.clone()).collect());
        }
        if children.is_empty() {
            return format!("na_int(-{id})");
        }
        let args = children
            .iter()
            .map(|t| self.type_token(t, vars))
            .collect::<Vec<_>>();
        format!(
            "na_type_token({id},(NaValue[]){{{}}},{})",
            args.join(","),
            args.len()
        )
    }

    /// Project a concrete receiver's type arguments along its declared inheritance path.
    pub(super) fn emit_type_projections(&self, c: &mut String) {
        for (id, owner) in self.ir.ast.classes.iter().enumerate() {
            for index in 0..owner.generics.len() {
                writeln!(c,"static NaValue typearg{id}_{index}(NaValue object) {{ const NaType *tag=na_class_of(object);").unwrap();
                for (actual, class) in self
                    .ir
                    .ast
                    .classes
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| !c.interface)
                {
                    let Some(Type::Named(_, args)) = self.ir.ancestors[&class.name]
                        .iter()
                        .find(|t| matches!(t,Type::Named(n,_) if n==&owner.name))
                    else {
                        continue;
                    };
                    let fields = self.ir.classes[&class.name].fields.len();
                    let vars = class
                        .generics
                        .iter()
                        .enumerate()
                        .map(|(i, g)| (g.name.clone(), format!("na_field(object,{})", fields + i)))
                        .collect();
                    writeln!(
                        c,
                        "if(tag==&type{actual}) return {};",
                        self.type_token(&args[index], &vars)
                    )
                    .unwrap();
                }
                c.push_str("return na_nil(); }\n");
            }
        }
    }
}

impl Symbols<'_> {
    pub(super) fn emit_parameter_tests(&self, code: &mut String) {
        if !self.ir.runtime_shapes {
            return;
        }
        let vars = BTreeMap::new();
        self.type_token(&Type::Optional(Box::new(Type::named("bool"))), &vars);
        self.type_token(
            &Type::Named(
                "Result".into(),
                vec![Type::named("bool"), Type::named("bool")],
            ),
            &vars,
        );
        let optional = self.type_heads.borrow()["optional"];
        let result = self.type_heads.borrow()["named/Result"];
        let nil = self.type_token(&Type::named("nil"), &vars);
        let never = self.type_token(&Type::named("$never"), &vars);
        let mut fields_for_class = Vec::new();
        let mut base_cases = String::new();
        let mut actual_type = String::from(
            "static NaValue object_type(NaValue value,NaValue declared) { const NaType *tag=na_class_of(value);\n",
        );
        for (i, c) in self.ir.ast.classes.iter().enumerate() {
            let own = &self.ir.ancestors[&c.name][0];
            let args = c
                .generics
                .iter()
                .enumerate()
                .map(|(i, g)| (g.name.clone(), format!("na_type_argument(source,{i})")))
                .collect();
            let count = self.ir.classes[&c.name].fields.len();
            let instance = c
                .generics
                .iter()
                .enumerate()
                .map(|(i, g)| (g.name.clone(), format!("na_field(value,{})", count + i)))
                .collect();
            let token = self.type_token(own, &instance);
            let id = self.type_heads.borrow()[&format!("named/{}", c.name)];
            if !c.interface {
                writeln!(actual_type, "if(tag==&type{i}) return {token};").unwrap();
            }
            let fields = self.ir.public_fields[&c.name]
                .iter()
                .map(|(n, t)| {
                    let index = self.ir.classes[&c.name]
                        .fields
                        .iter()
                        .position(|f| &f.name == n)
                        .unwrap();
                    (n.clone(), (self.type_token(t, &args), index))
                })
                .collect::<BTreeMap<_, _>>();
            fields_for_class.push((id, fields));
            let bases = self.ir.ancestors[&c.name]
                .iter()
                .skip(1)
                .map(|t| format!("wanted.as.i==({}).as.i", self.type_token(t, &args)))
                .collect::<Vec<_>>();
            if !bases.is_empty() {
                writeln!(base_cases, "case {id}: return {};", bases.join(" || ")).unwrap();
            }
        }
        actual_type.push_str("size_t shape=na_record_id(value);return shape==SIZE_MAX ? declared : na_int((int64_t)shape);}\n");
        code.push_str(&actual_type);
        // Every field type and ancestor has now registered its structural constructors.
        let records = self.record_heads.borrow();
        let tuples = self.tuple_heads.borrow();
        let names = records
            .values()
            .flatten()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .enumerate()
            .map(|(i, n)| (n, i))
            .collect::<BTreeMap<_, _>>();
        code.push_str("static NaValue property_type(NaValue source,size_t name,NaValue owner,NaValue *item){switch(na_type_constructor(source)){\n");
        for (id, fields) in &fields_for_class {
            writeln!(code, "case {id}:switch(name){{").unwrap();
            for (n, (token, index)) in fields {
                if let Some(i) = names.get(n) {
                    writeln!(
                        code,
                        "case {i}:if(item) *item=na_field(owner,{index}); return {token};"
                    )
                    .unwrap();
                }
            }
            code.push_str("} break;\n");
        }
        for (id, fields) in records.iter() {
            writeln!(code, "case {id}:switch(name){{").unwrap();
            for (j, n) in fields.iter().enumerate() {
                writeln!(
                    code,
                    "case {}:if(item) *item=na_index(owner,na_string(\"{n}\",{})); return na_type_argument(source,{j});",
                    names[n],n.len()
                )
                .unwrap();
            }
            code.push_str("} break;\n");
        }
        code.push_str("}return na_nil();}\nstatic bool assignable_type(NaValue wanted,NaValue source,NaValue value) {size_t dest=na_type_constructor(wanted),from=na_type_constructor(source);\n");
        writeln!(code, "if(source.as.i==({never}).as.i)return true;").unwrap();
        writeln!(code,"if(dest=={optional}) return source.as.i==({nil}).as.i || assignable_type(na_type_argument(wanted,0),from=={optional} ? na_type_argument(source,0):source,value);").unwrap();
        let composite = records
            .keys()
            .chain(tuples.keys())
            .copied()
            .chain(std::iter::once(result))
            .map(|id| format!("head=={id}"))
            .collect::<Vec<_>>()
            .join(" || ");
        writeln!(code,"if(from=={optional})return false; size_t head=dest; if(wanted.as.i==source.as.i && (value.tag==NA_NIL || !({composite})))return true;").unwrap();
        writeln!(code,"if(dest=={result} && from=={result}) return assignable_type(na_type_argument(wanted,0),na_type_argument(source,0),value.tag!=NA_NIL && na_is_ok(value) ? na_payload(value):na_nil()) && assignable_type(na_type_argument(wanted,1),na_type_argument(source,1),value.tag!=NA_NIL && !na_is_ok(value) ? na_payload(value):na_nil());").unwrap();
        if !records.is_empty() {
            let eligible = fields_for_class
                .iter()
                .map(|(id, _)| id)
                .chain(records.keys())
                .map(|id| format!("from=={id}"))
                .collect::<Vec<_>>()
                .join(" || ");
            for (id, fields) in records.iter() {
                writeln!(code, "if(dest=={id}){{if(value.tag!=NA_NIL){{source=object_type(value,source);from=na_type_constructor(source);}}if(!({eligible}))return false;").unwrap();
                for (j, n) in fields.iter().enumerate() {
                    writeln!(code,"{{NaValue need=na_type_argument(wanted,{j}), shape=need, inner, item=na_nil();while((inner=na_type_inner(shape,{optional})).tag!=NA_NIL)shape=inner;size_t head=na_type_constructor(shape); NaValue field=property_type(source,{},value,value.tag!=NA_NIL && ({composite}) ? &item:NULL); if(field.tag==NA_NIL ? na_type_constructor(need)!={optional} : !assignable_type(need,field,item))return false;}}",names[n]).unwrap();
                }
                code.push_str("return true;}\n");
            }
        }
        for (id, wanted) in tuples.iter() {
            for (src, actual) in tuples.iter().filter(|(_, a)| {
                a.len() == wanted.len() && wanted.iter().zip(*a).all(|(w, a)| w.is_none() || w == a)
            }) {
                let items=(0..actual.len()).map(|i|format!("assignable_type(na_type_argument(wanted,{i}),na_type_argument(source,{i}),value.tag==NA_NIL ? na_nil():na_index(value,na_int({i})))")).collect::<Vec<_>>();
                writeln!(
                    code,
                    "if(dest=={id} && from=={src})return {};",
                    if items.is_empty() {
                        "true".into()
                    } else {
                        items.join(" && ")
                    }
                )
                .unwrap();
            }
        }
        writeln!(code, "switch(from){{{base_cases}}}return false;}}").unwrap();
        writeln!(code,"static NaValue parameter_cast(NaValue value,NaValue source,NaValue target,bool test) {{ NaValue inner=na_type_inner(target,{optional});").unwrap();
        writeln!(code,"if(value.tag==NA_NIL) {{bool ok=inner.tag!=NA_NIL || target.as.i==({nil}).as.i;return test ? na_bool(ok) : na_checked_cast(value,ok);}}").unwrap();
        writeln!(code,"while(inner.tag!=NA_NIL) {{target=inner;inner=na_type_inner(target,{optional});}} while((inner=na_type_inner(source,{optional})).tag!=NA_NIL)source=inner;").unwrap();
        for bits in ["i8", "i16", "i32", "i64", "f32", "f64"] {
            let t = Type::named(bits);
            let token = self.type_token(&t, &vars);
            writeln!(code,"if(!test && (value.tag==NA_INT || value.tag==NA_FLOAT) && target.as.i==({token}).as.i) return na_number_cast(value,{});",t.numeric().unwrap().native_width()).unwrap();
        }
        code.push_str("bool ok=assignable_type(target,object_type(value,source),value);return test ? na_bool(ok):na_checked_cast(value,ok);}\n");
    }
}

impl Frame<'_> {
    pub(super) fn generic_callable(
        &mut self,
        target: &Target,
        receiver: Option<Slot>,
        arity: usize,
        types: &[Type],
    ) -> Slot {
        let id = self.syms.lambda_count.get();
        self.syms.lambda_count.set(id + 1);
        let mut env = receiver.into_iter().collect::<Vec<_>>();
        for t in types {
            env.push(self.store(self.syms.type_token(t, &self.type_vars), false));
        }
        let mut wrapper = Frame::new(self.syms);
        let bound = receiver.map(|_| wrapper.store("na_field(self,0)".into(), true));
        let mut args = (0..arity)
            .map(|i| wrapper.store(format!("args[{i}]"), true))
            .collect::<Vec<_>>();
        for i in usize::from(bound.is_some())..env.len() {
            args.push(wrapper.store(format!("na_field(self,{i})"), false));
        }
        let call = wrapper.dispatch(target, bound, args);
        let result = wrapper.store(call, true);
        wrapper.exit(result);
        wrapper.emit(&format!("specialized{id}"), &mut self.children);
        writeln!(
            self.children.program,
            "static const NaMethod specialized_entry{id}=specialized{id};"
        )
        .unwrap();
        let args = self.args(&env);
        self.store(
            format!("na_closure(&specialized_entry{id},{args},{})", env.len()),
            true,
        )
    }
}
