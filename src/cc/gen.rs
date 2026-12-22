//! Lowering of the syntax tree to IR.
use super::ast::*;
use super::intrin;
use super::ir::*;
use super::parse::{eval, fbits};
use super::pp::{Error, Pos};
use super::types::*;
use std::collections::BTreeMap;
use std::rc::Rc;

pub struct Gen {
    f: Func,
    cur: usize,
    loc: Vec<Loc>,
    ltypes: Vec<Type>,
    ret: Type,
    sret: Option<V>,
    brk: Vec<usize>,
    cont: Vec<usize>,
    labels: BTreeMap<String, (usize, Option<Pos>)>,
    switch: Vec<(Vec<(i64, usize)>, Option<usize>)>,
    va: i32,
    depth: u8,
    /// constant data for initialised arrays: (label, words)
    pub consts: Vec<(String, Vec<u16>)>,
}

#[derive(Clone)]
enum Loc {
    Reg(V),
    Slot(u32),
}

enum Lv {
    Reg(V),
    Mem(Mem),
    Bits(Mem, u8, u8),
}

pub fn class(t: &Type) -> Cl {
    match &t.k {
        K::Ptr(p) if p.q & IOPORT != 0 => Cl::I,
        K::Ptr(p) if !p.is_func() => Cl::P,
        K::Ptr(_) | K::Flt(_) => Cl::L,
        K::Int(Rank::Long, _) => Cl::L,
        K::Int(Rank::LLong, _) => Cl::Q,
        _ => Cl::I,
    }
}

fn width(t: &Type) -> W {
    match class(t) {
        Cl::I => W::S16,
        Cl::L => W::W32,
        Cl::Q => W::W40,
        Cl::P => W::Ptr,
    }
}

/// Where each argument goes: a register number or an offset in the stack argument area.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Place {
    Reg(u8),
    Stack(i32),
}

pub struct Alloc {
    t: u8,
    ar: u8,
    ac: u8,
    pub stack: i32,
}

impl Alloc {
    pub fn new() -> Alloc {
        Alloc { t: 0, ar: 0, ac: 0, stack: 0 }
    }
    pub fn place(&mut self, t: &Type, stack: bool) -> Place {
        let big = t.is_struct() && t.size() > 2;
        let c = if big { Cl::P } else if t.is_struct() { Cl::L } else { class(t) };
        if !stack {
            match c {
                Cl::I if self.t < 2 => {
                    self.t += 1;
                    return Place::Reg(3 + self.t);
                }
                Cl::I | Cl::P if self.ar < 5 => {
                    self.ar += 1;
                    return Place::Reg(7 + self.ar);
                }
                Cl::L | Cl::Q if self.ac < 3 => {
                    self.ac += 1;
                    return Place::Reg(self.ac - 1);
                }
                _ => {}
            }
        }
        let n = match c {
            Cl::I => 1,
            Cl::Q => 4,
            _ => 2,
        };
        if n > 1 {
            self.stack = self.stack + 1 & !1;
        }
        self.stack += n;
        Place::Stack(self.stack - n)
    }
}

pub fn lower(f: &Function) -> Result<(Func, Vec<(String, Vec<u16>)>), Error> {
    let ft = f.ty.func().unwrap().clone();
    let mut g = Gen {
        f: Func {
            name: f.name.clone(),
            cl: vec![],
            blocks: vec![],
            slots: vec![],
            out: 0,
            calls: false,
            interrupt: f.attr.interrupt,
        },
        cur: 0,
        loc: vec![],
        ltypes: f.locals.iter().map(|l| l.ty.clone()).collect(),
        ret: ft.ret.clone(),
        sret: None,
        brk: vec![],
        cont: vec![],
        labels: BTreeMap::new(),
        switch: vec![],
        va: 0,
        depth: 0,
        consts: vec![],
    };
    g.block();
    for l in &f.locals {
        let x = if l.mem {
            // a two-word structure parameter is stored with one 32-bit write (below), which needs an even address
            let two = l.ty.is_struct() && l.ty.size() == 2;
            Loc::Slot(g.slot(l.ty.size(), l.ty.align().max(if two { 2 } else { 1 })))
        } else {
            let c = class(&l.ty);
            Loc::Reg(g.v(c))
        };
        g.loc.push(x);
    }
    // parameters
    let mut a = Alloc::new();
    let mut par = vec![];
    if ft.ret.is_struct() {
        let v = g.v(Cl::P);
        a.place(&VOID.ptr(), false);
        par.push((v, 8));
        g.sret = Some(v);
    }
    let mut late = vec![];
    for (k, p) in f.params.iter().enumerate() {
        let t = &f.locals[*p].ty;
        let pl = a.place(t, ft.varargs && k + 1 == f.params.len());
        let c = if t.is_struct() { if t.size() > 2 { Cl::P } else { Cl::L } } else { class(t) };
        let v = match (&g.loc[*p], t.is_struct()) {
            (Loc::Reg(v), false) => *v,
            _ => g.v(c),
        };
        match pl {
            Place::Reg(r) => par.push((v, r)),
            Place::Stack(o) => {
                let m = Mem { off: o, ..Mem::new(MB::Arg) };
                let w = match c {
                    Cl::I => W::S16,
                    Cl::L => W::W32,
                    Cl::Q => W::W40,
                    Cl::P => W::Ptr,
                };
                late.push(I::Ld(v, m, w));
            }
        }
        if let Loc::Slot(s) = g.loc[*p] {
            let m = Mem::new(MB::Slot(s));
            if !t.is_struct() {
                late.push(I::St(m, O::R(v), width(t)));
            } else if t.size() > 2 {
                late.push(I::Copy(m, Mem::new(MB::R(v)), t.size()));
            } else if t.size() == 2 {
                late.push(I::St(m, O::R(v), W::W32));
            } else {
                let x = g.v(Cl::I);
                late.push(I::Cv(x, v, false));
                late.push(I::St(m, O::R(x), W::S16));
            }
        }
    }
    g.va = a.stack;
    g.emit(I::Par(par));
    late.into_iter().for_each(|i| g.emit(i));
    g.stmt(&f.body)?;
    // falling off the end; main returns 0
    let r = if f.name == "main" && ft.ret.is_int() { Some((g.r(O::K(0), Cl::I), 4)) } else { None };
    g.f.blocks[g.cur].term = Term::Ret(r);
    for (n, (_, p)) in &g.labels {
        if let Some(p) = p {
            return Err(Error(*p, format!("label '{n}' is not defined")));
        }
    }
    Ok((g.f, g.consts))
}

impl Gen {
    fn v(&mut self, c: Cl) -> V {
        self.f.cl.push(c);
        self.f.cl.len() as V - 1
    }
    fn slot(&mut self, size: u32, align: u32) -> u32 {
        self.f.slots.push((size, align));
        self.f.slots.len() as u32 - 1
    }
    fn block(&mut self) -> usize {
        self.f.blocks.push(Block { ins: vec![], term: Term::Ret(None), depth: self.depth });
        self.f.blocks.len() - 1
    }
    fn emit(&mut self, i: I) {
        let c = self.cur;
        self.f.blocks[c].ins.push(i);
    }
    /// End the current block and continue in `next`.
    fn end(&mut self, t: Term, next: usize) {
        let c = self.cur;
        self.f.blocks[c].term = t;
        self.cur = next;
        self.f.blocks[next].depth = self.depth;
    }
    fn r(&mut self, o: O, c: Cl) -> V {
        match o {
            O::R(v) => v,
            O::K(k) => {
                let v = self.v(c);
                self.emit(I::K(v, k));
                v
            }
        }
    }

    // ------------------------------------------------------------ statements

    fn label(&mut self, n: &str) -> usize {
        if let Some(l) = self.labels.get(n) {
            return l.0;
        }
        let b = self.block();
        self.labels.insert(n.into(), (b, None));
        b
    }

    fn stmt(&mut self, s: &S) -> Result<(), Error> {
        match s {
            S::Nop => {}
            S::Expr(e) => self.eff(e),
            S::Init(id, agg, v) => self.init(*id, *agg, v),
            S::Block(v) => {
                for s in v {
                    self.stmt(s)?;
                }
            }
            S::If(c, a, b) => {
                let (t, j) = (self.block(), self.block());
                let f = if b.is_some() { self.block() } else { j };
                self.cond(c, t, f);
                self.cur = t;
                self.stmt(a)?;
                if let Some(b) = b {
                    self.end(Term::Jmp(j), f);
                    self.stmt(b)?;
                }
                self.end(Term::Jmp(j), j);
            }
            S::Loop(c, step, body) => {
                // the test is copied to the end: one branch per turn
                let out = self.block();
                self.depth += 1;
                let (b, k) = (self.block(), self.block());
                match c {
                    Some(c) => {
                        self.depth -= 1;
                        self.cond(c, b, out);
                        self.depth += 1;
                        self.cur = b;
                        self.f.blocks[b].depth = self.depth;
                    }
                    None => self.end(Term::Jmp(b), b),
                }
                self.brk.push(out);
                self.cont.push(k);
                self.stmt(body)?;
                self.brk.pop();
                self.cont.pop();
                self.end(Term::Jmp(k), k);
                if let Some(s) = step {
                    self.eff(s);
                }
                match c {
                    Some(c) => {
                        self.cond(c, b, out);
                        self.depth -= 1;
                        self.cur = out;
                    }
                    None => {
                        self.depth -= 1;
                        self.end(Term::Jmp(b), out);
                    }
                }
                self.f.blocks[out].depth = self.depth;
            }
            S::Do(body, c) => {
                let out = self.block();
                self.depth += 1;
                let (b, k) = (self.block(), self.block());
                self.end(Term::Jmp(b), b);
                self.brk.push(out);
                self.cont.push(k);
                self.stmt(body)?;
                self.brk.pop();
                self.cont.pop();
                self.end(Term::Jmp(k), k);
                self.cond(c, b, out);
                self.depth -= 1;
                self.cur = out;
            }
            S::Switch(e, body) => {
                let c = class(&e.ty);
                let v = self.rv(e);
                let v = self.r(v, c);
                // the value must survive assignments in the body
                let head = self.cur;
                let (first, out) = (self.block(), self.block());
                self.cur = first;
                self.switch.push((vec![], None));
                self.brk.push(out);
                self.stmt(body)?;
                self.brk.pop();
                self.end(Term::Jmp(out), head);
                let (mut cs, def) = self.switch.pop().unwrap();
                let uns = e.ty.is_uns();
                cs.sort_by(|a, b| if uns { (a.0 as u64).cmp(&(b.0 as u64)) } else { a.0.cmp(&b.0) });
                self.cur = head;
                self.dispatch(v, c, uns, &cs, def.unwrap_or(out));
                self.cur = out;
            }
            S::Case(v, b) => {
                let n = self.block();
                let Some(s) = self.switch.last_mut() else { return Ok(()) };
                s.0.push((*v, n));
                self.end(Term::Jmp(n), n);
                self.stmt(b)?;
            }
            S::Default(b) => {
                let n = self.block();
                if let Some(s) = self.switch.last_mut() {
                    s.1 = Some(n);
                }
                self.end(Term::Jmp(n), n);
                self.stmt(b)?;
            }
            S::Break | S::Continue => {
                let l = if matches!(s, S::Break) { &self.brk } else { &self.cont };
                let Some(b) = l.last().copied() else {
                    return Err(Error(Pos::default(), format!("break or continue outside of a loop in '{}'", self.f.name)));
                };
                let n = self.block();
                self.end(Term::Jmp(b), n);
            }
            S::Goto(n, p) => {
                let known = self.labels.contains_key(n);
                let b = self.label(n);
                if !known {
                    self.labels.get_mut(n).unwrap().1 = Some(*p);
                }
                let x = self.block();
                self.end(Term::Jmp(b), x);
            }
            S::Label(n, b) => {
                let l = self.label(n);
                self.labels.get_mut(n).unwrap().1 = None;
                self.end(Term::Jmp(l), l);
                self.stmt(b)?;
            }
            S::Return(e) => {
                let mut r = None;
                if let Some(e) = e {
                    let t = self.ret.clone();
                    if t.is_struct() {
                        let m = self.agg(e);
                        if let Some(p) = self.sret {
                            // a null address means that the caller does not want the value
                            let (c, j) = (self.block(), self.block());
                            self.end(Term::Br(Op::Eq, O::R(p), O::K(0), true, Cl::P, j, c), c);
                            self.copy(Mem::new(MB::R(p)), m, &t);
                            self.end(Term::Jmp(j), j);
                        }
                    } else {
                        let c = class(&t);
                        let v = self.rv(e);
                        r = Some((self.r(v, c), ret_reg(c)));
                    }
                }
                let n = self.block();
                self.end(Term::Ret(r), n);
            }
            S::Asm(s) => self.emit(I::Asm(s.as_str().into())),
        }
        Ok(())
    }

    fn dispatch(&mut self, v: V, c: Cl, uns: bool, cs: &[(i64, usize)], def: usize) {
        if cs.len() > 6 {
            let m = cs.len() / 2;
            let (a, b) = (self.block(), self.block());
            self.end(Term::Br(Op::Lt, O::R(v), O::K(cs[m].0), uns, c, a, b), a);
            self.dispatch(v, c, uns, &cs[..m], def);
            self.cur = b;
            self.dispatch(v, c, uns, &cs[m..], def);
            return;
        }
        for (k, b) in cs {
            let n = self.block();
            self.end(Term::Br(Op::Eq, O::R(v), O::K(*k), uns, c, *b, n), n);
        }
        let c = self.cur;
        self.f.blocks[c].term = Term::Jmp(def);
    }

    fn init(&mut self, id: usize, agg: bool, v: &[Node]) {
        if !agg {
            v.iter().for_each(|e| self.eff(e));
            return;
        }
        let t = self.ltypes[id].clone();
        let Loc::Slot(s) = self.loc[id] else { return };
        let n = t.size();
        let place = |e: &Node| match &e.k {
            N::Assign(l, r) => match &l.k {
                N::Member(_, o, b) => (*o, l.ty.size(), b.is_some(), (**r).clone(), l.ty.clone()),
                _ => unreachable!(),
            },
            _ => unreachable!(),
        };
        let p: Vec<_> = v.iter().map(place).collect();
        if n > 6 && p.iter().all(|x| !x.2 && x.1 <= 2 && matches!(x.3.k, N::Int(_) | N::Flt(_))) && p.len() > 4 {
            let mut w = vec![0u16; n as usize];
            for (o, sz, _, e, _) in &p {
                let b = match e.k {
                    N::Int(i) => i as u32,
                    N::Flt(f) => fbits(f),
                    _ => 0,
                };
                if *sz == 2 {
                    w[*o as usize] = (b >> 16) as u16;
                    w[*o as usize + 1] = b as u16;
                } else {
                    w[*o as usize] = b as u16;
                }
            }
            let l = format!("{}$init${}", self.f.name, self.consts.len());
            self.emit(I::Copy(Mem::new(MB::Slot(s)), Mem::new(MB::Sym(sym(&l))), n));
            self.consts.push((l, w));
            return;
        }
        if p.iter().any(|x| x.2) || p.iter().map(|x| x.1).sum::<u32>() < n {
            self.zero(Mem::new(MB::Slot(s)), n);
        }
        v.iter().for_each(|e| self.eff(e));
    }

    fn zero(&mut self, m: Mem, n: u32) {
        if n > 4 {
            self.emit(I::Zero(m, n));
        } else {
            for i in 0..n {
                self.emit(I::St(m.at(i as i32), O::K(0), W::S16));
            }
        }
    }

    fn copy(&mut self, d: Mem, s: Mem, t: &Type) {
        let n = t.size();
        if n > 4 {
            self.emit(I::Copy(d, s, n));
        } else if t.align() == 2 {
            for i in (0..n as i32).step_by(2) {
                let v = self.v(Cl::L);
                self.emit(I::Ld(v, s.at(i), W::W32));
                self.emit(I::St(d.at(i), O::R(v), W::W32));
            }
        } else {
            for i in 0..n as i32 {
                let v = self.v(Cl::I);
                self.emit(I::Ld(v, s.at(i), W::S16));
                self.emit(I::St(d.at(i), O::R(v), W::S16));
            }
        }
    }

    /// Value of a structure of at most two words as 32-bit data.
    fn small(&mut self, m: Mem, t: &Type) -> V {
        let v = self.v(Cl::L);
        if t.size() == 2 && t.align() == 2 {
            self.emit(I::Ld(v, m, W::W32));
        } else if t.size() == 2 {
            // may lie at an odd address
            let h = self.v(Cl::L);
            self.emit(I::Ld(h, m.clone(), W::U16));
            let hs = self.v(Cl::L);
            self.emit(I::Bin(Op::Shl, hs, O::R(h), O::K(16), true));
            let l = self.v(Cl::L);
            self.emit(I::Ld(l, m.at(1), W::U16));
            self.emit(I::Bin(Op::Or, v, O::R(hs), O::R(l), true));
        } else {
            self.emit(I::Ld(v, m, W::U16));
        }
        v
    }

    fn store_small(&mut self, m: Mem, v: V, t: &Type) {
        if t.size() == 2 && t.align() == 2 {
            return self.emit(I::St(m, O::R(v), W::W32));
        }
        let mut v = v;
        for i in (0..t.size() as i32).rev() {
            let x = self.v(Cl::I);
            self.emit(I::Cv(x, v, false));
            self.emit(I::St(m.at(i), O::R(x), W::S16));
            if i > 0 {
                let s = self.v(Cl::L);
                self.emit(I::Bin(Op::Shr, s, O::R(v), O::K(16), true));
                v = s;
            }
        }
    }

    // ------------------------------------------------------------ places

    fn mem(&mut self, p: O, t: &Type) -> Mem {
        let mut m = match p {
            O::R(v) => Mem::new(MB::R(v)),
            O::K(k) => Mem { off: k as i32, ..Mem::new(MB::Abs) },
        };
        m.vol = t.q & VOLATILE != 0;
        m.io = t.q & IOPORT != 0;
        m
    }

    fn lv(&mut self, e: &Node) -> Lv {
        let m = match &e.k {
            N::Var(id) => match self.loc[*id] {
                Loc::Reg(v) => return Lv::Reg(v),
                Loc::Slot(s) => Mem::new(MB::Slot(s)),
            },
            N::Lit(id, v) => {
                self.init(*id, true, v);
                match self.loc[*id] {
                    Loc::Slot(s) => Mem::new(MB::Slot(s)),
                    Loc::Reg(v) => return Lv::Reg(v),
                }
            }
            N::Sym(s) => Mem::new(MB::Sym(sym(s))),
            N::Deref(p) => {
                // base[index]
                if let N::PtrAdd(b, i) = &p.k {
                    // the step comes from the pointer: a[i][0] adds rows but reads an element
                    let sz = b.ty.pointee().map_or(0, |t| t.size());
                    if !matches!(i.k, N::Int(_)) && sz <= 2 && !e.ty.is_struct() && class(&b.ty) == Cl::P {
                        let b = self.rv(b);
                        let i = self.scaled(i, sz);
                        if let (O::R(b), O::R(i)) = (b, i) {
                            let mut m = self.mem(O::R(b), &e.ty);
                            m.idx = Some(i);
                            return Lv::Mem(m);
                        }
                        let b = self.r(b, Cl::P);
                        let d = self.v(Cl::P);
                        self.emit(I::PAdd(d, b, i));
                        return Lv::Mem(self.mem(O::R(d), &e.ty));
                    }
                }
                let p = self.rv(p);
                self.mem(p, &e.ty)
            }
            N::Member(s, o, bits) => {
                let m = if s.ty.is_struct() && !matches!(s.k, N::Var(_) | N::Sym(_) | N::Deref(_) | N::Member(..) | N::Lit(..)) {
                    self.agg(s)
                } else {
                    match self.lv(s) {
                        Lv::Mem(m) => m,
                        _ => unreachable!(),
                    }
                };
                let mut m = m.at(*o as i32);
                m.vol |= e.ty.q & VOLATILE != 0;
                if let Some((sh, w)) = bits {
                    return Lv::Bits(m, *sh, *w);
                }
                m
            }
            N::Comma(a, b) => {
                self.eff(a);
                return self.lv(b);
            }
            _ => self.agg(e),
        };
        let mut m = m;
        m.vol |= e.ty.q & VOLATILE != 0;
        m.io |= e.ty.q & IOPORT != 0;
        Lv::Mem(m)
    }

    /// Address of a structure value.
    fn agg(&mut self, e: &Node) -> Mem {
        match &e.k {
            N::Call(..) => {
                let s = self.slot(e.ty.size(), e.ty.align().max(1));
                let m = Mem::new(MB::Slot(s));
                self.call(e, Some(m.clone()));
                m
            }
            N::Assign(l, r) => {
                let m = self.agg(r);
                let Lv::Mem(d) = self.lv(l) else { unreachable!() };
                self.copy(d.clone(), m, &e.ty);
                d
            }
            N::Cond(c, a, b) => {
                let (t, f, j) = (self.block(), self.block(), self.block());
                let p = self.v(Cl::P);
                self.cond(c, t, f);
                self.cur = t;
                let m = self.agg(a);
                self.emit(I::A(p, m));
                self.end(Term::Jmp(j), f);
                let m = self.agg(b);
                self.emit(I::A(p, m));
                self.end(Term::Jmp(j), j);
                Mem::new(MB::R(p))
            }
            N::Comma(a, b) => {
                self.eff(a);
                self.agg(b)
            }
            N::VaArg(ap) => {
                if e.ty.size() > 2 {
                    let p = self.va_arg(ap, &VOID.ptr());
                    Mem::new(MB::R(self_r(self, p, Cl::P)))
                } else {
                    let v = self.va_arg(ap, &LONG);
                    let v = self.r(v, Cl::L);
                    let s = self.slot(2, 2);
                    let m = Mem::new(MB::Slot(s));
                    self.store_small(m.clone(), v, &e.ty);
                    m
                }
            }
            _ => match self.lv(e) {
                Lv::Mem(m) => m,
                _ => unreachable!(),
            },
        }
    }

    fn load(&mut self, l: &Lv, t: &Type) -> O {
        match l {
            Lv::Reg(v) => O::R(*v),
            Lv::Mem(m) => {
                let v = self.v(class(t));
                self.emit(I::Ld(v, m.clone(), width(t)));
                O::R(v)
            }
            Lv::Bits(m, sh, w) => {
                let t = &if matches!(t.k, K::Int(Rank::Bool, _)) { UINT } else { t.clone() };
                let c = class(t);
                let bits = t.bits() as u8;
                let v = self.v(c);
                self.emit(I::Ld(v, m.clone(), width(t)));
                let mut x = O::R(v);
                if t.is_uns() {
                    x = self.bin(Op::Shr, t, x, O::K(*sh as i64));
                    if sh + w < bits {
                        x = self.bin(Op::And, t, x, O::K((1i64 << w) - 1));
                    }
                } else {
                    x = self.bin(Op::Shl, t, x, O::K((bits - sh - w) as i64));
                    x = self.bin(Op::Shr, t, x, O::K((bits - w) as i64));
                }
                x
            }
        }
    }

    fn store(&mut self, l: &Lv, t: &Type, v: O) {
        match l {
            Lv::Reg(d) => match v {
                O::R(s) => self.emit(I::Mov(*d, s)),
                O::K(k) => self.emit(I::K(*d, k)),
            },
            Lv::Mem(m) => self.emit(I::St(m.clone(), v, width(t))),
            Lv::Bits(m, sh, w) => {
                let u = Type { k: if let K::Int(r @ (Rank::Long | Rank::LLong), _) = t.k { K::Int(r, true) } else { K::Int(Rank::Int, true) }, q: 0 };
                let mask = (1i64 << w) - 1;
                let old = self.v(class(t));
                self.emit(I::Ld(old, m.clone(), width(t)));
                let x = self.bin(Op::And, &u, v, O::K(mask));
                let x = self.bin(Op::Shl, &u, x, O::K(*sh as i64));
                let o = self.bin(Op::And, &u, O::R(old), O::K(u.wrap(!(mask << sh))));
                let x = self.bin(Op::Or, &u, o, x);
                self.emit(I::St(m.clone(), x, width(t)));
            }
        }
    }

    // ------------------------------------------------------------ values

    fn eff(&mut self, e: &Node) {
        match &e.k {
            N::IncDec(a, d, true) => {
                self.rv(&Node { k: N::IncDec(a.clone(), *d, false), ..e.clone() });
            }
            N::Cast(a) if e.ty.is_void() => self.eff(a),
            N::Comma(a, b) => {
                self.eff(a);
                self.eff(b);
            }
            N::Cond(c, a, b) => {
                let (t, f, j) = (self.block(), self.block(), self.block());
                self.cond(c, t, f);
                self.cur = t;
                self.eff(a);
                self.end(Term::Jmp(j), f);
                self.eff(b);
                self.end(Term::Jmp(j), j);
            }
            N::Call(..) if e.ty.is_void() => {
                self.call(e, None);
            }
            _ if e.ty.is_struct() => {
                self.agg(e);
            }
            _ => {
                self.rv(e);
            }
        }
    }

    /// Integer times element size.
    fn scaled(&mut self, i: &Node, size: u32) -> O {
        // (x + k) * size keeps the constant visible
        let v = self.rv(i);
        match (v, size) {
            (O::K(k), _) => O::K((k * size as i64) as i16 as i64),
            (v, 1) => v,
            (v, n) => self.bin(Op::Mul, &INT, v, O::K(n as i64)),
        }
    }

    fn rv(&mut self, e: &Node) -> O {
        match &e.k {
            N::Int(v) => O::K(*v),
            N::Flt(f) => O::K(fbits(*f) as i32 as i64),
            N::Var(_) | N::Deref(_) | N::Member(..) | N::Lit(..) | N::Sym(_) => {
                let l = self.lv(e);
                self.load(&l, &e.ty)
            }
            N::Addr(x) => {
                if x.ty.is_func() {
                    if let N::Sym(s) = &x.k {
                        let d = self.v(Cl::L);
                        self.emit(I::A(d, Mem::new(MB::Sym(sym(s)))));
                        return O::R(d);
                    }
                }
                let Lv::Mem(m) = self.lv(x) else { unreachable!() };
                if class(&e.ty) == Cl::I {
                    // address of an I/O port object
                    let p = self.v(Cl::P);
                    self.emit(I::A(p, m));
                    let d = self.v(Cl::I);
                    self.emit(I::Cv(d, p, false));
                    return O::R(d);
                }
                let d = self.v(Cl::P);
                self.emit(I::A(d, m));
                O::R(d)
            }
            N::PtrAdd(p, i) => {
                let c = class(&p.ty);
                let sz = p.ty.pointee().unwrap().size();
                let b = self.rv(p);
                let i = self.scaled(i, sz);
                if c == Cl::I {
                    return self.bin(Op::Add, &UINT, b, i);
                }
                match (b, i) {
                    (O::K(b), O::K(i)) => O::K(b + i),
                    (b, i) => {
                        let b = self.r(b, Cl::P);
                        let d = self.v(Cl::P);
                        self.emit(I::PAdd(d, b, i));
                        O::R(d)
                    }
                }
            }
            N::PtrSub(a, b) => {
                let sz = a.ty.pointee().unwrap().size().max(1);
                let (t, n) = (a.ty.clone(), b.ty.clone());
                let (a, b) = (self.rv(a), self.rv(b));
                let (a, b) = (self.conv(a, &t, &INT), self.conv(b, &n, &INT));
                let d = self.bin(Op::Sub, &INT, a, b);
                if sz == 1 { d } else { self.bin(Op::Div, &INT, d, O::K(sz as i64)) }
            }
            N::Neg(a) => {
                let v = self.rv(a);
                if e.ty.is_flt() {
                    return self.bin(Op::Xor, &ULONG, v, O::K(0x8000_0000));
                }
                let c = class(&e.ty);
                let v = self.r(v, c);
                let d = self.v(c);
                self.emit(I::Neg(d, v));
                O::R(d)
            }
            N::Com(a) => {
                let c = class(&e.ty);
                let v = self.rv(a);
                let v = self.r(v, c);
                let d = self.v(c);
                self.emit(I::Com(d, v));
                O::R(d)
            }
            // the product of two 16-bit values as a 40-bit one, as signal processing code writes it
            N::Bin(Op::Mul, a, b) if e.ty.is_int() && e.ty.bits() == 40 && small(a).is_some() && small(b).is_some() => {
                let a = self.rv(small(a).unwrap());
                let a = self.r(a, Cl::I);
                let b = self.rv(small(b).unwrap());
                let b = self.r(b, Cl::I);
                let l = self.v(Cl::L);
                self.emit(I::MulW(l, a, b));
                let d = self.v(Cl::Q);
                self.emit(I::Cv(d, l, true));
                O::R(d)
            }
            N::Bin(op, a, b) if !op.is_cmp() => {
                let (x, y) = (self.rv(a), self.rv(b));
                self.bin(*op, &e.ty, x, y)
            }
            N::Bin(op, a, b) => {
                let (x, y) = (self.rv(a), self.rv(b));
                let d = self.v(Cl::I);
                if a.ty.is_flt() {
                    let v = self.fcmp(*op, x, y);
                    return O::R(v);
                }
                self.emit(I::Set(*op, d, x, y, a.ty.is_uns(), class(&a.ty)));
                O::R(d)
            }
            N::Not(a) if !a.ty.is_flt() => {
                let x = self.rv(a);
                let d = self.v(Cl::I);
                self.emit(I::Set(Op::Eq, d, x, O::K(0), true, class(&a.ty)));
                O::R(d)
            }
            N::Not(_) | N::AndAnd(..) | N::OrOr(..) => {
                let d = self.v(Cl::I);
                let (t, f, j) = (self.block(), self.block(), self.block());
                self.cond(e, t, f);
                self.cur = t;
                self.emit(I::K(d, 1));
                self.end(Term::Jmp(j), f);
                self.emit(I::K(d, 0));
                self.end(Term::Jmp(j), j);
                O::R(d)
            }
            N::Cond(c, a, b) => {
                let d = self.v(class(&e.ty));
                let (t, f, j) = (self.block(), self.block(), self.block());
                self.cond(c, t, f);
                self.cur = t;
                let v = self.rv(a);
                self.store(&Lv::Reg(d), &e.ty, v);
                self.end(Term::Jmp(j), f);
                let v = self.rv(b);
                self.store(&Lv::Reg(d), &e.ty, v);
                self.end(Term::Jmp(j), j);
                O::R(d)
            }
            N::Comma(a, b) => {
                self.eff(a);
                self.rv(b)
            }
            N::Assign(l, r) => {
                let v = self.rv(r);
                let p = self.lv(l);
                let bits = matches!(p, Lv::Bits(..));
                self.store(&p, &l.ty, v);
                match (&p, v) {
                    _ if bits => self.load(&p, &l.ty),
                    (Lv::Reg(d), O::R(_)) => O::R(*d),
                    _ => v,
                }
            }
            N::AssignOp(op, l, r, ct) => {
                let v = self.rv(r);
                let p = self.lv(l);
                let old = self.load(&p, &l.ty);
                let x = if ct.is_ptr() {
                    let sz = l.ty.pointee().unwrap().size() as i64;
                    let i = if sz == 1 { v } else { self.bin(Op::Mul, &INT, v, O::K(sz)) };
                    self.padd(old, i, &l.ty)
                } else {
                    let a = self.conv(old, &l.ty, ct);
                    let x = self.bin(*op, ct, a, v);
                    self.conv(x, ct, &l.ty)
                };
                self.store(&p, &l.ty, x);
                match p {
                    Lv::Reg(d) => O::R(d),
                    Lv::Bits(..) => self.load(&p, &l.ty),
                    _ => x,
                }
            }
            N::IncDec(l, d, post) => {
                let p = self.lv(l);
                let mut old = self.load(&p, &l.ty);
                if let (Lv::Reg(v), true) = (&p, *post) {
                    let c = self.v(class(&l.ty));
                    self.emit(I::Mov(c, *v));
                    old = O::R(c);
                }
                let new = if l.ty.is_ptr() {
                    self.padd(old, O::K(*d), &l.ty)
                } else {
                    let ct = l.ty.promote();
                    let one = if ct.is_flt() { O::K(fbits(*d as f64) as i32 as i64) } else { O::K(*d) };
                    let a = self.conv(old, &l.ty, &ct);
                    let x = self.bin(Op::Add, &ct, a, one);
                    self.conv(x, &ct, &l.ty)
                };
                self.store(&p, &l.ty, new);
                match p {
                    _ if *post => old,
                    Lv::Reg(d) => O::R(d),
                    Lv::Bits(..) => self.load(&p, &l.ty),
                    _ => new,
                }
            }
            N::Cast(a) if e.ty.is_void() => {
                self.eff(a);
                O::K(0)
            }
            N::Cast(a) => {
                let v = self.rv(a);
                self.conv(v, &a.ty, &e.ty)
            }
            N::Call(..) => self.call(e, None).unwrap_or(O::K(0)),
            N::Intrin(k, args) => {
                let sig = intrin::TABLE[*k].sig.as_bytes();
                let cl = |c: u8| match c {
                    b'i' => Cl::I,
                    b'l' => Cl::L,
                    _ => Cl::Q,
                };
                let mut v = vec![];
                for (a, c) in args.iter().zip(&sig[1..]) {
                    let x = self.rv(a);
                    v.push(self.r(x, cl(*c)));
                }
                if sig[0] == b'v' {
                    self.emit(I::Intrin(*k, None, v));
                    return O::K(0);
                }
                let d = self.v(cl(sig[0]));
                self.emit(I::Intrin(*k, Some(d), v));
                O::R(d)
            }
            N::VaStart(ap) => {
                let p = self.lv(ap);
                let d = self.v(Cl::P);
                self.emit(I::A(d, Mem { off: self.va, ..Mem::new(MB::Arg) }));
                self.store(&p, &ap.ty, O::R(d));
                O::K(0)
            }
            N::VaArg(ap) => {
                let t = e.ty.promote();
                let v = self.va_arg(ap, &t);
                self.conv(v, &t, &e.ty)
            }
        }
    }

    fn va_arg(&mut self, ap: &Node, t: &Type) -> O {
        let p = self.lv(ap);
        let mut a = self.load(&p, &ap.ty);
        let n = t.size() as i64;
        if n > 1 {
            // round up to an even address
            let x = self.padd(a, O::K(1), &ap.ty);
            let l = self.conv(x, &ap.ty, &ULONG);
            let l = self.bin(Op::And, &ULONG, l, O::K(0xffff_fffe));
            a = self.conv(l, &ULONG, &ap.ty);
        }
        let v = self.v(class(t));
        let m = self.mem(a, t);
        self.emit(I::Ld(v, m, width(t)));
        let x = self.padd(a, O::K(n), &ap.ty);
        self.store(&p, &ap.ty, x);
        O::R(v)
    }

    fn padd(&mut self, p: O, i: O, t: &Type) -> O {
        if class(t) == Cl::I {
            return self.bin(Op::Add, &UINT, p, i);
        }
        if let (O::K(a), O::K(b)) = (p, i) {
            return O::K(a + b);
        }
        let p = self.r(p, Cl::P);
        let d = self.v(Cl::P);
        self.emit(I::PAdd(d, p, i));
        O::R(d)
    }

    fn helper(&mut self, name: &str, args: &[(O, Cl)], ret: Cl) -> V {
        let (mut t, mut ac) = (4, 0);
        let mut v = vec![];
        for (a, c) in args {
            let r = self.r(*a, *c);
            let n = if *c == Cl::I { &mut t } else { &mut ac };
            v.push((r, *n));
            *n += 1;
        }
        let d = self.v(ret);
        self.f.calls = true;
        self.emit(I::Call(Callee::Sym(name.into()), v, Some((d, ret_reg(ret)))));
        d
    }

    fn fcmp(&mut self, op: Op, a: O, b: O) -> V {
        let n = match op {
            Op::Eq => "__eqld",
            Op::Ne => "__neqd",
            Op::Lt => "__lssd",
            Op::Le => "__leqd",
            Op::Gt => "__gtrd",
            _ => "__geqd",
        };
        self.helper(n, &[(a, Cl::L), (b, Cl::L)], Cl::I)
    }

    fn conv(&mut self, v: O, from: &Type, to: &Type) -> O {
        let (a, b) = (class(from), class(to));
        if let K::Int(Rank::Bool, _) = to.k {
            if let K::Int(Rank::Bool, _) = from.k {
                return v;
            }
            if from.is_flt() {
                return O::R(self.fcmp(Op::Ne, v, O::K(0)));
            }
            if let O::K(k) = v {
                return O::K((k != 0) as i64);
            }
            let d = self.v(Cl::I);
            self.emit(I::Set(Op::Ne, d, v, O::K(0), true, a));
            return O::R(d);
        }
        if from.is_flt() && to.is_flt() {
            return v;
        }
        if from.is_flt() {
            let n = match (b, to.is_uns()) {
                (Cl::I, false) => "__fixdi",
                (Cl::I, true) => "__fixdu",
                (Cl::Q, false) => "__fixdlli",
                (Cl::Q, true) => "__fixdull",
                (_, false) => "__fixdli",
                _ => "__fixdul",
            };
            return O::R(self.helper(n, &[(v, Cl::L)], b));
        }
        if to.is_flt() {
            let n = match (a, from.is_uns()) {
                (Cl::I, false) => "__fltid",
                (Cl::I, true) => "__fltud",
                (Cl::Q, false) => "__fltllid",
                (Cl::Q, true) => "__fltulld",
                (_, false) => "__fltlid",
                _ => "__fltuld",
            };
            return O::R(self.helper(n, &[(v, a)], Cl::L));
        }
        if let O::K(k) = v {
            let k = if a == Cl::I && b == Cl::P { k & 0xffff } else { k };
            return O::K(if to.is_int() { to.wrap(k) } else { k });
        }
        if a == b {
            return v;
        }
        let O::R(s) = v else { unreachable!() };
        let d = self.v(b);
        self.emit(I::Cv(d, s, !from.is_uns() && b != Cl::P));
        O::R(d)
    }

    fn bin(&mut self, op: Op, t: &Type, a: O, b: O) -> O {
        let c = class(t);
        if t.is_flt() {
            let n = match op {
                Op::Add => "__addd",
                Op::Sub => "__subd",
                Op::Mul => "__mpyd",
                _ => "__divd",
            };
            return O::R(self.helper(n, &[(a, c), (b, c)], c));
        }
        let uns = t.is_uns();
        let (mut op, mut a, mut b) = (op, a, b);
        if let (O::K(x), O::K(y)) = (a, b) {
            if let Some(v) = eval(op, x, y, t) {
                return O::K(t.wrap(v));
            }
        }
        if matches!(op, Op::Add | Op::Mul | Op::And | Op::Or | Op::Xor) {
            if let O::K(_) = a {
                std::mem::swap(&mut a, &mut b);
            }
        }
        let ones = t.wrap(-1);
        if let O::K(k) = b {
            let k = t.wrap(k);
            let pow = if k > 0 && k & (k - 1) == 0 { Some(k.trailing_zeros() as i64) } else { None };
            match op {
                Op::Add | Op::Sub | Op::Or | Op::Xor | Op::Shl | Op::Shr if k == 0 => return a,
                Op::Mul | Op::Div if k == 1 => return a,
                Op::Mul | Op::And if k == 0 => return O::K(0),
                Op::And if k == ones => return a,
                Op::Rem if k == 1 => return O::K(0),
                Op::Sub => {
                    op = Op::Add;
                    b = O::K(t.wrap(-k));
                }
                Op::Mul if pow.is_some() => {
                    op = Op::Shl;
                    b = O::K(pow.unwrap());
                }
                Op::Div if uns && pow.is_some() => {
                    op = Op::Shr;
                    b = O::K(pow.unwrap());
                }
                Op::Rem if uns && pow.is_some() => {
                    op = Op::And;
                    b = O::K(k - 1);
                }
                Op::Div | Op::Rem if pow.is_some() && c != Cl::Q => {
                    // round towards zero: add 2^n - 1 to negative values first
                    let n = pow.unwrap();
                    let ut = if c == Cl::I { UINT } else { ULONG };
                    let w = t.bits() as i64;
                    let s = self.bin(Op::Shr, t, a, O::K(w - 1));
                    let s = self.bin(Op::Shr, &ut, s, O::K(w - n));
                    let x = self.bin(Op::Add, t, a, s);
                    if op == Op::Div {
                        return self.bin(Op::Shr, t, x, O::K(n));
                    }
                    let q = self.bin(Op::And, &ut, x, O::K(ut.wrap(-k)));
                    return self.bin(Op::Sub, t, a, q);
                }
                _ => {}
            }
        }
        if matches!(op, Op::Div | Op::Rem) || op == Op::Mul && c == Cl::Q {
            let n = match (op, c, uns) {
                (Op::Mul, ..) => "__mpylli",
                (Op::Div, Cl::I, false) => "__divi",
                (Op::Div, Cl::I, true) => "__divu",
                (Op::Div, Cl::L, false) => "__divli",
                (Op::Div, Cl::L, true) => "__divul",
                (Op::Div, _, false) => "__divlli",
                (Op::Div, _, true) => "__divull",
                (_, Cl::I, false) => "__remi",
                (_, Cl::I, true) => "__remu",
                (_, Cl::L, false) => "__remli",
                (_, Cl::L, true) => "__remul",
                (_, _, false) => "__remlli",
                _ => "__remull",
            };
            return O::R(self.helper(n, &[(a, c), (b, c)], c));
        }
        let d = self.v(c);
        self.emit(I::Bin(op, d, a, b, uns));
        O::R(d)
    }

    /// Branch on the truth of an expression.
    fn cond(&mut self, e: &Node, t: usize, f: usize) {
        match &e.k {
            N::Int(v) => self.end(Term::Jmp(if *v != 0 { t } else { f }), t),
            N::Not(a) => self.cond(a, f, t),
            N::AndAnd(a, b) => {
                let m = self.block();
                self.cond(a, m, f);
                self.cur = m;
                self.cond(b, t, f);
            }
            N::OrOr(a, b) => {
                let m = self.block();
                self.cond(a, t, m);
                self.cur = m;
                self.cond(b, t, f);
            }
            N::Bin(op, a, b) if op.is_cmp() && !a.ty.is_flt() => {
                let (mut x, mut y, mut op) = (self.rv(a), self.rv(b), *op);
                if let O::K(_) = x {
                    std::mem::swap(&mut x, &mut y);
                    op = op.swap();
                }
                self.end(Term::Br(op, x, y, a.ty.is_uns(), class(&a.ty), t, f), t);
            }
            N::Comma(a, b) => {
                self.eff(a);
                self.cond(b, t, f);
            }
            _ => {
                if e.ty.is_flt() {
                    // both zeros have all other bits clear
                    let v = self.rv(e);
                    let v = self.bin(Op::Shl, &ULONG, v, O::K(1));
                    self.end(Term::Br(Op::Ne, v, O::K(0), true, Cl::L, t, f), t);
                    return;
                }
                let v = self.rv(e);
                self.end(Term::Br(Op::Ne, v, O::K(0), true, class(&e.ty), t, f), t);
            }
        }
    }

    fn call(&mut self, e: &Node, into: Option<Mem>) -> Option<O> {
        let N::Call(f, args) = &e.k else { unreachable!() };
        self.f.calls = true;
        let ft = f.ty.func().unwrap().clone();
        let mut al = Alloc::new();
        let mut regs = vec![];
        // structures of any size are returned through a pointer (the vendor's library does the same)
        let big = e.ty.is_struct();
        let mut hidden = None;
        if big {
            al.place(&VOID.ptr(), false);
            hidden = into.clone();
        }
        let callee = match &f.k {
            N::Sym(s) if f.ty.is_func() => Callee::Sym(sym(s)),
            _ => {
                let v = if f.ty.is_func() {
                    let N::Deref(p) = &f.k else { unreachable!() };
                    self.rv(p)
                } else {
                    self.rv(f)
                };
                Callee::Reg(self.r(v, Cl::L))
            }
        };
        let mut stack = vec![];
        for (k, a) in args.iter().enumerate() {
            let on_stack = ft.varargs && k + 1 >= ft.params.len();
            let pl = al.place(&a.ty, on_stack);
            let (v, w) = if a.ty.is_struct() {
                let m = self.agg(a);
                if a.ty.size() > 2 {
                    let p = self.v(Cl::P);
                    self.emit(I::A(p, m));
                    (O::R(p), W::Ptr)
                } else {
                    (O::R(self.small(m, &a.ty)), W::W32)
                }
            } else {
                (self.rv(a), width(&a.ty))
            };
            match pl {
                Place::Reg(r) => {
                    let c = if a.ty.is_struct() { if w == W::Ptr { Cl::P } else { Cl::L } } else { class(&a.ty) };
                    // a variable may still change while later arguments are evaluated
                    let v = self.r(v, c);
                    let x = self.v(c);
                    self.emit(I::Mov(x, v));
                    regs.push((x, r));
                }
                Place::Stack(o) => {
                    let c = if a.ty.is_struct() { if w == W::Ptr { Cl::P } else { Cl::L } } else { class(&a.ty) };
                    let v = match v {
                        O::R(s) => {
                            let x = self.v(c);
                            self.emit(I::Mov(x, s));
                            O::R(x)
                        }
                        k => k,
                    };
                    stack.push((o, v, w));
                }
            }
        }
        for (o, v, w) in stack {
            self.emit(I::St(Mem { off: o, ..Mem::new(MB::Out) }, v, w));
        }
        if let Some(m) = hidden {
            let p = self.v(Cl::P);
            self.emit(I::A(p, m));
            regs.push((p, 8));
        }
        self.f.out = self.f.out.max(al.stack as u32);
        if e.ty.is_void() || big {
            self.emit(I::Call(callee, regs, None));
            return None;
        }
        let c = class(&e.ty);
        let d = self.v(c);
        self.emit(I::Call(callee, regs, Some((d, ret_reg(c)))));
        Some(O::R(d))
    }
}

fn self_r(g: &mut Gen, o: O, c: Cl) -> V {
    g.r(o, c)
}

pub fn ret_reg(c: Cl) -> u8 {
    match c {
        Cl::I => 4,
        Cl::P => 8,
        _ => 0,
    }
}

/// Assembler name of a C symbol.
pub fn sym(n: &str) -> Rc<str> {
    format!("_{n}").into()
}

/// The signed 16-bit value that `e` widens, if there is one.
fn small(e: &Node) -> Option<&Node> {
    match &e.k {
        N::Int(v) if *v as i16 as i64 == *v => Some(e),
        N::Cast(x) if x.ty.is_int() && e.ty.is_int() && !matches!(x.ty.k, K::Int(Rank::Bool, _)) && !matches!(e.ty.k, K::Int(Rank::Bool, _)) => {
            if x.ty.bits() == 16 {
                (!x.ty.is_uns()).then_some(&**x)
            } else if !x.ty.is_uns() && x.ty.bits() <= e.ty.bits() {
                small(x)
            } else {
                None
            }
        }
        _ => None,
    }
}
