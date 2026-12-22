//! Tokens and expressions shared by the assembler and the linker command-file parser.
use crate::isa;

#[derive(Clone, Debug, PartialEq)]
pub enum LTok {
    Id(String),
    Num(i64),
    Flt(f64),
    Str(String),
    Sym(&'static str),
}

const SYMS: [&str; 37] = [
    "::", "<<", ">>", "==", "!=", "<=", ">=", "&&", "||", "(", ")", "[", "]", "{", "}", ",", "!", "=", "#", "*", "+", "-", "<", ">",
    "|", "&", "^", "~", "/", "%", "@", ";", ":", "?", "`", "\\", ".",
];

pub fn is_id_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c == b'$' || c == b'.'
}
pub fn is_id(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c == b'.' || c == b'?'
}

fn escape(c: u8) -> i64 {
    match c {
        b'n' => 10,
        b't' => 9,
        b'r' => 13,
        b'0' => 0,
        b'a' => 7,
        c => c as i64,
    }
}

pub fn lex(s: &str) -> Result<Vec<LTok>, String> {
    let b = s.as_bytes();
    let mut i = 0;
    let mut v = vec![];
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_digit() {
            let st = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric()) {
                i += 1;
            }
            // floating point: 1.5, 1e-5
            let is_hex = b[st..i].iter().any(|c| matches!(c, b'x' | b'X' | b'h' | b'H'));
            if !is_hex && ((i < b.len() && b[i] == b'.') || (s[st..i].to_ascii_lowercase().ends_with('e') && i < b.len() && (b[i] == b'-' || b[i] == b'+'))) {
                if b[i] == b'.' {
                    i += 1;
                    while i < b.len() && b[i].is_ascii_alphanumeric() {
                        i += 1;
                    }
                }
                if matches!(b[i - 1], b'e' | b'E') && i < b.len() && (b[i] == b'-' || b[i] == b'+') {
                    i += 1;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                let t = s[st..i].trim_end_matches(['f', 'F']);
                v.push(LTok::Flt(t.parse().map_err(|_| format!("bad number '{t}'"))?));
                continue;
            }
            v.push(parse_num(&s[st..i])?);
            continue;
        }
        if is_id_start(c) && !(c == b'.' && b.get(i + 1).map_or(true, |c| !is_id(*c))) {
            let st = i;
            while i < b.len() && is_id(b[i]) {
                i += 1;
            }
            v.push(LTok::Id(s[st..i].to_string()));
            continue;
        }
        if c == b'"' {
            let mut t = vec![];
            i += 1;
            loop {
                match b.get(i) {
                    None => return Err("unterminated string".into()),
                    Some(b'"') if b.get(i + 1) == Some(&b'"') => {
                        t.push(b'"');
                        i += 2
                    }
                    Some(b'"') => {
                        i += 1;
                        break;
                    }
                    Some(b'\\') if i + 1 < b.len() => {
                        t.push(escape(b[i + 1]) as u8);
                        i += 2
                    }
                    Some(c) => {
                        t.push(*c);
                        i += 1
                    }
                }
            }
            v.push(LTok::Str(t.iter().map(|c| *c as char).collect()));
            continue;
        }
        if c == b'\'' {
            let mut n = 0i64;
            i += 1;
            loop {
                match b.get(i) {
                    None => return Err("unterminated character constant".into()),
                    Some(b'\'') if b.get(i + 1) == Some(&b'\'') => {
                        n = n << 8 | 39;
                        i += 2;
                    }
                    Some(b'\'') => {
                        i += 1;
                        break;
                    }
                    Some(b'\\') if i + 1 < b.len() => {
                        n = n << 8 | escape(b[i + 1]);
                        i += 2
                    }
                    Some(c) => {
                        n = n << 8 | *c as i64;
                        i += 1
                    }
                }
            }
            v.push(LTok::Num(n));
            continue;
        }
        match SYMS.iter().find(|y| s[i..].starts_with(**y)) {
            Some(y) => {
                v.push(LTok::Sym(y));
                i += y.len();
            }
            None => return Err(format!("unexpected character '{}'", &s[i..].chars().next().unwrap())),
        }
    }
    Ok(v)
}

fn parse_num(t: &str) -> Result<LTok, String> {
    let l = t.to_ascii_lowercase();
    let r = |s: &str, x| i64::from_str_radix(s, x).map(LTok::Num).map_err(|_| format!("bad number '{t}'"));
    if let Some(h) = l.strip_prefix("0x") {
        return r(h.trim_end_matches(['l', 'u']), 16);
    }
    if let Some(h) = l.strip_suffix('h') {
        return r(h, 16);
    }
    if l.chars().all(|c| c.is_ascii_digit()) {
        return r(&l, 10);
    }
    if let Some(h) = l.strip_suffix('b') {
        return r(h, 2);
    }
    if let Some(h) = l.strip_suffix(['q', 'o']) {
        return r(h, 8);
    }
    if let Some((m, _)) = l.split_once('e') {
        if m.chars().all(|c| c.is_ascii_digit()) {
            return l.parse().map(LTok::Flt).map_err(|_| format!("bad number '{t}'"));
        }
    }
    r(l.trim_end_matches(['l', 'u', 'd']), 10)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Num(i64),
    Flt(f64),
    Sym(String),
    /// current program counter
    Here,
    Un(char, Box<Expr>),
    Bin(&'static str, Box<Expr>, Box<Expr>),
}

pub fn is_reserved(s: &str) -> bool {
    let u = s.to_ascii_uppercase();
    isa::reg_index(&u).is_some() || isa::xreg_index(&u).is_some() || isa::SPECIAL_WORDS.contains(&u.as_str())
}

/// Recursive-descent parser over a token slice.
pub struct P<'a> {
    pub t: &'a [LTok],
    pub i: usize,
}

impl<'a> P<'a> {
    pub fn new(t: &'a [LTok]) -> Self {
        P { t, i: 0 }
    }
    pub fn peek(&self) -> Option<&'a LTok> {
        self.t.get(self.i)
    }
    pub fn at(&self, n: usize) -> Option<&'a LTok> {
        self.t.get(self.i + n)
    }
    pub fn sym(&mut self, s: &str) -> bool {
        if matches!(self.peek(), Some(LTok::Sym(x)) if *x == s) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    pub fn is_sym(&self, s: &str) -> bool {
        matches!(self.peek(), Some(LTok::Sym(x)) if *x == s)
    }
    pub fn word(&mut self, s: &str) -> bool {
        if matches!(self.peek(), Some(LTok::Id(x)) if x.eq_ignore_ascii_case(s)) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    pub fn id(&mut self) -> Option<&'a str> {
        if let Some(LTok::Id(x)) = self.peek() {
            self.i += 1;
            return Some(x);
        }
        None
    }
    pub fn done(&self) -> bool {
        self.i >= self.t.len()
    }
    pub fn expr(&mut self) -> Option<Expr> {
        self.bin(0)
    }
    fn bin(&mut self, lvl: usize) -> Option<Expr> {
        const L: [&[&str]; 10] =
            [&["||"], &["&&"], &["|"], &["^"], &["&"], &["==", "=", "!="], &["<=", ">=", "<", ">"], &["<<", ">>"], &["+", "-"], &["*", "/", "%"]];
        if lvl == L.len() {
            return self.unary();
        }
        let mut a = self.bin(lvl + 1)?;
        'o: loop {
            for o in L[lvl] {
                if self.is_sym(o) {
                    // "<< #n", "<< Tx" and "== #n" belong to the instruction, not to the expression
                    let stop = match self.at(1) {
                        Some(LTok::Sym("#")) => true,
                        Some(LTok::Id(r)) => is_reserved(r),
                        None => true,
                        _ => false,
                    };
                    if stop {
                        return Some(a);
                    }
                    self.i += 1;
                    let b = self.bin(lvl + 1)?;
                    a = Expr::Bin(if *o == "=" { "==" } else { o }, Box::new(a), Box::new(b));
                    continue 'o;
                }
            }
            return Some(a);
        }
    }
    fn unary(&mut self) -> Option<Expr> {
        for (o, c) in [("-", '-'), ("~", '~'), ("!", '!')] {
            if self.sym(o) {
                return Some(match self.unary()? {
                    Expr::Flt(f) if c == '-' => Expr::Flt(-f),
                    e => Expr::Un(c, Box::new(e)),
                });
            }
        }
        if self.sym("+") {
            return self.unary();
        }
        if self.sym("(") {
            let e = self.expr()?;
            return if self.sym(")") { Some(e) } else { None };
        }
        match self.peek()? {
            LTok::Num(n) => {
                self.i += 1;
                Some(Expr::Num(*n))
            }
            LTok::Flt(n) => {
                self.i += 1;
                Some(Expr::Flt(*n))
            }
            LTok::Id(s) if s == "$" => {
                self.i += 1;
                Some(Expr::Here)
            }
            LTok::Id(s) if !is_reserved(s) => {
                self.i += 1;
                Some(Expr::Sym(s.clone()))
            }
            LTok::Sym(".") => {
                self.i += 1;
                Some(Expr::Here)
            }
            _ => None,
        }
    }
}

pub fn fold(op: &str, a: i64, b: i64) -> Option<i64> {
    Some(match op {
        "+" => a.wrapping_add(b),
        "-" => a.wrapping_sub(b),
        "*" => a.wrapping_mul(b),
        "/" => a.checked_div(b)?,
        "%" => a.checked_rem(b)?,
        "<<" => {
            if b >= 64 {
                0
            } else {
                a << b.max(0)
            }
        }
        ">>" => a >> b.clamp(0, 63),
        "&" => a & b,
        "|" => a | b,
        "^" => a ^ b,
        "==" => (a == b) as i64,
        "!=" => (a != b) as i64,
        "<" => (a < b) as i64,
        "<=" => (a <= b) as i64,
        ">" => (a > b) as i64,
        ">=" => (a >= b) as i64,
        "&&" => (a != 0 && b != 0) as i64,
        "||" => (a != 0 || b != 0) as i64,
        _ => return None,
    })
}

impl Expr {
    /// Evaluate with a symbol resolver; `None` when not an absolute constant.
    pub fn eval(&self, f: &dyn Fn(&str) -> Option<i64>) -> Option<i64> {
        match self {
            Expr::Num(n) => Some(*n),
            Expr::Flt(_) | Expr::Here => None,
            Expr::Sym(s) => f(s),
            Expr::Un(o, e) => {
                let v = e.eval(f)?;
                Some(match o {
                    '-' => v.wrapping_neg(),
                    '~' => !v,
                    _ => (v == 0) as i64,
                })
            }
            Expr::Bin(o, a, b) => fold(o, a.eval(f)?, b.eval(f)?),
        }
    }
}
