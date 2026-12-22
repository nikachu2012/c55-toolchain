//! Instruction-set description, built from `isa_table.txt`.
//!
//! The same table drives the assembler, the disassembler and the simulator.
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// AC0-3, T0-3, AR0-7 (4 bits)
    Reg,
    /// Like `Reg`, but the XARn spelling is accepted as well (AADD/AMOV/ASUB)
    Ta,
    Ac,
    T,
    /// AC0-3, XSP, XSSP, XDP, XCDP, XAR0-7
    Xreg,
    U,
    S,
    /// 16-bit field accepting both signed and unsigned spellings
    Su,
    /// unsigned field holding the negated operand
    Neg,
    /// 16-bit field holding the negated operand
    NegSu,
    /// PC-relative, signed / unsigned
    Rel,
    Urel,
    /// absolute 24-bit program address
    Pa,
    Relop,
    /// `>` and `<=`, encoded by swapping the operands
    XRelop,
    Cond,
    Tc,
    Trn,
    Cbit,
    StBit(u8),
    Lit(i64),
    X,
    C,
    M,
    B,
    /// 23-bit address spelled as an immediate, stored as the `*(#k23)` addressing mode
    K23,
}

#[derive(Clone, Debug)]
pub enum Tok {
    /// Mnemonic word: every spelling with the optional-suffix flags it implies
    Mnem(Vec<(String, Vec<(u8, bool)>)>),
    Word(String),
    Sym(&'static str),
    Op(Kind, Vec<u8>),
    /// Optional tokens controlled by a flag field
    Opt(u8, Vec<Tok>),
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub len: usize,
    pub mask: u64,
    pub value: u64,
    /// field letter -> bit positions, most significant first (bit 0 = LSB of the last byte)
    pub fields: Vec<(u8, Vec<u8>)>,
    pub par_bit: Option<u8>,
    pub syntaxes: Vec<Vec<Tok>>,
    /// canonical mnemonic with every optional suffix removed
    pub name: String,
    pub first_byte: u8,
    /// canonical syntax text (used by the simulator to select semantics)
    pub text: String,
}

impl Entry {
    pub fn field_bits(&self, f: u8) -> usize {
        self.fields.iter().find(|x| x.0 == f).map(|x| x.1.len()).unwrap_or(0)
    }
    pub fn has_field(&self, f: u8) -> bool {
        self.fields.iter().any(|x| x.0 == f)
    }
    pub fn get(&self, word: u64, f: u8) -> u64 {
        match self.fields.iter().find(|x| x.0 == f) {
            Some((_, bits)) => bits.iter().fold(0, |v, b| v << 1 | (word >> b & 1)),
            None => 0,
        }
    }
    pub fn put(&self, word: &mut u64, f: u8, val: u64) {
        if let Some((_, bits)) = self.fields.iter().find(|x| x.0 == f) {
            let n = bits.len();
            for (i, b) in bits.iter().enumerate() {
                *word &= !(1 << b);
                *word |= (val >> (n - 1 - i) & 1) << b;
            }
        }
    }
    pub fn has_mem(&self) -> bool {
        self.has_field(b'A')
    }
    pub fn is_xy(&self) -> bool {
        self.has_field(b'X') && self.first_byte >= 0x80 && self.first_byte < 0x88
    }
    /// AADD/AMOV/ASUB forms usable in the `8x` memory + address-update pairing
    pub fn is_amod(&self) -> bool {
        self.first_byte & 0xfe == 0x14
    }
}

pub struct Isa {
    pub entries: Vec<Entry>,
    pub by_byte: Vec<Vec<usize>>,
    /// upper-case mnemonic -> (entry, syntax)
    pub by_name: HashMap<String, Vec<(usize, usize)>>,
}

pub const REG_NAMES: [&str; 16] = [
    "AC0", "AC1", "AC2", "AC3", "T0", "T1", "T2", "T3", "AR0", "AR1", "AR2", "AR3", "AR4", "AR5", "AR6", "AR7",
];
pub const XREG_NAMES: [&str; 16] = [
    "AC0", "AC1", "AC2", "AC3", "XSP", "XSSP", "XDP", "XCDP", "XAR0", "XAR1", "XAR2", "XAR3", "XAR4", "XAR5", "XAR6", "XAR7",
];
pub const SPECIAL_WORDS: [&str; 42] = [
    "MDP05", "MDP67", "DPH", "PDP", "BK03", "BK47", "BKC", "CSR", "BRC0", "BRC1", "SP", "SSP", "CDP", "DP", "BSA01", "BSA23", "BSA45", "BSA67", "BSAC",
    "TRN0", "TRN1", "RPTC", "RETA", "TC1", "TC2", "CARRY", "BORROW", "HI", "LO", "T2", "T3", "AC0", "AC1", "AC2", "AC3", "ST0_55",
    "ST1_55", "ST2_55", "ST3_55", "XSP", "XSSP", "XDP",
];

/// Status register bit names: (name, register, bit)
pub const STATUS_BITS: [(&str, u8, u8); 41] = [
    ("ACOV2", 0, 15), ("ACOV3", 0, 14), ("TC1", 0, 13), ("TC2", 0, 12), ("CARRY", 0, 11), ("ACOV0", 0, 10), ("ACOV1", 0, 9),
    ("BRAF", 1, 15), ("CPL", 1, 14), ("XF", 1, 13), ("HM", 1, 12), ("INTM", 1, 11), ("M40", 1, 10), ("SATD", 1, 9), ("SXMD", 1, 8),
    ("C16", 1, 7), ("FRCT", 1, 6), ("C54CM", 1, 5),
    ("ARMS", 2, 15), ("DBGM", 2, 12), ("EALLOW", 2, 11), ("RDM", 2, 10), ("CDPLC", 2, 8), ("AR7LC", 2, 7), ("AR6LC", 2, 6),
    ("AR5LC", 2, 5), ("AR4LC", 2, 4), ("AR3LC", 2, 3), ("AR2LC", 2, 2), ("AR1LC", 2, 1), ("AR0LC", 2, 0),
    ("CAFRZ", 3, 15), ("CAEN", 3, 14), ("CACLR", 3, 13), ("HINT", 3, 12), ("CBERR", 3, 7), ("MPNMC", 3, 6), ("SATA", 3, 5),
    ("CLKOFF", 3, 2), ("SMUL", 3, 1), ("SST", 3, 0),
];

/// Memory-mapped registers (word address, name). The first name of an address is canonical.
pub const MMRS: &[(u8, &str)] = &[
    (0x00, "IER0"), (0x01, "IFR0"), (0x02, "ST0_55"), (0x03, "ST1_55"), (0x04, "ST3_55"), (0x06, "ST0"), (0x07, "ST1"),
    (0x08, "AC0L"), (0x09, "AC0H"), (0x0a, "AC0G"), (0x0b, "AC1L"), (0x0c, "AC1H"), (0x0d, "AC1G"), (0x0e, "T3"), (0x0f, "TRN0"),
    (0x10, "AR0"), (0x11, "AR1"), (0x12, "AR2"), (0x13, "AR3"), (0x14, "AR4"), (0x15, "AR5"), (0x16, "AR6"), (0x17, "AR7"),
    (0x18, "SP"), (0x19, "BK03"), (0x1a, "BRC0"), (0x1b, "RSA0L"), (0x1c, "REA0L"), (0x1d, "PMST"), (0x1e, "XPC"),
    (0x20, "T0"), (0x21, "T1"), (0x22, "T2"), (0x23, "T3_"), (0x24, "AC2L"), (0x25, "AC2H"), (0x26, "AC2G"), (0x27, "CDP"),
    (0x28, "AC3L"), (0x29, "AC3H"), (0x2a, "AC3G"), (0x2b, "DPH"), (0x2e, "DP"), (0x2f, "PDP"), (0x30, "BK47"), (0x31, "BKC"),
    (0x32, "BSA01"), (0x33, "BSA23"), (0x34, "BSA45"), (0x35, "BSA67"), (0x36, "BSAC"), (0x37, "BIOS"), (0x38, "TRN1"),
    (0x39, "BRC1"), (0x3a, "BRS1"), (0x3b, "CSR"), (0x3c, "RSA0H"), (0x3d, "RSA0L_"), (0x3e, "REA0H"), (0x3f, "REA0L_"),
    (0x40, "RSA1H"), (0x41, "RSA1L"), (0x42, "REA1H"), (0x43, "REA1L"), (0x44, "RPTC"), (0x45, "IER1"), (0x46, "IFR1"),
    (0x47, "DBIER0"), (0x48, "DBIER1"), (0x49, "IVPD"), (0x4a, "IVPH"), (0x4b, "ST2_55"), (0x4c, "SSP"), (0x4d, "SP_"), (0x4e, "SPH"),
    (0x4f, "CDPH"),
];

pub fn reg_index(s: &str) -> Option<u64> {
    let u = s.to_ascii_uppercase();
    REG_NAMES.iter().position(|r| *r == u).map(|x| x as u64)
}
pub fn xreg_index(s: &str) -> Option<u64> {
    let u = s.to_ascii_uppercase();
    XREG_NAMES.iter().position(|r| *r == u).map(|x| x as u64)
}
pub fn mmr_addr(s: &str) -> Option<u8> {
    let u = s.to_ascii_uppercase();
    match u.as_str() {
        // aliases living at two addresses: use the C55x-native one
        "T3" => return Some(0x23),
        "SP" => return Some(0x4d),
        "RSA0L" => return Some(0x3d),
        "REA0L" => return Some(0x3f),
        "BK" => return Some(0x19),
        "BRC" => return Some(0x1a),
        "AL" => return Some(0x08),
        "AH" => return Some(0x09),
        "AG" => return Some(0x0a),
        "BL" => return Some(0x0b),
        "BH" => return Some(0x0c),
        "BG" => return Some(0x0d),
        "TREG" => return Some(0x0e),
        "TRN" => return Some(0x0f),
        "MDP" => return Some(0x2b),
        _ => {}
    }
    MMRS.iter().find(|m| m.1 == u).map(|m| m.0)
}
pub fn mmr_name(a: u8) -> Option<&'static str> {
    MMRS.iter().find(|m| m.0 == a).map(|m| m.1.trim_end_matches('_'))
}

const SYMS: [&str; 19] = ["::", "<<", ">>", "==", "!=", "(", ")", ",", "!", "=", "#", "*", "+", "-", "<", ">", "|", "&", "^"];

fn parse_syntax(s: &str) -> Vec<Tok> {
    let b = s.as_bytes();
    let mut i = 0;
    let mut out = vec![];
    let mut mnem_next = true;
    while i < b.len() {
        if b[i] == b' ' {
            i += 1;
            continue;
        }
        if mnem_next {
            let e = scan_mnem(b, i);
            out.push(Tok::Mnem(expand_mnem(&s[i..e])));
            i = e;
            mnem_next = false;
            continue;
        }
        if b[i] == b'<' && b.get(i + 1).map_or(false, |c| c.is_ascii_lowercase()) {
            let e = s[i..].find('>').unwrap() + i;
            let (k, f) = s[i + 1..e].split_once(':').unwrap();
            let kind = match k {
                "r" => Kind::Reg,
                "ta" => Kind::Ta,
                "ac" => Kind::Ac,
                "t" => Kind::T,
                "xr" => Kind::Xreg,
                "u" => Kind::U,
                "s" => Kind::S,
                "su" => Kind::Su,
                "neg" => Kind::Neg,
                "nsu" => Kind::NegSu,
                "rel" => Kind::Rel,
                "urel" => Kind::Urel,
                "pa" => Kind::Pa,
                "relop" => Kind::Relop,
                "xrelop" => Kind::XRelop,
                "cond" => Kind::Cond,
                "tc" => Kind::Tc,
                "trn" => Kind::Trn,
                "cbit" => Kind::Cbit,
                "stb0" => Kind::StBit(0),
                "stb1" => Kind::StBit(1),
                "stb2" => Kind::StBit(2),
                "stb3" => Kind::StBit(3),
                "lit" => Kind::Lit(f.parse().unwrap()),
                "x" => Kind::X,
                "c" => Kind::C,
                "m" => Kind::M,
                "b" => Kind::B,
                "k23" => Kind::K23,
                _ => panic!("bad operand kind {k}"),
            };
            let fields = if matches!(kind, Kind::Lit(_)) { vec![] } else { f.bytes().collect() };
            out.push(Tok::Op(kind, fields));
            i = e + 1;
            continue;
        }
        if b[i] == b'{' {
            let e = s[i..].find('}').unwrap() + i;
            let (f, t) = s[i + 1..e].split_once('=').unwrap();
            let mut inner = parse_plain(t);
            inner.retain(|_| true);
            out.push(Tok::Opt(f.as_bytes()[0], inner));
            i = e + 1;
            continue;
        }
        let (t, n) = plain_tok(&s[i..]);
        if let Tok::Sym("::") = t {
            mnem_next = true;
        }
        out.push(t);
        i += n;
    }
    out
}

fn scan_mnem(b: &[u8], mut i: usize) -> usize {
    let mut depth = 0;
    while i < b.len() {
        match b[i] {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            b' ' if depth == 0 => break,
            _ => {}
        }
        i += 1;
    }
    i
}

fn expand_mnem(s: &str) -> Vec<(String, Vec<(u8, bool)>)> {
    let mut v = vec![(String::new(), vec![])];
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'{' {
            let e = s[i..].find('}').unwrap() + i;
            let f = b[i + 1];
            let t = &s[i + 3..e];
            let mut n = vec![];
            for (m, fl) in v {
                let mut a = fl.clone();
                a.push((f, false));
                n.push((m.clone(), a));
                let mut a = fl;
                a.push((f, true));
                n.push((m + t, a));
            }
            v = n;
            i = e + 1;
        } else {
            for x in &mut v {
                x.0.push(b[i] as char);
            }
            i += 1;
        }
    }
    v
}

fn plain_tok(s: &str) -> (Tok, usize) {
    let c = s.as_bytes()[0];
    if c.is_ascii_alphabetic() || c == b'_' {
        let n = s.bytes().take_while(|c| c.is_ascii_alphanumeric() || *c == b'_').count();
        return (Tok::Word(s[..n].to_ascii_uppercase()), n);
    }
    for y in SYMS {
        if s.starts_with(y) {
            return (Tok::Sym(y), y.len());
        }
    }
    panic!("bad syntax text: {s}");
}
fn parse_plain(s: &str) -> Vec<Tok> {
    let mut i = 0;
    let mut v = vec![];
    while i < s.len() {
        if s.as_bytes()[i] == b' ' {
            i += 1;
            continue;
        }
        let (t, n) = plain_tok(&s[i..]);
        v.push(t);
        i += n;
    }
    v
}

fn build() -> Isa {
    let mut entries = vec![];
    for line in include_str!("isa_table.txt").lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (pat, syn) = line.split_once(" | ").expect("isa table line");
        let bits: Vec<u8> = pat.bytes().filter(|c| *c != b' ').collect();
        assert!(bits.len() % 8 == 0, "pattern length: {line}");
        let n = bits.len();
        let (mut mask, mut value) = (0u64, 0u64);
        let mut fields: Vec<(u8, Vec<u8>)> = vec![];
        let mut par_bit = None;
        for (i, c) in bits.iter().enumerate() {
            let pos = (n - 1 - i) as u8;
            match c {
                b'0' => mask |= 1 << pos,
                b'1' => {
                    mask |= 1 << pos;
                    value |= 1 << pos
                }
                b'x' => {}
                b'E' if i == 7 => par_bit = Some(pos),
                c => match fields.iter_mut().find(|f| f.0 == *c) {
                    Some(f) => f.1.push(pos),
                    None => fields.push((*c, vec![pos])),
                },
            }
        }
        let syntaxes: Vec<Vec<Tok>> = syn.split(" ; ").map(|s| parse_syntax(s.trim())).collect();
        let name = match &syntaxes[0][0] {
            Tok::Mnem(v) => v[0].0.clone(),
            _ => unreachable!(),
        };
        entries.push(Entry {
            len: n / 8,
            mask,
            value,
            fields,
            par_bit,
            syntaxes,
            name,
            first_byte: (value >> (n - 8)) as u8,
            text: syn.split(" ; ").next().unwrap().trim().to_string(),
        });
    }
    let mut by_byte = vec![vec![]; 256];
    let mut by_name: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
    for (i, e) in entries.iter().enumerate() {
        let sh = 8 * (e.len - 1);
        let m = (e.mask >> sh) as u8;
        let v = (e.value >> sh) as u8;
        for (b, list) in by_byte.iter_mut().enumerate() {
            if b as u8 & m == v {
                list.push(i);
            }
        }
        for (j, s) in e.syntaxes.iter().enumerate() {
            if let Tok::Mnem(v) = &s[0] {
                for (n, _) in v {
                    let l = by_name.entry(n.clone()).or_default();
                    if !l.contains(&(i, j)) {
                        l.push((i, j));
                    }
                }
            }
        }
    }
    Isa { entries, by_byte, by_name }
}

pub fn isa() -> &'static Isa {
    static I: OnceLock<Isa> = OnceLock::new();
    I.get_or_init(build)
}

/// Instruction qualifiers appended after an instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Qual {
    None,
    Mmap,
    PortRead,
    PortWrite,
    Linear,
    Circular,
}
impl Qual {
    pub fn byte(self) -> Option<u8> {
        Some(match self {
            Qual::None => return None,
            Qual::Mmap => 0x98,
            Qual::PortRead => 0x99,
            Qual::PortWrite => 0x9a,
            Qual::Linear => 0x9c,
            Qual::Circular => 0x9d,
        })
    }
    pub fn from_byte(b: u8) -> Option<Qual> {
        Some(match b {
            0x98 => Qual::Mmap,
            0x99 => Qual::PortRead,
            0x9a => Qual::PortWrite,
            0x9c => Qual::Linear,
            0x9d => Qual::Circular,
            _ => return None,
        })
    }
}

/// One decoded instruction.
#[derive(Clone, Debug)]
pub struct Decoded {
    pub entry: usize,
    pub word: u64,
    /// extension constant of the Smem field, if any
    pub ext: u32,
    pub qual: Qual,
    pub par: bool,
}

/// One or two instructions fetched together, with the total byte length.
#[derive(Clone, Debug)]
pub struct Packet {
    pub insns: Vec<Decoded>,
    pub len: usize,
}

/// Number of extension bytes that follow an instruction using Smem byte `a`.
pub fn smem_ext_len(a: u8) -> usize {
    if a & 1 == 0 {
        return 0;
    }
    match a {
        0x11 => 2,
        0x31 => 3,
        0x51 => 2,
        0xd1 | 0xf1 => 2,
        _ => match a & 0x1f {
            0x0d | 0x0f => 2,
            _ => 0,
        },
    }
}

fn be(b: &[u8]) -> u64 {
    b.iter().fold(0, |v, x| v << 8 | *x as u64)
}

/// Decode a single (non-packed) instruction.
pub fn decode_one(b: &[u8]) -> Option<(Decoded, usize)> {
    let isa = isa();
    let f = *b.first()?;
    for &i in &isa.by_byte[f as usize] {
        let e = &isa.entries[i];
        if b.len() < e.len {
            continue;
        }
        let w = be(&b[..e.len]);
        if w & e.mask != e.value {
            continue;
        }
        let mut n = e.len;
        let mut ext = 0;
        if e.has_mem() {
            let k = smem_ext_len(e.get(w, b'A') as u8);
            if b.len() < n + k {
                return None;
            }
            ext = be(&b[n..n + k]) as u32;
            n += k;
        }
        let mut qual = Qual::None;
        if let Some(q) = b.get(n).and_then(|q| Qual::from_byte(*q)) {
            qual = q;
            n += 1;
        }
        let par = e.par_bit.map_or(false, |p| w >> p & 1 == 1);
        return Some((Decoded { entry: i, word: w, ext, qual, par }, n));
    }
    None
}

/// Convert a 6-bit XXXMMM modifier to the equivalent Smem byte (used by packed pairs).
pub fn xmem_to_smem(x: u8) -> u8 {
    let ar = x >> 3;
    let m = match x & 7 {
        0 => 0x01,
        1 => 0x03,
        2 => 0x05,
        3 => 0x07,
        4 => 0x13,
        5 => 0x09,
        6 => 0x15,
        _ => 0x0b,
    };
    ar << 5 | m
}
pub fn smem_to_xmem(a: u8) -> Option<u8> {
    let m = match a & 0x1f {
        0x01 => 0,
        0x03 => 1,
        0x05 => 2,
        0x07 => 3,
        0x13 => 4,
        0x09 => 5,
        0x15 => 6,
        0x0b => 7,
        _ => return None,
    };
    if a & 0x1f == 0x11 {
        return None;
    }
    Some((a >> 5) << 3 | m)
}

/// Decode the packed `8A`..`8F` forms: memory instruction paired either with an address-register
/// update (AADD/AMOV/ASUB) or with a second memory instruction.
fn decode_packed(b: &[u8]) -> Option<Packet> {
    if b.len() < 4 {
        return None;
    }
    let hi = b[0] << 4;
    let op1 = hi | (b[2] & 0xf);
    if b[3] & 0xf0 == 0x10 {
        // [8h][Smem][FDDD|l][1|p|op][rest of memory instruction][last byte]
        let mut one = vec![op1, b[1]];
        let len1 = entry_len(op1)?;
        if len1 < 2 || b.len() < 4 + (len1 - 2) + 1 {
            return None;
        }
        one.extend_from_slice(&b[4..4 + len1 - 2]);
        let mut n = 4 + len1 - 2;
        let mid = b[n];
        n += 1;
        let k = smem_ext_len(b[1]);
        if b.len() < n + k {
            return None;
        }
        one.extend_from_slice(&b[n..n + k]);
        n += k;
        let (d1, l1) = decode_one(&one)?;
        if l1 != one.len() {
            return None;
        }
        let two = [0x14, mid, (b[2] & 0xf0) | (b[3] & 0x0f)];
        let (d2, _) = decode_one(&two)?;
        Some(Packet { insns: vec![d1, d2], len: n })
    } else if b[3] >= 0xa0 {
        // [8h][XXXMMMYY][YMMM|l][op2][rest1][rest2]
        let x = b[1] >> 2;
        let y = (b[1] & 3) << 4 | b[2] >> 4;
        let op2 = b[3];
        let (l1, l2) = (entry_len(op1)?, entry_len(op2)?);
        if l1 < 2 || l2 < 2 || b.len() < 4 + l1 - 2 + l2 - 2 {
            return None;
        }
        let mut one = vec![op1, xmem_to_smem(x)];
        one.extend_from_slice(&b[4..4 + l1 - 2]);
        let mut two = vec![op2, xmem_to_smem(y)];
        two.extend_from_slice(&b[4 + l1 - 2..4 + l1 - 2 + l2 - 2]);
        let (d1, _) = decode_one(&one)?;
        let (d2, _) = decode_one(&two)?;
        Some(Packet { insns: vec![d1, d2], len: l1 + l2 })
    } else {
        None
    }
}

fn entry_len(op: u8) -> Option<usize> {
    let isa = isa();
    isa.by_byte[op as usize].iter().map(|i| &isa.entries[*i]).find(|e| e.has_mem()).map(|e| e.len)
}

/// Decode the instruction or parallel pair starting at `b`.
pub fn decode(b: &[u8]) -> Option<Packet> {
    if let Some(&f) = b.first() {
        if (0x8a..=0x8f).contains(&f) {
            return decode_packed(b);
        }
    }
    let (d1, n1) = decode_one(b)?;
    // In memory the instruction carrying E=1 always comes second.
    if let Some((d2, n2)) = decode_one(&b[n1..]) {
        // 9E/9F: XCC placed second in memory
        if d2.par || matches!(b[n1], 0x9e | 0x9f) {
            return Some(Packet { insns: vec![d1, d2], len: n1 + n2 });
        }
    }
    Some(Packet { insns: vec![d1], len: n1 })
}
