//! Intermediate representation: three-address code on virtual registers in basic blocks.
use super::ast::Op;
use std::rc::Rc;

pub type V = u32;

/// Register class of a virtual register.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cl {
    /// 16 bits, T0-T3 or AR0-AR7
    I,
    /// 32 bits in an accumulator; the guard bits are not significant
    L,
    /// 40 bits in an accumulator
    Q,
    /// 23-bit data pointer, XAR0-XAR7
    P,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum O {
    R(V),
    K(i64),
}

#[derive(Clone, PartialEq, Debug)]
pub enum MB {
    /// pointer register
    R(V),
    Sym(Rc<str>),
    /// stack slot
    Slot(u32),
    /// stack argument of this function
    Arg,
    /// stack argument area of calls made
    Out,
    Abs,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Mem {
    pub base: MB,
    pub off: i32,
    pub idx: Option<V>,
    /// step the base register after the access (in words)
    pub post: i32,
    pub vol: bool,
    pub io: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum W {
    /// 16 bits; an accumulator is loaded with sign or zero extension
    S16,
    U16,
    W32,
    W40,
    /// pointer in two words
    Ptr,
    /// store bits 31-16 of an accumulator
    Hi,
}

#[derive(Clone, Debug)]
pub enum I {
    K(V, i64),
    /// address of a memory operand
    A(V, Mem),
    Mov(V, V),
    /// (op, result, left, right, unsigned)
    Bin(Op, V, O, O, bool),
    /// comparison giving 0 or 1; operands have class `Cl`
    Set(Op, V, O, O, bool, Cl),
    Neg(V, V),
    Com(V, V),
    /// conversion between classes; the flag asks for sign extension. From 40 to 40 bits: extension of bits 31-0
    Cv(V, V, bool),
    /// bits 31-16 of an accumulator, and a 16-bit value put there with the rest cleared
    Hi(V, V),
    ToHi(V, V),
    PAdd(V, V, O),
    /// 16 x 16 -> 32 bit signed product
    MulW(V, V, V),
    /// result = accumulator (first) + or - product
    Mac(V, V, V, V, bool),
    Ld(V, Mem, W),
    St(Mem, O, W),
    Call(Callee, Vec<(V, u8)>, Option<(V, u8)>),
    /// parameter that arrives in a register
    Par(Vec<(V, u8)>),
    Copy(Mem, Mem, u32),
    Zero(Mem, u32),
    Intrin(usize, Option<V>, Vec<V>),
    Asm(Rc<str>),
    /// result = accumulator + or - product of two memory operands; bit 0: fractional, bit 1: saturate
    MacM(V, V, Mem, Mem, bool, u8),
    /// 16-bit copy from memory (second) to memory
    MovM(Mem, Mem),
    /// the next block is a hardware loop that runs this many times + 1
    Loop(O),
}

#[derive(Clone, Debug)]
pub enum Callee {
    Sym(Rc<str>),
    Reg(V),
}

#[derive(Clone, Debug)]
pub enum Term {
    Jmp(usize),
    /// compare and branch: (op, left, right, unsigned, class, true, false)
    Br(Op, O, O, bool, Cl, usize, usize),
    Ret(Option<(V, u8)>),
    /// end of a hardware loop: repeat from the first block while the counter lasts, then go to the second
    Next(usize, usize),
}

#[derive(Clone, Debug)]
pub struct Block {
    pub ins: Vec<I>,
    pub term: Term,
    pub depth: u8,
}

#[derive(Clone)]
pub struct Func {
    pub name: String,
    pub cl: Vec<Cl>,
    pub blocks: Vec<Block>,
    /// (size, alignment)
    pub slots: Vec<(u32, u32)>,
    pub out: u32,
    pub calls: bool,
    pub interrupt: bool,
}

impl Mem {
    pub fn new(base: MB) -> Mem {
        Mem { base, off: 0, idx: None, post: 0, vol: false, io: false }
    }
    pub fn at(&self, o: i32) -> Mem {
        Mem { off: self.off + o, ..self.clone() }
    }
}

impl Term {
    pub fn succ(&self) -> Vec<usize> {
        match self {
            Term::Jmp(a) => vec![*a],
            Term::Br(.., a, b) | Term::Next(a, b) => vec![*a, *b],
            Term::Ret(_) => vec![],
        }
    }
    pub fn succ_mut(&mut self, f: &mut dyn FnMut(&mut usize)) {
        match self {
            Term::Jmp(a) => f(a),
            Term::Br(.., a, b) | Term::Next(a, b) => {
                f(a);
                f(b);
            }
            Term::Ret(_) => {}
        }
    }
    pub fn uses(&mut self, f: &mut dyn FnMut(&mut O)) {
        match self {
            Term::Br(_, a, b, ..) => {
                f(a);
                f(b);
            }
            Term::Ret(Some((v, _))) => reg(v, f),
            _ => {}
        }
    }
}

/// Visit a plain register operand; a constant put in its place is ignored.
fn reg(v: &mut V, f: &mut dyn FnMut(&mut O)) {
    let mut o = O::R(*v);
    f(&mut o);
    if let O::R(n) = o {
        *v = n;
    }
}

fn mem(m: &mut Mem, f: &mut dyn FnMut(&mut O)) {
    if let MB::R(v) = &mut m.base {
        reg(v, f);
    }
    if let Some(v) = &mut m.idx {
        reg(v, f);
    }
}

impl I {
    /// Registers defined.
    pub fn defs(&self) -> Vec<V> {
        let step = |m: &Mem| if let (MB::R(v), true) = (&m.base, m.post != 0) { Some(*v) } else { None };
        match self {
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
            | I::Mac(d, ..) => vec![*d],
            I::Ld(d, m, _) => std::iter::once(*d).chain(step(m)).collect(),
            I::St(m, ..) => step(m).into_iter().collect(),
            I::MacM(d, _, m, n, ..) => std::iter::once(*d).chain(step(m)).chain(step(n)).collect(),
            I::MovM(m, n) => step(m).into_iter().chain(step(n)).collect(),
            I::Call(_, _, r) => r.iter().map(|r| r.0).collect(),
            I::Par(v) => v.iter().map(|x| x.0).collect(),
            I::Intrin(_, d, _) => d.iter().copied().collect(),
            I::Copy(..) | I::Zero(..) | I::Asm(_) | I::Loop(_) => vec![],
        }
    }
    /// Visit every operand read.
    pub fn uses(&mut self, f: &mut dyn FnMut(&mut O)) {
        match self {
            I::K(..) | I::Par(_) | I::Asm(_) => {}
            I::A(_, m) | I::Ld(_, m, _) | I::Zero(m, _) => mem(m, f),
            I::Mov(_, a) | I::Neg(_, a) | I::Com(_, a) | I::Cv(_, a, _) | I::Hi(_, a) | I::ToHi(_, a) => reg(a, f),
            I::Bin(_, _, a, b, _) | I::Set(_, _, a, b, ..) => {
                f(a);
                f(b);
            }
            I::PAdd(_, a, b) => {
                reg(a, f);
                f(b);
            }
            I::MulW(_, a, b) => {
                reg(a, f);
                reg(b, f);
            }
            I::Mac(_, a, b, c, _) => {
                reg(a, f);
                reg(b, f);
                reg(c, f);
            }
            I::St(m, v, _) => {
                mem(m, f);
                f(v);
            }
            I::Call(c, a, _) => {
                if let Callee::Reg(v) = c {
                    reg(v, f);
                }
                a.iter_mut().for_each(|x| reg(&mut x.0, f));
            }
            I::Copy(a, b, _) => {
                mem(a, f);
                mem(b, f);
            }
            I::MacM(_, a, m, n, ..) => {
                reg(a, f);
                mem(m, f);
                mem(n, f);
            }
            I::MovM(m, n) => {
                mem(m, f);
                mem(n, f);
            }
            I::Loop(n) => f(n),
            I::Intrin(_, _, a) => a.iter_mut().for_each(|x| reg(x, f)),
        }
    }
    pub fn mem_mut(&mut self) -> Option<&mut Mem> {
        match self {
            I::A(_, m) | I::Ld(_, m, _) | I::Zero(m, _) | I::St(m, ..) => Some(m),
            _ => None,
        }
    }
    /// The instruction only computes its result.
    pub fn pure_(&self) -> bool {
        match self {
            I::Ld(_, m, _) => !m.vol && !m.io && m.post == 0,
            I::MacM(..) | I::MovM(..) | I::Loop(_) | I::St(..) | I::Call(..) | I::Par(_) | I::Copy(..) | I::Zero(..) | I::Asm(_) => false,
            I::Intrin(_, d, _) => d.is_some(),
            _ => true,
        }
    }
}
