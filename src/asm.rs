//! Two-pass assembler with branch relaxation. Accepts TI mnemonic syntax.
use crate::coff::{self, rel, Object, Reloc, Section, Symbol};
use crate::expr::{fold, is_id, is_id_start, lex, Expr, LTok, P};
use crate::isa::{smem_to_xmem, Kind, Qual};
use crate::operand::{match_insn, Matched, Mem, MemA, Modes, Val};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[derive(Default, Clone)]
pub struct Options {
    pub include: Vec<PathBuf>,
    pub defines: Vec<(String, String)>,
    pub listing: bool,
    /// keep `$C$..`/local labels in the symbol table
    pub keep_locals: bool,
}

pub struct Output {
    pub object: Object,
    pub listing: String,
    pub warnings: Vec<String>,
}

#[derive(Clone)]
struct Line {
    file: Rc<str>,
    no: usize,
    text: String,
    /// macro expansion / loop nesting id, used for `name?` labels
    scope: u32,
}

/// Physical encoding form of an instruction or pair, instructions in memory order.
#[derive(Clone, Debug)]
enum Form {
    Single,
    /// second one carries E=1
    Pair,
    /// `8h` memory instruction + AADD/AMOV/ASUB
    PackMod,
    /// `8h` two memory instructions
    PackXY,
}
#[derive(Clone, Debug)]
struct Alt {
    form: Form,
    m: Vec<Matched>,
    size: usize,
}

enum Fk {
    Bytes(Vec<u8>),
    Field(Vec<(Expr, u32)>),
    Insn { alts: Vec<Alt>, cur: usize },
    Align(u32),
    Space(u32),
}
struct Frag {
    k: Fk,
    line: usize,
    off: u32,
}

struct Sect {
    name: String,
    frags: Vec<Frag>,
    uninit: bool,
    code: bool,
    align: u32,
    clink: bool,
    vector: bool,
    size: u32,
}

impl Sect {
    /// The first instruction or vector makes this a code section. The operand of `.align` counts bytes
    /// there and words in data sections; one that came earlier was taken for the latter.
    fn make_code(&mut self) {
        if !self.code && self.frags.iter().all(|f| matches!(f.k, Fk::Align(_))) {
            for f in &mut self.frags {
                if let Fk::Align(n) = &mut f.k {
                    *n = (*n / 2).max(1);
                }
            }
            self.align = (self.align / 2).max(1);
        }
        self.code = true;
    }
}

#[derive(Clone)]
enum Def {
    Label(usize, usize),
    Set(Expr),
}

#[derive(Clone, Debug, PartialEq)]
enum V {
    Abs(i64),
    /// section index + natural-unit offset
    Sect(usize, i64),
    Ext(String, i64),
    Complex,
}

pub struct Asm {
    opt: Options,
    sects: Vec<Sect>,
    cur: usize,
    defs: HashMap<String, Def>,
    order: Vec<String>,
    globals: HashSet<String>,
    refs: Vec<String>,
    subst: HashMap<String, String>,
    macros: HashMap<String, (Vec<String>, Vec<Line>)>,
    lines: Vec<(Rc<str>, usize, String)>,
    modes: Modes,
    dp: Option<Expr>,
    pend: Option<(Vec<Vec<LTok>>, usize)>,
    errors: Vec<String>,
    warnings: Vec<String>,
    block: u32,
    scopes: u32,
    stop: bool,
    depth: usize,
    repeat: Vec<String>,
    base: PathBuf,
}

fn split_args(s: &str) -> Vec<String> {
    let mut v = vec![];
    let (mut d, mut q) = (0, 0u8);
    let mut cur = String::new();
    for c in s.bytes() {
        if q != 0 {
            if c == q {
                q = 0
            }
        } else {
            match c {
                b'"' | b'\'' => q = c,
                b'(' => d += 1,
                b')' => d -= 1,
                b',' if d == 0 => {
                    v.push(cur.trim().to_string());
                    cur.clear();
                    continue;
                }
                _ => {}
            }
        }
        cur.push(c as char);
    }
    if !cur.trim().is_empty() || !v.is_empty() {
        v.push(cur.trim().to_string());
    }
    v
}

fn strip_comment(s: &str) -> &str {
    let mut q = 0u8;
    for (i, c) in s.bytes().enumerate() {
        if q != 0 {
            if c == q {
                q = 0
            }
        } else if c == b'"' || c == b'\'' {
            q = c
        } else if c == b';' {
            return &s[..i];
        }
    }
    s
}

pub fn assemble_file(path: &Path, opt: Options) -> Result<Output, Vec<String>> {
    let b = std::fs::read(path).map_err(|e| vec![format!("{}: {e}", path.display())])?;
    let src: String = String::from_utf8(b).unwrap_or_else(|e| e.into_bytes().iter().map(|c| *c as char).collect());
    let mut a = Asm::new(opt);
    a.base = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    a.run(&path.display().to_string(), &src)
}

pub fn assemble_str(name: &str, src: &str, opt: Options) -> Result<Output, Vec<String>> {
    Asm::new(opt).run(name, src)
}

impl Asm {
    fn new(opt: Options) -> Asm {
        let mut a = Asm {
            opt,
            sects: vec![],
            cur: 0,
            defs: HashMap::new(),
            order: vec![],
            globals: HashSet::new(),
            refs: vec![],
            subst: HashMap::new(),
            macros: HashMap::new(),
            lines: vec![],
            modes: Modes { cpl: false, arms: false },
            dp: None,
            pend: None,
            errors: vec![],
            warnings: vec![],
            block: 0,
            scopes: 0,
            stop: false,
            depth: 0,
            repeat: vec![],
            base: PathBuf::new(),
        };
        a.section(".text", false);
        a.sects[0].code = true;
        a.section(".data", false);
        a.section(".bss", true);
        a.cur = 0;
        for (n, v) in a.opt.defines.clone() {
            match lex(&v).ok().and_then(|t| P::new(&t).expr()) {
                Some(e) => {
                    a.defs.insert(n, Def::Set(e));
                }
                None => {
                    a.subst.insert(n, v);
                }
            }
        }
        a
    }

    fn section(&mut self, name: &str, uninit: bool) -> usize {
        if let Some(i) = self.sects.iter().position(|s| s.name == name) {
            return i;
        }
        self.sects.push(Sect { name: name.into(), frags: vec![], uninit, code: name.starts_with(".text"), align: 1, clink: false, vector: false, size: 0 });
        self.sects.len() - 1
    }

    fn err(&mut self, line: usize, m: impl std::fmt::Display) {
        let (f, n, _) = &self.lines[line];
        self.errors.push(format!("{f}:{n}: error: {m}"));
    }
    fn warn(&mut self, line: usize, m: impl std::fmt::Display) {
        let (f, n, _) = &self.lines[line];
        self.warnings.push(format!("{f}:{n}: warning: {m}"));
    }

    fn run(mut self, name: &str, src: &str) -> Result<Output, Vec<String>> {
        let l = to_lines(name, src);
        self.exec(l);
        self.flush();
        if !self.repeat.is_empty() {
            self.errors.push(format!("{name}: error: unterminated repeat block"));
        }
        if self.errors.is_empty() {
            self.layout();
        }
        if !self.errors.is_empty() {
            return Err(self.errors);
        }
        self.emit()
    }

    // ---- source processing ----

    fn exec(&mut self, lines: Vec<Line>) {
        if self.depth > 64 {
            if let Some(l) = lines.first() {
                self.errors.push(format!("{}:{}: error: macro/include nesting too deep", l.file, l.no));
            }
            return;
        }
        self.depth += 1;
        let mut q: VecDeque<Line> = lines.into();
        while let Some(l) = q.pop_front() {
            if self.stop {
                break;
            }
            self.line(l, &mut q);
        }
        self.depth -= 1;
    }

    /// Collect lines up to the matching end directive. Returns (body, terminator found).
    fn body(q: &mut VecDeque<Line>, open: &[&str], close: &str) -> (Vec<Line>, bool) {
        let mut d = 0;
        let mut v = vec![];
        while let Some(l) = q.pop_front() {
            let w = directive_of(&l.text);
            if open.contains(&w.as_str()) {
                d += 1;
            } else if w == close {
                if d == 0 {
                    return (v, true);
                }
                d -= 1;
            }
            v.push(l);
        }
        (v, false)
    }

    fn expand(&self, s: &str) -> String {
        if self.subst.is_empty() {
            return s.to_string();
        }
        self.expand_d(s, 0)
    }
    fn expand_d(&self, s: &str, d: u32) -> String {
        let b = s.as_bytes();
        let mut o = String::new();
        let mut i = 0;
        let mut q = 0u8;
        while i < b.len() {
            let c = b[i];
            // ":sym:" forces substitution, even inside strings
            if c == b':' {
                let n = b[i + 1..].iter().take_while(|c| is_id(**c)).count();
                if n > 0 && b.get(i + 1 + n) == Some(&b':') {
                    if let Some(v) = self.subst.get(&s[i + 1..i + 1 + n]) {
                        o.push_str(v);
                        i += n + 2;
                        continue;
                    }
                }
            }
            if q != 0 {
                if c == q {
                    q = 0
                }
            } else if c == b'"' || c == b'\'' {
                q = c
            } else if is_id_start(c) {
                let n = b[i..].iter().take_while(|c| is_id(**c)).count();
                let w = &s[i..i + n];
                match self.subst.get(w) {
                    Some(v) if d < 10 => {
                        if v == w {
                            o.push_str(v)
                        } else {
                            o.push_str(&self.expand_d(v, d + 1))
                        }
                    }
                    _ => o.push_str(w),
                }
                i += n;
                continue;
            } else if c.is_ascii_digit() {
                let n = b[i..].iter().take_while(|c| is_id(**c)).count();
                o.push_str(&s[i..i + n]);
                i += n;
                continue;
            }
            let ch = s[i..].chars().next().unwrap();
            o.push(ch);
            i += ch.len_utf8();
        }
        o
    }

    fn local(&self, l: &str, scope: u32) -> String {
        if l.len() > 1 && l.starts_with('$') && l[1..].bytes().all(|c| c.is_ascii_digit()) {
            return format!("{l}#{}", self.block);
        }
        if let Some(n) = l.strip_suffix('?') {
            return format!("{n}#{}#{scope}", self.block);
        }
        l.to_string()
    }

    fn fix_locals(&self, t: &mut [LTok], scope: u32) {
        for x in t {
            if let LTok::Id(s) = x {
                *s = self.local(s, scope);
            }
        }
    }

    fn define(&mut self, name: &str, d: Def, line: usize) {
        if let Some(old) = self.defs.get(name) {
            let same = matches!((old, &d), (Def::Set(a), Def::Set(b)) if a == b);
            if !same {
                self.err(line, format!("symbol '{name}' redefined"));
            }
            return;
        }
        self.order.push(name.to_string());
        self.defs.insert(name.to_string(), d);
    }

    fn label_here(&mut self, name: &str, line: usize) {
        self.flush();
        let s = self.cur;
        let f = self.sects[s].frags.len();
        self.define(name, Def::Label(s, f), line);
    }

    fn push(&mut self, k: Fk, line: usize) {
        self.flush();
        let s = &mut self.sects[self.cur];
        if s.uninit && !matches!(k, Fk::Space(_) | Fk::Align(_)) {
            self.err(line, "initialized data in an uninitialized section");
            return;
        }
        s.frags.push(Frag { k, line, off: 0 });
    }

    fn line(&mut self, l: Line, q: &mut VecDeque<Line>) {
        let idx = self.lines.len();
        self.lines.push((l.file.clone(), l.no, l.text.clone()));
        if l.text.starts_with('*') {
            return;
        }
        let raw = strip_comment(&l.text).trim_end().to_string();
        if raw.trim().is_empty() {
            return;
        }
        // directives whose operands must not be substituted
        let w0 = directive_of(&raw);
        let text = if matches!(w0.as_str(), ".macro" | ".asg" | ".eval") { raw } else { self.expand(&raw) };
        let mut rest = text.as_str();
        let mut label = None;
        let first = rest.as_bytes()[0];
        if first != b' ' && first != b'\t' && is_id_start(first) {
            let n = rest.bytes().take_while(|c| is_id(*c)).count();
            // a directive or a parallel bar in column one is not a label
            if !(first == b'.' && is_directive(&rest[..n].to_ascii_lowercase())) || rest.as_bytes().get(n) == Some(&b':') {
                label = Some(rest[..n].to_string());
                rest = rest[n..].strip_prefix(':').unwrap_or(&rest[n..]);
            }
        } else {
            let t = rest.trim_start();
            let n = t.bytes().take_while(|c| is_id(*c)).count();
            if n > 0 && t.as_bytes().get(n) == Some(&b':') && t.as_bytes().get(n + 1) != Some(&b':') {
                label = Some(t[..n].to_string());
                rest = &t[n + 1..];
            }
        }
        let rest = rest.trim();
        let label = label.map(|x| self.local(&x, l.scope));
        let n = rest.bytes().take_while(|c| is_id(*c)).count();
        let word = &rest[..n];
        let args = rest[n..].trim();
        if word.starts_with('.') && is_directive(&word.to_ascii_lowercase()) {
            self.directive(&word.to_ascii_lowercase(), args, label, idx, &l, q);
            return;
        }
        if let Some(x) = &label {
            self.label_here(x, idx);
        }
        if rest.is_empty() {
            return;
        }
        if let Some((params, body)) = self.macros.get(word).cloned() {
            self.call_macro(&params, body, args);
            return;
        }
        if rest == "}" {
            self.flush();
            match self.repeat.pop() {
                Some(x) => self.label_here(&x, idx),
                None => self.err(idx, "unmatched '}'"),
            }
            return;
        }
        self.insn(rest, idx, l.scope);
    }

    fn call_macro(&mut self, params: &[String], body: Vec<Line>, args: &str) {
        self.flush();
        let a = split_args(args);
        let mut saved = vec![];
        for (i, p) in params.iter().enumerate() {
            let v = if i + 1 == params.len() && a.len() > params.len() { a[i..].join(",") } else { a.get(i).cloned().unwrap_or_default() };
            let v = v.strip_prefix('"').and_then(|x| x.strip_suffix('"')).map(|x| x.to_string()).unwrap_or(v);
            saved.push((p.clone(), self.subst.insert(p.clone(), v)));
        }
        self.scopes += 1;
        let sc = self.scopes;
        let b = body.into_iter().map(|mut l| {
            l.scope = sc;
            l
        });
        self.exec(b.collect());
        self.flush();
        for (p, v) in saved {
            match v {
                Some(v) => self.subst.insert(p, v),
                None => self.subst.remove(&p),
            };
        }
    }

    fn insn(&mut self, rest: &str, idx: usize, scope: u32) {
        let mut t = match lex(rest) {
            Ok(t) => t,
            Err(e) => return self.err(idx, e),
        };
        self.fix_locals(&mut t, scope);
        // split at top-level "||"
        let mut parts: Vec<Vec<LTok>> = vec![vec![]];
        let mut d = 0;
        for x in t {
            match &x {
                LTok::Sym("(") => d += 1,
                LTok::Sym(")") => d -= 1,
                LTok::Sym("||") if d == 0 => {
                    parts.push(vec![]);
                    continue;
                }
                _ => {}
            }
            parts.last_mut().unwrap().push(x);
        }
        let joined = parts[0].is_empty() && parts.len() > 1;
        if joined {
            parts.remove(0);
        } else if matches!(parts[0].first(), Some(LTok::Sym("::"))) {
            // second half of a dual instruction on its own line
            match &mut self.pend {
                Some((p, _)) => p.last_mut().unwrap().extend(parts.remove(0)),
                None => return self.err(idx, "'::' without a preceding instruction"),
            }
            if let Some((p, _)) = &mut self.pend {
                p.extend(parts);
            }
            return;
        } else {
            self.flush();
        }
        for p in parts {
            // block-structured repeats
            if let [LTok::Id(k), LTok::Sym("{")] = &p[..] {
                let m = match k.to_ascii_lowercase().as_str() {
                    "localrepeat" => "RPTBLOCAL",
                    "blockrepeat" => "RPTB",
                    _ => return self.err(idx, "unexpected '{'"),
                };
                self.scopes += 1;
                let lab = format!("$rep#{}", self.scopes);
                let e = lex(&format!("{m} X-1")).unwrap();
                let e = e.into_iter().map(|x| if x == LTok::Id("X".into()) { LTok::Id(lab.clone()) } else { x }).collect();
                self.add_part(e, idx, joined);
                self.repeat.push(lab);
                continue;
            }
            self.add_part(p, idx, joined);
        }
    }

    fn add_part(&mut self, p: Vec<LTok>, idx: usize, join: bool) {
        // qualifier written as a parallel instruction: "|| mmap()", "|| port()", "|| .LR"
        if let Some(LTok::Id(w)) = p.first() {
            let u = w.to_ascii_uppercase();
            if matches!(u.as_str(), "MMAP" | "READPORT" | "WRITEPORT" | ".LR" | ".CR" | "LINEAR" | "CIRCULAR") {
                if let Some((v, _)) = &mut self.pend {
                    v.push(p);
                    return;
                }
            }
        }
        match &mut self.pend {
            Some((v, at)) if join || *at == idx => v.push(p),
            _ => {
                if join {
                    self.err(idx, "'||' without a preceding instruction");
                }
                self.pend = Some((vec![p], idx));
            }
        }
    }

    /// Finish the pending instruction (pair).
    fn flush(&mut self) {
        let Some((parts, idx)) = self.pend.take() else { return };
        let mut ms: Vec<Vec<Matched>> = vec![];
        for p in &parts {
            if let Some(LTok::Id(w)) = p.first() {
                let q = match w.to_ascii_uppercase().as_str() {
                    "MMAP" => Some(Qual::Mmap),
                    "READPORT" => Some(Qual::PortRead),
                    "WRITEPORT" => Some(Qual::PortWrite),
                    ".LR" | "LINEAR" => Some(Qual::Linear),
                    ".CR" | "CIRCULAR" => Some(Qual::Circular),
                    _ => None,
                };
                if let (Some(q), Some(l)) = (q, ms.last_mut()) {
                    for m in l.iter_mut() {
                        if !m.vals.iter().any(|v| matches!(v.1, Val::Mem(_))) {
                            // dual-memory instructions have no Smem field to carry the qualifier
                            m.vals.push((b'Q', Val::Mem(Mem { a: MemA::Mode(0), qual: q })));
                        }
                        for v in &mut m.vals {
                            if let Val::Mem(x) = &mut v.1 {
                                x.qual = q;
                                if let MemA::Dma(e) = &x.a {
                                    x.a = MemA::Mmr(e.clone());
                                }
                            }
                        }
                    }
                    continue;
                }
            }
            let m = match_insn(p, self.modes);
            if m.is_empty() {
                let known = matches!(p.first(), Some(LTok::Id(n)) if crate::isa::isa().by_name.contains_key(&n.to_ascii_uppercase()));
                let n = if let Some(LTok::Id(n)) = p.first() { n.clone() } else { "?".into() };
                let alt = |cpl, arms| known && !match_insn(p, Modes { cpl, arms }).is_empty();
                let hint = if alt(true, self.modes.arms) {
                    " (needs .cpl_on)"
                } else if alt(true, true) || alt(false, true) {
                    " (needs .arms_on)"
                } else if alt(false, false) || alt(false, self.modes.arms) {
                    " (needs .cpl_off / .arms_off)"
                } else {
                    ""
                };
                self.err(idx, if known { format!("invalid operands for '{n}'{hint}") } else { format!("unknown instruction '{n}'") });
                return;
            }
            ms.push(m);
        }
        let mut alts = vec![];
        match &ms[..] {
            [a] => {
                for m in a {
                    // 9E/9F forms of XCC are for parallel use only
                    if matches!(m.e().first_byte, 0x9e | 0x9f) {
                        continue;
                    }
                    alts.push(Alt { form: Form::Single, size: m.len(), m: vec![m.clone()] });
                }
            }
            [a, b] => {
                for x in a {
                    for y in b {
                        if let Some(p) = pair(x, y) {
                            alts.push(p);
                        }
                    }
                }
            }
            _ => return self.err(idx, "more than two instructions in parallel"),
        }
        if alts.is_empty() {
            return self.err(idx, "instructions cannot be executed in parallel");
        }
        alts.sort_by_key(|a| a.size);
        let s = &mut self.sects[self.cur];
        if s.uninit {
            return self.err(idx, "instruction in an uninitialized section");
        }
        s.make_code();
        s.frags.push(Frag { k: Fk::Insn { alts, cur: 0 }, line: idx, off: 0 });
    }

    // ---- directives ----

    fn parse_expr(&mut self, s: &str, line: usize, scope: u32) -> Option<Expr> {
        let t = lex(s).map(|mut t| {
            self.fix_locals(&mut t, scope);
            t
        });
        match t {
            Ok(t) => {
                let mut p = P::new(&t);
                p.sym("#");
                if let Some(e) = p.expr() {
                    if p.done() {
                        return Some(e);
                    }
                }
                self.err(line, format!("invalid expression '{s}'"));
            }
            Err(e) => self.err(line, e),
        }
        None
    }

    /// Absolute value known during the first pass.
    fn early(&self, e: &Expr) -> Option<i64> {
        self.early_d(e, 0)
    }
    fn early_d(&self, e: &Expr, d: u32) -> Option<i64> {
        if d > 50 {
            return None;
        }
        e.eval(&|s| match self.defs.get(s) {
            Some(Def::Set(x)) => self.early_d(x, d + 1),
            _ => None,
        })
    }
    fn const_arg(&mut self, s: &str, line: usize, scope: u32) -> i64 {
        let Some(e) = self.parse_expr(s, line, scope) else { return 0 };
        match self.early(&e) {
            Some(v) => v,
            None => {
                self.err(line, format!("'{s}' is not a defined constant"));
                0
            }
        }
    }

    fn cond(&mut self, s: &str, line: usize, scope: u32) -> bool {
        // string comparison: "a" = "b"
        if let Some(i) = s.find('=') {
            let (a, b) = (s[..i].trim_end_matches('!').trim(), s[i..].trim_start_matches('=').trim());
            if a.starts_with('"') || b.starts_with('"') {
                let eq = a.trim_matches('"') == b.trim_matches('"');
                return eq != s[..i].ends_with('!');
            }
        }
        if let Some(a) = s.trim().strip_prefix("$isdefed(").and_then(|x| x.strip_suffix(')')) {
            let a = a.trim().trim_matches('"');
            return self.defs.contains_key(a) || self.subst.contains_key(a);
        }
        self.const_arg(s, line, scope) != 0
    }

    fn directive(&mut self, w: &str, args: &str, label: Option<String>, idx: usize, l: &Line, q: &mut VecDeque<Line>) {
        let sc = l.scope;
        let takes_label = matches!(w, ".set" | ".equ" | ".macro" | ".usect" | ".align" | ".even" | ".sect" | ".asect");
        if !takes_label {
            if let Some(x) = &label {
                // data labels refer to the aligned position
                if matches!(w, ".long" | ".int32" | ".float" | ".ulong" | ".double" | ".ldouble" | ".word" | ".int" | ".uint" | ".uword" | ".half" | ".short") {
                    self.data_align(w, idx);
                }
                if !matches!(w, ".if" | ".elseif" | ".else" | ".endif" | ".struct" | ".endstruct") {
                    self.label_here(x, idx);
                }
            }
        }
        match w {
            ".text" | ".data" => {
                self.flush();
                self.cur = self.section(w, false);
            }
            ".sect" => {
                self.flush();
                let a = split_args(args);
                let n = a.first().map(|x| x.trim_matches('"').to_string()).unwrap_or_default();
                if n.is_empty() {
                    return self.err(idx, ".sect needs a section name");
                }
                self.cur = self.section(&n, false);
                if let Some(x) = label {
                    self.label_here(&x, idx);
                }
            }
            ".usect" => {
                self.flush();
                let a = split_args(args);
                if a.len() < 2 {
                    return self.err(idx, ".usect needs a section name and a size");
                }
                let n = a[0].trim_matches('"').to_string();
                let s = self.section(&n, true);
                if !self.sects[s].uninit {
                    return self.err(idx, format!("section '{n}' already contains initialized data"));
                }
                self.reserve(s, label, &a[1..], idx, sc);
            }
            ".bss" => {
                self.flush();
                let a = split_args(args);
                if a.len() < 2 {
                    return self.err(idx, ".bss needs a symbol and a size");
                }
                let s = self.section(".bss", true);
                let n = self.local(&a[0], sc);
                self.reserve(s, Some(n), &a[1..], idx, sc);
            }
            ".global" | ".globl" | ".def" | ".ref" => {
                for a in split_args(args) {
                    self.globals.insert(a.clone());
                    if !self.refs.contains(&a) {
                        self.refs.push(a);
                    }
                }
            }
            ".set" | ".equ" => {
                let Some(n) = label else { return self.err(idx, ".set needs a label") };
                self.flush();
                if let Some(e) = self.parse_expr(args, idx, sc) {
                    let e = match self.early(&e) {
                        Some(v) => Expr::Num(v),
                        None => self.pin_here(e),
                    };
                    self.define(&n, Def::Set(e), idx);
                }
            }
            ".asg" => {
                let a = split_args(args);
                if a.len() != 2 {
                    return self.err(idx, ".asg needs a string and a symbol");
                }
                let v = self.expand(a[0].strip_prefix('"').and_then(|x| x.strip_suffix('"')).unwrap_or(&a[0]));
                self.subst.insert(a[1].clone(), v);
            }
            ".eval" => {
                let a = split_args(args);
                if a.len() != 2 {
                    return self.err(idx, ".eval needs an expression and a symbol");
                }
                let e = self.expand(&a[0]);
                let v = self.const_arg(&e, idx, sc);
                self.subst.insert(a[1].clone(), v.to_string());
            }
            ".word" | ".uword" | ".int" | ".uint" | ".half" | ".uhalf" | ".short" | ".ushort" | ".byte" | ".ubyte" | ".char" | ".uchar"
            | ".string" | ".long" | ".ulong" | ".xlong" | ".cstring" => self.data(w, args, idx, sc),
            ".pstring" => {
                let mut o = vec![];
                for a in split_args(args) {
                    if let Ok(t) = lex(&a) {
                        match &t[..] {
                            [LTok::Str(s)] => o.extend(s.chars().map(|c| c as u8)),
                            [LTok::Num(n)] => o.push(*n as u8),
                            _ => return self.err(idx, "invalid .pstring operand"),
                        }
                        if o.len() % 2 == 1 {
                            o.push(0);
                        }
                    }
                }
                self.push(Fk::Bytes(o), idx);
            }
            ".float" | ".xfloat" | ".double" | ".ldouble" => {
                if w != ".xfloat" {
                    self.data_align(w, idx);
                }
                for a in split_args(args) {
                    let Some(e) = self.parse_expr(&a, idx, sc) else { return };
                    let f = match e {
                        Expr::Flt(f) => f,
                        e => match self.early(&e) {
                            Some(v) => v as f64,
                            None => return self.err(idx, "invalid floating-point constant"),
                        },
                    };
                    let b = if matches!(w, ".float" | ".xfloat") { (f as f32).to_be_bytes().to_vec() } else { f.to_be_bytes().to_vec() };
                    self.push(Fk::Bytes(b), idx);
                }
            }
            ".field" => {
                let a = split_args(args);
                let n = if a.len() > 1 { self.const_arg(&a[1], idx, sc) } else { 16 };
                if !(1..=32).contains(&n) {
                    return self.err(idx, "field size must be 1..32");
                }
                let Some(e) = a.first().and_then(|a| self.parse_expr(a, idx, sc)) else { return };
                self.flush();
                let s = &mut self.sects[self.cur];
                // continue packing into the previous .field when it still has room
                if let Some(Frag { k: Fk::Field(v), .. }) = s.frags.last_mut() {
                    let used: u32 = v.iter().map(|x| x.1).sum::<u32>() % 16;
                    if used != 0 && used + n as u32 <= 16 && label.is_none() {
                        v.push((e, n as u32));
                        return;
                    }
                }
                self.push(Fk::Field(vec![(e, n as u32)]), idx);
            }
            ".space" | ".bes" => {
                // the size is in bits; whole words in data sections, whole bytes in code
                let n = self.const_arg(args, idx, sc).max(0) as u32;
                let bytes = if self.sects[self.cur].code { n.div_ceil(8) } else { n.div_ceil(16) * 2 };
                self.push(Fk::Space(bytes), idx);
            }
            ".align" | ".even" => {
                self.flush();
                let code = self.sects[self.cur].code;
                let n = if w == ".even" {
                    2
                } else if args.is_empty() {
                    128
                } else {
                    self.const_arg(args, idx, sc)
                };
                if n <= 0 || n & (n - 1) != 0 {
                    return self.err(idx, "alignment must be a power of two");
                }
                let n = n as u32 * if code { 1 } else { 2 };
                let s = &mut self.sects[self.cur];
                s.align = s.align.max(n);
                self.push(Fk::Align(n), idx);
                if let Some(x) = label {
                    self.label_here(&x, idx);
                }
            }
            ".ivec" => {
                let a = split_args(args);
                self.flush();
                let s = &mut self.sects[self.cur];
                s.vector = true;
                s.make_code();
                s.align = s.align.max(256);
                let mode = match a.get(1).map(|x| x.to_ascii_uppercase()).as_deref() {
                    None | Some("C54X_STK") => 0xea,
                    Some("USE_RETA") => 0xca,
                    Some("NO_RETA") => 0xda,
                    Some(m) => return self.err(idx, format!("unknown stack mode '{m}'")),
                };
                let e = match a.first().filter(|x| !x.is_empty()) {
                    Some(x) => match self.parse_expr(x, idx, sc) {
                        Some(e) => e,
                        None => return,
                    },
                    None => Expr::Num(0),
                };
                self.push(Fk::Field(vec![(Expr::Num(mode), 8), (e, 24)]), idx);
                self.push(Fk::Bytes(vec![0x5e, 0x80, 0x5f, 0x80]), idx);
            }
            ".if" => {
                self.flush();
                // split the block into branches
                let (body, ok) = Self::body(q, &[".if"], ".endif");
                if !ok {
                    return self.err(idx, ".if without .endif");
                }
                let mut d = 0;
                let mut branches: Vec<(Option<String>, Vec<Line>)> = vec![(Some(args.to_string()), vec![])];
                for x in body {
                    let w = directive_of(&x.text);
                    match w.as_str() {
                        ".if" => d += 1,
                        ".endif" => d -= 1,
                        ".elseif" if d == 0 => {
                            let t = strip_comment(&x.text).trim();
                            branches.push((Some(t[7..].trim().to_string()), vec![]));
                            continue;
                        }
                        ".else" if d == 0 => {
                            branches.push((None, vec![]));
                            continue;
                        }
                        _ => {}
                    }
                    branches.last_mut().unwrap().1.push(x);
                }
                for (i, (c, b)) in branches.into_iter().enumerate() {
                    let t = match c {
                        None => true,
                        Some(c) => {
                            let c = if i == 0 { c } else { self.expand(&c) };
                            self.cond(&c, idx, sc)
                        }
                    };
                    if t {
                        for x in b.into_iter().rev() {
                            q.push_front(x);
                        }
                        break;
                    }
                }
            }
            ".elseif" | ".else" | ".endif" | ".endloop" | ".endm" => self.err(idx, format!("unmatched {w}")),
            ".loop" => {
                let (body, ok) = Self::body(q, &[".loop"], ".endloop");
                if !ok {
                    return self.err(idx, ".loop without .endloop");
                }
                let n = if args.is_empty() { 1024 } else { self.const_arg(args, idx, sc) };
                'l: for _ in 0..n {
                    let mut chunk = vec![];
                    let mut d = 0;
                    for x in &body {
                        let w = directive_of(&x.text);
                        if w == ".loop" {
                            d += 1
                        } else if w == ".endloop" {
                            d -= 1
                        }
                        if w == ".break" && d == 0 {
                            self.exec(std::mem::take(&mut chunk));
                            let t = strip_comment(&x.text).trim();
                            let c = self.expand(t[6..].trim());
                            if c.is_empty() || self.cond(&c, idx, sc) {
                                break 'l;
                            }
                        } else {
                            chunk.push(x.clone());
                        }
                    }
                    self.exec(chunk);
                    if !self.errors.is_empty() {
                        break;
                    }
                }
            }
            ".macro" => {
                let Some(n) = label else { return self.err(idx, ".macro needs a name in the label field") };
                let (body, ok) = Self::body(q, &[".macro"], ".endm");
                if !ok {
                    return self.err(idx, ".macro without .endm");
                }
                self.macros.insert(n, (split_args(args), body));
            }
            ".include" | ".copy" => {
                self.flush();
                let n = args.trim().trim_matches('"');
                let mut c = vec![self.base.join(n)];
                if let Some(d) = Path::new(&*l.file).parent() {
                    c.push(d.join(n));
                }
                c.extend(self.opt.include.iter().map(|d| d.join(n)));
                match c.iter().find(|p| p.is_file()).and_then(|p| std::fs::read(p).ok().map(|b| (p.clone(), b))) {
                    Some((p, b)) => {
                        let s: String = String::from_utf8(b).unwrap_or_else(|e| e.into_bytes().iter().map(|c| *c as char).collect());
                        self.exec(to_lines(&p.display().to_string(), &s));
                    }
                    None => self.err(idx, format!("cannot open include file '{n}'")),
                }
            }
            ".struct" => {
                let (body, ok) = Self::body(q, &[".struct"], ".endstruct");
                if !ok {
                    return self.err(idx, ".struct without .endstruct");
                }
                let mut off = 0;
                let pre = label.clone().map(|l| l + ".").unwrap_or_default();
                for x in body {
                    let t = strip_comment(&x.text).trim_end().to_string();
                    let (lab, rest) = if t.starts_with([' ', '\t']) { ("", t.trim()) } else { t.split_once([' ', '\t']).unwrap_or((&t, "")) };
                    let (d, a) = rest.trim().split_once([' ', '\t']).unwrap_or((rest.trim(), ""));
                    let n = if a.trim().is_empty() { 1 } else { self.const_arg(a, idx, sc) };
                    let d = d.to_ascii_lowercase();
                    let unit = if matches!(d.as_str(), ".long" | ".float" | ".ulong") { 2 } else { 1 };
                    if unit == 2 {
                        off = (off + 1) & !1;
                    }
                    if !lab.is_empty() {
                        self.define(&format!("{pre}{}", lab.trim_end_matches(':')), Def::Set(Expr::Num(off)), idx);
                    }
                    if !d.is_empty() {
                        off += n * unit;
                    }
                }
                if let Some(l) = label {
                    self.define(&l, Def::Set(Expr::Num(off)), idx);
                }
            }
            ".newblock" => {
                self.flush();
                self.block += 1;
            }
            ".cpl_on" => self.mode(|m| m.cpl = true),
            ".cpl_off" => self.mode(|m| m.cpl = false),
            ".arms_on" => self.mode(|m| m.arms = true),
            ".arms_off" => self.mode(|m| m.arms = false),
            ".c54cm_on" => self.warn(idx, "C54x compatibility mode is not supported; assembling as native C55x"),
            ".dp" => {
                self.flush();
                self.dp = self.parse_expr(args, idx, sc);
            }
            ".clink" => {
                let n = args.trim().trim_matches('"').to_string();
                let s = if n.is_empty() { self.cur } else { self.section(&n, false) };
                self.sects[s].clink = true;
            }
            ".label" => {
                let n = args.trim().to_string();
                self.label_here(&n, idx);
            }
            ".emsg" => self.err(idx, args.trim().trim_matches('"')),
            ".wmsg" => self.warn(idx, args.trim().trim_matches('"')),
            ".end" => {
                self.flush();
                self.stop = true;
            }
            // listing control, debug information and mode hints that do not affect the output
            _ => {}
        }
    }

    fn mode(&mut self, f: impl Fn(&mut Modes)) {
        self.flush();
        f(&mut self.modes);
    }

    /// Replace `$` in a .set expression by a label at the current position.
    fn pin_here(&mut self, e: Expr) -> Expr {
        match e {
            Expr::Here => {
                self.scopes += 1;
                let n = format!("$here#{}", self.scopes);
                let (s, f) = (self.cur, self.sects[self.cur].frags.len());
                self.defs.insert(n.clone(), Def::Label(s, f));
                Expr::Sym(n)
            }
            Expr::Un(o, a) => Expr::Un(o, Box::new(self.pin_here(*a))),
            Expr::Bin(o, a, b) => {
                let a = self.pin_here(*a);
                Expr::Bin(o, Box::new(a), Box::new(self.pin_here(*b)))
            }
            e => e,
        }
    }

    fn reserve(&mut self, s: usize, label: Option<String>, a: &[String], idx: usize, sc: u32) {
        let n = self.const_arg(&a[0], idx, sc).max(0) as u32 * 2;
        let al = match a.get(2) {
            Some(x) if !x.is_empty() => self.const_arg(x, idx, sc).max(1) as u32 * 2,
            _ => 2,
        };
        let sec = &mut self.sects[s];
        sec.align = sec.align.max(al);
        sec.frags.push(Frag { k: Fk::Align(al), line: idx, off: 0 });
        if let Some(l) = label {
            let f = self.sects[s].frags.len();
            self.define(&l, Def::Label(s, f), idx);
        }
        self.sects[s].frags.push(Frag { k: Fk::Space(n), line: idx, off: 0 });
    }

    fn data_align(&mut self, w: &str, idx: usize) {
        self.flush();
        let n = match w {
            ".long" | ".ulong" | ".float" | ".double" | ".ldouble" => 4,
            _ => 2,
        };
        let s = &mut self.sects[self.cur];
        s.align = s.align.max(n);
        s.frags.push(Frag { k: Fk::Align(n), line: idx, off: 0 });
    }

    fn data(&mut self, w: &str, args: &str, idx: usize, sc: u32) {
        let code = self.sects[self.cur].code;
        let bits = match w {
            ".long" | ".ulong" | ".xlong" => 32,
            ".byte" | ".ubyte" | ".char" | ".uchar" | ".string" | ".cstring" if code => 8,
            _ => 16,
        };
        if bits != 8 && w != ".xlong" && !matches!(w, ".string" | ".cstring") {
            self.data_align(w, idx);
        }
        let lit = |c: i64| -> Vec<u8> {
            if bits == 8 {
                vec![c as u8]
            } else if bits == 32 {
                (c as u32).to_be_bytes().to_vec()
            } else {
                (c as u16).to_be_bytes().to_vec()
            }
        };
        let mut o: Vec<u8> = vec![];
        for a in split_args(args) {
            let t = match lex(&a) {
                Ok(t) => t,
                Err(e) => return self.err(idx, e),
            };
            if let [LTok::Str(s)] = &t[..] {
                for c in s.chars() {
                    o.extend(lit(c as i64));
                }
                continue;
            }
            let Some(e) = self.parse_expr(&a, idx, sc) else { return };
            match self.early(&e) {
                Some(v) => o.extend(lit(v)),
                None => {
                    if !o.is_empty() {
                        self.push(Fk::Bytes(std::mem::take(&mut o)), idx);
                    }
                    self.push(Fk::Field(vec![(e, bits)]), idx);
                }
            }
        }
        if w == ".cstring" {
            o.extend(lit(0));
        }
        if !o.is_empty() {
            self.push(Fk::Bytes(o), idx);
        }
    }

    // ---- layout and evaluation ----

    fn natural(&self, s: usize, bytes: u32) -> i64 {
        if self.sects[s].code {
            bytes as i64
        } else {
            bytes as i64 / 2
        }
    }

    fn eval(&self, e: &Expr, here: (usize, u32), d: u32) -> V {
        if d > 60 {
            return V::Complex;
        }
        match e {
            Expr::Num(n) => V::Abs(*n),
            Expr::Flt(f) => V::Abs((*f as f32).to_bits() as i64),
            Expr::Here => V::Sect(here.0, self.natural(here.0, here.1)),
            Expr::Sym(s) => match self.defs.get(s) {
                Some(Def::Set(x)) => self.eval(x, here, d + 1),
                Some(Def::Label(s, f)) => {
                    let o = self.sects[*s].frags.get(*f).map_or(self.sects[*s].size, |f| f.off);
                    V::Sect(*s, self.natural(*s, o))
                }
                None => match crate::isa::mmr_addr(s) {
                    Some(a) if !self.globals.contains(s) => V::Abs(a as i64),
                    _ => V::Ext(s.clone(), 0),
                },
            },
            Expr::Un(o, a) => match self.eval(a, here, d + 1) {
                V::Abs(v) => V::Abs(match o {
                    '-' => v.wrapping_neg(),
                    '~' => !v,
                    _ => (v == 0) as i64,
                }),
                _ => V::Complex,
            },
            Expr::Bin(o, a, b) => match (self.eval(a, here, d + 1), *o, self.eval(b, here, d + 1)) {
                (V::Abs(a), o, V::Abs(b)) => fold(o, a, b).map_or(V::Complex, V::Abs),
                (V::Sect(s, a), "+", V::Abs(b)) | (V::Abs(b), "+", V::Sect(s, a)) => V::Sect(s, a + b),
                (V::Ext(s, a), "+", V::Abs(b)) | (V::Abs(b), "+", V::Ext(s, a)) => V::Ext(s, a + b),
                (V::Sect(s, a), "-", V::Abs(b)) => V::Sect(s, a - b),
                (V::Ext(s, a), "-", V::Abs(b)) => V::Ext(s, a - b),
                (V::Sect(s, a), o, V::Sect(t, b)) if s == t => fold(o, a, b).map_or(V::Complex, V::Abs),
                _ => V::Complex,
            },
        }
    }

    /// Does this alternative's every operand fit its field?
    fn fits(&self, a: &Alt, s: usize, off: u32) -> Result<(), String> {
        for m in &a.m {
            let end = off + a.size as u32;
            for (f, v) in &m.vals {
                match v {
                    Val::Exp(e, k) => {
                        let n = m.e().field_bits(*f);
                        let v = self.eval(e, (s, off), 0);
                        match k {
                            Kind::Rel | Kind::Urel => match v {
                                V::Sect(t, x) if t == s => {
                                    let x = if *k == Kind::Urel && m.e().name.starts_with("RPTB") { self.insn_start(s, x) } else { x };
                                    let d = x - end as i64;
                                    let ok = if *k == Kind::Rel { d >= -(1 << (n - 1)) && d < 1 << (n - 1) } else { d >= 0 && d < 1 << n };
                                    if !ok {
                                        return Err(format!("branch target out of range ({d} bytes)"));
                                    }
                                }
                                _ => return Err("branch to another section needs an absolute form".into()),
                            },
                            Kind::Pa => {}
                            _ => match v {
                                V::Abs(x) if !in_range(*k, n, x) => return Err(format!("constant {x} does not fit in {n} bits")),
                                V::Abs(_) => {}
                                _ if n < 16 => return Err("relocatable value in a short field".into()),
                                _ => {}
                            },
                        }
                    }
                    Val::Mem(Mem { a, .. }) => match a {
                        MemA::Off(e) | MemA::Mmr(e) => match self.eval(e, (s, off), 0) {
                            V::Abs(x) if (0..128).contains(&x) => {}
                            V::Abs(x) => return Err(format!("offset {x} is out of range 0..127")),
                            _ => return Err("offset must be a constant".into()),
                        },
                        MemA::Ext(_, n, e) => {
                            if let V::Abs(x) = self.eval(e, (s, off), 0) {
                                let lim = if *n == 3 { 1 << 23 } else { 1 << 16 };
                                if x >= lim || x < if *n == 3 { 0 } else { -32768 } {
                                    return Err(format!("address or offset {x:#x} is out of range"));
                                }
                            }
                        }
                        _ => {}
                    },
                    Val::Bits(_) => {}
                }
            }
        }
        Ok(())
    }

    /// Start of the instruction (or pair) containing natural offset `x`: the value REA0/REA1 expect.
    fn insn_start(&self, s: usize, x: i64) -> i64 {
        let fr = &self.sects[s].frags;
        let i = fr.partition_point(|f| (f.off as i64) <= x);
        fr[..i].iter().rev().find(|f| matches!(f.k, Fk::Insn { .. })).map_or(x, |f| f.off as i64)
    }

    fn layout(&mut self) {
        // data directives in code sections and vice versa are resolved by now
        loop {
            for s in &mut self.sects {
                let mut o = 0u32;
                for f in &mut s.frags {
                    if let Fk::Align(n) = f.k {
                        // the fragment itself starts after the padding of a preceding label
                        f.off = o;
                        o = (o + n - 1) & !(n - 1);
                        continue;
                    }
                    f.off = o;
                    o += match &f.k {
                        Fk::Bytes(b) => b.len() as u32,
                        Fk::Field(v) => {
                            let b = v.iter().map(|x| x.1).sum::<u32>();
                            if b == 8 && s.code {
                                1
                            } else {
                                (b + 15) / 16 * 2
                            }
                        }
                        Fk::Insn { alts, cur } => alts[*cur].size as u32,
                        Fk::Space(n) => *n,
                        Fk::Align(_) => 0,
                    };
                }
                s.size = o;
            }
            let mut grow = vec![];
            for (si, s) in self.sects.iter().enumerate() {
                for (fi, f) in s.frags.iter().enumerate() {
                    if let Fk::Insn { alts, cur } = &f.k {
                        if *cur + 1 < alts.len() && self.fits(&alts[*cur], si, f.off).is_err() {
                            grow.push((si, fi));
                        }
                    }
                }
            }
            if grow.is_empty() {
                break;
            }
            for (s, i) in grow {
                if let Fk::Insn { cur, .. } = &mut self.sects[s].frags[i].k {
                    *cur += 1;
                }
            }
        }
    }

    // ---- output ----

    fn emit(mut self) -> Result<Output, Vec<String>> {
        let nsect = self.sects.len();
        // drop sections that were never used, except the three standard ones
        let mut syms = SymTab { list: vec![], index: HashMap::new(), sect_sym: vec![0; nsect] };
        syms.list.push(Symbol { name: ".file".into(), sect: -2, class: coff::C_FILE, ..Default::default() });
        for (i, s) in self.sects.iter().enumerate() {
            syms.sect_sym[i] = syms.list.len() as u32;
            let mut aux = s.size.to_le_bytes().to_vec();
            aux.resize(18, 0);
            syms.list.push(Symbol { name: s.name.clone(), sect: i as i16 + 1, class: coff::C_STAT, aux, ..Default::default() });
            syms.list.push(Symbol { class: 0xff, sect: -2, ..Default::default() });
        }
        for n in &self.order {
            let global = self.globals.contains(n);
            if !global && (n.contains('#') || !self.opt.keep_locals && (n.starts_with("$C$") || n.starts_with('$'))) {
                continue;
            }
            let (value, sect) = match &self.defs[n] {
                Def::Label(s, f) => (self.sects[*s].frags.get(*f).map_or(self.sects[*s].size, |f| f.off), *s as i16 + 1),
                Def::Set(e) => match self.eval(e, (0, 0), 0) {
                    V::Abs(v) => (v as u32, -1),
                    V::Sect(s, o) => ((o * if self.sects[s].code { 1 } else { 2 }) as u32, s as i16 + 1),
                    _ => continue,
                },
            };
            if !global && sect == -1 {
                continue;
            }
            syms.index.insert(n.clone(), syms.list.len() as u32);
            syms.list.push(Symbol { name: n.clone(), value, sect, ty: 4, class: if global { coff::C_EXT } else { coff::C_LABEL }, aux: vec![] });
        }
        let mut out = Object { flags: crate::coff::F_LARGE, ..Default::default() };
        let mut lst: HashMap<usize, Vec<(usize, u32, Vec<u8>)>> = HashMap::new();
        for si in 0..nsect {
            let mut data: Vec<u8> = vec![];
            let mut relocs = vec![];
            for fi in 0..self.sects[si].frags.len() {
                let (off, line) = (self.sects[si].frags[fi].off, self.sects[si].frags[fi].line);
                let mut b: Vec<u8> = vec![];
                let mut es = vec![];
                {
                    let c = Ctx { a: &self, si, off };
                    match &self.sects[si].frags[fi].k {
                        Fk::Bytes(x) => b = x.clone(),
                        Fk::Space(n) => b = vec![0; *n as usize],
                        Fk::Align(n) => {
                            let pad = ((off + n - 1) & !(n - 1)) - off;
                            // NOP in code
                            b = vec![if self.sects[si].code { 0x20 } else { 0 }; pad as usize];
                        }
                        Fk::Field(v) => c.fields(v, &mut b, &mut relocs, &mut syms, &mut es),
                        Fk::Insn { alts, cur } => {
                            let a = &alts[*cur];
                            match self.fits(a, si, off) {
                                Ok(()) => {}
                                Err(e) => {
                                    let short = a.m.iter().any(|m| m.vals.iter().any(|v| matches!(v.1, Val::Exp(_, Kind::Rel))));
                                    if !(short && e.starts_with("branch to another")) {
                                        es.push(e);
                                    }
                                }
                            }
                            c.insn(a, &mut b, &mut relocs, &mut syms, &mut es);
                        }
                    }
                }
                for e in es {
                    self.err(line, e);
                }
                if self.opt.listing && !b.is_empty() && !self.sects[si].uninit {
                    lst.entry(line).or_default().push((si, off, b.clone()));
                }
                data.extend(b);
            }
            let s = &self.sects[si];
            let mut flags = if s.code {
                coff::STYP_TEXT
            } else if s.uninit {
                coff::STYP_BSS
            } else {
                coff::STYP_DATA
            };
            if s.clink {
                flags |= coff::STYP_CLINK;
            }
            if s.vector {
                flags |= coff::STYP_VECTOR;
            }
            let al = s.align.max(if s.code { 1 } else { 2 });
            flags |= al.trailing_zeros().min(15) << 8;
            out.sections.push(Section {
                name: s.name.clone(),
                size: s.size,
                data: if s.uninit { None } else { Some(data) },
                relocs,
                flags,
                ..Default::default()
            });
        }
        if !self.errors.is_empty() {
            return Err(self.errors);
        }
        out.symbols = syms.list;
        let listing = if self.opt.listing { self.listing(&lst) } else { String::new() };
        Ok(Output { object: out, listing, warnings: self.warnings })
    }

    fn listing(&self, m: &HashMap<usize, Vec<(usize, u32, Vec<u8>)>>) -> String {
        let mut o = String::new();
        for (i, (_, no, t)) in self.lines.iter().enumerate() {
            let mut rows = vec![];
            for (s, off, b) in m.get(&i).into_iter().flatten() {
                for (k, c) in b.chunks(2).enumerate() {
                    let a = self.natural(*s, off + 2 * k as u32);
                    rows.push(format!("{a:06x} {}", c.iter().map(|x| format!("{x:02X}")).collect::<String>()));
                }
            }
            o += &format!("{no:8} {:12}    {t}\n", rows.first().map_or("", |s| s));
            for r in rows.iter().skip(1) {
                o += &format!("{:8} {r}\n", "");
            }
        }
        o
    }
}

fn in_range(k: Kind, n: usize, x: i64) -> bool {
    let m = 1i64 << n;
    match k {
        Kind::U => (0..m).contains(&x),
        Kind::S => (-m / 2..m / 2).contains(&x),
        Kind::Su => (-m / 2..m).contains(&x),
        Kind::Neg => (-m + 1..0).contains(&x),
        Kind::NegSu => (-m / 2 + 1..=m / 2).contains(&x),
        _ => true,
    }
}

struct SymTab {
    list: Vec<Symbol>,
    index: HashMap<String, u32>,
    sect_sym: Vec<u32>,
}
impl SymTab {
    fn ext(&mut self, n: &str) -> u32 {
        if let Some(i) = self.index.get(n) {
            return *i;
        }
        let i = self.list.len() as u32;
        self.list.push(Symbol { name: n.into(), value: 0, sect: 0, ty: 0, class: coff::C_EXT, aux: vec![] });
        self.index.insert(n.into(), i);
        i
    }
}

struct Ctx<'a> {
    a: &'a Asm,
    si: usize,
    off: u32,
}

impl Ctx<'_> {
    fn ev(&self, e: &Expr) -> V {
        self.a.eval(e, (self.si, self.off), 0)
    }

    /// Push the relocation-stack program computing `e`.
    fn stack(&self, e: &Expr, at: u32, r: &mut Vec<Reloc>, syms: &mut SymTab, d: u32) -> Result<(), String> {
        let mut op = |sym: u32, ty: u16| r.push(Reloc { addr: at, sym, ext: 0, ty });
        if d > 60 {
            return Err("expression too complex".into());
        }
        match self.ev(e) {
            V::Abs(n) => op(n as u32, if n < 0 { rel::PUSHSK } else { rel::PUSHUK }),
            V::Sect(s, o) => {
                op(syms.sect_sym[s], rel::PUSH);
                if o != 0 {
                    op(o as u32, if o < 0 { rel::PUSHSK } else { rel::PUSHUK });
                    op(0, rel::ADD);
                }
            }
            V::Ext(n, o) => {
                let i = syms.ext(&n);
                op(i, rel::PUSH);
                if o != 0 {
                    op(o as u32, if o < 0 { rel::PUSHSK } else { rel::PUSHUK });
                    op(0, rel::ADD);
                }
            }
            V::Complex => match e {
                Expr::Un('-', a) => {
                    self.stack(a, at, r, syms, d + 1)?;
                    r.push(Reloc { addr: at, sym: 0, ext: 0, ty: rel::NEG });
                }
                Expr::Un('~', a) => {
                    self.stack(a, at, r, syms, d + 1)?;
                    r.push(Reloc { addr: at, sym: 0, ext: 0, ty: rel::NOTB });
                }
                Expr::Bin(o, a, b) => {
                    let ty = match *o {
                        "+" => rel::ADD,
                        "-" => rel::SUB,
                        "*" => rel::MPY,
                        "/" => rel::DIV,
                        "%" => rel::MOD,
                        ">>" => rel::ASR,
                        "<<" => rel::SL,
                        "&" => rel::AND,
                        "|" => rel::OR,
                        "^" => rel::XOR,
                        o => return Err(format!("operator '{o}' cannot be applied to relocatable values")),
                    };
                    self.stack(a, at, r, syms, d + 1)?;
                    self.stack(b, at, r, syms, d + 1)?;
                    r.push(Reloc { addr: at, sym: 0, ext: 0, ty });
                }
                Expr::Sym(s) => match self.a.defs.get(s) {
                    Some(Def::Set(x)) => self.stack(x, at, r, syms, d + 1)?,
                    _ => return Err("cannot relocate expression".into()),
                },
                _ => return Err("cannot relocate expression".into()),
            },
        }
        Ok(())
    }

    /// Value of a byte-aligned field of `bits` bits; adds a relocation when needed.
    fn value(&self, e: &Expr, bits: u32, ty: u16, at: u32, r: &mut Vec<Reloc>, syms: &mut SymTab, es: &mut Vec<String>) -> i64 {
        match self.ev(e) {
            V::Abs(v) => v,
            V::Sect(s, o) if ty != 0 => {
                r.push(Reloc { addr: at, sym: syms.sect_sym[s], ext: 0, ty });
                o
            }
            V::Ext(n, o) if ty != 0 => {
                r.push(Reloc { addr: at, sym: syms.ext(&n), ext: 0, ty });
                o
            }
            _ => {
                if let Err(m) = self.stack(e, at, r, syms, 0) {
                    es.push(m);
                }
                r.push(Reloc { addr: at, sym: bits << 16 | bits << 8, ext: 0, ty: rel::XSTFLD });
                0
            }
        }
    }

    fn fields(&self, v: &[(Expr, u32)], b: &mut Vec<u8>, r: &mut Vec<Reloc>, syms: &mut SymTab, es: &mut Vec<String>) {
        let total: u32 = v.iter().map(|x| x.1).sum();
        let n = if total == 8 && self.a.sects[self.si].code { 1 } else { (total + 15) / 16 * 2 };
        let mut bits = vec![0u8; n as usize];
        let mut p = 0;
        for (e, w) in v {
            let ty = match w {
                24 => rel::REL24,
                32 => rel::LONG,
                16 => rel::WORD,
                _ => 0,
            };
            let x = match self.ev(e) {
                V::Abs(x) => x,
                _ if p % 8 != 0 || w % 8 != 0 => {
                    es.push("relocatable value in an unaligned field".into());
                    0
                }
                _ => self.value(e, *w, ty, self.off + p / 8, r, syms, es),
            };
            for k in 0..*w {
                if x >> (w - 1 - k) & 1 == 1 {
                    bits[((p + k) / 8) as usize] |= 0x80 >> ((p + k) % 8);
                }
            }
            p += w;
        }
        b.extend(bits);
    }

    fn insn(&self, a: &Alt, b: &mut Vec<u8>, r: &mut Vec<Reloc>, syms: &mut SymTab, es: &mut Vec<String>) {
        let one = |m: &Matched, base: u32, end: u32, par: bool, modbit: bool, r: &mut Vec<Reloc>, syms: &mut SymTab, es: &mut Vec<String>| -> Vec<u8> {
            let e = m.e();
            let mut w = e.value;
            let mut ext: Vec<u8> = vec![];
            let total = e.len as u32;
            for (f, v) in &m.vals {
                match v {
                    Val::Bits(x) => e.put(&mut w, *f, *x),
                    Val::Exp(x, k) => {
                        let n = e.field_bits(*f) as u32;
                        // position of a byte-aligned field inside the instruction
                        let top = e.fields.iter().find(|y| y.0 == *f).unwrap().1[0] as u32;
                        let at = base + (total * 8 - 1 - top) / 8;
                        let val = match k {
                            Kind::Rel | Kind::Urel => match self.ev(x) {
                                V::Sect(s, o) if s == self.si => {
                                    let o = if *k == Kind::Urel && e.name.starts_with("RPTB") { self.a.insn_start(s, o) } else { o };
                                    o - end as i64
                                }
                                V::Abs(o) => o - end as i64,
                                _ => {
                                    let ty = match (n, k) {
                                        (16, Kind::Rel) => rel::L16S,
                                        (8, Kind::Rel) => rel::L8S,
                                        (16, _) => rel::L16U,
                                        _ => {
                                            es.push("branch target must be in the same section".into());
                                            0
                                        }
                                    };
                                    // field holds target - end of the field; account for trailing bytes
                                    self.value(x, n, ty, at, r, syms, es) - (end - at - n / 8) as i64
                                }
                            },
                            Kind::Pa => self.value(x, 24, rel::REL24, at, r, syms, es),
                            _ => {
                                let ty = match (n, k) {
                                    (16, Kind::S) => rel::K16S,
                                    (16, _) => rel::K16U,
                                    _ => 0,
                                };
                                let ty = if matches!(k, Kind::Neg | Kind::NegSu) { 0 } else { ty };
                                let v = self.value(x, n, ty, at, r, syms, es);
                                if matches!(k, Kind::Neg | Kind::NegSu) {
                                    -v
                                } else {
                                    v
                                }
                            }
                        };
                        e.put(&mut w, *f, val as u64);
                    }
                    Val::Mem(mm) => {
                        let abs = |x: &Expr| if let V::Abs(v) = self.ev(x) { v } else { 0 };
                        let byte = match &mm.a {
                            MemA::Mode(x) => *x,
                            MemA::Off(x) | MemA::Mmr(x) => (abs(x) as u8 & 0x7f) << 1,
                            MemA::Dma(x) => {
                                let page = self.a.dp.as_ref().map(|d| self.ev(d));
                                match (self.ev(x), page) {
                                    (V::Abs(v), None | Some(V::Abs(0))) => (v as u8 & 0x7f) << 1,
                                    (V::Abs(v), Some(V::Abs(d))) => ((v - d) as u8 & 0x7f) << 1,
                                    (V::Sect(s, v), Some(V::Sect(t, d))) if s == t => ((v - d) as u8 & 0x7f) << 1,
                                    _ => {
                                        // page-relative: the linker keeps the 7 low bits
                                        let field_at = base + (total * 8 - 1 - e.fields.iter().find(|y| y.0 == *f).unwrap().1[0] as u32) / 8;
                                        let v = self.value(x, 8, rel::DMA, field_at, r, syms, es);
                                        (v as u8 & 0x7f) << 1
                                    }
                                }
                            }
                            MemA::Ext(x, n, ex) => {
                                let at = base + total;
                                let ty = if *n == 3 { rel::REL23 } else { rel::K16U };
                                let v = self.value(ex, *n as u32 * 8, ty, at, r, syms, es);
                                ext.extend_from_slice(&(v as u32).to_be_bytes()[4 - *n as usize..]);
                                *x
                            }
                        };
                        e.put(&mut w, *f, byte as u64);
                    }
                }
            }
            if par {
                if let Some(p) = e.par_bit {
                    w |= 1 << p;
                }
            }
            if e.is_amod() && modbit {
                e.put(&mut w, b'p', 1);
            }
            let mut o = w.to_be_bytes()[8 - e.len..].to_vec();
            o.extend(ext);
            o.extend(m.qual().byte());
            o
        };
        let end = self.off + a.size as u32;
        match a.form {
            Form::Single => b.extend(one(&a.m[0], self.off, end, false, false, r, syms, es)),
            Form::Pair => {
                let mid = self.off + a.m[0].len() as u32;
                // relative operands of both halves count from the end of the pair
                b.extend(one(&a.m[0], self.off, end, false, false, r, syms, es));
                b.extend(one(&a.m[1], mid, end, true, true, r, syms, es));
            }
            Form::PackMod => {
                let x = one(&a.m[0], self.off, end, false, false, r, syms, es);
                let load = !is_store(&a.m[0]);
                let y = one(&a.m[1], self.off, end, false, load, r, syms, es);
                b.push(0x80 | x[0] >> 4);
                b.push(x[1]);
                b.push(y[2] & 0xf0 | x[0] & 0x0f);
                b.push(0x10 | y[2] & 0x0f);
                b.extend_from_slice(&x[2..]);
                b.push(y[1]);
            }
            Form::PackXY => {
                let x = one(&a.m[0], self.off, end, false, false, r, syms, es);
                let y = one(&a.m[1], self.off, end, false, false, r, syms, es);
                let (xm, ym) = (smem_to_xmem(x[1]).unwrap_or(0), smem_to_xmem(y[1]).unwrap_or(0));
                b.push(0x80 | x[0] >> 4);
                b.push(xm << 2 | ym >> 4);
                b.push(ym << 4 | x[0] & 0x0f);
                b.push(y[0]);
                b.extend_from_slice(&x[2..]);
                b.extend_from_slice(&y[2..]);
            }
        }
    }
}

/// Does the instruction write its memory operand without reading it?
fn is_store(m: &Matched) -> bool {
    matches!(m.e().first_byte, 0xbb..=0xcf | 0xe4..=0xeb | 0xfa | 0xfb) || m.e().first_byte == 0xb8
}

/// Combine two instructions written in source order `x || y`.
fn pair(x: &Matched, y: &Matched) -> Option<Alt> {
    let (ex, ey) = (x.e(), y.e());
    let both = |a: &Matched, b: &Matched, f: Form, size: usize| Some(Alt { form: f, m: vec![a.clone(), b.clone()], size });
    let packable = |m: &Matched| m.e().has_mem() && m.e().first_byte >= 0xa0 && m.ext_len() == 0 && m.qual() == Qual::None;
    let xcc = |m: &Matched| m.e().name.starts_with("XCC");
    // In a pair XCC always comes second in memory. 9E: the condition governs the paired
    // instruction ("XCC c || insn"); 9F: it governs what follows ("insn || XCC c").
    if xcc(x) || xcc(y) {
        if xcc(x) && xcc(y) {
            return None;
        }
        let (c, o, want) = if xcc(x) { (x, y, 0x9e) } else { (y, x, 0x9f) };
        if c.e().first_byte != want {
            return None;
        }
        return both(o, c, Form::Pair, x.len() + y.len());
    }
    if ex.is_amod() && packable(y) {
        return both(y, x, Form::PackMod, y.len() + 3);
    }
    if ey.is_amod() && packable(x) {
        return both(x, y, Form::PackMod, x.len() + 3);
    }
    if packable(x) && packable(y) {
        let mode = |m: &Matched| {
            m.vals.iter().find_map(|v| match &v.1 {
                Val::Mem(Mem { a: MemA::Mode(b), .. }) => smem_to_xmem(*b),
                _ => None,
            })
        };
        mode(x)?;
        mode(y)?;
        return both(x, y, Form::PackXY, x.len() + y.len());
    }
    if ey.par_bit.is_some() && !(ey.is_amod() && !ex.is_amod() && ex.par_bit.is_some()) {
        return both(x, y, Form::Pair, x.len() + y.len());
    }
    if ex.par_bit.is_some() {
        return both(y, x, Form::Pair, x.len() + y.len());
    }
    None
}

fn to_lines(name: &str, src: &str) -> Vec<Line> {
    let f: Rc<str> = name.into();
    src.lines().enumerate().map(|(i, t)| Line { file: f.clone(), no: i + 1, text: t.replace('\r', "").replace('\t', "        "), scope: 0 }).collect()
}

/// First directive word of a line (label skipped), lower case; empty when there is none.
fn directive_of(s: &str) -> String {
    let s = strip_comment(s);
    let mut t = s;
    if !s.starts_with([' ', '\t', '.']) {
        t = s.split_once([' ', '\t', ':']).map_or("", |x| x.1);
    }
    let t = t.trim_start_matches([' ', '\t', ':']);
    if !t.starts_with('.') {
        return String::new();
    }
    t.bytes().take_while(|c| is_id(*c)).map(|c| c.to_ascii_lowercase() as char).collect()
}

fn is_directive(w: &str) -> bool {
    const D: &str = " .text .data .sect .usect .bss .asect .global .globl .def .ref .set .equ .asg .eval .word .uword .int .uint .half .uhalf \
 .short .ushort .byte .ubyte .char .uchar .string .cstring .pstring .long .ulong .xlong .float .xfloat .double .ldouble .field .space .bes \
 .align .even .ivec .if .elseif .else .endif .loop .break .endloop .macro .endm .mexit .include .copy .mlib .struct .endstruct .newblock \
 .cpl_on .cpl_off .arms_on .arms_off .c54cm_on .c54cm_off .dp .clink .label .emsg .wmsg .mmsg .end \
 .mmregs .noremark .remark .model .compiler_opts .title .page .length .width .list .nolist .drlist .drnolist .fclist .fcnolist .sslist \
 .ssnolist .mlist .mnolist .option .tab .version .vli_on .vli_off .lock_on .lock_off .port_for_speed_on .port_for_speed_off .sst_on .sst_off \
 .sym .file .func .endfunc .line .block .endblock .member .stag .utag .etag .eos .tag .union .endunion .cstruct .endcstruct .var \
 .dwtag .dwattr .dwendtag .dwendentry .dwpsn .dwcfa .dwcie .dwfde .localalign .sblock .symdepend .retain .retainrefs .battr .warn_on .warn_off \
 .cfa_same_value .bound .usect_end .dual_mem .kernel_code .asmfunc .endasmfunc .nremark .err ";
    D.contains(&format!(" {w} "))
}
