use crate::ast::Type;

/// Native scalar formats after resolving target-dependent aliases.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Numeric {
    Signed(u32),
    Float(u32),
}

impl Type {
    pub(crate) fn numeric(&self) -> Option<Numeric> {
        let Type::Named(name, args) = self else {
            return None;
        };
        if !args.is_empty() {
            return None;
        }
        Some(match name.as_str() {
            "int" => Numeric::Signed(usize::BITS),
            "i8" => Numeric::Signed(8),
            "i16" => Numeric::Signed(16),
            "i32" => Numeric::Signed(32),
            "i64" => Numeric::Signed(64),
            "f32" => Numeric::Float(32),
            "float" | "f64" => Numeric::Float(64),
            _ => return None,
        })
    }
}

impl Numeric {
    pub(crate) fn ty(self) -> Type {
        match self {
            Self::Signed(bits) if bits == usize::BITS => Type::named("int"),
            Self::Signed(bits) => Type::named(&format!("i{bits}")),
            Self::Float(64) => Type::named("float"),
            Self::Float(_) => Type::named("f32"),
        }
    }

    pub(crate) fn promotes(self, from: Self) -> bool {
        match (self, from) {
            (Self::Signed(x), Self::Signed(y)) | (Self::Float(x), Self::Float(y)) => x >= y,
            (Self::Float(_), Self::Signed(_)) => true,
            _ => false,
        }
    }

    pub(crate) fn fits(self, n: i64) -> bool {
        match self {
            Self::Signed(bits) if bits < 64 => {
                (-1i64 << (bits - 1)..1i64 << (bits - 1)).contains(&n)
            }
            _ => true,
        }
    }

    pub(crate) fn native_width(self) -> i32 {
        match self {
            Self::Float(n) => -(n as i32),
            Self::Signed(n) => n as i32,
        }
    }
}
