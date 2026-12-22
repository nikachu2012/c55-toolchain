//! Linker: TI command files, conditional linking, archive search, relocation.
use crate::ar;
use crate::coff::{self, rel, Object, Section, Symbol};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub enum Input {
    File(String),
    /// `-lname`: searched for along the library path
    Lib(String),
    /// file contents that are already in memory
    Data(String, std::rc::Rc<Vec<u8>>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CMode {
    None,
    /// -c: initialize variables at run time from .cinit
    Rom,
    /// -cr: the loader initializes variables
    Ram,
}

#[derive(Clone, Debug)]
pub struct Options {
    pub inputs: Vec<Input>,
    pub libdirs: Vec<PathBuf>,
    pub out: String,
    pub map: Option<String>,
    pub entry: Option<String>,
    pub undef: Vec<String>,
    pub stack: u32,
    pub sysstack: u32,
    pub heap: u32,
    pub cmode: CMode,
    pub gc: bool,
    pub strip: bool,
    pub defs: Vec<(String, u32)>,
    mem: Vec<MemRange>,
    secs: Vec<OutSpec>,
    assigns: Vec<(String, Ex)>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            inputs: vec![],
            libdirs: vec![],
            out: "a.out".into(),
            map: None,
            entry: None,
            undef: vec![],
            stack: 0x400,
            sysstack: 0x400,
            heap: 0x800,
            cmode: CMode::None,
            gc: true,
            strip: false,
            defs: vec![],
            mem: vec![],
            secs: vec![],
            assigns: vec![],
        }
    }
}

#[derive(Clone, Debug)]
struct MemRange {
    name: String,
    page: u16,
    org: u32,
    len: u32,
    attr: String,
    fill: Option<u16>,
    /// free intervals [start, end)
    free: Vec<(u32, u32)>,
}

#[derive(Clone, Debug)]
enum Ex {
    Num(i64),
    Dot,
    Sym(String),
    Neg(Box<Ex>),
    Not(Box<Ex>),
    Bin(&'static str, Box<Ex>, Box<Ex>),
    Align(Box<Ex>),
}

impl Ex {
    fn uses_dot(&self) -> bool {
        match self {
            Ex::Dot | Ex::Align(_) => true,
            Ex::Num(_) | Ex::Sym(_) => false,
            Ex::Neg(a) | Ex::Not(a) => a.uses_dot(),
            Ex::Bin(_, a, b) => a.uses_dot() || b.uses_dot(),
        }
    }
}

#[derive(Clone, Debug)]
enum Item {
    In { file: String, sects: Vec<String> },
    Set(String, Ex),
    Dot(Ex),
}

#[derive(Clone, Debug, Default)]
struct Place {
    ranges: Vec<String>,
    split: bool,
    addr: Option<Ex>,
    page: Option<u16>,
}

#[derive(Clone, Debug, Default)]
struct OutSpec {
    name: String,
    items: Vec<Item>,
    load: Place,
    run: Option<Place>,
    align: u32,
    /// the size is rounded up to the alignment too
    palign: bool,
    block: u32,
    fill: Option<u16>,
    noload: bool,
    copy: bool,
    start: Vec<String>,
    end: Vec<String>,
    size: Vec<String>,
    group: Option<usize>,
}

// ---------------------------------------------------------------- command files

struct Cur<'a> {
    b: &'a [u8],
    i: usize,
    file: &'a str,
}
type Res<T> = Result<T, String>;

impl Cur<'_> {
    fn err<T>(&self, m: impl std::fmt::Display) -> Res<T> {
        let line = 1 + self.b[..self.i.min(self.b.len())].iter().filter(|c| **c == b'\n').count();
        Err(format!("{}:{line}: {m}", self.file))
    }
    fn ws(&mut self) {
        while let Some(c) = self.b.get(self.i) {
            if c.is_ascii_whitespace() {
                self.i += 1;
            } else if self.b[self.i..].starts_with(b"/*") {
                self.i += 2;
                while self.i < self.b.len() && !self.b[self.i..].starts_with(b"*/") {
                    self.i += 1;
                }
                self.i += 2;
            } else if self.b[self.i..].starts_with(b"//") {
                while self.i < self.b.len() && self.b[self.i] != b'\n' {
                    self.i += 1;
                }
            } else {
                break;
            }
        }
    }
    fn eof(&mut self) -> bool {
        self.ws();
        self.i >= self.b.len()
    }
    fn is(&mut self, s: &str) -> bool {
        self.ws();
        self.b.get(self.i..).map_or(false, |b| b.starts_with(s.as_bytes()))
    }
    fn eat(&mut self, s: &str) -> bool {
        let r = self.is(s);
        if r {
            self.i += s.len();
        }
        r
    }
    fn want(&mut self, s: &str) -> Res<()> {
        if self.eat(s) {
            Ok(())
        } else {
            let near: String = self.b[self.i.min(self.b.len())..].iter().take(12).map(|c| *c as char).collect();
            self.err(format!("expected '{s}' near '{}'", near.lines().next().unwrap_or("")))
        }
    }
    fn ident(&mut self) -> Option<String> {
        self.ws();
        let n = self.b[self.i.min(self.b.len())..].iter().take_while(|c| c.is_ascii_alphanumeric() || b"_$.".contains(c)).count();
        if n == 0 || self.b[self.i].is_ascii_digit() {
            return None;
        }
        let s = String::from_utf8_lossy(&self.b[self.i..self.i + n]).into_owned();
        self.i += n;
        Some(s)
    }
    fn peek_ident(&mut self) -> String {
        let s = self.i;
        let r = self.ident().unwrap_or_default();
        self.i = s;
        r
    }
    fn kw(&mut self, k: &str) -> bool {
        if self.peek_ident().eq_ignore_ascii_case(k) {
            self.ident();
            true
        } else {
            false
        }
    }
    /// file name, option or section pattern
    fn word(&mut self) -> Res<String> {
        self.ws();
        if self.b.get(self.i) == Some(&b'"') {
            let e = self.b[self.i + 1..].iter().position(|c| *c == b'"');
            let Some(e) = e else { return self.err("unterminated string") };
            let s = String::from_utf8_lossy(&self.b[self.i + 1..self.i + 1 + e]).into_owned();
            self.i += e + 2;
            return Ok(s);
        }
        let n = self.b[self.i.min(self.b.len())..].iter().take_while(|c| !c.is_ascii_whitespace() && !b"(){}<>|;,=\"".contains(c)).count();
        if n == 0 {
            return self.err("syntax error");
        }
        let s = String::from_utf8_lossy(&self.b[self.i..self.i + n]).into_owned();
        self.i += n;
        Ok(s)
    }

    fn expr(&mut self) -> Res<Ex> {
        self.bin(0)
    }
    fn bin(&mut self, l: usize) -> Res<Ex> {
        const L: [&[&str]; 6] = [&["|"], &["^"], &["&"], &["<<", ">>"], &["+", "-"], &["*", "/", "%"]];
        if l == L.len() {
            return self.prim();
        }
        let mut a = self.bin(l + 1)?;
        'o: loop {
            for o in L[l] {
                // '>>' followed by a name introduces a split placement, not a shift
                if self.is(o) && !(*o == "|" && self.is("||")) && !(self.is("+=") || self.is("-=")) {
                    if *o == ">>" {
                        let s = self.i;
                        self.i += 2;
                        let n = self.peek_ident();
                        self.i = s;
                        if !n.is_empty() {
                            return Ok(a);
                        }
                    }
                    self.eat(o);
                    a = Ex::Bin(o, Box::new(a), Box::new(self.bin(l + 1)?));
                    continue 'o;
                }
            }
            return Ok(a);
        }
    }
    fn prim(&mut self) -> Res<Ex> {
        if self.eat("(") {
            let e = self.expr()?;
            self.want(")")?;
            return Ok(e);
        }
        if self.eat("-") {
            return Ok(Ex::Neg(Box::new(self.prim()?)));
        }
        if self.eat("~") {
            return Ok(Ex::Not(Box::new(self.prim()?)));
        }
        self.ws();
        if self.b.get(self.i).map_or(false, |c| c.is_ascii_digit()) {
            let n = self.b[self.i..].iter().take_while(|c| c.is_ascii_alphanumeric()).count();
            let t = String::from_utf8_lossy(&self.b[self.i..self.i + n]).into_owned();
            self.i += n;
            return match number(&t) {
                Some(v) => Ok(Ex::Num(v)),
                None => self.err(format!("bad number '{t}'")),
            };
        }
        match self.ident() {
            Some(s) if s == "." => Ok(Ex::Dot),
            Some(s) if s.eq_ignore_ascii_case("align") => {
                self.want("(")?;
                let e = self.expr()?;
                self.want(")")?;
                Ok(Ex::Align(Box::new(e)))
            }
            Some(s) => Ok(Ex::Sym(s)),
            None => self.err("expression expected"),
        }
    }
}

/// Names of TI's run-time libraries: where they are not installed, the built-in library takes their place.
fn ti_rts(n: &str) -> bool {
    let n = n.rsplit(['/', '\\']).next().unwrap().to_ascii_lowercase();
    n.starts_with("rts55") && n.ends_with(".lib")
}

pub fn number(t: &str) -> Option<i64> {
    let l = t.to_ascii_lowercase();
    if let Some(h) = l.strip_prefix("0x") {
        return i64::from_str_radix(h, 16).ok();
    }
    if let Some(h) = l.strip_suffix('h') {
        return i64::from_str_radix(h, 16).ok();
    }
    if let Some(h) = l.strip_suffix('k') {
        return h.parse::<i64>().ok().map(|v| v << 10);
    }
    if let Some(h) = l.strip_suffix('m') {
        return h.parse::<i64>().ok().map(|v| v << 20);
    }
    if l.len() > 1 && l.starts_with('0') {
        return i64::from_str_radix(&l, 8).ok();
    }
    l.parse().ok()
}

fn cval(e: &Ex, dot: u32, f: &dyn Fn(&str) -> Option<i64>) -> Res<i64> {
    Ok(match e {
        Ex::Num(n) => *n,
        Ex::Dot => dot as i64,
        Ex::Sym(s) => f(s).ok_or_else(|| format!("undefined symbol '{s}' in linker expression"))?,
        Ex::Neg(a) => -cval(a, dot, f)?,
        Ex::Not(a) => !cval(a, dot, f)?,
        Ex::Align(a) => {
            let n = cval(a, dot, f)?.max(1);
            (dot as i64 + n - 1) / n * n
        }
        Ex::Bin(o, a, b) => crate::expr::fold(o, cval(a, dot, f)?, cval(b, dot, f)?).ok_or("division by zero in linker expression")?,
    })
}
fn konst(e: &Ex) -> Res<i64> {
    cval(e, 0, &|_| None)
}

impl Options {
    /// Handle one command-line style option. Returns the number of arguments consumed (0: not an option).
    pub fn option(&mut self, a: &[String]) -> Res<usize> {
        let x = a[0].as_str();
        let val = |short: &str| -> Option<Res<(String, usize)>> {
            if x == short {
                return Some(a.get(1).map(|v| (v.clone(), 2)).ok_or(format!("{short} needs a value")));
            }
            None
        };
        let num = |s: &str| number(s).map(|v| v as u32).ok_or(format!("bad number '{s}'"));
        for (names, k) in [
            (&["-stack", "--stack_size", "--stack"][..], 0),
            (&["-sysstack", "--sysstack"][..], 1),
            (&["-heap", "--heap_size", "--heap"][..], 2),
            (&["-e", "--entry_point"][..], 3),
            (&["-o", "--output_file"][..], 4),
            (&["-m", "--map_file"][..], 5),
            (&["-u", "--undef_sym"][..], 6),
            (&["-l", "--library"][..], 7),
            (&["-i", "-I", "-L", "--search_path"][..], 8),
            (&["--define", "--defsym"][..], 9),
        ] {
            for n in names {
                let r = match val(n) {
                    Some(r) => Some(r?),
                    None => match x.strip_prefix(n) {
                        Some(v) if n.starts_with("--") => v.strip_prefix('=').map(|v| (v.to_string(), 1)),
                        // attached values are allowed for one-letter options only
                        Some(v) if n.len() == 2 && !v.is_empty() && !x.starts_with("--") => Some((v.to_string(), 1)),
                        _ => None,
                    },
                };
                let Some((v, used)) = r else { continue };
                match k {
                    0 => self.stack = num(&v)?,
                    1 => self.sysstack = num(&v)?,
                    2 => self.heap = num(&v)?,
                    3 => self.entry = Some(v),
                    4 => self.out = v,
                    5 => self.map = Some(v),
                    6 => self.undef.push(v),
                    7 => self.inputs.push(Input::Lib(v)),
                    8 => self.libdirs.push(v.into()),
                    _ => {
                        let (n, v) = v.split_once('=').ok_or("--defsym needs NAME=VALUE")?;
                        self.defs.push((n.into(), num(v)?));
                    }
                }
                return Ok(used);
            }
        }
        match x {
            "-c" | "--rom_model" => self.cmode = CMode::Rom,
            "-cr" | "--ram_model" => self.cmode = CMode::Ram,
            "-s" | "--no_symtable" => self.strip = true,
            "-j" | "--disable_clink" => self.gc = false,
            // accepted for compatibility; no effect
            "-w" | "-x" | "-a" | "-b" | "-q" | "--warn_sections" | "--reread_libs" | "--priority" | "--absolute_exe" | "--quiet" => {}
            _ if x.starts_with('-') => return Err(format!("unknown linker option '{x}'")),
            _ => return Ok(0),
        }
        Ok(1)
    }

    pub fn command_file(&mut self, name: &str, text: &str) -> Res<()> {
        let mut c = Cur { b: text.as_bytes(), i: 0, file: name };
        while !c.eof() {
            if c.eat(";") || c.eat(",") {
                continue;
            }
            if c.is("-") {
                // options take the rest of their arguments from the same line
                let e = c.b[c.i..].iter().position(|x| *x == b'\n').map_or(c.b.len(), |p| c.i + p);
                let w = c.word()?;
                let mut args = vec![w];
                let save = c.i;
                if c.i < e && !c.b[c.i..e].iter().all(|x| x.is_ascii_whitespace()) && !c.is("/*") && !c.is("//") && !c.is("-") {
                    c.eat("=");
                    args.push(c.word()?);
                }
                let u = match self.option(&args) {
                    Ok(u) => u,
                    Err(e) => return c.err(e),
                };
                if u < 2 {
                    c.i = save;
                }
                continue;
            }
            match c.peek_ident().as_str() {
                "MEMORY" => {
                    c.ident();
                    self.memory(&mut c)?;
                    continue;
                }
                "SECTIONS" => {
                    c.ident();
                    self.sections(&mut c)?;
                    continue;
                }
                _ => {}
            }
            let save = c.i;
            if let Some(n) = c.ident() {
                if c.is("=") && !c.is("==") {
                    c.eat("=");
                    let e = c.expr()?;
                    c.eat(";");
                    self.assigns.push((n, e));
                    continue;
                }
            }
            c.i = save;
            let f = c.word()?;
            self.inputs.push(Input::File(f));
        }
        Ok(())
    }

    fn memory(&mut self, c: &mut Cur) -> Res<()> {
        c.want("{")?;
        let mut page = 0;
        while !c.eat("}") {
            if c.eof() {
                return c.err("unterminated MEMORY directive");
            }
            if c.kw("PAGE") {
                page = konst(&c.expr()?)? as u16;
                c.want(":")?;
                continue;
            }
            let Some(name) = c.ident() else { return c.err("memory range name expected") };
            let mut attr = String::new();
            if c.eat("(") {
                attr = c.word()?.to_ascii_uppercase();
                c.want(")")?;
            }
            c.want(":")?;
            let (mut org, mut len, mut fill) = (None, None, None);
            loop {
                let k = c.ident().unwrap_or_default().to_ascii_lowercase();
                c.want("=")?;
                let v = konst(&c.expr()?)?;
                match k.as_str() {
                    "origin" | "org" | "o" => org = Some(v as u32),
                    "length" | "len" | "l" => len = Some(v as u32),
                    "fill" | "f" => fill = Some(v as u16),
                    _ => return c.err(format!("unknown memory attribute '{k}'")),
                }
                c.eat(",");
                let n = c.peek_ident().to_ascii_lowercase();
                if !matches!(n.as_str(), "origin" | "org" | "o" | "length" | "len" | "l" | "fill" | "f") {
                    break;
                }
                // "l : origin" would be a range named l
                let s = c.i;
                c.ident();
                let is_attr = c.is("=");
                c.i = s;
                if !is_attr {
                    break;
                }
            }
            c.eat(";");
            let (Some(org), Some(len)) = (org, len) else { return c.err(format!("range '{name}' needs origin and length")) };
            if self.mem.iter().any(|m| m.name == name && m.page == page) {
                return c.err(format!("memory range '{name}' defined twice"));
            }
            self.mem.push(MemRange { name, page, org, len, attr, fill, free: vec![(org, org.saturating_add(len))] });
        }
        Ok(())
    }

    fn sections(&mut self, c: &mut Cur) -> Res<()> {
        c.want("{")?;
        while !c.eat("}") {
            if c.eof() {
                return c.err("unterminated SECTIONS directive");
            }
            if c.eat(";") || c.eat(",") {
                continue;
            }
            if c.kw("GROUP") {
                self.group(c)?;
                continue;
            }
            if c.kw("UNION") {
                return c.err("UNION is not supported; use separate load and run addresses");
            }
            let s = self.section(c)?;
            if let Some(s) = s {
                self.secs.push(s);
            }
        }
        Ok(())
    }

    fn group(&mut self, c: &mut Cur) -> Res<()> {
        let mut head = OutSpec::default();
        if c.eat("(") {
            c.word()?;
            c.want(")")?;
        }
        c.eat(":");
        while !c.is("{") {
            self.param(c, &mut head)?;
        }
        c.want("{")?;
        let first = self.secs.len();
        while !c.eat("}") {
            if c.eof() {
                return c.err("unterminated GROUP");
            }
            if c.eat(";") || c.eat(",") {
                continue;
            }
            if let Some(mut s) = self.section(c)? {
                s.group = Some(first);
                self.secs.push(s);
            }
        }
        while self.param(c, &mut head)? {}
        if let Some(s) = self.secs.get_mut(first) {
            s.load = head.load;
            s.align = s.align.max(head.align);
            s.palign |= head.palign;
            if head.run.is_some() {
                s.run = head.run;
            }
        }
        Ok(())
    }

    fn section(&mut self, c: &mut Cur) -> Res<Option<OutSpec>> {
        let mut name = c.word()?;
        let mut s = OutSpec::default();
        // "sym = expr;" between sections
        if c.is("=") && !c.is("==") {
            c.eat("=");
            let e = c.expr()?;
            c.eat(";");
            self.assigns.push((name, e));
            return Ok(None);
        }
        if name.ends_with(':') && name.len() > 1 {
            name.pop();
        } else {
            c.eat(":");
        }
        s.name = name;
        while self.param(c, &mut s)? {}
        if c.eat("{") {
            while !c.eat("}") {
                if c.eof() {
                    return c.err("unterminated section specification");
                }
                if c.eat(";") || c.eat(",") {
                    continue;
                }
                let save = c.i;
                if let Some(n) = c.ident() {
                    let plus = c.eat("+=");
                    if plus || c.is("=") && !c.is("==") {
                        if !plus {
                            c.eat("=");
                        }
                        let mut e = c.expr()?;
                        if plus {
                            let base = if n == "." { Ex::Dot } else { Ex::Sym(n.clone()) };
                            e = Ex::Bin("+", Box::new(base), Box::new(e));
                        }
                        if n == "." {
                            s.items.push(Item::Dot(e));
                        } else if e.uses_dot() {
                            s.items.push(Item::Set(n, e));
                        } else {
                            // does not depend on the location: same as an assignment outside SECTIONS
                            self.assigns.push((n, e));
                        }
                        continue;
                    }
                }
                c.i = save;
                let mut file = if c.is("(") { "*".to_string() } else { c.word()? };
                if c.eat("<") {
                    let m = c.word()?;
                    c.want(">")?;
                    file = format!("{file}<{m}>");
                }
                let mut sects = vec![];
                if c.eat("(") {
                    while !c.eat(")") {
                        if c.eof() {
                            return c.err("')' expected");
                        }
                        c.eat(",");
                        sects.push(c.word()?);
                    }
                } else {
                    sects.push(s.name.clone());
                }
                s.items.push(Item::In { file, sects });
            }
        }
        while self.param(c, &mut s)? {}
        Ok(Some(s))
    }

    /// One placement/attribute parameter; false when none follows.
    fn param(&mut self, c: &mut Cur, s: &mut OutSpec) -> Res<bool> {
        c.eat(",");
        if c.eat(">>") {
            s.load.split = true;
            Self::ranges(c, &mut s.load)?;
            return Ok(true);
        }
        if c.eat(">") {
            Self::ranges(c, &mut s.load)?;
            return Ok(true);
        }
        let save = c.i;
        let k = c.peek_ident().to_ascii_lowercase();
        match k.as_str() {
            "load" | "run" => {
                c.ident();
                let mut p = Place::default();
                if c.eat(">>") {
                    p.split = true;
                    Self::ranges(c, &mut p)?;
                } else if c.eat(">") || c.eat("=") {
                    Self::ranges(c, &mut p)?;
                } else {
                    c.i = save;
                    return Ok(false);
                }
                if k == "load" {
                    s.load = p
                } else {
                    s.run = Some(p)
                }
            }
            "align" | "palign" | "block" => {
                c.ident();
                let paren = c.eat("(");
                if !paren {
                    c.want("=")?;
                }
                let v = konst(&c.expr()?)? as u32;
                if paren {
                    c.want(")")?;
                }
                if v == 0 || v & (v - 1) != 0 {
                    return c.err("alignment must be a power of two");
                }
                if k != "block" {
                    s.align = v;
                    s.palign = k == "palign";
                } else {
                    s.block = v
                }
            }
            "fill" => {
                c.ident();
                c.want("=")?;
                s.fill = Some(konst(&c.expr()?)? as u16);
            }
            "page" => {
                c.ident();
                c.eat("=");
                s.load.page = Some(konst(&c.prim()?)? as u16);
            }
            "type" => {
                c.ident();
                c.want("=")?;
                match c.ident().unwrap_or_default().to_ascii_uppercase().as_str() {
                    "NOLOAD" | "DSECT" => s.noload = true,
                    "COPY" => s.copy = true,
                    t => return c.err(format!("unknown section type '{t}'")),
                }
            }
            "start" | "run_start" | "end" | "run_end" | "size" | "run_size" => {
                c.ident();
                if !c.eat("(") {
                    c.i = save;
                    return Ok(false);
                }
                let Some(n) = c.ident() else { return c.err("symbol expected") };
                c.want(")")?;
                match k.trim_start_matches("run_") {
                    "start" => s.start.push(n),
                    "end" => s.end.push(n),
                    _ => s.size.push(n),
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn ranges(c: &mut Cur, p: &mut Place) -> Res<()> {
        c.ws();
        if c.b.get(c.i).map_or(false, |x| x.is_ascii_digit()) {
            p.addr = Some(c.expr()?);
        } else {
            loop {
                match c.ident() {
                    Some(n) => p.ranges.push(n),
                    None => return c.err("memory range expected"),
                }
                if !c.eat("|") {
                    break;
                }
            }
        }
        if c.kw("PAGE") {
            c.eat("=");
            p.page = Some(konst(&c.prim()?)? as u16);
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- linking

struct Obj {
    /// "file.obj" or "lib.lib<member.obj>"
    name: String,
    o: Object,
}

/// Placement of one input section.
#[derive(Clone, Copy, Debug)]
struct Loc {
    out: usize,
    off: u32,
}

struct Out {
    name: String,
    parts: Vec<Part>,
    size: u32,
    align: u32,
    flags: u32,
    paddr: u32,
    vaddr: u32,
    page: u16,
    fill: u16,
    syms: Vec<(String, u32)>,
}
enum Part {
    In(usize, usize, u32),
}

#[derive(Clone, Debug)]
enum GSym {
    /// defined in object, symbol index
    Obj(usize, usize),
    /// output section + byte offset
    Out(usize, u32),
    Abs(u32),
}

pub struct Linked {
    pub object: Object,
    pub map: String,
    pub warnings: Vec<String>,
}

fn glob(p: &str, s: &str) -> bool {
    let (p, s) = (p.as_bytes(), s.as_bytes());
    let (mut i, mut j, mut star) = (0, 0, None);
    while j < s.len() {
        if i < p.len() && p[i] == b'*' {
            star = Some((i, j));
            i += 1;
        } else if i < p.len() && (p[i] == b'?' || p[i] == s[j]) {
            i += 1;
            j += 1;
        } else if let Some((a, b)) = star {
            i = a + 1;
            j = b + 1;
            star = Some((a, b + 1));
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == b'*')
}

fn sect_match(p: &str, s: &str) -> bool {
    glob(p, s) || s.starts_with(p) && s.as_bytes().get(p.len()) == Some(&b':')
}

fn file_match(p: &str, name: &str) -> bool {
    if p == "*" {
        return true;
    }
    let base = |s: &str| s.rsplit(['/', '\\']).next().unwrap_or(s).to_string();
    match p.strip_suffix('>').and_then(|q| q.split_once('<')) {
        Some((l, m)) => match name.strip_suffix('>').and_then(|q| q.split_once('<')) {
            Some((nl, nm)) => (l.is_empty() || glob(&base(l), &base(nl))) && glob(m, nm),
            None => false,
        },
        None => {
            let (f, _) = name.split_once('<').unwrap_or((name, ""));
            glob(p, f) || glob(&base(p), &base(f))
        }
    }
}

impl MemRange {
    /// First-fit allocation; `cross` forbids crossing a multiple of that size.
    fn find(&self, size: u32, align: u32, cross: u32) -> Option<u32> {
        for (s, e) in &self.free {
            let mut a = (*s as u64 + align as u64 - 1) & !(align as u64 - 1);
            if cross != 0 && size > 0 && size <= cross && a / cross as u64 != (a + size as u64 - 1) / cross as u64 {
                a = (a / cross as u64 + 1) * cross as u64;
            }
            if a + size as u64 <= *e as u64 && a >= *s as u64 {
                return Some(a as u32);
            }
        }
        None
    }
    fn room(&self) -> u32 {
        self.free.iter().map(|f| f.1 - f.0).max().unwrap_or(0)
    }
    fn take(&mut self, a: u32, size: u32) {
        let (b, mut n) = (a + size, vec![]);
        for (s, e) in self.free.drain(..) {
            if b <= s || a >= e {
                n.push((s, e));
                continue;
            }
            if s < a {
                n.push((s, a));
            }
            if b < e {
                n.push((b, e));
            }
        }
        self.free = n;
    }
}

/// 64K-word data page, in bytes
const DPAGE: u32 = 0x20000;

struct Linker {
    opt: Options,
    objs: Vec<Obj>,
    globals: HashMap<String, GSym>,
    undefined: Vec<(String, usize)>,
    loc: HashMap<(usize, usize), Loc>,
    outs: Vec<Out>,
    warnings: Vec<String>,
    errors: Vec<String>,
}

/// Link; returns the image with the output and map file names (command files may set them).
pub fn link(opt: Options) -> Result<(Linked, String, Option<String>), Vec<String>> {
    let mut l = Linker {
        opt,
        objs: vec![],
        globals: HashMap::new(),
        undefined: vec![],
        loc: HashMap::new(),
        outs: vec![],
        warnings: vec![],
        errors: vec![],
    };
    let r = l.run();
    let names = (l.opt.out.clone(), l.opt.map.clone());
    r.map(|x| (x, names.0, names.1)).map_err(|e| {
        let mut v = std::mem::take(&mut l.errors);
        if !e.is_empty() {
            v.push(e);
        }
        v
    })
}

impl Linker {
    fn check(&self) -> Res<()> {
        if self.errors.is_empty() {
            Ok(())
        } else {
            Err(String::new())
        }
    }

    fn find_file(&self, n: &str, lib: bool) -> Option<PathBuf> {
        let mut names = vec![n.to_string()];
        if lib {
            names.push(format!("{n}.lib"));
            names.push(format!("lib{n}.a"));
        }
        let mut dirs = vec![PathBuf::new()];
        dirs.extend(self.opt.libdirs.iter().cloned());
        for v in ["C55X_C_DIR", "C55_LIB"] {
            if let Ok(d) = std::env::var(v) {
                dirs.extend(std::env::split_paths(&d));
            }
        }
        dirs.iter().flat_map(|d| names.iter().map(move |n| d.join(n))).find(|p| p.is_file())
    }

    fn add(&mut self, name: String, o: Object) {
        let oi = self.objs.len();
        for (si, y) in o.symbols.iter().enumerate() {
            if y.class != coff::C_EXT {
                continue;
            }
            if y.sect == 0 {
                self.undefined.push((y.name.clone(), oi));
                continue;
            }
            if y.name.starts_with("$TI_capability") {
                continue;
            }
            let v = if y.sect == -1 { GSym::Abs(y.value) } else { GSym::Obj(oi, si) };
            if let Some(old) = self.globals.get(&y.name) {
                if let (GSym::Abs(a), GSym::Abs(b)) = (old, &v) {
                    if a == b {
                        continue;
                    }
                }
                let first = if let GSym::Obj(p, _) = old { self.objs[*p].name.clone() } else { "linker command".into() };
                self.errors.push(format!("symbol '{}' defined in both {first} and {name}", y.name));
                continue;
            }
            self.globals.insert(y.name.clone(), v);
        }
        self.objs.push(Obj { name, o });
    }

    fn load(&mut self) -> Res<()> {
        for (n, v) in self.opt.defs.clone() {
            self.globals.insert(n, GSym::Abs(v));
        }
        let mut libs: Vec<(String, Vec<Option<(String, Object)>>, HashMap<String, usize>)> = vec![];
        let mut i = 0;
        // command files may add inputs while we iterate
        while i < self.opt.inputs.len() {
            let inp = self.opt.inputs[i].clone();
            i += 1;
            let (n, lib) = match &inp {
                Input::File(f) => (f, false),
                Input::Lib(f) => (f, true),
                Input::Data(f, _) => (f, false),
            };
            let (disp, b) = if let Input::Data(n, d) = &inp {
                (n.clone(), d.to_vec())
            } else if let Some(p) = self.find_file(n, lib) {
                (p.display().to_string(), std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?)
            } else if n == crate::rt::NAME || lib && (n == "c" || ti_rts(n)) {
                (crate::rt::NAME.to_string(), crate::rt::library()?)
            } else {
                self.errors.push(format!("cannot find {}'{n}'", if lib { "library " } else { "" }));
                continue;
            };
            if ar::is_archive(&b) {
                let mut index = HashMap::new();
                let mut mem = vec![];
                for m in ar::parse(&b).map_err(|e| format!("{disp}: {e}"))? {
                    let o = Object::parse(&m.data).map_err(|e| format!("{disp}({}): {e}", m.name))?;
                    for y in &o.symbols {
                        if y.class == coff::C_EXT && y.sect != 0 && !y.name.starts_with("$TI_") {
                            index.entry(y.name.clone()).or_insert(mem.len());
                        }
                    }
                    mem.push(Some((m.name, o)));
                }
                libs.push((disp, mem, index));
            } else if coff::is_coff(&b) {
                let o = Object::parse(&b).map_err(|e| format!("{disp}: {e}"))?;
                if o.flags & coff::F_EXEC != 0 {
                    return Err(format!("{disp}: already linked"));
                }
                self.add(disp, o);
            } else if b.iter().take(512).all(|c| *c != 0) {
                let t = String::from_utf8_lossy(&b).into_owned();
                self.opt.command_file(&disp, &t)?;
            } else {
                return Err(format!("{disp}: unknown file format"));
            }
        }
        if self.opt.cmode != CMode::None {
            self.opt.entry.get_or_insert("_c_int00".into());
        }
        let mut want: Vec<String> = self.opt.undef.clone();
        want.extend(self.opt.entry.clone());
        // resolve references from libraries until nothing changes
        loop {
            want.extend(self.undefined.iter().map(|u| u.0.clone()));
            let mut pull = None;
            'f: for n in want.drain(..) {
                if self.globals.contains_key(&n) {
                    continue;
                }
                for (li, l) in libs.iter().enumerate() {
                    if let Some(&m) = l.2.get(&n) {
                        if l.1[m].is_some() {
                            pull = Some((li, m));
                            break 'f;
                        }
                    }
                }
            }
            let Some((li, m)) = pull else { break };
            let (n, o) = libs[li].1[m].take().unwrap();
            let name = format!("{}<{n}>", libs[li].0);
            self.add(name, o);
            want = self.opt.undef.clone();
            want.extend(self.opt.entry.clone());
        }
        Ok(())
    }

    /// Sections reachable from unconditional ones.
    fn live(&self) -> HashSet<(usize, usize)> {
        let mut live = HashSet::new();
        let mut work = vec![];
        let skip = |s: &Section| s.flags & coff::STYP_COPY != 0;
        for (oi, o) in self.objs.iter().enumerate() {
            for (si, s) in o.o.sections.iter().enumerate() {
                if !skip(s) && (!self.opt.gc || s.flags & coff::STYP_CLINK == 0) {
                    work.push((oi, si));
                }
            }
        }
        for n in self.opt.undef.iter().chain(&self.opt.entry) {
            if let Some(GSym::Obj(o, y)) = self.globals.get(n) {
                let s = self.objs[*o].o.symbols[*y].sect;
                if s > 0 {
                    work.push((*o, s as usize - 1));
                }
            }
        }
        while let Some((oi, si)) = work.pop() {
            if !live.insert((oi, si)) {
                continue;
            }
            for r in &self.objs[oi].o.sections[si].relocs {
                if r.ty >= 0x4000 && r.ty != rel::PUSH || r.sym == u32::MAX {
                    continue;
                }
                if let Some((o, s)) = self.target_section(oi, r.sym as usize) {
                    work.push((o, s));
                }
            }
        }
        live
    }

    fn target_section(&self, oi: usize, sym: usize) -> Option<(usize, usize)> {
        let y = self.objs[oi].o.symbols.get(sym)?;
        if y.sect > 0 {
            return Some((oi, y.sect as usize - 1));
        }
        if y.sect == 0 {
            if let Some(GSym::Obj(o, s)) = self.globals.get(&y.name) {
                let t = self.objs[*o].o.symbols[*s].sect;
                if t > 0 {
                    return Some((*o, t as usize - 1));
                }
            }
        }
        None
    }

    fn run(&mut self) -> Res<Linked> {
        self.load()?;
        self.check()?;
        self.reserve_c()?;
        let live = self.live();
        self.layout(&live)?;
        self.check()?;
        self.define_c()?;
        self.report_undefined(&live);
        self.check()?;
        self.output(&live)
    }

    /// Linker-created .stack/.sysstack/.sysmem space and the size symbols of the C environment.
    fn reserve_c(&mut self) -> Res<()> {
        let sizes = [(".stack", self.opt.stack, "__STACK_SIZE"), (".sysstack", self.opt.sysstack, "__SYSSTACK_SIZE"), (".sysmem", self.opt.heap, "__SYSMEM_SIZE")];
        for (n, size, sym) in sizes {
            let used = self.objs.iter().any(|o| o.o.sections.iter().any(|s| s.name == n));
            if used {
                // the size applies to the whole output section: grow the last contribution
                let total: u32 = self.objs.iter().flat_map(|o| &o.o.sections).filter(|s| s.name == n).map(|s| s.size).sum();
                let s = self.objs.iter_mut().flat_map(|o| &mut o.o.sections).filter(|s| s.name == n).last().unwrap();
                if total < size {
                    s.size += (size - total + 1) & !1;
                }
            }
            self.globals.entry(sym.into()).or_insert(GSym::Abs(size));
        }
        Ok(())
    }

    fn define_c(&mut self) -> Res<()> {
        let find = |outs: &[Out], n: &str| outs.iter().position(|o| o.name == n);
        let cinit = match (find(&self.outs, ".cinit"), &self.opt.cmode) {
            (Some(i), CMode::Rom | CMode::None) => GSym::Out(i, 0),
            _ => GSym::Abs(u32::MAX),
        };
        for n in ["cinit", "___cinit__"] {
            self.globals.entry(n.into()).or_insert(cinit.clone());
        }
        for (n, s, end) in [("___text__", ".text", false), ("etext", ".text", true), ("___etext__", ".text", true), ("___bss__", ".bss", false), ("end", ".bss", true), ("___end__", ".bss", true), ("___data__", ".data", false), ("edata", ".data", true), ("___edata__", ".data", true), ("___c_args__", ".args", false), ("pinit", ".pinit", false), ("___pinit__", ".pinit", false), ("__STACK_END", ".stack", true)] {
            let v = match find(&self.outs, s) {
                Some(i) => GSym::Out(i, if end { self.outs[i].size } else { 0 }),
                None => GSym::Abs(u32::MAX),
            };
            self.globals.entry(n.into()).or_insert(v);
        }
        // the start-up code clears one range
        if self.outs.iter().any(|o| o.name == ".bss.1") && self.objs.iter().any(|o| o.o.symbols.iter().any(|y| y.name == "___bss__")) {
            self.warnings.push(".bss is split over several ranges: the start-up code does not clear it".into());
        }
        // section-relative and global assignments from the command file
        for i in 0..self.outs.len() {
            for (n, off) in std::mem::take(&mut self.outs[i].syms) {
                self.globals.insert(n, GSym::Out(i, off));
            }
        }
        for (n, e) in self.opt.assigns.clone() {
            let v = cval(&e, 0, &|s| self.addr(s).map(|a| a as i64))?;
            self.globals.insert(n, GSym::Abs(v as u32));
        }
        Ok(())
    }

    /// Final byte address of a global symbol.
    fn addr(&self, n: &str) -> Option<u32> {
        match self.globals.get(n)? {
            GSym::Abs(v) => Some(*v),
            GSym::Out(o, off) => Some(self.outs[*o].vaddr + off),
            GSym::Obj(o, y) => {
                let y = &self.objs[*o].o.symbols[*y];
                let k = (*o, y.sect as usize - 1);
                if self.objs[*o].o.sections[k.1].size == 0 && !self.loc.contains_key(&k) {
                    return Some(0); // e.g. the heap when its size is 0
                }
                let l = self.loc.get(&k)?;
                Some(self.outs[l.out].vaddr + l.off + y.value)
            }
        }
    }

    fn report_undefined(&mut self, live: &HashSet<(usize, usize)>) {
        let mut seen: BTreeMap<String, String> = BTreeMap::new();
        for &(oi, si) in live {
            let o = &self.objs[oi];
            for r in &o.o.sections[si].relocs {
                if r.ty >= 0x4000 && r.ty != rel::PUSH {
                    continue;
                }
                if let Some(y) = o.o.symbols.get(r.sym as usize) {
                    if y.sect == 0 && !self.globals.contains_key(&y.name) {
                        seen.entry(y.name.clone()).or_insert(o.name.clone());
                    }
                }
            }
        }
        for n in self.opt.undef.iter().chain(&self.opt.entry) {
            if !self.globals.contains_key(n) {
                seen.entry(n.clone()).or_insert("command line".into());
            }
        }
        for (n, f) in seen {
            self.errors.push(format!("undefined symbol '{n}', first referenced in {f}"));
        }
    }

    fn layout(&mut self, live: &HashSet<(usize, usize)>) -> Res<()> {
        if self.opt.mem.is_empty() {
            // MMRs live in the first 0xC0 bytes
            for (name, org, len) in [("MEM", 0xc0u32, 0xffff40 - 0x100u32), ("VEC", 0xffff00, 0x100)] {
                self.opt.mem.push(MemRange { name: name.into(), page: 0, org, len, attr: String::new(), fill: None, free: vec![(org, org + len)] });
            }
        }
        let mut order: Vec<(usize, usize)> = live.iter().copied().collect();
        order.sort_unstable();
        let mut used: HashSet<(usize, usize)> = HashSet::new();
        let mut specs = self.opt.secs.clone();
        // which inputs go where; explicit file patterns win over the default "*(name)"
        let mut lists: Vec<Vec<(usize, usize)>> = vec![vec![]; specs.len()];
        let mut flows: Vec<Vec<FlowItem>> = specs.iter().map(|_| vec![]).collect();
        for pass in 0..2 {
            for (i, s) in specs.iter().enumerate() {
                let simple = s.items.is_empty();
                if simple != (pass == 1) {
                    continue;
                }
                if simple {
                    for k in &order {
                        if !used.contains(k) && sect_match(&s.name, &self.objs[k.0].o.sections[k.1].name) {
                            used.insert(*k);
                            lists[i].push(*k);
                            flows[i].push(FlowItem::In(*k));
                        }
                    }
                    continue;
                }
                for it in &s.items {
                    match it {
                        Item::In { file, sects } => {
                            for p in sects {
                                for k in &order {
                                    if !used.contains(k) && sect_match(p, &self.objs[k.0].o.sections[k.1].name) && file_match(file, &self.objs[k.0].name) {
                                        used.insert(*k);
                                        lists[i].push(*k);
                                        flows[i].push(FlowItem::In(*k));
                                    }
                                }
                            }
                        }
                        Item::Set(n, e) => flows[i].push(FlowItem::Set(n.clone(), e.clone())),
                        Item::Dot(e) => flows[i].push(FlowItem::Dot(e.clone())),
                    }
                }
            }
        }
        // sections without a specification keep their base name
        for k in &order {
            if used.contains(k) {
                continue;
            }
            let s = &self.objs[k.0].o.sections[k.1];
            if s.size == 0 {
                continue;
            }
            let base = s.name.split(':').next().unwrap().to_string();
            let i = match specs.iter().position(|x| x.name == base && x.items.is_empty()) {
                Some(i) => i,
                None => {
                    specs.push(OutSpec { name: base, ..Default::default() });
                    lists.push(vec![]);
                    flows.push(vec![]);
                    specs.len() - 1
                }
            };
            lists[i].push(*k);
            flows[i].push(FlowItem::In(*k));
        }
        // fixed addresses first, then everything else in command-file order
        let mut idx: Vec<usize> = (0..specs.len()).collect();
        idx.sort_by_key(|i| {
            let r = specs[*i].group.unwrap_or(*i);
            (specs[r].load.addr.is_none(), specs[r].load.ranges.is_empty(), r, *i)
        });
        let mut group_next: HashMap<usize, u32> = HashMap::new();
        for i in idx {
            self.place(&specs[i], i, &flows[i], &mut group_next)?;
        }
        if !self.errors.is_empty() {
            return Err(std::mem::take(&mut self.errors).join("\n"));
        }
        self.outs.sort_by_key(|o| (o.page, o.vaddr));
        self.loc.clear();
        for (oi, o) in self.outs.iter().enumerate() {
            for Part::In(a, b, off) in &o.parts {
                self.loc.insert((*a, *b), Loc { out: oi, off: *off });
            }
        }
        Ok(())
    }

    /// Lay out the pieces of an output section, returning (parts, symbols, size, align, flags).
    fn build(&self, flow: &[FlowItem], blocked: bool) -> Res<(Vec<Part>, Vec<(String, u32)>, u32, u32, u32)> {
        let (mut parts, mut syms, mut pos, mut align, mut flags) = (vec![], vec![], 0u32, 1u32, 0u32);
        for f in flow {
            match f {
                FlowItem::In((o, s)) => {
                    let s_ = &self.objs[*o].o.sections[*s];
                    let mut a = s_.align();
                    if !s_.is_text() {
                        a = a.max(2);
                    }
                    pos = (pos + a - 1) & !(a - 1);
                    if blocked && s_.size > 0 && s_.size <= DPAGE && pos / DPAGE != (pos + s_.size - 1) / DPAGE {
                        pos = (pos / DPAGE + 1) * DPAGE;
                    }
                    parts.push(Part::In(*o, *s, pos));
                    pos += s_.size;
                    align = align.max(a);
                    flags |= s_.flags & (coff::STYP_TEXT | coff::STYP_DATA | coff::STYP_BSS | coff::STYP_VECTOR);
                }
                FlowItem::Set(n, e) => {
                    let v = cval(e, pos, &|_| None)?;
                    syms.push((n.clone(), v as u32));
                }
                FlowItem::Dot(e) => {
                    let v = cval(e, pos, &|_| None)? as u32;
                    if v < pos {
                        let last = match parts.last() {
                            Some(Part::In(o, x, _)) => format!(" after {} ({})", self.objs[*o].name, self.objs[*o].o.sections[*x].name),
                            None => String::new(),
                        };
                        return Err(format!("the location counter cannot move backwards ({pos:#x} to {v:#x}{last})"));
                    }
                    pos = v;
                }
            }
        }
        Ok((parts, syms, pos, align, flags))
    }

    fn place(&mut self, s: &OutSpec, i: usize, flow: &[FlowItem], group: &mut HashMap<usize, u32>) -> Res<()> {
        let (parts, syms, size, align, mut flags) = self.build(flow, false)?;
        if parts.is_empty() && size == 0 && syms.is_empty() && s.start.is_empty() && s.end.is_empty() {
            return Ok(());
        }
        // code dominates; data + bss is initialized data
        if flags & coff::STYP_TEXT != 0 {
            flags &= !(coff::STYP_DATA | coff::STYP_BSS);
        } else if flags & coff::STYP_DATA != 0 {
            flags &= !coff::STYP_BSS;
        } else if flags == 0 {
            flags = coff::STYP_BSS;
        }
        if s.noload {
            flags |= coff::STYP_NOLOAD;
        }
        let align = align.max(s.align).max(1);
        let pad = |n: u32| if s.palign { (n + s.align - 1) & !(s.align - 1) } else { n };
        let size = pad(size);
        let is_data = flags & coff::STYP_TEXT == 0;
        let cross = if s.block != 0 { s.block } else if is_data && size <= DPAGE { DPAGE } else { 0 };
        let mk = |name: String, parts, size, addr: (u32, u16), syms| Out {
            name,
            parts,
            size,
            align,
            flags,
            paddr: addr.0,
            vaddr: addr.0,
            page: addr.1,
            fill: s.fill.unwrap_or(0),
            syms,
        };
        let mut addr = None;
        if s.copy {
            addr = Some((0, 0));
        } else if s.group.map_or(false, |g| g != i) {
            let g = s.group.unwrap();
            let pos = group.get(&g).copied().unwrap_or(0);
            let a = (pos + align - 1) & !(align - 1);
            self.take(a, size, 0, &s.name)?;
            group.insert(g, a + size);
            addr = Some((a, 0));
        } else if s.load.split && size > 0 && !self.fits_somewhere(&s.load, size, align, cross) {
            // distribute the input sections over the listed ranges; one that does not fit leaves the gap to later ones,
            // unless the order matters because of symbols or address assignments in between
            let mut rest: Vec<FlowItem> = flow.to_vec();
            let ordered = flow.iter().any(|f| !matches!(f, FlowItem::In(_)));
            let mut n = 0;
            for r in s.load.ranges.clone() {
                loop {
                    let Some(m) = self.opt.mem.iter().find(|m| m.name == r) else { return Err(format!("section '{}': unknown memory range '{r}'", s.name)) };
                    let page = m.page;
                    let (mut taken, mut left, mut best) = (vec![], vec![], None);
                    for (k, f) in rest.iter().enumerate() {
                        taken.push(f.clone());
                        let mut b = self.build(&taken, is_data)?;
                        b.2 = pad(b.2);
                        b.3 = b.3.max(s.align);
                        if let Some(a) = m.find(b.2, b.3, if is_data && b.2 <= DPAGE { DPAGE } else { 0 }) {
                            best = Some((a, b));
                            continue;
                        }
                        taken.pop();
                        if ordered {
                            left.extend(rest[k..].iter().cloned());
                            break;
                        }
                        left.push(f.clone());
                    }
                    let Some((a, b)) = best else { break };
                    n += 1;
                    self.take(a, b.2, page, &s.name)?;
                    self.outs.push(mk(format!("{}.{n}", s.name), b.0, b.2, (a, page), b.1));
                    rest = left;
                    if rest.is_empty() {
                        return Ok(());
                    }
                }
            }
            let FlowItem::In((o, x)) = rest[0].clone() else { return Err(format!("cannot place section '{}'", s.name)) };
            let q = &self.objs[o].o.sections[x];
            self.errors.push(format!("section '{}': '{}' of {} ({:#x} bytes) does not fit in {}", s.name, q.name, self.objs[o].name, q.size, s.load.ranges.join("|")));
            return Ok(());
        }
        let addr = match addr {
            Some(a) => a,
            None => match self.alloc(&s.load, size, align, cross, flags, &s.name)? {
                Some(a) => a,
                None => return Ok(()),
            },
        };
        let mut out = mk(s.name.clone(), parts, size, addr, syms);
        if s.copy {
            out.flags |= coff::STYP_COPY;
        }
        if let Some(r) = &s.run {
            let Some(a) = self.alloc(r, size, align, cross, flags, &s.name)? else { return Ok(()) };
            out.vaddr = a.0;
        }
        if s.fill.is_none() {
            let m = self.opt.mem.iter().find(|m| m.page == out.page && out.paddr >= m.org && out.paddr - m.org < m.len);
            out.fill = m.and_then(|m| m.fill).unwrap_or(0);
        }
        if s.group == Some(i) {
            group.insert(i, out.vaddr + size);
        }
        for n in &s.start {
            out.syms.push((n.clone(), 0));
        }
        for n in &s.end {
            out.syms.push((n.clone(), size));
        }
        for n in &s.size {
            self.globals.insert(n.clone(), GSym::Abs(size));
        }
        self.outs.push(out);
        Ok(())
    }

    fn take(&mut self, a: u32, size: u32, page: u16, name: &str) -> Res<()> {
        if size == 0 {
            return Ok(());
        }
        for o in &self.outs {
            if o.page == page && o.flags & coff::STYP_COPY == 0 && o.size > 0 && a < o.vaddr + o.size && o.vaddr < a + size {
                self.errors.push(format!("section '{name}' at {a:#x} overlaps '{}'", o.name));
                return Ok(());
            }
        }
        for m in self.opt.mem.iter_mut().filter(|m| m.page == page) {
            m.take(a, size);
        }
        Ok(())
    }

    fn fits_somewhere(&self, p: &Place, size: u32, align: u32, cross: u32) -> bool {
        self.opt.mem.iter().any(|m| p.ranges.contains(&m.name) && m.find(size, align, cross).is_some())
    }

    fn alloc(&mut self, p: &Place, size: u32, align: u32, cross: u32, flags: u32, name: &str) -> Res<Option<(u32, u16)>> {
        let page = p.page.unwrap_or(0);
        if let Some(e) = &p.addr {
            let a = konst(e)? as u32;
            if a & (align - 1) != 0 {
                self.errors.push(format!("section '{name}': address {a:#x} is not aligned to {align} bytes"));
                return Ok(None);
            }
            self.take(a, size, page, name)?;
            return Ok(Some((a, page)));
        }
        for r in &p.ranges {
            if !self.opt.mem.iter().any(|m| m.name == *r) {
                return Err(format!("section '{name}': unknown memory range '{r}'"));
            }
        }
        let cands: Vec<usize> = if p.ranges.is_empty() {
            let want = if flags & coff::STYP_TEXT != 0 { 'X' } else { 'R' };
            (0..self.opt.mem.len()).filter(|i| self.opt.mem[*i].page == page && (self.opt.mem[*i].attr.is_empty() || self.opt.mem[*i].attr.contains(want)) && !matches!(self.opt.mem[*i].name.as_str(), "VEC" | "MMR")).collect()
        } else {
            p.ranges.iter().filter_map(|r| self.opt.mem.iter().position(|m| m.name == *r && p.page.map_or(true, |g| g == m.page))).collect()
        };
        for i in &cands {
            if let Some(a) = self.opt.mem[*i].find(size, align, cross) {
                let page = self.opt.mem[*i].page;
                self.take(a, size, page, name)?;
                return Ok(Some((a, page)));
            }
        }
        let where_ = cands.iter().map(|i| format!("{} ({:#x} bytes free)", self.opt.mem[*i].name, self.opt.mem[*i].room())).collect::<Vec<_>>().join(", ");
        self.errors.push(format!("section '{name}' ({size:#x} bytes) does not fit in {}", if where_.is_empty() { "any memory range".into() } else { where_ }));
        Ok(None)
    }

    /// (final, assembly-time) natural-unit values of a relocation's symbol.
    fn sym_value(&self, oi: usize, sym: u32) -> Res<(i64, i64)> {
        let o = &self.objs[oi];
        let y = o.o.symbols.get(sym as usize).ok_or_else(|| format!("{}: bad symbol index in relocation", o.name))?;
        let nat = |text: bool, v: i64| if text { v } else { v / 2 };
        match y.sect {
            0 => {
                let v = match &self.globals[&y.name] {
                    GSym::Abs(v) => *v as i32 as i64,
                    GSym::Out(s, off) => nat(self.outs[*s].flags & coff::STYP_TEXT != 0, (self.outs[*s].vaddr + off) as i64),
                    GSym::Obj(t, q) => {
                        let s = self.objs[*t].o.symbols[*q].sect as usize - 1;
                        nat(self.objs[*t].o.sections[s].is_text(), self.addr(&y.name).ok_or_else(|| format!("{}: '{}' is in section '{}' of {}, which was not placed", o.name, y.name, self.objs[*t].o.sections[s].name, self.objs[*t].name))? as i64)
                    }
                };
                Ok((v, 0))
            }
            s if s > 0 => {
                let text = o.o.sections[s as usize - 1].is_text();
                if o.o.sections[s as usize - 1].size == 0 && !self.loc.contains_key(&(oi, s as usize - 1)) {
                    // an empty section that was not placed: any address will do
                    return Ok((0, 0));
                }
                let l = self.loc.get(&(oi, s as usize - 1)).ok_or_else(|| format!("{}: reference to a discarded section", o.name))?;
                Ok((nat(text, (self.outs[l.out].vaddr + l.off + y.value) as i64), nat(text, y.value as i64)))
            }
            _ => Ok((y.value as i32 as i64, y.value as i32 as i64)),
        }
    }

    fn relocate(&self, oi: usize, si: usize, data: &mut [u8], base: u32) -> Res<()> {
        let o = &self.objs[oi];
        let s = &o.o.sections[si];
        let mut st: Vec<i64> = vec![];
        for r in &s.relocs {
            let at = r.addr as usize;
            let bad = |m: &str| format!("{}: {}+{at:#x}: {m}", o.name, s.name);
            let get = |d: &[u8], n: usize| -> Res<i64> { Ok(d.get(at..at + n).ok_or_else(|| bad("relocation outside section"))?.iter().fold(0i64, |v, b| v << 8 | *b as i64)) };
            let put = |d: &mut [u8], n: usize, v: i64| {
                for k in 0..n {
                    d[at + k] = (v >> (8 * (n - 1 - k))) as u8;
                }
            };
            if r.ty >= 0x4000 && r.ty < 0x5000 {
                let mut pop = || st.pop().ok_or_else(|| bad("relocation stack underflow"));
                let v = match r.ty {
                    // without a symbol: the start of the section itself
                    rel::PUSH if r.sym == u32::MAX => base as i64 / if s.is_text() { 1 } else { 2 },
                    rel::PUSH => self.sym_value(oi, r.sym)?.0,
                    rel::PUSHSK => r.sym as i32 as i64,
                    rel::PUSHUK => r.sym as i64,
                    rel::PUSHPC => (base + r.addr) as i64,
                    rel::DUP => {
                        let a = pop()?;
                        st.push(a);
                        a
                    }
                    rel::NEG => -pop()?,
                    rel::NOTB => !pop()?,
                    rel::ULDFLD | rel::SLDFLD => {
                        let n = (r.sym >> 16 & 0xff) as usize / 8;
                        get(data, n)?
                    }
                    rel::USTFLD | rel::SSTFLD | rel::XSTFLD => {
                        let v = pop()?;
                        let (cont, size) = ((r.sym >> 16 & 0xff) as usize, r.sym >> 8 & 0xff);
                        let off = r.sym & 0xff;
                        if cont == 0 || cont % 8 != 0 || cont > 32 || size + off > cont as u32 {
                            return Err(bad("unsupported relocation field"));
                        }
                        let sh = cont as u32 - size - off;
                        let m = ((1i64 << size) - 1) << sh;
                        let old = get(data, cont / 8)?;
                        put(data, cont / 8, old & !m | (v << sh) & m);
                        continue;
                    }
                    t => {
                        let b = pop()?;
                        let a = pop()?;
                        let op = match t {
                            rel::ADD => "+",
                            rel::SUB => "-",
                            rel::MPY => "*",
                            rel::DIV => "/",
                            rel::MOD => "%",
                            rel::SR | rel::ASR => ">>",
                            rel::SL => "<<",
                            rel::AND => "&",
                            rel::OR => "|",
                            rel::XOR => "^",
                            _ => return Err(bad(&format!("unknown relocation operator {t:#x}"))),
                        };
                        let a = if t == rel::SR { a & 0xffff_ffff } else { a };
                        crate::expr::fold(op, a, b).ok_or_else(|| bad("division by zero"))?
                    }
                };
                st.push(v);
                continue;
            }
            if r.ty == rel::ABS {
                continue;
            }
            let delta = if r.sym == u32::MAX {
                let l = self.loc[&(oi, si)];
                let a = (self.outs[l.out].vaddr + l.off) as i64;
                if s.is_text() {
                    a
                } else {
                    a / 2
                }
            } else {
                let (n, old) = self.sym_value(oi, r.sym)?;
                n - old
            };
            let range = |v: i64, lo: i64, hi: i64| -> Res<i64> {
                if v < lo || v > hi {
                    let n = o.o.symbols.get(r.sym as usize).map_or("", |y| &y.name);
                    return Err(bad(&format!("relocation against '{n}' out of range ({v:#x})")));
                }
                Ok(v)
            };
            match r.ty {
                rel::REL24 => put(data, 3, range(get(data, 3)? + delta, 0, 0xffffff)?),
                rel::REL23 => {
                    let v = (get(data, 3)? + delta) & 0xffffff;
                    // -1 marks an absent table (___pinit__ and friends)
                    put(data, 3, if v == 0xffffff { 0x7fffff } else { range(v, 0, 0x7fffff)? })
                }
                rel::LONG => put(data, 4, get(data, 4)? + delta),
                rel::WORD | rel::K16U | rel::K16S => put(data, 2, get(data, 2)? + delta),
                rel::BYTE | rel::K8U | rel::K8S => put(data, 1, get(data, 1)? + delta),
                rel::DMA => {
                    let old = get(data, 1)?;
                    put(data, 1, (((old >> 1) + delta) & 0x7f) << 1 | old & 1);
                }
                rel::L16S | rel::L16U | rel::L8S | rel::L8U => {
                    let n = if matches!(r.ty, rel::L16S | rel::L16U) { 2 } else { 1 };
                    let old = get(data, n)?;
                    let bits = 8 * n as u32;
                    let old = (old << (64 - bits)) >> (64 - bits);
                    let v = old + delta - (base + r.addr) as i64 - n as i64;
                    let v = if matches!(r.ty, rel::L16S | rel::L8S) { range(v, -(1 << (bits - 1)), (1 << (bits - 1)) - 1)? } else { range(v, 0, (1 << bits) - 1)? };
                    put(data, n, v);
                }
                t => return Err(bad(&format!("unsupported relocation type {t:#x}"))),
            }
        }
        Ok(())
    }

    fn output(&mut self, live: &HashSet<(usize, usize)>) -> Res<Linked> {
        let mut ob = Object { flags: 0x1000 | coff::F_LARGE | coff::F_EXEC | coff::F_RELFLG, ..Default::default() };
        for o in &self.outs {
            let has = o.flags & coff::STYP_BSS == 0;
            let data = if has {
                let f = o.fill.to_be_bytes();
                let mut d: Vec<u8> = (0..o.size).map(|i| f[i as usize & 1]).collect();
                for Part::In(a, b, off) in &o.parts {
                    let s = &self.objs[*a].o.sections[*b];
                    if let Some(src) = &s.data {
                        let mut x = src.clone();
                        x.resize(s.size as usize, 0);
                        match self.relocate(*a, *b, &mut x, o.vaddr + off) {
                            Ok(()) => {}
                            Err(e) => self.errors.push(e),
                        }
                        d[*off as usize..*off as usize + x.len()].copy_from_slice(&x);
                    }
                }
                Some(d)
            } else {
                None
            };
            ob.sections.push(Section {
                name: o.name.clone(),
                paddr: o.paddr,
                vaddr: o.vaddr,
                size: o.size,
                data,
                flags: o.flags | o.align.trailing_zeros().min(15) << 8,
                page: o.page,
                ..Default::default()
            });
        }
        self.check()?;
        if let Some(e) = &self.opt.entry {
            ob.entry = self.addr(e).unwrap_or(0);
        }
        if !self.opt.strip {
            let mut names: Vec<&String> = self.globals.keys().collect();
            names.sort();
            let sec_of = |a: &GSym| -> Option<i16> {
                match a {
                    GSym::Abs(_) => Some(-1),
                    GSym::Out(o, _) => Some(*o as i16 + 1),
                    GSym::Obj(o, y) => self.loc.get(&(*o, self.objs[*o].o.symbols[*y].sect as usize - 1)).map(|l| l.out as i16 + 1),
                }
            };
            for (oi, o) in self.objs.iter().enumerate() {
                for y in o.o.symbols.iter().filter(|y| y.class == coff::C_LABEL && y.sect > 0) {
                    let k = (oi, y.sect as usize - 1);
                    if let (true, Some(l)) = (live.contains(&k), self.loc.get(&k)) {
                        ob.symbols.push(Symbol { name: y.name.clone(), value: self.outs[l.out].vaddr + l.off + y.value, sect: l.out as i16 + 1, ty: y.ty, class: coff::C_LABEL, aux: vec![] });
                    }
                }
            }
            for n in names {
                let g = &self.globals[n];
                if let (Some(sect), Some(value)) = (sec_of(g), self.addr(n)) {
                    ob.symbols.push(Symbol { name: n.clone(), value, sect, ty: 4, class: coff::C_EXT, aux: vec![] });
                }
            }
        }
        let map = self.map(&ob);
        Ok(Linked { object: ob, map, warnings: std::mem::take(&mut self.warnings) })
    }

    /// The link map, in the layout of the vendor's linker, which build scripts read.
    fn map(&self, ob: &Object) -> String {
        let line = "*".repeat(78);
        let mut m = format!("{line}\n               c55-ld {}, TMS320C55x COFF linker\n{line}\n\n", env!("CARGO_PKG_VERSION"));
        m += &format!("OUTPUT FILE NAME:   <{}>\n", self.opt.out);
        m += &format!("ENTRY POINT SYMBOL: \"{}\"  address: {:08x}\n", self.opt.entry.as_deref().unwrap_or(""), ob.entry);
        m += "\n\nMEMORY CONFIGURATION\n\n";
        m += "         name            origin    length      used     unused   attr    fill\n";
        m += "                         (bytes)   (bytes)    (bytes)   (bytes)\n";
        m += "----------------------  --------  ---------  --------  --------  ----  --------\n";
        let mut page = 0;
        for r in &self.opt.mem {
            if r.page != page {
                page = r.page;
                m += &format!("\nPAGE {page}:\n");
            }
            let free: u32 = r.free.iter().map(|f| f.1 - f.0).sum();
            m += &format!("  {:20}  {:08x}   {:08x}  {:08x}  {:08x}  RWIX\n", r.name, r.org, r.len, r.len - free, free);
        }
        m += "\n\nSECTION ALLOCATION MAP\n\n";
        m += " output                                        attributes/\n";
        m += "section   page  orgn(bytes) orgn(words) len(bytes) len(words)   input sections\n";
        m += "--------  ----  ----------- ----------- ---------- ----------   --------------\n";
        // code is counted in bytes, data in words; the other unit is in brackets
        let row = |code: bool, at: u32, n: u32| {
            if code {
                format!("{at:08x}  [ {:08x} ]  {n:08x}      *    ", at / 2)
            } else {
                format!("[ {at:08x} ]  {:08x}      *    {:08x}", at / 2, n.div_ceil(2))
            }
        };
        for o in &self.outs {
            let code = o.flags & coff::STYP_TEXT != 0;
            let run = if o.paddr != o.vaddr { format!("   LOAD ADDR = {:08x}", o.paddr) } else { String::new() };
            // tools that build images from the map clear these sections
            let empty = o.flags & coff::STYP_BSS != 0 && o.fill == 0 && o.size > 0 && ob.sections.iter().any(|s| s.name == o.name && s.vaddr == o.vaddr && s.data.is_none());
            m += &format!("{:9} 0  {}{}{run}\n", o.name, row(code, o.vaddr, o.size), if empty { "   UNINITIALIZED" } else { "" });
            for Part::In(a, b, off) in &o.parts {
                let s = &self.objs[*a].o.sections[*b];
                if s.size > 0 {
                    m += &format!("             {}   {} ({})\n", row(code, o.vaddr + off, s.size), self.objs[*a].name, s.name);
                }
            }
            m.push('\n');
        }
        let mut v: Vec<&Symbol> = ob.symbols.iter().filter(|y| y.class == coff::C_EXT).collect();
        for by_name in [true, false] {
            if by_name {
                v.sort_by_key(|y| &y.name);
            } else {
                v.sort_by_key(|y| (y.value, &y.name));
            }
            let order = if by_name { "ALPHABETICALLY BY Name" } else { "BY Symbol Address" };
            m += &format!("\nGLOBAL SYMBOLS: SORTED {order}\n\n(bytes)   (words)       name\n--------  --------      ----\n");
            for y in &v {
                let data = y.sect > 0 && !ob.sections[y.sect as usize - 1].is_text();
                m += &if data { format!("          {:08x}      {}\n", y.value / 2, y.name) } else { format!("{:08x}                {}\n", y.value, y.name) };
            }
        }
        m += &format!("\n[{} symbols]\n", v.len());
        m
    }
}

#[derive(Clone)]
enum FlowItem {
    In((usize, usize)),
    Set(String, Ex),
    Dot(Ex),
}

pub fn default_output(p: &str) -> String {
    Path::new(p).with_extension("out").display().to_string()
}
