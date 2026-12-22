//! Disassembler: prints decoded instructions using the syntax of the ISA table.
use crate::isa::*;
use crate::operand::cond_text;

/// Resolves addresses to symbolic names. Arguments: address, is_code.
pub type SymFn<'a> = &'a dyn Fn(u32, bool) -> Option<String>;

fn sx(v: u64, n: usize) -> i64 {
    ((v << (64 - n)) as i64) >> (64 - n)
}
fn imm(v: i64) -> String {
    if (-32..256).contains(&v) {
        format!("#{v}")
    } else if v < 0 {
        format!("#-{:#x}", -v)
    } else {
        format!("#{v:#x}")
    }
}

/// `end` is the address following the instruction (base of PC-relative operands).
pub fn insn_text(d: &Decoded, end: u32, sym: SymFn) -> String {
    let e = &isa().entries[d.entry];
    let mut s = String::new();
    render(&e.syntaxes[0], d, e, end, sym, &mut s);
    match d.qual {
        Qual::Linear => s += " || .LR",
        Qual::Circular => s += " || .CR",
        Qual::PortRead if !e.has_mem() => s += " || readport()",
        Qual::PortWrite if !e.has_mem() => s += " || writeport()",
        _ => {}
    }
    s
}

pub fn packet_text(p: &Packet, addr: u32, sym: SymFn) -> Vec<String> {
    // PC-relative operands of both halves are relative to the end of the pair
    let end = addr + p.len as u32;
    let mut out: Vec<String> = vec![];
    if let [a, b] = &p.insns[..] {
        // "XCC c || insn" is stored with XCC second
        if isa().entries[b.entry].first_byte == 0x9e {
            return vec![insn_text(b, end, sym), format!("|| {}", insn_text(a, end, sym))];
        }
    }
    for (i, d) in p.insns.iter().enumerate() {
        let t = insn_text(d, end, sym);
        out.push(if i > 0 { format!("|| {t}") } else { t });
    }
    out
}

fn code(a: u32, sym: SymFn) -> String {
    sym(a & 0xffffff, true).unwrap_or_else(|| format!("{:#08x}", a & 0xffffff))
}

fn render(toks: &[Tok], d: &Decoded, e: &Entry, end: u32, sym: SymFn, s: &mut String) {
    let spaced = |s: &mut String, t: &str| {
        if !s.is_empty() && !s.ends_with([' ', '(', '!']) {
            s.push(' ');
        }
        s.push_str(t);
        s.push(' ');
    };
    for t in toks {
        match t {
            Tok::Mnem(v) => {
                let m = v.iter().find(|a| a.1.iter().all(|(f, x)| (e.get(d.word, *f) != 0) == *x)).unwrap_or(&v[0]);
                if !s.is_empty() && !s.ends_with(' ') {
                    s.push(' ');
                }
                s.push_str(&m.0);
                if toks.len() > 1 {
                    s.push(' ');
                }
            }
            Tok::Word(w) => {
                let l = matches!(w.as_str(), "DBL" | "DUAL" | "PAIR" | "HIGH_BYTE" | "LOW_BYTE" | "SATURATE" | "UNS" | "RND");
                s.push_str(&if l { w.to_lowercase() } else { w.clone() });
            }
            Tok::Sym(y) => match *y {
                "," => s.push_str(", "),
                "<<" | ">>" | "==" | "!=" | "=" | "::" => spaced(s, y),
                y => s.push_str(y),
            },
            Tok::Opt(f, inner) => {
                if e.get(d.word, *f) != 0 {
                    render(inner, d, e, end, sym, s);
                }
            }
            Tok::Op(k, f) => {
                let n = f.first().map_or(0, |f| e.field_bits(*f));
                let v = f.first().map_or(0, |f| e.get(d.word, *f));
                let t = match k {
                    Kind::Reg => REG_NAMES[v as usize].into(),
                    Kind::Ta if e.get(d.word, b'X') != 0 && v >= 8 => XREG_NAMES[v as usize].into(),
                    Kind::Ta => REG_NAMES[v as usize].into(),
                    Kind::Ac => format!("AC{v}"),
                    Kind::T => format!("T{v}"),
                    Kind::Xreg => XREG_NAMES[v as usize].into(),
                    Kind::U => imm(v as i64),
                    // a value with a shorter signed form is shown unsigned, so that it reassembles unchanged
                    Kind::Su if (-128..0).contains(&sx(v, n)) && e.name == "MOV" && !toks.iter().any(|t| matches!(t, Tok::Sym("<<"))) => format!("#{v:#x}"),
                    Kind::S | Kind::Su => imm(sx(v, n)),
                    Kind::Neg => imm(-(v as i64)),
                    Kind::NegSu => imm(-sx(v, n)),
                    Kind::Rel => code(end.wrapping_add(sx(v, n) as u32), sym),
                    Kind::Urel => code(end.wrapping_add(v as u32), sym),
                    Kind::Pa => format!("#{}", code(v as u32, sym)),
                    Kind::Relop => {
                        spaced(s, ["==", "<", ">=", "!="][v as usize]);
                        continue;
                    }
                    Kind::XRelop => unreachable!(),
                    Kind::Cond => cond_text(v),
                    Kind::Tc => format!("TC{}", v + 1),
                    Kind::Trn => format!("TRN{v}"),
                    Kind::Cbit => ["CARRY", "TC2"][v as usize].into(),
                    Kind::StBit(r) => match STATUS_BITS.iter().find(|b| b.1 == *r && b.2 as u64 == v) {
                        Some(b) => format!("ST{r}_{}", b.0),
                        None => format!("#{v}, ST{r}_55"),
                    },
                    Kind::Lit(n) => format!("#{n}"),
                    Kind::X => {
                        let r = v >> 3;
                        match v & 7 {
                            0 => format!("*AR{r}"),
                            1 => format!("*AR{r}+"),
                            2 => format!("*AR{r}-"),
                            3 => format!("*(AR{r}+T0)"),
                            4 => format!("*(AR{r}+T1)"),
                            5 => format!("*(AR{r}-T0)"),
                            6 => format!("*(AR{r}-T1)"),
                            _ => format!("*AR{r}(T0)"),
                        }
                    }
                    Kind::C => ["*CDP", "*CDP+", "*CDP-", "*(CDP+T0)"][v as usize].into(),
                    Kind::B if v & 1 == 0 => format!("@#{}", v >> 1),
                    Kind::M | Kind::B | Kind::K23 => smem_text(v as u8, d.ext, d.qual, sym),
                };
                s.push_str(&t);
            }
        }
    }
    while s.ends_with(' ') && toks.len() == 1 {
        s.pop();
    }
}

fn smem_text(a: u8, ext: u32, q: Qual, sym: SymFn) -> String {
    let r = a >> 5;
    let k16 = imm(ext as u16 as i16 as i64);
    let t = if a & 1 == 0 {
        if q == Qual::Mmap {
            match mmr_name(a >> 1) {
                Some(n) => n.to_string(),
                None => format!("@#{:#x}", a >> 1),
            }
        } else if matches!(q, Qual::PortRead | Qual::PortWrite) {
            format!("@#{:#x}", a >> 1)
        } else {
            format!("*SP(#{})", a >> 1)
        }
    } else {
        match a {
            0x11 => format!("*abs16(#{ext:#x})"),
            0x31 => format!("*(#{})", sym(ext, false).unwrap_or_else(|| format!("{ext:#x}"))),
            0x51 => format!("port(#{ext:#x})"),
            0x71 => "*CDP".into(),
            0x91 => "*CDP+".into(),
            0xb1 => "*CDP-".into(),
            0xd1 => format!("*CDP({k16})"),
            0xf1 => format!("*+CDP({k16})"),
            _ => match a & 0x1f {
                0x01 => format!("*AR{r}"),
                0x03 => format!("*AR{r}+"),
                0x05 => format!("*AR{r}-"),
                0x07 => format!("*(AR{r}+T0)"),
                0x09 => format!("*(AR{r}-T0)"),
                0x0b => format!("*AR{r}(T0)"),
                0x0d => format!("*AR{r}({k16})"),
                0x0f => format!("*+AR{r}({k16})"),
                m => format!("*AR{r}(short(#{}))", (m - 0x11) / 2),
            },
        }
    };
    match q {
        Qual::Mmap => format!("mmap({t})"),
        Qual::PortRead | Qual::PortWrite => format!("port({t})"),
        _ => t,
    }
}

/// objdump-style listing of one section.
/// `numeric`: operands are addresses, since names of local labels may repeat between files.
pub fn dump_section(o: &crate::coff::Object, si: usize, numeric: bool, out: &mut String) {
    use std::collections::BTreeMap;
    let s = &o.sections[si];
    let Some(data) = &s.data else { return };
    let mut labels: BTreeMap<u32, Vec<&str>> = BTreeMap::new();
    for y in &o.symbols {
        if y.sect == si as i16 + 1 && matches!(y.class, 2 | 6) {
            labels.entry(y.value).or_default().push(&y.name);
        }
    }
    let exec = o.flags & crate::coff::F_EXEC != 0;
    let sym = |a: u32, code: bool| -> Option<String> {
        if numeric || !exec && !code {
            return None;
        }
        let want = if code { a } else { a * 2 };
        let at = |y: &&crate::coff::Symbol| y.value == want && y.sect > 0 && matches!(y.class, 2 | 6) && (exec || y.sect == si as i16 + 1);
        // names of the program rather than section bounds such as ___text__
        let bound = |y: &&crate::coff::Symbol| y.name.starts_with("___") && y.name.ends_with("__");
        let y = o.symbols.iter().filter(at).find(|y| !bound(y)).or_else(|| o.symbols.iter().find(at));
        y.map(|y| y.name.clone())
    };
    let none = |_: u32, _: bool| None;
    out.push_str(&format!("\nDisassembly of section {}:\n", s.name));
    let mut i = 0usize;
    while i < data.len() {
        let a = s.vaddr + i as u32;
        for l in labels.get(&a).into_iter().flatten() {
            out.push_str(&format!("\n{a:06x} <{l}>:\n"));
        }
        let vector = s.flags & crate::coff::STYP_VECTOR != 0 && i % 8 == 0 && data.len() >= i + 8;
        let (n, text) = match decode(&data[i..]) {
            _ if vector => {
                let v = &data[i..];
                let to = (v[1] as u32) << 16 | (v[2] as u32) << 8 | v[3] as u32;
                let mode = match v[0] {
                    0xca => ", USE_RETA",
                    0xda => ", NO_RETA",
                    _ => "",
                };
                (8, vec![format!(".ivec {}{mode}", code(to, if exec { &sym } else { &none }))])
            }
            Some(p) => {
                let has_reloc = s.relocs.iter().any(|r| (r.addr as usize) >= i && (r.addr as usize) < i + p.len);
                (p.len, if has_reloc { packet_text(&p, a, &none) } else { packet_text(&p, a, &sym) })
            }
            None => (1, vec![format!(".byte {:#04x}", data[i])]),
        };
        let b: String = data[i..i + n].iter().map(|b| format!("{b:02x}")).collect();
        for (k, t) in text.iter().enumerate() {
            out.push_str(&if k == 0 { format!("  {a:06x}:  {b:<15} {t}") } else { format!("  {:24}{t}", "") });
            out.push('\n');
        }
        for r in s.relocs.iter().filter(|r| r.addr as usize >= i && (r.addr as usize) < i + n) {
            let nm = if r.ty >= 0x4000 && r.ty != 0x4011 { format!("{:#x}", r.sym) } else { o.symbols.get(r.sym as usize).map_or("*section*".into(), |y| y.name.clone()) };
            out.push_str(&format!("  {:24}; reloc {:#06x} type {:#x} {nm}\n", "", r.addr, r.ty));
        }
        i += n;
    }
}
