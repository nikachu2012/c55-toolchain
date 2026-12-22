//! Typed syntax tree.
use super::pp::Pos;
use super::types::Type;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Op {
    pub fn is_cmp(self) -> bool {
        self as u8 >= Op::Eq as u8
    }
    /// The comparison with its operands exchanged.
    pub fn swap(self) -> Op {
        match self {
            Op::Lt => Op::Gt,
            Op::Le => Op::Ge,
            Op::Gt => Op::Lt,
            Op::Ge => Op::Le,
            o => o,
        }
    }
    pub fn not(self) -> Op {
        match self {
            Op::Eq => Op::Ne,
            Op::Ne => Op::Eq,
            Op::Lt => Op::Ge,
            Op::Ge => Op::Lt,
            Op::Gt => Op::Le,
            Op::Le => Op::Gt,
            o => o,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Node {
    pub ty: Type,
    pub k: N,
    pub pos: Pos,
}

pub type B = Box<Node>;

#[derive(Clone, Debug)]
pub enum N {
    Int(i64),
    Flt(f64),
    /// local variable
    Var(usize),
    /// global object, function or string literal: assembler name without the leading underscore rule applied
    Sym(String),
    /// both operands have the common type (shifts: the left one has the result type)
    Bin(Op, B, B),
    /// pointer + integer; the integer is in elements
    PtrAdd(B, B),
    PtrSub(B, B),
    Neg(B),
    Com(B),
    Not(B),
    AndAnd(B, B),
    OrOr(B, B),
    Cond(B, B, B),
    Comma(B, B),
    Assign(B, B),
    /// compound assignment; the operation is done in the given type
    AssignOp(Op, B, B, Type),
    /// (operand, step, value is the old one)
    IncDec(B, i64, bool),
    Call(B, Vec<Node>),
    /// compiler intrinsic
    Intrin(usize, Vec<Node>),
    Deref(B),
    Addr(B),
    /// (struct, offset, bit field)
    Member(B, u32, Option<(u8, u8)>),
    Cast(B),
    /// local variable that is initialised by the statements before its address or value is used
    Lit(usize, Vec<Node>),
    VaStart(B),
    VaArg(B),
}

#[derive(Clone, Debug)]
pub enum S {
    Expr(Node),
    /// clear a local variable, then run the initialising assignments
    Init(usize, bool, Vec<Node>),
    If(Node, Box<S>, Option<Box<S>>),
    /// (condition, step, body)
    Loop(Option<Node>, Option<Node>, Box<S>),
    Do(Box<S>, Node),
    Switch(Node, Box<S>),
    Case(i64, Box<S>),
    Default(Box<S>),
    Break,
    Continue,
    Goto(String, Pos),
    Label(String, Box<S>),
    Return(Option<Node>),
    Block(Vec<S>),
    Asm(String),
    Nop,
}

#[derive(Clone, Debug)]
pub struct Local {
    pub name: String,
    pub ty: Type,
    /// must live in memory
    pub mem: bool,
}

pub struct Function {
    pub name: String,
    pub ty: Type,
    pub params: Vec<usize>,
    pub locals: Vec<Local>,
    pub body: S,
    pub attr: Attr,
    pub is_static: bool,
    pub pos: Pos,
}

#[derive(Clone, Default, Debug)]
pub struct Attr {
    pub section: Option<String>,
    pub align: Option<u32>,
    pub interrupt: bool,
    pub weak: bool,
    /// never expanded at a call
    pub noinline: bool,
    /// declared `inline`
    pub inline: bool,
    /// kept even if nothing here refers to it
    pub used: bool,
}

#[derive(Clone, Debug)]
pub enum Data {
    Word(u16),
    /// address constant: symbol + offset, two words
    Addr(String, i64),
    /// address constant in a 16-bit word
    Addr16(String, i64),
    Zero(u32),
}

pub struct Global {
    pub name: String,
    pub ty: Type,
    pub init: Option<Vec<Data>>,
    pub is_static: bool,
    pub attr: Attr,
}

pub enum Item {
    Func(Function),
    Global(Global),
    /// string constant
    Str(String, Vec<u16>),
    Asm(String),
    /// name used but not defined here
    Extern(String),
}
