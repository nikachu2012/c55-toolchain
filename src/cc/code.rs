//! Instruction selection, register allocation and output of assembly text.
//!
//! Machine instructions are text templates: `%0`, `%1`.. stand for the allocated register of an
//! operand (`XARn` for pointers), `%a0` for the plain `ARn` name. `@S3+1@` is a stack slot,
//! `@O2@` the outgoing and `@I2@` the incoming argument area.
use super::ast::Op;
use super::intrin;
use super::ir::*;
use std::collections::{BTreeMap, BTreeSet};

const PHYS: u32 = 16;
/// AC0-3, T0-1, AR0-4
const CALLER: u16 = 0x1f3f;
const AC: u16 = 0x000f;
const TR: u16 = 0x00f0;
const AR: u16 = 0xff00;
const TA: u16 = 0xfff0;
/// the only index register when ARMS = 1
const T0: u16 = 0x0010;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Role {
    Use,
    Def,
    /// written before all inputs are read
    Early,
    Both,
}
use Role::*;

#[derive(Clone, Debug)]
struct Mi {
    t: String,
    ops: Vec<(u32, Role)>,
    clob: u16,
    /// plain copy: ops are [dest Def, source Use]
    mov: bool,
}

struct Code<'a> {
    f: &'a Func,
    /// class and allowed registers of every node
    cl: Vec<Cl>,
    mask: Vec<u16>,
    blocks: Vec<Vec<Mi>>,
    cur: Vec<Mi>,
    /// how to recompute the value of a node instead of spilling it
    remat: BTreeMap<u32, String>,
    nospill: BTreeSet<u32>,
    /// see `opt::widths`
    width: Vec<u8>,
    /// values with one definition and one use
    once: Vec<bool>,
    slots: Vec<(u32, u32)>,
}

pub fn emit(f: &Func, label: &str) -> Result<String, String> {
    for big in [false, true] {
        if let Some(s) = emit_with(f, label, big)? {
            return Ok(short_branches(s));
        }
    }
    Err(format!("stack frame of '{}' is too large", f.name))
}

/// Assemble the text of one function: its size, and the addresses of the labels.
pub fn measure(text: &str) -> Option<(usize, BTreeMap<String, u32>)> {
    let mut names: BTreeSet<&str> = BTreeSet::new();
    for w in text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')) {
        if w.starts_with('_') {
            names.insert(w);
        }
    }
    let mut s = String::from("\t.cpl_on\n\t.arms_on\n");
    names.iter().for_each(|n| s += &format!("\t.global {n}\n"));
    s += &format!("\t.text\n{text}");
    let opt = crate::asm::Options { keep_locals: true, ..Default::default() };
    let o = crate::asm::assemble_str("function", &s, opt).ok()?.object;
    let n = o.sections.iter().map(|s| s.size as usize).sum();
    Some((n, o.symbols.iter().map(|s| (s.name.clone(), s.value)).collect()))
}

/// `BCCK label, reg op #k, temp`: one instruction if the label is near, else a comparison with the constant
/// in the temporary register and a branch. Distances are taken from the long forms and only get smaller.
fn short_branches(s: String) -> String {
    if !s.contains("BCCK") {
        return s;
    }
    let mut n = 0;
    let long: String = s
        .lines()
        .map(|l| match parse_branch(l) {
            Some((u, to, a, op, k, t)) => {
                n += 1;
                format!("K$${n}:\n\tMOV {k}, {t}\n\tCMP{u} {a} {op} {t}, TC1\n\tBCC {to}, TC1\n")
            }
            None => format!("{l}\n"),
        })
        .collect();
    let at = measure(&long).map(|x| x.1).unwrap_or_default();
    n = 0;
    s.lines()
        .map(|l| match parse_branch(l) {
            Some((u, to, a, op, k, t)) => {
                n += 1;
                match (at.get(&format!("K$${n}")), at.get(to)) {
                    (Some(x), Some(y)) if to.contains('$') && (*x as i64 - *y as i64).abs() < 118 => format!("\tBCC{u} {to}, {a} {op} {k}\n"),
                    _ => format!("\tMOV {k}, {t}\n\tCMP{u} {a} {op} {t}, TC1\n\tBCC {to}, TC1\n"),
                }
            }
            None => format!("{l}\n"),
        })
        .collect()
}

type Branch<'a> = (&'a str, &'a str, &'a str, &'a str, &'a str, &'a str);
fn parse_branch(l: &str) -> Option<Branch<'_>> {
    let r = l.strip_prefix("\tBCCK")?;
    let (u, r) = r.split_once(' ')?;
    let mut p = r.split(", ");
    let (to, c, t) = (p.next()?, p.next()?, p.next()?);
    let mut c = c.split(' ');
    Some((u, to, c.next()?, c.next()?, c.next()?, t))
}

/// Add `by` to the operand numbers in a template.
fn renumber(t: &str, by: i32) -> String {
    let mut s = String::new();
    let mut it = t.chars().peekable();
    while let Some(c) = it.next() {
        s.push(c);
        if c == '%' {
            if it.next_if_eq(&'a').is_some() {
                s.push('a');
            }
            let mut n = 0;
            while let Some(d) = it.peek().and_then(|c| c.to_digit(10)) {
                n = n * 10 + d as i32;
                it.next();
            }
            s += &(n + by).to_string();
        }
    }
    s
}

impl Mi {
    /// The memory operand of a plain 16-bit load into operand 0.
    fn load(&self) -> Option<&str> {
        let m = self.t.strip_prefix("MOV ")?.strip_suffix(", %0")?;
        let mem = ["*", "port(", "@S", "@O", "@I"].iter().any(|p| m.starts_with(p));
        (mem && !self.mov && self.ops.first().map_or(false, |o| o.1 == Def)).then_some(m)
    }
}

fn hi(k: i64) -> i64 {
    (k >> 16) as i16 as i64
}

impl<'a> Code<'a> {
    fn node(&mut self, c: Cl) -> u32 {
        self.cl.push(c);
        self.width.push(40);
        self.mask.push(match c {
            Cl::I => TA,
            Cl::P => AR,
            _ => AC,
        });
        self.cl.len() as u32 - 1
    }
    fn node_in(&mut self, c: Cl, m: u16) -> u32 {
        let n = self.node(c);
        self.mask[n as usize] = m;
        n
    }
    fn mi(&mut self, t: impl Into<String>, ops: &[(u32, Role)]) {
        self.cur.push(Mi { t: t.into(), ops: ops.to_vec(), clob: 0, mov: false });
    }
    fn mov(&mut self, d: u32, s: u32) {
        self.cur.push(Mi { t: "MOV %1, %0".into(), ops: vec![(d, Def), (s, Use)], clob: 0, mov: true });
    }
    /// A copy of the node that may be modified, or that is restricted to some registers.
    fn copy(&mut self, s: u32, m: u16) -> u32 {
        let c = self.cl[s as usize];
        let n = self.node(c);
        self.mask[n as usize] &= m;
        self.mov(n, s);
        n
    }
    fn v(&self, v: V) -> u32 {
        v + PHYS
    }
    fn o(&mut self, o: O, c: Cl) -> u32 {
        match o {
            O::R(v) => v + PHYS,
            O::K(k) => {
                let n = self.node(c);
                self.konst(n, k);
                n
            }
        }
    }

    fn konst(&mut self, d: u32, k: i64) {
        let t = match self.cl[d as usize] {
            Cl::I => format!("MOV #{}, %0", k as i16),
            Cl::P => format!("AMOV #{}, %0", k & 0x7f_ffff),
            Cl::Q if k as i32 as i64 != k => {
                let h = (k >> 24) as i16;
                format!(
                    "MOV #{h} << #16, %0\nBSET M40\nSFTS %0, #8\nOR #{} << #8, %0\nOR #{}, %0\nBCLR M40",
                    (k >> 8) & 0xffff,
                    k & 0xff
                )
            }
            _ => {
                let k = k as i32 as i64;
                if k as i16 as i64 == k {
                    format!("MOV #{k}, %0")
                } else if k & 0xffff == 0 {
                    format!("MOV #{} << #16, %0", hi(k))
                } else {
                    format!("MOV #{} << #16, %0\nOR #{}, %0", hi(k), k & 0xffff)
                }
            }
        };
        self.mi(t, &[(d, Def)]);
    }

    /// Memory operand text; the operands it uses are appended to `ops`.
    fn mem(&mut self, m: &Mem, ops: &mut Vec<(u32, Role)>, size: i32) -> String {
        if m.io && m.base == MB::Abs && m.idx.is_none() {
            return format!("port(#{})", m.off & 0xffff);
        }
        let m = &if m.io && !matches!(m.base, MB::R(_)) {
            // ports are reached through a register
            let p = self.node(Cl::P);
            let k = Mem { io: false, ..m.clone() };
            self.addr(p, &k);
            Mem { io: true, vol: m.vol, ..Mem::new(MB::R(p - PHYS)) }
        } else {
            m.clone()
        };
        let s = match &m.base {
            MB::R(v) => {
                let mut v = v + PHYS;
                if self.cl[v as usize] == Cl::I {
                    v = self.copy(v, AR);
                }
                let mut at = |r| {
                    ops.push((v, r));
                    ops.len() - 1
                };
                if m.post != 0 {
                    let n = at(Both);
                    debug_assert_eq!(m.post.abs(), size);
                    format!("*%a{n}{}", if m.post > 0 { "+" } else { "-" })
                } else {
                    let n = at(Use);
                    if let Some(i) = m.idx {
                        let i = self.copy(i + PHYS, T0);
                        ops.push((i, Use));
                        format!("*%a{n}(%{})", ops.len() - 1)
                    } else {
                        match m.off {
                            0 => format!("*%a{n}"),
                            1..=7 => format!("*%a{n}(short(#{}))", m.off),
                            o => format!("*%a{n}(#{o})"),
                        }
                    }
                }
            }
            MB::Sym(s) => format!("*(#{s}{})", if m.off != 0 { format!("{:+}", m.off) } else { String::new() }),
            MB::Abs => format!("*(#{})", m.off & 0x7f_ffff),
            MB::Slot(s) => format!("@S{s}{:+}@", m.off),
            MB::Arg => format!("@I{}@", m.off),
            MB::Out => format!("@O{}@", m.off),
        };
        if m.io { format!("port({s})") } else { s }
    }

    fn addr(&mut self, d: u32, m: &Mem) {
        match &m.base {
            MB::R(p) => self.padd(d, p + PHYS, m.idx.map_or(O::K(m.off as i64), O::R)),
            MB::Abs => self.konst(d, m.off as i64),
            MB::Sym(s) => {
                let x = if m.off != 0 { format!("{:+}", m.off) } else { String::new() };
                self.mi(format!("AMOV #{s}{x}, %0"), &[(d, Def)]);
            }
            _ => {
                let t = self.mem(m, &mut vec![], 1);
                self.mi(format!("AMAR {t}, %0"), &[(d, Def)]);
            }
        }
    }

    fn padd(&mut self, d: u32, p: u32, i: O) {
        match i {
            O::K(0) => self.mov(d, p),
            O::K(k @ (1 | -1)) => {
                let t = self.copy(p, AR);
                self.mi(if k > 0 { "AMAR *%a0+" } else { "AMAR *%a0-" }, &[(t, Both)]);
                self.mov(d, t);
            }
            O::K(k) => {
                let k = k as i16;
                let x = if (1..8).contains(&k) { format!("short(#{k})") } else { format!("#{k}") };
                self.mi(format!("AMAR *%a1({x}), %0"), &[(d, Def), (p, Use)]);
            }
            O::R(v) => {
                let t = self.copy(p, AR);
                self.mi("AADD %1, %a0", &[(t, Both), (v + PHYS, Use)]);
                self.mov(d, t);
            }
        }
    }

    /// d = a op b for a two-address instruction.
    fn two(&mut self, op: &str, d: u32, a: u32, b: u32) {
        let t = self.copy(a, 0xffff);
        self.mi(format!("{op} %1, %0"), &[(t, Both), (b, Use)]);
        self.mov(d, t);
    }

    /// `d = a op memory`, if the last instruction loads the right operand and nothing else needs it.
    fn bin_mem(&mut self, op: Op, d: u32, a: O, b: O) -> bool {
        let (O::R(a), O::R(b)) = (a, b) else { return false };
        let (a, b) = (self.v(a), self.v(b));
        let acc = self.cl[d as usize] != Cl::I;
        let name = match op {
            Op::Add => "ADD",
            Op::Sub => "SUB",
            Op::And if !acc => "AND",
            Op::Or if !acc => "OR",
            Op::Xor if !acc => "XOR",
            _ => return false,
        };
        let Some(l) = self.cur.last() else { return false };
        if a == b || !self.single(b) || l.mov || l.ops.first() != Some(&(b, Def)) {
            return false;
        }
        let Some(m) = l.t.strip_prefix("MOV ").and_then(|m| m.strip_suffix(", %0")) else { return false };
        let word = m.trim_start_matches("uns(").trim_start_matches("dbl(");
        if !["*", "@S", "@O", "@I"].iter().any(|p| word.starts_with(p)) || !acc && word != m || m.contains("<<") {
            return false;
        }
        // operand 1 is now the register
        let t = format!("{name} {}, %1, %0", renumber(m, 1));
        let mut ops = vec![(d, Def), (a, Use)];
        ops.extend(&l.ops[1..]);
        self.cur.pop();
        self.mi(t, &ops);
        true
    }

    fn bin(&mut self, op: Op, d: u32, a: O, b: O, uns: bool) {
        if self.bin_mem(op, d, a, b) {
            return;
        }
        let c = self.cl[d as usize];
        if c == Cl::I { self.bin16(op, d, a, b, uns) } else { self.bin32(op, d, a, b, uns, c == Cl::Q) }
    }

    fn bin16(&mut self, op: Op, d: u32, a: O, b: O, uns: bool) {
        let name = match op {
            Op::Add => "ADD",
            Op::Sub => "SUB",
            Op::And => "AND",
            Op::Or => "OR",
            Op::Xor => "XOR",
            _ => "",
        };
        if let O::K(k) = b {
            let k = k as i16 as i64;
            let mut a = self.o(a, Cl::I);
            // the lower half of an accumulator can be used as it is
            if matches!(op, Op::And | Op::Or | Op::Xor | Op::Add) && !(op == Op::Add && (-15..16).contains(&k)) && self.single(a) {
                if let Some(l) = self.cur.last() {
                    if !l.mov && l.t == "MOV %1, %0" && l.ops[0] == (a, Def) && matches!(self.cl[l.ops[1].0 as usize], Cl::L | Cl::Q) {
                        a = l.ops[1].0;
                        self.cur.pop();
                    }
                }
            }
            match op {
                Op::Add | Op::Sub => {
                    let k = if op == Op::Sub { -k } else { k };
                    if (-15..16).contains(&k) {
                        let t = self.copy(a, TA);
                        self.mi(format!("{} #{}, %0", if k < 0 { "SUB" } else { "ADD" }, k.abs()), &[(t, Both)]);
                        self.mov(d, t);
                    } else {
                        self.mi(format!("ADD #{}, %1, %0", k as i16), &[(d, Def), (a, Use)]);
                    }
                    return;
                }
                Op::And | Op::Or | Op::Xor => {
                    let bit = if op == Op::And { !k } else { k } & 0xffff;
                    if op == Op::Xor && k == -1 {
                        self.mi("NOT %1, %0", &[(d, Def), (a, Use)]);
                    } else if self.cl[a as usize] == Cl::I && bit.count_ones() == 1 && (op == Op::And && k & 0xffff > 255 || op == Op::Or && bit > 255) {
                        // one byte shorter
                        let t = self.copy(a, TA);
                        self.mi(format!("{} ~#{}, %0", if op == Op::And { "BCLR" } else { "BSET" }, bit.trailing_zeros()), &[(t, Both)]);
                        self.mov(d, t);
                    } else {
                        self.mi(format!("{name} #{}, %1, %0", k & 0xffff), &[(d, Def), (a, Use)]);
                    }
                    return;
                }
                Op::Shl | Op::Shr => {
                    let k = k & 31;
                    if k <= 1 || op == Op::Shl && k == 2 {
                        let t = self.copy(a, TA);
                        let l = match (op, uns) {
                            (Op::Shl, _) => "SFTL %0, #1",
                            (_, true) => "SFTL %0, #-1",
                            _ => "SFTS %0, #-1",
                        };
                        for _ in 0..k {
                            self.mi(l, &[(t, Both)]);
                        }
                        self.mov(d, t);
                        return;
                    }
                    let t = self.node(Cl::L);
                    if op == Op::Shl {
                        self.mi("MOV %1, %0", &[(t, Def), (a, Use)]);
                        self.mi(format!("SFTL %0, #{k}"), &[(t, Both)]);
                    } else if uns {
                        self.mi("MOV %1, HI(%0)", &[(t, Def), (a, Use)]);
                        if k == 16 {
                            self.mi("SFTL %0, #-16\nSFTL %0, #-16", &[(t, Both)]);
                        } else {
                            // up to 31 places at once
                            self.mi(format!("SFTL %0, #-{}", 16 + k.min(15)), &[(t, Both)]);
                        }
                    } else {
                        self.mi("MOV %1, %0", &[(t, Def), (a, Use)]);
                        self.mi(format!("SFTS %0, #-{}", k.min(15)), &[(t, Both)]);
                    }
                    self.mi("MOV %1, %0", &[(d, Def), (t, Use)]);
                    return;
                }
                Op::Mul => {
                    let t = self.node(Cl::L);
                    self.mi("MOV %1, HI(%0)", &[(t, Def), (a, Use)]);
                    self.mi(format!("MPYK #{k}, %0, %0"), &[(t, Both)]);
                    self.mi("MOV %1, %0", &[(d, Def), (t, Use)]);
                    return;
                }
                _ => {}
            }
        }
        if let (O::K(k), Op::Sub, O::R(y)) = (a, op, b) {
            let t = self.node(Cl::I);
            let y = self.v(y);
            self.mi("NEG %1, %0", &[(t, Def), (y, Use)]);
            self.bin16(Op::Add, d, O::R(t - PHYS), O::K(k), uns);
            return;
        }
        let (a, b) = (self.o(a, Cl::I), self.o(b, Cl::I));
        match op {
            Op::Mul => {
                let t = self.node(Cl::L);
                let y = self.copy(b, TR);
                self.mi("MOV %1, HI(%0)", &[(t, Def), (a, Use)]);
                self.mi("MPY %1, %0, %0", &[(t, Both), (y, Use)]);
                self.mi("MOV %1, %0", &[(d, Def), (t, Use)]);
            }
            Op::Shl | Op::Shr => {
                let t = self.node(Cl::L);
                if op == Op::Shl {
                    let n = self.copy(b, TR);
                    self.mi("MOV %1, %0", &[(t, Def), (a, Use)]);
                    self.mi("SFTL %0, %1", &[(t, Both), (n, Use)]);
                } else {
                    let n = self.node_in(Cl::I, TR);
                    self.mi("NEG %1, %0", &[(n, Def), (b, Use)]);
                    if uns {
                        self.mi("AND #0xffff, %1, %0", &[(t, Def), (a, Use)]);
                    } else {
                        self.mi("MOV %1, %0", &[(t, Def), (a, Use)]);
                    }
                    self.mi(if uns { "SFTL %0, %1" } else { "SFTS %0, %1" }, &[(t, Both), (n, Use)]);
                }
                self.mi("MOV %1, %0", &[(d, Def), (t, Use)]);
            }
            _ => self.two(name, d, a, b),
        }
    }

    fn bin32(&mut self, op: Op, d: u32, a: O, b: O, uns: bool, q: bool) {
        let c = if q { Cl::Q } else { Cl::L };
        let name = match op {
            Op::Add => "ADD",
            Op::Sub => "SUB",
            Op::And => "AND",
            Op::Or => "OR",
            Op::Xor => "XOR",
            _ => "",
        };
        // shift instructions depend on the 40-bit mode
        let small = match a {
            O::R(v) => self.width[self.v(v) as usize] <= 32,
            O::K(k) => k as i32 as i64 == k,
        };
        // not needed for values of 32 bits, except to bring zeros into bit 39
        let m40 = |s: &str| if q && !(small && !s.contains("SFTL")) { format!("BSET M40\n{s}\nBCLR M40") } else { s.to_string() };
        if let O::K(k) = b {
            let s = if q { k } else { k as i32 as i64 };
            let u = k & 0xffff_ffff;
            match op {
                Op::Add if s as i16 as i64 == s => {
                    let a = self.o(a, c);
                    if s.abs() < 16 {
                        let t = self.copy(a, AC);
                        self.mi(format!("{} #{}, %0", if s < 0 { "SUB" } else { "ADD" }, s.abs()), &[(t, Both)]);
                        self.mov(d, t);
                    } else {
                        self.mi(format!("ADD #{s}, %1, %0"), &[(d, Def), (a, Use)]);
                    }
                    return;
                }
                Op::Add if s & 0xffff == 0 && !q => {
                    let a = self.o(a, c);
                    self.mi(format!("ADD #{} << #16, %1, %0", hi(s)), &[(d, Def), (a, Use)]);
                    return;
                }
                Op::Add if s as i32 as i64 == s => {
                    let a = self.o(a, c);
                    let l = s as i16 as i64;
                    let h = (s - l) >> 16;
                    if h as i16 as i64 == h {
                        self.mi(format!("ADD #{h} << #16, %1, %0\nADD #{l}, %0, %0"), &[(d, Def), (a, Use)]);
                    } else {
                        // 0x7fff8000 and up: the upper part would need 17 bits
                        self.mi(format!("ADD #{} << #16, %1, %0\nADD #16384 << #16, %0, %0\nADD #{l}, %0, %0", h - 16384), &[(d, Def), (a, Use)]);
                    }
                    return;
                }
                Op::And if s >= 0 && s <= 0xffff => {
                    let a = self.o(a, c);
                    self.mi(format!("AND #{s}, %1, %0"), &[(d, Def), (a, Use)]);
                    return;
                }
                Op::And if u & 0xffff == 0 && !q => {
                    let a = self.o(a, c);
                    self.mi(format!("AND #{} << #16, %1, %0", u >> 16), &[(d, Def), (a, Use)]);
                    return;
                }
                Op::Or | Op::Xor if !q || (0..1i64 << 32).contains(&s) => {
                    let mut x = self.o(a, c);
                    let (h, l) = (u >> 16, u & 0xffff);
                    if h != 0 {
                        let t = if l != 0 { self.node(c) } else { d };
                        self.mi(format!("{name} #{h} << #16, %1, %0"), &[(t, Def), (x, Use)]);
                        x = t;
                    }
                    if l != 0 {
                        self.mi(format!("{name} #{l}, %1, %0"), &[(d, Def), (x, Use)]);
                    }
                    return;
                }
                Op::Shl | Op::Shr => {
                    let a = self.o(a, c);
                    let k = k & 63;
                    if q && !small && op == Op::Shl && k == 1 {
                        self.two("ADD", d, a, a);
                        return;
                    }
                    let one = |n: i64| match (op, uns) {
                        (Op::Shl, _) if q && small => format!("SFTS %1, #{n}, %0"),
                        (Op::Shl, _) => format!("SFTL %1, #{n}, %0"),
                        (_, true) => format!("SFTL %1, #-{n}, %0"),
                        _ => format!("SFTS %1, #-{n}, %0"),
                    };
                    let mut t = one(k.min(31));
                    if k > 31 && q && small && op == Op::Shl {
                        // no longer a small value: the rest by doubling
                        for _ in 31..k.min(39) {
                            t += "\nADD %0, %0";
                        }
                    } else if k > 31 {
                        t += &format!("\n{}", one(k.min(39) - 31).replace("%1", "%0"));
                    }
                    self.mi(m40(&t), &[(d, Def), (a, Use)]);
                    return;
                }
                _ => {}
            }
        }
        if let (O::K(0), Op::Sub) = (a, op) {
            let b = self.o(b, c);
            self.mi("NEG %1, %0", &[(d, Def), (b, Use)]);
            return;
        }
        let (a, b) = (self.o(a, c), if matches!(op, Op::Shl | Op::Shr) { self.o(b, Cl::I) } else { self.o(b, c) });
        match op {
            Op::Mul => {
                // (ah + sign of al) * bl + al * bh, then al * bl; the ROUND supplies the sign of al
                let (tl, bl) = (self.node_in(Cl::I, TR), self.node_in(Cl::I, TR));
                let (x, y) = (self.node(Cl::L), self.node(Cl::L));
                self.mi("MOV %1, %0", &[(tl, Def), (a, Use)]);
                self.mi("MOV %1, %0", &[(bl, Def), (b, Use)]);
                self.mi("ROUND %1, %0", &[(x, Def), (a, Use)]);
                self.mi("MPY %1, %0, %0", &[(x, Both), (bl, Use)]);
                self.mi("MAC %1, %2, %0", &[(x, Both), (b, Use), (tl, Use)]);
                self.mi("SFTL %0, #16", &[(x, Both)]);
                self.mi("SFTL %1, #16, %0", &[(y, Def), (b, Use)]);
                self.mi("MPY %1, %0, %0", &[(y, Both), (tl, Use)]);
                self.two("ADD", d, y, x);
            }
            Op::Shl => {
                let n = self.copy(b, TR);
                self.mi(m40(if q && small { "SFTS %1, %2, %0" } else { "SFTL %1, %2, %0" }), &[(d, Def), (a, Use), (n, Use)]);
            }
            Op::Shr => {
                let n = self.node_in(Cl::I, TR);
                self.mi("NEG %1, %0", &[(n, Def), (b, Use)]);
                self.mi(m40(if uns { "SFTL %1, %2, %0" } else { "SFTS %1, %2, %0" }), &[(d, Def), (a, Use), (n, Use)]);
            }
            _ => self.two(name, d, a, b),
        }
    }

    fn single(&self, n: u32) -> bool {
        n >= PHYS && self.once.get((n - PHYS) as usize) == Some(&true)
    }

    /// `m = m op constant` in one instruction, if the last instructions compute just that.
    fn modify(&mut self, m: &Mem, v: V) -> bool {
        let n = self.cur.len();
        let v = self.v(v);
        if !self.single(v) || n < 2 || m.post != 0 {
            return false;
        }
        let last = &self.cur[n - 1];
        let (op, k, x, len) = if last.mov && n >= 4 {
            // a copy is stepped by a small constant
            let (o, c) = (&self.cur[n - 2], &self.cur[n - 3]);
            let t = last.ops[1].0;
            if last.ops[0].0 != v || o.ops.len() != 1 || o.ops[0] != (t, Both) || !c.mov || c.ops[0].0 != t {
                return false;
            }
            let Some((name, k)) = o.t.strip_suffix(", %0").and_then(|x| x.split_once(" #")) else { return false };
            let Ok(k) = k.parse::<i64>() else { return false };
            match name {
                "ADD" => ("ADD", k, c.ops[1].0, 4),
                "SUB" => ("ADD", -k, c.ops[1].0, 4),
                _ => return false,
            }
        } else {
            if last.ops.len() != 2 || last.ops[0] != (v, Def) || last.ops[1].1 != Use {
                return false;
            }
            let Some((name, k)) = last.t.strip_suffix(", %1, %0").and_then(|x| x.split_once(" #")) else { return false };
            let Ok(k) = k.parse::<i64>() else { return false };
            let Some(name) = ["ADD", "AND", "OR", "XOR"].into_iter().find(|x| *x == name) else { return false };
            (name, k, last.ops[1].0, 2)
        };
        let l = &self.cur[n - len];
        if !self.single(x) || l.ops.first() != Some(&(x, Def)) || l.load().is_none() {
            return false;
        }
        let mut ops = vec![(x, Def)];
        let t = self.mem(m, &mut ops, 1);
        let same = self.cur.len() == n && self.cur[n - len].ops == ops && self.cur[n - len].load() == Some(&t[..]);
        self.cur.truncate(n);
        if same {
            self.cur.truncate(n - len);
            ops.remove(0);
            self.mi(format!("{op} #{k}, {}", renumber(&t, -1)), &ops);
        }
        same
    }

    /// Comparisons that need no register: a bit, or a word in memory with a constant.
    fn test(&mut self, op: Op, a: V, k: i64, ops: &mut Vec<(u32, Role)>) -> Option<(String, String)> {
        let a = self.v(a);
        let last = self.cur.last()?;
        if !self.single(a) || last.ops.first() != Some(&(a, Def)) {
            return None;
        }
        let yes = |b: bool| if b { "TC1".to_string() } else { "!TC1".to_string() };
        let from = ops.len() as i32 - 1;
        if k != 0 {
            let s = format!("CMP {} == #{}, TC1", renumber(last.load()?, from), k as i16);
            let m = self.cur.pop().unwrap();
            ops.extend(&m.ops[1..]);
            return Some((s, yes(op == Op::Eq)));
        }
        let b: i64 = last.t.strip_prefix("AND #")?.strip_suffix(", %1, %0")?.parse().ok()?;
        if b.count_ones() != 1 || self.cl[a as usize] != Cl::I {
            return None;
        }
        let x = self.cur.pop().unwrap().ops[1];
        if let Some(l) = self.cur.last() {
            if self.single(x.0) && l.ops.first() == Some(&(x.0, Def)) {
                if let Some(t) = l.load() {
                    let s = format!("BTST #{}, {}, TC1", b.trailing_zeros(), renumber(t, from));
                    let m = self.cur.pop().unwrap();
                    ops.extend(&m.ops[1..]);
                    return Some((s, yes(op == Op::Ne)));
                }
            }
        }
        ops.push(x);
        Some((format!("BTST ~#{}, %{}, TC1", b.trailing_zeros(), ops.len() - 1), yes(op == Op::Ne)))
    }

    /// Comparison with a small constant and branch in one, see `short_branches`.
    fn near_branch(&mut self, op: Op, a: O, b: O, uns: bool, c: Cl, to: &str) -> Option<Mi> {
        let (O::R(v), O::K(k), Cl::I | Cl::L) = (a, b, c) else { return None };
        let v = self.v(v);
        // only four relations exist
        let (r, k) = match op {
            Op::Eq => ("==", k),
            Op::Ne => ("!=", k),
            Op::Lt => ("<", k),
            Op::Ge => (">=", k),
            Op::Le => ("<", k + 1),
            _ => (">=", k + 1),
        };
        if b == O::K(0) || !(if uns { 0 } else { -128 }..128).contains(&k) {
            return None;
        }
        // comparing memory is better still
        let l = self.cur.last();
        if matches!(op, Op::Eq | Op::Ne) && self.single(v) && l.map_or(false, |l| l.ops.first() == Some(&(v, Def)) && l.load().is_some()) {
            return None;
        }
        let t = self.node(c);
        let u = if uns { "U" } else { "" };
        Some(Mi { t: format!("BCCK{u} {to}, %1 {r} #{k}, %0"), ops: vec![(t, Early), (v, Use)], clob: 0, mov: false })
    }

    /// Text that sets TC1 or a direct condition: (setup, condition). Operands go to `ops`.
    fn cmp(&mut self, op: Op, a: O, b: O, uns: bool, c: Cl, ops: &mut Vec<(u32, Role)>) -> (String, String) {
        let zero = matches!(b, O::K(0));
        let eq = matches!(op, Op::Eq | Op::Ne);
        let rel = |o: Op| match o {
            Op::Eq => "==",
            Op::Ne => "!=",
            Op::Lt => "<",
            Op::Le => "<=",
            Op::Gt => ">",
            _ => ">=",
        };
        if let (true, Cl::I, O::R(v), O::K(k)) = (eq, c, a, b) {
            if let Some(x) = self.test(op, v, k, ops) {
                return x;
            }
        }
        let mut push = |n: u32| {
            ops.push((n, Use));
            ops.len() - 1
        };
        if c == Cl::P && !eq {
            // both addresses lie in the same object, hence in the same 64K page
            let (a, b) = (self.o(a, c), self.o(b, c));
            let (x, y) = (push(a), push(b));
            return (format!("CMPU %a{x} {} %a{y}, TC1", rel(op)), "TC1".into());
        }
        let (mut a, mut b) = (a, b);
        let mut c = c;
        if c == Cl::P {
            for x in [&mut a, &mut b] {
                if let O::R(v) = *x {
                    let t = self.node(Cl::L);
                    let s = self.v(v);
                    self.mi("MOV %1, %0", &[(t, Def), (s, Use)]);
                    *x = O::R(t - PHYS);
                }
            }
            c = Cl::L;
        }
        let small = |s: &Self, n: u32| s.width[n as usize] <= 32;
        if zero && (c != Cl::Q || matches!(a, O::R(v) if small(self, self.v(v)))) {
            let op = match (op, uns) {
                (Op::Gt, true) => Op::Ne,
                (Op::Le, true) => Op::Eq,
                (o, _) => o,
            };
            if eq || !uns || matches!(op, Op::Eq | Op::Ne) {
                let a = self.o(a, c);
                let x = push(a);
                return (String::new(), format!("%{x} {} #0", rel(op)));
            }
        }
        let (a, b) = (self.o(a, c), self.o(b, c));
        let (x, y) = (push(a), push(b));
        let c = if c == Cl::Q && small(self, a) && small(self, b) { Cl::L } else { c };
        let s = format!("CMP{} %{x} {} %{y}, TC1", if uns { "U" } else { "" }, rel(op));
        (if c == Cl::Q { format!("BSET M40\n{s}\nBCLR M40") } else { s }, "TC1".into())
    }

    fn copy_block(&mut self, d: &Mem, s: Option<&Mem>, n: u32) {
        let mut ptr = |m: &Mem| {
            let t = self.node(Cl::P);
            self.addr(t, m);
            t
        };
        match s {
            Some(s) => {
                let (d, s) = (ptr(d), ptr(s));
                self.mi(format!("RPT #{}\nMOV *%a1+, *%a0+", n - 1), &[(d, Both), (s, Both)]);
            }
            None => {
                let d = ptr(d);
                self.mi(format!("RPT #{}\nMOV #0, *%a0+", n - 1), &[(d, Both)]);
            }
        }
    }

    /// 40-bit accesses take several steps, which an indexed operand cannot do.
    fn plain(&mut self, m: &Mem) -> Mem {
        if m.idx.is_none() {
            return m.clone();
        }
        let p = self.node(Cl::P);
        self.addr(p, m);
        Mem { vol: m.vol, ..Mem::new(MB::R(p - PHYS)) }
    }

    fn ins(&mut self, i: &I) {
        match i {
            I::K(d, k) => {
                let d = self.v(*d);
                self.konst(d, *k);
            }
            I::A(d, m) => {
                let d = self.v(*d);
                if self.cl[d as usize] == Cl::P {
                    return self.addr(d, m);
                }
                // code address
                let t = self.node(Cl::P);
                self.addr(t, m);
                self.mi("MOV %1, %0", &[(d, Def), (t, Use)]);
            }
            I::Mov(d, s) => {
                let (d, s) = (self.v(*d), self.v(*s));
                self.mov(d, s);
            }
            I::Bin(op, d, a, b, u) => {
                let d = self.v(*d);
                self.bin(*op, d, *a, *b, *u);
            }
            I::Set(op, d, a, b, u, c) => {
                let d = self.v(*d);
                let mut ops = vec![(d, Early)];
                let (s, k) = self.cmp(*op, *a, *b, *u, *c, &mut ops);
                if s.is_empty() {
                    self.mi(format!("MOV #0, %0\nXCCPART {k} || MOV #1, %0"), &ops);
                } else {
                    ops[0].1 = Def;
                    self.mi(format!("{s}\nMOV #0, %0\nXCCPART {k} || MOV #1, %0"), &ops);
                }
            }
            I::Neg(d, s) => {
                let (d, s) = (self.v(*d), self.v(*s));
                self.mi("NEG %1, %0", &[(d, Def), (s, Use)]);
            }
            I::Com(d, s) => {
                let (d, s) = (self.v(*d), self.v(*s));
                self.mi("NOT %1, %0", &[(d, Def), (s, Use)]);
            }
            I::Cv(d, s, x) => {
                let (d, s) = (self.v(*d), self.v(*s));
                let t = match (self.cl[s as usize], self.cl[d as usize]) {
                    (Cl::I, Cl::P) => {
                        let t = self.node(Cl::L);
                        self.mi("AND #0xffff, %1, %0", &[(t, Def), (s, Use)]);
                        self.mi("MOV %1, %0", &[(d, Def), (t, Use)]);
                        return;
                    }
                    (Cl::P, Cl::I) => "MOV %a1, %0",
                    (Cl::I, Cl::L | Cl::Q) if !x => "AND #0xffff, %1, %0",
                    (Cl::L | Cl::Q, Cl::L | Cl::Q) if *x && self.width[s as usize] <= 32 => return self.mov(d, s),
                    (Cl::Q, Cl::L) => return self.mov(d, s),
                    (Cl::L | Cl::Q, Cl::L | Cl::Q) => if *x { "SFTS %1, #0, %0" } else { "SFTL %1, #0, %0" },
                    _ => "MOV %1, %0",
                };
                self.mi(t, &[(d, Def), (s, Use)]);
            }
            I::Hi(d, s) => {
                let (d, s) = (self.v(*d), self.v(*s));
                self.mi("MOV HI(%1), %0", &[(d, Def), (s, Use)]);
            }
            I::ToHi(d, s) => {
                let (d, s) = (self.v(*d), self.v(*s));
                if self.single(s) && self.cur.last().map_or(false, |l| l.ops.first() == Some(&(s, Def)) && l.load().is_some()) {
                    let mut m = self.cur.pop().unwrap();
                    m.t = format!("MOV {} << #16, %0", m.load().unwrap());
                    m.ops[0].0 = d;
                    self.cur.push(m);
                    return;
                }
                self.mi("MOV %1, HI(%0)", &[(d, Def), (s, Use)]);
            }
            I::PAdd(d, p, o) => {
                let (d, p) = (self.v(*d), self.v(*p));
                self.padd(d, p, *o);
            }
            I::MulW(d, a, b) => {
                let (d, a) = (self.v(*d), self.v(*a));
                let t = self.node(Cl::L);
                let b = self.copy(b + PHYS, TR);
                self.mi("MOV %1, HI(%0)", &[(t, Def), (a, Use)]);
                self.mi("MPY %1, %2, %0", &[(d, Def), (b, Use), (t, Use)]);
            }
            I::Mac(d, a, x, y, sub) => {
                let (d, a, x) = (self.v(*d), self.v(*a), self.v(*x));
                let t = self.node(Cl::L);
                let y = self.copy(y + PHYS, TR);
                self.mi("MOV %1, HI(%0)", &[(t, Def), (x, Use)]);
                let acc = self.copy(a, AC);
                self.mi(if *sub { "MAS %2, %1, %0" } else { "MAC %1, %2, %0" }, &[(acc, Both), (t, Use), (y, Use)]);
                self.mov(d, acc);
            }
            I::Ld(d, m, w) => {
                let d = self.v(*d);
                let mut ops = vec![(d, if *w == W::W40 { Early } else { Def })];
                if *w == W::W40 {
                    let m = self.plain(m);
                    let mut at = |s: &mut Self, k: i32| {
                        ops.truncate(1);
                        s.mem(&m.at(k), &mut ops, 1)
                    };
                    let (a, b, c) = (at(self, 1), at(self, 2), at(self, 3));
                    self.mi(
                        format!("MOV {a} << #31, %0\nADD %0, %0\nADD uns({b}) << #16, %0\nADD uns({c}), %0"),
                        &ops,
                    );
                    return;
                }
                let t = self.mem(m, &mut ops, if matches!(w, W::S16 | W::U16) { 1 } else { 2 });
                let t = match w {
                    W::S16 => t,
                    W::U16 => format!("uns({t})"),
                    _ => format!("dbl({t})"),
                };
                self.mi(format!("MOV {t}, %0"), &ops);
            }
            I::St(m, v, w) => {
                if let (W::S16, O::R(v)) = (w, v) {
                    if self.modify(m, *v) {
                        return;
                    }
                }
                let mut ops = vec![];
                match (w, v) {
                    (W::S16, O::K(k)) => {
                        let t = self.mem(m, &mut ops, 1);
                        self.mi(format!("MOV #{}, {t}", *k as i16), &ops);
                    }
                    (W::W40, v) => {
                        let s = self.o(*v, Cl::Q);
                        let m = self.plain(m);
                        ops.push((s, Use));
                        let mut at = |s: &mut Self, k: i32| {
                            ops.truncate(1);
                            s.mem(&m.at(k), &mut ops, 1)
                        };
                        let (z, a, b) = (at(self, 0), at(self, 1), at(self, 2));
                        let (on, off) = if self.width[s as usize] <= 32 { ("", "") } else { ("BSET M40\n", "BCLR M40\n") };
                        self.mi(format!("MOV #0, {z}\n{on}MOV HI(%0 << #-16), {a}\n{off}MOV %0, dbl({b})"), &ops);
                    }
                    (W::Hi, O::K(k)) => {
                        let t = self.mem(m, &mut ops, 1);
                        self.mi(format!("MOV #{}, {t}", hi(*k)), &ops);
                    }
                    (W::Hi, v) => {
                        let s = self.o(*v, Cl::L);
                        ops.push((s, Use));
                        let t = self.mem(m, &mut ops, 1);
                        self.mi(format!("MOV HI(%0), {t}"), &ops);
                    }
                    (w, v) => {
                        let c = match w {
                            W::S16 | W::U16 => Cl::I,
                            W::Ptr => Cl::P,
                            _ => Cl::L,
                        };
                        let s = self.o(*v, c);
                        ops.push((s, Use));
                        let t = self.mem(m, &mut ops, if c == Cl::I { 1 } else { 2 });
                        self.mi(if c == Cl::I { format!("MOV %0, {t}") } else { format!("MOV %0, dbl({t})") }, &ops);
                    }
                }
            }
            I::Call(f, args, r) => {
                let mut ops = vec![];
                let t = match f {
                    Callee::Sym(s) => format!("CALL {s}"),
                    Callee::Reg(v) => {
                        let used: u16 = args.iter().map(|a| 1 << a.1).sum();
                        let n = self.v(*v);
                        let n = self.copy(n, AC & !used);
                        ops.push((n, Use));
                        "CALL %0".into()
                    }
                };
                for (v, p) in args {
                    let v = self.v(*v);
                    self.mov(*p as u32, v);
                    ops.push((*p as u32, Use));
                }
                if let Some((_, p)) = r {
                    ops.push((*p as u32, Def));
                }
                self.cur.push(Mi { t, ops, clob: CALLER, mov: false });
                if let Some((v, p)) = r {
                    let v = self.v(*v);
                    self.mov(v, *p as u32);
                }
            }
            I::Par(v) => {
                let ops: Vec<_> = v.iter().map(|x| (x.1 as u32, Def)).collect();
                self.mi("", &ops);
                for (v, p) in v {
                    let v = self.v(*v);
                    self.mov(v, *p as u32);
                }
            }
            I::Copy(d, s, n) => self.copy_block(d, Some(s), *n),
            I::Zero(d, n) => self.copy_block(d, None, *n),
            I::MacM(d, a, m, n, sub, modes) => {
                let acc = self.copy(a + PHYS, AC);
                let mut ops = vec![(acc, Both)];
                let x = self.mem(m, &mut ops, 1);
                let y = self.mem(n, &mut ops, 1);
                let set = ["FRCT", "SATD"].iter().enumerate().filter(|b| modes >> b.0 & 1 == 1).map(|b| b.1);
                let on: String = set.clone().map(|m| format!("BSET {m}\n")).collect();
                let off: String = set.map(|m| format!("\nBCLR {m}")).collect();
                let op = if *sub { "MASM" } else { "MACM" };
                self.mi(format!("{on}{op} {x}, {y}, %0{off}"), &ops);
                let d = self.v(*d);
                self.mov(d, acc);
            }
            I::MovM(m, n) => {
                let mut ops = vec![];
                let y = self.mem(m, &mut ops, 1);
                let x = self.mem(n, &mut ops, 1);
                self.mi(format!("MOV {x}, {y}"), &ops);
            }
            I::Loop(_) => unreachable!(),
            I::Intrin(k, d, args) => {
                let x = &intrin::TABLE[*k];
                let mut ops = vec![];
                let mut res = 0;
                let mut args: Vec<u32> = args.iter().map(|a| self.v(*a)).collect();
                let on_t = |n: usize| {
                    x.text.lines().any(|l| {
                        ["MPY", "MAC", "MAS", "SFTS"].iter().any(|p| l.starts_with(p)) && l.contains(&format!("%{n}"))
                    })
                };
                for (n, a) in args.iter_mut().enumerate() {
                    if self.cl[*a as usize] == Cl::I && on_t(n + 1) {
                        *a = self.copy(*a, TR);
                    }
                }
                if let Some(d) = d {
                    let d = self.v(*d);
                    res = if x.tie > 0 { self.copy(args[x.tie as usize - 1], 0xffff) } else { self.node(self.cl[d as usize]) };
                    if x.text.contains("EXP") || x.text.contains("BCNT") {
                        self.mask[res as usize] = TR;
                    }
                    ops.push((res, if x.tie > 0 { Both } else if x.text.contains('\n') { Early } else { Def }));
                } else {
                    ops.push((0, Use));
                    ops.clear();
                }
                let mut t = x.text.to_string();
                for (n, a) in args.iter().enumerate() {
                    if x.tie as usize != n + 1 {
                        t = t.replace(&format!("%{}", n + 1), &format!("%#{}", ops.len()));
                        ops.push((*a, Use));
                    }
                }
                for (p, c, m) in [("%t", Cl::L, AC), ("%n", Cl::I, TR)] {
                    if t.contains(p) {
                        let n = self.node_in(c, m);
                        t = t.replace(p, &format!("%#{}", ops.len()));
                        ops.push((n, Early));
                    }
                }
                let t = t.replace("%#", "%");
                let set = |s: &str| x.modes.split_whitespace().map(|m| format!("{s} {m}\n")).collect::<String>();
                self.mi(format!("{}{t}\n{}", set("BSET"), set("BCLR")).trim_end().to_string(), &ops);
                if let Some(d) = d {
                    let d = self.v(*d);
                    self.mov(d, res);
                }
            }
            I::Asm(s) => {
                let t = format!("\u{1}{s}");
                self.cur.push(Mi { t, ops: vec![], clob: CALLER, mov: false });
            }
        }
    }

    /// Copies that are never changed are as wide as the original.
    fn copies(&mut self) {
        let mut defs = vec![0u32; self.cl.len()];
        for (v, r) in self.blocks.iter().flatten().flat_map(|m| &m.ops) {
            defs[*v as usize] += (*r != Use) as u32;
        }
        for m in self.blocks.iter().flatten().filter(|m| m.mov) {
            let (d, s) = (m.ops[0].0 as usize, m.ops[1].0 as usize);
            if d >= PHYS as usize + self.f.cl.len() && defs[d] == 1 {
                self.width[d] = self.width[s];
            }
        }
    }

    fn select(&mut self, label: &str) {
        let f = self.f;
        for (n, b) in f.blocks.iter().enumerate() {
            for i in &b.ins {
                if let I::Loop(c) = i {
                    match c {
                        // the immediate form has 12 bits
                        O::K(k) if *k as u16 > 4095 => {
                            let r = self.node(Cl::I);
                            self.mi(format!("MOV #{}, %0", *k as i16), &[(r, Def)]);
                            self.mi("MOV %0, BRC0", &[(r, Use)]);
                        }
                        O::K(k) => self.mi(format!("MOV #{}, BRC0", *k as u16), &[]),
                        O::R(v) => {
                            let v = self.v(*v);
                            self.mi("MOV %0, BRC0", &[(v, Use)]);
                        }
                    }
                    // the loop is the next block in the layout
                    self.mi(format!("RPTB {label}$E{}", n + 1), &[]);
                    continue;
                }
                self.ins(i);
            }
            let jump = |s: &mut Self, t: usize| {
                if t != n + 1 {
                    s.mi(format!("B {label}$B{t}"), &[]);
                }
            };
            match &b.term {
                Term::Jmp(t) => jump(self, *t),
                Term::Br(op, a, c, u, k, t, e) => {
                    let (mut op, mut t, mut e) = (*op, *t, *e);
                    if t == n + 1 {
                        op = op.not();
                        std::mem::swap(&mut t, &mut e);
                    }
                    let mut ops = vec![];
                    if let Some(m) = self.near_branch(op, *a, *c, *u, *k, &format!("{label}$B{t}")) {
                        self.cur.push(m);
                        jump(self, e);
                        self.blocks.push(std::mem::take(&mut self.cur));
                        continue;
                    }
                    let (s, c) = self.cmp(op, *a, *c, *u, *k, &mut ops);
                    let nl = if s.is_empty() { "" } else { "\n" };
                    self.mi(format!("{s}{nl}BCC {label}$B{t}, {c}"), &ops);
                    jump(self, e);
                }
                Term::Ret(v) => {
                    let mut ops = vec![];
                    if let Some((v, p)) = v {
                        let v = self.v(*v);
                        self.mov(*p as u32, v);
                        ops.push((*p as u32, Use));
                    }
                    self.mi("RET", &ops);
                }
                Term::Next(h, e) => {
                    self.mi(format!("\u{2}{label}$E{h}"), &[]);
                    jump(self, *e);
                }
            }
            let c = std::mem::take(&mut self.cur);
            self.blocks.push(c);
        }
    }
}

struct Graph {
    adj: Vec<BTreeSet<u32>>,
    alias: Vec<u32>,
}

impl Graph {
    fn find(&self, mut n: u32) -> u32 {
        while self.alias[n as usize] != n {
            n = self.alias[n as usize];
        }
        n
    }
    fn edge(&mut self, a: u32, b: u32) {
        if a != b {
            self.adj[a as usize].insert(b);
            self.adj[b as usize].insert(a);
        }
    }
}

impl Code<'_> {
    fn live_out(&self) -> Vec<Vec<u64>> {
        let w = self.cl.len() / 64 + 1;
        let n = self.blocks.len();
        let (mut gen, mut kill) = (vec![vec![0u64; w]; n], vec![vec![0u64; w]; n]);
        for (b, v) in self.blocks.iter().enumerate() {
            for m in v {
                for (r, role) in &m.ops {
                    let (i, s) = (*r as usize / 64, r % 64);
                    if matches!(role, Use | Both) && kill[b][i] >> s & 1 == 0 {
                        gen[b][i] |= 1 << s;
                    }
                }
                for (r, role) in &m.ops {
                    if !matches!(role, Use) {
                        kill[b][*r as usize / 64] |= 1 << (r % 64);
                    }
                }
            }
        }
        let mut out = vec![vec![0u64; w]; n];
        let mut inn = gen;
        let mut again = true;
        while again {
            again = false;
            for b in (0..n).rev() {
                for s in self.f.blocks[b].term.succ() {
                    for x in 0..w {
                        out[b][x] |= inn[s][x];
                    }
                }
                for x in 0..w {
                    let v = inn[b][x] | out[b][x] & !kill[b][x];
                    if v != inn[b][x] {
                        inn[b][x] = v;
                        again = true;
                    }
                }
            }
        }
        out
    }

    /// Color the nodes. Returns the colors, or the nodes to spill.
    fn color(&self, avail: u16) -> Result<Vec<u8>, Vec<u32>> {
        let n = self.cl.len();
        let mut g = Graph { adj: vec![BTreeSet::new(); n], alias: (0..n as u32).collect() };
        let mut mask: Vec<u16> = self.mask.iter().map(|m| m & avail).collect();
        for p in 0..PHYS {
            mask[p as usize] = 1 << p;
        }
        let mut cost = vec![0f64; n];
        let mut moves: Vec<(f64, u32, u32)> = vec![];
        let out = self.live_out();
        for (b, v) in self.blocks.iter().enumerate() {
            let w = 10f64.powi(self.f.blocks[b].depth.min(8) as i32);
            let mut live: BTreeSet<u32> = BTreeSet::new();
            for (i, x) in out[b].iter().enumerate() {
                let mut x = *x;
                while x != 0 {
                    live.insert(i as u32 * 64 + x.trailing_zeros());
                    x &= x - 1;
                }
            }
            for m in v.iter().rev() {
                let src = if m.mov { Some(m.ops[1].0) } else { None };
                if m.mov {
                    moves.push((w, m.ops[0].0, m.ops[1].0));
                }
                let defs: Vec<u32> = m.ops.iter().filter(|o| !matches!(o.1, Use)).map(|o| o.0).collect();
                for d in &defs {
                    for l in &live {
                        if Some(*l) != src {
                            g.edge(*d, *l);
                        }
                    }
                    for e in &defs {
                        g.edge(*d, *e);
                    }
                }
                for p in 0..PHYS {
                    if m.clob >> p & 1 == 1 {
                        for l in &live {
                            if !defs.contains(l) {
                                g.edge(p, *l);
                            }
                        }
                    }
                }
                for (o, r) in &m.ops {
                    cost[*o as usize] += w;
                    if matches!(r, Def | Early) {
                        live.remove(o);
                    }
                }
                for (o, r) in &m.ops {
                    if matches!(r, Use | Both) {
                        // inputs are read while early results are already written
                        for (e, x) in &m.ops {
                            if *x == Early {
                                g.edge(*e, *o);
                            }
                        }
                        live.insert(*o);
                    }
                }
            }
        }
        let deg = |g: &Graph, mask: &[u16], v: u32| {
            g.adj[v as usize].iter().filter(|a| g.alias[**a as usize] == **a && mask[**a as usize] & mask[v as usize] != 0).count()
        };
        // conservative coalescing
        moves.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
        loop {
            let mut any = false;
            for (_, a, b) in &moves {
                let (mut a, mut b) = (g.find(*a), g.find(*b));
                if a == b || g.adj[a as usize].contains(&b) {
                    continue;
                }
                if b < PHYS {
                    std::mem::swap(&mut a, &mut b);
                }
                let m = mask[a as usize] & mask[b as usize];
                if b < PHYS || m == 0 {
                    continue;
                }
                let root = |v: &&u32| g.alias[**v as usize] == **v;
                let ok = if a < PHYS {
                    g.adj[b as usize].iter().filter(root).all(|t| {
                        *t < PHYS
                            || mask[*t as usize] & m == 0
                            || g.adj[*t as usize].contains(&a)
                            || deg(&g, &mask, *t) < mask[*t as usize].count_ones() as usize
                    })
                } else {
                    let all: BTreeSet<u32> =
                        g.adj[a as usize].iter().chain(&g.adj[b as usize]).filter(root).copied().collect();
                    let high = all
                        .iter()
                        .filter(|t| {
                            mask[**t as usize] & m != 0
                                && (**t < PHYS || deg(&g, &mask, **t) >= mask[**t as usize].count_ones() as usize)
                        })
                        .count();
                    high < m.count_ones() as usize
                };
                if !ok {
                    continue;
                }
                g.alias[b as usize] = a;
                mask[a as usize] = m;
                cost[a as usize] += cost[b as usize];
                for t in std::mem::take(&mut g.adj[b as usize]) {
                    g.adj[t as usize].remove(&b);
                    g.edge(a, t);
                }
                any = true;
            }
            if !any {
                break;
            }
        }
        // simplify
        let mut left: Vec<u32> = (PHYS..n as u32).filter(|v| g.alias[*v as usize] == *v).collect();
        let mut gone = vec![false; n];
        let mut degs: Vec<usize> = (0..n as u32).map(|v| deg(&g, &mask, v)).collect();
        let mut stack = vec![];
        let keep: BTreeSet<u32> = self.nospill.iter().map(|v| g.find(*v)).collect();
        while !left.is_empty() {
            let pick = left
                .iter()
                .position(|v| degs[*v as usize] < mask[*v as usize].count_ones() as usize)
                .unwrap_or_else(|| {
                    let c = |v: u32| {
                        let k = if keep.contains(&v) { 1e30 } else { 1.0 };
                        let r = if self.remat.contains_key(&v) { 0.3 } else { 1.0 };
                        cost[v as usize] * k * r / (degs[v as usize] as f64 + 1.0)
                    };
                    let mut b = 0;
                    for i in 1..left.len() {
                        if c(left[i]) < c(left[b]) {
                            b = i;
                        }
                    }
                    b
                });
            let v = left.swap_remove(pick);
            gone[v as usize] = true;
            stack.push(v);
            for a in &g.adj[v as usize] {
                if !gone[*a as usize] && mask[*a as usize] & mask[v as usize] != 0 {
                    degs[*a as usize] = degs[*a as usize].saturating_sub(1);
                }
            }
        }
        // select, preferring the register of a move partner
        let mut pref: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for (_, a, b) in &moves {
            let (a, b) = (g.find(*a), g.find(*b));
            if a != b {
                pref.entry(a).or_default().push(b);
                pref.entry(b).or_default().push(a);
            }
        }
        let mut col = vec![255u8; n];
        for p in 0..PHYS as usize {
            col[p] = p as u8;
        }
        let mut spill = vec![];
        let mut saved = 0u16;
        while let Some(v) = stack.pop() {
            let mut free = mask[v as usize];
            for a in &g.adj[v as usize] {
                let c = col[*a as usize];
                if c != 255 {
                    free &= !(1 << c);
                }
            }
            if free == 0 {
                spill.push(v);
                continue;
            }
            let want = pref.get(&v).and_then(|p| {
                p.iter().map(|x| col[*x as usize]).find(|c| *c != 255 && free >> c & 1 == 1)
            });
            let c = want.unwrap_or_else(|| {
                let cheap = free & CALLER;
                let used = free & saved;
                (if cheap != 0 { cheap } else if used != 0 { used } else { free }).trailing_zeros() as u8
            });
            col[v as usize] = c;
            if CALLER >> c & 1 == 0 {
                saved |= 1 << c;
            }
        }
        if !spill.is_empty() {
            // every member of a coalesced group is spilled
            let s: BTreeSet<u32> = spill.into_iter().collect();
            return Err((PHYS..n as u32).filter(|v| s.contains(&g.find(*v))).collect());
        }
        for v in 0..n as u32 {
            col[v as usize] = col[g.find(v) as usize];
        }
        Ok(col)
    }

    fn spill(&mut self, nodes: &[u32]) -> Result<(), String> {
        let set: BTreeSet<u32> = nodes.iter().copied().collect();
        let mut slot: BTreeMap<u32, usize> = BTreeMap::new();
        let old = std::mem::take(&mut self.blocks);
        for b in old {
            let mut out = Vec::with_capacity(b.len());
            for mut m in b {
                let (mut pre, mut post) = (vec![], vec![]);
                let mut seen: BTreeMap<u32, u32> = BTreeMap::new();
                let ops = m.ops.clone();
                // a definition that will be recomputed at its uses
                if ops.len() == 1 && ops[0].1 == Def && set.contains(&ops[0].0) && self.remat.contains_key(&ops[0].0) {
                    continue;
                }
                for (k, (v, _)) in ops.iter().enumerate() {
                    if !set.contains(v) {
                        continue;
                    }
                    if self.nospill.contains(v) {
                        return Err(format!("out of registers in '{}' ({})", self.f.name, m.t));
                    }
                    let c = self.cl[*v as usize];
                    let t = *seen.entry(*v).or_insert_with(|| {
                        self.cl.push(c);
                        self.width.push(self.width[*v as usize]);
                        self.mask.push(self.mask[*v as usize]);
                        let t = self.cl.len() as u32 - 1;
                        self.nospill.insert(t);
                        t
                    });
                    m.ops[k].0 = t;
                }
                for (v, t) in &seen {
                    // a 40-bit value that fits in 32 bits
                    let c = if self.width[*v as usize] <= 32 && self.cl[*v as usize] == Cl::Q { Cl::L } else { self.cl[*v as usize] };
                    let role = |f: &dyn Fn(Role) -> bool| ops.iter().any(|o| o.0 == *v && f(o.1));
                    if let Some(r) = self.remat.get(v) {
                        pre.push(Mi { t: r.clone(), ops: vec![(*t, Def)], clob: 0, mov: false });
                        continue;
                    }
                    let s = *slot.entry(*v).or_insert_with(|| {
                        self.slots.push(match c {
                            Cl::I => (1, 1),
                            Cl::Q => (4, 2),
                            _ => (2, 2),
                        });
                        self.slots.len() - 1
                    });
                    let a = |o: u32| format!("@S{s}+{o}@");
                    if role(&|r| matches!(r, Use | Both)) {
                        let t_ = match c {
                            Cl::I => format!("MOV {}, %0", a(0)),
                            Cl::Q => format!(
                                // the upper part was rounded to make up for the sign of the lower one
                                "MOV {} << #31, %0\nADD %0, %0\nADD dbl({}), %0",
                                a(1), a(2)
                            ),
                            _ => format!("MOV dbl({}), %0", a(0)),
                        };
                        pre.push(Mi { t: t_, ops: vec![(*t, Def)], clob: 0, mov: false });
                    }
                    if role(&|r| r != Use) {
                        let t_ = match c {
                            Cl::I => format!("MOV %0, {}", a(0)),
                            Cl::Q => format!("BSET M40\nMOV rnd(HI(%0 << #-16)), {}\nBCLR M40\nMOV %0, dbl({})", a(1), a(2)),
                            _ => format!("MOV %0, dbl({})", a(0)),
                        };
                        post.push(Mi { t: t_, ops: vec![(*t, Use)], clob: 0, mov: false });
                    }
                }
                out.extend(pre);
                out.push(m);
                out.extend(post);
            }
            self.blocks.push(out);
        }
        Ok(())
    }

    /// Values that are cheaper to compute again than to keep in memory.
    fn find_remat(&mut self) {
        let mut defs: BTreeMap<u32, (u32, String)> = BTreeMap::new();
        for m in self.blocks.iter().flatten() {
            for (v, r) in &m.ops {
                if *r != Use {
                    let e = defs.entry(*v).or_insert((0, String::new()));
                    e.0 += 1;
                    if m.ops.len() == 1 && *r == Def && m.clob == 0 && (m.t.starts_with("MOV #") || m.t.starts_with("AM")) {
                        e.1 = m.t.clone();
                    }
                }
            }
        }
        self.remat = defs
            .into_iter()
            .filter(|(v, (n, t))| *v >= PHYS && *n == 1 && !t.is_empty())
            .map(|(v, (_, t))| (v, t))
            .collect();
    }
}

fn reg_name(c: Cl, r: u8, plain: bool) -> String {
    match r {
        0..=3 => format!("AC{r}"),
        4..=7 => format!("T{}", r - 4),
        _ if c == Cl::P && !plain => format!("XAR{}", r - 8),
        _ => format!("AR{}", r - 8),
    }
}

fn emit_with(f: &Func, label: &str, big: bool) -> Result<Option<String>, String> {
    let mut cl = vec![Cl::L; 4];
    cl.extend([Cl::I; 4]);
    cl.extend([Cl::P; 8]);
    let mask = vec![0; 16];
    let mut c = Code {
        f,
        cl,
        mask,
        blocks: vec![],
        cur: vec![],
        remat: BTreeMap::new(),
        nospill: BTreeSet::new(),
        width: vec![40; 16],
        once: super::opt::once(f),
        slots: f.slots.clone(),
    };
    f.cl.iter().for_each(|x| {
        c.node(*x);
    });
    for (n, w) in super::opt::widths(f).into_iter().enumerate() {
        c.width[n + PHYS as usize] = w;
    }
    c.select(label);
    c.copies();
    // AR6 is the frame pointer of big frames, and keeps the old stack pointer in interrupt functions
    let fp = big || f.interrupt;
    let avail = if fp { !(1 << 14) } else { !0 };
    let mut col = None;
    for _ in 0..40 {
        c.find_remat();
        match c.color(avail) {
            Ok(x) => {
                col = Some(x);
                break;
            }
            Err(s) => c.spill(&s)?,
        }
    }
    let Some(col) = col else { return Err(format!("register allocation failed in '{}'", f.name)) };

    // frame layout
    let mut used = 0u16;
    for m in c.blocks.iter().flatten() {
        for (v, _) in &m.ops {
            used |= 1 << col[*v as usize];
        }
        used |= m.clob;
    }
    let mut refd = BTreeSet::new();
    for m in c.blocks.iter().flatten() {
        for p in m.t.split("@S").skip(1) {
            refd.insert(p[..p.find(['+', '-']).unwrap()].parse::<usize>().unwrap());
        }
    }
    let mut at = vec![0; c.slots.len()];
    let mut frame = f.out;
    // small objects first: they get the short offsets
    let mut order: Vec<usize> = (0..c.slots.len()).filter(|s| refd.contains(s)).collect();
    order.sort_by_key(|s| c.slots[*s].0);
    for s in order {
        let (n, a) = c.slots[s];
        frame = (frame + a - 1) / a * a;
        at[s] = frame;
        frame += n;
    }
    let mut saves: Vec<u8> = [6u8, 7, 13, 14, 15].into_iter().filter(|r| used >> r & 1 == 1).collect();
    if big && !saves.contains(&14) && !f.interrupt {
        saves.push(14);
    }
    let n = if f.interrupt { 0 } else { saves.len() as u32 };
    if f.interrupt {
        frame += frame & 1;
    } else if (n + frame) % 2 == 0 && (f.calls || frame > 0) {
        frame += 1;
    }
    let args = frame + n + 1;
    if !big && frame + 3 > 125 || frame > 32000 {
        if big || f.interrupt {
            return Err(format!("stack frame of '{}' is too large", f.name));
        }
        return Ok(None);
    }
    let sp = |o: i64| if big { format!("*AR6(#{o})") } else { format!("*SP(#{o})") };
    let mut too_far = false;

    let mut out: Vec<String> = vec![];
    let (mut enter, mut leave) = (vec![], vec![]);
    if f.interrupt {
        interrupt_frame(used, f.calls, frame, &mut enter, &mut leave);
    } else {
        for r in &saves {
            let x = if *r < 8 { format!("PSH T{}", r - 4) } else { format!("PSHBOTH XAR{}", r - 8) };
            leave.insert(0, x.replace("PSH", "POP"));
            enter.push(x);
        }
        if big {
            enter.push("MOV XSP, XAR6".into());
            enter.push(format!("AMAR *AR6(#-{frame}), XAR6"));
            enter.push("MOV XAR6, XSP".into());
            leave.insert(0, "MOV XAR6, XSP".into());
            leave.insert(0, format!("AMAR *AR6(#{frame}), XAR6"));
        } else if frame > 0 {
            enter.push(format!("AADD #-{frame}, SP"));
            leave.insert(0, format!("AADD #{frame}, SP"));
        }
        leave.push("RET".into());
    }
    out.extend(enter);
    // one copy of a long way out is enough
    let mut shared = false;
    let mut rets = c.blocks.iter().flatten().filter(|m| m.t == "RET").count();
    for (b, v) in c.blocks.iter().enumerate() {
        out.push(format!("{label}$B{b}:"));
        for m in v {
            if m.mov && col[m.ops[0].0 as usize] == col[m.ops[1].0 as usize] {
                continue;
            }
            if let Some(s) = m.t.strip_prefix('\u{1}') {
                out.push(format!("\u{1}{s}"));
                continue;
            }
            if let Some(l) = m.t.strip_prefix('\u{2}') {
                // the label belongs to the last instruction of the loop
                if out.last().map_or(true, |x| x.ends_with(':') || x.starts_with('\u{1}')) {
                    out.push("NOP".into());
                }
                let k = out.len() - 1;
                out.insert(k, format!("{l}:"));
                continue;
            }
            if m.t == "RET" {
                rets -= 1;
                // a call as the last thing: the function called returns to our caller
                let bare = !f.interrupt && frame <= 1 && f.out == 0 && refd.is_empty() && leave.len() <= 2;
                if let (true, true, Some(t)) = (bare, rets > 0 || !shared, out.last().and_then(|x| x.strip_prefix("CALL _"))) {
                    let t = format!("B _{t}");
                    out.pop();
                    out.extend(leave[..leave.len() - 1].iter().cloned());
                    out.push(t);
                    continue;
                }
                if leave.len() > 2 && rets > 0 {
                    out.push(format!("B {label}$R"));
                    shared = true;
                } else {
                    out.push(format!("{label}$R:"));
                    out.extend(leave.iter().cloned());
                }
                continue;
            }
            let mut s = String::new();
            let mut it = m.t.chars().peekable();
            while let Some(ch) = it.next() {
                match ch {
                    '%' => {
                        let plain = it.next_if_eq(&'a').is_some();
                        let mut n = 0;
                        while let Some(d) = it.peek().and_then(|c| c.to_digit(10)) {
                            n = n * 10 + d as usize;
                            it.next();
                        }
                        let v = m.ops[n].0 as usize;
                        // a 16-bit argument may sit in the low part of an address register
                        let half = m.mov && m.ops.iter().any(|o| c.cl[o.0 as usize] == Cl::I);
                        s += &reg_name(c.cl[v], col[v], plain || half);
                    }
                    '@' => {
                        let t: String = it.by_ref().take_while(|c| *c != '@').collect();
                        let o = match &t[..1] {
                            "S" => {
                                let p = t.find(['+', '-']).unwrap();
                                at[t[1..p].parse::<usize>().unwrap()] as i64 + t[p..].parse::<i64>().unwrap()
                            }
                            "O" => t[1..].parse().unwrap(),
                            _ => args as i64 + t[1..].parse::<i64>().unwrap(),
                        };
                        too_far |= !big && !(0..128).contains(&o);
                        s += &sp(o);
                    }
                    // stands for the @ of a bit number
                    '~' => s.push('@'),
                    ch => s.push(ch),
                }
            }
            out.extend(s.lines().map(|l| l.to_string()));
        }
    }
    if too_far {
        return Ok(None);
    }
    // the stack was only aligned for calls, and all of them have become jumps
    if frame == 1 && !f.interrupt && refd.is_empty() && !out.iter().any(|l| l.contains("CALL") || l.contains("*SP") || l.starts_with('\u{1}')) {
        out.retain(|l| l != "AADD #-1, SP" && l != "AADD #1, SP");
    }
    Ok(Some(finish(out)))
}

/// Save everything an interrupted program may be using.
fn interrupt_frame(used: u16, calls: bool, frame: u32, enter: &mut Vec<String>, leave: &mut Vec<String>) {
    let mut save = |a: String, b: String| {
        enter.push(a);
        leave.insert(0, b);
    };
    let mut mm = |r: &str, always: bool| {
        if always || calls {
            save(format!("PSH mmap(@{r})"), format!("POP mmap(@{r})"));
        }
    };
    mm("ST3_55", true);
    // BRS1 is pushed before BRC1 because loading BRC1 on the way out loads BRS1 as well
    for r in ["BKC", "BK03", "BK47", "BSA01", "BSA23", "BSA45", "BSA67", "BSAC", "BRC0", "BRS1", "BRC1", "RSA0H", "RSA0L", "REA0H", "REA0L", "RSA1H", "RSA1L", "REA1H", "REA1L", "CSR", "TRN0", "TRN1", "RPTC"] {
        mm(r, false);
    }
    if calls {
        save("PSHBOTH XCDP".into(), "POPBOTH XCDP".into());
    }
    for r in 0..4 {
        if used >> r & 1 == 1 {
            save(format!("PSH mmap(@AC{r}G)"), format!("POP mmap(@AC{r}G)"));
            save(format!("PSH dbl(AC{r})"), format!("POP dbl(AC{r})"));
        }
    }
    for r in 4..8 {
        if used >> r & 1 == 1 {
            save(format!("PSH T{}", r - 4), format!("POP T{}", r - 4));
        }
    }
    for r in 0..8 {
        if used >> (r + 8) & 1 == 1 || r == 6 {
            save(format!("PSHBOTH XAR{r}"), format!("POPBOTH XAR{r}"));
        }
    }
    // the interrupted code may have an odd stack pointer
    enter.push("MOV SP, AR6".into());
    enter.push("BSET CPL".into());
    enter.push("BSET ARMS".into());
    for m in ["M40", "SATD", "FRCT", "C16", "C54CM", "SATA", "RDM"] {
        enter.push(format!("BCLR {m}"));
    }
    enter.push("BSET SXMD".into());
    enter.push("BSET SMUL".into());
    for r in 0..8 {
        enter.push(format!("BCLR AR{r}LC"));
    }
    enter.push("BCLR CDPLC".into());
    enter.push("AND #0xfffe, mmap(@SP)".into());
    if frame > 0 {
        enter.push(format!("AADD #-{frame}, SP"));
    }
    leave.insert(0, "MOV AR6, SP".into());
    leave.push("RETI".into());
}

/// The hardware needs at least two instructions in every round of a block repeat.
fn pad_loops(v: &mut Vec<String>) {
    let mut k = 0;
    while k < v.len() {
        if let Some(e) = v[k].strip_prefix("RPTB ").map(|e| format!("{e}:")) {
            if let Some(n) = v[k..].iter().position(|x| *x == e) {
                if !v[k + 1..k + n].iter().any(|x| !x.ends_with(':')) {
                    v.insert(k + n, "NOP".into());
                }
            }
        }
        k += 1;
    }
}

/// Does the instruction give the same result with FRCT and SATD set?
fn mode_free(l: &str) -> bool {
    let plain = l.starts_with("MOV ") && !["<<", "rnd", "saturate", "HI(AC"].iter().any(|x| l.contains(x));
    plain || l.starts_with("AMAR ") || l.starts_with("AMOV ") || l.starts_with("AADD ")
}

/// Does the instruction give the same result with M40 set?
fn m40_free(l: &str) -> bool {
    let op = l.split(' ').next().unwrap_or("");
    matches!(op, "MOV" | "ADD" | "SUB" | "AND" | "OR" | "XOR" | "AADD" | "AMAR" | "AMOV" | "NOT")
        && (!l.contains("<<") || l.starts_with("ADD uns("))
        && !["rnd", "saturate", "||", "::"].iter().any(|x| l.contains(x))
}

/// Set mode bits once around a hardware loop instead of in every round.
fn hoist_modes(mut v: Vec<String>) -> Vec<String> {
    let mut k = 0;
    while k < v.len() {
        let Some(l) = v[k].strip_prefix("RPTB ").map(|l| format!("{l}:")) else {
            k += 1;
            continue;
        };
        k += 1;
        let Some(e) = v[k..].iter().position(|x| *x == l) else { continue };
        let body: Vec<String> = v[k..k + e].iter().chain(&v[k + e + 1..k + e + 2]).cloned().collect();
        let pick = |p: &str| {
            let mut s: Vec<String> = body.iter().filter_map(|x| x.strip_prefix(p)).map(|x| x.to_string()).collect();
            s.sort();
            s.dedup();
            s
        };
        let (on, off) = (pick("BSET "), pick("BCLR "));
        if on.is_empty() || on != off || on.iter().any(|m| m != "FRCT" && m != "SATD") {
            continue;
        }
        // inside a pair every mode must be on, outside nothing may depend on it
        let mut now = 0;
        let ok = body.iter().all(|x| {
            now += x.starts_with("BSET ") as usize;
            now -= x.starts_with("BCLR ") as usize;
            x.ends_with(':') || x.starts_with('B') || now == on.len() || mode_free(x)
        });
        if !ok || now != 0 || !v[k - 2].ends_with(", BRC0") {
            continue;
        }
        let mut rest: Vec<String> = body.into_iter().filter(|x| !x.starts_with("BSET ") && !x.starts_with("BCLR ")).collect();
        let last = rest.pop().unwrap();
        rest.push(l);
        rest.push(last);
        rest.extend(on.iter().map(|m| format!("BCLR {m}")));
        // before the counter is loaded
        let start = k - 2;
        rest.splice(0..0, v[start..k].to_vec());
        rest.splice(0..0, on.iter().map(|m| format!("BSET {m}")));
        let n = rest.len();
        v.splice(start..k + e + 2, rest);
        k = start + n;
    }
    v
}

/// A loop of one instruction needs no block repeat.
fn repeat_single(v: &mut Vec<String>) {
    let mut k = 0;
    while k + 4 < v.len() + 1 {
        k += 1;
        let Some(e) = v[k].strip_prefix("RPTB ") else { continue };
        let j = k + 1 + v[k + 1].contains("$B") as usize;
        if j + 1 >= v.len() || v[j].strip_suffix(':') != Some(e) {
            continue;
        }
        let i = &v[j + 1];
        let small = i.strip_prefix("MOV #").and_then(|x| x.split(',').next()).map_or(true, |x| x.parse::<i8>().is_ok());
        let args = i.split_once(' ').map_or("", |x| x.1);
        let ok = (i.starts_with("MACM ") || i.starts_with("MASM ") || i.starts_with("MOV ")) && small && args.contains("*AR")
            && !args.contains(['(', '<']);
        let Some(c) = v[k - 1].strip_prefix("MOV ").and_then(|x| x.strip_suffix(", BRC0")) else { continue };
        if !ok {
            continue;
        }
        let new = if c.starts_with('#') { vec![format!("RPT {c}")] } else { vec![format!("MOV {c}, CSR"), "RPT CSR".into()] };
        let i = i.clone();
        v.splice(k - 1..j + 2, new.into_iter().chain([i]));
    }
}

/// Jumps to a jump go straight to its target.
fn thread_jumps(v: &mut [String]) {
    let mut to: BTreeMap<String, String> = BTreeMap::new();
    let mut here: Vec<String> = vec![];
    for l in v.iter() {
        if let Some(n) = l.strip_suffix(':') {
            here.push(n.into());
            continue;
        }
        if let Some(t) = l.strip_prefix("B ") {
            here.drain(..).for_each(|n| {
                to.insert(n, t.into());
            });
        }
        here.clear();
    }
    for l in v.iter_mut() {
        for _ in 0..4 {
            let Some(rest) = l.strip_prefix("B ").or_else(|| l.strip_prefix("BCC")?.split_once(' ').map(|x| x.1)) else { break };
            let name = rest.split(',').next().unwrap().to_string();
            match to.get(&name) {
                Some(t) if *t != name => *l = l.replacen(&name, t, 1),
                _ => break,
            }
        }
    }
}

/// Instructions that several ways to the same place have in common at their end are kept once.
fn merge_tails(v: &mut Vec<String>) {
    let plain = |l: &str| !l.ends_with(':') && !l.starts_with('\u{1}') && !l.starts_with("RPT") && !l.starts_with("B ");
    for n in 0..400 {
        // ways to every label: end of the instructions before the jump, or before the label itself
        let mut ways: std::collections::BTreeMap<String, Vec<usize>> = Default::default();
        for (k, l) in v.iter().enumerate() {
            if let Some(t) = l.strip_prefix("B ") {
                ways.entry(t.into()).or_default().push(k);
            } else if let Some(t) = l.strip_suffix(':') {
                if k > 0 && plain(&v[k - 1]) && !t.contains("$E") {
                    // this one has to stay in place
                    ways.entry(t.into()).or_default().insert(0, k);
                }
            }
        }
        // (length, kept, removed)
        let mut best = (0, 0, 0);
        for w in ways.values() {
            for (i, a) in w.iter().enumerate().take(40) {
                for b in w[i + 1..].iter().take(40) {
                    if v[*b].ends_with(':') {
                        continue;
                    }
                    let mut len = 0;
                    while len < *a.min(b) && v[a - 1 - len] == v[b - 1 - len] && plain(&v[a - 1 - len]) && a - 1 - len != *b {
                        len += 1;
                    }
                    // the pieces must not overlap
                    len = len.min(a.abs_diff(*b).saturating_sub(1));
                    // the instruction after a repeat, and the last one of a loop, stay where they are
                    let bound = |x: usize| x > len && (v[x - len - 1].starts_with("RPT") || v[x - len - 1].contains("$E"));
                    if len > 0 && (bound(*a) || bound(*b)) {
                        len -= 1;
                    }
                    if len > best.0 {
                        best = (len, *a, *b);
                    }
                }
            }
        }
        let (len, a, b) = best;
        if len == 0 {
            return;
        }
        let Some(p) = v.iter().find_map(|l| l.strip_suffix(':').and_then(|l| l.split_once('$')).map(|x| x.0.to_string())) else { return };
        let name = format!("{p}$J{n}");
        let (mut from, to) = (b - len, a - len);
        let label = format!("{name}:");
        v.splice(from..=b, [format!("B {name}")]);
        let at = if to > from { to - len } else { to };
        from = at;
        v.insert(from, label);
    }
}

/// Peephole clean-up of the text.
fn finish(v: Vec<String>) -> String {
    let mut v = hoist_modes(v);
    loop {
        let mut out: Vec<String> = Vec::with_capacity(v.len());
        let n = v.len();
        for (k, l) in v.iter().enumerate() {
            // mode bit cleared and set again
            if let (Some(m), Some(p)) = (l.strip_prefix("BSET "), out.last()) {
                let end = out.len() > 1 && out[out.len() - 2].contains("$E");
                // (not a register bit: `BCLR @#15, T0`)
                if p.strip_prefix("BCLR ") == Some(m) && !m.contains(',') && !end {
                    out.pop();
                    continue;
                }
                // a register bit cleared, then set
                if p.strip_prefix("BCLR ") == Some(m) && m.contains(',') && !end {
                    out.pop();
                }
                // the same with instructions between that work alike in both modes
                if m == "M40" {
                    let j = out.iter().rposition(|x| !m40_free(x)).unwrap_or(0);
                    if out[j] == "BCLR M40" && !(j > 0 && out[j - 1].contains("$E")) {
                        out.remove(j);
                        continue;
                    }
                }
            }
            // unreachable jump after a return or jump
            if let Some(p) = out.last() {
                if (p.starts_with("B ") || p == "RET") && !l.ends_with(':') && !l.starts_with('\u{1}') {
                    continue;
                }
            }
            // jump to the next line
            if let (Some(t), Some(x)) = (l.strip_prefix("B "), v.get(k + 1)) {
                if x.strip_suffix(':') == Some(t) {
                    continue;
                }
            }
            out.push(l.clone());
        }
        let done = out.len() == n;
        v = out;
        if done {
            break;
        }
    }
    thread_jumps(&mut v);
    merge_tails(&mut v);
    repeat_single(&mut v);
    pad_loops(&mut v);
    // labels nobody refers to
    let mut refs: BTreeSet<&str> = BTreeSet::new();
    for l in &v {
        if !l.ends_with(':') {
            for w in l.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')) {
                if w.contains('$') {
                    refs.insert(w);
                }
            }
        }
    }
    let mut s = String::new();
    for l in &v {
        if let Some(n) = l.strip_suffix(':') {
            if refs.contains(n) {
                s += l;
                s.push('\n');
            }
        } else if let Some(a) = l.strip_prefix('\u{1}') {
            s += a;
            s.push('\n');
        } else {
            s += "\t";
            s += l;
            s.push('\n');
        }
    }
    s
}
