//! C types and the data model of the C55x (large memory model): the smallest addressable unit is a
//! 16-bit word, so `char`, `short` and `int` all have size 1.
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Rank {
    Bool,
    Char,
    Short,
    Int,
    Long,
    LLong,
}

#[derive(Clone, Debug)]
pub enum K {
    Void,
    Int(Rank, bool),
    /// float, double, long double (0, 1, 2) - all 32 bits
    Flt(u8),
    Ptr(Rc<Type>),
    Arr(Rc<Type>, Option<u32>),
    Func(Rc<FuncTy>),
    Struct(Rc<RefCell<Struct>>),
}

pub const CONST: u8 = 1;
pub const VOLATILE: u8 = 2;
pub const IOPORT: u8 = 4;
/// an int that comes from an enum without negative values: unsigned in bit fields
pub const ENUM: u8 = 8;

#[derive(Clone, Debug)]
pub struct Type {
    pub k: K,
    pub q: u8,
}

#[derive(Debug)]
pub struct FuncTy {
    pub ret: Type,
    pub params: Vec<Type>,
    pub varargs: bool,
    /// declared without a prototype
    pub old: bool,
}

#[derive(Debug, Default)]
pub struct Struct {
    pub tag: String,
    pub union: bool,
    pub done: bool,
    pub size: u32,
    pub align: u32,
    pub m: Vec<Member>,
}

#[derive(Clone, Debug)]
pub struct Member {
    pub name: String,
    pub ty: Type,
    pub off: u32,
    /// bit field: (bits right of the field in its container, width)
    pub bits: Option<(u8, u8)>,
}

pub const VOID: Type = Type { k: K::Void, q: 0 };
pub const INT: Type = Type { k: K::Int(Rank::Int, false), q: 0 };
pub const UINT: Type = Type { k: K::Int(Rank::Int, true), q: 0 };
pub const LONG: Type = Type { k: K::Int(Rank::Long, false), q: 0 };
pub const ULONG: Type = Type { k: K::Int(Rank::Long, true), q: 0 };
pub const LLONG: Type = Type { k: K::Int(Rank::LLong, false), q: 0 };
pub const ULLONG: Type = Type { k: K::Int(Rank::LLong, true), q: 0 };
pub const DOUBLE: Type = Type { k: K::Flt(1), q: 0 };
pub const CHAR: Type = Type { k: K::Int(Rank::Char, false), q: 0 };

impl Type {
    pub fn ptr(self) -> Type {
        Type { k: K::Ptr(Rc::new(self)), q: 0 }
    }
    pub fn size(&self) -> u32 {
        match &self.k {
            K::Void | K::Func(_) => 1,
            K::Int(r, _) => match r {
                Rank::Long => 2,
                Rank::LLong => 4,
                _ => 1,
            },
            K::Flt(_) => 2,
            K::Ptr(t) if t.q & IOPORT != 0 => 1,
            K::Ptr(_) => 2,
            K::Arr(t, n) => t.size() * n.unwrap_or(0),
            K::Struct(s) => s.borrow().size,
        }
    }
    pub fn align(&self) -> u32 {
        match &self.k {
            K::Arr(t, _) => t.align(),
            K::Struct(s) => s.borrow().align.max(1),
            _ => self.size().min(2),
        }
    }
    pub fn is_int(&self) -> bool {
        matches!(self.k, K::Int(..))
    }
    pub fn is_flt(&self) -> bool {
        matches!(self.k, K::Flt(_))
    }
    pub fn is_arith(&self) -> bool {
        self.is_int() || self.is_flt()
    }
    pub fn is_ptr(&self) -> bool {
        matches!(self.k, K::Ptr(_))
    }
    pub fn is_scalar(&self) -> bool {
        self.is_arith() || self.is_ptr()
    }
    pub fn is_void(&self) -> bool {
        matches!(self.k, K::Void)
    }
    pub fn is_struct(&self) -> bool {
        matches!(self.k, K::Struct(_))
    }
    pub fn is_func(&self) -> bool {
        matches!(self.k, K::Func(_))
    }
    pub fn is_uns(&self) -> bool {
        matches!(self.k, K::Int(_, true) | K::Int(Rank::Bool, _) | K::Ptr(_))
    }
    pub fn pointee(&self) -> Option<&Type> {
        match &self.k {
            K::Ptr(t) | K::Arr(t, _) => Some(t),
            _ => None,
        }
    }
    pub fn func(&self) -> Option<&Rc<FuncTy>> {
        match &self.k {
            K::Func(f) => Some(f),
            K::Ptr(t) => t.func(),
            _ => None,
        }
    }
    pub fn unqual(&self) -> Type {
        Type { k: self.k.clone(), q: 0 }
    }
    pub fn with(mut self, q: u8) -> Type {
        if let K::Arr(t, n) = &self.k {
            if q != 0 {
                self.k = K::Arr(Rc::new((**t).clone().with(q)), *n);
            }
        }
        self.q |= q;
        self
    }
    /// Bits in a value of integer type.
    pub fn bits(&self) -> u32 {
        match &self.k {
            K::Int(Rank::Long, _) => 32,
            K::Int(Rank::LLong, _) => 40,
            K::Int(..) => 16,
            K::Ptr(t) if t.q & IOPORT != 0 => 16,
            K::Ptr(t) if !t.is_func() => 23,
            _ => 32,
        }
    }
    /// Reduce a value to the range of the type.
    pub fn wrap(&self, v: i64) -> i64 {
        if let K::Int(Rank::Bool, _) = self.k {
            return (v != 0) as i64;
        }
        let s = 64 - self.bits();
        if self.is_uns() {
            ((v << s) as u64 >> s) as i64
        } else {
            v << s >> s
        }
    }
    pub fn promote(&self) -> Type {
        match self.k {
            K::Int(Rank::Bool, _) => INT,
            K::Int(Rank::Char | Rank::Short, u) => Type { k: K::Int(Rank::Int, u), q: 0 },
            _ => self.unqual(),
        }
    }
    pub fn same(&self, o: &Type) -> bool {
        match (&self.k, &o.k) {
            (K::Void, K::Void) => true,
            (K::Int(a, u), K::Int(b, v)) => a == b && u == v,
            (K::Flt(a), K::Flt(b)) => a == b,
            (K::Ptr(a), K::Ptr(b)) => a.same(b),
            (K::Arr(a, n), K::Arr(b, m)) => a.same(b) && (n.is_none() || m.is_none() || n == m),
            (K::Struct(a), K::Struct(b)) => Rc::ptr_eq(a, b),
            (K::Func(a), K::Func(b)) => {
                a.ret.same(&b.ret)
                    && (a.old
                        || b.old
                        || a.varargs == b.varargs
                            && a.params.len() == b.params.len()
                            && a.params.iter().zip(&b.params).all(|(x, y)| x.same(y)))
            }
            _ => false,
        }
    }
    /// Same type including the qualifiers of what is pointed to.
    pub fn exact(&self, o: &Type) -> bool {
        match (&self.k, &o.k) {
            (K::Ptr(a), K::Ptr(b)) => (a.q ^ b.q) & !ENUM == 0 && a.exact(b),
            _ => self.same(o),
        }
    }
    pub fn show(&self) -> String {
        let q = format!(
            "{}{}{}",
            if self.q & CONST != 0 { "const " } else { "" },
            if self.q & VOLATILE != 0 { "volatile " } else { "" },
            if self.q & IOPORT != 0 { "ioport " } else { "" }
        );
        let b = match &self.k {
            K::Void => "void".into(),
            K::Int(r, u) => {
                let n = ["_Bool", "char", "short", "int", "long", "long long"][*r as usize];
                if *u && *r != Rank::Bool { format!("unsigned {n}") } else { n.into() }
            }
            K::Flt(n) => ["float", "double", "long double"][*n as usize].into(),
            K::Ptr(t) => format!("{} *", t.show()),
            K::Arr(t, n) => format!("{}[{}]", t.show(), n.map_or(String::new(), |n| n.to_string())),
            K::Func(f) => format!("{}({})", f.ret.show(), f.params.iter().map(|p| p.show()).collect::<Vec<_>>().join(", ")),
            K::Struct(s) => format!("{} {}", if s.borrow().union { "union" } else { "struct" }, s.borrow().tag),
        };
        q + &b
    }
}

impl Struct {
    pub fn find(&self, n: &str) -> Option<Member> {
        for m in &self.m {
            if m.name == n {
                return Some(m.clone());
            }
            if m.name.is_empty() {
                if let K::Struct(s) = &m.ty.k {
                    if let Some(mut x) = s.borrow().find(n) {
                        x.off += m.off;
                        x.ty = x.ty.with(m.ty.q);
                        return Some(x);
                    }
                }
            }
        }
        None
    }
}

/// Common type of the operands of an arithmetic operator.
pub fn usual(a: &Type, b: &Type) -> Type {
    if let K::Flt(x) = a.k {
        return Type { k: K::Flt(if let K::Flt(y) = b.k { x.max(y) } else { x }), q: 0 };
    }
    if b.is_flt() {
        return b.unqual();
    }
    let (a, b) = (a.promote(), b.promote());
    let (K::Int(r, u), K::Int(s, v)) = (&a.k, &b.k) else { return a };
    let u = if r == s { *u || *v } else if (*r as u8) > *s as u8 { *u } else { *v };
    Type { k: K::Int(if *r as u8 > *s as u8 { *r } else { *s }, u), q: 0 }
}
