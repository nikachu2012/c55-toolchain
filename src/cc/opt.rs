//! Optimisations on the IR.
use super::ast::Op;
use super::ir::*;
use super::parse::eval;
use super::types::*;
use std::collections::BTreeMap;

pub fn run(f: &mut Func, level: u8) {
    clean_cfg(f);
    if level == 0 {
        guard_bits(f);
        dce(f);
        layout(f);
        return;
    }
    early(f);
    fuse_mac(f);
    fold_loads(f);
    guard_bits(f);
    dce(f);
    super::loops::run(f);
    propagate(f);
    dce(f);
    clean_cfg(f);
    share_bases(f);
    layout(f);
}

/// Several accesses to neighbouring absolute addresses go through one pointer: `*(#address)` takes three
/// bytes more than `*ARn(short(#k))`.
fn share_bases(f: &mut Func) {
    if f.interrupt {
        return;
    }
    let key = |m: &Mem| match &m.base {
        MB::Abs => Some(String::new()),
        MB::Sym(s) => Some(s.to_string()),
        _ => None,
    };
    // an offset does not carry into the upper address bits; symbols are objects within one page
    let page = |k: &str, a: i32, b: i32| !k.is_empty() || a >> 16 == b >> 16;
    let usable = |i: &I| matches!(i, I::Ld(_, m, _) | I::St(m, ..) if m.idx.is_none() && m.post == 0 && !m.io);
    for _ in 0..4 {
        // offsets used, by symbol: (offset, block, bytes a word of offset costs)
        let mut at: std::collections::BTreeMap<String, Vec<(i32, usize)>> = Default::default();
        for (b, x) in f.blocks.iter().enumerate() {
            for i in x.ins.iter().filter(|i| usable(i)) {
                if let I::Ld(_, m, w) | I::St(m, _, w) = i {
                    if let Some(k) = key(m) {
                        // 40-bit accesses touch several words
                        for n in 0..if *w == W::W40 { 3 } else { 1 } {
                            at.entry(k.clone()).or_default().push((m.off + n, b));
                        }
                    }
                }
            }
        }
        let calls = |b: usize| f.blocks[b].ins.iter().any(|i| matches!(i, I::Call(..) | I::Asm(_)));
        let any_call = (0..f.blocks.len()).any(calls);
        // (gain, symbol, base offset, block or none for the whole function)
        let mut best: Option<(i32, String, i32, Option<usize>)> = None;
        for (k, v) in &at {
            for (base, _) in v {
                let gain = |b: Option<usize>| {
                    let n: i32 = v
                        .iter()
                        .filter(|x| b.map_or(true, |b| x.1 == b) && page(k, x.0, *base))
                        .map(|x| match x.0 - base {
                            0..=7 => 3,
                            8..=0x3fff => 1,
                            _ => 0,
                        })
                        .sum();
                    n - 6 - if b.map_or(any_call, calls) { 4 } else { 0 }
                };
                for (b, g) in std::iter::once((None, gain(None))).chain(v.iter().map(|x| (Some(x.1), gain(Some(x.1))))) {
                    // a single block is preferred: the register is busy for a shorter time
                    let g = if b.is_some() { g + 1 } else { g };
                    if g >= 3 && best.as_ref().map_or(true, |x| g > x.0) {
                        best = Some((g, k.clone(), *base, b));
                    }
                }
            }
        }
        let Some((_, k, base, only)) = best else { return };
        f.cl.push(Cl::P);
        let p = f.cl.len() as V - 1;
        let mut def = None;
        for (b, x) in f.blocks.iter_mut().enumerate() {
            if only.map_or(false, |o| o != b) {
                continue;
            }
            for (n, i) in x.ins.iter_mut().enumerate() {
                if !usable(i) {
                    continue;
                }
                if let I::Ld(_, m, _) | I::St(m, ..) = i {
                    if key(m).as_ref() == Some(&k) && (0..=0x3fff).contains(&(m.off - base)) && page(&k, m.off, base) {
                        def.get_or_insert((n, Mem { off: base, ..Mem::new(m.base.clone()) }));
                        m.off -= base;
                        m.base = MB::R(p);
                    }
                }
            }
        }
        let (n, m) = def.unwrap();
        let i = if m.base == MB::Abs { I::K(p, base as i64) } else { I::A(p, m) };
        match only {
            Some(b) => f.blocks[b].ins.insert(n, i),
            None => {
                // after the parameters have been taken from their registers
                let n = f.blocks[0].ins.iter().position(|i| matches!(i, I::Par(_))).map_or(0, |n| n + 1);
                f.blocks[0].ins.insert(n, i);
            }
        }
    }
}

/// The passes that only simplify; safe to repeat.
pub fn early(f: &mut Func) {
    clean_cfg(f);
    for _ in 0..4 {
        propagate(f);
        dce(f);
        clean_cfg(f);
    }
}

pub fn ty_of(c: Cl, uns: bool) -> Type {
    match (c, uns) {
        (Cl::I, false) => INT,
        (Cl::I, true) => UINT,
        (Cl::Q, false) => LLONG,
        (Cl::Q, true) => ULLONG,
        (_, false) => LONG,
        _ => ULONG,
    }
}

/// Number of definitions of every register.
pub fn def_counts(f: &Func) -> Vec<u32> {
    let mut n = vec![0; f.cl.len()];
    for b in &f.blocks {
        for i in &b.ins {
            i.defs().iter().for_each(|d| n[*d as usize] += 1);
        }
    }
    n
}

pub fn use_counts(f: &mut Func) -> Vec<u32> {
    let mut n = vec![0; f.cl.len()];
    for b in &mut f.blocks {
        let mut c = |o: &mut O| {
            if let O::R(v) = o {
                n[*v as usize] += 1;
            }
        };
        b.ins.iter_mut().for_each(|i| i.uses(&mut c));
        b.term.uses(&mut c);
    }
    n
}

/// Registers with one definition and one use.
pub fn once(f: &Func) -> Vec<bool> {
    let (d, u) = (def_counts(f), use_counts(&mut f.clone()));
    d.iter().zip(&u).map(|(d, u)| *d == 1 && *u == 1).collect()
}

#[derive(Clone, Debug)]
enum Val {
    K(i64),
    Copy(V),
    /// address: base (register, symbol, slot) + offset or index
    Addr(Mem),
    Cv(V, bool),
    /// operation on a register and a constant
    Bin(Op, V, i64),
    None,
}

struct Known {
    val: Vec<Option<(Val, u32, u32)>>,
    ver: Vec<u32>,
    /// constants and addresses with a single definition hold everywhere
    global: Vec<Option<Val>>,
}

impl Known {
    fn get(&self, v: V) -> Val {
        let i = v as usize;
        if let Some(g) = &self.global[i] {
            return g.clone();
        }
        if let Some((x, a, b)) = &self.val[i] {
            let ok = match x {
                Val::Copy(s) | Val::Cv(s, _) | Val::Bin(_, s, _) => self.ver[*s as usize] == *a,
                Val::Addr(m) => {
                    (if let MB::R(s) = m.base { self.ver[s as usize] == *a } else { true })
                        && m.idx.map_or(true, |s| self.ver[s as usize] == *b)
                }
                _ => true,
            };
            if ok {
                return x.clone();
            }
        }
        Val::None
    }
    fn set(&mut self, d: V, x: Val) {
        let (mut a, mut b) = (0, 0);
        match &x {
            Val::Copy(s) | Val::Cv(s, _) | Val::Bin(_, s, _) => a = self.ver[*s as usize],
            Val::Addr(m) => {
                if let MB::R(s) = m.base {
                    a = self.ver[s as usize];
                }
                if let Some(s) = m.idx {
                    b = self.ver[s as usize];
                }
            }
            _ => {}
        }
        self.val[d as usize] = Some((x, a, b));
    }
}

fn addressable(m: &Mem) -> bool {
    m.idx.is_none() || m.off == 0 && matches!(m.base, MB::R(_))
}

/// Combine an access through a register with what is known about that register.
fn fold_mem(m: &mut Mem, k: &Known) -> bool {
    let MB::R(v) = m.base else { return false };
    if m.post != 0 || m.io {
        return false;
    }
    let n = match k.get(v) {
        Val::Addr(a) if a.idx.is_none() || m.idx.is_none() => {
            Mem { base: a.base, off: a.off + m.off, idx: a.idx.or(m.idx), ..m.clone() }
        }
        Val::K(c) => Mem { base: MB::Abs, off: c as i32 + m.off, ..m.clone() },
        _ => return false,
    };
    if !addressable(&n) || n.off as i16 as i32 != n.off && matches!(n.base, MB::R(_)) {
        return false;
    }
    *m = n;
    true
}

/// Constant, copy and address propagation, folding and local common subexpressions.
fn propagate(f: &mut Func) {
    let defs = def_counts(f);
    let n = f.cl.len();
    let mut k = Known { val: vec![], ver: vec![0; n], global: vec![None; n] };
    let mut par = std::collections::BTreeSet::new();
    for i in f.blocks.iter().flat_map(|b| &b.ins) {
        if let I::Par(p) = i {
            par.extend(p.iter().map(|x| x.0));
        }
    }
    for b in &f.blocks {
        for i in &b.ins {
            match i {
                // a parameter that never changes
                I::Mov(d, s) if defs[*d as usize] == 1 && par.contains(s) && defs[*s as usize] == 1 => {
                    k.global[*d as usize] = Some(Val::Copy(*s))
                }
                I::K(d, c) if defs[*d as usize] == 1 => k.global[*d as usize] = Some(Val::K(*c)),
                I::A(d, m) if defs[*d as usize] == 1 && !matches!(m.base, MB::R(_)) && f.cl[*d as usize] == Cl::P => {
                    k.global[*d as usize] = Some(Val::Addr(Mem { vol: false, io: false, ..m.clone() }));
                }
                _ => {}
            }
        }
    }
    let uses = use_counts(f);
    let Func { blocks, cl, .. } = f;
    let mut new_regs: Vec<Cl> = vec![];
    for b in blocks.iter_mut() {
        k.val = vec![None; n];
        let mut cse: BTreeMap<String, (V, u32)> = BTreeMap::new();
        let mut epoch = 0u32;
        let mut out: Vec<I> = Vec::with_capacity(b.ins.len());
        for mut i in std::mem::take(&mut b.ins) {
            i.uses(&mut |o| {
                if let O::R(v) = o {
                    match k.get(*v) {
                        Val::K(c) => *o = O::K(c),
                        Val::Copy(s) => *o = O::R(s),
                        _ => {}
                    }
                }
            });
            if let Some(m) = i.mem_mut() {
                for _ in 0..4 {
                    if !fold_mem(m, &k) {
                        break;
                    }
                }
            }
            if let I::Copy(a, c, _) = &mut i {
                fold_mem(a, &k);
                fold_mem(c, &k);
            }
            i = simplify(i, &k, cl);
            i = extensions(i, &k, cl, &mut |c, x| {
                let v = (n + new_regs.len()) as V;
                new_regs.push(c);
                out.push(x(v));
                v
            });
            // products of two sign-extended 16-bit values
            if let I::Bin(Op::Mul, d, a, c, _) = i {
                if cl[d as usize] == Cl::L {
                    let mut small = |o: O| match o {
                        O::R(v) => match k.get(v) {
                            Val::Cv(s, true) if cl[s as usize] == Cl::I => Some(s),
                            _ => None,
                        },
                        O::K(c) if c as i16 as i64 == c => {
                            let v = (n + new_regs.len()) as V;
                            new_regs.push(Cl::I);
                            out.push(I::K(v, c));
                            Some(v)
                        }
                        _ => None,
                    };
                    if let O::R(_) = a {
                        if let Some(x) = small(a) {
                            if let Some(y) = small(c) {
                                i = I::MulW(d, x, y);
                            }
                        }
                    }
                }
            }
            // common subexpressions of values that are cheap to keep
            let key = match &i {
                I::Ld(d, m, w) if !m.vol && !m.io && m.post == 0 && matches!(cl[*d as usize], Cl::I | Cl::P) => {
                    Some(format!("{m:?}{w:?}{epoch}"))
                }
                I::Bin(o, d, a, c, u) if cl[*d as usize] == Cl::I => Some(format!("{o:?}{a:?}{c:?}{u}")),
                I::PAdd(_, a, c) => Some(format!("p{a}{c:?}")),
                I::Cv(d, s, x) if cl[*d as usize] == Cl::I => Some(format!("c{s}{x}")),
                _ => None,
            };
            let key = key.map(|mut s| {
                i.uses(&mut |o| {
                    if let O::R(v) = o {
                        if (*v as usize) < n {
                            s += &format!(",{}", k.ver[*v as usize]);
                        }
                    }
                });
                s
            });
            if let Some(s) = &key {
                if let Some((v, ver)) = cse.get(s) {
                    if k.ver[*v as usize] == *ver {
                        i = I::Mov(i.defs()[0], *v);
                    }
                }
            }
            match &i {
                I::St(..) | I::MovM(..) | I::Call(..) | I::Copy(..) | I::Zero(..) | I::Asm(_) => epoch += 1,
                I::Ld(_, m, _) if m.vol => epoch += 1,
                _ => {}
            }
            let ds = i.defs();
            for d in &ds {
                if (*d as usize) < n {
                    k.ver[*d as usize] += 1;
                    k.val[*d as usize] = None;
                }
            }
            let self_use = {
                let mut s = false;
                i.uses(&mut |o| s |= matches!(o, O::R(v) if ds.contains(v)));
                s
            };
            if !self_use && ds.iter().all(|d| (*d as usize) < n) {
                match &i {
                    I::K(d, c) => k.set(*d, Val::K(*c)),
                    I::Mov(d, s) if (*s as usize) < n => k.set(*d, Val::Copy(*s)),
                    I::A(d, m) if cl[*d as usize] == Cl::P => k.set(*d, Val::Addr(Mem { vol: false, io: false, ..m.clone() })),
                    I::PAdd(d, p, O::K(c)) => k.set(*d, Val::Addr(Mem { off: *c as i32, ..Mem::new(MB::R(*p)) })),
                    // an indexed access costs a register; not for addresses used in many places
                    I::PAdd(d, p, O::R(x)) if uses[*d as usize] <= 2 => {
                        k.set(*d, Val::Addr(Mem { idx: Some(*x), ..Mem::new(MB::R(*p)) }))
                    }
                    I::Cv(d, s, x) if (*s as usize) < n => k.set(*d, Val::Cv(*s, *x)),
                    I::ToHi(d, s) => k.set(*d, Val::Bin(Op::Shl, *s, 16)),
                    I::Bin(o, d, O::R(s), O::K(c), _) if (*s as usize) < n => k.set(*d, Val::Bin(*o, *s, *c)),
                    _ => {}
                }
                if let (Some(s), [d]) = (key, &ds[..]) {
                    if !matches!(i, I::Mov(..)) {
                        cse.insert(s, (*d, k.ver[*d as usize]));
                    }
                }
            }
            out.push(i);
        }
        b.ins = out;
        let mut sub = |o: &mut O| {
            if let O::R(v) = o {
                match k.get(*v) {
                    Val::K(c) => *o = O::K(c),
                    Val::Copy(s) => *o = O::R(s),
                    _ => {}
                }
            }
        };
        b.term.uses(&mut sub);
        if let Term::Br(op, x, y, u, c, t, e) = b.term.clone() {
            let (mut op, mut x, mut y) = (op, x, y);
            if let (O::K(_), O::R(_)) = (x, y) {
                std::mem::swap(&mut x, &mut y);
                op = op.swap();
            }
            b.term = Term::Br(op, x, y, u, c, t, e);
            if let (O::K(p), O::K(q)) = (x, y) {
                let ty = ty_of(c, u);
                let r = eval(op, ty.wrap(p), ty.wrap(q), &ty).unwrap_or(0);
                b.term = Term::Jmp(if r != 0 { t } else { e });
            }
        }
    }
    cl.extend(new_regs);
}

/// Sign extensions written with masks, and moves to and from the upper half of an accumulator.
fn extensions(i: I, k: &Known, cl: &[Cl], new: &mut dyn FnMut(Cl, &dyn Fn(V) -> I) -> V) -> I {
    let acc = |v: V| cl.get(v as usize).map_or(false, |c| matches!(c, Cl::L | Cl::Q));
    match i {
        I::Bin(Op::And, d, O::R(x), O::K(0xffff_ffff), _) if cl[d as usize] == Cl::Q => I::Cv(d, x, false),
        // ((z & 2^(m+1) - 1) ^ 2^m) - 2^m
        I::Bin(Op::Add, d, O::R(x), O::K(c), _) if c < 0 && acc(d) && (-c).count_ones() == 1 => {
            let m = (-c).trailing_zeros();
            let Val::Bin(Op::Xor, y, b) = k.get(x) else { return i };
            if b != -c {
                return i;
            }
            let z = match k.get(y) {
                Val::Bin(Op::And, z, a) if a == 2 * b - 1 => z,
                Val::Cv(z, false) if m == 31 && cl[z as usize] == Cl::Q => z,
                _ => return i,
            };
            let c = cl[d as usize];
            let n = if c == Cl::Q { 39 } else { 31 } - m as i64;
            match m {
                31 if c == Cl::Q => I::Cv(d, z, true),
                15 => {
                    let t = new(Cl::I, &|t| I::Cv(t, z, true));
                    I::Cv(d, t, true)
                }
                _ if n < 0 => i,
                _ => {
                    let t = new(c, &|t| I::Bin(Op::Shl, t, O::R(z), O::K(n), false));
                    I::Bin(Op::Shr, d, O::R(t), O::K(n), false)
                }
            }
        }
        // two halves put together: an addition can take the lower one from memory
        I::Bin(Op::Or, d, O::R(x), O::R(y), u) if acc(d) => {
            let high = |v: V| matches!(k.get(v), Val::Bin(Op::Shl, _, 16));
            let low = |v: V| matches!(k.get(v), Val::Cv(s, false) if cl[s as usize] == Cl::I);
            if high(x) && low(y) {
                I::Bin(Op::Add, d, O::R(x), O::R(y), u)
            } else if high(y) && low(x) {
                I::Bin(Op::Add, d, O::R(y), O::R(x), u)
            } else {
                i
            }
        }
        I::Cv(d, s, _) if cl[d as usize] == Cl::I && acc(s) => match k.get(s) {
            Val::Bin(Op::Shr, a, 16) if acc(a) => I::Hi(d, a),
            _ => i,
        },
        I::Bin(Op::Shl, d, O::R(s), O::K(16), _) if acc(d) => match k.get(s) {
            Val::Cv(a, x) if cl[a as usize] == Cl::I && (x || cl[d as usize] == Cl::L) => I::ToHi(d, a),
            _ => i,
        },
        i => i,
    }
}

/// How many bits of an accumulator a value takes at most, sign included: up to 32 means that bits 39-31
/// are equal. For 32-bit values this is about what the register really holds.
pub fn widths(f: &Func) -> Vec<u8> {
    use super::intrin::TABLE;
    let mut w = vec![1u8; f.cl.len()];
    let bits = |k: i64| (65 - if k < 0 { !k } else { k }.leading_zeros()).min(40) as u8;
    loop {
        let mut again = false;
        for i in f.blocks.iter().flat_map(|b| &b.ins) {
            for d in i.defs() {
                let c = f.cl[d as usize];
                if !matches!(c, Cl::L | Cl::Q) {
                    continue;
                }
                let q = c == Cl::Q;
                let of = |o: &O| match o {
                    O::R(v) if f.cl[*v as usize] == Cl::I => 16,
                    O::R(v) => w[*v as usize],
                    O::K(k) => bits(if q { *k } else { *k as i32 as i64 }),
                };
                let n = match i {
                    I::K(_, k) => bits(if q { *k } else { *k as i32 as i64 }),
                    I::Set(..) => 2,
                    I::Mov(_, s) => w[*s as usize],
                    I::Ld(_, _, m) => match m {
                        W::S16 => 16,
                        W::U16 => 17,
                        W::W32 => 32,
                        _ => 40,
                    },
                    I::MulW(..) | I::ToHi(..) => 32,
                    I::Mac(_, a, ..) => w[*a as usize].max(32) + 1,
                    I::Neg(_, s) => w[*s as usize] + 1,
                    I::Com(_, s) => w[*s as usize],
                    I::Cv(_, s, x) => match (f.cl[*s as usize], c) {
                        (Cl::I, _) => 16 + !x as u8,
                        (Cl::Q, Cl::L) => w[*s as usize],
                        (Cl::L | Cl::Q, _) => if *x { w[*s as usize].min(32) } else { 33 },
                        _ => 40,
                    },
                    I::Bin(op, _, a, b, u) => match (op, b) {
                        (Op::Add | Op::Sub, _) => of(a).max(of(b)) + 1,
                        (Op::And, O::K(k)) if *k >= 0 && (q || *k as i32 as i64 == *k) => bits(*k),
                        // the constant does not reach bits 39-32
                        (Op::And | Op::Or | Op::Xor, O::K(k)) if !q && (*k as i32) < 0 => of(a).max(33),
                        (Op::And | Op::Or | Op::Xor, _) => of(a).max(of(b)),
                        (Op::Shl, _) if !q => 33,
                        (Op::Shl, O::K(k)) => of(a).saturating_add((*k & 63) as u8),
                        (Op::Shr, O::K(k)) => {
                            let k = (*k & 63) as u8;
                            match (q, u) {
                                (_, false) => of(a).min(if q { 40 } else { 32 }).saturating_sub(k).max(1),
                                (true, true) if k > 0 => 41u8.saturating_sub(k).max(1),
                                (false, true) => 33u8.saturating_sub(k).max(1),
                                _ => 40,
                            }
                        }
                        (Op::Shr, _) if !q && !u => 32,
                        _ => 40,
                    },
                    I::Intrin(k, ..) if !q => {
                        let x = &TABLE[*k];
                        if x.modes.contains("SATD") || x.text.starts_with("SAT ") || x.name.starts_with("_lmpy") { 32 } else { 40 }
                    }
                    _ => 40,
                };
                let n = n.min(40);
                if n > w[d as usize] {
                    w[d as usize] = n;
                    again = true;
                }
            }
        }
        if !again {
            return w;
        }
    }
}

fn simplify(i: I, k: &Known, cl: &[Cl]) -> I {
    match i {
        I::Bin(op, d, a, b, u) => {
            let ty = ty_of(cl[d as usize], u);
            let (mut a, mut b) = (a, b);
            if let (O::K(x), O::K(y)) = (a, b) {
                if let Some(v) = eval(op, ty.wrap(x), ty.wrap(y), &ty) {
                    return I::K(d, ty.wrap(v));
                }
            }
            if matches!(op, Op::Add | Op::Mul | Op::And | Op::Or | Op::Xor) && matches!(a, O::K(_)) {
                std::mem::swap(&mut a, &mut b);
            }
            if let (O::R(x), O::K(c)) = (a, b) {
                let c = ty.wrap(c);
                let nop = match op {
                    Op::Add | Op::Sub | Op::Or | Op::Xor | Op::Shl | Op::Shr => c == 0,
                    Op::Mul => c == 1,
                    Op::And => c == ty.wrap(-1),
                    _ => false,
                };
                if nop {
                    return I::Mov(d, x);
                }
                if c == 0 && matches!(op, Op::Mul | Op::And) {
                    return I::K(d, 0);
                }
                if op == Op::Mul && c > 0 && c & (c - 1) == 0 {
                    return I::Bin(Op::Shl, d, a, O::K(c.trailing_zeros() as i64), u);
                }
                if op == Op::Sub {
                    return I::Bin(Op::Add, d, a, O::K(ty.wrap(-c)), u);
                }
                return I::Bin(op, d, a, O::K(c), u);
            }
            I::Bin(op, d, a, b, u)
        }
        I::Set(op, d, O::K(x), O::K(y), u, c) => {
            let ty = ty_of(c, u);
            I::K(d, eval(op, ty.wrap(x), ty.wrap(y), &ty).unwrap_or(0))
        }
        I::Set(op, d, O::K(x), b, u, c) => I::Set(op.swap(), d, b, O::K(x), u, c),
        I::Neg(d, s) => match k.get(s) {
            Val::K(c) => I::K(d, ty_of(cl[d as usize], false).wrap(-c)),
            _ => i,
        },
        I::Com(d, s) => match k.get(s) {
            Val::K(c) => I::K(d, ty_of(cl[d as usize], false).wrap(!c)),
            _ => i,
        },
        I::Cv(d, s, x) => match k.get(s) {
            Val::K(c) => {
                let c = ty_of(cl[s as usize], !x).wrap(c);
                I::K(d, if cl[d as usize] == Cl::P { c } else { ty_of(cl[d as usize], false).wrap(c) })
            }
            // truncation of an extension
            Val::Cv(o, _) if cl[o as usize] == cl[d as usize] && cl[d as usize] == Cl::I => I::Mov(d, o),
            _ => i,
        },
        I::PAdd(d, p, O::K(c)) => match k.get(p) {
            Val::K(b) => I::K(d, b + c),
            Val::Addr(m) if m.idx.is_none() => I::A(d, m.at(c as i32)),
            _ if c == 0 => I::Mov(d, p),
            _ => i,
        },
        I::Mov(d, s) => match k.get(s) {
            Val::K(c) => I::K(d, c),
            _ => i,
        },
        I::A(d, m) if cl[d as usize] == Cl::P => match m.base {
            MB::R(p) if m.idx.is_none() => {
                if m.off == 0 { I::Mov(d, p) } else { I::PAdd(d, p, O::K(m.off as i64)) }
            }
            MB::R(p) if m.off == 0 => I::PAdd(d, p, O::R(m.idx.unwrap())),
            MB::Abs if m.idx.is_none() => I::K(d, m.off as i64),
            _ => I::A(d, m),
        },
        i => i,
    }
}

/// Live registers at the start of every block, as bit sets.
pub fn liveness(f: &mut Func) -> Vec<Vec<u64>> {
    let w = f.cl.len() / 64 + 1;
    let n = f.blocks.len();
    let mut gen = vec![vec![0u64; w]; n];
    let mut kill = vec![vec![0u64; w]; n];
    for (b, bl) in f.blocks.iter_mut().enumerate() {
        let (g, k) = (&mut gen[b], &mut kill[b]);
        let u = |o: &mut O, g: &mut Vec<u64>, k: &Vec<u64>| {
            if let O::R(v) = o {
                let v = *v as usize;
                if k[v / 64] >> (v % 64) & 1 == 0 {
                    g[v / 64] |= 1 << (v % 64);
                }
            }
        };
        for i in &mut bl.ins {
            i.uses(&mut |o| u(o, g, k));
            for d in i.defs() {
                k[d as usize / 64] |= 1 << (d % 64);
            }
        }
        bl.term.uses(&mut |o| u(o, g, k));
    }
    let mut inn = gen.clone();
    let mut again = true;
    while again {
        again = false;
        for b in (0..n).rev() {
            for s in f.blocks[b].term.succ() {
                for x in 0..w {
                    let v = inn[b][x] | inn[s][x] & !kill[b][x];
                    if v != inn[b][x] {
                        inn[b][x] = v;
                        again = true;
                    }
                }
            }
        }
    }
    inn
}

pub fn dce(f: &mut Func) {
    loop {
        let live = liveness(f);
        let mut changed = false;
        for b in 0..f.blocks.len() {
            let mut l = vec![0u64; f.cl.len() / 64 + 1];
            for s in f.blocks[b].term.succ() {
                l.iter_mut().zip(&live[s]).for_each(|(a, b)| *a |= b);
            }
            let bl = &mut f.blocks[b];
            let set = |l: &mut Vec<u64>, o: &O| {
                if let O::R(v) = o {
                    l[*v as usize / 64] |= 1 << (v % 64);
                }
            };
            bl.term.uses(&mut |o| set(&mut l, o));
            let mut keep = vec![true; bl.ins.len()];
            for (k, i) in bl.ins.iter_mut().enumerate().rev() {
                let ds = i.defs();
                let used = ds.iter().any(|d| l[*d as usize / 64] >> (d % 64) & 1 == 1);
                let nop = matches!(i, I::Mov(a, b) if a == b);
                if i.pure_() && !used || nop {
                    keep[k] = false;
                    changed = true;
                    continue;
                }
                ds.iter().for_each(|d| l[*d as usize / 64] &= !(1 << (d % 64)));
                i.uses(&mut |o| set(&mut l, o));
            }
            let mut it = keep.iter();
            bl.ins.retain(|_| *it.next().unwrap());
        }
        if !changed {
            break;
        }
    }
}

/// Remove unreachable and empty blocks and join straight lines.
pub fn clean_cfg(f: &mut Func) {
    loop {
        let mut changed = false;
        let n = f.blocks.len();
        // jumps to empty blocks
        for b in 0..n {
            let mut t = f.blocks[b].term.clone();
            t.succ_mut(&mut |s| {
                for _ in 0..16 {
                    let x = &f.blocks[*s];
                    match x.term {
                        Term::Jmp(d) if x.ins.is_empty() && d != *s => {
                            *s = d;
                            changed = true;
                        }
                        _ => break,
                    }
                }
            });
            if let Term::Br(_, _, _, _, _, x, y) = t {
                if x == y {
                    t = Term::Jmp(x);
                    changed = true;
                }
            }
            f.blocks[b].term = t;
        }
        let mut preds = vec![0; n];
        preds[0] = 1;
        let mut seen = vec![false; n];
        let mut work = vec![0];
        while let Some(b) = work.pop() {
            if std::mem::replace(&mut seen[b], true) {
                continue;
            }
            for s in f.blocks[b].term.succ() {
                preds[s] += 1;
                work.push(s);
            }
        }
        for b in 0..n {
            if !seen[b] {
                continue;
            }
            while let Term::Jmp(s) = f.blocks[b].term {
                if s == b || s == 0 || preds[s] != 1 {
                    break;
                }
                let x = std::mem::replace(&mut f.blocks[s], Block { ins: vec![], term: Term::Ret(None), depth: 0 });
                seen[s] = false;
                f.blocks[b].ins.extend(x.ins);
                f.blocks[b].term = x.term;
                f.blocks[b].depth = f.blocks[b].depth.min(x.depth);
                changed = true;
            }
        }
        // compact
        if seen.iter().any(|s| !s) {
            let mut map = vec![0; n];
            let mut k = 0;
            for b in 0..n {
                map[b] = k;
                k += seen[b] as usize;
            }
            let mut it = seen.iter();
            f.blocks.retain(|_| *it.next().unwrap());
            for b in &mut f.blocks {
                b.term.succ_mut(&mut |s| *s = map[*s]);
            }
        }
        if !changed {
            return;
        }
    }
}

/// Order the blocks so that most jumps fall through.
fn layout(f: &mut Func) {
    let n = f.blocks.len();
    let mut order = vec![];
    let mut done = vec![false; n];
    let mut work = vec![0];
    while let Some(mut b) = work.pop() {
        while !done[b] {
            done[b] = true;
            order.push(b);
            match f.blocks[b].term {
                Term::Jmp(s) => b = s,
                Term::Br(.., t, e) | Term::Next(t, e) => {
                    // stay in the deeper block
                    let (a, z) = if !done[t] && (done[e] || f.blocks[t].depth > f.blocks[e].depth) { (t, e) } else { (e, t) };
                    work.push(z);
                    b = a;
                }
                Term::Ret(_) => {}
            }
        }
    }
    let mut map = vec![0; n];
    order.iter().enumerate().for_each(|(k, b)| map[*b] = k);
    let mut old: Vec<Option<Block>> = std::mem::take(&mut f.blocks).into_iter().map(Some).collect();
    f.blocks = order.iter().map(|b| old[*b].take().unwrap()).collect();
    for b in &mut f.blocks {
        b.term.succ_mut(&mut |s| *s = map[*s]);
    }
}

/// 32-bit arithmetic may leave anything in bits 39-32 of an accumulator. Most instructions ignore
/// them, but those behind many intrinsics (saturation, rounding, norm) do not.
fn guard_bits(f: &mut Func) {
    use super::intrin::TABLE;
    let dirty: Vec<bool> = widths(f).iter().map(|w| *w > 32).collect();
    let Func { blocks, cl, .. } = f;
    for b in blocks {
        let mut out = Vec::with_capacity(b.ins.len());
        for mut i in std::mem::take(&mut b.ins) {
            if let I::Intrin(k, _, args) = &mut i {
                // shifts and comparisons take 32 bits
                if !["SFTS ", "MAX ", "MIN ", "NEG %2"].iter().any(|p| TABLE[*k].text.starts_with(p)) {
                    for a in args.iter_mut() {
                        if cl[*a as usize] != Cl::L || dirty.get(*a as usize) != Some(&true) {
                            continue;
                        }
                        let n = cl.len() as V;
                        cl.push(Cl::L);
                        out.push(I::Cv(n, *a, true));
                        *a = n;
                    }
                }
            }
            out.push(i);
        }
        b.ins = out;
    }
}

/// a + x * y with a single use of the product.
fn fuse_mac(f: &mut Func) {
    let (defs, uses) = (def_counts(f), use_counts(f));
    for b in &mut f.blocks {
        let mut prod: BTreeMap<V, (usize, V, V)> = BTreeMap::new();
        for k in 0..b.ins.len() {
            let hit = match b.ins[k] {
                I::Bin(op @ (Op::Add | Op::Sub), d, O::R(x), O::R(y), _) => {
                    let ok = |v: &V| uses[*v as usize] == 1 && defs[*v as usize] == 1;
                    if let Some(p) = prod.get(&y).filter(|_| ok(&y) && x != y) {
                        Some((d, x, *p, op == Op::Sub))
                    } else if let Some(p) = prod.get(&x).filter(|_| ok(&x) && op == Op::Add && x != y) {
                        Some((d, y, *p, false))
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some((d, a, (at, x, y), sub)) = hit {
                b.ins[k] = I::Mac(d, a, x, y, sub);
                b.ins[at] = I::Mov(0, 0);
            }
            for d in b.ins[k].defs() {
                prod.retain(|_, p| p.1 != d && p.2 != d);
            }
            if let I::MulW(d, x, y) = b.ins[k] {
                if x != d && y != d {
                    prod.insert(d, (k, x, y));
                }
            }
        }
        b.ins.retain(|i| !matches!(i, I::Mov(a, b) if a == b));
    }
}

/// Load straight into an accumulator instead of loading and converting,
/// and store the low half of an accumulator directly.
fn fold_loads(f: &mut Func) {
    let (defs, uses) = (def_counts(f), use_counts(f));
    let cl = &f.cl;
    for b in &mut f.blocks {
        let mut at: BTreeMap<V, usize> = BTreeMap::new();
        for k in 0..b.ins.len() {
            match b.ins[k].clone() {
                I::Ld(d, _, W::S16) if cl[d as usize] == Cl::I && defs[d as usize] == 1 && uses[d as usize] == 1 => {
                    at.insert(d, k);
                }
                I::Cv(d, s, x) if matches!(cl[d as usize], Cl::L | Cl::Q) && defs[d as usize] == 1 => {
                    if let Some(j) = at.remove(&s) {
                        if let I::Ld(_, m, _) = b.ins[j].clone() {
                            if !m.io {
                                b.ins[j] = I::Ld(d, m, if x { W::S16 } else { W::U16 });
                                b.ins[k] = I::Mov(0, 0);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        b.ins.retain(|i| !matches!(i, I::Mov(a, b) if a == b));
        // store of a truncated value
        let mut cv: BTreeMap<V, (V, bool)> = BTreeMap::new();
        for k in 0..b.ins.len() {
            if let I::St(m, O::R(s), w @ W::S16) = &mut b.ins[k] {
                if let Some((o, high)) = cv.get(s) {
                    if !m.io {
                        *s = *o;
                        if *high {
                            *w = W::Hi;
                        }
                    }
                }
            }
            for d in b.ins[k].defs() {
                cv.retain(|x, o| *x != d && o.0 != d);
            }
            if let I::Cv(d, s, _) | I::Hi(d, s) = b.ins[k] {
                if cl[d as usize] == Cl::I && matches!(cl[s as usize], Cl::L | Cl::Q) && uses[d as usize] == 1 {
                    cv.insert(d, (s, matches!(b.ins[k], I::Hi(..))));
                }
            }
        }
    }
}
