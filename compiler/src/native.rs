mod reification;
use crate::ast::{Class, Expr, ExprKind, Function, Pattern, Stmt, Type};
use crate::nir::{self, Target};
use crate::numeric::Numeric;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;

/// A native module and the separately linkable root maps for its frames.
pub struct Native {
    pub program: String,
    pub metadata: String,
}

struct Symbols<'a> {
    type_heads: std::cell::RefCell<BTreeMap<String, usize>>,
    record_heads: std::cell::RefCell<BTreeMap<usize, Vec<String>>>,
    tuple_heads: std::cell::RefCell<BTreeMap<usize, Vec<Option<String>>>>,
    task_count: std::cell::Cell<usize>,
    lambda_count: std::cell::Cell<usize>,
    ir: &'a nir::Program,
    functions: HashMap<&'a str, usize>,
    classes: HashMap<&'a str, usize>,
    methods: BTreeMap<&'a str, usize>,
    globals: HashMap<&'a str, usize>,
}

impl Symbols<'_> {
    fn derives(&self, class: &Class, target: &str) -> bool {
        class.name == target || class.bases.iter().any(|(base,_)|
            matches!(base, Type::Named(n,_) if self.derives(&self.ir.ast.classes[self.classes[n.as_str()]],target)))
    }
}

impl Native {
    pub fn lower(ir: &nir::Program) -> Self {
        let ast = &ir.ast;
        let symbols = Symbols {
            type_heads: Default::default(),
            record_heads: Default::default(),
            tuple_heads: Default::default(),
            task_count: std::cell::Cell::new(0),
            lambda_count: std::cell::Cell::new(0),
            ir,
            functions: ast
                .functions
                .iter()
                .enumerate()
                .map(|(i, f)| (f.name.as_str(), i))
                .collect(),
            classes: ast
                .classes
                .iter()
                .enumerate()
                .map(|(i, c)| (c.name.as_str(), i))
                .collect(),
            methods: ast
                .classes
                .iter()
                .flat_map(|c| c.methods.iter().map(|m| m.name.as_str()))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .enumerate()
                .map(|(i, s)| (s, i))
                .collect(),
            globals: ast
                .constants
                .iter()
                .enumerate()
                .map(|(i, g)| (g.name.as_str(), i))
                .collect(),
        };
        let mut native = Self {
            program: "#define _POSIX_C_SOURCE 200809L\n#include \"naviary.h\"\n#include <stdlib.h>\n#include <stdio.h>\n#include <string.h>\n#ifdef _WIN32\n#include <io.h>\n#include <fcntl.h>\n#endif\n".into(),
            metadata: "#include \"naviary.h\"\n".into(),
        };
        // Some i686 ABIs return boxed values via a hidden pointer. In a large
        // frame, inlining every general numeric conversion spills many live
        // values. Keep small frames and other targets on the regular path.
        native.program.push_str(
            "#if defined(__i386__) && defined(__clang__)\n\
             #define NA_FRAME_INTEGER(v,w) do { if (na_limit_numeric_inlining) { if ((v).tag==NA_INT) (v).as.i=(int##w##_t)(v).as.i; else { [[clang::noinline]] (v)=na_number_cast((v),(w)); } } else { (v)=na_number_cast((v),(w)); } } while(0)\n\
             #else\n#define NA_FRAME_INTEGER(v,w) ((v)=na_number_cast((v),(w)))\n#endif\n",
        );
        // NIR has resolved the class slot for these internal operations.
        native.program.push_str(
            "NaValue na_typed_field(NaValue self, size_t index);\n\
             NaValue na_typed_field_length(NaValue self, size_t index);\n\
             NaValue na_typed_set_field(NaValue self, size_t index, NaValue value, bool traced);\n",
        );
        let sig = "(NaValue self, const NaValue *args)";
        (0..ast.functions.len()).for_each(|i| {
            writeln!(
                native.program,
                "static NaValue fn{i}{sig}; static const NaMethod fn_entry{i}=fn{i};"
            )
            .unwrap()
        });
        ast.classes.iter().enumerate().for_each(|(i, c)| {
            if !c.interface {
                writeln!(native.program, "static NaValue init{i}{sig};").unwrap();
                for j in 0..c.constructors.len() {
                    writeln!(native.program, "static NaValue ctor{i}_{j}{sig};").unwrap();
                }
            }
            c.methods.iter().filter(|m| m.body.is_some()).for_each(|m| {
                writeln!(
                    native.program,
                    "static NaValue m{i}_{}{sig};",
                    symbols.methods[m.name.as_str()]
                )
                .unwrap();
            });
        });
        let bound_slots: BTreeSet<_> = ir
            .bound_methods
            .values()
            .filter_map(|t| match t {
                Target::Method(n) => Some(symbols.methods[n.as_str()]),
                _ => None,
            })
            .collect();
        for slot in bound_slots {
            writeln!(native.program,"static NaValue bound{slot}{sig} {{ NaValue target=na_field(self,0); return na_method(target,{slot})(target,args); }} static const NaMethod bound_entry{slot}=bound{slot};").unwrap();
        }
        let count = ast.constants.len().max(1);
        writeln!(
            native.program,
            "static NaValue globals[{count}];\nstatic unsigned char initialized[{count}];"
        )
        .unwrap();
        (0..ast.constants.len())
            .for_each(|i| writeln!(native.program, "static NaValue global{i}{sig};").unwrap());

        ast.classes
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.interface)
            .for_each(|(i, c)| {
                let layout = &ir.classes[&c.name];
                let name = c
                    .name
                    .bytes()
                    .map(|b| format!("\\{b:03o}"))
                    .collect::<String>();
                let physical_count = layout.fields.len() + c.generics.len();
                let mut fields = vec![0u64; physical_count.div_ceil(64).max(1)];
                for (slot, field) in layout.fields.iter().enumerate() {
                    if field.ty.contains_reference() {
                        fields[slot / 64] |= 1 << (slot % 64);
                    }
                }
                write!(native.metadata, "static const uint64_t field_map{i}[]={{").unwrap();
                fields
                    .iter()
                    .for_each(|word| write!(native.metadata, "{word}ull,").unwrap());
                writeln!(
                    native.metadata,
                    "}};\nconst NaType type{i}={{\"{name}\",{count},field_map{i}}};",
                    count = physical_count
                )
                .unwrap();
                writeln!(native.program, "extern const NaType type{i};").unwrap();
                write!(
                    native.program,
                    "static const NaMethod vt{i}[{}] = {{",
                    symbols.methods.len().max(1)
                )
                .unwrap();
                if layout.methods.is_empty() {
                    native.program.push('0');
                }
                layout.methods.iter().for_each(|(method, owner)| {
                    let slot = symbols.methods[method.as_str()];
                    let class = symbols.classes[owner.as_str()];
                    if ast.classes[class]
                        .methods
                        .iter()
                        .any(|f| f.name == *method && !f.is_static && f.body.is_some())
                    {
                        write!(native.program, "[{slot}]=m{class}_{slot},").unwrap();
                    }
                });
                native.program.push_str("};\n");
            });
        symbols.emit_type_projections(&mut native.program);
        if ir.runtime_shapes {
            native
                .program
                .push_str("static NaValue parameter_cast(NaValue,NaValue,NaValue,bool);\n");
        }
        // Globals stay registered while native calls execute, including their lazy initialization.
        let init = (0..ast.constants.len())
            .map(|i| format!("global{i}(na_nil(),NULL);"))
            .collect::<String>();
        if !ast.foreign.is_empty() {
            native
                .program
                .push_str("#define NA_LABEL_IMPL(x) #x\n#define NA_LABEL(x) NA_LABEL_IMPL(x)\n");
            if ast.library {
                writeln!(native.program, "#define NA_LIBRARY_ROOTS globals\n#define NA_LIBRARY_GLOBAL_STATE initialized\n#define NA_LIBRARY_ROOT_COUNT {}\n#define NA_LIBRARY_INITIALIZE() do {{ {init} }} while (0)\n#include \"naviary.h\"", ast.constants.len()).unwrap();
            }
        }
        let annotations: Vec<_> = ast
            .classes
            .iter()
            .enumerate()
            .flat_map(|(i, c)| {
                c.decorators
                    .iter()
                    .filter(|_| !c.interface)
                    .map(move |tag| (i, tag))
            })
            .collect();
        native
            .program
            .push_str("extern const NaAnnotation program_annotations[];\n");
        writeln!(
            native.metadata,
            "const NaAnnotation program_annotations[{}]={{",
            annotations.len().max(1)
        )
        .unwrap();
        if annotations.is_empty() {
            native.metadata.push_str("{0},");
        }
        for (i, tag) in annotations {
            let bytes = tag
                .bytes()
                .map(|b| format!("\\{b:03o}"))
                .collect::<String>();
            writeln!(native.metadata, "{{&type{i},\"{bytes}\",{}}},", tag.len()).unwrap();
        }
        native.metadata.push_str("};\n");
        let owned_string_exports: BTreeSet<_> = ast
            .functions
            .iter()
            .filter(|f| f.body.is_some() && f.result.c_type() == Some("const char *"))
            .filter_map(|f| ast.foreign.get(&f.name))
            .collect();
        ast.functions.iter().enumerate().for_each(|(i, f)| {
            if let Some(symbol) = ast.foreign.get(&f.name) {
                f.emit_foreign(
                    &mut native.program,
                    i,
                    symbol,
                    ast.library,
                    owned_string_exports.contains(symbol),
                );
                if f.body.is_none() {
                    return;
                }
            }
            let mut frame = Frame::new(&symbols);
            frame.function(f, None);
            frame.emit(&format!("fn{i}"), &mut native);
        });
        ast.classes.iter().enumerate().for_each(|(i, c)| {
            c.methods.iter().filter(|f| f.body.is_some()).for_each(|f| {
                let mut frame = Frame::new(&symbols);
                frame.function(f, (!f.is_static).then_some(c));
                frame.emit(
                    &format!("m{i}_{}", symbols.methods[f.name.as_str()]),
                    &mut native,
                );
            });
            if !c.interface {
                let mut frame = Frame::new(&symbols);
                for (j, ctor) in c.constructors.iter().enumerate() {
                    let mut overload = Frame::new(&symbols);
                    overload.constructor(c, Some(ctor));
                    overload.emit(&format!("ctor{i}_{j}"), &mut native);
                }
                frame.constructor(c, None);
                frame.emit(&format!("init{i}"), &mut native);
            }
        });
        ast.constants.iter().enumerate().for_each(|(i,g)| {
            let mut frame = Frame::new(&symbols);
            writeln!(frame.code,"if(initialized[{i}]==1) {{ fputs(\"cyclic global initializer\\n\",stderr); exit(1); }}\nif(!initialized[{i}]) {{ initialized[{i}]=1;").unwrap();
            if let Some(e) = &g.value {
                let v = frame.expr(e);
                writeln!(frame.code,"globals[{i}]={v};").unwrap();
            }
            writeln!(frame.code,"initialized[{i}]=2; }}\nstatus=globals[{i}]; goto returning;").unwrap();
            frame.emit(&format!("global{i}"),&mut native);
        });
        let streams = "\n#ifdef _WIN32\n_setmode(_fileno(stdin),_O_BINARY);\n_setmode(_fileno(stdout),_O_BINARY);\n_setmode(_fileno(stderr),_O_BINARY);\n#endif\n";
        if !ast.library && ast.test_entries.is_empty() {
            let main = symbols.functions["main"];
            writeln!(native.program,"int main(void) {{{streams}na_init(); NaFrame frame; na_enter(&frame,globals,{},NULL); {init} NaValue status=fn{main}(na_nil(),NULL); na_leave(&frame); na_shutdown(); return status.tag==NA_INT ? (int)status.as.i : 0; }}",ast.constants.len()).unwrap();
        } else if !ast.library {
            writeln!(native.program,"int main(int argc, char **argv) {{{streams}if(argc!=2) return 2; na_init(); NaFrame frame; na_enter(&frame,globals,{},NULL); {init} NaValue status=na_int(2);",ast.constants.len()).unwrap();
            ast.test_entries.iter().enumerate().for_each(|(i, name)| {
                writeln!(
                    native.program,
                    "if(!strcmp(argv[1],\"{i}\")) status=fn{}(na_nil(),NULL);",
                    symbols.functions[name.as_str()]
                )
                .unwrap();
            });
            native.program.push_str("na_leave(&frame); na_shutdown(); return status.tag==NA_BOOL ? !status.as.i : status.tag==NA_INT ? status.as.i!=0 : 0; }\n");
        }
        symbols.emit_parameter_tests(&mut native.program);
        if !ast.library && symbols.task_count.get() == 0 {
            // Standalone synchronous programs usually have no scheduler work at a poll.
            native.program.insert_str(0, "#ifdef NA_SAFEPOINT_PENDING\n#define na_safepoint() do { if (NA_SAFEPOINT_PENDING) (na_safepoint)(); } while (0)\n#endif\n");
        }
        native
    }
}

impl Type {
    fn contains_reference(&self) -> bool {
        match self {
            Type::Named(name, _) => !matches!(
                name.as_str(),
                "int"
                    | "float"
                    | "i8"
                    | "i16"
                    | "i32"
                    | "i64"
                    | "f32"
                    | "f64"
                    | "bool"
                    | "void"
                    | "nil"
                    | "$never"
            ),
            Type::Optional(inner) => inner.contains_reference(),
            Type::Array(_) | Type::Tuple(_) | Type::Record(_) => true,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Root(usize),
    Scalar(usize),
    // The frame still traces the root while generated code reads its immutable copy.
    CachedRoot { root: usize, local: usize },
}

impl std::fmt::Display for Slot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Root(i) => write!(f, "roots[{i}]"),
            Self::Scalar(i) => write!(f, "scalars[{i}]"),
            Self::CachedRoot { local, .. } => write!(f, "local{local}"),
        }
    }
}

struct Frame<'a> {
    syms: &'a Symbols<'a>,
    type_vars: BTreeMap<String, String>,
    code: String,
    root_count: usize,
    max_roots: usize,
    scalar_count: usize,
    max_scalars: usize,
    max_arguments: usize,
    argument_words: usize,
    narrow_sites: usize,
    loop_operands: usize,
    label: usize,
    // The source loop whose body contains this statement (label and root boundary).
    loop_scope: Option<(usize, usize)>,
    locals: HashMap<String, Slot>,
    cells: BTreeSet<String>,
    children: Native,
    deferred: bool,
}

impl<'a> Frame<'a> {
    fn new(syms: &'a Symbols<'a>) -> Self {
        Self {
            syms,
            type_vars: BTreeMap::new(),
            code: String::new(),
            root_count: 0,
            max_roots: 0,
            scalar_count: 0,
            max_scalars: 0,
            max_arguments: 0,
            argument_words: 0,
            narrow_sites: 0,
            loop_operands: 0,
            label: 0,
            loop_scope: None,
            locals: HashMap::new(),
            cells: BTreeSet::new(),
            deferred: false,
            children: Native {
                program: String::new(),
                metadata: String::new(),
            },
        }
    }

    fn store(&mut self, value: String, root: bool) -> Slot {
        let slot = if root {
            let index = self.root_count;
            self.root_count += 1;
            self.max_roots = self.max_roots.max(self.root_count);
            Slot::Root(index)
        } else {
            let index = self.scalar_count;
            self.scalar_count += 1;
            self.max_scalars = self.max_scalars.max(self.scalar_count);
            Slot::Scalar(index)
        };
        writeln!(self.code, "{slot}={value};").unwrap();
        slot
    }

    /// Reuse temporary root and scalar slots once only the block or statement result survives.
    fn release(
        &mut self,
        (base, scalar_base): (usize, usize),
        value: Option<Slot>,
    ) -> Option<Slot> {
        let end = self.root_count;
        self.root_count = base;
        self.scalar_count = scalar_base;
        let result = match value {
            Some(Slot::Scalar(i)) if i >= scalar_base => {
                if i != scalar_base {
                    writeln!(self.code, "scalars[{scalar_base}]=scalars[{i}];").unwrap();
                }
                self.scalar_count += 1;
                Some(Slot::Scalar(scalar_base))
            }
            Some(Slot::Root(i) | Slot::CachedRoot { root: i, .. }) if i >= base => {
                if i != base {
                    writeln!(self.code, "roots[{base}]=roots[{i}];").unwrap();
                }
                self.root_count += 1;
                Some(Slot::Root(base))
            }
            other => other,
        };
        if self.root_count < end {
            writeln!(
                self.code,
                "memset(roots+{},0,{}*sizeof(*roots));",
                self.root_count,
                end - self.root_count
            )
            .unwrap();
        }
        result
    }

    fn exit(&mut self, value: Slot) {
        writeln!(self.code, "status={value}; goto returning;").unwrap();
    }

    fn emit(self, name: &str, native: &mut Native) {
        native.program.push_str(&self.children.program);
        native.metadata.push_str(&self.children.metadata);
        let n = self.max_roots + usize::from(self.deferred) * 2;
        let mut words = vec![0u64; n.div_ceil(64).max(1)];
        (0..n).for_each(|i| words[i / 64] |= 1 << (i % 64));
        write!(native.metadata, "const uint64_t map_{name}[] = {{").unwrap();
        words
            .iter()
            .for_each(|w| write!(native.metadata, "{w}ull,").unwrap());
        native.metadata.push_str("};\n");
        // Scalar addresses never escape to the collector, so LLVM can promote them into registers.
        let scalars = self.max_scalars;
        let cleanup = if self.deferred {
            format!(
                "roots[{saved}]=status; if(deferred->tag!=NA_NIL) {{ for(int64_t j=na_length(*deferred).as.i; j>0; --j) na_invoke(na_index(*deferred,na_int(j-1)),NULL); }} status=roots[{saved}];",
                saved = n - 1
            )
        } else {
            String::new()
        };
        let deferred = if self.deferred {
            format!("NaValue *deferred=roots+{};", n - 2)
        } else {
            String::new()
        };
        // Keep recursive calls within small native thread stacks, including Windows PE32.
        // Count static expression sites, never the number of loop iterations.
        // A large unrelated local frame alone does not force call arguments to escape.
        let large = n + scalars + self.argument_words + self.narrow_sites > 256;
        let reuse_arguments = large && self.argument_words > 32 && self.max_arguments > 0;
        let count = n
            + scalars
            + if reuse_arguments {
                self.max_arguments
            } else {
                0
            };
        let (mut storage, release) = if count > 256 {
            (
                format!(
                    "NaValue *const roots=calloc({count},sizeof(NaValue));\n\
                     if(!roots){{fputs(\"Naviary runtime error: out of memory\\n\",stderr);exit(1);}}\n\
                     NaValue *const scalars=roots+{n};"
                ),
                "free(roots);",
            )
        } else {
            (
                format!(
                    "NaValue roots[{}]={{0}}, scalars[{}];",
                    n.max(1),
                    scalars.max(1)
                ),
                "",
            )
        };
        // Only the preprocessor-selected form enters the function body. Local
        // compound literals let LLVM promote small callers. Large callers copy
        // into their own reusable operand vector before synchronous dispatch.
        let arguments = if reuse_arguments {
            if count > 256 {
                write!(storage, " NaValue *const operands=scalars+{scalars};").unwrap();
            } else {
                write!(storage, " NaValue operands[{}];", self.max_arguments).unwrap();
            }
            "#define NA_FRAME_ARGS(n,...) (memcpy(operands,(const NaValue[]){__VA_ARGS__},(n)*sizeof(*operands)),operands)"
        } else {
            "#define NA_FRAME_ARGS(n,...) ((NaValue[]){__VA_ARGS__})"
        };
        writeln!(
            native.program,
            "{arguments}\nextern const uint64_t map_{name}[];\n\
             static NaValue {name}(NaValue self,const NaValue *args) {{ enum {{ na_limit_numeric_inlining={wide} }}; {storage}\n\
             NaValue status=na_nil(); NaLocalFrame frame; const size_t root_count={n};\n\
             if(root_count) na_enter_local(&frame,roots,root_count,map_{name}); {deferred}\n\
             {}\nreturning: {cleanup} if(root_count) na_leave(&frame.frame); {release} return status;\n}}\n#undef NA_FRAME_ARGS",
            self.code,
            wide = usize::from(large && self.narrow_sites > 32)
        )
        .unwrap();
    }

    fn function(&mut self, f: &Function, owner: Option<&Class>) {
        if let Some(c) = owner {
            let id = self.syms.classes[c.name.as_str()];
            for (i, g) in c.generics.iter().enumerate() {
                self.type_vars
                    .insert(g.name.clone(), format!("typearg{id}_{i}(self)"));
            }

            let slot = self.store("self".into(), true);
            self.locals.insert("this".into(), slot);
        }
        for (i, g) in f.generics.iter().enumerate() {
            self.type_vars
                .insert(g.name.clone(), format!("args[{}]", f.params.len() + i));
        }
        f.params.iter().enumerate().for_each(|(i, p)| {
            let slot = if self.syms.ir.boxed.contains(&(p as *const _ as usize)) {
                self.cells.insert(p.name.clone());
                self.store(format!("na_array(args+{i},1)"), true)
            } else {
                self.store(format!("args[{i}]"), p.ty.contains_reference())
            };
            self.locals.insert(p.name.clone(), slot);
        });
        self.code.push_str("na_safepoint();\n");
        let tail = self.block(f.body.as_ref().unwrap(), f.result != Type::named("void"));
        if f.result == Type::named("void") || tail.is_none() {
            self.code.push_str("status=na_nil(); goto returning;\n");
        } else if let Some(v) = tail {
            self.exit(v);
        }
    }

    fn constructor(&mut self, c: &Class, secondary: Option<&crate::ast::Constructor>) {
        let i = self.syms.classes[c.name.as_str()];

        let obj = self.store(
            format!(
                "self.tag == NA_NIL ? na_instance(vt{i},{},&type{i},NULL) : self",
                self.syms.methods.len()
            ),
            true,
        );
        self.locals.insert("this".into(), obj);
        let params = secondary.map_or(c.params.as_slice(), |k| k.params.as_slice());
        let field_count = self.syms.ir.classes[&c.name].fields.len();
        for (j, g) in c.generics.iter().enumerate() {
            let val = format!("args[{}]", params.len() + j);
            writeln!(
                self.code,
                "if(self.tag==NA_NIL) na_set_field({obj},{},{val});",
                field_count + j
            )
            .unwrap();
            self.type_vars.insert(g.name.clone(), val);
        }
        params.iter().enumerate().for_each(|(i, p)| {
            let v = if self.syms.ir.boxed.contains(&(p as *const _ as usize)) {
                self.cells.insert(p.name.clone());
                self.store(format!("na_array(args+{i},1)"), true)
            } else {
                self.store(format!("args[{i}]"), p.ty.contains_reference())
            };
            self.locals.insert(p.name.clone(), v);
        });
        self.code.push_str("na_safepoint();\n");
        c.bases.iter().for_each(|(ty, args)| {
            let Type::Named(name, base_args) = ty else {
                unreachable!()
            };
            let id = self.syms.classes[name.as_str()];
            if !self.syms.ir.ast.classes[id].interface {
                let args = secondary.and_then(|k| k.base.as_ref()).unwrap_or(args);
                let mut values = args.iter().map(|e| self.expr(e)).collect::<Vec<_>>();
                for t in base_args {
                    values.push(self.store(self.syms.type_token(t, &self.type_vars), false));
                }
                let args = self.args(&values);
                writeln!(self.code, "init{id}({obj},{args});").unwrap();
            }
        });
        let fields = &self.syms.ir.classes[&c.name].fields;
        c.params.iter().for_each(|p| {
            let field = fields.iter().position(|f| f.name == p.name).unwrap();
            if fields[field].owner == c.name {
                if params.iter().any(|q| q.name == p.name && q.ty == p.ty) {
                    let value = self.locals[&p.name];
                    let value = if self.cells.contains(&p.name) {
                        format!("na_index({value},na_int(0))")
                    } else {
                        value.to_string()
                    };
                    writeln!(self.code, "na_set_field({obj},{field},{value});").unwrap();
                } else if matches!(p.ty, Type::Array(_)) {
                    writeln!(self.code, "na_set_field({obj},{field},na_array(NULL,0));").unwrap();
                }
            }
        });
        let prefix = secondary.map_or(0, |k| {
            self.syms.ir.initialized_prefix[&(k as *const _ as usize)]
        });
        if let Some(k) = secondary {
            self.block(&k.body[..prefix], false);
        }
        let constructor_locals = self.locals.clone();
        let constructor_cells = self.cells.clone();
        if secondary.is_some() && !c.fields.is_empty() {
            c.params.iter().for_each(|p| {
                self.cells.remove(&p.name);
                let field = fields.iter().position(|f| f.name == p.name).unwrap();
                let v = self.store(
                    format!("na_field({obj},{field})"),
                    p.ty.contains_reference(),
                );
                self.locals.insert(p.name.clone(), v);
            });
        }
        c.fields.iter().for_each(|f| {
            let field = fields.iter().position(|v| v.name == f.name).unwrap();
            let value = if let Some(e) = &f.value {
                let v = self.expr(e);
                v.to_string()
            } else if matches!(f.ty, Some(Type::Array(_))) {
                "na_array(NULL,0)".into()
            } else {
                "na_nil()".into()
            };
            writeln!(self.code, "na_set_field({obj},{field},{value});").unwrap();
        });
        if let Some(k) = secondary {
            self.locals = constructor_locals;
            self.cells = constructor_cells;
            self.block(&k.body[prefix..], false);
        }
        self.exit(obj);
    }

    fn args(&mut self, slots: &[Slot]) -> String {
        if slots.is_empty() {
            return "NULL".into();
        }
        self.argument_words += slots.len();
        let slots_text = slots
            .iter()
            .map(Slot::to_string)
            .collect::<Vec<_>>()
            .join(",");
        // Spend at most 32 transient operands per function on hot loops so a
        // few short calls still promote to registers even in a large caller.
        if self.loop_scope.is_some() && slots.len() <= 32 - self.loop_operands {
            self.loop_operands += slots.len();
            return format!("((NaValue[]){{{slots_text}}})");
        }
        self.max_arguments = self.max_arguments.max(slots.len());
        format!("NA_FRAME_ARGS({},{slots_text})", slots.len())
    }

    fn block(&mut self, block: &[Stmt], return_value: bool) -> Option<Slot> {
        let base = (self.root_count, self.scalar_count);
        let outer = self.locals.clone();
        let outer_cells = self.cells.clone();
        let mut result = None;
        for (i, stmt) in block.iter().enumerate() {
            let start = (self.root_count, self.scalar_count);
            let live = match stmt {
                Stmt::Defer(cleanup) => {
                    self.deferred = true;
                    let closure = self.expr(cleanup);
                    writeln!(self.code,"if(deferred->tag==NA_NIL) *deferred=na_array(NULL,0); na_append(*deferred,{closure});").unwrap();
                    None
                }
                Stmt::Bind(binding) => {
                    let initial = binding.value.as_ref().map(|expr| self.expr(expr));
                    self.cells.remove(&binding.name);
                    let slot = if self.syms.ir.boxed.contains(&(binding as *const _ as usize)) {
                        self.cells.insert(binding.name.clone());
                        let value = initial.unwrap_or_else(|| self.store("na_nil()".into(), false));
                        let args = self.args(&[value]);
                        self.store(format!("na_array({args},1)"), true)
                    } else {
                        let root = binding
                            .ty
                            .as_ref()
                            .or_else(|| binding.value.as_ref().map(|e| self.syms.ir.ty(e)))
                            .is_some_and(Type::contains_reference);
                        match initial {
                            Some(slot @ Slot::Root(i)) if root && i >= start.0 => slot,
                            _ => self.store(
                                initial.map_or_else(|| "na_nil()".into(), |v| v.to_string()),
                                root,
                            ),
                        }
                    };
                    Some(slot)
                }
                Stmt::Expr(expr) => {
                    let slot = self.expr(expr);
                    (return_value && i + 1 == block.len()).then_some(slot)
                }
                Stmt::Return(expr) => {
                    if let Some(expr) = expr {
                        let value = self.expr(expr);
                        self.exit(value);
                    } else {
                        self.code.push_str("status=na_nil(); goto returning;\n");
                    }
                    None
                }
                Stmt::Break | Stmt::Continue => {
                    let (label, base) = self.loop_scope.expect("checked loop control");
                    let active = self.root_count;
                    self.release((base, self.scalar_count), None);
                    self.root_count = active;
                    let target = if matches!(stmt, Stmt::Break) {
                        "loop_end"
                    } else {
                        "loop_next"
                    };
                    writeln!(self.code, "goto {target}{label};").unwrap();
                    None
                }
                Stmt::While(condition, body) => {
                    let label = self.label;
                    self.label += 1;
                    self.code.push_str("for (;;) {\nna_safepoint();\n");
                    let test = self.expr(condition);
                    self.release(start, None);
                    writeln!(self.code, "if (!{test}.as.i) break;").unwrap();
                    let enclosing_loop = self.loop_scope.replace((label, self.root_count));
                    self.block(body, false);
                    self.loop_scope = enclosing_loop;
                    writeln!(self.code, "loop_next{label}:; }} loop_end{label}:;").unwrap();
                    None
                }
                Stmt::For(name, iterable, body) => {
                    let label = self.label;
                    self.label += 1;
                    let item = self.syms.ir.ty(iterable).items();
                    let slot = self.store(
                        "na_nil()".into(),
                        item.is_some_and(Type::contains_reference),
                    );
                    if let ExprKind::Binary(op, from, to) = &iterable.kind
                        && matches!(op.as_str(), ".." | "..=")
                    {
                        let first = self.expr(from);
                        let last = self.expr(to);
                        let inclusive = op == "..=";
                        // A direct range has no escaping object. Preserve the runtime's target-int length check.
                        writeln!(self.code, "uint64_t span{label}={last}.as.i<{first}.as.i?0:(uint64_t){last}.as.i-(uint64_t){first}.as.i;").unwrap();
                        writeln!(self.code, "if(span{label}>(uint64_t)INTPTR_MAX-{inclusive}) (void)na_range({first},{last},{inclusive});").unwrap();
                        writeln!(self.code, "int64_t count{label}=(int64_t)(span{label}+({inclusive}&&{last}.as.i>={first}.as.i));").unwrap();
                        writeln!(self.code, "for(int64_t i{label}=0;i{label}<count{label};i{label}++) {{\nna_safepoint(); {slot}=na_int({first}.as.i+i{label});").unwrap();
                    } else {
                        let collection = self.expr(iterable);
                        let index = if item.is_some() {
                            "na_typed_array_at"
                        } else {
                            "na_index"
                        };
                        writeln!(self.code, "for(int64_t i{label}=0;i{label}<na_length({collection}).as.i;i{label}++) {{\nna_safepoint(); {slot}={index}({collection},na_int(i{label}));").unwrap();
                    }
                    let was_cell = self.cells.remove(name);
                    let previous = self.locals.insert(name.clone(), slot);
                    let enclosing_loop = self.loop_scope.replace((label, self.root_count));
                    self.block(body, false);
                    self.loop_scope = enclosing_loop;
                    if was_cell {
                        self.cells.insert(name.clone());
                    }
                    if let Some(previous) = previous {
                        self.locals.insert(name.clone(), previous);
                    } else {
                        self.locals.remove(name);
                    }
                    writeln!(self.code, "loop_next{label}:; }} loop_end{label}:;").unwrap();
                    None
                }
            };
            let kept = self.release(start, live);
            if let Stmt::Bind(binding) = stmt {
                let mut value = kept.unwrap();
                if !binding.mutable
                    && binding.value.is_some()
                    && !self.cells.contains(&binding.name)
                    && let Slot::Root(index) = value
                {
                    let local = self.label;
                    self.label += 1;
                    writeln!(self.code, "const NaValue local{local}={value};").unwrap();
                    value = Slot::CachedRoot { root: index, local };
                }
                self.locals.insert(binding.name.clone(), value);
            } else if i + 1 == block.len() {
                result = kept;
            }
        }
        self.locals = outer;
        self.cells = outer_cells;
        self.release(base, result)
    }

    fn binary(&self, op: &str, l: &Expr, r: &Expr, a: Slot, b: Slot) -> String {
        let left_type = self.syms.ir.ty(l);
        let right_type = self.syms.ir.ty(r);
        let operands = left_type.numeric().zip(right_type.numeric());
        let integers = matches!(operands, Some((Numeric::Signed(_), Numeric::Signed(_))));
        let floats = matches!(operands, Some((Numeric::Float(_), Numeric::Float(_))));
        match op {
            ".." | "..=" => format!("na_range({a},{b},{})", op == "..="),
            "<" | "<=" | ">" | ">=" | "==" | "!="
                if integers
                    || floats
                    || *left_type == Type::named("bool") && left_type == right_type =>
            {
                let member = if floats { "f" } else { "i" };
                format!("na_bool({a}.as.{member} {op} {b}.as.{member})")
            }
            "+" | "-" | "*" | "&" | "^" | "|" if integers => {
                format!("na_int((int64_t)((uint64_t){a}.as.i {op} (uint64_t){b}.as.i))")
            }
            "/" | "%" if integers => {
                let direct = format!("na_int({a}.as.i {op} {b}.as.i)");
                if matches!(r.kind, ExprKind::Int(n) if n != 0 && n != -1) {
                    direct
                } else {
                    // The runtime handles zero and the signed minimum divided by -1.
                    format!(
                        "(({b}.as.i==0 || {b}.as.i==-1) ? na_binary(\"{op}\",{a},{b}) : {direct})"
                    )
                }
            }
            "+" | "-" | "*" | "/" | "**"
                if matches!(operands, Some((Numeric::Signed(_), Numeric::Float(32)))) =>
            {
                format!("na_binary(\"{op}\",na_number_cast({a},-32),{b})")
            }
            "+" | "-" | "*" | "/" | "**"
                if matches!(operands, Some((Numeric::Float(32), Numeric::Signed(_)))) =>
            {
                format!("na_binary(\"{op}\",{a},na_number_cast({b},-32))")
            }
            "+" | "-" | "*" | "/" if floats => {
                format!("na_float({a}.as.f {op} {b}.as.f)")
            }
            "<<" | ">>" | ">>>" if integers => {
                let width = left_type.numeric().unwrap().native_width();
                let shifted = match op {
                    "<<" => format!("(uint64_t){a}.as.i << {b}.as.i"),
                    ">>" => format!("{a}.as.i >> {b}.as.i"),
                    _ => format!("(uint{width}_t){a}.as.i >> {b}.as.i"),
                };
                format!(
                    "((uint64_t){b}.as.i < {width} ? na_int((int64_t)({shifted})) : na_shift_width(\"{op}\",{a},{b},{width}))"
                )
            }
            _ => format!("na_binary(\"{op}\",{a},{b})"),
        }
    }

    fn expr(&mut self, e: &Expr) -> Slot {
        // Every binary operand on the left spine begins at the same root count.
        // Emitting from the innermost operand preserves the short-circuit branches.
        let start = self.root_count;
        let mut first = e;
        let mut parents = Vec::new();
        while let ExprKind::Binary(_, left, _) = &first.kind
            && matches!(left.kind, ExprKind::Binary(..))
        {
            parents.push(first);
            first = left;
        }
        let mut previous = None;
        for e in std::iter::once(first).chain(parents.into_iter().rev()) {
            let slot = self.emit_value(e, previous.map(|left| (left, start)));
            if let Some(width) = self
                .syms
                .ir
                .intermediate_widths
                .get(&(e as *const _ as usize))
            {
                writeln!(
                    self.code,
                    "{slot}=na_number_cast({slot},{});",
                    width.native_width()
                )
                .unwrap();
            }
            let ty = self.syms.ir.ty(e);
            if let Some(target) = self.syms.ir.implicit_shapes.get(&(e as *const _ as usize)) {
                if let ExprKind::Spread(_) = &e.kind {
                    let source = self.syms.type_token(ty.items().unwrap(), &self.type_vars);
                    let dest = self
                        .syms
                        .type_token(target.items().unwrap(), &self.type_vars);
                    writeln!(self.code,"for(int64_t j=0,n=na_length({slot}).as.i;j<n;++j) {{ if(!(j % 64)) na_safepoint(); (void)parameter_cast(na_index({slot},na_int(j)),{source},{dest},false); }}").unwrap();
                } else {
                    let source = self.syms.type_token(ty, &self.type_vars);
                    let dest = self.syms.type_token(target, &self.type_vars);
                    writeln!(
                        self.code,
                        "(void)parameter_cast({slot},{source},{dest},false);"
                    )
                    .unwrap();
                }
            }
            let number = match ty {
                Type::Optional(t) => t.numeric(),
                other => other.numeric(),
            };
            if let Some(number) = number
                && number != Numeric::Signed(64)
            {
                self.narrow_sites += usize::from(matches!(number, Numeric::Signed(_)));
                if let Numeric::Signed(bits) = number
                    && !(self.loop_scope.is_some() && self.loop_operands < 32)
                {
                    writeln!(self.code, "NA_FRAME_INTEGER({slot},{bits});").unwrap();
                } else {
                    if matches!(number, Numeric::Signed(_)) && self.loop_scope.is_some() {
                        self.loop_operands += 1;
                    }
                    writeln!(
                        self.code,
                        "{slot}=na_number_cast({slot},{});",
                        number.native_width()
                    )
                    .unwrap();
                }
            }
            previous = Some(slot);
        }
        previous.unwrap()
    }

    fn emit_value(&mut self, e: &Expr, left: Option<(Slot, usize)>) -> Slot {
        let ty = self.syms.ir.ty(e);
        let root = ty.contains_reference();
        let (e, launching, optional_task) = match &e.kind {
            ExprKind::Launch(call, receiver) => (call.as_ref(), true, receiver.as_deref()),
            _ => (e, false, None),
        };
        let value = match &e.kind {
            ExprKind::Launch(..) => unreachable!("launch requires a call"),
            ExprKind::Int(v) => format!("na_int((int64_t){}ull)", *v as u64),
            ExprKind::Float(v) => format!("na_float({v:e})"),
            ExprKind::Bool(v) => format!("na_bool({v})"),
            ExprKind::String(s) => {
                let bytes = s.bytes().map(|b| format!("\\{b:03o}")).collect::<String>();
                format!("na_string(\"{bytes}\",{})", s.len())
            }
            ExprKind::Interpolate(parts) => {
                let text = self.store("na_string(\"\",0)".into(), true);
                parts.iter().for_each(|p| {
                    let v = self.expr(p);
                    let string = self.store(format!("na_text({v})"), true);
                    writeln!(self.code, "{text}=na_binary(\"+\",{text},{string});").unwrap();
                });
                return text;
            }
            ExprKind::Nil => "na_nil()".into(),
            ExprKind::Lambda(params, _, body) => {
                let closure = &self.syms.ir.closures[&(e as *const _ as usize)];
                let id = self.syms.lambda_count.get();
                self.syms.lambda_count.set(id + 1);
                let mut frame = Frame::new(self.syms);
                let mut env = Vec::new();
                for (i, (name, (ty, mutable))) in closure.captures.iter().enumerate() {
                    env.push(self.locals[name]);
                    let slot = frame.store(
                        format!("na_field(self,{i})"),
                        *mutable || ty.contains_reference(),
                    );
                    frame.locals.insert(name.clone(), slot);
                    if *mutable {
                        frame.cells.insert(name.clone());
                    }
                }
                for (name, token) in self.type_vars.clone() {
                    let i = env.len();
                    env.push(self.store(token, false));
                    frame.type_vars.insert(name, format!("na_field(self,{i})"));
                }
                let Type::Named(_, sig) = ty else {
                    unreachable!()
                };
                for (i, (name, _)) in params.iter().enumerate() {
                    let slot = frame.store(format!("args[{i}]"), sig[i].contains_reference());
                    frame.locals.insert(name.clone(), slot);
                }
                frame.code.push_str("na_safepoint();\n");
                let returns = sig.last().unwrap() != &Type::named("void");
                let tail = frame.block(body, returns);
                if let Some(value) = tail {
                    frame.exit(value);
                } else {
                    frame.code.push_str("status=na_nil(); goto returning;\n");
                }
                frame.emit(&format!("lambda{id}"), &mut self.children);
                writeln!(
                    self.children.program,
                    "static const NaMethod lambda_entry{id}=lambda{id};"
                )
                .unwrap();
                format!(
                    "na_closure(&lambda_entry{id},{},{})",
                    self.args(&env),
                    env.len()
                )
            }
            ExprKind::Name(name) => match self.locals.get(name) {
                Some(v) if self.cells.contains(name) => format!("na_index({v},na_int(0))"),
                // An immutable local already has a live, stable root for the whole expression.
                Some(v @ (Slot::Root(_) | Slot::CachedRoot { .. }))
                    if root
                        && self
                            .syms
                            .ir
                            .immutable_reads
                            .contains(&(e as *const _ as usize)) =>
                {
                    return *v;
                }
                Some(v) => v.to_string(),
                None if self.syms.ir.calls.contains_key(&(e as *const _ as usize)) => {
                    let args = self
                        .syms
                        .ir
                        .reified
                        .get(&(e as *const _ as usize))
                        .into_iter()
                        .flatten()
                        .map(|t| self.store(self.syms.type_token(t, &self.type_vars), false))
                        .collect::<Vec<_>>();
                    format!(
                        "fn{}(na_nil(),{})",
                        self.syms.functions[name.as_str()],
                        self.args(&args)
                    )
                }
                None if self
                    .syms
                    .ir
                    .reified
                    .get(&(e as *const _ as usize))
                    .is_some_and(|a| !a.is_empty()) =>
                {
                    let args = &self.syms.ir.reified[&(e as *const _ as usize)];
                    let arity = self.syms.ir.ast.functions[self.syms.functions[name.as_str()]]
                        .params
                        .len();
                    return self.generic_callable(
                        &Target::Function(name.clone()),
                        None,
                        arity,
                        args,
                    );
                }
                None if self.syms.functions.contains_key(name.as_str()) => format!(
                    "na_closure(&fn_entry{},NULL,0)",
                    self.syms.functions[name.as_str()]
                ),
                None => format!("global{}(na_nil(),NULL)", self.syms.globals[name.as_str()]),
            },
            ExprKind::Spread(value) => return self.expr(value),
            ExprKind::Array(items)
                if items.iter().any(|v| matches!(v.kind, ExprKind::Spread(_))) =>
            {
                let array = self.store("na_array(NULL,0)".into(), true);
                for item in items {
                    let start = (self.root_count, self.scalar_count);
                    let v = self.expr(item);
                    let op = if matches!(item.kind, ExprKind::Spread(_)) {
                        "na_extend"
                    } else {
                        "na_append"
                    };
                    writeln!(self.code, "{op}({array},{v});").unwrap();
                    self.release(start, None);
                }
                return array;
            }
            ExprKind::Array(items) => {
                let vs = items.iter().map(|item| self.expr(item)).collect::<Vec<_>>();
                format!("na_array({},{})", self.args(&vs), vs.len())
            }
            ExprKind::Unpack(value, _) => return self.expr(value),
            ExprKind::Record(Some(Type::Named(n, ts)), fields) => {
                let id = self.syms.classes[n.as_str()];
                let values = fields.iter().map(|(_, e)| self.expr(e)).collect::<Vec<_>>();
                let mut ordered = self
                    .syms
                    .ir
                    .call(e)
                    .order
                    .iter()
                    .map(|&i| values[i])
                    .collect::<Vec<_>>();
                for t in ts {
                    ordered.push(self.store(self.syms.type_token(t, &self.type_vars), false));
                }
                self.code.push_str("na_safepoint();\n");
                format!("init{id}(na_nil(),{})", self.args(&ordered))
            }
            ExprKind::Record(_, fields) => {
                let constructor = if self.syms.ir.runtime_shapes {
                    // A named optional record literal allocates its concrete record shape.
                    let mut shape = ty;
                    while let Type::Optional(inner) = shape {
                        shape = inner;
                    }
                    format!(
                        "na_record((size_t)({}).as.i)",
                        self.syms.type_token(shape, &self.type_vars)
                    )
                } else {
                    "na_map()".into()
                };
                let record = self.store(constructor, true);
                for (name, field) in fields {
                    let value = self.expr(field);
                    writeln!(
                        self.code,
                        "na_set_index({record},na_string(\"{name}\",{}),{value});",
                        name.len()
                    )
                    .unwrap();
                }
                return record;
            }
            ExprKind::Tuple(items) => {
                let vs = items
                    .iter()
                    .map(|(_, item)| self.expr(item))
                    .collect::<Vec<_>>();
                format!("na_array({},{})", self.args(&vs), vs.len())
            }
            ExprKind::TypeOp(input, target, test) => {
                let v = self.expr(input);
                let optional = matches!(target, Type::Optional(_));
                let mut inner = target;
                while let Type::Optional(t) = inner {
                    inner = t;
                }
                if self
                    .syms
                    .ir
                    .parameter_tests
                    .contains(&(e as *const _ as usize))
                    || matches!(inner, Type::Record(_))
                        && !self.syms.ir.known_tests.contains(&(e as *const _ as usize))
                {
                    let source = self
                        .syms
                        .type_token(self.syms.ir.ty(input), &self.type_vars);
                    let target = self.syms.type_token(target, &self.type_vars);
                    format!("parameter_cast({v},{source},{target},{test})")
                } else if !test && let Some(number) = inner.numeric() {
                    if self.syms.ir.ty(input).numeric() == Some(number) {
                        return v;
                    }
                    let input = if optional {
                        v.to_string()
                    } else {
                        format!("na_checked_cast({v},{v}.tag!=NA_NIL)")
                    };
                    format!("na_number_cast({input},{})", number.native_width())
                } else {
                    let mut tests = Vec::new();
                    if self.syms.ir.known_tests.contains(&(e as *const _ as usize)) {
                        tests.push(format!("{v}.tag!=NA_NIL"));
                    } else {
                        let classes = match inner {
                            Type::Named(n, _) if self.syms.classes.contains_key(n.as_str()) => self
                                .syms
                                .ir
                                .ast
                                .classes
                                .iter()
                                .filter(|c| !c.interface && self.syms.derives(c, n))
                                .map(|c| c.name.clone())
                                .collect(),
                            _ => Vec::new(),
                        };
                        if !classes.is_empty() {
                            let id = self.label;
                            self.label += 1;
                            writeln!(self.code, "const NaType *tested{id}=na_class_of({v});")
                                .unwrap();
                            let tags = classes
                                .iter()
                                .map(|c| {
                                    format!("tested{id}==&type{}", self.syms.classes[c.as_str()])
                                })
                                .collect::<Vec<_>>()
                                .join(" || ");
                            if let Type::Named(n, ts) = inner
                                && !ts.is_empty()
                            {
                                let owner = self.syms.classes[n.as_str()];
                                let params = ts
                                    .iter()
                                    .enumerate()
                                    .map(|(i, t)| {
                                        format!(
                                            "typearg{owner}_{i}({v}).as.i==({}).as.i",
                                            self.syms.type_token(t, &self.type_vars)
                                        )
                                    })
                                    .collect::<Vec<_>>()
                                    .join(" && ");
                                tests.push(format!("(({tags}) && {params})"));
                            } else {
                                tests.push(tags);
                            }
                        }
                    }
                    if optional {
                        tests.push(format!("{v}.tag==NA_NIL"));
                    }
                    let check = if tests.is_empty() {
                        "0".into()
                    } else {
                        tests.join(" || ")
                    };
                    if *test {
                        format!("na_bool({check})")
                    } else {
                        format!("na_checked_cast({v},{check})")
                    }
                }
            }
            ExprKind::Unary(op, x) => {
                let v = self.expr(x);
                match op.as_str() {
                    "+" => return v,
                    "-" if matches!(self.syms.ir.ty(x).numeric(), Some(Numeric::Signed(_))) => {
                        format!("na_int((int64_t)(0ull-(uint64_t){v}.as.i))")
                    }
                    "-" => format!("na_float(-{v}.as.f)"),
                    "~" => format!("na_int(~{v}.as.i)"),
                    "!" => format!("na_bool(!{v}.as.i)"),
                    _ => unreachable!("checked unary operator"),
                }
            }
            ExprKind::Binary(op, l, r)
                if matches!(
                    op.as_str(),
                    "=" | "+="
                        | "-="
                        | "*="
                        | "/="
                        | "%="
                        | "**="
                        | "&="
                        | "|="
                        | "^="
                        | "<<="
                        | ">>="
                        | ">>>="
                ) =>
            {
                let (read, write) = match &l.kind {
                    ExprKind::Name(n) => {
                        if let Some(&slot) = self.locals.get(n) {
                            if self.cells.contains(n) {
                                (
                                    format!("na_index({slot},na_int(0))"),
                                    format!("na_set_index({slot},na_int(0),VALUE);"),
                                )
                            } else {
                                (slot.to_string(), format!("{slot}=VALUE;"))
                            }
                        } else {
                            let id = self.syms.globals[n.as_str()];
                            writeln!(self.code, "global{id}(na_nil(),NULL);").unwrap();
                            (format!("globals[{id}]"), format!("globals[{id}]=VALUE;"))
                        }
                    }
                    ExprKind::Member(base, _) => {
                        let b = self.expr(base);
                        let field = self.syms.ir.field(l);
                        if let Type::Named(class, _) = self.syms.ir.ty(base)
                            && let Some(layout) = self.syms.ir.classes.get(class)
                        {
                            let traced = layout.fields[field].ty.contains_reference();
                            // A derived class can specialize a generic parent's traced slot to a scalar.
                            let declaration =
                                &self.syms.ir.ast.classes[self.syms.classes[class.as_str()]];
                            let write = if traced && !declaration.generics.is_empty() {
                                format!("na_set_field({b},{field},VALUE);")
                            } else {
                                format!("na_typed_set_field({b},{field},VALUE,{traced});")
                            };
                            (format!("na_typed_field({b},{field})"), write)
                        } else {
                            (
                                format!("na_field({b},{field})"),
                                format!("na_set_field({b},{field},VALUE);"),
                            )
                        }
                    }
                    ExprKind::Index(base, index) => {
                        let b = self.expr(base);
                        let i = self.expr(index);
                        (
                            format!("na_index({b},{i})"),
                            format!("na_set_index({b},{i},VALUE);"),
                        )
                    }
                    _ => unreachable!("checked lvalue"),
                };
                let prior =
                    (op != "=").then(|| self.store(read, self.syms.ir.ty(l).contains_reference()));
                let rhs = self.expr(r);
                let v = if let Some(old) = prior {
                    let value = self.binary(&op[..op.len() - 1], l, r, old, rhs);
                    let value = if let Some(n) = self.syms.ir.ty(l).numeric()
                        && n != Numeric::Signed(64)
                    {
                        format!("na_number_cast({value},{})", n.native_width())
                    } else {
                        value
                    };
                    self.store(value, root)
                } else {
                    rhs
                };
                writeln!(self.code, "{}", write.replace("VALUE", &v.to_string())).unwrap();
                return v;
            }
            ExprKind::Binary(op, l, r) => {
                let (a, start) = match left {
                    Some(previous) => previous,
                    None => {
                        let start = self.root_count;
                        (self.expr(l), start)
                    }
                };
                if matches!(op.as_str(), "&&" | "||" | "??") {
                    let v = match a {
                        Slot::Root(i) if root && i >= start => a,
                        _ => self.store(a.to_string(), root),
                    };
                    let guard = match op.as_str() {
                        "&&" => format!("{a}.as.i"),
                        "||" => format!("!{a}.as.i"),
                        _ => format!("{a}.tag==NA_NIL"),
                    };
                    writeln!(self.code, "if({guard}) {{").unwrap();
                    let branch = (self.root_count, self.scalar_count);
                    let b = self.expr(r);
                    writeln!(self.code, "{v}={b};").unwrap();
                    self.release(branch, None);
                    self.code.push_str("}\n");
                    return v;
                }
                let b = self.expr(r);
                self.binary(op, l, r, a, b)
            }
            ExprKind::Call(callee, _, arguments) | ExprKind::PipeCall(callee, _, arguments, _) => {
                let call = self.syms.ir.call(e);
                let piped =
                    matches!(e.kind, ExprKind::PipeCall(..)).then(|| self.expr(&arguments[0].1));
                let binding = match &e.kind {
                    ExprKind::PipeCall(_, _, _, receiver) => receiver.as_deref(),
                    _ => optional_task,
                };
                let guarded = if let Some(binding) = binding {
                    let receiver = self.expr(binding.value.as_ref().unwrap());
                    let result = self.store("na_nil()".into(), root);
                    self.locals.insert(binding.name.clone(), receiver);
                    writeln!(self.code, "if({receiver}.tag!=NA_NIL) {{").unwrap();
                    Some((binding, result, (self.root_count, self.scalar_count)))
                } else {
                    None
                };
                let direct = match &call.target {
                    Target::Curried(target) => target.as_ref(),
                    target => target,
                };
                if !launching
                    && arguments.is_empty()
                    && matches!(&call.target, Target::Builtin(name) if name == "string.length")
                    && let ExprKind::Member(field, _) = &callee.kind
                    && let ExprKind::Member(owner, _) = &field.kind
                    && let Some(Type::Named(class, _)) = self
                        .syms
                        .ir
                        .types
                        .get(&(owner.as_ref() as *const Expr as usize))
                    && self.syms.ir.classes.contains_key(class)
                    && let Some(&index) = self
                        .syms
                        .ir
                        .fields
                        .get(&(field.as_ref() as *const Expr as usize))
                {
                    let object = self.expr(owner);
                    let value = format!("na_typed_field_length({object},{index})");
                    // Evaluate the receiver before a cooperative task may replace its field.
                    let length = self.store(value, false);
                    self.code.push_str("na_safepoint();\n");
                    return length;
                }
                let receiver = match (direct, &callee.kind) {
                    (Target::Closure, _) => Some(self.expr(callee)),
                    (Target::Method(_), ExprKind::Member(base, _)) => Some(self.expr(base)),
                    (Target::DirectMethod(_, _), ExprKind::Member(base, _)) if matches!(&base.kind,ExprKind::Name(s) if s=="super") => {
                        Some(self.locals["this"])
                    }
                    (Target::Builtin(_), ExprKind::Member(base, _))
                        if self
                            .syms
                            .ir
                            .types
                            .contains_key(&(base.as_ref() as *const Expr as usize)) =>
                    {
                        Some(self.expr(base))
                    }
                    _ => None,
                };
                let spread_shapes = self
                    .syms
                    .ir
                    .spread_shapes
                    .get(&(e as *const _ as usize))
                    .map(|shapes| {
                        let position = self.label;
                        self.label += 1;
                        writeln!(self.code, "int64_t argument_offset{position}=0;").unwrap();
                        (position, shapes)
                    });
                let values = arguments
                    .iter()
                    .enumerate()
                    .map(|(i, (_, arg))| {
                        let v = if let Some(first) = piped.filter(|_| i==0) {first} else {self.expr(arg)};
                        if let Some((pos,shapes))=spread_shapes {
                            // A runtime-length spread can cross formals with different structural types.
                            let spread=matches!(arg.kind,ExprKind::Spread(_));
                            let count=if spread {format!("na_length({v}).as.i")} else {"1".into()};
                            let actual=self.syms.ir.ty(arg);
                            let actual=if spread {actual.items().unwrap()} else {actual};
                            let position=format!("argument_offset{pos}");
                            for (_,slot,target) in shapes.iter().filter(|(input,_,_)| *input==i) {
                                let source=self.syms.type_token(actual,&self.type_vars);
                                let dest=self.syms.type_token(target,&self.type_vars);
                                let tail=call.order[2]!=0 && *slot==call.order[1];
                                if spread {
                                    let end=if tail {count.clone()} else {format!("{slot}+1-{position}")};
                                    writeln!(self.code,"for(int64_t j={position}>{slot} ? 0:{slot}-{position};j<{count} && j<{end};++j) {{if(!(j % 64)) na_safepoint(); (void)parameter_cast(na_index({v},na_int(j)),{source},{dest},false);}}").unwrap();
                                } else {
                                    let op=if tail {">="} else {"=="};
                                    writeln!(self.code,"if({position}{op}{slot}) (void)parameter_cast({v},{source},{dest},false);").unwrap();
                                }
                            }
                            writeln!(self.code,"{position}+={count};").unwrap();
                        }
                        // Later argument expressions may mutate an earlier spread source.
                        if i + 1 < arguments.len() && matches!(arg.kind, ExprKind::Spread(_)) {
                            self.store(format!("na_spread_arguments({v},0,true)"), true)
                        } else {
                            v
                        }
                    })
                    .collect::<Vec<_>>();
                let mut ordered = if call.order.first() == Some(&nir::EXPAND) {
                    let fixed = call.order[1];
                    let variadic = call.order[2] != 0;
                    let array = self.store("na_array(NULL,0)".into(), true);
                    for (i, (_, arg)) in arguments.iter().enumerate() {
                        let op = if matches!(arg.kind, ExprKind::Spread(_)) {
                            "na_extend"
                        } else {
                            "na_append"
                        };
                        writeln!(self.code, "{op}({array},{});", values[i]).unwrap();
                    }
                    let tail = if fixed == 0 && variadic {
                        array
                    } else {
                        self.store(
                            format!("na_spread_arguments({array},{fixed},{variadic})"),
                            variadic,
                        )
                    };
                    let widths = self.syms.ir.spread_widths.get(&(e as *const _ as usize));
                    let mut slots = (0..fixed)
                        .map(|i| {
                            let value = format!("na_index({array},na_int({i}))");
                            if let Some(width) = widths.and_then(|ws| ws[i]) {
                                self.store(
                                    format!("na_number_cast({value},{})", width.native_width()),
                                    false,
                                )
                            } else {
                                self.store(value, true)
                            }
                        })
                        .collect::<Vec<_>>();
                    if variadic {
                        if let Some(width) = widths.and_then(|ws| ws[fixed]) {
                            writeln!(self.code, "for(int64_t j=0, end=na_length({tail}).as.i;j<end;++j) {{ if(!(j % 64)) na_safepoint(); NaValue i=na_int(j); na_set_index({tail},i,na_number_cast(na_index({tail},i),{})); }}",width.native_width()).unwrap();
                        }
                        slots.push(tail);
                    }
                    slots
                } else {
                    let packed = call.order.iter().position(|i| *i == nir::PACK);
                    let count = packed.unwrap_or(call.order.len());
                    let mut ordered = call.order[..count]
                        .iter()
                        .map(|&i| match i {
                            nir::DEFAULT_NIL => self.store("na_nil()".into(), false),
                            nir::DEFAULT_ARRAY => self.store("na_array(NULL,0)".into(), true),
                            _ => values[i],
                        })
                        .collect::<Vec<_>>();
                    if let Some(at) = packed {
                        let tail: Vec<_> =
                            call.order[at + 1..].iter().map(|&i| values[i]).collect();
                        let args = self.args(&tail);
                        let array = self.store(format!("na_array({args},{})", tail.len()), true);
                        ordered.push(array);
                    }
                    ordered
                };
                if let Some(ts) = self.syms.ir.reified.get(&(e as *const _ as usize)) {
                    for t in ts {
                        ordered.push(self.store(self.syms.type_token(t, &self.type_vars), false));
                    }
                }
                let receiver = receiver
                    .or_else(|| matches!(direct, Target::Method(_)).then(|| self.locals["this"]));
                let dispatched = if launching {
                    let id = self.syms.task_count.get();
                    self.syms.task_count.set(id + 1);
                    let captured = receiver.into_iter().chain(ordered).collect::<Vec<_>>();
                    let mut job = Frame::new(self.syms);
                    let slots: Vec<_> = (0..captured.len())
                        .map(|i| job.store(format!("na_field(self,{i})"), true))
                        .collect();
                    let nreceiver = usize::from(receiver.is_some());
                    let result = job.dispatch(
                        &call.target,
                        receiver.map(|_| slots[0]),
                        slots[nreceiver..].to_vec(),
                    );
                    let result = job.store(result, true);
                    job.exit(result);
                    job.emit(&format!("task{id}"), &mut self.children);
                    writeln!(
                        self.children.program,
                        "static const NaMethod task_entry{id}=task{id};"
                    )
                    .unwrap();
                    format!(
                        "na_spawn(na_closure(&task_entry{id},{},{}))",
                        self.args(&captured),
                        captured.len()
                    )
                } else {
                    self.dispatch(&call.target, receiver, ordered)
                };
                if let Some((binding, result, branch)) = guarded {
                    writeln!(self.code, "{result}={dispatched};").unwrap();
                    self.release(branch, None);
                    if optional_task.is_some() {
                        writeln!(self.code, "}} else {{ {result}=na_spawn(na_nil()); }}").unwrap();
                    } else {
                        self.code.push_str("}\n");
                    }
                    self.locals.remove(&binding.name);
                    return result;
                }
                dispatched
            }
            ExprKind::Member(base, access) => {
                if let Some(method) = self.syms.ir.bound_methods.get(&(e as *const _ as usize)) {
                    if let Some(ts) = self.syms.ir.reified.get(&(e as *const _ as usize))
                        && !ts.is_empty()
                    {
                        let receiver = matches!(method, Target::Method(_)).then(|| self.expr(base));
                        let Type::Named(_, sig) = ty else {
                            unreachable!()
                        };
                        return self.generic_callable(method, receiver, sig.len() - 1, ts);
                    }
                    return match method {
                        Target::Method(n) => {
                            let base = self.expr(base);
                            let slot = self.syms.methods[n.as_str()];
                            let args = self.args(&[base]);
                            self.store(format!("na_closure(&bound_entry{slot},{args},1)"), true)
                        }
                        Target::DirectMethod(owner, m) => {
                            let class = self.syms.classes[owner.as_str()];
                            let slot = self.syms.methods[m.as_str()];
                            let id = self.label;
                            self.label += 1;
                            writeln!(
                                self.code,
                                "static const NaMethod static_entry{id}=m{class}_{slot};"
                            )
                            .unwrap();
                            self.store(format!("na_closure(&static_entry{id},NULL,0)"), true)
                        }
                        _ => unreachable!(),
                    };
                }
                let b = self.expr(base);
                if matches!(self.syms.ir.ty(base), Type::Record(_)) {
                    let crate::ast::MemberAccess::Instance(name) = access else {
                        unreachable!()
                    };
                    return self.record_field(b, name, ty);
                }
                let i = self.syms.ir.field(e);
                if matches!(self.syms.ir.ty(base), Type::Tuple(_)) {
                    format!("na_index({b},na_int({i}))")
                } else if matches!(self.syms.ir.ty(base),Type::Named(class,_) if self.syms.ir.classes.contains_key(class))
                {
                    format!("na_typed_field({b},{i})")
                } else {
                    format!("na_field({b},{i})")
                }
            }
            ExprKind::Index(base, index) => {
                let b = self.expr(base);
                let i = self.expr(index);
                if self.syms.ir.ty(base).items().is_some() {
                    format!("na_typed_array_at({b},{i})")
                } else {
                    format!("na_index({b},{i})")
                }
            }
            ExprKind::If(cond, yes, no) => {
                let dest = self.store("na_nil()".into(), root);
                let v = self.expr(cond);
                let branch = (self.root_count, self.scalar_count);
                writeln!(self.code, "if({v}.as.i) {{").unwrap();
                if let Some(v) = self.block(yes, true) {
                    writeln!(self.code, "{dest}={v};").unwrap();
                }
                self.release(branch, None);
                self.code.push_str("} else {\n");
                if let Some(v) = self.block(no, true) {
                    writeln!(self.code, "{dest}={v};").unwrap();
                }
                self.release(branch, None);
                self.code.push_str("}\n");
                return dest;
            }
            ExprKind::Block(body) => {
                if let Some(v) = self.block(body, true) {
                    return v;
                }
                "na_nil()".into()
            }
            ExprKind::Try(x) => {
                let v = self.expr(x);
                writeln!(
                    self.code,
                    "if(!na_is_ok({v})) {{ status={v}; goto returning; }}"
                )
                .unwrap();
                format!("na_payload({v})")
            }
            ExprKind::Match(x, arms) => {
                let subject = self.expr(x);
                let label = self.label;
                self.label += 1;
                let result = self.store("na_nil()".into(), root);
                writeln!(self.code, "int matched{label}=0;").unwrap();
                arms.iter().for_each(|arm| {
                    let locals = self.locals.clone();
                    let cells = self.cells.clone();
                    writeln!(self.code, "if(!matched{label}) {{").unwrap();
                    let test = self.pattern(&arm.pattern, subject);
                    writeln!(self.code, "if({test}) {{").unwrap();
                    if let Some(guard) = &arm.guard {
                        let g = self.expr(guard);
                        writeln!(self.code, "if({g}.as.i) {{").unwrap();
                    }
                    let v = self.expr(&arm.value);
                    writeln!(self.code, "matched{label}=1; {result}={v};").unwrap();
                    if arm.guard.is_some() {
                        self.code.push_str("}\n");
                    }
                    self.code.push_str("} }\n");
                    self.locals = locals;
                    self.cells = cells;
                });
                return result;
            }
        };
        self.store(value, root)
    }

    fn record_field(&mut self, subject: Slot, name: &str, ty: &Type) -> Slot {
        let mut inner = ty;
        while let Type::Optional(t) = inner {
            inner = t;
        }
        if self.syms.ir.runtime_shapes
            && (matches!(inner, Type::Record(_) | Type::Tuple(_))
                || matches!(inner,Type::Named(n, _) if n=="Result" || self.type_vars.contains_key(n)))
        {
            // A mutable class field behind this structural view may have changed since conversion.
            let projection = Type::Record(BTreeMap::from([(name.to_owned(), ty.clone())]));
            let token = self.syms.type_token(&projection, &self.type_vars);
            writeln!(
                self.code,
                "(void)parameter_cast({subject},na_nil(),{token},false);"
            )
            .unwrap();
        }
        let result = self.store("na_nil()".into(), true);
        let label = self.label;
        self.label += 1;
        writeln!(
            self.code,
            "const NaType *shape{label}=na_class_of({subject});"
        )
        .unwrap();
        writeln!(
            self.code,
            "if(!shape{label}) {result}=na_builtin(\"record:{name}\",&{subject},1);"
        )
        .unwrap();
        for (i, c) in self
            .syms
            .ir
            .ast
            .classes
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.interface)
        {
            if let Some(pos) = self.syms.ir.classes[&c.name].fields.iter().position(|f| {
                let owner = &self.syms.ir.ast.classes[self.syms.classes[f.owner.as_str()]];
                f.name == name
                    && owner.access.get(name).copied().unwrap_or_default()
                        == crate::ast::Visibility::Public
            }) {
                writeln!(
                    self.code,
                    "else if(shape{label}==&type{i}) {result}=na_field({subject},{pos});"
                )
                .unwrap();
            }
        }
        result
    }

    fn dispatch(&mut self, target: &Target, receiver: Option<Slot>, ordered: Vec<Slot>) -> String {
        let args = match target {
            // These branches first select an intrinsic or the actual callee.
            Target::Builtin(_) | Target::Curried(_) => String::new(),
            _ => self.args(&ordered),
        };
        self.code.push_str("na_safepoint();\n");
        match target {
            Target::Curried(target) => {
                let next = self.dispatch(target, receiver, ordered[1..].to_vec());
                let partial = self.store(next, true);
                format!("na_invoke({partial},{})", self.args(&ordered[..1]))
            }
            Target::Closure => format!("na_invoke({},{args})", receiver.unwrap()),
            Target::Function(n) => {
                format!("fn{}(na_nil(),{args})", self.syms.functions[n.as_str()])
            }
            Target::Secondary(n, j) => {
                format!("ctor{}_{j}(na_nil(),{args})", self.syms.classes[n.as_str()])
            }
            Target::Constructor(n) => {
                let id = self.syms.classes[n.as_str()];
                let class = &self.syms.ir.ast.classes[id];
                if class.fields.is_empty() && class.bases.iter().all(|(t,_)| matches!(t,Type::Named(base,_) if self.syms.ir.ast.classes[self.syms.classes[base.as_str()]].interface)) {
                            format!("na_instance(vt{id},{},&type{id},{args})",self.syms.methods.len())
                        } else {
                            format!("init{id}(na_nil(),{args})")
                        }
            }
            Target::Method(n) => {
                let obj = receiver.unwrap_or_else(|| self.locals["this"]);
                format!(
                    "na_method({obj},{})({obj},{args})",
                    self.syms.methods[n.as_str()]
                )
            }
            Target::DirectMethod(c, n) => {
                let recv = receiver.map_or_else(|| "na_nil()".to_owned(), |v| v.to_string());
                format!(
                    "m{}_{}({recv},{args})",
                    self.syms.classes[c.as_str()],
                    self.syms.methods[n.as_str()]
                )
            }
            Target::Builtin(n) if n == "hasDecorator" => {
                let count: usize = self
                    .syms
                    .ir
                    .ast
                    .classes
                    .iter()
                    .filter(|c| !c.interface)
                    .map(|c| c.decorators.len())
                    .sum();
                format!(
                    "na_has_decorator({},{},program_annotations,{count})",
                    ordered[0], ordered[1]
                )
            }
            Target::Builtin(n) => {
                let vs = receiver.into_iter().chain(ordered).collect::<Vec<_>>();
                match (n.as_str(), vs.as_slice()) {
                    ("Array.append", [array, value]) => format!("na_append({array},{value})"),
                    (
                        "Array.length" | "Map.length" | "Set.length" | "string.length"
                        | "std.strings.length",
                        [value],
                    ) => format!("na_length({value})"),
                    ("Ok" | "Error", [payload]) => format!("na_result({},{payload})", n == "Ok"),
                    _ => format!("na_builtin(\"{n}\",{},{})", self.args(&vs), vs.len()),
                }
            }
        }
    }

    fn pattern(&mut self, p: &Pattern, subject: Slot) -> String {
        match p {
            Pattern::Alias(p, n) => {
                self.locals.insert(n.clone(), subject);
                self.cells.remove(n);
                self.pattern(p, subject)
            }
            Pattern::Alternative(arms) => {
                let label = self.label;
                self.label += 1;
                writeln!(self.code, "int choice{label}=0;").unwrap();
                let outer = self.locals.clone();
                let names = arms[0].bindings().unwrap();
                let captures: Vec<_> = names
                    .iter()
                    .map(|n| (n.clone(), self.store("na_nil()".into(), true)))
                    .collect();
                for p in arms {
                    self.locals.clone_from(&outer);
                    writeln!(self.code, "if(!choice{label}) {{").unwrap();
                    let accepts = self.pattern(p, subject);
                    writeln!(self.code, "if({accepts}) {{ choice{label}=1;").unwrap();
                    for (n, dst) in &captures {
                        writeln!(self.code, "{dst}={};", self.locals[n]).unwrap();
                    }
                    self.code.push_str("} }\n");
                }
                self.locals = outer;
                self.locals.extend(captures);
                format!("choice{label}")
            }
            Pattern::Record(named, fields) => {
                let p_outer = p;
                let label = self.label;
                self.label += 1;
                let test = if let Some(Type::Named(n, ts)) = named {
                    let tests = self
                        .syms
                        .ir
                        .ast
                        .classes
                        .iter()
                        .enumerate()
                        .filter(|(_, c)| !c.interface && self.syms.derives(c, n))
                        .map(|(i, _)| format!("na_class_of({subject})==&type{i}"))
                        .collect::<Vec<_>>();
                    if tests.is_empty() {
                        "0".to_owned()
                    } else if ts.is_empty() {
                        tests.join(" || ")
                    } else {
                        let owner = self.syms.classes[n.as_str()];
                        let args = ts
                            .iter()
                            .enumerate()
                            .map(|(i, t)| {
                                format!(
                                    "typearg{owner}_{i}({subject}).as.i==({}).as.i",
                                    self.syms.type_token(t, &self.type_vars)
                                )
                            })
                            .collect::<Vec<_>>();
                        format!("({}) && {}", tests.join(" || "), args.join(" && "))
                    }
                } else if let Some(target @ Type::Record(_)) = named {
                    let source = self.syms.type_token(
                        &self.syms.ir.patterns[&(p_outer as *const _ as usize)],
                        &self.type_vars,
                    );
                    let target = self.syms.type_token(target, &self.type_vars);
                    format!("parameter_cast({subject},{source},{target},true).as.i")
                } else {
                    format!("{subject}.tag==NA_REF")
                };
                writeln!(
                    self.code,
                    "int shape_match{label}=({test}); if(shape_match{label}) {{"
                )
                .unwrap();
                for (name, p) in fields {
                    let domain = named
                        .as_ref()
                        .unwrap_or(&self.syms.ir.patterns[&(p_outer as *const _ as usize)]);
                    let concrete = if let Type::Optional(inner) = domain {
                        inner.as_ref()
                    } else {
                        domain
                    };
                    let slot = if let Type::Named(class, _) = concrete {
                        self.syms.ir.classes[class]
                            .fields
                            .iter()
                            .position(|f| f.name == *name)
                    } else {
                        None
                    };
                    let field = if let Some(slot) = slot {
                        self.store(format!("na_field({subject},{slot})"), true)
                    } else {
                        self.record_field(
                            subject,
                            name,
                            &self.syms.ir.patterns[&(p as *const _ as usize)],
                        )
                    };
                    let test = self.pattern(p, field);
                    writeln!(self.code, "shape_match{label} &= ({test});").unwrap();
                }
                self.code.push_str("}\n");
                format!("shape_match{label}")
            }
            Pattern::Payload(parts) => {
                let label = self.label;
                self.label += 1;
                writeln!(self.code, "int tuple_match{label}=1;").unwrap();
                for (i, p) in parts.iter().enumerate() {
                    let field = self.store(format!("na_index({subject},na_int({i}))"), true);
                    let test = self.pattern(p, field);
                    writeln!(self.code, "tuple_match{label} &= ({test});").unwrap();
                }
                format!("tuple_match{label}")
            }
            Pattern::Array(head, rest, tail) => {
                let label = self.label;
                self.label += 1;
                writeln!(self.code,"size_t length{label}=({subject}.tag==NA_NIL)?0:(size_t)na_length({subject}).as.i;").unwrap();
                writeln!(self.code,"int array_match{label}=({subject}.tag!=NA_NIL && length{label}{}{}); if(array_match{label}) {{",
                    if rest.is_some(){">="}else{"=="},head.len()+tail.len()).unwrap();
                for (index, p) in head
                    .iter()
                    .enumerate()
                    .map(|(i, p)| (i.to_string(), p))
                    .chain(
                        tail.iter()
                            .enumerate()
                            .map(|(i, p)| (format!("length{label}-{}", tail.len() - i), p)),
                    )
                {
                    let field = self.store(format!("na_index({subject},na_int({index}))"), true);
                    let test = self.pattern(p, field);
                    writeln!(self.code, "array_match{label} &= ({test});").unwrap();
                }
                if let Some(p) = rest
                    && !matches!(p.as_ref(), Pattern::Any)
                {
                    let slice = self.store(
                        format!(
                            "na_array_slice({subject},{},length{label}-{})",
                            head.len(),
                            tail.len()
                        ),
                        true,
                    );
                    let test = self.pattern(p, slice);
                    writeln!(self.code, "array_match{label} &= ({test});").unwrap();
                }
                self.code.push_str("}\n");
                format!("array_match{label}")
            }
            Pattern::OpenRange(l) | Pattern::Range(l, ..) => {
                let mut domain = &self.syms.ir.patterns[&(p as *const _ as usize)];
                while let Type::Optional(inner) = domain {
                    domain = inner;
                }
                let string = matches!(l.kind, ExprKind::String(_));
                let float = matches!(domain.numeric(), Some(Numeric::Float(_)));
                let mut test = if string {
                    format!("{subject}.tag!=NA_NIL && na_length({subject}).as.i==1")
                } else if float {
                    format!("{subject}.tag==NA_FLOAT")
                } else {
                    format!("{subject}.tag==NA_INT")
                };
                let upper = match p {
                    Pattern::Range(_, r, inclusive) => {
                        Some((if *inclusive { "<=" } else { "<" }, r))
                    }
                    _ => None,
                };
                for (op, bound) in std::iter::once((">=", l)).chain(upper) {
                    let value = self.expr(bound);
                    if string || float {
                        write!(test, " && na_binary(\"{op}\",{subject},{value}).as.i").unwrap();
                    } else {
                        write!(test, " && {subject}.as.i{op}{value}.as.i").unwrap();
                    }
                }
                test
            }
            Pattern::Any => "1".into(),
            Pattern::Bind(n) => {
                self.locals.insert(n.clone(), subject);
                self.cells.remove(n);
                "1".into()
            }
            Pattern::Literal(e) => {
                let v = self.expr(e);
                format!("na_equal({subject},{v})")
            }
            Pattern::Variant(tag, inner) => {
                let ok = tag == "Ok";
                let enum_class = match &self.syms.ir.patterns[&(p as *const _ as usize)] {
                    Type::Named(owner, _) => self
                        .syms
                        .ir
                        .ast
                        .enums
                        .get(owner)
                        .and_then(|vs| vs.iter().find(|(n, _)| n == tag))
                        .map(|(_, n)| self.syms.classes[n.as_str()]),
                    _ => None,
                };
                let guard = enum_class.map_or_else(
                    || format!("{subject}.tag!=NA_NIL && na_is_ok({subject})=={ok}"),
                    |i| format!("na_class_of({subject})==&type{i}"),
                );
                let read = if enum_class.is_some() {
                    format!("na_field({subject},0)")
                } else {
                    format!("na_payload({subject})")
                };
                // Extract only after the tag matches, including for nested variant patterns.
                let label = self.label;
                self.label += 1;
                let payload = self.store("na_nil()".into(), true);
                writeln!(
                    self.code,
                    "int variant{label}=0; if({guard}) {{ {payload}={read};"
                )
                .unwrap();
                let test = self.pattern(inner, payload);
                writeln!(self.code, "variant{label}=({test}); }}").unwrap();
                format!("variant{label}")
            }
        }
    }
}
