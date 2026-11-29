use crate::{
    ast::{Function, Type},
    numeric::Numeric,
};
use std::fmt::Write;

impl Type {
    pub(crate) fn c_type(&self) -> Option<&'static str> {
        if let Some(n) = self.numeric() {
            return Some(match n {
                Numeric::Signed(8) => "int8_t",
                Numeric::Signed(16) => "int16_t",
                Numeric::Signed(32) => "int32_t",
                Numeric::Signed(64) => "int64_t",
                Numeric::Float(32) => "float",
                Numeric::Float(64) => "double",
                _ => return None,
            });
        }
        match self {
            Self::Named(n, args) if args.is_empty() => match n.as_str() {
                "void" => Some("void"),
                "bool" => Some("bool"),
                "string" => Some("const char *"),
                _ => None,
            },
            _ => None,
        }
    }

    fn box_c_value(&self, value: &str) -> String {
        match self.c_type().unwrap() {
            "const char *" => format!("na_string_from_c({value})"),
            "bool" => format!("na_bool({value})"),
            "float" | "double" => format!("na_float({value})"),
            _ => format!("na_int({value})"),
        }
    }

    fn to_c(&self, value: &str) -> String {
        match self.c_type().unwrap() {
            "const char *" => format!("na_string_cstr({value})"),
            "float" | "double" => format!("({value}).as.f"),
            _ => format!("({value}).as.i"),
        }
    }
}

impl Function {
    pub(crate) fn c_signature(&self, name: &str, exported: bool) -> String {
        let ty = self.result.c_type().unwrap();
        let ty = if exported && ty == "const char *" {
            "char *"
        } else {
            ty
        };
        let args = if self.params.is_empty() {
            "void".into()
        } else {
            self.params
                .iter()
                .enumerate()
                .map(|(i, p)| format!("{} a{i}", p.ty.c_type().unwrap()))
                .collect::<Vec<_>>()
                .join(", ")
        };
        format!("{ty} {name}({args})")
    }

    pub(crate) fn emit_foreign(
        &self,
        program: &mut String,
        index: usize,
        symbol: &str,
        library: bool,
        owns_string: bool,
    ) {
        let exported = self.body.is_some();
        let signature = self.c_signature(&format!("na_foreign{index}"), exported || owns_string);
        let visibility = if library && exported {
            format!(" NA_NAMED_EXPORT(\"{symbol}\")")
        } else {
            String::new()
        };
        writeln!(
            program,
            "{signature} __asm__(NA_LABEL(__USER_LABEL_PREFIX__) \"{symbol}\"){visibility};"
        )
        .unwrap();
        if !exported {
            let args = self
                .params
                .iter()
                .enumerate()
                .map(|(i, p)| p.ty.to_c(&format!("args[{i}]")))
                .collect::<Vec<_>>()
                .join(",");
            let call = format!("na_foreign{index}({args})");
            let result = if self.result.c_type() == Some("void") {
                format!("{call}; return na_nil();")
            } else if owns_string {
                format!(
                    "char *owned={call}; NaValue value=na_string_from_c(owned); free(owned); return value;"
                )
            } else {
                format!("return {};", self.result.box_c_value(&call))
            };
            writeln!(
                program,
                "static NaValue fn{index}(NaValue self,const NaValue *args) {{ {result} }}"
            )
            .unwrap();
            return;
        }
        writeln!(program, "{signature} {{").unwrap();
        if library {
            program.push_str("NA_LIBRARY_ENTER();\n");
        }
        writeln!(
            program,
            "NaValue args[{}]={{0}}; NaFrame frame; na_enter(&frame,args,{},NULL);",
            self.params.len().max(1),
            self.params.len()
        )
        .unwrap();
        for (i, p) in self.params.iter().enumerate() {
            writeln!(program, "args[{i}]={};", p.ty.box_c_value(&format!("a{i}"))).unwrap();
        }
        writeln!(program, "NaValue result=fn{index}(na_nil(),args);").unwrap();
        match self.result.c_type().unwrap() {
            "void" => {}
            "const char *" => program.push_str("char *returned=na_string_copy_c(result);\n"),
            ty => writeln!(program, "{ty} returned={};", self.result.to_c("result")).unwrap(),
        }
        program.push_str("na_leave(&frame);\n");
        if library {
            program.push_str("NA_LIBRARY_LEAVE();\n");
        }
        if self.result.c_type() != Some("void") {
            program.push_str("return returned;\n");
        }
        program.push_str("}\n");
    }
}
