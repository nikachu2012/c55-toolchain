//! Flash / boot image writers.
use crate::coff::{self, Object, Section};

fn loadable(o: &Object) -> impl Iterator<Item = (&Section, &Vec<u8>)> {
    o.sections.iter().filter(|s| s.flags & (coff::STYP_COPY | coff::STYP_NOLOAD | coff::STYP_BSS) == 0 && s.size > 0).filter_map(|s| s.data.as_ref().map(|d| (s, d)))
}

/// Intel hex with byte addresses (load addresses).
pub fn intel(o: &Object) -> String {
    let mut out = String::new();
    let mut rec = |ty: u8, a: u16, d: &[u8]| {
        let mut b = vec![d.len() as u8, (a >> 8) as u8, a as u8, ty];
        b.extend_from_slice(d);
        let ck = b.iter().fold(0u8, |s, x| s.wrapping_add(*x)).wrapping_neg();
        out.push(':');
        for x in b {
            out += &format!("{x:02X}");
        }
        out += &format!("{ck:02X}\n");
    };
    let mut hi = 0u32;
    for (s, d) in loadable(o) {
        let mut i = 0;
        while i < d.len() {
            let a = s.paddr + i as u32;
            if a >> 16 != hi {
                hi = a >> 16;
                rec(4, 0, &(hi as u16).to_be_bytes());
            }
            let n = 16.min(d.len() - i).min(0x10000 - (a & 0xffff) as usize);
            rec(0, a as u16, &d[i..i + n]);
            i += n;
        }
    }
    rec(5, 0, &o.entry.to_be_bytes());
    rec(1, 0, &[]);
    out
}

/// Motorola S-records with byte addresses of `kind + 1` bytes (1: S1/S9, 2: S2/S8, 3: S3/S7).
pub fn srec(o: &Object, kind: u8) -> Result<String, String> {
    let n = kind as usize + 1;
    let end = loadable(o).map(|(s, d)| s.paddr as u64 + d.len() as u64).max().unwrap_or(0);
    if end > 1 << (8 * n) || (o.entry as u64) >= 1 << (8 * n) {
        return Err(format!("addresses do not fit in S{kind} records"));
    }
    let mut out = String::new();
    let mut rec = |ty: char, a: u32, d: &[u8]| {
        let mut b = vec![(d.len() + n + 1) as u8];
        b.extend_from_slice(&a.to_be_bytes()[4 - n..]);
        b.extend_from_slice(d);
        let ck = !b.iter().fold(0u8, |s, x| s.wrapping_add(*x));
        out.push('S');
        out.push(ty);
        for x in b {
            out += &format!("{x:02X}");
        }
        out += &format!("{ck:02X}\n");
    };
    for (s, d) in loadable(o) {
        for (i, c) in d.chunks(16).enumerate() {
            rec((b'0' + kind) as char, s.paddr + 16 * i as u32, c);
        }
    }
    rec((b'0' + 10 - kind) as char, o.entry, &[]);
    Ok(out)
}

/// Flat memory image from the lowest to the highest load address.
pub fn binary(o: &Object, fill: u8) -> Result<(u32, Vec<u8>), String> {
    let lo = loadable(o).map(|(s, _)| s.paddr).min().unwrap_or(0);
    let hi = loadable(o).map(|(s, d)| s.paddr + d.len() as u32).max().unwrap_or(0);
    if hi - lo > 64 << 20 {
        return Err("image would exceed 64 MiB".into());
    }
    let mut v = vec![fill; (hi - lo) as usize];
    for (s, d) in loadable(o) {
        let i = (s.paddr - lo) as usize;
        v[i..i + d.len()].copy_from_slice(d);
    }
    Ok((lo, v))
}

/// Boot table of the C5501/02/03/06/07/09/10 ROM bootloaders (TI SPRA375, SPRA763).
///
/// All header fields are 32 bits, big endian: entry point (byte address), number of register
/// settings, the settings as 16-bit `(address, value)` pairs, then for every section the size in
/// bytes, the byte address and the data. Data that does not start or end on a word boundary
/// is padded there; the size does not include the padding. A zero size ends the table.
pub fn boot_c5510(o: &Object, regs: &[(u16, u16)]) -> Result<Vec<u8>, String> {
    let mut v = o.entry.to_be_bytes().to_vec();
    v.extend((regs.len() as u32).to_be_bytes());
    for (a, d) in regs {
        v.extend(a.to_be_bytes());
        v.extend(d.to_be_bytes());
    }
    for (s, d) in loadable(o) {
        if d.len() < 2 {
            return Err(format!("section '{}' has one byte; the bootloader needs at least two", s.name));
        }
        v.extend((d.len() as u32).to_be_bytes());
        v.extend(s.paddr.to_be_bytes());
        if s.paddr % 2 == 1 {
            v.push(0);
        }
        v.extend_from_slice(d);
        if (s.paddr as usize + d.len()) % 2 == 1 {
            v.push(0);
        }
    }
    v.extend([0; 4]);
    Ok(v)
}

/// Unencrypted boot image of the C5504/05/14/15 ROM bootloader (TI SPRABD7).
///
/// 16-bit big-endian words: signature 0x09AA, entry point (32-bit byte address), number of register
/// settings, `(address, value)` pairs, then for every section the size in words, the 32-bit word
/// address and the data, padded so that address and data fill a multiple of 64 bits.
/// A zero word ends the image.
pub fn boot_c5515(o: &Object, regs: &[(u16, u16)]) -> Vec<u8> {
    let mut v = 0x09aau16.to_be_bytes().to_vec();
    v.extend(o.entry.to_be_bytes());
    v.extend((regs.len() as u16).to_be_bytes());
    for (a, d) in regs {
        v.extend(a.to_be_bytes());
        v.extend(d.to_be_bytes());
    }
    // the loader writes whole words: join sections that share or touch a word
    let mut secs: Vec<_> = loadable(o).map(|(s, d)| (s.paddr, d)).collect();
    secs.sort_by_key(|x| x.0);
    let mut runs: Vec<(u32, Vec<u8>)> = vec![];
    for (a, d) in secs {
        match runs.last_mut() {
            Some((b, r)) if a & !1 <= *b + r.len() as u32 => {
                r.resize((a - *b) as usize, 0);
                r.extend_from_slice(d);
            }
            _ => {
                let mut r = vec![0; (a & 1) as usize];
                r.extend_from_slice(d);
                runs.push((a & !1, r));
            }
        }
    }
    for (a, mut r) in runs {
        r.resize((r.len() + 1) & !1, 0);
        for (i, c) in r.chunks(0xfffe * 2).enumerate() {
            v.extend(((c.len() / 2) as u16).to_be_bytes());
            v.extend((a / 2 + 0xfffe * i as u32).to_be_bytes());
            v.extend_from_slice(c);
            let n = c.len() + 4;
            // the vendor's converter fills with 0x2020, and other tools recognize the padding by it
            v.resize(v.len() + (n + 7) / 8 * 8 - n, 0x20);
        }
    }
    v.extend([0, 0]);
    v
}
