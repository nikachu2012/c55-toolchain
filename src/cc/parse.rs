//! Parser and semantic analysis: tokens to typed syntax tree.
use super::ast::*;
use super::pp::{self, Error, Pos, Tok, T};
use super::types::*;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

type R<X> = Result<X, Error>;

#[derive(Clone)]
enum Sym {
    Typedef(Type),
    Enum(i64),
    Local(usize),
    /// assembler name and type
    Global(String, Type),
}

#[derive(Clone, Copy, PartialEq, Default, Debug)]
enum Sc {
    #[default]
    None,
    Typedef,
    Extern,
    Static,
    Auto,
    Register,
}

#[derive(Default)]
struct Spec {
    sc: Sc,
    inline: bool,
    attr: Attr,
}

/// What is known about a file scope name.
struct GInfo {
    ty: Type,
    is_static: bool,
    inline: bool,
    defined: bool,
    used: bool,
    attr: Attr,
}

pub struct Parser<'a> {
    t: &'a [Tok],
    i: usize,
    scopes: Vec<BTreeMap<String, Sym>>,
    tags: Vec<BTreeMap<String, Type>>,
    globals: BTreeMap<String, GInfo>,
    order: Vec<String>,
    pub items: Vec<Item>,
    strings: BTreeMap<Vec<u16>, String>,
    pub warnings: Vec<(Pos, String)>,
    // state of the function being parsed
    locals: Vec<Local>,
    ret: Type,
    fname: String,
    varargs: bool,
    nstatic: usize,
    nstr: usize,
    pragmas: Vec<(String, String, String)>,
    depth: u32,
    cases: Vec<Vec<i64>>,
}

const TYPE_WORDS: &[&str] = &[
    "void", "char", "short", "int", "long", "float", "double", "signed", "unsigned", "_Bool", "struct", "union", "enum",
    "const", "volatile", "restrict", "__restrict", "__restrict__", "ioport", "__ioport", "onchip", "__onchip", "typedef",
    "extern", "static", "auto", "register", "inline", "__inline", "__inline__", "interrupt", "__interrupt", "_Noreturn",
    "__attribute__", "__signed__", "__const", "__volatile__", "__extension__", "typeof", "__typeof__",
];

const KEYWORDS: &[&str] = &[
    "if", "else", "while", "do", "for", "switch", "case", "default", "break", "continue", "goto", "return", "sizeof",
];

/// `near` and `far` are qualifiers without effect, but also ordinary names: remove them where they
/// stand before a name or, after a name, before `*`.
pub fn drop_near_far(t: &mut Vec<Tok>) {
    let mut k = 0;
    while k + 1 < t.len() {
        if t[k].t == T::Id
            && matches!(&*t[k].s, "near" | "far")
            && (t[k + 1].t == T::Id || &*t[k + 1].s == "*" && k > 0 && t[k - 1].t == T::Id && !KEYWORDS.contains(&&*t[k - 1].s))
        {
            t.remove(k);
        } else {
            k += 1;
        }
    }
}

pub fn num(ty: Type, v: i64, pos: Pos) -> Node {
    let v = ty.wrap(v);
    Node { ty, k: N::Int(v), pos }
}

pub fn fbits(v: f64) -> u32 {
    (v as f32).to_bits()
}

impl<'a> Parser<'a> {
    pub fn new(t: &'a [Tok]) -> Self {
        Parser {
            t,
            i: 0,
            scopes: vec![BTreeMap::new()],
            tags: vec![BTreeMap::new()],
            globals: BTreeMap::new(),
            order: vec![],
            items: vec![],
            strings: BTreeMap::new(),
            warnings: vec![],
            locals: vec![],
            ret: VOID,
            fname: String::new(),
            varargs: false,
            nstatic: 0,
            nstr: 0,
            pragmas: vec![],
            depth: 0,
            cases: vec![],
        }
    }

    // ------------------------------------------------------------ tokens

    fn cur(&self) -> &'a Tok {
        &self.t[self.i.min(self.t.len() - 1)]
    }
    fn nth(&self, n: usize) -> &'a Tok {
        &self.t[(self.i + n).min(self.t.len() - 1)]
    }
    fn pos(&self) -> Pos {
        self.cur().pos
    }
    fn is(&self, s: &str) -> bool {
        self.cur().is(s)
    }
    fn eat(&mut self, s: &str) -> bool {
        let r = self.is(s);
        self.i += r as usize;
        r
    }
    fn need(&mut self, s: &str) -> R<()> {
        if self.eat(s) {
            return Ok(());
        }
        self.err(format!("expected '{s}' before '{}'", self.cur().s))
    }
    fn err<X>(&self, m: impl Into<String>) -> R<X> {
        Err(Error(self.pos(), m.into()))
    }
    fn warn(&mut self, p: Pos, m: impl Into<String>) {
        self.warnings.push((p, m.into()));
    }
    fn ident(&mut self) -> R<String> {
        let t = self.cur();
        if t.t != T::Id || KEYWORDS.contains(&&*t.s) || TYPE_WORDS.contains(&&*t.s) {
            return self.err(format!("expected a name before '{}'", t.s));
        }
        self.i += 1;
        Ok(t.s.to_string())
    }
    fn lookup(&self, n: &str) -> Option<&Sym> {
        self.scopes.iter().rev().find_map(|s| s.get(n))
    }
    fn is_type(&self, t: &Tok) -> bool {
        t.t == T::Id && (TYPE_WORDS.contains(&&*t.s) || matches!(self.lookup(&t.s), Some(Sym::Typedef(_))))
    }

    // ------------------------------------------------------------ declarations

    fn attributes(&mut self, a: &mut Attr) -> R<()> {
        while self.eat("__attribute__") {
            self.need("(")?;
            self.need("(")?;
            while !self.eat(")") {
                if self.eat(",") {
                    continue;
                }
                let n = self.cur().s.trim_matches('_').to_string();
                self.i += 1;
                let mut args = vec![];
                if self.eat("(") {
                    while !self.eat(")") {
                        if self.eat(",") {
                            continue;
                        }
                        if self.cur().t == T::Str {
                            let s = pp::unescape(&self.cur().s).unwrap_or_default();
                            args.push(String::from_utf16_lossy(&s));
                            self.i += 1;
                        } else {
                            args.push(self.const_expr()?.to_string());
                        }
                    }
                }
                match &*n {
                    "section" => a.section = args.into_iter().next(),
                    "aligned" => a.align = args.first().and_then(|x| x.parse().ok()),
                    "interrupt" => a.interrupt = true,
                    "weak" => a.weak = true,
                    "noinline" => a.noinline = true,
                    "used" => a.used = true,
                    _ => {}
                }
            }
            self.need(")")?;
        }
        Ok(())
    }

    fn spec(&mut self) -> R<(Type, Spec)> {
        let mut sp = Spec::default();
        let mut q = 0;
        let mut ty: Option<Type> = None;
        let (mut long, mut short, mut sign, mut base) = (0, false, None, None);
        let start = self.pos();
        loop {
            let t = self.cur();
            if t.t != T::Id {
                break;
            }
            match &*t.s {
                "const" | "__const" => q |= CONST,
                "volatile" | "__volatile__" => q |= VOLATILE,
                "ioport" | "__ioport" => q |= IOPORT,
                "restrict" | "__restrict" | "__restrict__" | "onchip" | "__onchip" | "_Noreturn"
                | "__extension__" => {}
                "typedef" | "extern" | "static" | "auto" | "register" => {
                    let s = match &*t.s {
                        "typedef" => Sc::Typedef,
                        "extern" => Sc::Extern,
                        "static" => Sc::Static,
                        "auto" => Sc::Auto,
                        _ => Sc::Register,
                    };
                    if sp.sc != Sc::None {
                        return self.err("more than one storage class");
                    }
                    sp.sc = s;
                }
                "inline" | "__inline" | "__inline__" => sp.inline = true,
                "interrupt" | "__interrupt" => sp.attr.interrupt = true,
                "__attribute__" => {
                    self.attributes(&mut sp.attr)?;
                    continue;
                }
                "long" => long += 1,
                "short" => short = true,
                "signed" | "__signed__" => sign = Some(false),
                "unsigned" => sign = Some(true),
                "void" | "char" | "int" | "float" | "double" | "_Bool" => {
                    if base.is_some() || ty.is_some() {
                        return self.err("two data types in one declaration");
                    }
                    base = Some(&*t.s);
                }
                "struct" | "union" => {
                    ty = Some(self.struct_spec()?);
                    continue;
                }
                "enum" => {
                    ty = Some(self.enum_spec()?);
                    continue;
                }
                "typeof" | "__typeof__" => {
                    self.i += 1;
                    self.need("(")?;
                    ty = Some(if self.is_type(self.cur()) { self.type_name()? } else { self.expr()?.ty });
                    self.need(")")?;
                    continue;
                }
                n => {
                    if ty.is_some() || base.is_some() || long > 0 || short || sign.is_some() {
                        break;
                    }
                    match self.lookup(n) {
                        Some(Sym::Typedef(t)) => ty = Some(t.clone()),
                        _ => break,
                    }
                }
            }
            self.i += 1;
        }
        let k = if let Some(t) = ty {
            if long > 0 || short || sign.is_some() || base.is_some() {
                return Err(Error(start, "invalid combination of type names".into()));
            }
            t
        } else {
            let u = sign.unwrap_or(false);
            let k = match base {
                Some("void") => K::Void,
                Some("_Bool") => K::Int(Rank::Bool, true),
                Some("float") => K::Flt(0),
                Some("double") => K::Flt(1 + (long > 0) as u8),
                Some("char") => K::Int(Rank::Char, u),
                None if long == 0 && !short && sign.is_none() => {
                    if sp.sc == Sc::None && q == 0 && !sp.inline && !sp.attr.interrupt {
                        return self.err(format!("expected a type before '{}'", self.cur().s));
                    }
                    K::Int(Rank::Int, false)
                }
                _ => K::Int(
                    match long {
                        0 if short => Rank::Short,
                        0 => Rank::Int,
                        1 => Rank::Long,
                        _ => Rank::LLong,
                    },
                    u,
                ),
            };
            Type { k, q: 0 }
        };
        Ok((k.with(q), sp))
    }

    fn struct_spec(&mut self) -> R<Type> {
        let union = self.is("union");
        self.i += 1;
        let mut attr = Attr::default();
        self.attributes(&mut attr)?;
        let tag = if self.cur().t == T::Id { Some(self.ident()?) } else { None };
        let body = self.is("{");
        let mk = |tag: &str| Type {
            k: K::Struct(Rc::new(RefCell::new(Struct { tag: tag.into(), union, ..Default::default() }))),
            q: 0,
        };
        let ty = match &tag {
            Some(t) => {
                let last = self.tags.len() - 1;
                let found = if body || self.nth(0).is(";") {
                    self.tags[last].get(t).cloned()
                } else {
                    self.tags.iter().rev().find_map(|s| s.get(t)).cloned()
                };
                match found {
                    Some(x) => x,
                    None => {
                        let x = mk(t);
                        self.tags[last].insert(t.clone(), x.clone());
                        x
                    }
                }
            }
            None if body => mk("<unnamed>"),
            None => return self.err("struct without a name or members"),
        };
        let K::Struct(s) = &ty.k else { return self.err("this tag names something else") };
        if s.borrow().union != union {
            return self.err("this tag names something else");
        }
        if !body {
            return Ok(ty);
        }
        if s.borrow().done {
            return self.err(format!("'{}' is already defined", s.borrow().tag));
        }
        self.i += 1;
        let mut out = Struct { union, done: true, align: 1, tag: s.borrow().tag.clone(), ..Default::default() };
        // position in bits
        let mut at = 0u32;
        let mut end = 0u32;
        while !self.eat("}") {
            if self.cur().t == T::Pragma || self.eat(";") {
                self.i += (self.cur().t == T::Pragma) as usize;
                continue;
            }
            let (base, _) = self.spec()?;
            if self.is(";") {
                // unnamed struct or union member
                if base.is_struct() {
                    self.member(&mut out, &mut at, String::new(), base, None)?;
                    end = end.max(at);
                    at = if union { 0 } else { at };
                }
                self.i += 1;
                continue;
            }
            loop {
                let (n, t) = if self.is(":") { (String::new(), base.clone()) } else { self.declarator(base.clone())? };
                let w = if self.eat(":") { Some(self.const_expr()?) } else { None };
                self.attributes(&mut Attr::default())?;
                if t.is_func() || t.is_void() {
                    return self.err(format!("member '{n}' has an invalid type"));
                }
                self.member(&mut out, &mut at, n, t, w)?;
                end = end.max(at);
                at = if union { 0 } else { at };
                if !self.eat(",") {
                    break;
                }
            }
            self.need(";")?;
        }
        self.attributes(&mut attr)?;
        let a = out.align * 16;
        out.size = ((end + a - 1) / a * a / 16).max(1);
        *s.borrow_mut() = out;
        Ok(ty)
    }

    fn member(&mut self, s: &mut Struct, at: &mut u32, name: String, ty: Type, w: Option<i64>) -> R<()> {
        if !name.is_empty() && s.find(&name).is_some() {
            return self.err(format!("duplicate member '{name}'"));
        }
        let up = |v: u32, a: u32| (v + a - 1) / a * a;
        if let Some(w) = w {
            // other compilers read enum fields without sign as well
            let ty = if ty.q & ENUM != 0 { Type { q: ty.q & !ENUM, ..UINT } } else { ty };
            // bit fields fill their container from the most significant bit
            let c = ty.bits();
            if !ty.is_int() || c > 32 || w < 0 || w as u32 > c || w == 0 && !name.is_empty() {
                return self.err("invalid bit field");
            }
            let w = w as u32;
            if w == 0 {
                *at = up(*at, c);
                return Ok(());
            }
            if *at % c + w > c {
                *at = up(*at, c);
            }
            let off = *at / c * (c / 16);
            if !name.is_empty() {
                s.align = s.align.max(ty.align());
                s.m.push(Member { name, ty, off, bits: Some(((c - *at % c - w) as u8, w as u8)) });
            }
            *at += w;
            return Ok(());
        }
        let a = ty.align();
        s.align = s.align.max(a);
        *at = up(*at, a * 16);
        s.m.push(Member { name, off: *at / 16, bits: None, ty: ty.clone() });
        *at += ty.size() * 16;
        Ok(())
    }

    fn enum_spec(&mut self) -> R<Type> {
        self.i += 1;
        let tag = if self.cur().t == T::Id { Some(self.ident()?) } else { None };
        if self.eat("{") {
            let mut v = 0i64;
            let mut vals = vec![];
            while !self.eat("}") {
                let n = self.ident()?;
                if self.eat("=") {
                    v = self.const_expr()?;
                }
                self.scopes.last_mut().unwrap().insert(n.clone(), Sym::Enum(v));
                vals.push(v);
                v += 1;
                if !self.eat(",") {
                    self.need("}")?;
                    break;
                }
            }
            // like the vendor's compiler: a long type is used only when int is too small
            let (lo, hi) = (vals.iter().min().copied().unwrap_or(0), vals.iter().max().copied().unwrap_or(0));
            let ty = if lo >= -32768 && hi <= 32767 {
                Type { q: if lo >= 0 { ENUM } else { 0 }, ..INT }
            } else if lo >= 0 && hi <= 65535 {
                UINT
            } else if hi < 1 << 31 {
                LONG
            } else {
                ULONG
            };
            if let Some(t) = tag {
                self.tags.last_mut().unwrap().insert(t, ty.clone());
            }
            return Ok(ty);
        }
        let Some(t) = tag else { return self.err("enum without a name or values") };
        Ok(self.tags.iter().rev().find_map(|s| s.get(&t)).cloned().unwrap_or(INT))
    }

    /// Declarator; an abstract one returns an empty name.
    fn declarator(&mut self, base: Type) -> R<(String, Type)> {
        let mut params = vec![];
        self.declarator_p(base, &mut params)
    }

    fn declarator_p(&mut self, mut base: Type, pnames: &mut Vec<String>) -> R<(String, Type)> {
        self.attributes(&mut Attr::default())?;
        while self.eat("*") {
            base = base.ptr();
            loop {
                let t = self.cur();
                match &*t.s {
                    "const" | "__const" => base.q |= CONST,
                    "volatile" | "__volatile__" => base.q |= VOLATILE,
                    "ioport" => return self.err("'ioport' after '*' is not supported"),
                    "restrict" | "__restrict" | "__restrict__" | "onchip" | "__onchip" => {}
                    "__attribute__" => {
                        self.attributes(&mut Attr::default())?;
                        continue;
                    }
                    _ => break,
                }
                if t.t != T::Id {
                    break;
                }
                self.i += 1;
            }
        }
        if self.is("(") && (!self.is_type(self.nth(1)) || self.nth(1).is("__attribute__")) && !self.nth(1).is(")") {
            // parenthesised: the suffix applies first
            self.i += 1;
            let inner = self.i;
            let mut d = 1;
            while d > 0 {
                if self.cur().t == T::Eof {
                    return self.err("missing ')'");
                }
                d += self.is("(") as i32 - self.is(")") as i32;
                self.i += 1;
            }
            let t = self.suffix(base, &mut vec![])?;
            let end = self.i;
            self.i = inner;
            let r = self.declarator_p(t, pnames)?;
            self.need(")")?;
            self.i = end;
            return Ok(r);
        }
        let n = if self.cur().t == T::Id && !TYPE_WORDS.contains(&&*self.cur().s) { self.ident()? } else { String::new() };
        let t = self.suffix(base, pnames)?;
        Ok((n, t))
    }

    fn suffix(&mut self, base: Type, pnames: &mut Vec<String>) -> R<Type> {
        if self.eat("[") {
            while matches!(&*self.cur().s, "static" | "const" | "restrict" | "volatile") {
                self.i += 1;
            }
            if self.is("*") && self.nth(1).is("]") {
                self.i += 1;
            }
            let n = if self.is("]") { None } else { Some(self.const_expr()?) };
            self.need("]")?;
            let t = self.suffix(base, &mut vec![])?;
            if let Some(n) = n {
                if n < 0 || n * t.size() as i64 > 0x7f_ffff {
                    return self.err("invalid array size");
                }
            }
            if t.is_func() || t.is_void() {
                return self.err("invalid array element type");
            }
            let q = t.q;
            return Ok(Type { k: K::Arr(Rc::new(t), n.map(|n| n as u32)), q });
        }
        if self.eat("(") {
            let mut f = FuncTy { ret: VOID, params: vec![], varargs: false, old: false };
            pnames.clear();
            if self.eat(")") {
                f.old = true;
            } else if self.is("void") && self.nth(1).is(")") {
                self.i += 2;
            } else if self.cur().t == T::Id && !self.is_type(self.cur()) {
                // K&R definition: names now, types later
                f.old = true;
                loop {
                    pnames.push(self.ident()?);
                    f.params.push(INT);
                    if !self.eat(",") {
                        break;
                    }
                }
                self.need(")")?;
            } else {
                loop {
                    if self.eat("...") {
                        f.varargs = true;
                        break;
                    }
                    let (b, _) = self.spec()?;
                    let (n, t) = self.declarator(b)?;
                    self.attributes(&mut Attr::default())?;
                    pnames.push(n);
                    f.params.push(decay_type(&t));
                    if !self.eat(",") {
                        break;
                    }
                }
                self.need(")")?;
            }
            f.ret = self.suffix(base, &mut vec![])?;
            if f.ret.is_func() || matches!(f.ret.k, K::Arr(..)) {
                return self.err("a function cannot return a function or an array");
            }
            return Ok(Type { k: K::Func(Rc::new(f)), q: 0 });
        }
        Ok(base)
    }

    fn type_name(&mut self) -> R<Type> {
        let (b, _) = self.spec()?;
        let (n, t) = self.declarator(b)?;
        if !n.is_empty() {
            return self.err("unexpected name in type");
        }
        Ok(t)
    }

    fn check_complete(&self, t: &Type, pos: Pos) -> R<()> {
        let mut t = t;
        while let K::Arr(e, _) = &t.k {
            t = e;
        }
        match &t.k {
            K::Void => Err(Error(pos, "variable of type void".into())),
            K::Struct(s) if !s.borrow().done => Err(Error(pos, format!("'{}' is not defined", t.show()))),
            _ => Ok(()),
        }
    }

    pub fn unit(&mut self) -> R<()> {
        while self.cur().t != T::Eof {
            self.external()?;
        }
        // tentative definitions, and names defined elsewhere
        for n in std::mem::take(&mut self.order) {
            let g = &self.globals[&n];
            if g.defined {
                continue;
            }
            if g.attr.weak || g.ty.is_func() || g.attr.section.as_deref() == Some("\0extern") {
                if g.used {
                    self.items.push(Item::Extern(n));
                }
                continue;
            }
            let mut ty = g.ty.clone();
            if let K::Arr(t, None) = &ty.k {
                ty = Type { k: K::Arr(t.clone(), Some(1)), q: ty.q };
            }
            let (is_static, attr) = (g.is_static, g.attr.clone());
            self.check_complete(&ty, Pos::default())?;
            self.items.push(Item::Global(Global { name: n, ty, init: None, is_static, attr }));
        }
        // functions that nobody uses
        let g = &self.globals;
        let used: std::collections::BTreeSet<String> = {
            let mut used: std::collections::BTreeSet<String> = Default::default();
            let mut uses: BTreeMap<&str, Vec<String>> = BTreeMap::new();
            let mut work = vec![];
            for i in &self.items {
                match i {
                    Item::Func(f) => {
                        let mut v = vec![];
                        sym_uses(&f.body, &mut v);
                        uses.insert(&f.name, v);
                        if !(f.is_static || g[&f.name].inline) || f.attr.interrupt {
                            work.push(f.name.clone());
                        }
                    }
                    Item::Global(Global { init: Some(v), .. }) => {
                        for d in v {
                            if let Data::Addr(s, _) | Data::Addr16(s, _) = d {
                                work.push(s.clone());
                            }
                        }
                    }
                    _ => {}
                }
            }
            while let Some(n) = work.pop() {
                if used.insert(n.clone()) {
                    if let Some(v) = uses.get(&*n) {
                        work.extend(v.iter().cloned());
                    }
                }
            }
            used
        };
        self.items.retain(|i| !matches!(i, Item::Func(f) if !used.contains(&f.name)));
        self.items.retain(|i| !matches!(i, Item::Extern(n) if !used.contains(n)));
        Ok(())
    }

    fn pragma(&mut self) {
        let t = self.cur();
        self.i += 1;
        let s = &*t.s;
        let (n, a) = match s.split_once('(') {
            Some((n, a)) => (n.trim(), a.trim_end().trim_end_matches(';').trim_end_matches(')')),
            None => (s.split_whitespace().next().unwrap_or(""), ""),
        };
        let a: Vec<String> = a.split(',').map(|x| x.trim().trim_matches('"').to_string()).collect();
        match n {
            "CODE_SECTION" | "DATA_SECTION" | "DATA_ALIGN" | "INTERRUPT" | "FUNC_EXT_CALLED" | "FUNC_CANNOT_INLINE" => {
                let v = a.get(1).cloned().unwrap_or_default();
                self.pragmas.push((n.into(), a[0].clone(), v));
            }
            "MUST_ITERATE" | "UNROLL" | "FUNC_IS_PURE" | "FUNC_IS_SYSTEM" | "FUNC_NEVER_RETURNS"
            | "FUNC_NO_GLOBAL_ASG" | "FUNC_NO_IND_ASG" | "diag_suppress" | "diag_default" | "diag_remark"
            | "diag_warning" | "CHECK_MISRA" | "RESET_MISRA" => {}
            _ => self.warn(t.pos, format!("ignoring #pragma {n}")),
        }
    }

    fn apply_pragmas(&self, n: &str, a: &mut Attr) {
        for (k, name, v) in &self.pragmas {
            if name == n {
                match &**k {
                    "CODE_SECTION" | "DATA_SECTION" => a.section = Some(v.clone()),
                    "DATA_ALIGN" => a.align = v.parse().ok(),
                    "INTERRUPT" => a.interrupt = true,
                    "FUNC_EXT_CALLED" => a.used = true,
                    "FUNC_CANNOT_INLINE" => a.noinline = true,
                    _ => {}
                }
            }
        }
    }

    fn asm_text(&mut self) -> R<String> {
        self.i += 1;
        self.eat("volatile");
        self.need("(")?;
        let mut s = vec![];
        while self.cur().t == T::Str {
            s.extend(pp::unescape(&self.cur().s).unwrap_or_default());
            self.i += 1;
        }
        if self.is(":") {
            return self.err("operands in asm() are not supported");
        }
        self.need(")")?;
        self.need(";")?;
        Ok(String::from_utf16_lossy(&s))
    }

    fn external(&mut self) -> R<()> {
        if self.cur().t == T::Pragma {
            self.pragma();
            return Ok(());
        }
        if self.eat(";") {
            return Ok(());
        }
        if self.is("asm") || self.is("__asm") || self.is("__asm__") {
            let s = self.asm_text()?;
            self.items.push(Item::Asm(s));
            return Ok(());
        }
        let implicit = self.cur().t == T::Id && !self.is_type(self.cur()) && self.nth(1).is("(");
        let (base, sp) = if implicit { (INT, Spec::default()) } else { self.spec()? };
        if self.eat(";") {
            return Ok(());
        }
        let mut first = true;
        loop {
            let pos = self.pos();
            let mut names = vec![];
            let (n, mut ty) = self.declarator_p(base.clone(), &mut names)?;
            if n.is_empty() {
                return self.err("declaration without a name");
            }
            let mut attr = sp.attr.clone();
            self.attributes(&mut attr)?;
            if first && ty.is_func() && !self.is(";") && !self.is(",") && !self.is("=") {
                return self.function(n, ty, names, sp, attr, pos);
            }
            first = false;
            if sp.sc == Sc::Typedef {
                self.scopes[0].insert(n, Sym::Typedef(ty));
            } else {
                let init = self.is("=");
                self.declare(&n, &ty, &sp, &attr, sp.sc == Sc::Extern && !init, pos)?;
                if init {
                    self.i += 1;
                    self.check_complete(&ty, pos)?;
                    let d = self.global_init(&mut ty)?;
                    let g = self.globals.get_mut(&n).unwrap();
                    if g.defined {
                        return Err(Error(pos, format!("'{n}' is already defined")));
                    }
                    g.defined = true;
                    g.ty = ty.clone();
                    let (is_static, attr) = (g.is_static, g.attr.clone());
                    self.scopes[0].insert(n.clone(), Sym::Global(n.clone(), ty.clone()));
                    self.items.push(Item::Global(Global { name: n, ty, init: Some(d), is_static, attr }));
                }
            }
            if !self.eat(",") {
                break;
            }
        }
        self.need(";")
    }

    fn declare(&mut self, n: &str, ty: &Type, sp: &Spec, attr: &Attr, ext: bool, pos: Pos) -> R<()> {
        let mut attr = attr.clone();
        self.apply_pragmas(n, &mut attr);
        attr.inline |= sp.inline;
        let mut ty = ty.clone();
        if let Some(g) = self.globals.get_mut(n) {
            if !g.ty.same(&ty) {
                return Err(Error(pos, format!("'{n}' is redeclared as '{}', it was '{}'", ty.show(), g.ty.show())));
            }
            // keep the more complete type
            let keep = matches!(ty.k, K::Arr(_, None)) || ty.func().map_or(false, |f| f.old);
            if keep {
                ty = g.ty.clone();
            }
            g.ty = ty.clone();
            g.inline &= sp.inline;
            g.is_static |= sp.sc == Sc::Static;
            if attr.section.is_some() {
                g.attr.section = attr.section;
            } else if !ext && g.attr.section.as_deref() == Some("\0extern") {
                g.attr.section = None;
            }
            g.attr.align = attr.align.or(g.attr.align);
            g.attr.interrupt |= attr.interrupt;
            g.attr.weak |= attr.weak;
            g.attr.noinline |= attr.noinline;
            g.attr.inline |= attr.inline;
            g.attr.used |= attr.used;
        } else {
            if ext && attr.section.is_none() {
                attr.section = Some("\0extern".into());
            }
            self.order.push(n.to_string());
            self.globals.insert(
                n.to_string(),
                GInfo {
                    ty: ty.clone(),
                    is_static: sp.sc == Sc::Static,
                    inline: sp.inline,
                    defined: false,
                    used: false,
                    attr,
                },
            );
        }
        self.scopes[0].insert(n.to_string(), Sym::Global(n.to_string(), ty));
        Ok(())
    }

    fn new_local(&mut self, name: &str, ty: Type) -> usize {
        let mem = !ty.is_scalar() || ty.q & VOLATILE != 0;
        self.locals.push(Local { name: name.into(), ty, mem });
        self.locals.len() - 1
    }

    fn function(&mut self, n: String, ty: Type, names: Vec<String>, sp: Spec, attr: Attr, pos: Pos) -> R<()> {
        let K::Func(f) = &ty.k else { unreachable!() };
        let mut ptypes = f.params.clone();
        if f.old && !names.is_empty() {
            while !self.is("{") {
                let (b, _) = self.spec()?;
                loop {
                    let (pn, t) = self.declarator(b.clone())?;
                    match names.iter().position(|x| *x == pn) {
                        Some(k) => ptypes[k] = decay_type(&t),
                        None => return self.err(format!("'{pn}' is not a parameter")),
                    }
                    if !self.eat(",") {
                        break;
                    }
                }
                self.need(";")?;
            }
            // unprototyped calls pass promoted arguments; all promotions keep the register class
        }
        // an old-style definition does give the parameter types to later callers
        let old = f.old && !names.is_empty();
        let fty = Type { k: K::Func(Rc::new(FuncTy { ret: f.ret.clone(), params: ptypes.clone(), varargs: f.varargs, old })), q: 0 };
        self.declare(&n, &fty, &sp, &attr, false, pos)?;
        let g = self.globals.get_mut(&n).unwrap();
        if g.defined {
            return Err(Error(pos, format!("'{n}' is already defined")));
        }
        g.defined = true;
        let (is_static, attr) = (g.is_static, g.attr.clone());
        self.need("{")?;
        self.locals.clear();
        self.ret = f.ret.clone();
        self.fname = n.clone();
        self.varargs = f.varargs;
        self.scopes.push(BTreeMap::new());
        self.tags.push(BTreeMap::new());
        let mut params = vec![];
        for (k, t) in ptypes.into_iter().enumerate() {
            let name = names.get(k).cloned().unwrap_or_default();
            self.check_complete(&t, pos)?;
            let id = self.new_local(&name, t);
            params.push(id);
            if !name.is_empty() {
                self.scopes.last_mut().unwrap().insert(name, Sym::Local(id));
            }
        }
        let body = self.block_rest()?;
        self.scopes.pop();
        self.tags.pop();
        let locals = std::mem::take(&mut self.locals);
        self.items.push(Item::Func(Function { name: n, ty: fty, params, locals, body: S::Block(body), attr, is_static, pos }));
        Ok(())
    }

    fn local_decl(&mut self, out: &mut Vec<S>) -> R<()> {
        let (base, sp) = self.spec()?;
        if self.eat(";") {
            return Ok(());
        }
        loop {
            let pos = self.pos();
            let (n, mut ty) = self.declarator(base.clone())?;
            if n.is_empty() {
                return self.err("declaration without a name");
            }
            let mut attr = sp.attr.clone();
            self.attributes(&mut attr)?;
            let put = |p: &mut Self, s: Sym| {
                p.scopes.last_mut().unwrap().insert(n.clone(), s);
            };
            if sp.sc == Sc::Typedef {
                put(self, Sym::Typedef(ty));
            } else if ty.is_func() || sp.sc == Sc::Extern {
                let keep = self.scopes[0].get(&n).cloned();
                self.declare(&n, &ty, &sp, &attr, true, pos)?;
                let s = self.scopes[0][&n].clone();
                if keep.is_none() {
                    self.scopes[0].remove(&n);
                }
                put(self, s);
            } else if sp.sc == Sc::Static {
                self.nstatic += 1;
                let g = format!("{n}${}", self.nstatic);
                put(self, Sym::Global(g.clone(), ty.clone()));
                self.apply_pragmas(&n, &mut attr);
                let init = if self.eat("=") { Some(self.global_init(&mut ty)?) } else { None };
                self.check_complete(&ty, pos)?;
                self.scopes.last_mut().unwrap().insert(n.clone(), Sym::Global(g.clone(), ty.clone()));
                self.items.push(Item::Global(Global { name: g, ty, init, is_static: true, attr }));
            } else {
                let id = self.new_local(&n, ty.clone());
                put(self, Sym::Local(id));
                if self.eat("=") {
                    self.check_incomplete_ok(&ty, pos)?;
                    let init = self.local_init(id)?;
                    out.push(init);
                }
                let ty = self.locals[id].ty.clone();
                self.check_complete(&ty, pos)?;
                if matches!(ty.k, K::Arr(_, None)) {
                    return Err(Error(pos, format!("size of array '{n}' is missing")));
                }
            }
            if !self.eat(",") {
                break;
            }
        }
        self.need(";")
    }

    fn check_incomplete_ok(&self, t: &Type, pos: Pos) -> R<()> {
        self.check_complete(t, pos)
    }

    // ------------------------------------------------------------ initialisers

    fn local_init(&mut self, id: usize) -> R<S> {
        let mut ty = self.locals[id].ty.clone();
        let pos = self.pos();
        let var = |ty: &Type| Node { ty: ty.clone(), k: N::Var(id), pos };
        if ty.is_scalar() || !self.is("{") && self.cur().t != T::Str && ty.is_struct() {
            let braces = self.eat("{");
            let e = self.assign()?;
            if braces {
                self.eat(",");
                self.need("}")?;
            }
            let e = self.convert(e, &ty.unqual())?;
            let a = Node { ty: ty.clone(), k: N::Assign(Box::new(var(&ty)), Box::new(e)), pos };
            return Ok(S::Init(id, false, vec![a]));
        }
        let v = self.init_list(&mut ty)?;
        self.locals[id].ty = ty.clone();
        let mut out = vec![];
        for (off, t, bits, e) in v {
            let m = Node { ty: t.unqual(), k: N::Member(Box::new(var(&ty)), off, bits), pos };
            out.push(Node { ty: t, k: N::Assign(Box::new(m), Box::new(e)), pos });
        }
        Ok(S::Init(id, true, out))
    }

    fn global_init(&mut self, ty: &mut Type) -> R<Vec<Data>> {
        let pos = self.pos();
        let v = self.init_list(ty)?;
        let mut w: Vec<Option<Data>> = vec![None; ty.size() as usize];
        for (off, t, bits, e) in v {
            let off = off as usize;
            let p = e.pos;
            let bad = || Error(p, "initial value is not constant".to_string());
            if off + t.size() as usize > w.len() {
                return Err(Error(p, "too many initial values".into()));
            }
            if t.is_flt() {
                let f = match e.k {
                    N::Flt(f) => f,
                    N::Int(i) => i as f64,
                    _ => return Err(bad()),
                };
                let b = fbits(f);
                w[off] = Some(Data::Word((b >> 16) as u16));
                w[off + 1] = Some(Data::Word(b as u16));
                continue;
            }
            if t.is_struct() {
                // value of a compound literal
                let N::Sym(s) = &e.k else { return Err(bad()) };
                let d = self.items.iter().find_map(|i| match i {
                    Item::Global(g) if g.name == *s && s.starts_with("$lit$") => g.init.as_ref(),
                    _ => None,
                });
                let mut o = off;
                for x in d.ok_or_else(bad)? {
                    match x {
                        Data::Zero(n) => o += *n as usize,
                        x => {
                            w[o] = Some(x.clone());
                            o += 1;
                            if let Data::Addr(..) = x {
                                w[o] = Some(Data::Zero(0));
                                o += 1;
                            }
                        }
                    }
                }
                continue;
            }
            let (sym, val) = const_addr(&e).ok_or_else(bad)?;
            if let Some((sh, wd)) = bits {
                let n = t.size() as usize;
                let mask = ((1u64 << wd) - 1) << sh;
                let val = (val as u64) << sh & mask;
                for i in 0..n {
                    let old = if let Some(Data::Word(x)) = w[off + i] { x } else { 0 };
                    w[off + i] = Some(Data::Word(old | (val >> (16 * (n - 1 - i))) as u16));
                }
                continue;
            }
            match (sym, t.size()) {
                (Some(s), 2) => {
                    w[off] = Some(Data::Addr(s, val));
                    w[off + 1] = Some(Data::Zero(0));
                }
                (Some(s), 1) => w[off] = Some(Data::Addr16(s, val)),
                (Some(_), _) => return Err(bad()),
                (None, 4) => {
                    for (i, sh) in [0, 32, 16, 0].iter().enumerate() {
                        w[off + i] = Some(Data::Word(if i == 0 { 0 } else { (val >> sh) as u16 & if i == 1 { 255 } else { 0xffff } }));
                    }
                }
                (None, 2) => {
                    w[off] = Some(Data::Word((val >> 16) as u16));
                    w[off + 1] = Some(Data::Word(val as u16));
                }
                (None, _) => w[off] = Some(Data::Word(val as u16)),
            }
        }
        if w.is_empty() {
            return Err(Error(pos, "object of size 0".into()));
        }
        let mut out: Vec<Data> = vec![];
        for d in w {
            match (out.last_mut(), d) {
                (_, Some(Data::Zero(0))) => {}
                (Some(Data::Zero(n)), None) => *n += 1,
                (_, None) => out.push(Data::Zero(1)),
                (_, Some(d)) => out.push(d),
            }
        }
        Ok(out)
    }

    /// Flatten an initialiser into (offset, type, bit field, value).
    fn init_list(&mut self, ty: &mut Type) -> R<Vec<(u32, Type, Option<(u8, u8)>, Node)>> {
        let mut out = vec![];
        let n = self.init_one(ty, 0, None, &mut out, None)?;
        if let K::Arr(t, None) = &ty.k {
            *ty = Type { k: K::Arr(t.clone(), Some(n)), q: ty.q };
        }
        // a later value replaces an earlier one for the same place
        let mut seen: BTreeMap<(u32, Option<(u8, u8)>), usize> = BTreeMap::new();
        let mut keep = vec![true; out.len()];
        for (i, x) in out.iter().enumerate() {
            if let Some(o) = seen.insert((x.0, x.2), i) {
                keep[o] = false;
            }
        }
        let mut k = keep.iter();
        out.retain(|_| *k.next().unwrap());
        Ok(out)
    }

    /// Returns the number of elements used, for arrays.
    fn init_one(
        &mut self,
        ty: &Type,
        off: u32,
        bits: Option<(u8, u8)>,
        out: &mut Vec<(u32, Type, Option<(u8, u8)>, Node)>,
        pre: Option<Node>,
    ) -> R<u32> {
        if let K::Arr(t, n) = &ty.k {
            // string literal for a character array
            let one = t.size() == 1 && t.is_int();
            let braced = self.is("{") && self.nth(1).t == T::Str && (self.nth(2).is("}") || self.nth(2).is(","));
            if pre.is_none() && one && (self.cur().t == T::Str || braced) {
                self.i += braced as usize;
                let pos = self.pos();
                let mut s = self.string_lit()?;
                if braced {
                    self.eat(",");
                    self.need("}")?;
                }
                s.push(0);
                let len = n.unwrap_or(s.len() as u32);
                if s.len() as u32 > len + 1 {
                    self.warn(pos, "string is longer than the array");
                }
                for (i, c) in s.iter().take(len as usize).enumerate() {
                    out.push((off + i as u32, t.unqual(), None, num(t.unqual(), *c as i64, pos)));
                }
                return Ok(len);
            }
        }
        let agg = matches!(ty.k, K::Arr(..) | K::Struct(_));
        if !agg {
            let e = match pre {
                Some(e) => e,
                None => {
                    if self.eat("{") {
                        let r = self.init_one(ty, off, bits, out, None);
                        self.eat(",");
                        self.need("}")?;
                        return r;
                    }
                    self.assign()?
                }
            };
            let e = self.convert(e, &ty.unqual())?;
            out.push((off, ty.unqual(), bits, e));
            return Ok(1);
        }
        let brace = pre.is_none() && self.eat("{");
        let mut pre = pre;
        // a string for a character array that is the first member
        let str_first = self.cur().t == T::Str
            && matches!(&ty.k, K::Struct(s) if matches!(s.borrow().m.first(), Some(Member { ty: Type { k: K::Arr(..), .. }, .. })));
        if !brace && ty.is_struct() && !str_first {
            // a whole struct value, or the first member
            let e = match pre.take() {
                Some(e) => e,
                None => self.assign()?,
            };
            if e.ty.same(ty) {
                out.push((off, ty.unqual(), None, e));
                return Ok(1);
            }
            pre = Some(e);
        }
        self.init_members(ty, off, out, pre, brace)
    }

    fn init_members(
        &mut self,
        ty: &Type,
        off: u32,
        out: &mut Vec<(u32, Type, Option<(u8, u8)>, Node)>,
        mut pre: Option<Node>,
        brace: bool,
    ) -> R<u32> {
        let mut idx = 0u32;
        let mut max = 0;
        loop {
            if brace && self.eat("}") {
                return Ok(max);
            }
            let mut desig = false;
            let (mut t, mut o, mut b);
            if brace && (self.is("[") || self.is(".")) {
                desig = true;
                (t, o, b) = (ty.clone(), off, None);
                let mut top = true;
                loop {
                    if self.eat("[") {
                        let K::Arr(e, _) = &t.k else { return self.err("[] used on something that is no array") };
                        let e = (**e).clone();
                        let n = self.const_expr()? as u32;
                        self.need("]")?;
                        if top {
                            idx = n;
                        }
                        o += n * e.size();
                        t = e;
                    } else if self.eat(".") {
                        let n = self.ident()?;
                        let K::Struct(s) = &t.k else { return self.err("'.' used on something that is no struct") };
                        let m = s.borrow().find(&n);
                        let Some(m) = m else { return self.err(format!("no member '{n}'")) };
                        if top {
                            idx = s.borrow().m.iter().rposition(|x| x.off <= m.off && (x.name == n || x.name.is_empty())).unwrap_or(0) as u32;
                        }
                        o += m.off;
                        b = m.bits;
                        t = m.ty;
                    } else {
                        break;
                    }
                    top = false;
                }
                self.need("=")?;
            } else {
                match &ty.k {
                    K::Arr(e, n) => {
                        if n.map_or(false, |n| idx >= n) {
                            if brace {
                                return self.err("too many initial values");
                            }
                            return Ok(max);
                        }
                        (t, o, b) = ((**e).clone(), off + idx * e.size(), None);
                    }
                    K::Struct(s) => {
                        let s = s.borrow();
                        if idx as usize >= s.m.len() || s.union && idx > 0 {
                            if brace {
                                return self.err("too many initial values");
                            }
                            return Ok(max);
                        }
                        let m = &s.m[idx as usize];
                        (t, o, b) = (m.ty.clone(), off + m.off, m.bits);
                    }
                    _ => unreachable!(),
                }
            }
            if self.is("}") && !desig {
                return Ok(max);
            }
            self.init_one(&t, o, b, out, pre.take())?;
            idx += 1;
            max = max.max(idx);
            // stop before the comma when the enclosing braces own what follows
            let full = match &ty.k {
                K::Arr(_, n) => n.map_or(false, |n| idx >= n),
                K::Struct(s) => idx as usize >= s.borrow().m.len() || s.borrow().union,
                _ => true,
            };
            if !brace && (full || self.is(",") && (self.nth(1).is(".") || self.nth(1).is("[") || self.nth(1).is("}"))) {
                return Ok(max);
            }
            if !self.eat(",") {
                if brace {
                    self.need("}")?;
                }
                return Ok(max);
            }
        }
    }

    // ------------------------------------------------------------ statements

    fn block_rest(&mut self) -> R<Vec<S>> {
        self.scopes.push(BTreeMap::new());
        self.tags.push(BTreeMap::new());
        let mut v = vec![];
        while !self.eat("}") {
            if self.cur().t == T::Eof {
                return self.err("missing '}'");
            }
            if self.cur().t == T::Pragma {
                self.pragma();
            } else if self.is_type(self.cur()) && !self.nth(1).is(":") {
                self.local_decl(&mut v)?;
            } else {
                v.push(self.stmt()?);
            }
        }
        self.scopes.pop();
        self.tags.pop();
        Ok(v)
    }

    fn cond(&mut self) -> R<Node> {
        self.need("(")?;
        let e = self.expr()?;
        self.need(")")?;
        self.truth(e)
    }

    fn truth(&mut self, e: Node) -> R<Node> {
        let e = self.decay(e);
        if !e.ty.is_scalar() {
            return Err(Error(e.pos, format!("a value of type '{}' cannot be used as a condition", e.ty.show())));
        }
        Ok(e)
    }

    fn stmt(&mut self) -> R<S> {
        self.depth += 1;
        if self.depth > 500 {
            return self.err("statements nested too deeply");
        }
        let r = self.stmt_();
        self.depth -= 1;
        r
    }

    fn stmt_(&mut self) -> R<S> {
        let t = self.cur();
        if t.t == T::Pragma {
            self.pragma();
            return self.stmt();
        }
        if self.eat("{") {
            return Ok(S::Block(self.block_rest()?));
        }
        if self.eat(";") {
            return Ok(S::Nop);
        }
        if t.t == T::Id {
            match &*t.s {
                "if" => {
                    self.i += 1;
                    let c = self.cond()?;
                    let a = self.stmt()?;
                    let b = if self.eat("else") { Some(Box::new(self.stmt()?)) } else { None };
                    return Ok(S::If(c, Box::new(a), b));
                }
                "while" => {
                    self.i += 1;
                    let c = self.cond()?;
                    return Ok(S::Loop(Some(c), None, Box::new(self.stmt()?)));
                }
                "do" => {
                    self.i += 1;
                    let b = self.stmt()?;
                    self.need("while")?;
                    let c = self.cond()?;
                    self.need(";")?;
                    return Ok(S::Do(Box::new(b), c));
                }
                "for" => {
                    self.i += 1;
                    self.need("(")?;
                    self.scopes.push(BTreeMap::new());
                    self.tags.push(BTreeMap::new());
                    let mut v = vec![];
                    if self.is_type(self.cur()) {
                        self.local_decl(&mut v)?;
                    } else if !self.eat(";") {
                        let e = self.expr()?;
                        v.push(S::Expr(e));
                        self.need(";")?;
                    }
                    let c = if self.is(";") { None } else { Some(self.expr()?) };
                    let c = c.map(|c| self.truth(c)).transpose()?;
                    self.need(";")?;
                    let st = if self.is(")") { None } else { Some(self.expr()?) };
                    self.need(")")?;
                    let b = self.stmt()?;
                    self.scopes.pop();
                    self.tags.pop();
                    v.push(S::Loop(c, st, Box::new(b)));
                    return Ok(S::Block(v));
                }
                "switch" => {
                    self.i += 1;
                    self.need("(")?;
                    let e = self.expr()?;
                    self.need(")")?;
                    if !e.ty.is_int() {
                        return Err(Error(e.pos, "switch needs an integer".into()));
                    }
                    let p = e.ty.promote();
                    let e = self.convert(e, &p)?;
                    self.cases.push(vec![]);
                    let b = self.stmt()?;
                    self.cases.pop();
                    return Ok(S::Switch(e, Box::new(b)));
                }
                "case" => {
                    self.i += 1;
                    let v = self.const_expr()?;
                    self.need(":")?;
                    let Some(c) = self.cases.last_mut() else { return self.err("case outside of a switch") };
                    if c.contains(&v) {
                        return Err(Error(t.pos, format!("duplicate case {v}")));
                    }
                    c.push(v);
                    let b = if self.is("}") { S::Nop } else { self.stmt()? };
                    return Ok(S::Case(v, Box::new(b)));
                }
                "default" => {
                    self.i += 1;
                    self.need(":")?;
                    let b = if self.is("}") { S::Nop } else { self.stmt()? };
                    return Ok(S::Default(Box::new(b)));
                }
                "break" | "continue" => {
                    self.i += 1;
                    self.need(";")?;
                    return Ok(if &*t.s == "break" { S::Break } else { S::Continue });
                }
                "goto" => {
                    self.i += 1;
                    let n = self.ident()?;
                    self.need(";")?;
                    return Ok(S::Goto(n, t.pos));
                }
                "return" => {
                    self.i += 1;
                    if self.eat(";") {
                        return Ok(S::Return(None));
                    }
                    let e = self.expr()?;
                    self.need(";")?;
                    let r = self.ret.clone();
                    if r.is_void() {
                        if !e.ty.is_void() {
                            self.warn(t.pos, "return with a value in a void function");
                        }
                        return Ok(S::Block(vec![S::Expr(e), S::Return(None)]));
                    }
                    let e = self.convert(e, &r.unqual())?;
                    return Ok(S::Return(Some(e)));
                }
                "asm" | "__asm" | "__asm__" => return Ok(S::Asm(self.asm_text()?)),
                _ if self.nth(1).is(":") => {
                    self.i += 2;
                    let b = if self.is("}") { S::Nop } else { self.stmt()? };
                    return Ok(S::Label(t.s.to_string(), Box::new(b)));
                }
                _ => {}
            }
        }
        let e = self.expr()?;
        self.need(";")?;
        Ok(S::Expr(e))
    }

    // ------------------------------------------------------------ expressions

    pub fn const_expr(&mut self) -> R<i64> {
        let p = self.pos();
        let e = self.ternary()?;
        match e.k {
            N::Int(v) if e.ty.is_int() => Ok(v),
            _ => Err(Error(p, "constant expression needed".into())),
        }
    }

    fn string_lit(&mut self) -> R<Vec<u16>> {
        let mut s = vec![];
        while self.cur().t == T::Str {
            match pp::unescape(&self.cur().s) {
                Some(x) => s.extend(x),
                None => return self.err("bad string"),
            }
            self.i += 1;
        }
        Ok(s)
    }

    fn decay(&mut self, e: Node) -> Node {
        let pos = e.pos;
        match &e.ty.k {
            K::Arr(t, _) => {
                let ty = (**t).clone().ptr();
                self.addr_of(e, ty)
            }
            K::Func(_) => {
                let ty = e.ty.clone().ptr();
                Node { ty, k: N::Addr(Box::new(e)), pos }
            }
            _ if narrow(&e) => cast(e, &INT),
            _ => e,
        }
    }

    fn addr_of(&mut self, e: Node, ty: Type) -> Node {
        let pos = e.pos;
        // the variable at the bottom has to be in memory
        let mut x = &e;
        loop {
            match &x.k {
                N::Member(s, ..) => x = s,
                N::Var(v) => {
                    self.locals[*v].mem = true;
                    break;
                }
                _ => break,
            }
        }
        if let N::Deref(p) = e.k {
            return Node { ty, k: p.k, pos };
        }
        Node { ty, k: N::Addr(Box::new(e)), pos }
    }

    /// Implicit conversion as if by assignment.
    fn convert(&mut self, e: Node, ty: &Type) -> R<Node> {
        let e = self.decay(e);
        let bad = || Error(e.pos, format!("cannot convert '{}' to '{}'", e.ty.show(), ty.show()));
        if ty.is_struct() || e.ty.is_struct() {
            return if ty.same(&e.ty) { Ok(e) } else { Err(bad()) };
        }
        if ty.is_void() {
            return Ok(Node { ty: VOID, pos: e.pos, k: N::Cast(Box::new(e)) });
        }
        if !e.ty.is_scalar() || !ty.is_scalar() {
            return Err(bad());
        }
        let msg = match (&ty.k, &e.ty.k) {
            (K::Ptr(a), K::Ptr(b)) => {
                let loose = |t: &Type| t.is_void() || t.size() == 1 && t.is_int();
                if (a.q ^ b.q) & IOPORT != 0 {
                    return Err(bad());
                }
                if a.same(b) || a.is_void() || b.is_void() {
                    if b.q & !a.q & (CONST | VOLATILE) != 0 { Some("drops a type qualifier") } else { None }
                } else if loose(a) && loose(b) {
                    None
                } else {
                    Some("between different pointer types")
                }
            }
            (K::Ptr(_), K::Int(..)) if !matches!(e.k, N::Int(0)) => Some("makes a pointer from an integer"),
            (K::Int(r, _), K::Ptr(_)) if *r != Rank::Bool => Some("makes an integer from a pointer"),
            (K::Ptr(_), K::Flt(_)) | (K::Flt(_), K::Ptr(_)) => return Err(bad()),
            _ => None,
        };
        if let Some(m) = msg {
            self.warn(e.pos, format!("conversion {m} ('{}' to '{}')", e.ty.show(), ty.show()));
        }
        Ok(cast(e, ty))
    }

    fn expr(&mut self) -> R<Node> {
        let mut a = self.assign()?;
        while self.is(",") {
            let pos = self.pos();
            self.i += 1;
            let b = self.assign()?;
            let b = self.decay(b);
            a = Node { ty: b.ty.clone(), k: N::Comma(Box::new(a), Box::new(b)), pos };
        }
        Ok(a)
    }

    fn lvalue(&mut self, e: &Node, what: &str) -> R<()> {
        let ok = match &e.k {
            N::Var(_) | N::Sym(_) | N::Deref(_) | N::Lit(..) => true,
            N::Member(s, ..) => !matches!(s.k, N::Call(..)),
            _ => false,
        };
        if !ok || e.ty.is_func() || matches!(e.ty.k, K::Arr(..)) {
            return Err(Error(e.pos, format!("{what} needs a modifiable object")));
        }
        if e.ty.q & CONST != 0 {
            return Err(Error(e.pos, format!("{what} of a const object")));
        }
        Ok(())
    }

    fn assign(&mut self) -> R<Node> {
        self.depth += 1;
        if self.depth > 500 {
            return self.err("expression nested too deeply");
        }
        let a = self.ternary()?;
        self.depth -= 1;
        let t = self.cur();
        if t.t != T::Punct {
            return Ok(a);
        }
        if t.is("=") {
            self.i += 1;
            self.lvalue(&a, "assignment")?;
            let b = self.assign()?;
            let b = self.convert(b, &a.ty.unqual())?;
            return Ok(Node { ty: a.ty.unqual(), k: N::Assign(Box::new(a), Box::new(b)), pos: t.pos });
        }
        let op = match &*t.s {
            "+=" => Op::Add,
            "-=" => Op::Sub,
            "*=" => Op::Mul,
            "/=" => Op::Div,
            "%=" => Op::Rem,
            "&=" => Op::And,
            "|=" => Op::Or,
            "^=" => Op::Xor,
            "<<=" => Op::Shl,
            ">>=" => Op::Shr,
            _ => return Ok(a),
        };
        self.i += 1;
        self.lvalue(&a, "assignment")?;
        let b = self.assign()?;
        let b = self.decay(b);
        let ty = a.ty.unqual();
        if a.ty.is_ptr() && matches!(op, Op::Add | Op::Sub) && b.ty.is_int() {
            let b = self.index(b, op == Op::Sub);
            return Ok(Node { ty: ty.clone(), k: N::AssignOp(Op::Add, Box::new(a), Box::new(b), ty), pos: t.pos });
        }
        let fl = matches!(op, Op::Add | Op::Sub | Op::Mul | Op::Div);
        let ok = |t: &Type| t.is_int() || fl && t.is_flt();
        if !ok(&a.ty) || !ok(&b.ty) {
            return Err(Error(t.pos, format!("invalid operands for '{}': '{}' and '{}'", t.s, a.ty.show(), b.ty.show())));
        }
        let (ct, b) = if matches!(op, Op::Shl | Op::Shr) {
            (if narrow(&a) { INT } else { ty.promote() }, cast(b, &INT))
        } else {
            let c = usual(if narrow(&a) { &INT } else { &a.ty }, &b.ty);
            (c.clone(), cast(b, &c))
        };
        Ok(Node { ty, k: N::AssignOp(op, Box::new(a), Box::new(b), ct), pos: t.pos })
    }

    fn ternary(&mut self) -> R<Node> {
        let c = self.binary(0)?;
        let pos = self.pos();
        if !self.eat("?") {
            return Ok(c);
        }
        let c = self.truth(c)?;
        let a = self.expr()?;
        self.need(":")?;
        let b = self.ternary()?;
        let (a, b) = (self.decay(a), self.decay(b));
        let null = |n: &Node| matches!(n.k, N::Int(0));
        let ty = if a.ty.is_arith() && b.ty.is_arith() {
            usual(&a.ty, &b.ty)
        } else if a.ty.is_ptr() && (null(&b) || b.ty.is_ptr() && a.ty.pointee().unwrap().is_void()) {
            if null(&a) && b.ty.is_ptr() { b.ty.unqual() } else { a.ty.unqual() }
        } else if b.ty.is_ptr() && (null(&a) || a.ty.is_ptr()) {
            if a.ty.is_ptr() && !b.ty.pointee().unwrap().is_void() { a.ty.unqual() } else { b.ty.unqual() }
        } else if a.ty.is_struct() && a.ty.same(&b.ty) {
            a.ty.unqual()
        } else if a.ty.is_void() || b.ty.is_void() {
            VOID
        } else {
            return Err(Error(pos, format!("'?:' with '{}' and '{}'", a.ty.show(), b.ty.show())));
        };
        let (a, b) = if ty.is_void() || ty.is_struct() { (a, b) } else { (self.convert(a, &ty)?, self.convert(b, &ty)?) };
        if let N::Int(v) = c.k {
            return Ok(if v != 0 { a } else { b });
        }
        Ok(Node { ty, k: N::Cond(Box::new(c), Box::new(a), Box::new(b)), pos })
    }

    fn binary(&mut self, min: u8) -> R<Node> {
        let mut a = self.unary()?;
        loop {
            let t = self.cur();
            if t.t != T::Punct {
                return Ok(a);
            }
            let (p, op) = match &*t.s {
                "||" => (1, None),
                "&&" => (2, None),
                "|" => (3, Some(Op::Or)),
                "^" => (4, Some(Op::Xor)),
                "&" => (5, Some(Op::And)),
                "==" => (6, Some(Op::Eq)),
                "!=" => (6, Some(Op::Ne)),
                "<" => (7, Some(Op::Lt)),
                "<=" => (7, Some(Op::Le)),
                ">" => (7, Some(Op::Gt)),
                ">=" => (7, Some(Op::Ge)),
                "<<" => (8, Some(Op::Shl)),
                ">>" => (8, Some(Op::Shr)),
                "+" => (9, Some(Op::Add)),
                "-" => (9, Some(Op::Sub)),
                "*" => (10, Some(Op::Mul)),
                "/" => (10, Some(Op::Div)),
                "%" => (10, Some(Op::Rem)),
                _ => return Ok(a),
            };
            if p <= min {
                return Ok(a);
            }
            self.i += 1;
            let b = self.binary(p)?;
            a = match op {
                Some(op) => self.bin(op, a, b, t.pos)?,
                None => {
                    let (x, y) = (self.truth(a)?, self.truth(b)?);
                    let and = p == 2;
                    match (truth_of(&x), truth_of(&y)) {
                        (Some(v), _) if v != and => num(INT, v as i64, t.pos),
                        (Some(_), Some(v)) => num(INT, v as i64, t.pos),
                        _ => {
                            let (x, y) = (Box::new(x), Box::new(y));
                            Node { ty: INT, k: if and { N::AndAnd(x, y) } else { N::OrOr(x, y) }, pos: t.pos }
                        }
                    }
                }
            };
        }
    }

    /// Integer operand of pointer arithmetic.
    fn index(&mut self, e: Node, neg: bool) -> Node {
        let pos = e.pos;
        let e = cast(e, &INT);
        if !neg {
            return e;
        }
        match e.k {
            N::Int(v) => num(INT, -v, pos),
            _ => Node { ty: INT, k: N::Neg(Box::new(e)), pos },
        }
    }

    fn bin(&mut self, op: Op, a: Node, b: Node, pos: Pos) -> R<Node> {
        let (a, b) = (self.decay(a), self.decay(b));
        let bad = |a: &Node, b: &Node| {
            Err(Error(pos, format!("invalid operands: '{}' and '{}'", a.ty.show(), b.ty.show())))
        };
        let bx = |n: Node| Box::new(n);
        if a.ty.is_ptr() || b.ty.is_ptr() {
            if op == Op::Add || op == Op::Sub && b.ty.is_int() {
                let (p, i) = if a.ty.is_ptr() { (a, b) } else { (b, a) };
                if !i.ty.is_int() || p.ty.pointee().map_or(true, |t| t.is_func()) {
                    return bad(&p, &i);
                }
                self.check_ptr(&p, pos)?;
                let i = self.index(i, op == Op::Sub);
                if matches!(i.k, N::Int(0)) {
                    return Ok(p);
                }
                return Ok(Node { ty: p.ty.unqual(), k: N::PtrAdd(bx(p), bx(i)), pos });
            }
            if op == Op::Sub && a.ty.is_ptr() && b.ty.is_ptr() {
                self.check_ptr(&a, pos)?;
                return Ok(Node { ty: INT, k: N::PtrSub(bx(a), bx(b)), pos });
            }
            if !op.is_cmp() {
                return bad(&a, &b);
            }
            let (a, b) = match (a.ty.is_ptr(), b.ty.is_ptr()) {
                (true, true) => {
                    let (x, y) = (a.ty.pointee().unwrap(), b.ty.pointee().unwrap());
                    if !x.same(y) && !x.is_void() && !y.is_void() {
                        self.warn(pos, format!("comparison of '{}' with '{}'", a.ty.show(), b.ty.show()));
                    }
                    (a, b)
                }
                (true, false) => {
                    let t = a.ty.unqual();
                    let b = self.convert(b, &t)?;
                    (a, b)
                }
                _ => {
                    let t = b.ty.unqual();
                    (self.convert(a, &t)?, b)
                }
            };
            return Ok(Node { ty: INT, k: N::Bin(op, bx(a), bx(b)), pos });
        }
        if !a.ty.is_arith() || !b.ty.is_arith() {
            return bad(&a, &b);
        }
        if matches!(op, Op::Shl | Op::Shr) {
            if !a.ty.is_int() || !b.ty.is_int() {
                return bad(&a, &b);
            }
            let ty = a.ty.promote();
            if let N::Int(n) = b.k {
                if n < 0 || n >= ty.bits() as i64 {
                    self.warn(pos, "shift count out of range");
                }
            }
            return Ok(fold(Node { ty: ty.clone(), k: N::Bin(op, bx(cast(a, &ty)), bx(cast(b, &INT))), pos }));
        }
        let ty = usual(&a.ty, &b.ty);
        if ty.is_flt() && matches!(op, Op::Rem | Op::And | Op::Or | Op::Xor) {
            return bad(&a, &b);
        }
        if matches!(op, Op::Div | Op::Rem) && ty.is_int() && matches!(b.k, N::Int(0)) {
            self.warn(pos, "division by zero");
        }
        let rt = if op.is_cmp() { INT } else { ty.clone() };
        Ok(fold(Node { ty: rt, k: N::Bin(op, bx(cast(a, &ty)), bx(cast(b, &ty))), pos }))
    }

    fn check_ptr(&self, p: &Node, pos: Pos) -> R<()> {
        match p.ty.pointee() {
            Some(Type { k: K::Struct(s), .. }) if !s.borrow().done => {
                Err(Error(pos, format!("'{}' is not defined", p.ty.pointee().unwrap().show())))
            }
            _ => Ok(()),
        }
    }

    fn unary(&mut self) -> R<Node> {
        let t = self.cur();
        let pos = t.pos;
        if t.t == T::Punct {
            match &*t.s {
                "+" | "-" | "~" => {
                    self.i += 1;
                    let e = self.unary()?;
                    let e = self.decay(e);
                    if !(e.ty.is_int() || e.ty.is_flt() && !t.is("~")) {
                        return Err(Error(pos, format!("invalid operand of '{}'", t.s)));
                    }
                    let ty = e.ty.promote();
                    let e = cast(e, &ty);
                    return Ok(match (&*t.s, &e.k) {
                        ("+", _) => e,
                        ("-", N::Int(v)) => num(ty, v.wrapping_neg(), pos),
                        ("-", N::Flt(v)) => Node { ty, k: N::Flt(-v), pos },
                        ("-", _) => Node { ty, k: N::Neg(Box::new(e)), pos },
                        (_, N::Int(v)) => num(ty, !v, pos),
                        _ => Node { ty, k: N::Com(Box::new(e)), pos },
                    });
                }
                "!" => {
                    self.i += 1;
                    let e = self.unary()?;
                    let e = self.truth(e)?;
                    return Ok(match truth_of(&e) {
                        Some(v) => num(INT, !v as i64, pos),
                        None => Node { ty: INT, k: N::Not(Box::new(e)), pos },
                    });
                }
                "*" => {
                    self.i += 1;
                    let e = self.unary()?;
                    let e = self.decay(e);
                    return self.deref(e, pos);
                }
                "&" => {
                    self.i += 1;
                    let e = self.unary()?;
                    if let N::Member(_, _, Some(_)) = e.k {
                        return Err(Error(pos, "address of a bit field".into()));
                    }
                    if !matches!(e.k, N::Var(_) | N::Sym(_) | N::Deref(_) | N::Member(..) | N::Lit(..)) {
                        return Err(Error(pos, "'&' needs an object".into()));
                    }
                    let ty = e.ty.clone().ptr();
                    return Ok(self.addr_of(e, ty));
                }
                "++" | "--" => {
                    self.i += 1;
                    let e = self.unary()?;
                    return self.incdec(e, t.is("++"), false, pos);
                }
                "(" if self.is_type(self.nth(1)) => {
                    self.i += 1;
                    let mut ty = self.type_name()?;
                    self.need(")")?;
                    if self.is("{") {
                        if self.fname.is_empty() {
                            // file scope: an unnamed static object
                            let d = self.global_init(&mut ty)?;
                            self.nstatic += 1;
                            let name = format!("$lit${}", self.nstatic);
                            self.items.push(Item::Global(Global {
                                name: name.clone(),
                                ty: ty.clone(),
                                init: Some(d),
                                is_static: true,
                                attr: Attr::default(),
                            }));
                            return self.postfix(Node { ty, k: N::Sym(name), pos });
                        }
                        let id = self.new_local("", ty);
                        self.locals[id].mem = true;
                        let S::Init(_, _, v) = self.local_init(id)? else { unreachable!() };
                        let ty = self.locals[id].ty.clone();
                        return self.postfix(Node { ty, k: N::Lit(id, v), pos });
                    }
                    let e = self.unary()?;
                    let e = self.decay(e);
                    if ty.is_void() {
                        return Ok(Node { ty: VOID, k: N::Cast(Box::new(e)), pos });
                    }
                    if ty.is_struct() && ty.same(&e.ty) {
                        return Ok(e);
                    }
                    if !ty.is_scalar() || !e.ty.is_scalar() || ty.is_flt() && e.ty.is_ptr() || ty.is_ptr() && e.ty.is_flt() {
                        return Err(Error(pos, format!("cannot cast '{}' to '{}'", e.ty.show(), ty.show())));
                    }
                    return Ok(cast(e, &ty.unqual()));
                }
                _ => {}
            }
        }
        if t.is("sizeof") || t.is("_Alignof") || t.is("__alignof__") {
            self.i += 1;
            let ty = if self.is("(") && self.is_type(self.nth(1)) {
                self.i += 1;
                let ty = self.type_name()?;
                self.need(")")?;
                ty
            } else {
                // the operand is not evaluated, so it must not force variables into memory
                let mem: Vec<bool> = self.locals.iter().map(|l| l.mem).collect();
                let e = self.unary()?;
                for (l, m) in self.locals.iter_mut().zip(mem) {
                    l.mem = m;
                }
                if let N::Member(_, _, Some(_)) = e.k {
                    return Err(Error(pos, "sizeof a bit field".into()));
                }
                e.ty
            };
            if !ty.is_void() {
                self.check_complete(&ty, pos)?;
            }
            return Ok(num(UINT, if t.is("sizeof") { ty.size() } else { ty.align() } as i64, pos));
        }
        let e = self.primary()?;
        self.postfix(e)
    }

    fn deref(&mut self, e: Node, pos: Pos) -> R<Node> {
        let Some(t) = e.ty.pointee().filter(|_| e.ty.is_ptr()) else {
            return Err(Error(pos, format!("'*' used on '{}'", e.ty.show())));
        };
        let ty = t.clone();
        if ty.is_void() {
            return Err(Error(pos, "'*' used on 'void *'".into()));
        }
        if ty.is_func() {
            if let N::Addr(x) = e.k {
                return Ok(*x);
            }
        } else if let N::Addr(x) = &e.k {
            if x.ty.same(&ty) && x.ty.q == ty.q {
                let N::Addr(x) = e.k else { unreachable!() };
                return Ok(*x);
            }
        }
        Ok(Node { ty, k: N::Deref(Box::new(e)), pos })
    }

    fn incdec(&mut self, e: Node, inc: bool, post: bool, pos: Pos) -> R<Node> {
        self.lvalue(&e, if inc { "'++'" } else { "'--'" })?;
        let d = match &e.ty.k {
            K::Ptr(t) => {
                self.check_ptr(&e, pos)?;
                t.size() as i64
            }
            K::Int(..) | K::Flt(_) => 1,
            _ => return Err(Error(pos, "invalid operand of '++' or '--'".into())),
        };
        let ty = e.ty.unqual();
        Ok(Node { ty, k: N::IncDec(Box::new(e), if inc { d } else { -d }, post), pos })
    }

    fn postfix(&mut self, mut e: Node) -> R<Node> {
        loop {
            let t = self.cur();
            if t.t != T::Punct {
                return Ok(e);
            }
            match &*t.s {
                "[" => {
                    self.i += 1;
                    let i = self.expr()?;
                    self.need("]")?;
                    let p = self.bin(Op::Add, e, i, t.pos)?;
                    e = self.deref(p, t.pos)?;
                }
                "(" => {
                    self.i += 1;
                    e = self.call(e, t.pos)?;
                }
                "." | "->" => {
                    self.i += 1;
                    let n = self.ident()?;
                    let s = if t.is("->") {
                        let p = self.decay(e);
                        self.deref(p, t.pos)?
                    } else {
                        e
                    };
                    let K::Struct(st) = &s.ty.k else {
                        return Err(Error(t.pos, format!("'{}' has no members", s.ty.show())));
                    };
                    let Some(m) = st.borrow().find(&n) else {
                        return Err(Error(t.pos, format!("'{}' has no member '{n}'", s.ty.show())));
                    };
                    let q = s.ty.q;
                    e = Node { ty: m.ty.with(q), k: N::Member(Box::new(s), m.off, m.bits), pos: t.pos };
                }
                "++" | "--" => {
                    self.i += 1;
                    e = self.incdec(e, t.is("++"), true, t.pos)?;
                }
                _ => return Ok(e),
            }
        }
    }

    fn call(&mut self, f: Node, pos: Pos) -> R<Node> {
        let mut args = vec![];
        while !self.eat(")") {
            args.push(self.assign()?);
            if !self.eat(",") {
                self.need(")")?;
                break;
            }
        }
        if let N::Intrin(k, _) = f.k {
            let sig = super::intrin::TABLE[k].sig.as_bytes();
            let ty = |c: u8| match c {
                b'i' => INT,
                b'l' => LONG,
                b'q' => LLONG,
                _ => VOID,
            };
            if args.len() + 1 != sig.len() {
                return Err(Error(pos, format!("{} needs {} arguments", super::intrin::TABLE[k].name, sig.len() - 1)));
            }
            let v = args.into_iter().zip(&sig[1..]).map(|(a, c)| self.convert(a, &ty(*c))).collect::<R<Vec<_>>>()?;
            return Ok(Node { ty: ty(sig[0]), k: N::Intrin(k, v), pos });
        }
        let f = self.decay(f);
        let Some(ft) = f.ty.func().filter(|_| f.ty.is_ptr()).cloned() else {
            return Err(Error(pos, format!("'{}' cannot be called", f.ty.show())));
        };
        if !ft.old && (args.len() < ft.params.len() || args.len() > ft.params.len() && !ft.varargs) {
            return Err(Error(pos, format!("function needs {} arguments, got {}", ft.params.len(), args.len())));
        }
        let mut v = vec![];
        for (k, a) in args.into_iter().enumerate() {
            v.push(match ft.params.get(k) {
                Some(t) => self.convert(a, &t.unqual())?,
                None => {
                    let a = self.decay(a);
                    if a.ty.is_struct() {
                        a
                    } else {
                        let t = if a.ty.is_flt() { DOUBLE } else { a.ty.promote() };
                        self.convert(a, &t)?
                    }
                }
            });
        }
        let ret = ft.ret.unqual();
        // calling a known function: no pointer needed
        let f = match f.k {
            N::Addr(x) if x.ty.is_func() => *x,
            k => Node { k, ..f },
        };
        Ok(Node { ty: ret, k: N::Call(Box::new(f), v), pos })
    }

    fn primary(&mut self) -> R<Node> {
        let t = self.cur();
        let pos = t.pos;
        match t.t {
            T::Num => {
                self.i += 1;
                self.number(t)
            }
            T::Chr => {
                self.i += 1;
                match pp::char_lit(&t.s) {
                    Some(v) => Ok(num(INT, v, pos)),
                    None => Err(Error(pos, "bad character constant".into())),
                }
            }
            T::Str => {
                let mut s = self.string_lit()?;
                s.push(0);
                let n = s.len() as u32;
                let name = match self.strings.get(&s) {
                    Some(n) => n.clone(),
                    None => {
                        self.nstr += 1;
                        let n = format!("$str${}", self.nstr);
                        self.strings.insert(s.clone(), n.clone());
                        self.items.push(Item::Str(n.clone(), s));
                        n
                    }
                };
                Ok(Node { ty: Type { k: K::Arr(Rc::new(CHAR), Some(n)), q: 0 }, k: N::Sym(name), pos })
            }
            T::Punct if t.is("(") => {
                self.i += 1;
                let e = self.expr()?;
                self.need(")")?;
                Ok(e)
            }
            T::Id => {
                let n = self.ident()?;
                match self.lookup(&n) {
                    Some(Sym::Local(id)) => {
                        let id = *id;
                        return Ok(Node { ty: self.locals[id].ty.clone(), k: N::Var(id), pos });
                    }
                    Some(Sym::Enum(v)) => {
                        let v = *v;
                        let ty = if (-32768..32768).contains(&v) {
                            INT
                        } else if (0..65536).contains(&v) {
                            UINT
                        } else {
                            LONG
                        };
                        return Ok(num(ty, v, pos));
                    }
                    Some(Sym::Global(g, ty)) => {
                        let (g, ty) = (g.clone(), ty.clone());
                        if let Some(i) = self.globals.get_mut(&g) {
                            i.used = true;
                        }
                        return Ok(Node { ty, k: N::Sym(g), pos });
                    }
                    _ => {}
                }
                match &*n {
                    "__func__" | "__FUNCTION__" => {
                        let mut s: Vec<u16> = self.fname.encode_utf16().collect();
                        s.push(0);
                        self.nstr += 1;
                        let name = format!("$str${}", self.nstr);
                        let len = s.len() as u32;
                        self.items.push(Item::Str(name.clone(), s));
                        return Ok(Node { ty: Type { k: K::Arr(Rc::new(CHAR), Some(len)), q: CONST }, k: N::Sym(name), pos });
                    }
                    "__builtin_va_start" => {
                        if !self.varargs {
                            return Err(Error(pos, "va_start in a function without '...'".into()));
                        }
                        self.need("(")?;
                        let ap = self.assign()?;
                        if self.eat(",") {
                            self.assign()?;
                        }
                        self.need(")")?;
                        return Ok(Node { ty: VOID, k: N::VaStart(Box::new(ap)), pos });
                    }
                    "__builtin_va_arg" => {
                        self.need("(")?;
                        let ap = self.assign()?;
                        self.need(",")?;
                        let ty = self.type_name()?;
                        self.need(")")?;
                        return Ok(Node { ty, k: N::VaArg(Box::new(ap)), pos });
                    }
                    "_Generic" => {
                        self.need("(")?;
                        let c = self.assign()?;
                        let c = self.decay(c).ty;
                        let (mut hit, mut def) = (None, None);
                        while self.eat(",") {
                            if self.eat("default") {
                                self.need(":")?;
                                def = Some(self.assign()?);
                            } else {
                                let t = self.type_name()?;
                                self.need(":")?;
                                let e = self.assign()?;
                                if t.exact(&c) && t.q & !ENUM == 0 && hit.is_none() {
                                    hit = Some(e);
                                }
                            }
                        }
                        self.need(")")?;
                        return hit.or(def).ok_or(Error(pos, format!("no choice for type '{}'", c.show())));
                    }
                    "__builtin_offsetof" => {
                        self.need("(")?;
                        let mut ty = self.type_name()?;
                        self.need(",")?;
                        let mut o = 0;
                        loop {
                            if self.eat("[") {
                                let k = self.const_expr()? as u32;
                                self.need("]")?;
                                let Some(t) = ty.pointee().cloned() else { return self.err("not an array") };
                                o += k * t.size();
                                ty = t;
                            } else if self.eat(")") {
                                return Ok(num(UINT, o as i64, pos));
                            } else {
                                self.eat(".");
                                let n = self.ident()?;
                                let K::Struct(s) = &ty.k else { return self.err("not a struct") };
                                let m = s.borrow().find(&n);
                                let Some(m) = m else { return self.err(format!("no member '{n}'")) };
                                o += m.off;
                                ty = m.ty;
                            }
                        }
                    }
                    _ => {}
                }
                if let ("__builtin_expect", true) = (&*n, self.is("(")) {
                    self.i += 1;
                    let e = self.assign()?;
                    self.need(",")?;
                    self.assign()?;
                    self.need(")")?;
                    return Ok(e);
                }
                // __builtin_memcpy and the like are the library functions
                if let Some(plain) = n.strip_prefix("__builtin_").filter(|_| self.is("(")) {
                    let plain: String = plain.into();
                    if let Some(g) = self.globals.get_mut(&plain) {
                        g.used = true;
                        let ty = g.ty.clone();
                        return Ok(Node { ty, k: N::Sym(plain), pos });
                    }
                    let void = Type { k: K::Ptr(Rc::new(VOID)), q: 0 };
                    let ret = match &*plain {
                        "malloc" | "calloc" | "realloc" | "memcpy" | "memmove" | "memset" | "memchr" | "strcpy" | "strncpy"
                        | "strcat" | "strncat" | "strchr" | "strrchr" | "strstr" => Some(void),
                        "strlen" | "strspn" | "strcspn" => Some(UINT),
                        "abort" | "exit" | "free" => Some(VOID),
                        "memcmp" | "strcmp" | "strncmp" | "abs" | "printf" | "sprintf" | "puts" | "putchar" => Some(INT),
                        "labs" => Some(LONG),
                        _ => None,
                    };
                    if let Some(ret) = ret {
                        let varargs = plain.ends_with("printf");
                        let old = !varargs;
                        let mut params = vec![];
                        if varargs {
                            let s = Type { k: K::Ptr(Rc::new(INT)), q: 0 };
                            params = vec![s; if &*plain == "printf" { 1 } else { 2 }];
                        }
                        let ty = Type { k: K::Func(Rc::new(FuncTy { ret, params, varargs, old })), q: 0 };
                        self.declare(&plain, &ty, &Spec::default(), &Attr::default(), true, pos)?;
                        self.globals.get_mut(&plain).unwrap().used = true;
                        return Ok(Node { ty, k: N::Sym(plain), pos });
                    }
                }
                if self.is("(") {
                    if let Some(k) = super::intrin::TABLE.iter().position(|x| x.name == n) {
                        return Ok(Node { ty: VOID, k: N::Intrin(k, vec![]), pos });
                    }
                    self.warn(pos, format!("function '{n}' is not declared"));
                    let ty = Type { k: K::Func(Rc::new(FuncTy { ret: INT, params: vec![], varargs: false, old: true })), q: 0 };
                    self.declare(&n, &ty, &Spec::default(), &Attr::default(), true, pos)?;
                    self.globals.get_mut(&n).unwrap().used = true;
                    return Ok(Node { ty, k: N::Sym(n), pos });
                }
                Err(Error(pos, format!("'{n}' is not declared")))
            }
            _ => self.err(format!("expected an expression before '{}'", t.s)),
        }
    }

    fn number(&mut self, t: &Tok) -> R<Node> {
        let s = &*t.s;
        let hex = s.starts_with("0x") || s.starts_with("0X");
        let flt = if hex { s.contains(['p', 'P', '.']) } else { s.contains(['.', 'e', 'E']) };
        if flt {
            let b = s.trim_end_matches(['f', 'F', 'l', 'L']);
            let ty = if s.ends_with(['f', 'F']) && !hex { Type { k: K::Flt(0), q: 0 } } else { DOUBLE };
            let v = if hex { hex_float(b) } else { b.parse::<f64>().ok() };
            let Some(v) = v else { return Err(Error(t.pos, format!("bad number '{s}'"))) };
            return Ok(Node { ty, k: N::Flt(v), pos: t.pos });
        }
        let Some(l) = pp::int_lit(s) else { return Err(Error(t.pos, format!("bad number '{s}'"))) };
        let v = l.val;
        for (rank, bits) in [(0, 16), (1, 32), (2, 40)] {
            if rank < l.long {
                continue;
            }
            let (st, ut) = [(INT, UINT), (LONG, ULONG), (LLONG, ULLONG)][rank as usize].clone();
            if !l.uns && v < 1 << (bits - 1) {
                return Ok(num(st, v as i64, t.pos));
            }
            if (l.uns || !l.decimal) && v < 1 << bits {
                return Ok(num(ut, v as i64, t.pos));
            }
        }
        self.warn(t.pos, format!("'{s}' does not fit in 40 bits"));
        Ok(num(ULLONG, v as i64, t.pos))
    }
}

fn hex_float(s: &str) -> Option<f64> {
    let s = &s[2..];
    let (m, e) = s.split_once(['p', 'P']).unwrap_or((s, "0"));
    let (i, f) = m.split_once('.').unwrap_or((m, ""));
    let mut v = 0f64;
    for c in i.chars().chain(f.chars()) {
        v = v * 16.0 + c.to_digit(16)? as f64;
    }
    Some(v * 2f64.powi(e.parse::<i32>().ok()? - 4 * f.len() as i32))
}

/// An unsigned bit field whose values all fit in an int, which is what it promotes to.
fn narrow(e: &Node) -> bool {
    matches!((&e.k, &e.ty.k), (N::Member(_, _, Some((_, w))), K::Int(r, true)) if *w < 16 && !matches!(r, Rank::Long | Rank::LLong))
}

fn decay_type(t: &Type) -> Type {
    match &t.k {
        K::Arr(e, _) => (**e).clone().ptr(),
        K::Func(_) => t.clone().ptr(),
        _ => t.clone(),
    }
}

fn truth_of(e: &Node) -> Option<bool> {
    match e.k {
        N::Int(v) => Some(v != 0),
        N::Flt(v) => Some(v != 0.0),
        _ => None,
    }
}

/// Symbol and offset of a constant expression.
fn const_addr(e: &Node) -> Option<(Option<String>, i64)> {
    fn obj(e: &Node) -> Option<(Option<String>, i64)> {
        match &e.k {
            N::Sym(s) => Some((Some(s.clone()), 0)),
            N::Member(s, o, None) => obj(s).map(|(s, x)| (s, x + *o as i64)),
            N::Deref(p) => const_addr(p),
            _ => None,
        }
    }
    match &e.k {
        N::Int(v) => Some((None, *v)),
        N::Addr(x) => obj(x),
        N::PtrAdd(p, i) => {
            let (s, o) = const_addr(p)?;
            let N::Int(i) = i.k else { return None };
            Some((s, o + i * p.ty.pointee()?.size() as i64))
        }
        N::Cast(x) if e.ty.is_ptr() || e.ty.is_int() => const_addr(x),
        _ => None,
    }
}

pub fn cast(e: Node, ty: &Type) -> Node {
    let pos = e.pos;
    let ty = ty.unqual();
    match &e.k {
        N::Int(v) if ty.is_int() || ty.is_ptr() => {
            // an integer becomes an address without sign extension
            let v = if ty.is_ptr() && e.ty.is_int() && e.ty.bits() == 16 { v & 0xffff } else { *v };
            return num(ty, v, pos);
        }
        N::Int(v) if ty.is_flt() => return Node { ty, k: N::Flt(*v as f32 as f64), pos },
        N::Flt(v) if ty.is_flt() => return Node { k: N::Flt(*v as f32 as f64), ty, pos },
        N::Flt(v) if matches!(ty.k, K::Int(Rank::Bool, _)) => return num(ty, (*v != 0.0) as i64, pos),
        N::Flt(v) if ty.is_int() => return num(ty, *v as i64, pos),
        _ => {}
    }
    if e.ty.same(&ty) {
        // the node may be an object that is still to be read: volatile and ioport must survive
        let q = e.ty.q;
        return Node { ty: Type { k: ty.k, q }, ..e };
    }
    Node { ty, k: N::Cast(Box::new(e)), pos }
}

pub fn eval(op: Op, x: i64, y: i64, ty: &Type) -> Option<i64> {
    let u = ty.is_uns();
    let c = if u { (x as u64).cmp(&(y as u64)) } else { x.cmp(&y) };
    Some(match op {
        Op::Add => x.wrapping_add(y),
        Op::Sub => x.wrapping_sub(y),
        Op::Mul => x.wrapping_mul(y),
        Op::Div | Op::Rem if y == 0 => return None,
        Op::Div => x.wrapping_div(y),
        Op::Rem => x.wrapping_rem(y),
        Op::And => x & y,
        Op::Or => x | y,
        Op::Xor => x ^ y,
        Op::Shl | Op::Shr if y < 0 || y >= ty.bits() as i64 => return None,
        Op::Shl => x << y,
        Op::Shr => x >> y,
        Op::Eq => c.is_eq() as i64,
        Op::Ne => c.is_ne() as i64,
        Op::Lt => c.is_lt() as i64,
        Op::Le => c.is_le() as i64,
        Op::Gt => c.is_gt() as i64,
        Op::Ge => c.is_ge() as i64,
    })
}

fn fold(e: Node) -> Node {
    let N::Bin(op, a, b) = &e.k else { return e };
    match (&a.k, &b.k) {
        (N::Int(x), N::Int(y)) if a.ty.is_int() => match eval(*op, *x, *y, &a.ty) {
            Some(v) => num(e.ty.clone(), v, e.pos),
            None => e,
        },
        (N::Flt(x), N::Flt(y)) => {
            // computed in single precision, as at run time
            let (p, q) = (*x as f32, *y as f32);
            let v = match op {
                Op::Add => p + q,
                Op::Sub => p - q,
                Op::Mul => p * q,
                Op::Div if q != 0.0 => p / q,
                Op::Div => return e,
                _ => {
                    let r = match op {
                        Op::Eq => p == q,
                        Op::Ne => p != q,
                        Op::Lt => p < q,
                        Op::Le => p <= q,
                        Op::Gt => p > q,
                        _ => p >= q,
                    };
                    return num(INT, r as i64, e.pos);
                }
            };
            Node { ty: e.ty.clone(), k: N::Flt(v as f64), pos: e.pos }
        }
        _ => e,
    }
}

fn sym_uses(s: &S, out: &mut Vec<String>) {
    fn e(n: &Node, out: &mut Vec<String>) {
        match &n.k {
            N::Sym(s) => out.push(s.clone()),
            N::Int(_) | N::Flt(_) | N::Var(_) => {}
            N::Bin(_, a, b)
            | N::PtrAdd(a, b)
            | N::PtrSub(a, b)
            | N::AndAnd(a, b)
            | N::OrOr(a, b)
            | N::Comma(a, b)
            | N::Assign(a, b)
            | N::AssignOp(_, a, b, _) => {
                e(a, out);
                e(b, out);
            }
            N::Cond(a, b, c) => {
                e(a, out);
                e(b, out);
                e(c, out);
            }
            N::Neg(a)
            | N::Com(a)
            | N::Not(a)
            | N::IncDec(a, ..)
            | N::Deref(a)
            | N::Addr(a)
            | N::Member(a, ..)
            | N::Cast(a)
            | N::VaStart(a)
            | N::VaArg(a) => e(a, out),
            N::Call(f, v) => {
                e(f, out);
                v.iter().for_each(|x| e(x, out));
            }
            N::Intrin(_, v) | N::Lit(_, v) => v.iter().for_each(|x| e(x, out)),
        }
    }
    match s {
        S::Expr(x) => e(x, out),
        S::Init(_, _, v) => v.iter().for_each(|x| e(x, out)),
        S::If(c, a, b) => {
            e(c, out);
            sym_uses(a, out);
            if let Some(b) = b {
                sym_uses(b, out);
            }
        }
        S::Loop(a, b, c) => {
            a.iter().chain(b).for_each(|x| e(x, out));
            sym_uses(c, out);
        }
        S::Do(b, c) | S::Switch(c, b) => {
            e(c, out);
            sym_uses(b, out);
        }
        S::Case(_, b) | S::Default(b) | S::Label(_, b) => sym_uses(b, out),
        S::Return(Some(x)) => e(x, out),
        S::Block(v) => v.iter().for_each(|x| sym_uses(x, out)),
        _ => {}
    }
}
