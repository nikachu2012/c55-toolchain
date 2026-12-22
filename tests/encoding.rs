//! Checks the assembler and disassembler against known-good machine code.
//!
//! `vectors/encodings.tsv` holds `hex<TAB>instruction` pairs produced by the vendor assembler.
//! C55_VECTORS can point to another file of the same format.
use c55::asm::{assemble_str, Options};
use c55::disasm::packet_text;
use c55::isa::decode;

fn asm(text: &str) -> Result<Vec<u8>, String> {
    let src = format!("\t.cpl_on\n\t.arms_on\n\t.text\n\t{}\n", text.replace(" || ", "\n||\t"));
    let o = assemble_str("t", &src, Options::default()).map_err(|e| e.join("; "))?;
    Ok(o.object.sections[0].data.clone().unwrap())
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

#[test]
fn encodings() {
    let path = std::env::var("C55_VECTORS").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors/encodings.tsv").into());
    let t = std::fs::read_to_string(path).unwrap();
    let (mut n, mut bad) = (0, vec![]);
    for l in t.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        let (h, i) = l.split_once('\t').unwrap();
        n += 1;
        match asm(i) {
            Ok(b) if hex(&b) == h => {}
            Ok(b) => bad.push(format!("{i}: got {} want {h}", hex(&b))),
            Err(e) => bad.push(format!("{i}: {e} (want {h})")),
        }
        // the disassembly must reassemble to the same bytes
        let b: Vec<u8> = (0..h.len() / 2).map(|k| u8::from_str_radix(&h[2 * k..2 * k + 2], 16).unwrap()).collect();
        match decode(&b) {
            Some(p) if p.len == b.len() => {
                let d = packet_text(&p, 0, &|_, _| None).join(" ");
                match asm(&d) {
                    Ok(x) if x == b => {}
                    r => bad.push(format!("{h}: disassembled '{d}' ({i}) -> {r:02x?}")),
                }
            }
            p => bad.push(format!("{h}: decode {:?} ({i})", p.map(|p| p.len))),
        }
    }
    for b in bad.iter().take(60) {
        eprintln!("{b}");
    }
    assert!(bad.is_empty(), "{} mismatches in {n} vectors", bad.len());
}

/// Disassemble and reassemble every text section of the COFF files listed in C55_ROUNDTRIP
/// (a file with one path per line). Skipped when the variable is not set.
#[test]
fn roundtrip_objects() {
    let Ok(list) = std::env::var("C55_ROUNDTRIP") else { return };
    let (mut n, mut seen) = (0usize, std::collections::HashSet::new());
    let mut bad = std::collections::BTreeMap::new();
    for f in std::fs::read_to_string(list).unwrap().lines() {
        for (name, o) in c55::cli::objects(f).unwrap() {
            for s in o.sections.iter().filter(|s| s.is_text() && !s.name.contains("vec")) {
                let Some(d) = s.data.as_ref() else { continue };
                let mut i = 0;
                while i < d.len() {
                    let Some(p) = decode(&d[i..]) else {
                        bad.entry(format!("undecodable {:02x}", d[i])).or_insert(format!("{name} {}+{i:#x}", s.name));
                        i += 1;
                        continue;
                    };
                    let b = &d[i..i + p.len];
                    n += 1;
                    if seen.insert(b.to_vec()) {
                        // position the instruction so that PC-relative operands stay non-negative
                        let t = packet_text(&p, 0x20000, &|_, _| None).join(" ");
                        let pcrel = t.contains(" 0x0");
                        if !pcrel {
                            match asm(&t) {
                                Ok(x) if x == b => {}
                                r => {
                                    bad.insert(format!("{} {t} -> {}", hex(b), r.map_or_else(|e| e, |x| hex(&x))), format!("{name}+{i:#x}"));
                                }
                            }
                        }
                    }
                    i += p.len;
                }
            }
        }
    }
    for (k, v) in bad.iter().take(150) {
        eprintln!("{k}   [{v}]");
    }
    eprintln!("{n} instructions, {} distinct, {} problems", seen.len(), bad.len());
    assert!(bad.is_empty());
}
