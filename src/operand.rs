//! Matching of instruction text against the ISA table.
use crate::expr::{is_reserved, Expr, LTok, P};
use crate::isa::{self, isa, Entry, Kind, Qual, Tok};

#[derive(Clone, Debug, PartialEq)]
pub enum MemA {
    /// complete mode byte
    Mode(u8),
    /// mode byte followed by an `n`-byte extension
    Ext(u8, u8, Expr),
    /// DP-relative direct access
    Dma(Expr),
    /// register-bit direct access (`@#n` of BSET/BCLR/... and SP-relative offsets)
    Off(Expr),
    /// memory-mapped register / absolute low page
    Mmr(Expr),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mem {
    pub a: MemA,
    pub qual: Qual,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Bits(u64),
    /// value to be range-checked / relocated according to the operand kind
    Exp(Expr, Kind),
    Mem(Mem),
}

#[derive(Clone, Debug)]
pub struct Matched {
    pub entry: usize,
    pub vals: Vec<(u8, Val)>,
}

impl Matched {
    pub fn e(&self) -> &'static Entry {
        &isa().entries[self.entry]
    }
    pub fn ext_len(&self) -> usize {
        self.vals.iter().map(|v| if let Val::Mem(Mem { a: MemA::Ext(_, n, _), .. }) = &v.1 { *n as usize } else { 0 }).sum()
    }
    pub fn qual(&self) -> Qual {
        self.vals.iter().find_map(|v| if let Val::Mem(m) = &v.1 { Some(m.qual) } else { None }).unwrap_or(Qual::None)
    }
    pub fn len(&self) -> usize {
        self.e().len + self.ext_len() + (self.qual() != Qual::None) as usize
    }
}

/// Assembler modes that influence operand syntax.
#[derive(Clone, Copy, Debug)]
pub struct Modes {
    pub cpl: bool,
    pub arms: bool,
}

struct St {
    flags: Vec<(u8, bool)>,
    vals: Vec<(u8, Val)>,
}

/// All table entries whose syntax accepts the token list.
pub fn match_insn(t: &[LTok], m: Modes) -> Vec<Matched> {
    let mut out: Vec<Matched> = vec![];
    let Some(LTok::Id(name)) = t.first() else { return out };
    let (name, forced) = match name.to_ascii_uppercase() {
        n if n.ends_with(".LR") => (n[..n.len() - 3].to_string(), Some(Qual::Linear)),
        n if n.ends_with(".CR") => (n[..n.len() - 3].to_string(), Some(Qual::Circular)),
        n => (n, None),
    };
    let isa = isa();
    let Some(c) = isa.by_name.get(&name) else { return out };
    for &(ei, si) in c {
        let e = &isa.entries[ei];
        let mut p = P::new(t);
        let mut s = St { flags: vec![], vals: vec![] };
        if seq(&mut p, &e.syntaxes[si], &mut s, m, e, Some(&name)).is_some() && p.done() {
            for (f, v) in s.flags {
                s.vals.push((f, Val::Bits(v as u64)));
            }
            if let Some(q) = forced {
                for v in &mut s.vals {
                    if let Val::Mem(m) = &mut v.1 {
                        m.qual = q;
                    }
                }
            }
            out.push(Matched { entry: ei, vals: s.vals });
        }
    }
    out
}

fn setflag(s: &mut St, f: u8, v: bool) -> Option<()> {
    match s.flags.iter().find(|x| x.0 == f) {
        Some(x) => (x.1 == v).then_some(()),
        None => {
            s.flags.push((f, v));
            Some(())
        }
    }
}

fn plain(p: &mut P, t: &Tok) -> bool {
    match t {
        Tok::Word(w) => p.word(w),
        Tok::Sym(y) => p.sym(y),
        _ => false,
    }
}

fn seq(p: &mut P, toks: &[Tok], s: &mut St, m: Modes, e: &Entry, name: Option<&str>) -> Option<()> {
    let mut first = name;
    for (ti, t) in toks.iter().enumerate() {
        match t {
            Tok::Mnem(alts) => {
                let w = match first.take() {
                    Some(n) => {
                        p.i += 1;
                        n.to_string()
                    }
                    None => p.id()?.to_ascii_uppercase(),
                };
                let a = alts.iter().find(|a| a.0 == w)?;
                for (f, v) in &a.1 {
                    setflag(s, *f, *v)?;
                }
            }
            Tok::Word(_) | Tok::Sym(_) => {
                if !plain(p, t) {
                    return None;
                }
            }
            Tok::Opt(f, inner) => {
                let save = p.i;
                let known = s.flags.iter().find(|x| x.0 == *f).map(|x| x.1);
                if known == Some(false) {
                    continue;
                }
                let ok = inner.iter().all(|x| plain(p, x));
                if !ok {
                    p.i = save;
                    if known == Some(true) {
                        return None;
                    }
                }
                if known.is_none() {
                    s.flags.push((*f, ok));
                }
            }
            Tok::Op(k, f) => {
                let last = ti == toks.len() - 1 || toks[ti + 1..].iter().all(|t| matches!(t, Tok::Sym(")") | Tok::Opt(..)));
                if *k == Kind::Ta && matches!(p.peek(), Some(LTok::Id(n)) if n[..1].eq_ignore_ascii_case("x")) && e.has_field(b'X') {
                    setflag(s, b'X', true)?;
                }
                let v = operand(p, *k, m, e, last)?;
                if let Some(v) = v {
                    for f in f {
                        match s.vals.iter().find(|x| x.0 == *f) {
                            Some(x) if x.1 != v => return None,
                            Some(_) => {}
                            None => s.vals.push((*f, v.clone())),
                        }
                    }
                }
            }
        }
    }
    Some(())
}

fn imm(p: &mut P) -> Option<Expr> {
    p.sym("#");
    p.expr()
}

pub fn const_of(e: &Expr) -> Option<i64> {
    e.eval(&|_| None)
}

fn operand(p: &mut P, k: Kind, m: Modes, e: &Entry, last: bool) -> Option<Option<Val>> {
    let bits = |v: u64| Some(Some(Val::Bits(v)));
    match k {
        Kind::Reg => bits(isa::reg_index(p.id()?)?),
        Kind::Ta => {
            let n = p.id()?;
            if n[..1].eq_ignore_ascii_case("x") && n.len() == 4 {
                // a constant moved to XARn needs the 23-bit form
                if e.name == "AMOV" && !e.has_field(b'X') {
                    return None;
                }
                return bits(isa::xreg_index(n).filter(|r| *r >= 8)?);
            }
            bits(isa::reg_index(n).filter(|r| *r >= 4)?)
        }
        Kind::Ac => bits(isa::reg_index(p.id()?).filter(|r| *r < 4)?),
        Kind::T => bits(isa::reg_index(p.id()?).filter(|r| (4..8).contains(r))? - 4),
        Kind::Xreg => bits(isa::xreg_index(p.id()?)?),
        Kind::Tc => match p.id()?.to_ascii_uppercase().as_str() {
            "TC1" => bits(0),
            "TC2" => bits(1),
            _ => None,
        },
        Kind::Trn => match p.id()?.to_ascii_uppercase().as_str() {
            "TRN0" => bits(0),
            "TRN1" => bits(1),
            _ => None,
        },
        Kind::Cbit => match p.id()?.to_ascii_uppercase().as_str() {
            "CARRY" => bits(0),
            "TC2" => bits(1),
            _ => None,
        },
        Kind::Relop => {
            for (i, o) in ["==", "<", ">=", "!="].iter().enumerate() {
                if p.sym(o) {
                    return bits(i as u64);
                }
            }
            None
        }
        Kind::XRelop => {
            if p.sym(">") {
                bits(1)
            } else if p.sym("<=") {
                bits(2)
            } else {
                None
            }
        }
        Kind::Lit(n) => (const_of(&imm(p)?)? == n).then_some(None),
        Kind::StBit(r) => {
            if let Some(LTok::Id(w)) = p.peek() {
                let u = w.to_ascii_uppercase();
                let (reg, name) = match u.as_bytes() {
                    [b'S', b'T', d, b'_', ..] if d.is_ascii_digit() => (Some(d - b'0'), &u[4..]),
                    _ => (None, &u[..]),
                };
                if let Some(b) = isa::STATUS_BITS.iter().find(|b| b.0 == name) {
                    if b.1 != r || reg.map_or(false, |x| x != r) {
                        return None;
                    }
                    p.i += 1;
                    let i = p.i;
                    if !(p.sym(",") && p.word(&format!("ST{r}_55"))) {
                        p.i = i;
                    }
                    return bits(b.2 as u64);
                }
            }
            let x = imm(p)?;
            if !p.sym(",") || !p.word(&format!("ST{r}_55")) {
                return None;
            }
            Some(Some(Val::Exp(x, Kind::U)))
        }
        Kind::U | Kind::S | Kind::Su | Kind::Neg | Kind::NegSu | Kind::Rel | Kind::Urel | Kind::Pa => Some(Some(Val::Exp(imm(p)?, k))),
        Kind::K23 => Some(Some(Val::Mem(Mem { a: MemA::Ext(0x31, 3, imm(p)?), qual: Qual::None }))),
        Kind::Cond => bits(cond(p)?),
        Kind::X => bits(xmem(p)?),
        Kind::C => {
            if p.word("COEF") {
                if !p.sym("(") {
                    return None;
                }
                let v = cmem(p)?;
                return if p.sym(")") { bits(v) } else { None };
            }
            bits(cmem(p)?)
        }
        Kind::M => {
            let mut v = smem(p, m)?;
            if v.qual == Qual::PortRead && last {
                v.qual = Qual::PortWrite;
            }
            Some(Some(Val::Mem(v)))
        }
        Kind::B => {
            if p.sym("@") {
                return Some(Some(Val::Mem(Mem { a: MemA::Off(imm(p)?), qual: Qual::None })));
            }
            Some(Some(Val::Mem(smem(p, m)?)))
        }
    }
}

fn ar(s: &str) -> Option<u8> {
    isa::reg_index(s).filter(|r| *r >= 8).map(|r| r as u8 - 8)
}

fn cmem(p: &mut P) -> Option<u64> {
    if !p.sym("*") {
        return None;
    }
    if p.sym("(") {
        return (p.word("CDP") && p.sym("+") && p.word("T0") && p.sym(")")).then_some(3);
    }
    if !p.word("CDP") {
        return None;
    }
    if p.sym("+") {
        return Some(1);
    }
    if p.sym("-") {
        return Some(2);
    }
    Some(0)
}

fn xmem(p: &mut P) -> Option<u64> {
    if !p.sym("*") {
        return None;
    }
    if p.sym("(") {
        let r = ar(p.id()?)? as u64;
        let neg = if p.sym("+") {
            false
        } else if p.sym("-") {
            true
        } else {
            return None;
        };
        let t = p.id()?.to_ascii_uppercase();
        if !p.sym(")") {
            return None;
        }
        let m = match (t.as_str(), neg) {
            ("T0" | "AR0", false) => 3,
            ("T1", false) => 4,
            ("T0" | "AR0", true) => 5,
            ("T1", true) => 6,
            _ => return None,
        };
        return Some(r << 3 | m);
    }
    let r = ar(p.id()?)? as u64;
    let mut m = 0;
    if p.is_sym("+") {
        p.i += 1;
        m = 1;
    } else if p.is_sym("-") {
        p.i += 1;
        m = 2;
    } else if p.is_sym("(") {
        p.i += 1;
        if !(p.word("T0") || p.word("AR0")) || !p.sym(")") {
            return None;
        }
        m = 7;
    }
    Some(r << 3 | m)
}

fn smem(p: &mut P, m: Modes) -> Option<Mem> {
    let none = |a| Some(Mem { a, qual: Qual::None });
    if p.word("MMAP") {
        if !p.sym("(") {
            return None;
        }
        p.sym("@");
        p.sym("#");
        let e = mmr_expr(p)?;
        return p.sym(")").then_some(Mem { a: MemA::Mmr(e), qual: Qual::Mmap });
    }
    if p.word("PORT") {
        return port(p, m);
    }
    if p.sym("@") {
        p.sym("#");
        // "@AC0L || mmap()" style: register names are taken as MMR addresses
        if let Some(LTok::Id(n)) = p.peek() {
            if let Some(a) = isa::mmr_addr(n) {
                p.i += 1;
                return none(MemA::Mmr(Expr::Num(a as i64)));
            }
        }
        let e = p.expr()?;
        return none(MemA::Dma(e));
    }
    if !p.sym("*") {
        // bare symbol: DP direct
        return match p.peek()? {
            LTok::Id(n) if !is_reserved(n) => none(MemA::Dma(p.expr()?)),
            LTok::Num(_) => none(MemA::Dma(p.expr()?)),
            _ => None,
        };
    }
    if p.word("PORT") {
        return port(p, m);
    }
    if p.word("ABS16") {
        if !p.sym("(") {
            return None;
        }
        let e = imm(p)?;
        return if p.sym(")") { none(MemA::Ext(0x11, 2, e)) } else { None };
    }
    if p.sym("(") {
        if let Some(LTok::Id(n)) = p.peek() {
            if let Some(r) = ar(n) {
                p.i += 1;
                let neg = if p.sym("+") {
                    false
                } else if p.sym("-") {
                    true
                } else {
                    return None;
                };
                let t = p.id()?.to_ascii_uppercase();
                if !p.sym(")") {
                    return None;
                }
                let lo = match (t.as_str(), neg) {
                    ("T0" | "AR0", false) => 0x07,
                    ("T0" | "AR0", true) => 0x09,
                    ("T1", false) if !m.arms => 0x13,
                    ("T1", true) if !m.arms => 0x15,
                    ("T0B" | "AR0B", false) if !m.arms => 0x1d,
                    ("T0B" | "AR0B", true) if !m.arms => 0x1f,
                    _ => return None,
                };
                return none(MemA::Mode(r << 5 | lo));
            }
        }
        let e = imm(p)?;
        return if p.sym(")") { none(MemA::Ext(0x31, 3, e)) } else { None };
    }
    if p.sym("+") {
        let n = p.id()?;
        if n.eq_ignore_ascii_case("CDP") {
            if !p.sym("(") {
                return None;
            }
            let e = imm(p)?;
            return if p.sym(")") { none(MemA::Ext(0xf1, 2, e)) } else { None };
        }
        let r = ar(n)?;
        if p.sym("(") {
            let e = imm(p)?;
            return if p.sym(")") { none(MemA::Ext(r << 5 | 0x0f, 2, e)) } else { None };
        }
        return if m.arms { None } else { none(MemA::Mode(r << 5 | 0x19)) };
    }
    if p.sym("-") {
        let r = ar(p.id()?)?;
        return if m.arms { None } else { none(MemA::Mode(r << 5 | 0x1b)) };
    }
    let n = p.id()?;
    if n.eq_ignore_ascii_case("SP") {
        if !p.sym("(") {
            return None;
        }
        let e = imm(p)?;
        return if p.sym(")") && m.cpl { none(MemA::Off(e)) } else { None };
    }
    if n.eq_ignore_ascii_case("CDP") {
        if p.sym("+") {
            return none(MemA::Mode(0x91));
        }
        if p.sym("-") {
            return none(MemA::Mode(0xb1));
        }
        if p.sym("(") {
            let e = imm(p)?;
            return if p.sym(")") { none(MemA::Ext(0xd1, 2, e)) } else { None };
        }
        return none(MemA::Mode(0x71));
    }
    let r = ar(n)?;
    if p.sym("+") {
        return none(MemA::Mode(r << 5 | 3));
    }
    if p.sym("-") {
        return none(MemA::Mode(r << 5 | 5));
    }
    if p.sym("(") {
        if p.word("T0") || p.word("AR0") {
            return if p.sym(")") { none(MemA::Mode(r << 5 | 0x0b)) } else { None };
        }
        if p.word("T1") {
            return if p.sym(")") && !m.arms { none(MemA::Mode(r << 5 | 0x17)) } else { None };
        }
        if p.word("SHORT") {
            if !p.sym("(") {
                return None;
            }
            let k = const_of(&imm(p)?)?;
            if !p.sym(")") || !p.sym(")") || !m.arms || !(1..=7).contains(&k) {
                return None;
            }
            return none(MemA::Mode(r << 5 | (0x11 + 2 * k as u8)));
        }
        let e = imm(p)?;
        return if p.sym(")") { none(MemA::Ext(r << 5 | 0x0d, 2, e)) } else { None };
    }
    none(MemA::Mode(r << 5 | 1))
}

fn mmr_expr(p: &mut P) -> Option<Expr> {
    if let Some(LTok::Id(n)) = p.peek() {
        if let Some(a) = isa::mmr_addr(n) {
            p.i += 1;
            return Some(Expr::Num(a as i64));
        }
    }
    p.expr()
}

fn port(p: &mut P, m: Modes) -> Option<Mem> {
    if !p.sym("(") {
        return None;
    }
    if p.sym("#") {
        let e = p.expr()?;
        return p.sym(")").then_some(Mem { a: MemA::Ext(0x51, 2, e), qual: Qual::None });
    }
    let mut v = if p.sym("@") {
        p.sym("#");
        Mem { a: MemA::Mmr(p.expr()?), qual: Qual::None }
    } else {
        smem(p, m)?
    };
    v.qual = Qual::PortRead;
    p.sym(")").then_some(v)
}

const REL: [&str; 6] = ["==", "!=", "<", "<=", ">", ">="];

fn cond(p: &mut P) -> Option<u64> {
    let neg = p.sym("!");
    let w = p.id()?.to_ascii_uppercase();
    if w == "OVERFLOW" {
        if !p.sym("(") {
            return None;
        }
        let a = isa::reg_index(p.id()?).filter(|r| *r < 4)?;
        return p.sym(")").then_some(if neg { 0x70 } else { 0x60 } | a);
    }
    if let Some(i) = ["TC1", "TC2", "CARRY"].iter().position(|x| *x == w) {
        let i = i as u64;
        if i < 2 {
            for (o, base) in [("&", 0x68u64), ("|", 0x78), ("^", 0x7c)] {
                if p.sym(o) {
                    let n2 = p.sym("!");
                    let w2 = p.id()?.to_ascii_uppercase();
                    let (a, b) = match (w.as_str(), w2.as_str()) {
                        ("TC1", "TC2") => (neg, n2),
                        ("TC2", "TC1") => (n2, neg),
                        _ => return None,
                    };
                    return Some(base | (a as u64) << 1 | b as u64);
                }
            }
        }
        return Some(if neg { 0x74 } else { 0x64 } + i);
    }
    if neg {
        return None;
    }
    let r = isa::reg_index(&w)?;
    let k = REL.iter().position(|o| p.is_sym(o))? as u64;
    p.i += 1;
    (const_of(&imm(p)?)? == 0).then_some(k << 4 | r)
}

pub fn cond_text(c: u64) -> String {
    match c {
        0..=0x5f => format!("{} {} #0", isa::REG_NAMES[(c & 15) as usize], REL[(c >> 4) as usize]),
        0x60..=0x63 => format!("overflow(AC{})", c & 3),
        0x70..=0x73 => format!("!overflow(AC{})", c & 3),
        0x64..=0x66 | 0x74..=0x76 => format!("{}{}", if c >= 0x70 { "!" } else { "" }, ["TC1", "TC2", "CARRY"][(c & 15) as usize - 4]),
        0x68..=0x6b | 0x78..=0x7f => {
            let o = if c < 0x70 {
                "&"
            } else if c < 0x7c {
                "|"
            } else {
                "^"
            };
            format!("{}TC1 {o} {}TC2", if c & 2 != 0 { "!" } else { "" }, if c & 1 != 0 { "!" } else { "" })
        }
        _ => format!("cond_{c:#x}"),
    }
}
