//! Inline expansion, decided by code size: a call is replaced by the body of the function if that body,
//! with the constant arguments of this call put in, is no larger than the call. With -O3 it may be larger
//! by a fixed amount, for functions declared `inline` and for static ones called in a loop.
use super::ir::*;
use super::{code, opt};
use std::collections::{BTreeMap, BTreeSet};

/// Bytes a call costs apart from its arguments: CALL, and usually something to save around it.
const CALL: usize = 6;
/// A static function with a single call is always worth expanding, unless it is larger than this.
const ONCE: usize = 400;
/// More for a function declared `inline`: enough for a small accessor (load a long, mask it).
const HINT: usize = 24;
/// The same with -O3, and what a static function called in a loop gets then.
const FAST: usize = 64;
const FAST_LOOP: usize = 32;

pub struct Unit {
    pub f: Func,
    pub is_static: bool,
    /// may be expanded or dropped
    pub plain: bool,
    pub noinline: bool,
    /// declared `inline`
    pub inline: bool,
    /// data or assembly text refers to it
    pub pinned: bool,
}

type Args = Vec<Option<i64>>;

pub fn run(u: &mut [Unit], fast: bool) {
    let names: BTreeMap<String, usize> = u.iter().enumerate().map(|(k, x)| (x.f.name.clone(), k)).collect();
    u.iter_mut().for_each(|x| opt::early(&mut x.f));
    // functions that are called come first
    let (mut order, mut state) = (vec![], vec![0u8; u.len()]);
    for k in 0..u.len() {
        visit(k, u, &names, &mut state, &mut order);
    }
    let mut cache: BTreeMap<(usize, Args), Option<(Func, usize)>> = BTreeMap::new();
    let mut done = BTreeSet::new();
    for k in order {
        // after an expansion more arguments may be constant
        for _ in 0..4 {
            let count = uses(u);
            if !expand(k, u, &names, &done, &count, &mut cache, fast) {
                break;
            }
            opt::early(&mut u[k].f);
        }
        let f = &mut u[k].f;
        f.calls = f.blocks.iter().flat_map(|b| &b.ins).any(|i| matches!(i, I::Call(..) | I::Asm(_)));
        done.insert(k);
    }
}

fn visit(k: usize, u: &[Unit], names: &BTreeMap<String, usize>, state: &mut [u8], order: &mut Vec<usize>) {
    if state[k] != 0 {
        return;
    }
    state[k] = 1;
    for i in u[k].f.blocks.iter().flat_map(|b| &b.ins) {
        if let I::Call(Callee::Sym(s), ..) = i {
            if let Some(c) = names.get(plain(s)) {
                visit(*c, u, names, state, order);
            }
        }
    }
    order.push(k);
}

fn plain(s: &str) -> &str {
    s.strip_prefix('_').unwrap_or(s)
}

/// (calls, other references) of every symbol in the code
fn uses(u: &[Unit]) -> BTreeMap<String, (usize, usize)> {
    let mut n: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for x in u {
        for i in x.f.blocks.iter().flat_map(|b| &b.ins) {
            if let I::Call(Callee::Sym(s), ..) = i {
                n.entry(plain(s).into()).or_default().0 += 1;
            }
            mems(i, &mut |m| {
                if let MB::Sym(s) = &m.base {
                    n.entry(plain(s).into()).or_default().1 += 1;
                }
            });
        }
    }
    n
}

fn mems(i: &I, f: &mut dyn FnMut(&Mem)) {
    match i {
        I::A(_, m) | I::Ld(_, m, _) | I::Zero(m, _) | I::St(m, ..) => f(m),
        I::Copy(a, b, _) | I::MovM(a, b) | I::MacM(_, _, a, b, ..) => {
            f(a);
            f(b);
        }
        _ => {}
    }
}

fn mems_mut(i: &mut I, f: &mut dyn FnMut(&mut Mem)) {
    match i {
        I::A(_, m) | I::Ld(_, m, _) | I::Zero(m, _) | I::St(m, ..) => f(m),
        I::Copy(a, b, _) | I::MovM(a, b) | I::MacM(_, _, a, b, ..) => {
            f(a);
            f(b);
        }
        _ => {}
    }
}

/// Can the body stand in another function?
fn movable(x: &Unit) -> bool {
    let mut ok = x.plain && !x.noinline && !x.f.interrupt && x.f.name != "main" && x.f.blocks.len() < 60;
    for i in x.f.blocks.iter().flat_map(|b| &b.ins) {
        ok &= !matches!(i, I::Asm(_) | I::Loop(_));
        mems(i, &mut |m| ok &= m.base != MB::Arg);
    }
    // an endless loop never returns
    ok && x.f.blocks.iter().any(|b| matches!(b.term, Term::Ret(_)))
}

fn expand(
    k: usize,
    u: &mut [Unit],
    names: &BTreeMap<String, usize>,
    done: &BTreeSet<usize>,
    count: &BTreeMap<String, (usize, usize)>,
    cache: &mut BTreeMap<(usize, Args), Option<(Func, usize)>>,
    fast: bool,
) -> bool {
    let mut any = false;
    let defs = opt::def_counts(&u[k].f);
    let mut konst: BTreeMap<V, i64> = BTreeMap::new();
    for i in u[k].f.blocks.iter().flat_map(|b| &b.ins) {
        if let I::K(d, c) = i {
            if defs[*d as usize] == 1 {
                konst.insert(*d, *c);
            }
        }
    }
    let mut b = 0;
    while b < u[k].f.blocks.len() {
        let mut at = 0;
        while at < u[k].f.blocks[b].ins.len() {
            let I::Call(Callee::Sym(s), args, r) = u[k].f.blocks[b].ins[at].clone() else {
                at += 1;
                continue;
            };
            at += 1;
            let Some(&g) = names.get(plain(&s)) else { continue };
            if g == k || !done.contains(&g) {
                continue;
            }
            // constants: known everywhere, or set just before in this block
            let known: Args = args
                .iter()
                .map(|(v, _)| {
                    konst.get(v).copied().or_else(|| {
                        let i = u[k].f.blocks[b].ins[..at - 1].iter().rev().find(|i| i.defs().contains(v))?;
                        if let I::K(_, c) = i { Some(*c) } else { None }
                    })
                })
                .collect();
            let body = cache.entry((g, known.clone())).or_insert_with(|| special(&u[g], &args, &known));
            let Some((body, size)) = body else { continue };
            let once = u[g].is_static && !u[g].pinned && count.get(plain(&s)) == Some(&(1, 0));
            // what it takes to pass the arguments
            let cost = |(a, c): (&(V, u8), &Option<i64>)| match (u[k].f.cl[a.0 as usize], c) {
                (_, None) => 1,
                // others may call an external function too: it stays anyway, so expand it only if it is tiny
                _ if !u[g].is_static && !u[g].inline => 2,
                (Cl::P, _) => 6,
                (_, Some(c)) if (-15..16).contains(c) => 2,
                (Cl::I, _) => 4,
                (_, Some(c)) if *c as i16 as i64 == *c => 4,
                _ => 8,
            };
            let hint = match (u[g].inline, fast) {
                (true, false) => HINT,
                (true, true) => FAST,
                (_, true) if u[g].is_static && u[k].f.blocks[b].depth > 0 => FAST_LOOP,
                _ => 0,
            };
            let cost = CALL + hint + args.iter().zip(&known).map(cost).sum::<usize>();
            // passing a call on gains nothing
            if body.calls && !u[g].is_static && !u[g].inline {
                continue;
            }
            if *size > if once { ONCE } else { cost } || !fits(body, &args, &r, &u[k].f) {
                continue;
            }
            insert(&mut u[k].f, b, at - 1, body, &args, r);
            any = true;
            // the rest of this block is now in a new block, which the loop will reach
            break;
        }
        b += 1;
    }
    any
}

/// The function with constants for some parameters, and its size.
fn special(x: &Unit, args: &[(V, u8)], known: &Args) -> Option<(Func, usize)> {
    if !movable(x) {
        return None;
    }
    let mut f = x.f.clone();
    let mut set = vec![];
    for i in f.blocks.iter_mut().flat_map(|b| &mut b.ins) {
        if let I::Par(p) = i {
            p.retain(|(v, r)| {
                let c = args.iter().position(|a| a.1 == *r).and_then(|n| known[n]);
                if let Some(c) = c {
                    set.push(I::K(*v, c));
                }
                c.is_none()
            });
        }
    }
    f.blocks[0].ins.splice(1..1, set);
    opt::early(&mut f);
    let size = size(&f)?;
    Some((f, size))
}

fn size(f: &Func) -> Option<usize> {
    let mut f = f.clone();
    opt::run(&mut f, 2);
    let body = code::emit(&f, "L0").ok()?;
    let n = code::measure(&body)?.0;
    Some(n.saturating_sub(2))
}

/// Do the arguments and the result have the classes the function expects?
fn fits(g: &Func, args: &[(V, u8)], r: &Option<(V, u8)>, f: &Func) -> bool {
    let mut ok = f.cl.len() < 6000;
    for i in g.blocks.iter().flat_map(|b| &b.ins) {
        if let I::Par(p) = i {
            for (v, r) in p {
                ok &= args.iter().any(|a| a.1 == *r && f.cl[a.0 as usize] == g.cl[*v as usize]);
            }
        }
    }
    for b in &g.blocks {
        if let (Some((d, p)), Term::Ret(Some((v, q)))) = (r, &b.term) {
            ok &= p == q && f.cl[*d as usize] == g.cl[*v as usize];
        }
    }
    ok
}

/// Replace instruction `at` of block `b` by the body of `g`.
fn insert(f: &mut Func, b: usize, at: usize, g: &Func, args: &[(V, u8)], r: Option<(V, u8)>) {
    let (v0, s0, b0) = (f.cl.len() as V, f.slots.len() as u32, f.blocks.len());
    f.cl.extend(&g.cl);
    f.slots.extend(&g.slots);
    f.out = f.out.max(g.out);
    f.calls |= g.calls;
    let depth = f.blocks[b].depth;
    let next = b0 + g.blocks.len();
    let rest = f.blocks[b].ins.split_off(at + 1);
    f.blocks[b].ins.pop();
    let term = std::mem::replace(&mut f.blocks[b].term, Term::Jmp(b0));
    for x in &g.blocks {
        let mut x = x.clone();
        x.depth += depth;
        let mut ins = Vec::with_capacity(x.ins.len());
        for mut i in x.ins {
            if let I::Par(p) = i {
                for (v, r) in p {
                    let a = args.iter().find(|a| a.1 == r).unwrap().0;
                    ins.push(I::Mov(v + v0, a));
                }
                continue;
            }
            rename(&mut i, v0);
            mems_mut(&mut i, &mut |m| {
                if let MB::Slot(s) = &mut m.base {
                    *s += s0;
                }
            });
            ins.push(i);
        }
        let mut t = x.term;
        t.uses(&mut |o| {
            if let O::R(v) = o {
                *v += v0;
            }
        });
        t.succ_mut(&mut |s| *s += b0);
        if let Term::Ret(v) = &t {
            if let Some((d, _)) = r {
                ins.push(match v {
                    Some((v, _)) => I::Mov(d, *v),
                    None => I::K(d, 0),
                });
            }
            t = Term::Jmp(next);
        }
        f.blocks.push(Block { ins, term: t, depth: x.depth });
    }
    f.blocks.push(Block { ins: rest, term, depth });
}

/// Add `n` to every register number.
fn rename(i: &mut I, n: V) {
    // an accumulator operand of a step (`post`) would be visited twice; there are none this early
    i.uses(&mut |o| {
        if let O::R(v) = o {
            *v += n;
        }
    });
    match i {
        I::K(d, _)
        | I::A(d, _)
        | I::Mov(d, _)
        | I::Bin(_, d, ..)
        | I::Set(_, d, ..)
        | I::Neg(d, _)
        | I::Com(d, _)
        | I::Cv(d, ..)
        | I::Hi(d, _)
        | I::ToHi(d, _)
        | I::PAdd(d, ..)
        | I::MulW(d, ..)
        | I::Mac(d, ..)
        | I::Ld(d, ..)
        | I::MacM(d, ..) => *d += n,
        I::Call(_, _, Some((d, _))) => *d += n,
        I::Intrin(_, Some(d), _) => *d += n,
        _ => {}
    }
}

/// Symbols that the remaining code refers to.
pub fn referenced(f: &Func, out: &mut Vec<String>) {
    for i in f.blocks.iter().flat_map(|b| &b.ins) {
        if let I::Call(Callee::Sym(s), ..) = i {
            out.push(plain(s).into());
        }
        mems(i, &mut |m| {
            if let MB::Sym(s) = &m.base {
                out.push(plain(s).into());
            }
        });
    }
}
