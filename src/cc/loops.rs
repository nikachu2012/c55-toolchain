//! Loop optimisations for loops that consist of one block: moving pointers instead of indexed
//! accesses, dual-operand instructions and hardware loops.
use super::ast::Op;
use super::intrin;
use super::ir::*;
use super::opt::{def_counts, liveness, ty_of};
use super::parse::eval;
use std::collections::BTreeMap;

/// Pointers a loop may keep in registers for its memory accesses.
const MAX_POINTERS: usize = 5;

pub fn run(f: &mut Func) {
    let mut b = 0;
    while b < f.blocks.len() {
        if matches!(f.blocks[b].term, Term::Br(.., t, e) if (t == b) != (e == b)) {
            steps(f, b);
            let p = preheader(f, b);
            pointers(f, b, p);
            dual(f, b);
            if !f.interrupt {
                hardware(f, b, p);
            }
        }
        b += 1;
    }
}

/// The block that runs just before the loop, and only then.
fn preheader(f: &mut Func, b: usize) -> usize {
    let outer: Vec<usize> = (0..f.blocks.len()).filter(|p| *p != b && f.blocks[*p].term.succ().contains(&b)).collect();
    if let [p] = outer[..] {
        if matches!(f.blocks[p].term, Term::Jmp(_)) {
            return p;
        }
    }
    let n = f.blocks.len();
    f.blocks.push(Block { ins: vec![], term: Term::Jmp(b), depth: f.blocks[b].depth });
    for p in outer {
        f.blocks[p].term.succ_mut(&mut |s| {
            if *s == b {
                *s = n;
            }
        });
    }
    n
}

/// Write `t = i + 1; i = t` as `i = i + 1; t = i`.
fn steps(f: &mut Func, b: usize) {
    let defs = def_counts(f);
    let Block { ins, term, .. } = &mut f.blocks[b];
    for k in 0..ins.len() {
        let I::Mov(i, t) = ins[k] else { continue };
        if defs[t as usize] != 1 || i == t {
            continue;
        }
        let Some(j) = ins[..k].iter().position(|x| x.defs().contains(&t)) else { continue };
        let new = match ins[j] {
            I::Bin(Op::Add, _, O::R(s), O::K(c), u) if s == i => I::Bin(Op::Add, i, O::R(i), O::K(c), u),
            I::PAdd(_, s, O::K(c)) if s == i => I::PAdd(i, i, O::K(c)),
            _ => continue,
        };
        let touches = |v: V| {
            ins[j + 1..k].iter().any(|x| {
                let mut hit = x.defs().contains(&v);
                x.clone().uses(&mut |o| hit |= *o == O::R(v));
                hit
            })
        };
        if !touches(i) {
            ins[j] = new;
            ins[k] = I::Mov(t, i);
        } else if !touches(t) {
            ins[j] = I::Mov(i, i);
            ins[k] = new;
            ins.insert(k + 1, I::Mov(t, i));
        } else {
            continue;
        }
        // later uses read the variable itself, as long as it does not change
        let mut stop = false;
        for x in &mut ins[j + 1..] {
            if stop {
                break;
            }
            if !matches!(x, I::Mov(a, _) if *a == t) {
                x.uses(&mut |o| {
                    if *o == O::R(t) {
                        *o = O::R(i);
                    }
                });
            }
            stop = x.defs().contains(&i) && !matches!(x, I::Bin(_, _, O::R(a), ..) | I::PAdd(_, a, _) if *a == i);
        }
        if !stop {
            term.uses(&mut |o| {
                if *o == O::R(t) {
                    *o = O::R(i);
                }
            });
        }
    }
    super::opt::dce(f);
}

struct Loop {
    /// place of the only definition in the loop; None if there are several
    def: BTreeMap<V, Option<usize>>,
    /// basic induction variables: place of the step, and its size
    iv: BTreeMap<V, (usize, i64)>,
}

fn analyse(f: &Func, b: usize) -> Loop {
    let mut l = Loop { def: BTreeMap::new(), iv: BTreeMap::new() };
    for (k, i) in f.blocks[b].ins.iter().enumerate() {
        for d in i.defs() {
            l.def.entry(d).and_modify(|x| *x = None).or_insert(Some(k));
        }
    }
    for (k, i) in f.blocks[b].ins.iter().enumerate() {
        let (d, c) = match i {
            I::Bin(Op::Add, d, O::R(s), O::K(c), _) if d == s => {
                (*d, ty_of(f.cl[*d as usize], false).wrap(*c))
            }
            I::PAdd(d, s, O::K(c)) if d == s => (*d, *c),
            _ => continue,
        };
        if l.def[&d].is_some() && c != 0 {
            l.iv.insert(d, (k, c));
        }
    }
    l
}

/// Instructions to compute, before the loop, the value an operand has in the first round.
struct Clone_<'a> {
    l: &'a Loop,
    body: &'a [I],
    out: Vec<I>,
    regs: Vec<Cl>,
    base: usize,
}

impl Clone_<'_> {
    fn reg(&mut self, c: Cl) -> V {
        self.regs.push(c);
        (self.base + self.regs.len() - 1) as V
    }
    fn operand(&mut self, o: O, at: usize, cl: &[Cl]) -> Option<(O, i64)> {
        match o {
            O::K(_) => Some((o, 0)),
            O::R(v) => self.value(v, at, cl).map(|(v, s)| (O::R(v), s)),
        }
    }
    /// The register holding the first value of `v` read at place `at`, and the change per round.
    fn value(&mut self, v: V, at: usize, cl: &[Cl]) -> Option<(V, i64)> {
        let c = cl[v as usize];
        let Some(def) = self.l.def.get(&v) else { return Some((v, 0)) };
        if let Some((k, step)) = self.l.iv.get(&v) {
            if at <= *k {
                return Some((v, *step));
            }
            let d = self.reg(c);
            self.out.push(if c == Cl::P { I::PAdd(d, v, O::K(*step)) } else { I::Bin(Op::Add, d, O::R(v), O::K(*step), false) });
            return Some((d, *step));
        }
        let k = (*def)?;
        if k >= at || self.out.len() > 12 {
            return None;
        }
        let d = self.reg(c);
        let (i, s) = match &self.body[k] {
            I::K(_, x) => (I::K(d, *x), 0),
            I::Mov(_, x) => {
                let (x, s) = self.value(*x, k, cl)?;
                (I::Mov(d, x), s)
            }
            I::A(_, m) if m.idx.is_none() && !matches!(m.base, MB::R(_)) => (I::A(d, m.clone()), 0),
            I::PAdd(_, p, x) => {
                let (p, s) = self.value(*p, k, cl)?;
                let (x, t) = self.operand(*x, k, cl)?;
                (I::PAdd(d, p, x), s + t)
            }
            // truncated index
            I::Cv(_, x, sx) if c == Cl::I && cl[*x as usize] == Cl::L => {
                let (x, s) = self.value(*x, k, cl)?;
                (I::Cv(d, x, *sx), s)
            }
            // an address computed as a number: K + i. An object never crosses a 64K page.
            I::Cv(_, x, _) if c == Cl::P && cl[*x as usize] == Cl::L => {
                let (x, s) = self.value(*x, k, cl)?;
                (I::Cv(d, x, false), s)
            }
            I::Cv(_, x, true) if c == Cl::L && cl[*x as usize] == Cl::I => {
                let (x, s) = self.value(*x, k, cl)?;
                (I::Cv(d, x, true), s)
            }
            I::Bin(op, _, x, y, u) => {
                let (x, s) = self.operand(*x, k, cl)?;
                let (y, t) = self.operand(*y, k, cl)?;
                let step = match (op, y) {
                    (Op::Add, _) => s + t,
                    (Op::Sub, _) => s - t,
                    (Op::Shl, O::K(n)) if (0..16).contains(&n) => s << n,
                    (Op::Mul, O::K(n)) => s * n,
                    _ if s == 0 && t == 0 => 0,
                    _ => return None,
                };
                (I::Bin(*op, d, x, y, *u), step)
            }
            _ => return None,
        };
        self.out.push(i);
        Some((d, s))
    }
}

fn width(w: W) -> i64 {
    match w {
        W::S16 | W::U16 | W::Hi => 1,
        W::W32 | W::Ptr => 2,
        W::W40 => 4,
    }
}

/// Give every sequence of accesses its own pointer that moves along.
fn pointers(f: &mut Func, b: usize, pre: usize) {
    let l = analyse(f, b);
    let mut body = std::mem::take(&mut f.blocks[b].ins);
    // accesses with the same base and index in the same state of the variables belong together
    let mut groups: Vec<(String, Vec<usize>, Vec<I>, V, i64, Vec<Cl>)> = vec![];
    let mut base = f.cl.len();
    for k in 0..body.len() {
        let m = match &body[k] {
            I::Ld(_, m, _) | I::St(m, ..) => m.clone(),
            _ => continue,
        };
        let MB::R(p) = m.base else { continue };
        if m.post != 0 || m.io {
            continue;
        }
        let mut c = Clone_ { l: &l, body: &body, out: vec![], regs: vec![], base };
        let Some((p2, s)) = c.value(p, k, &f.cl) else { continue };
        let (q, step) = match m.idx {
            None => (p2, s),
            Some(x) => {
                let Some((x2, t)) = c.value(x, k, &f.cl) else { continue };
                let q = c.reg(Cl::P);
                c.out.push(I::PAdd(q, p2, O::R(x2)));
                (q, s + t)
            }
        };
        if step == 0 || step as i16 as i64 != step {
            continue;
        }
        // the state is the set of variables already stepped
        let state = |v: V| {
            let own = l.iv.get(&v).map(|x| x.0 < k);
            let def = l.def.get(&v).copied().flatten().map(|d| l.iv.values().filter(|x| x.0 < d).count());
            format!("{v} {own:?} {def:?}")
        };
        let key = format!("{} {:?}", state(p), m.idx.map(state));
        if let Some(g) = groups.iter_mut().find(|g| g.0 == key) {
            g.1.push(k);
            continue;
        }
        let (out, regs) = (c.out, c.regs);
        base += regs.len();
        groups.push((key, vec![k], out, q, step, regs));
    }
    // accesses through a plain pointer variable that steps by itself gain nothing unless it is the
    // access size, which allows post-modification
    groups.retain(|g| {
        let idx = g.1.iter().any(|k| matches!(&body[*k], I::Ld(_, m, _) | I::St(m, ..) if m.idx.is_some()));
        let fits = g.1.iter().any(|k| matches!(&body[*k], I::Ld(_, m, w) | I::St(m, _, w) if m.off == 0 && width(*w) == g.4.abs()));
        let number = g.1.iter().any(|k| match &body[*k] {
            I::Ld(_, Mem { base: MB::R(p), .. }, _) | I::St(Mem { base: MB::R(p), .. }, ..) => {
                matches!(l.def.get(p), Some(Some(j)) if matches!(body[*j], I::Cv(..)))
            }
            _ => false,
        });
        idx || fits || number
    });
    let few = groups.len() <= MAX_POINTERS && !body.iter().any(|i| matches!(i, I::Call(..) | I::Asm(_)));
    if !few || groups.is_empty() {
        f.blocks[b].ins = body;
        return;
    }
    // registers were numbered while collecting, including those of dropped groups
    f.cl.resize(base, Cl::I);
    let mut tail = vec![];
    for (_, at, code, q, step, regs) in groups {
        // the numbering of this group starts at its smallest new register
        let own = f.cl.len() as V;
        if let Some(lo) = code.iter().flat_map(|i| i.defs()).min() {
            regs.iter().enumerate().for_each(|(n, c)| f.cl[lo as usize + n] = *c);
        }
        f.cl.push(Cl::P);
        f.blocks[pre].ins.extend(code);
        f.blocks[pre].ins.push(I::PAdd(own, q, O::K(0)));
        let last = *at.last().unwrap();
        for k in at {
            let (m, w) = match &mut body[k] {
                I::Ld(_, m, w) => (m, *w),
                I::St(m, _, w) => (m, *w),
                _ => unreachable!(),
            };
            m.base = MB::R(own);
            m.idx = None;
            if k == last {
                if m.off == 0 && width(w) == step.abs() && w != W::W40 {
                    m.post = step as i32;
                } else {
                    tail.push(I::PAdd(own, own, O::K(step)));
                }
            }
        }
    }
    body.extend(tail);
    f.blocks[b].ins = body;
    drop_variables(f, b);
}

/// Remove variables that only count themselves.
fn drop_variables(f: &mut Func, b: usize) {
    loop {
        super::opt::dce(f);
        let l = analyse(f, b);
        let live = liveness(f);
        let out: Vec<usize> = f.blocks[b].term.succ().into_iter().filter(|s| *s != b).collect();
        let mut uses: BTreeMap<V, u32> = BTreeMap::new();
        let mut count = |o: &mut O| {
            if let O::R(v) = o {
                *uses.entry(*v).or_default() += 1;
            }
        };
        f.blocks[b].ins.iter_mut().for_each(|i| i.uses(&mut count));
        f.blocks[b].term.uses(&mut count);
        let dead = l.iv.iter().find(|(v, _)| {
            uses.get(v) == Some(&1) && out.iter().all(|s| live[*s][**v as usize / 64] >> (**v % 64) & 1 == 0)
        });
        let Some((_, (k, _))) = dead else { return };
        f.blocks[b].ins.remove(*k);
    }
}

/// Memory operands that the dual-operand instructions can use.
fn simple(m: &Mem) -> bool {
    matches!(m.base, MB::R(_)) && m.idx.is_none() && m.off == 0 && !m.io && !m.vol
}

/// Join loads with the multiplication or store that uses them.
fn dual(f: &mut Func, b: usize) {
    let (defs, uses) = (def_counts(f), super::opt::use_counts(f));
    let ins = &mut f.blocks[b].ins;
    let mut k = 0;
    while k < ins.len() {
        // the load of a value used only here, which can move down to place k
        let load = |v: V| -> Option<(usize, Mem)> {
            if defs[v as usize] != 1 || uses[v as usize] != 1 {
                return None;
            }
            let j = ins[..k].iter().rposition(|i| i.defs().contains(&v))?;
            let I::Ld(_, m, W::S16) = &ins[j] else { return None };
            let MB::R(p) = m.base else { return None };
            let free = ins[j + 1..k].iter().all(|i| {
                let mut i = i.clone();
                let mut ok = !i.defs().contains(&p);
                i.uses(&mut |o| ok &= *o != O::R(p));
                ok && !matches!(i, I::St(..) | I::MovM(..) | I::Call(..) | I::Asm(_) | I::Copy(..) | I::Zero(..))
            });
            (simple(m) && free).then(|| (j, m.clone()))
        };
        let other = |a: &Mem, b: &Mem| a.base != b.base;
        let new = match &ins[k] {
            I::Mac(d, a, x, y, sub) => match (load(*x), load(*y)) {
                (Some((i, m)), Some((j, n))) if other(&m, &n) => Some((vec![i, j], I::MacM(*d, *a, m, n, *sub, 0))),
                _ => None,
            },
            I::Intrin(t, Some(d), v) => {
                let kind = match intrin::TABLE[*t].name {
                    "_smac" | "_a_smac" => Some((false, 3)),
                    "_smas" | "_a_smas" => Some((true, 3)),
                    "_smaci" => Some((false, 2)),
                    "_smasi" => Some((true, 2)),
                    _ => None,
                };
                match kind {
                    Some((sub, modes)) => match (load(v[1]), load(v[2])) {
                        (Some((i, m)), Some((j, n))) if other(&m, &n) => Some((vec![i, j], I::MacM(*d, v[0], m, n, sub, modes))),
                        _ => None,
                    },
                    None => None,
                }
            }
            I::St(m, O::R(v), W::S16) if simple(m) => {
                load(*v).filter(|(_, n)| other(m, n)).map(|(j, n)| (vec![j], I::MovM(m.clone(), n)))
            }
            _ => None,
        };
        if let Some((mut gone, i)) = new {
            ins[k] = i;
            gone.sort();
            for j in gone.iter().rev() {
                ins.remove(*j);
            }
            k -= gone.len();
        }
        k += 1;
    }
}

/// Replace the test at the end by a hardware loop if the number of rounds is known beforehand.
fn hardware(f: &mut Func, b: usize, pre: usize) {
    if f.blocks[b].ins.iter().any(|i| match i {
        I::Call(..) | I::Asm(_) => true,
        // may contain repeats of its own and branches
        I::Intrin(k, ..) => intrin::TABLE[*k].text.contains("RPT"),
        _ => false,
    }) {
        return;
    }
    let Some((count, exit)) = rounds(f, b, pre) else { return };
    f.blocks[pre].ins.push(I::Loop(count));
    f.blocks[b].term = Term::Next(b, exit);
    drop_variables(f, b);
}

/// Rounds - 1, computed at the end of the preheader, and the block after the loop.
fn rounds(f: &mut Func, b: usize, pre: usize) -> Option<(O, usize)> {
    let Term::Br(mut op, x, y, uns, c, t, e) = f.blocks[b].term else { return None };
    let exit = if t == b { e } else { t };
    if t != b {
        op = op.not();
    }
    let l = analyse(f, b);
    let end = f.blocks[b].ins.len();
    let cl = f.cl.clone();
    let body = f.blocks[b].ins.clone();
    let mut k = Clone_ { l: &l, body: &body, out: vec![], regs: vec![], base: cl.len() };
    let (x2, s) = k.operand(x, end, &cl)?;
    let (y2, u) = k.operand(y, end, &cl)?;
    // variable on the left
    let (first, lim, step, var) = match (s, u) {
        (s, 0) if s != 0 => (x2, y2, s, x),
        (0, u) if u != 0 => {
            op = op.swap();
            (y2, x2, u, y)
        }
        _ => return None,
    };
    let (code, regs) = (k.out, k.regs);
    let O::R(var) = var else { return None };
    let ty = ty_of(c, uns);
    // start value, if constant
    let konst = |f: &Func, o: O| -> Option<i64> {
        let mut o = o;
        let all: Vec<&I> = f.blocks[pre].ins.iter().chain(&code).collect();
        let mut n = all.len();
        let mut add = 0;
        for _ in 0..8 {
            let v = match o {
                O::K(k) => return Some(ty.wrap(k + add)),
                O::R(v) => v,
            };
            n = all[..n].iter().rposition(|i| i.defs().contains(&v))?;
            match all[n] {
                I::K(_, k) => o = O::K(*k),
                I::Mov(_, s) => o = O::R(*s),
                I::Bin(Op::Add, _, s, O::K(k), _) => {
                    o = *s;
                    add += k;
                }
                _ => return None,
            }
        }
        None
    };
    // the variable may get its value in the block before the preheader
    let before = {
        let p: Vec<usize> = (0..f.blocks.len()).filter(|p| f.blocks[*p].term.succ().contains(&pre)).collect();
        if let [p] = p[..] { Some(p) } else { None }
    };
    let start = konst(f, first).or_else(|| {
        let p = before?;
        if f.blocks[pre].ins.iter().any(|i| i.defs().contains(&var)) {
            return None;
        }
        let O::K(k) = f.blocks[p].ins.iter().rev().find(|i| i.defs().contains(&var)).and_then(|i| match i {
            I::K(_, k) => Some(O::K(*k)),
            _ => None,
        })?
        else {
            return None;
        };
        // `first` is the variable itself, or the variable after one step
        Some(ty.wrap(if first == O::R(var) { k } else if l.iv.contains_key(&var) { k + step } else { return None }))
    });
    if let (Some(mut v), Some(lim)) = (start, konst(f, lim)) {
        let mut n = 0i64;
        while eval(op, v, lim, &ty)? != 0 {
            v = ty.wrap(v + step);
            n += 1;
            if n > 65535 {
                return None;
            }
        }
        return Some((O::K(n), exit));
    }
    if c != Cl::I || step.abs() != 1 {
        return None;
    }
    let (up, extra) = match (op, step) {
        (Op::Ne, 1) | (Op::Lt, 1) => (true, 0),
        (Op::Ne, -1) | (Op::Gt, -1) => (false, 0),
        (Op::Le, 1) => (true, 1),
        (Op::Ge, -1) => (false, 1),
        _ => return None,
    };
    if op != Op::Ne {
        // the test before the loop must have been the same one, otherwise the count can be negative
        let p = before?;
        if !f.blocks[pre].ins.is_empty() && f.blocks[pre].ins.iter().any(|i| i.defs().contains(&var)) {
            return None;
        }
        let Term::Br(mut g, mut a, mut z, gu, gc, gt, _) = f.blocks[p].term else { return None };
        if gt != pre {
            g = g.not();
        }
        if g != op {
            std::mem::swap(&mut a, &mut z);
            g = g.swap();
        }
        let entry = match a {
            O::R(v) => v == var,
            O::K(k) => start.map_or(false, |s| ty.wrap(if first == O::R(var) { s } else { s - step }) == ty.wrap(k)),
        };
        if g != op || gu != uns || gc != c || !entry || z != lim || !l.iv.contains_key(&var) {
            return None;
        }
    }
    // rounds - 1 = |limit - first| (+ 1)
    f.cl.extend(regs);
    f.blocks[pre].ins.extend(code);
    let d = f.cl.len() as V;
    f.cl.extend([Cl::I, Cl::I]);
    let (p, q) = if up { (lim, first) } else { (first, lim) };
    f.blocks[pre].ins.push(I::Bin(Op::Sub, d, p, q, true));
    f.blocks[pre].ins.push(I::Bin(Op::Add, d + 1, O::R(d), O::K(extra), true));
    Some((O::R(d + 1), exit))
}
