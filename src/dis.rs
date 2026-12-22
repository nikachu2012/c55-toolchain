//! `c55-dis`: disassembler for programs without symbols, such as flash and boot images.
//!
//! Follows the program from its entry points, so that code is decoded from the right byte even after data,
//! and names what it finds: `sub_` for called addresses, `loc_` for other branch targets.
use crate::coff::{self, Object};
use crate::isa::{decode, isa, Kind, Packet, Tok};
use crate::{cli, disasm};
use std::collections::{BTreeMap, BTreeSet, HashMap};

type Res<T> = Result<T, String>;

const USAGE: &str = "c55-dis [options] file
  Input: linked program, Intel HEX, S-records, boot image or plain binary (object files and libraries: as c55-objdump -d)
  -I FORMAT       auto, coff, ihex, srec, boot-c5510, boot-c5515 or binary
  --base ADDR     address of the first byte of a binary (default 0)
  -e ADDR         an address where code starts (repeatable)
  --vectors ADDR  address of the interrupt vectors
  --sym FILE      names: lines with ADDRESS NAME, or the output of c55-nm
  --flow          show only what the entry points lead to as code, the rest as data
  --range A:B     print only the addresses from A up to B
  -o FILE         output file
  Addresses count bytes; 0x is needed for hexadecimal, except in the file of --sym.";

#[derive(Clone, Copy, PartialEq)]
enum Is {
    Code,
    Data,
    Vectors,
}

struct Region {
    name: String,
    base: u32,
    data: Vec<u8>,
    is: Is,
}
impl Region {
    fn new(name: &str, base: u32, data: Vec<u8>) -> Region {
        Region { name: name.into(), base, data, is: Is::Code }
    }
}

#[derive(Default)]
struct Image {
    format: &'static str,
    regions: Vec<Region>,
    entry: Option<u32>,
    notes: Vec<String>,
}

fn be(b: &[u8], at: usize, n: usize) -> Option<u32> {
    Some(b.get(at..at.checked_add(n)?)?.iter().fold(0, |v, x| v << 8 | *x as u32))
}

fn hex_bytes(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// Joins records that follow each other.
fn join(mut v: Vec<(u32, Vec<u8>)>) -> Res<Vec<Region>> {
    v.sort_by_key(|x| x.0);
    let mut out: Vec<Region> = vec![];
    for (a, d) in v.into_iter().filter(|x| !x.1.is_empty()) {
        match out.last_mut() {
            Some(r) if r.base as u64 + r.data.len() as u64 == a as u64 => r.data.extend(d),
            Some(r) if r.base as u64 + r.data.len() as u64 > a as u64 => return Err(format!("two records contain address {a:#x}")),
            _ => out.push(Region::new("", a, d)),
        }
    }
    Ok(out)
}

fn ihex(t: &str) -> Res<Image> {
    let (mut hi, mut v, mut entry) = (0u32, vec![], None);
    for (i, l) in t.lines().enumerate().map(|(i, l)| (i + 1, l.trim())).filter(|x| !x.1.is_empty()) {
        let b = l.strip_prefix(':').and_then(hex_bytes).filter(|b| b.len() >= 5 && b.len() == b[0] as usize + 5).ok_or(format!("line {i}: not an Intel HEX record"))?;
        if b.iter().fold(0u8, |s, x| s.wrapping_add(*x)) != 0 {
            return Err(format!("line {i}: wrong checksum"));
        }
        let d = &b[4..b.len() - 1];
        match (b[3], d.len()) {
            (0, _) => v.push((hi.wrapping_add(be(&b, 1, 2).unwrap()), d.to_vec())),
            (1, _) => break,
            (2, 2) => hi = be(d, 0, 2).unwrap() << 4,
            (4, 2) => hi = be(d, 0, 2).unwrap() << 16,
            (5, 4) => entry = be(d, 0, 4),
            (3, 4) => {}
            _ => return Err(format!("line {i}: unknown record type {}", b[3])),
        }
    }
    Ok(Image { format: "Intel HEX", regions: join(v)?, entry, notes: vec![] })
}

fn srec(t: &str) -> Res<Image> {
    let (mut v, mut entry) = (vec![], None);
    for (i, l) in t.lines().enumerate().map(|(i, l)| (i + 1, l.trim())).filter(|x| !x.1.is_empty()) {
        let bad = || format!("line {i}: not an S-record");
        let ty = l.strip_prefix('S').and_then(|r| r.chars().next()).ok_or_else(bad)?;
        let b = l.get(2..).and_then(hex_bytes).filter(|b| !b.is_empty() && b.len() == b[0] as usize + 1).ok_or_else(bad)?;
        if b.iter().fold(0u8, |s, x| s.wrapping_add(*x)) != 0xff {
            return Err(format!("line {i}: wrong checksum"));
        }
        let n = match ty {
            '1' | '9' => 2,
            '2' | '8' => 3,
            '3' | '7' => 4,
            '0' | '5' | '6' => continue,
            _ => return Err(bad()),
        };
        let a = be(&b, 1, n).filter(|_| b.len() >= n + 2).ok_or_else(bad)?;
        if ty <= '3' {
            v.push((a, b[1 + n..b.len() - 1].to_vec()));
        } else {
            entry = Some(a);
        }
    }
    Ok(Image { format: "S-records", regions: join(v)?, entry, notes: vec![] })
}

/// Register settings of a boot image.
fn settings(b: &[u8], at: usize, n: usize) -> Option<Vec<String>> {
    (0..n)
        .map(|i| {
            let (a, d) = (be(b, at + 4 * i, 2)?, be(b, at + 4 * i + 2, 2)?);
            Some(if a == 0xffff { format!("boot: wait {d} cycles") } else { format!("boot: port({a:#06x}) = {d:#06x}") })
        })
        .collect()
}

/// The layout is described at `hex::boot_c5510`. None: not such a table.
fn boot_c5510(b: &[u8]) -> Option<Image> {
    let (entry, regs) = (be(b, 0, 4)?, be(b, 4, 4)? as usize);
    if regs > b.len() / 4 {
        return None;
    }
    let notes = settings(b, 8, regs)?;
    let (mut p, mut regions) = (8 + 4 * regs, vec![]);
    loop {
        let n = be(b, p, 4)? as usize;
        if n == 0 {
            break;
        }
        let a = be(b, p + 4, 4)?;
        if n > b.len() || a as usize + n > 1 << 24 {
            return None;
        }
        p += 8 + a as usize % 2;
        regions.push(Region::new("", a, b.get(p..p + n)?.to_vec()));
        p += n + (a as usize + n) % 2;
    }
    regions.iter().any(|r| inside(r, entry)).then_some(Image { format: "boot table (C5510)", regions, entry: Some(entry), notes })
}

/// The layout is described at `hex::boot_c5515`.
fn boot_c5515(b: &[u8]) -> Option<Image> {
    if be(b, 0, 2)? != 0x09aa {
        return None;
    }
    let (entry, regs) = (be(b, 2, 4)?, be(b, 6, 2)? as usize);
    let notes = settings(b, 8, regs)?;
    let (mut p, mut regions) = (8 + 4 * regs, Vec::<Region>::new());
    let mut full = false;
    loop {
        let n = be(b, p, 2)? as usize * 2;
        if n == 0 {
            break;
        }
        let a = be(b, p + 2, 4)?.checked_mul(2).filter(|a| *a as usize + n <= 1 << 24)?;
        let d = b.get(p + 6..p + 6 + n)?;
        match regions.last_mut() {
            // a long section is stored in parts
            Some(r) if full && r.base as usize + r.data.len() == a as usize => r.data.extend(d),
            _ => regions.push(Region::new("", a, d.to_vec())),
        }
        full = n >= 0xfffe * 2;
        p += 2 + (n + 4 + 7) / 8 * 8;
    }
    regions.iter().any(|r| inside(r, entry)).then_some(Image { format: "boot image (C5515)", regions, entry: Some(entry), notes })
}

fn inside(r: &Region, a: u32) -> bool {
    a >= r.base && ((a - r.base) as usize) < r.data.len()
}

fn load(b: &[u8], fmt: &str, base: Option<u32>) -> Res<Image> {
    let text = std::str::from_utf8(b).ok();
    let first = text.map_or("", str::trim_start);
    let hex = |f: &str| match f {
        "ihex" => ihex(text.ok_or("not a text file")?),
        _ => srec(text.ok_or("not a text file")?),
    };
    let boot = |b: &[u8]| boot_c5515(b).or_else(|| boot_c5510(b));
    // a boot image may itself be stored as a HEX file
    let whole = |i: &Image| i.regions.len() == 1;
    let looks = if first.starts_with(':') && ihex(first).is_ok() {
        "ihex"
    } else if first.starts_with('S') && srec(first).is_ok() {
        "srec"
    } else {
        ""
    };
    let mut im = match fmt {
        "ihex" | "srec" => hex(fmt)?,
        "boot-c5510" | "boot-c5515" => {
            let inner = if looks.is_empty() { None } else { Some(hex(looks)?) };
            let d = match &inner {
                Some(i) if i.regions.len() == 1 => &i.regions[0].data,
                Some(_) => return Err("the records do not form one boot image".into()),
                None => b,
            };
            if fmt == "boot-c5510" { boot_c5510(d) } else { boot_c5515(d) }.ok_or(format!("not a complete {fmt} image"))?
        }
        "auto" if base.is_none() && !looks.is_empty() => {
            let i = hex(looks)?;
            match if whole(&i) { boot(&i.regions[0].data) } else { None } {
                Some(x) => x,
                None => i,
            }
        }
        "auto" if base.is_none() && boot(b).is_some() => boot(b).unwrap(),
        "auto" | "binary" => Image { format: "binary", regions: vec![Region::new("", base.unwrap_or(0), b.to_vec())], ..Image::default() },
        _ => return Err(format!("unknown format '{fmt}'")),
    };
    if base.is_some() && im.format != "binary" {
        return Err("--base is only for binaries".into());
    }
    im.regions.retain(|r| !r.data.is_empty());
    if let Some(r) = im.regions.iter().find(|r| r.base as u64 + r.data.len() as u64 > 1 << 24) {
        return Err(format!("the data at {:#x} goes beyond the 16 MB address space", r.base));
    }
    im.entry = im.entry.filter(|e| *e != 0);
    Ok(im)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Ref {
    Vector,
    Call,
    Jump,
    LoopEnd,
}

#[derive(Default)]
struct Flow {
    to: Vec<(Ref, u32)>,
    /// execution never continues after this packet
    ends: bool,
    /// the next packet is conditional
    skips: bool,
}

/// `cond`: the packet follows an XCC, so that its branch may be skipped.
fn flow(p: &Packet, at: u32, cond: bool) -> Flow {
    let end = at + p.len as u32;
    let mut f = Flow::default();
    let xcc = p.insns.iter().map(|d| &isa().entries[d.entry]).find(|e| e.name.starts_with("XCC"));
    let own = cond || xcc.is_some() && p.insns.len() > 1;
    f.skips = xcc.map_or(false, |e| p.insns.len() == 1 || e.first_byte != 0x9e);
    for d in &p.insns {
        let e = &isa().entries[d.entry];
        let kind = match &*e.name {
            n if n.starts_with("CALL") => Ref::Call,
            n if n.starts_with("RPTB") => Ref::LoopEnd,
            _ => Ref::Jump,
        };
        for t in &e.syntaxes[0] {
            let Tok::Op(k, x) = t else { continue };
            let v = x.first().map_or(0, |x| e.get(d.word, *x));
            let n = x.first().map_or(0, |x| e.field_bits(*x));
            let to = match k {
                Kind::Rel => end.wrapping_add((((v << (64 - n)) as i64) >> (64 - n)) as u32),
                Kind::Urel => end.wrapping_add(v as u32),
                Kind::Pa => v as u32,
                _ => continue,
            };
            f.to.push((kind, to & 0xffffff));
        }
        f.ends |= !own && matches!(&*e.name, "B" | "RET" | "RETI" | "RESET");
    }
    f
}

#[derive(Clone, Copy, PartialEq)]
enum Mark {
    None,
    /// first byte of a packet or vector
    Start,
    Tail,
}

struct Program {
    im: Image,
    marks: Vec<Vec<Mark>>,
    refs: BTreeMap<u32, BTreeSet<(Ref, u32)>>,
}

impl Program {
    /// Region of an address, `near` first since overlays share addresses.
    fn find(&self, a: u32, near: usize) -> Option<(usize, usize)> {
        std::iter::once(near).chain(0..self.im.regions.len()).find(|i| self.im.regions.get(*i).map_or(false, |r| inside(r, a))).map(|i| (i, (a - self.im.regions[i].base) as usize))
    }

    fn mark(&mut self, r: usize, i: usize, n: usize) {
        self.marks[r][i] = Mark::Start;
        self.marks[r][i + 1..i + n].fill(Mark::Tail);
    }

    fn vectors(&mut self, r: usize, from: usize, n: usize, todo: &mut Vec<(usize, usize)>) {
        for k in 0..n {
            let i = from + 8 * k;
            let Some(to) = be(&self.im.regions[r].data, i + 1, 3).filter(|_| i + 8 <= self.im.regions[r].data.len()) else { break };
            self.mark(r, i, 8);
            if let Some(t) = self.find(to, r) {
                self.refs.entry(to).or_default().insert((Ref::Vector, self.im.regions[r].base + i as u32));
                todo.push(t);
            }
        }
    }

    fn follow(&mut self, mut todo: Vec<(usize, usize)>) {
        while let Some((r, mut i)) = todo.pop() {
            let mut cond = false;
            while self.im.regions[r].is == Is::Code && self.marks[r].get(i) == Some(&Mark::None) {
                let Some(p) = decode(&self.im.regions[r].data[i..]) else { break };
                if self.marks[r][i..i + p.len].iter().any(|m| *m != Mark::None) {
                    break;
                }
                let f = self.packet(r, i, &p, cond);
                todo.extend(f.to.iter().filter(|t| t.0 != Ref::LoopEnd).filter_map(|t| self.find(t.1, r)));
                if f.ends {
                    break;
                }
                cond = f.skips;
                i += p.len;
            }
        }
    }

    fn packet(&mut self, r: usize, i: usize, p: &Packet, cond: bool) -> Flow {
        self.mark(r, i, p.len);
        let at = self.im.regions[r].base + i as u32;
        let f = flow(p, at, cond);
        for (k, to) in &f.to {
            self.refs.entry(*to).or_default().insert((*k, at));
        }
        f
    }

    /// Decodes what lies between the packets already found.
    fn sweep(&mut self) {
        for r in 0..self.im.regions.len() {
            let mut i = 0;
            while self.im.regions[r].is == Is::Code && i < self.marks[r].len() {
                if self.marks[r][i] != Mark::None {
                    i += 1;
                    continue;
                }
                let end = self.marks[r][i..].iter().position(|m| *m != Mark::None).map_or(self.marks[r].len(), |n| i + n);
                while i < end {
                    match decode(&self.im.regions[r].data[i..end]) {
                        Some(p) => {
                            self.packet(r, i, &p, false);
                            i += p.len;
                        }
                        None => i += 1,
                    }
                }
            }
        }
    }
}

/// Names by byte address, and whether code starts there.
fn names_file(t: &str) -> Res<Vec<(u32, String, bool)>> {
    let mut v = vec![];
    for (i, l) in t.lines().enumerate() {
        let w: Vec<&str> = l.split_whitespace().collect();
        let (a, n, code) = match w[..] {
            [] => continue,
            [x, ..] if x.starts_with(['#', ';']) => continue,
            ["U", _] => continue,
            [a, n] => (a, n, true),
            [a, c, n] if c.len() == 1 => (a, n, matches!(c, "T" | "t")),
            _ => return Err(format!("line {}: expected ADDRESS NAME", i + 1)),
        };
        let a = u32::from_str_radix(a.trim_start_matches("0x"), 16).map_err(|_| format!("line {}: bad address '{a}'", i + 1))?;
        v.push((a, n.to_string(), code));
    }
    Ok(v)
}

fn coff_image(o: &Object, given: &mut Vec<(u32, String, bool)>) -> Image {
    let mut im = Image { format: "TI COFF2 program", entry: Some(o.entry), ..Image::default() };
    for s in o.sections.iter().filter(|s| s.flags & coff::STYP_COPY == 0 || s.is_text()) {
        if let Some(d) = s.data.as_ref().filter(|d| !d.is_empty()) {
            let is = match s.is_text() {
                _ if s.flags & coff::STYP_VECTOR != 0 => Is::Vectors,
                true => Is::Code,
                false => Is::Data,
            };
            im.regions.push(Region { is, ..Region::new(&s.name, s.vaddr, d.clone()) });
        }
    }
    // files made by converters may not say what is code
    if im.regions.iter().all(|r| r.is == Is::Data) {
        im.regions.iter_mut().for_each(|r| r.is = Is::Code);
    }
    // names of local labels may repeat between files
    let mut count: HashMap<&str, usize> = HashMap::new();
    let named = || o.symbols.iter().filter(|y| y.sect > 0 && matches!(y.class, coff::C_EXT | coff::C_LABEL)).filter(|y| !(y.name.starts_with("___") && y.name.ends_with("__")));
    for y in named() {
        *count.entry(&y.name).or_default() += 1;
    }
    let mut l: Vec<_> = named().filter(|y| count[&*y.name] == 1).collect();
    l.sort_by_key(|y| y.class != coff::C_EXT);
    given.extend(l.iter().map(|y| (y.value, y.name.clone(), o.section_of(y).map_or(false, |s| s.is_text()))));
    im
}

fn data_lines(d: &[u8], base: u32, out: &mut String) {
    let mut last: Option<&[u8]> = None;
    let mut skipped = false;
    let n = (d.len() + 15) / 16;
    for (k, c) in d.chunks(16).enumerate() {
        if last == Some(c) && k + 1 < n {
            if !skipped {
                *out += "  *\n";
            }
            skipped = true;
            continue;
        }
        (last, skipped) = (Some(c), false);
        let chr = |b: u8| if (32..127).contains(&b) { b as char } else { '.' };
        // memory is made of 16-bit words, most significant byte first
        let words = base % 2 == 0 && c.len() % 2 == 0;
        let (dir, h): (_, Vec<String>) = if words {
            (".word", c.chunks(2).map(|w| format!("0x{:02x}{:02x}", w[0], w[1])).collect())
        } else {
            (".byte", c.iter().map(|b| format!("{b:#04x}")).collect())
        };
        let t: String = if words && c.chunks(2).all(|w| w[0] == 0) { c.chunks(2).map(|w| chr(w[1])).collect() } else { c.iter().map(|b| chr(*b)).collect() };
        *out += &format!("  {:06x}:  {dir} {:<62} ; {t}\n", base as usize + 16 * k, h.join(", "));
    }
}

pub fn main(a: Vec<String>) -> i32 {
    if cli::common("c55-dis", &a, USAGE) {
        return a.is_empty() as i32;
    }
    cli::run("c55-dis", || dis(a))
}

fn dis(a: Vec<String>) -> Res<i32> {
    let num = |s: &str| match s.strip_prefix("0x").or(s.strip_prefix("0X")) {
        Some(h) => u32::from_str_radix(h, 16),
        None => s.parse(),
    }
    .ok()
    .filter(|v| *v <= 1 << 24)
    .ok_or(format!("bad address '{s}'"));
    let (mut fmt, mut base, mut entries, mut vectors, mut given) = ("auto".to_string(), None, vec![], None, vec![]);
    let (mut only_flow, mut range, mut out, mut file) = (false, 0..1 << 24, None, None);
    let mut i = 0;
    while i < a.len() {
        if a[i] == "--flow" {
            only_flow = true;
        } else if let Some(v) = cli::optval(&a, &mut i, "--base") {
            base = Some(num(&v?)?);
        } else if let Some(v) = cli::optval(&a, &mut i, "--vectors") {
            vectors = Some(num(&v?)?);
        } else if let Some(v) = cli::optval(&a, &mut i, "--sym") {
            let v = v?;
            let t = cli::read(&v)?;
            given.extend(names_file(&String::from_utf8_lossy(&t)).map_err(|e| format!("{v}: {e}"))?);
        } else if let Some(v) = cli::optval(&a, &mut i, "--range") {
            let v = v?;
            let (x, y) = v.split_once(':').ok_or("--range needs A:B")?;
            range = num(x)?..num(y)?;
        } else if let Some(v) = cli::optval(&a, &mut i, "-I") {
            fmt = v?;
        } else if let Some(v) = cli::optval(&a, &mut i, "-e") {
            entries.push(num(&v?)?);
        } else if let Some(v) = cli::optval(&a, &mut i, "-o") {
            out = Some(v?);
        } else if a[i].starts_with('-') {
            return Err(format!("unknown option '{}'", a[i]));
        } else if file.replace(a[i].clone()).is_some() {
            return Err("only one input file is accepted".into());
        }
        i += 1;
    }
    let file = file.ok_or("no input file")?;
    let bytes = cli::read(&file)?;
    let at = |e: String| format!("{file}: {e}");
    let is_coff = fmt == "coff" || fmt == "auto" && base.is_none() && (coff::is_coff(&bytes) && Object::parse(&bytes).is_ok() || crate::ar::is_archive(&bytes));
    let im = if is_coff {
        let v = cli::objects(&file)?;
        if v.len() != 1 || v[0].1.flags & coff::F_EXEC == 0 {
            if only_flow || vectors.is_some() || !entries.is_empty() || !given.is_empty() || range != (0..1 << 24) {
                return Err(at("only -o can be used with object files and libraries".into()));
            }
            let mut s = String::new();
            for (n, o) in &v {
                s += &format!("\n; {n}\n");
                for i in (0..o.sections.len()).filter(|i| o.sections[*i].is_text()) {
                    disasm::dump_section(o, i, false, &mut s);
                }
            }
            return write(out, &s);
        }
        coff_image(&v[0].1, &mut given)
    } else {
        load(&bytes, &fmt, base).map_err(at)?
    };

    let marks = im.regions.iter().map(|r| vec![Mark::None; r.data.len()]).collect();
    let mut p = Program { im, marks, refs: BTreeMap::new() };
    let mut todo = vec![];
    if let Some(v) = vectors {
        let (r, i) = p.find(v, usize::MAX).ok_or(format!("--vectors: the file has nothing at {v:#x}"))?;
        p.vectors(r, i, 32, &mut todo);
    }
    for r in 0..p.im.regions.len() {
        if p.im.regions[r].is == Is::Vectors {
            let n = p.im.regions[r].data.len() / 8;
            p.vectors(r, 0, n, &mut todo);
        }
    }
    for e in &entries {
        let t = p.find(*e, usize::MAX).ok_or(format!("-e: the file has nothing at {e:#x}"))?;
        if p.im.regions[t.0].is == Is::Data {
            p.im.regions[t.0].is = Is::Code;
        }
        todo.push(t);
    }
    todo.extend(p.im.entry.and_then(|e| p.find(e, usize::MAX)));
    todo.extend(given.iter().filter(|g| g.2).filter_map(|g| p.find(g.0, usize::MAX)));
    if only_flow && todo.is_empty() {
        return Err("--flow needs a place to start: -e, --vectors or --sym".into());
    }
    // the first of the list first: where two readings of the bytes overlap, the surest one wins
    todo.reverse();
    p.follow(todo);
    if !only_flow {
        p.sweep();
    }

    let mut names: BTreeMap<u32, String> = BTreeMap::new();
    for (a, n, _) in &given {
        names.entry(*a).or_insert(n.clone());
    }
    let starts = |a: u32| p.im.regions.iter().zip(&p.marks).any(|(r, m)| inside(r, a) && m[(a - r.base) as usize] == Mark::Start);
    if let Some(e) = p.im.entry.filter(|e| starts(*e)) {
        names.entry(e).or_insert("entry".into());
    }
    for (to, from) in p.refs.iter().filter(|x| starts(*x.0)) {
        let kind = from.iter().next().unwrap().0;
        names.entry(*to).or_insert(format!("{}_{to:06x}", match kind {
            Ref::Vector => "isr",
            Ref::Call => "sub",
            _ => "loc",
        }));
    }
    let sym = |a: u32, code: bool| names.get(&if code { a } else { a.wrapping_mul(2) }).cloned();

    let mut s = format!("; {file}: {}", p.im.format);
    if let Some(e) = p.im.entry {
        s += &format!(", entry {e:#08x}");
    }
    s.push('\n');
    for n in &p.im.notes {
        s += &format!("; {n}\n");
    }
    for (r, m) in p.im.regions.iter().zip(&p.marks) {
        let end = r.base + r.data.len() as u32;
        if end <= range.start || r.base >= range.end {
            continue;
        }
        s += &format!("\n; {:#08x}..{end:#08x}{}{}\n", r.base, if r.name.is_empty() { "" } else { "  " }, r.name);
        let mut i = 0;
        while i < r.data.len() {
            let a = r.base + i as u32;
            // everything up to the next packet or name
            let next = |i: usize| (i + 1..r.data.len()).find(|k| m[*k] == Mark::Start || m[*k] == Mark::None && names.contains_key(&(r.base + *k as u32))).unwrap_or(r.data.len());
            let n = next(i);
            if a < range.start || a >= range.end {
                // a run of data is cut at the limits of the range
                let cut = if a < range.start && m[i] == Mark::None { (range.start - r.base) as usize } else { n };
                i = n.min(cut);
                continue;
            }
            if let Some(l) = names.get(&a) {
                s += &format!("\n{l}:");
                let from: Vec<_> = p.refs.get(&a).into_iter().flatten().collect();
                for (k, t) in [(Ref::Vector, "vector"), (Ref::Call, "call"), (Ref::Jump, "jump"), (Ref::LoopEnd, "loop end")] {
                    let v: Vec<_> = from.iter().filter(|f| f.0 == k).map(|f| format!("{:06x}", f.1)).collect();
                    if !v.is_empty() {
                        let more = if v.len() > 8 { format!(" and {} more", v.len() - 8) } else { String::new() };
                        s += &format!("  ; {t}: {}{more}", v[..v.len().min(8)].join(" "));
                    }
                }
                s.push('\n');
            }
            if m[i] == Mark::None {
                data_lines(&r.data[i..n.min((range.end - r.base) as usize)], a, &mut s);
                i = n;
                continue;
            }
            let (n, text) = match vector(r, m, i, vectors) {
                true => {
                    let to = be(&r.data, i + 1, 3).unwrap();
                    let mode = match r.data[i] {
                        0xca => ", USE_RETA",
                        0xda => ", NO_RETA",
                        _ => "",
                    };
                    (8, vec![format!(".ivec {}{mode}", sym(to, true).unwrap_or(format!("{to:#08x}")))])
                }
                false => {
                    let q = decode(&r.data[i..n]).unwrap();
                    (q.len, disasm::packet_text(&q, a, &sym))
                }
            };
            let b: String = r.data[i..i + n].iter().map(|b| format!("{b:02x}")).collect();
            for (k, t) in text.iter().enumerate() {
                s += &if k == 0 { format!("  {a:06x}:  {b:<16} {t}\n") } else { format!("  {:25}{t}\n", "") };
            }
            i += n;
        }
    }
    write(out, &s)
}

fn vector(r: &Region, m: &[Mark], i: usize, given: Option<u32>) -> bool {
    let a = r.base + i as u32;
    let table = r.is == Is::Vectors && i % 8 == 0 || given.map_or(false, |v| a >= v && a < v + 256 && (a - v) % 8 == 0 && inside(r, v));
    table && m[i] == Mark::Start && i + 8 <= r.data.len()
}

fn write(out: Option<String>, s: &str) -> Res<i32> {
    match out {
        Some(f) => cli::save(&f, s.as_bytes())?,
        None => cli::print(s),
    }
    Ok(0)
}
