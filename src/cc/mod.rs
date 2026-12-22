//! C compiler: C99 (without complex numbers, variable length arrays and 64-bit integers) to C55x assembly.
pub mod ast;
pub mod code;
pub mod gen;
pub mod inline;
pub mod intrin;
pub mod ir;
pub mod loops;
pub mod opt;
pub mod parse;
pub mod pp;
pub mod types;

use ast::{Data, Global, Item};
use std::path::PathBuf;

pub struct Options {
    pub include: Vec<PathBuf>,
    pub defines: Vec<(String, String)>,
    pub undefs: Vec<String>,
    pub opt: u8,
    /// every function in its own section, so that the linker can drop unused ones
    pub function_sections: bool,
    /// headers built into the program
    pub builtin: &'static [(&'static str, &'static str)],
}

impl Default for Options {
    fn default() -> Self {
        Options {
            include: vec![],
            defines: vec![],
            undefs: vec![],
            opt: 2,
            function_sections: false,
            builtin: crate::rt::HEADERS,
        }
    }
}

pub struct Output {
    pub text: String,
    pub warnings: Vec<String>,
    /// files read
    pub files: Vec<String>,
}

const PREDEF: &[(&str, &str)] = &[
    ("__STDC__", "1"),
    ("__STDC_VERSION__", "199901L"),
    ("__STDC_HOSTED__", "1"),
    ("__STDC_NO_COMPLEX__", "1"),
    ("__STDC_NO_VLA__", "1"),
    ("__C55OSS__", "1"),
    ("_TMS320C5XX", "1"),
    ("__TMS320C55X__", "1"),
    ("__LARGE_MODEL__", "1"),
    ("_INLINE", "1"),
    ("__CHAR_BIT__", "16"),
    ("__SIZE_T_TYPE__", "unsigned"),
    ("__PTRDIFF_T_TYPE__", "int"),
    ("__WCHAR_T_TYPE__", "unsigned"),
    // names that GCC defines
    ("__SIZE_TYPE__", "unsigned int"),
    ("__PTRDIFF_TYPE__", "int"),
    ("__INT16_TYPE__", "int"),
    ("__UINT16_TYPE__", "unsigned int"),
    ("__INT32_TYPE__", "long"),
    ("__UINT32_TYPE__", "unsigned long"),
    ("__INTPTR_TYPE__", "long"),
    ("__UINTPTR_TYPE__", "unsigned long"),
    ("__SCHAR_MAX__", "32767"),
    ("__SHRT_MAX__", "32767"),
    ("__INT_MAX__", "32767"),
    ("__LONG_MAX__", "2147483647L"),
    ("__LONG_LONG_MAX__", "549755813887LL"),
    ("__ORDER_LITTLE_ENDIAN__", "1234"),
    ("__ORDER_BIG_ENDIAN__", "4321"),
    ("__BYTE_ORDER__", "4321"),
    ("__SIZEOF_SHORT__", "1"),
    ("__SIZEOF_INT__", "1"),
    ("__SIZEOF_LONG__", "2"),
    ("__SIZEOF_LONG_LONG__", "4"),
    ("__SIZEOF_POINTER__", "2"),
    ("__SIZEOF_FLOAT__", "2"),
    ("__SIZEOF_DOUBLE__", "2"),
    ("__SIZEOF_SIZE_T__", "1"),
];

fn tokens(name: &str, src: &str, o: &Options) -> (Vec<String>, Vec<(pp::Pos, String)>, Result<Vec<pp::Tok>, pp::Error>) {
    let mut d: Vec<(String, String)> = PREDEF.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    d.extend(o.defines.iter().cloned());
    let mut p = pp::Pp::new(&o.include, o.builtin, &d);
    o.undefs.iter().for_each(|u| p.undef(u));
    p.run(name, src)
}

fn show(files: &[String], p: pp::Pos, m: &str) -> String {
    match files.get(p.file as usize) {
        Some(f) if p.line > 0 => format!("{f}:{}: {m}", p.line),
        _ => m.to_string(),
    }
}

pub fn preprocess(name: &str, src: &str, o: &Options) -> Result<Output, Vec<String>> {
    let (files, w, t) = tokens(name, src, o);
    let warnings = w.iter().map(|(p, m)| show(&files, *p, m)).collect();
    match t {
        Ok(t) => Ok(Output { text: pp::print(&files, &t), warnings, files }),
        Err(e) => Err(vec![show(&files, e.0, &e.1)]),
    }
}

pub fn compile(name: &str, src: &str, o: &Options) -> Result<Output, Vec<String>> {
    let (files, w, t) = tokens(name, src, o);
    let mut warnings: Vec<String> = w.iter().map(|(p, m)| show(&files, *p, m)).collect();
    let fail = |e: pp::Error| vec![show(&files, e.0, &e.1)];
    let mut t = t.map_err(fail)?;
    parse::drop_near_far(&mut t);
    let mut p = parse::Parser::new(&t);
    let r = p.unit();
    warnings.extend(p.warnings.iter().map(|(p, m)| show(&files, *p, m)));
    r.map_err(fail)?;
    let mut s = format!("; {name}\n\t.cpl_on\n\t.arms_on\n");
    // all functions first, then the text
    let mut units = vec![];
    let mut consts = vec![];
    for i in &p.items {
        if let Item::Func(f) = i {
            let (ir, c) = gen::lower(f).map_err(fail)?;
            units.push(inline::Unit { f: ir, is_static: f.is_static, plain: !f.attr.weak && f.attr.section.is_none(), noinline: f.attr.noinline, inline: f.attr.inline, pinned: f.attr.used });
            consts.push(c);
        }
    }
    let mut keep = vec![true; units.len()];
    if o.opt >= 2 {
        pin(&p.items, &mut units);
        inline::run(&mut units, o.opt >= 3);
        keep = needed(&units);
    }
    // the constants of an expanded function are used where its body went
    let mut used = vec![];
    units.iter().zip(&keep).filter(|x| *x.1).for_each(|(u, _)| inline::referenced(&u.f, &mut used));
    let mut units = units.into_iter().zip(consts).zip(keep);
    for (n, i) in p.items.iter().enumerate() {
        match i {
            Item::Asm(t) => s += &format!("{t}\n"),
            Item::Extern(n) => s += &format!("\t.global _{n}\n"),
            Item::Str(n, w) => {
                s += &format!("\t.sect \".const:_{n}\"\n\t.clink\n_{n}:\n");
                words(&mut s, w);
            }
            Item::Global(g) => global(&mut s, g),
            Item::Func(f) => {
                let ((unit, consts), keep) = units.next().unwrap();
                let mut ir = unit.f;
                for (l, w) in consts {
                    if keep || used.contains(&l) {
                        s += &format!("\t.sect \".const:_{l}\"\n\t.clink\n\t.align 2\n_{l}:\n");
                        words(&mut s, &w);
                    }
                }
                if !keep {
                    continue;
                }
                opt::run(&mut ir, o.opt);
                let body = code::emit(&ir, &format!("L{n}")).map_err(|m| vec![show(&files, f.pos, &m)])?;
                s += "\n";
                match &f.attr.section {
                    Some(x) => s += &format!("\t.sect \"{x}\"\n"),
                    None if o.function_sections => s += &format!("\t.sect \".text:_{}\"\n\t.clink\n", f.name),
                    None => s += "\t.text\n",
                }
                if !f.is_static {
                    s += &format!("\t.global _{}\n", f.name);
                }
                s += &format!("_{}:\n{body}", f.name);
            }
        }
    }
    Ok(Output { text: s, warnings, files })
}

/// Mark the functions that data or assembly text refers to.
fn pin(items: &[Item], units: &mut [inline::Unit]) {
    let mut roots: Vec<String> = vec![];
    let mut text = String::new();
    for i in items {
        match i {
            Item::Asm(t) => text += t,
            Item::Global(g) => {
                for d in g.init.iter().flatten() {
                    if let Data::Addr(l, _) | Data::Addr16(l, _) = d {
                        roots.push(l.clone());
                    }
                }
            }
            _ => {}
        }
    }
    for i in units.iter().flat_map(|u| &u.f.blocks).flat_map(|b| &b.ins) {
        if let ir::I::Asm(t) = i {
            text += t;
        }
    }
    for u in units {
        u.pinned |= roots.contains(&u.f.name) || text.contains(&format!("_{}", u.f.name));
    }
}

/// Static functions that nothing refers to any more are left out.
fn needed(units: &[inline::Unit]) -> Vec<bool> {
    let mut keep: Vec<bool> = units.iter().map(|u| !u.is_static || !u.plain || u.f.interrupt || u.pinned).collect();
    let mut todo: Vec<usize> = (0..units.len()).filter(|k| keep[*k]).collect();
    while let Some(k) = todo.pop() {
        let mut r = vec![];
        inline::referenced(&units[k].f, &mut r);
        for (k, u) in units.iter().enumerate() {
            if !keep[k] && r.contains(&u.f.name) {
                keep[k] = true;
                todo.push(k);
            }
        }
    }
    keep
}

fn words(s: &mut String, w: &[u16]) {
    for c in w.chunks(12) {
        *s += &format!("\t.word {}\n", c.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", "));
    }
}

/// Constant values, `cinit` giving fields instead of aligned longs.
fn data(s: &mut String, d: &[Data], cinit: bool) {
    let mut run: Vec<u16> = vec![];
    for x in d {
        if let Data::Word(w) = x {
            run.push(*w);
            continue;
        }
        words(s, &std::mem::take(&mut run));
        let off = |o: i64| if o != 0 { format!("{o:+}") } else { String::new() };
        match x {
            Data::Zero(0) => {}
            Data::Zero(n) if cinit => words(s, &vec![0; *n as usize]),
            Data::Zero(n) => *s += &format!("\t.space {}\n", n * 16),
            Data::Addr(l, o) => *s += &format!("\t.field _{l}{}, 32\n", off(*o)),
            Data::Addr16(l, o) => *s += &format!("\t.field _{l}{}, 16\n", off(*o)),
            Data::Word(_) => unreachable!(),
        }
    }
    words(s, &run);
}

fn global(s: &mut String, g: &Global) {
    let (n, size) = (&g.name, g.ty.size());
    // arrays are aligned to two words, as the ABI asks
    let al = g.attr.align.unwrap_or(0).max(if size > 1 { 2 } else { 1 }).max(g.ty.align());
    let mut t = &g.ty;
    let mut konst = t.q & types::CONST != 0;
    while let types::K::Arr(e, _) = &t.k {
        t = e;
        konst |= t.q & types::CONST != 0;
    }
    if g.ty.q & types::IOPORT != 0 {
        // I/O space is laid out by the linker command file
        *s += &format!("_{n}\t.usect \".ioport\", {size}, 0, {al}\n");
        if !g.is_static {
            *s += &format!("\t.global _{n}\n");
        }
        return;
    }
    if !g.is_static {
        *s += &format!("\t.global _{n}\n");
    }
    if let (Some(d), true) = (&g.init, konst && t.q & types::VOLATILE == 0) {
        match &g.attr.section {
            Some(x) => *s += &format!("\t.sect \"{x}\"\n"),
            None => {
                *s += &format!("\t.sect \".const:_{n}\"\n");
                // tables that nothing refers to are left out, as with TI's compiler
                if (g.is_static || matches!(g.ty.k, types::K::Arr(..))) && !g.attr.used {
                    *s += "\t.clink\n";
                }
            }
        }
        *s += &format!("\t.align {al}\n_{n}:\n");
        data(s, d, false);
        return;
    }
    match &g.attr.section {
        Some(x) if x.contains(':') => *s += &format!("_{n}\t.usect \"{x}\", {size}, 0, {al}\n"),
        // one subsection per variable, so that the linker can fill small gaps
        x => *s += &format!("_{n}\t.usect \"{}:_{n}\", {size}, 0, {al}\n", x.as_deref().unwrap_or(".bss")),
    }
    if let Some(d) = &g.init {
        // copied to RAM by the start-up code; long runs of zeros are not worth a record
        *s += &format!("\t.sect \".cinit\"\n\t.align 1\n\t.field {size}, 16\n\t.field _{n}, 24\n\t.field 0, 8\n");
        data(s, d, true);
    }
}
