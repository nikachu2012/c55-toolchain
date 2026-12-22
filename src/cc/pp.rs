//! C preprocessor and tokenizer.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum T {
    Id,
    Num,
    Str,
    Chr,
    Punct,
    /// a `#pragma` line; the text is what follows the word
    Pragma,
    Eof,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Pos {
    pub file: u16,
    pub line: u32,
}

#[derive(Clone, Debug)]
pub struct Tok {
    pub t: T,
    pub s: Rc<str>,
    pub pos: Pos,
    /// white space before the token
    ws: bool,
    /// first token on its line
    bol: bool,
    /// macros that must not be expanded again in this token
    hide: Option<Rc<Hide>>,
}

#[derive(Debug)]
struct Hide(Rc<str>, Option<Rc<Hide>>);

impl Tok {
    pub fn is(&self, s: &str) -> bool {
        (self.t == T::Punct || self.t == T::Id) && &*self.s == s
    }
    fn hidden(&self, n: &str) -> bool {
        let mut h = self.hide.as_ref();
        while let Some(x) = h {
            if &*x.0 == n {
                return true;
            }
            h = x.1.as_ref();
        }
        false
    }
}

pub struct Error(pub Pos, pub String);
type R<X> = Result<X, Error>;

#[derive(Clone)]
struct Macro {
    params: Option<Vec<Rc<str>>>,
    variadic: bool,
    body: Vec<Tok>,
}

pub struct Pp<'a> {
    pub files: Vec<String>,
    pub warnings: Vec<(Pos, String)>,
    macros: BTreeMap<Rc<str>, Macro>,
    include: &'a [PathBuf],
    /// headers that are part of the tool chain
    builtin: &'a [(&'a str, &'a str)],
    once: Vec<String>,
    saved: Vec<(Rc<str>, Option<Macro>)>,
    out: Vec<Tok>,
    depth: u32,
    date: (String, String),
}

const PUNCT: [&str; 48] = [
    "<<=", ">>=", "...", "->", "++", "--", "<<", ">>", "<=", ">=", "==", "!=", "&&", "||", "*=", "/=", "%=", "+=", "-=",
    "&=", "^=", "|=", "##", "<:", ":>", "<%", "%>", "%:", "[", "]", "(", ")", "{", "}", ".", "&", "*", "+", "-", "~", "!",
    "/", "%", "<", ">", "^", "|", "?",
];

fn lex(src: &str, file: u16) -> R<Vec<Tok>> {
    // line splicing, keeping count of the lines removed
    let b: Vec<u8> = src.bytes().filter(|c| *c != b'\r').collect();
    let mut out: Vec<Tok> = vec![];
    let (mut i, mut line, mut ws, mut bol) = (0, 1u32, false, true);
    let mut clean = Vec::with_capacity(b.len());
    let mut lines = Vec::with_capacity(b.len());
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() && b[i + 1] == b'\n' {
            i += 2;
            line += 1;
            continue;
        }
        clean.push(b[i]);
        lines.push(line);
        if b[i] == b'\n' {
            line += 1;
        }
        i += 1;
    }
    let b = clean;
    let at = |i: usize| b.get(i).copied().unwrap_or(0);
    i = 0;
    while i < b.len() {
        let c = b[i];
        let pos = Pos { file, line: lines[i] };
        if c == b'\n' {
            bol = true;
            ws = false;
            i += 1;
            continue;
        }
        if c.is_ascii_whitespace() {
            ws = true;
            i += 1;
            continue;
        }
        if c == b'/' && at(i + 1) == b'/' {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c == b'/' && at(i + 1) == b'*' {
            i += 2;
            while i < b.len() && !(b[i] == b'*' && at(i + 1) == b'/') {
                i += 1;
            }
            if i >= b.len() {
                return Err(Error(pos, "unterminated comment".into()));
            }
            i += 2;
            ws = true;
            continue;
        }
        let st = i;
        let t;
        if c.is_ascii_digit() || c == b'.' && at(i + 1).is_ascii_digit() {
            i += 1;
            while at(i).is_ascii_alphanumeric()
                || at(i) == b'.'
                || at(i) == b'_'
                || matches!(at(i), b'+' | b'-')
                    && (matches!(b[i - 1], b'e' | b'E') && !(at(st) == b'0' && matches!(at(st + 1), b'x' | b'X'))
                        || matches!(b[i - 1], b'p' | b'P'))
            {
                i += 1;
            }
            t = T::Num;
        } else if c == b'"' || c == b'\'' || c == b'L' && matches!(at(i + 1), b'"' | b'\'') {
            if c == b'L' {
                i += 1;
            }
            let q = b[i];
            i += 1;
            while i < b.len() && b[i] != q {
                if b[i] == b'\n' {
                    break;
                }
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            if at(i) != q {
                // an apostrophe in skipped or #error text is harmless
                t = T::Punct;
                i = st + 1;
            } else {
                i += 1;
                t = if q == b'"' { T::Str } else { T::Chr };
            }
        } else if c.is_ascii_alphabetic() || c == b'_' || c == b'$' || c >= 0x80 {
            while at(i).is_ascii_alphanumeric() || at(i) == b'_' || at(i) == b'$' || at(i) >= 0x80 {
                i += 1;
            }
            t = T::Id;
        } else {
            let l = PUNCT.iter().find(|p| b[i..].starts_with(p.as_bytes())).map_or(1, |p| p.len());
            i += l;
            t = T::Punct;
        }
        let s = String::from_utf8_lossy(&b[st..i]);
        let s = match (t, &*s) {
            (T::Punct, "<:") => "[".into(),
            (T::Punct, ":>") => "]".into(),
            (T::Punct, "<%") => "{".into(),
            (T::Punct, "%>") => "}".into(),
            (T::Punct, "%:") => "#".into(),
            _ => s,
        };
        out.push(Tok { t, s: s.into(), pos, ws, bol, hide: None });
        ws = false;
        bol = false;
    }
    let line = lines.last().copied().unwrap_or(1);
    out.push(Tok { t: T::Eof, s: "".into(), pos: Pos { file, line }, ws: false, bol: true, hide: None });
    Ok(out)
}

fn spell(ts: &[Tok]) -> String {
    let mut s = String::new();
    for (i, t) in ts.iter().enumerate() {
        if i > 0 && t.ws {
            s.push(' ');
        }
        s += &t.s;
    }
    s
}

impl<'a> Pp<'a> {
    pub fn new(include: &'a [PathBuf], builtin: &'a [(&'a str, &'a str)], defines: &[(String, String)]) -> Self {
        // the date can be fixed for reproducible builds, as other tools do
        let secs = std::env::var("SOURCE_DATE_EPOCH").ok().and_then(|s| s.parse().ok()).unwrap_or_else(|| {
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
        });
        let mut p = Pp {
            files: vec![],
            warnings: vec![],
            macros: BTreeMap::new(),
            include,
            builtin,
            once: vec![],
            saved: vec![],
            out: vec![],
            depth: 0,
            date: date(secs),
        };
        for (n, v) in defines {
            let _ = p.define_text(n, v);
        }
        p
    }

    fn define_text(&mut self, name: &str, val: &str) -> R<()> {
        let mut t = lex(&format!("{name} {val}"), 0)?;
        t.pop();
        self.define(&t)
    }

    pub fn undef(&mut self, name: &str) {
        self.macros.remove(name);
    }

    pub fn run(mut self, name: &str, src: &str) -> (Vec<String>, Vec<(Pos, String)>, R<Vec<Tok>>) {
        let r = self.file(name, src);
        let pos = self.out.last().map_or(Pos::default(), |t| t.pos);
        self.out.push(Tok { t: T::Eof, s: "end of file".into(), pos, ws: false, bol: true, hide: None });
        let o = std::mem::take(&mut self.out);
        (self.files, self.warnings, r.map(|_| o))
    }

    fn file(&mut self, name: &str, src: &str) -> R<()> {
        let id = self.files.iter().position(|f| f == name).unwrap_or_else(|| {
            self.files.push(name.into());
            self.files.len() - 1
        });
        let mut toks = lex(src, id as u16)?;
        let mut i = 0;
        // (some branch taken, currently active, else seen)
        let mut conds: Vec<(bool, bool, bool)> = vec![];
        while toks[i].t != T::Eof {
            let start = i;
            if toks[i].bol && toks[i].is("#") {
                i += 1;
                while !toks[i].bol {
                    i += 1;
                }
                let k = &toks[start + 1];
                if i > start + 1 && (k.is("line") || k.t == T::Num) && conds.iter().all(|c| c.1) {
                    let a = toks[start + 1 + k.is("line") as usize..i].to_vec();
                    let a = self.expand(a)?;
                    if let Some(n) = a.first().and_then(|t| t.s.parse::<u32>().ok()) {
                        let file = a.get(1).filter(|t| t.t == T::Str).map(|t| t.s.trim_matches('"').to_string()).map(|f| {
                            self.files.iter().position(|x| *x == f).unwrap_or_else(|| {
                                self.files.push(f);
                                self.files.len() - 1
                            })
                        });
                        let d = n.wrapping_sub(toks[start].pos.line + 1);
                        for t in &mut toks[i..] {
                            t.pos.line = t.pos.line.wrapping_add(d);
                            t.pos.file = file.map_or(t.pos.file, |f| f as u16);
                        }
                    }
                    continue;
                }
                self.directive(name, &toks[start + 1..i], toks[start].pos, &mut conds)?;
                continue;
            }
            // a run of text up to the next directive
            while toks[i].t != T::Eof && !(toks[i].bol && toks[i].is("#")) {
                i += 1;
            }
            if conds.iter().all(|c| c.1) {
                let e = self.expand(toks[start..i].to_vec())?;
                self.pragma_op(e)?;
            }
        }
        if !conds.is_empty() {
            return Err(Error(toks[i].pos, "missing #endif".into()));
        }
        Ok(())
    }

    /// Turn `_Pragma("...")` into pragma tokens.
    fn pragma_op(&mut self, ts: Vec<Tok>) -> R<()> {
        let mut it = ts.into_iter();
        while let Some(t) = it.next() {
            if t.is("_Pragma") {
                let v: Vec<Tok> = it.by_ref().take(3).collect();
                if v.len() < 3 || v[1].t != T::Str {
                    return Err(Error(t.pos, "bad _Pragma".into()));
                }
                let s = v[1].s.trim_matches('"').replace("\\\"", "\"");
                self.out.push(Tok { t: T::Pragma, s: s.into(), ..t });
            } else {
                self.out.push(t);
            }
        }
        Ok(())
    }

    fn directive(&mut self, cur: &str, d: &[Tok], pos: Pos, conds: &mut Vec<(bool, bool, bool)>) -> R<()> {
        let active = conds.iter().all(|c| c.1);
        let err = |m: &str| Err(Error(pos, m.to_string()));
        let Some(k) = d.first() else { return Ok(()) };
        let a = &d[1..];
        match &*k.s {
            "ifdef" | "ifndef" => {
                let v = match a.first() {
                    Some(n) if n.t == T::Id => self.is_defined(&n.s) == (&*k.s == "ifdef"),
                    _ if !active => false,
                    _ => return err("macro name missing"),
                };
                conds.push((v, v && active, false));
            }
            "if" => {
                let v = active && self.cond(a, pos)?;
                conds.push((v, v, false));
            }
            "elif" => {
                let Some(c) = conds.pop() else { return err("#elif without #if") };
                let outer = conds.iter().all(|c| c.1);
                if c.2 {
                    return err("#elif after #else");
                }
                let v = !c.0 && outer && self.cond(a, pos)?;
                conds.push((c.0 || v, v, false));
            }
            "else" => {
                let Some(c) = conds.last_mut() else { return err("#else without #if") };
                if c.2 {
                    return err("second #else");
                }
                *c = (true, !c.0, true);
            }
            "endif" => {
                if conds.pop().is_none() {
                    return err("#endif without #if");
                }
            }
            _ if !active => {}
            "define" => self.define(a)?,
            "undef" => {
                if let Some(n) = a.first() {
                    self.macros.remove(&n.s);
                }
            }
            "include" | "include_next" => self.include(cur, a, pos)?,
            "error" => return err(&format!("#error {}", spell(a))),
            "warn" | "warning" => self.warnings.push((pos, format!("#warning {}", spell(a)))),
            "pragma" => {
                let w = a.first().map_or("", |t| &*t.s);
                let arg: Option<Rc<str>> = a.get(2).filter(|t| t.t == T::Str).map(|t| t.s.trim_matches('"').into());
                if w == "once" {
                    self.once.push(cur.to_string());
                } else if let ("push_macro", Some(n)) = (w, &arg) {
                    self.saved.push((n.clone(), self.macros.get(n).cloned()));
                } else if let ("pop_macro", Some(n)) = (w, &arg) {
                    if let Some(k) = self.saved.iter().rposition(|s| s.0 == *n) {
                        match self.saved.remove(k).1 {
                            Some(m) => self.macros.insert(n.clone(), m),
                            None => self.macros.remove(n),
                        };
                    }
                } else {
                    self.out.push(Tok { t: T::Pragma, s: spell(a).into(), ..k.clone() });
                }
            }
            "line" | "ident" => {}
            _ if k.t == T::Num => {}
            o => return err(&format!("unknown directive #{o}")),
        }
        Ok(())
    }

    fn include(&mut self, cur: &str, a: &[Tok], pos: Pos) -> R<()> {
        let a = if a.first().map_or(false, |t| t.t == T::Id) { self.expand(a.to_vec())? } else { a.to_vec() };
        let (name, sys) = match a.first() {
            Some(t) if t.t == T::Str => (t.s.trim_matches('"').to_string(), false),
            Some(t) if t.is("<") => {
                let e = a.iter().position(|t| t.is(">")).ok_or(Error(pos, "bad #include".into()))?;
                (spell(&a[1..e]), true)
            }
            _ => return Err(Error(pos, "bad #include".into())),
        };
        if self.depth > 100 {
            return Err(Error(pos, "#include nested too deeply".into()));
        }
        let mut dirs: Vec<PathBuf> = vec![];
        if !sys {
            dirs.push(Path::new(cur).parent().map(|p| p.to_path_buf()).unwrap_or_default());
        }
        dirs.extend(self.include.iter().cloned());
        for d in dirs {
            let p = d.join(&name);
            if p.is_file() {
                let path = p.to_string_lossy().replace('\\', "/");
                if self.once.contains(&path) {
                    return Ok(());
                }
                let src = std::fs::read(&p).map_err(|e| Error(pos, format!("{path}: {e}")))?;
                self.depth += 1;
                self.file(&path, &String::from_utf8_lossy(&src))?;
                self.depth -= 1;
                return Ok(());
            }
        }
        if let Some((_, src)) = self.builtin.iter().find(|b| b.0 == name) {
            let path = format!("<{name}>");
            if self.once.contains(&path) {
                return Ok(());
            }
            self.depth += 1;
            self.file(&path, src)?;
            self.depth -= 1;
            return Ok(());
        }
        Err(Error(pos, format!("cannot find include file \"{name}\"")))
    }

    fn define(&mut self, a: &[Tok]) -> R<()> {
        let Some(n) = a.first() else { return Ok(()) };
        if n.t != T::Id {
            return Err(Error(n.pos, "macro name must be an identifier".into()));
        }
        let mut m = Macro { params: None, variadic: false, body: vec![] };
        let mut i = 1;
        if a.get(1).map_or(false, |t| t.is("(") && !t.ws) {
            i = 2;
            let mut ps = vec![];
            loop {
                let Some(t) = a.get(i) else { return Err(Error(n.pos, "bad macro parameters".into())) };
                i += 1;
                if t.is(")") {
                    break;
                }
                if t.is(",") {
                    continue;
                }
                if t.is("...") {
                    m.variadic = true;
                    ps.push("__VA_ARGS__".into());
                } else {
                    ps.push(t.s.clone());
                    if a.get(i).map_or(false, |t| t.is("...")) {
                        m.variadic = true;
                        i += 1;
                    }
                }
            }
            m.params = Some(ps);
        }
        m.body = a[i..].to_vec();
        for t in &mut m.body {
            t.bol = false;
        }
        self.macros.insert(n.s.clone(), m);
        Ok(())
    }

    fn is_defined(&self, n: &str) -> bool {
        self.macros.contains_key(n) || matches!(n, "__LINE__" | "__FILE__" | "__DATE__" | "__TIME__")
    }

    fn expand(&mut self, ts: Vec<Tok>) -> R<Vec<Tok>> {
        let mut inp: Vec<Tok> = ts.into_iter().rev().collect();
        let mut out = vec![];
        while let Some(t) = inp.pop() {
            if t.t != T::Id || t.hidden(&t.s) {
                out.push(t);
                continue;
            }
            let lit = |k, s: String| Tok { t: k, s: s.into(), hide: None, ..t.clone() };
            match &*t.s {
                "__LINE__" => {
                    out.push(lit(T::Num, t.pos.line.to_string()));
                    continue;
                }
                "__FILE__" => {
                    out.push(lit(T::Str, format!("{:?}", self.files[t.pos.file as usize])));
                    continue;
                }
                "__DATE__" => {
                    out.push(lit(T::Str, format!("{:?}", self.date.0)));
                    continue;
                }
                "__TIME__" => {
                    out.push(lit(T::Str, format!("{:?}", self.date.1)));
                    continue;
                }
                _ => {}
            }
            let Some(m) = self.macros.get(&t.s).cloned() else {
                out.push(t);
                continue;
            };
            let mut args: Vec<Vec<Tok>> = vec![];
            if let Some(ps) = &m.params {
                if !inp.last().map_or(false, |x| x.is("(")) {
                    out.push(t);
                    continue;
                }
                inp.pop();
                let mut depth = 0;
                let mut cur = vec![];
                loop {
                    let Some(x) = inp.pop() else {
                        return Err(Error(t.pos, format!("unterminated argument list of macro '{}'", t.s)));
                    };
                    if x.is("(") {
                        depth += 1;
                    } else if x.is(")") {
                        if depth == 0 {
                            break;
                        }
                        depth -= 1;
                    } else if x.is(",") && depth == 0 && !(m.variadic && args.len() + 1 >= ps.len()) {
                        args.push(std::mem::take(&mut cur));
                        continue;
                    }
                    cur.push(x);
                }
                if !(ps.is_empty() && cur.is_empty() && args.is_empty()) {
                    args.push(cur);
                }
                if m.variadic && args.len() + 1 == ps.len() {
                    args.push(vec![]);
                }
                if args.len() != ps.len() {
                    return Err(Error(t.pos, format!("macro '{}' needs {} arguments, got {}", t.s, ps.len(), args.len())));
                }
            }
            let mut body = self.subst(&m, &args, &t)?;
            for (i, x) in body.iter_mut().enumerate() {
                x.pos = t.pos;
                x.bol = false;
                if i == 0 {
                    x.ws = t.ws;
                }
                x.hide = Some(Rc::new(Hide(t.s.clone(), x.hide.take())));
            }
            inp.extend(body.into_iter().rev());
        }
        Ok(out)
    }

    fn subst(&mut self, m: &Macro, args: &[Vec<Tok>], at: &Tok) -> R<Vec<Tok>> {
        let ps: &[Rc<str>] = m.params.as_deref().unwrap_or(&[]);
        let idx = |t: &Tok| if t.t == T::Id { ps.iter().position(|p| *p == t.s) } else { None };
        let mut out: Vec<Tok> = vec![];
        let b = &m.body;
        let mut i = 0;
        // a paste is pending; `empty` tells that its left side produced nothing
        let mut paste = false;
        while i < b.len() {
            let t = &b[i];
            if t.is("##") && i > 0 && i + 1 < b.len() {
                paste = true;
                i += 1;
                continue;
            }
            let mut v = if t.is("#") && m.params.is_some() && b.get(i + 1).map_or(false, |n| idx(n).is_some()) {
                i += 1;
                let s = spell(&args[idx(&b[i]).unwrap()]);
                let mut q = String::from("\"");
                let mut instr = None;
                for c in s.chars() {
                    match (instr, c) {
                        (None, '"' | '\'') => instr = Some(c),
                        (Some(x), y) if x == y => instr = None,
                        _ => {}
                    }
                    if c == '"' || c == '\\' && instr.is_some() {
                        q.push('\\');
                    }
                    q.push(c);
                }
                q.push('"');
                vec![Tok { t: T::Str, s: q.into(), hide: None, ..t.clone() }]
            } else if let Some(k) = idx(t) {
                let mut v = if paste || b.get(i + 1).map_or(false, |n| n.is("##")) {
                    args[k].clone()
                } else {
                    self.expand(args[k].clone())?
                };
                if let Some(f) = v.first_mut() {
                    f.ws = t.ws;
                }
                v
            } else {
                vec![t.clone()]
            };
            if paste {
                paste = false;
                // GNU: ", ## __VA_ARGS__" drops the comma when there are no arguments
                let va = m.variadic && idx(t) == Some(ps.len() - 1);
                if va && out.last().map_or(false, |l| l.is(",")) {
                    if v.is_empty() {
                        out.pop();
                    }
                } else if !v.is_empty() {
                    let left = match i {
                        _ if b[i.saturating_sub(2)..i].iter().any(|x| idx(x).map_or(false, |k| args[k].is_empty())) => None,
                        _ => out.pop(),
                    };
                    if let Some(l) = left {
                        let s = format!("{}{}", l.s, v[0].s);
                        let mut j = lex(&s, at.pos.file)?;
                        j.pop();
                        if j.len() != 1 {
                            return Err(Error(at.pos, format!("pasting does not give a valid token: '{s}'")));
                        }
                        v[0] = Tok { ws: l.ws, ..j.remove(0) };
                    }
                }
            }
            out.append(&mut v);
            i += 1;
        }
        Ok(out)
    }

    fn cond(&mut self, a: &[Tok], pos: Pos) -> R<bool> {
        let mut v = vec![];
        let mut i = 0;
        while i < a.len() {
            if a[i].is("defined") {
                let par = a.get(i + 1).map_or(false, |t| t.is("("));
                let n = a.get(i + 1 + par as usize).ok_or(Error(pos, "bad 'defined'".into()))?;
                let d = self.is_defined(&n.s);
                v.push(Tok { t: T::Num, s: if d { "1" } else { "0" }.into(), ..a[i].clone() });
                i += 2 + 2 * par as usize;
            } else {
                v.push(a[i].clone());
                i += 1;
            }
        }
        let v = self.expand(v)?;
        let mut c = Cond { t: &v, i: 0, pos };
        let r = c.ternary()?;
        if c.i != v.len() {
            return Err(Error(pos, "extra text in #if expression".into()));
        }
        Ok(r.0 != 0)
    }
}

/// `#if` expression evaluator; values are (bits, unsigned).
struct Cond<'a> {
    t: &'a [Tok],
    i: usize,
    pos: Pos,
}

impl Cond<'_> {
    fn eat(&mut self, s: &str) -> bool {
        let r = self.t.get(self.i).map_or(false, |t| t.is(s));
        self.i += r as usize;
        r
    }
    fn err<X>(&self, m: &str) -> R<X> {
        Err(Error(self.pos, format!("{m} in #if expression")))
    }
    fn ternary(&mut self) -> R<(i64, bool)> {
        let c = self.bin(0)?;
        if self.eat("?") {
            let a = self.ternary()?;
            if !self.eat(":") {
                return self.err("missing ':'");
            }
            let b = self.ternary()?;
            return Ok(if c.0 != 0 { a } else { b });
        }
        Ok(c)
    }
    fn bin(&mut self, lvl: usize) -> R<(i64, bool)> {
        const L: [&[&str]; 10] = [
            &["||"], &["&&"], &["|"], &["^"], &["&"], &["==", "!="], &["<=", ">=", "<", ">"], &["<<", ">>"], &["+", "-"],
            &["*", "/", "%"],
        ];
        if lvl == L.len() {
            return self.unary();
        }
        let mut a = self.bin(lvl + 1)?;
        while let Some(op) = L[lvl].iter().find(|o| self.t.get(self.i).map_or(false, |t| t.is(o))) {
            self.i += 1;
            let b = self.bin(lvl + 1)?;
            let u = a.1 || b.1;
            let (x, y) = (a.0, b.0);
            let cmp = if u { (x as u64).cmp(&(y as u64)) } else { x.cmp(&y) };
            let t = |b: bool| (b as i64, false);
            a = match *op {
                "||" => t(x != 0 || y != 0),
                "&&" => t(x != 0 && y != 0),
                "|" => (x | y, u),
                "^" => (x ^ y, u),
                "&" => (x & y, u),
                "==" => t(x == y),
                "!=" => t(x != y),
                "<=" => t(cmp.is_le()),
                ">=" => t(cmp.is_ge()),
                "<" => t(cmp.is_lt()),
                ">" => t(cmp.is_gt()),
                "<<" => (x.wrapping_shl(y as u32), a.1),
                ">>" => (if a.1 { (x as u64).wrapping_shr(y as u32) as i64 } else { x.wrapping_shr(y as u32) }, a.1),
                "+" => (x.wrapping_add(y), u),
                "-" => (x.wrapping_sub(y), u),
                "*" => (x.wrapping_mul(y), u),
                // the operand may be in an unevaluated part: 0 instead of an error
                _ if y == 0 => (0, u),
                "/" => (if u { (x as u64 / y as u64) as i64 } else { x.wrapping_div(y) }, u),
                _ => (if u { (x as u64 % y as u64) as i64 } else { x.wrapping_rem(y) }, u),
            };
        }
        Ok(a)
    }
    fn unary(&mut self) -> R<(i64, bool)> {
        if self.eat("!") {
            return Ok(((self.unary()?.0 == 0) as i64, false));
        }
        if self.eat("-") {
            let v = self.unary()?;
            return Ok((v.0.wrapping_neg(), v.1));
        }
        if self.eat("+") {
            return self.unary();
        }
        if self.eat("~") {
            let v = self.unary()?;
            return Ok((!v.0, v.1));
        }
        if self.eat("(") {
            let v = self.ternary()?;
            if !self.eat(")") {
                return self.err("missing ')'");
            }
            return Ok(v);
        }
        let Some(t) = self.t.get(self.i) else { return self.err("missing operand") };
        self.i += 1;
        match t.t {
            T::Num => match int_lit(&t.s) {
                Some(l) => Ok((l.val as i64, l.uns)),
                None => self.err("bad number"),
            },
            T::Chr => char_lit(&t.s).map(|v| (v, false)).ok_or(Error(self.pos, "bad character constant".into())),
            T::Id => Ok((0, false)),
            _ => self.err("unexpected token"),
        }
    }
}

pub struct IntLit {
    pub val: u64,
    pub uns: bool,
    /// number of `l` suffixes
    pub long: u8,
    pub decimal: bool,
}

pub fn int_lit(s: &str) -> Option<IntLit> {
    let l = s.to_ascii_lowercase();
    let b = l.trim_end_matches(|c| c == 'u' || c == 'l');
    let suf = &l[b.len()..];
    let long = suf.matches('l').count() as u8;
    let us = suf.matches('u').count();
    if us > 1 || long > 2 {
        return None;
    }
    let (d, r) = if let Some(h) = b.strip_prefix("0x") {
        (h, 16)
    } else if let Some(h) = b.strip_prefix("0b") {
        (h, 2)
    } else if b.len() > 1 && b.starts_with('0') {
        (&b[1..], 8)
    } else {
        (b, 10)
    };
    Some(IntLit { val: u64::from_str_radix(d, r).ok()?, uns: us > 0, long, decimal: r == 10 })
}

/// Characters of a string or character literal, one 16-bit unit per character.
pub fn unescape(s: &str) -> Option<Vec<u16>> {
    let s = s.strip_prefix('L').unwrap_or(s);
    let b = &s.as_bytes()[1..s.len() - 1];
    let mut o = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' {
            o.push(b[i] as u16);
            i += 1;
            continue;
        }
        i += 1;
        let c = *b.get(i)?;
        i += 1;
        o.push(match c {
            b'n' => 10,
            b't' => 9,
            b'r' => 13,
            b'a' => 7,
            b'b' => 8,
            b'f' => 12,
            b'v' => 11,
            b'e' => 27,
            b'x' => {
                let mut v = 0u32;
                while let Some(d) = b.get(i).and_then(|c| (*c as char).to_digit(16)) {
                    v = v << 4 | d;
                    i += 1;
                }
                v as u16
            }
            b'0'..=b'7' => {
                let mut v = (c - b'0') as u16;
                for _ in 0..2 {
                    match b.get(i) {
                        Some(d @ b'0'..=b'7') => v = v << 3 | (d - b'0') as u16,
                        _ => break,
                    }
                    i += 1;
                }
                v
            }
            o => o as u16,
        });
    }
    Some(o)
}

pub fn char_lit(s: &str) -> Option<i64> {
    let v = unescape(s)?;
    // several characters: the last one wins, there is only room for one in an int
    v.last().map(|c| *c as i16 as i64)
}

fn date(secs: u64) -> (String, String) {
    let (days, s) = ((secs / 86400) as i64, secs % 86400);
    // civil calendar from days since 1970-01-01
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    let mn = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][m as usize - 1];
    (format!("{mn} {d:2} {y}"), format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60))
}

/// Text form of a token stream (`-E`).
pub fn print(files: &[String], ts: &[Tok]) -> String {
    let mut o = String::new();
    let mut last = Pos { file: u16::MAX, line: 0 };
    for t in ts {
        if t.t == T::Eof {
            break;
        }
        if t.pos.file != last.file || t.pos.line < last.line || t.pos.line > last.line + 8 {
            o += &format!("\n#line {} \"{}\"\n", t.pos.line, files[t.pos.file as usize]);
        } else {
            for _ in last.line..t.pos.line {
                o.push('\n');
            }
        }
        if t.pos == last && t.t != T::Pragma {
            o.push(' ');
        }
        last = t.pos;
        if t.t == T::Pragma {
            o += &format!("\n#pragma {}\n", t.s);
        } else {
            o += &t.s;
        }
    }
    o.push('\n');
    o
}
