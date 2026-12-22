//! TI COFF2 object and executable files, as used by the C5500 tools (target id 0x9C).
//!
//! All addresses and sizes in the file are bytes. Relocated *field contents* follow the
//! C55x convention: word addresses for data, byte addresses for code.
use std::collections::HashMap;

pub const MAGIC: u16 = 0xc2;
pub const TARGET_C55: u16 = 0x9c;

pub const F_RELFLG: u16 = 0x0001;
pub const F_EXEC: u16 = 0x0002;
/// What the TI tools write for the large memory model (0x2c0 is small, 0x230 huge); their linker does not mix them.
pub const F_LARGE: u16 = 0x02e0;

pub const STYP_NOLOAD: u32 = 0x02;
pub const STYP_COPY: u32 = 0x10;
pub const STYP_TEXT: u32 = 0x20;
pub const STYP_DATA: u32 = 0x40;
pub const STYP_BSS: u32 = 0x80;
pub const STYP_CLINK: u32 = 0x4000;
pub const STYP_VECTOR: u32 = 0x8000;

pub const C_EXT: u8 = 2;
pub const C_STAT: u8 = 3;
pub const C_LABEL: u8 = 6;
pub const C_FILE: u8 = 103;

pub mod rel {
    pub const ABS: u16 = 0;
    pub const REL24: u16 = 0x05;
    pub const BYTE: u16 = 0x0f;
    pub const WORD: u16 = 0x10;
    pub const LONG: u16 = 0x11;
    pub const DMA: u16 = 0x78;
    pub const REL23: u16 = 0x7c;
    pub const K8U: u16 = 0x88;
    pub const K16U: u16 = 0x89;
    pub const K8S: u16 = 0x8a;
    pub const K16S: u16 = 0x8b;
    pub const L8U: u16 = 0x8c;
    pub const L16U: u16 = 0x8d;
    pub const L8S: u16 = 0x8e;
    pub const L16S: u16 = 0x8f;
    pub const ADD: u16 = 0x4000;
    pub const SUB: u16 = 0x4001;
    pub const NEG: u16 = 0x4002;
    pub const MPY: u16 = 0x4003;
    pub const DIV: u16 = 0x4004;
    pub const MOD: u16 = 0x4005;
    pub const SR: u16 = 0x4006;
    pub const ASR: u16 = 0x4007;
    pub const SL: u16 = 0x4008;
    pub const AND: u16 = 0x4009;
    pub const OR: u16 = 0x400a;
    pub const XOR: u16 = 0x400b;
    pub const NOTB: u16 = 0x400c;
    pub const ULDFLD: u16 = 0x400d;
    pub const SLDFLD: u16 = 0x400e;
    pub const USTFLD: u16 = 0x400f;
    pub const SSTFLD: u16 = 0x4010;
    pub const PUSH: u16 = 0x4011;
    pub const PUSHSK: u16 = 0x4012;
    pub const PUSHUK: u16 = 0x4013;
    pub const PUSHPC: u16 = 0x4014;
    pub const DUP: u16 = 0x4015;
    pub const XSTFLD: u16 = 0x4016;
}

#[derive(Clone, Debug, Default)]
pub struct Reloc {
    /// byte offset in the section
    pub addr: u32,
    /// symbol table index (0xffffffff: section-relative) or an operand of the expression operators
    pub sym: u32,
    pub ext: u16,
    pub ty: u16,
}

#[derive(Clone, Debug, Default)]
pub struct Section {
    pub name: String,
    pub paddr: u32,
    pub vaddr: u32,
    pub size: u32,
    pub data: Option<Vec<u8>>,
    pub relocs: Vec<Reloc>,
    pub flags: u32,
    pub reserved: u16,
    pub page: u16,
}
impl Section {
    pub fn is_text(&self) -> bool {
        self.flags & STYP_TEXT != 0
    }
    /// alignment in bytes
    pub fn align(&self) -> u32 {
        1 << (self.flags >> 8 & 15)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Symbol {
    pub name: String,
    pub value: u32,
    /// 1-based section number, 0 undefined, -1 absolute, -2 debug
    pub sect: i16,
    pub ty: u16,
    pub class: u8,
    pub aux: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct Object {
    pub flags: u16,
    pub entry: u32,
    pub sections: Vec<Section>,
    pub symbols: Vec<Symbol>,
}

struct R<'a>(&'a [u8]);
impl R<'_> {
    fn b(&self, o: usize, n: usize) -> Result<&[u8], String> {
        self.0.get(o..o.wrapping_add(n)).ok_or_else(|| "truncated COFF file".to_string())
    }
    fn u16(&self, o: usize) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.b(o, 2)?.try_into().unwrap()))
    }
    fn u32(&self, o: usize) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.b(o, 4)?.try_into().unwrap()))
    }
}

pub fn is_coff(b: &[u8]) -> bool {
    b.len() >= 22 && b[0] == 0xc2 && b[1] == 0 && u16::from_le_bytes([b[20], b[21]]) == TARGET_C55
}

impl Object {
    pub fn parse(b: &[u8]) -> Result<Object, String> {
        if !is_coff(b) {
            return Err("not a C55x COFF2 file".into());
        }
        let r = R(b);
        let nsec = r.u16(2)? as usize;
        let symp = r.u32(8)? as usize;
        let nsym = r.u32(12)? as usize;
        let opt = r.u16(16)? as usize;
        let flags = r.u16(18)?;
        let strs = symp + nsym * 18;
        let name = |o: usize| -> Result<String, String> {
            let n = r.b(o, 8)?;
            let v = if n[..4] == [0; 4] && r.u32(o + 4)? != 0 {
                let s = strs + r.u32(o + 4)? as usize;
                let t = b.get(s..).ok_or("bad string table offset")?;
                &t[..t.iter().position(|c| *c == 0).unwrap_or(t.len())]
            } else {
                &n[..n.iter().position(|c| *c == 0).unwrap_or(8)]
            };
            Ok(v.iter().map(|c| *c as char).collect())
        };
        let mut ob = Object { flags, ..Default::default() };
        if opt >= 28 {
            ob.entry = r.u32(22 + 16)?;
        }
        for i in 0..nsec {
            let o = 22 + opt + i * 48;
            let size = r.u32(o + 16)?;
            let raw = r.u32(o + 20)? as usize;
            let flags = r.u32(o + 40)?;
            let relp = r.u32(o + 24)? as usize;
            let nrel = r.u32(o + 32)? as usize;
            let mut s = Section {
                name: name(o)?,
                paddr: r.u32(o + 8)?,
                vaddr: r.u32(o + 12)?,
                size,
                flags,
                reserved: r.u16(o + 44)?,
                page: r.u16(o + 46)?,
                ..Default::default()
            };
            if raw != 0 {
                s.data = Some(r.b(raw, size as usize)?.to_vec());
            }
            for k in 0..nrel {
                let q = relp + 12 * k;
                s.relocs.push(Reloc { addr: r.u32(q)?, sym: r.u32(q + 4)?, ext: r.u16(q + 8)?, ty: r.u16(q + 10)? });
            }
            ob.sections.push(s);
        }
        let mut i = 0;
        while i < nsym {
            let o = symp + i * 18;
            let naux = r.b(o + 17, 1)?[0] as usize;
            ob.symbols.push(Symbol {
                name: name(o)?,
                value: r.u32(o + 8)?,
                sect: r.u16(o + 12)? as i16,
                ty: r.u16(o + 14)?,
                class: r.b(o + 16, 1)?[0],
                aux: r.b(o + 18, 18 * naux)?.to_vec(),
            });
            // keep indices aligned with the file: auxiliary records become placeholders
            for _ in 0..naux {
                ob.symbols.push(Symbol { class: 0xff, sect: -2, ..Default::default() });
            }
            i += 1 + naux;
        }
        Ok(ob)
    }

    /// Serialize. `symbols` must contain a placeholder (class 0xff) after each symbol with aux data.
    pub fn write(&self) -> Vec<u8> {
        let mut strs: Vec<u8> = vec![0; 4];
        let mut known: HashMap<String, u32> = HashMap::new();
        let mut name = |n: &str| -> [u8; 8] {
            let bytes: Vec<u8> = n.chars().map(|c| c as u8).collect();
            let mut o = [0u8; 8];
            if bytes.len() <= 8 {
                o[..bytes.len()].copy_from_slice(&bytes);
            } else {
                let p = *known.entry(n.to_string()).or_insert_with(|| {
                    let p = strs.len() as u32;
                    strs.extend_from_slice(&bytes);
                    strs.push(0);
                    p
                });
                o[4..].copy_from_slice(&p.to_le_bytes());
            }
            o
        };
        let exec = self.flags & F_EXEC != 0;
        let opt = if exec { 28 } else { 0 };
        let mut pos = 22 + opt + 48 * self.sections.len();
        let mut heads = vec![];
        let mut body = vec![];
        for s in &self.sections {
            let raw = match &s.data {
                Some(d) => {
                    let p = pos;
                    body.extend_from_slice(d);
                    pos += d.len();
                    p
                }
                None => 0,
            };
            heads.push((s, raw, 0));
        }
        for h in &mut heads {
            if !h.0.relocs.is_empty() {
                h.2 = pos;
                for r in &h.0.relocs {
                    body.extend_from_slice(&r.addr.to_le_bytes());
                    body.extend_from_slice(&r.sym.to_le_bytes());
                    body.extend_from_slice(&r.ext.to_le_bytes());
                    body.extend_from_slice(&r.ty.to_le_bytes());
                    pos += 12;
                }
            }
        }
        let mut out = vec![];
        out.extend_from_slice(&MAGIC.to_le_bytes());
        out.extend_from_slice(&(self.sections.len() as u16).to_le_bytes());
        // Zero timestamp: identical inputs give identical files.
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(pos as u32).to_le_bytes());
        out.extend_from_slice(&(self.symbols.len() as u32).to_le_bytes());
        out.extend_from_slice(&(opt as u16).to_le_bytes());
        out.extend_from_slice(&self.flags.to_le_bytes());
        out.extend_from_slice(&TARGET_C55.to_le_bytes());
        if exec {
            let sum = |f: u32| self.sections.iter().filter(|s| s.flags & f != 0 && s.flags & STYP_COPY == 0).map(|s| s.size).sum::<u32>();
            let first = |f: u32| self.sections.iter().find(|s| s.flags & f != 0 && s.size > 0).map_or(0, |s| s.vaddr);
            out.extend_from_slice(&0x0108u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            for v in [sum(STYP_TEXT), sum(STYP_DATA), sum(STYP_BSS), self.entry, first(STYP_TEXT), first(STYP_DATA)] {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        for (s, raw, relp) in &heads {
            out.extend_from_slice(&name(&s.name));
            for v in [s.paddr, s.vaddr, s.size, *raw as u32, *relp as u32, 0, s.relocs.len() as u32, 0, s.flags] {
                out.extend_from_slice(&v.to_le_bytes());
            }
            out.extend_from_slice(&s.reserved.to_le_bytes());
            out.extend_from_slice(&s.page.to_le_bytes());
        }
        out.extend_from_slice(&body);
        for s in &self.symbols {
            if s.class == 0xff {
                continue;
            }
            out.extend_from_slice(&name(&s.name));
            out.extend_from_slice(&s.value.to_le_bytes());
            out.extend_from_slice(&(s.sect as u16).to_le_bytes());
            out.extend_from_slice(&s.ty.to_le_bytes());
            out.push(s.class);
            out.push((s.aux.len() / 18) as u8);
            out.extend_from_slice(&s.aux);
        }
        let n = strs.len() as u32;
        strs[..4].copy_from_slice(&n.to_le_bytes());
        out.extend_from_slice(&strs);
        out
    }

    pub fn section_of(&self, s: &Symbol) -> Option<&Section> {
        if s.sect > 0 {
            self.sections.get(s.sect as usize - 1)
        } else {
            None
        }
    }
}
