//! Executes single instructions on the simulator and compares registers and memory
//! with the values in `vectors/semantics.tsv`.
use c55::sim::Sim;
use std::collections::HashMap;

const STATUS: &[(&str, usize, u32)] = &[
    ("ACOV0", 0, 10), ("ACOV1", 0, 9), ("ACOV2", 0, 15), ("ACOV3", 0, 14), ("TC1", 0, 13), ("TC2", 0, 12), ("CARRY", 0, 11),
    ("M40", 1, 10), ("SATD", 1, 9), ("SXMD", 1, 8), ("FRCT", 1, 6), ("RDM", 2, 10), ("SATA", 3, 5), ("SMUL", 3, 1),
];

fn reg<'a>(s: &'a mut Sim, k: &str) -> Option<(&'a mut u32, bool)> {
    let r = &mut s.r;
    let n = k.bytes().last()?.wrapping_sub(b'0') as usize;
    Some(match k {
        "CDP" => (&mut r.cdp, false),
        "SP" => (&mut r.sp, false),
        "SSP" => (&mut r.ssp, false),
        _ if k.len() == 3 && k.starts_with("AR") => (&mut r.ar[n], false),
        _ if k.len() == 4 && k.starts_with("XAR") => (&mut r.ar[n], true),
        _ => return None,
    })
}
fn short<'a>(s: &'a mut Sim, k: &str) -> Option<&'a mut u16> {
    let r = &mut s.r;
    Some(match k {
        "T0" => &mut r.t[0],
        "T1" => &mut r.t[1],
        "T2" => &mut r.t[2],
        "T3" => &mut r.t[3],
        "TRN0" => &mut r.trn[0],
        "TRN1" => &mut r.trn[1],
        "CSR" => &mut r.csr,
        "BRC1" => &mut r.brc[1],
        "BRS1" => &mut r.brs1,
        "ST0_55" => &mut r.st[0],
        "ST2_55" => &mut r.st[2],
        _ => return None,
    })
}

fn set(s: &mut Sim, k: &str, v: u64) {
    if let Some(n) = k.strip_prefix("AC").filter(|n| n.len() == 1) {
        s.r.ac[n.parse::<usize>().unwrap()] = ((v << 24) as i64) >> 24;
    } else if let Some((r, _)) = reg(s, k) {
        *r = v as u32;
    } else if let Some(r) = short(s, k) {
        *r = v as u16;
    } else if let Some(b) = STATUS.iter().find(|b| b.0 == k) {
        s.r.st[b.1] = s.r.st[b.1] & !(1 << b.2) | (v as u16) << b.2;
    } else {
        let a = addr(s, k);
        s.set_word(a, v as u16);
    }
}
fn addr(s: &mut Sim, k: &str) -> u32 {
    match k.strip_prefix('*') {
        Some(r) => *reg(s, r).unwrap_or_else(|| panic!("bad key {k}")).0,
        None => u32::from_str_radix(k, 16).unwrap_or_else(|_| panic!("bad key {k}")),
    }
}
fn get(s: &mut Sim, k: &str, before: &HashMap<String, u32>) -> u64 {
    if let Some(n) = k.strip_prefix("AC").filter(|n| n.len() == 1) {
        return s.r.ac[n.parse::<usize>().unwrap()] as u64 & 0xff_ffff_ffff;
    }
    if let Some((r, x)) = reg(s, k) {
        return if x { *r } else { *r & 0xffff } as u64;
    }
    if let Some(r) = short(s, k) {
        return *r as u64;
    }
    if let Some(b) = STATUS.iter().find(|b| b.0 == k) {
        return (s.r.st[b.1] >> b.2 & 1) as u64;
    }
    // "*ARn" refers to the location the pointer addressed before the instruction
    let a = before.get(k).copied().unwrap_or_else(|| addr(s, k));
    s.word(a) as u64
}

#[test]
fn semantics() {
    let path = std::env::var("C55_SEMANTICS").unwrap_or("tests/vectors/semantics.tsv".into());
    let text = std::fs::read_to_string(path).unwrap();
    let (mut n, mut bad) = (0, vec![]);
    for l in text.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        let f: Vec<&str> = l.split('\t').collect();
        n += 1;
        let src = format!("\t.cpl_on\n\t.arms_on\n\t.text\n\t{}\n\tNOP\n", f[0].replace(" ; ", "\n\t").replace(" :: ", "\n\t:: "));
        let o = match c55::asm::assemble_str("t", &src, Default::default()) {
            Ok(o) => o.object,
            Err(e) => {
                bad.push(format!("{}: {}", f[0], e[0]));
                continue;
            }
        };
        let code = o.sections[0].data.clone().unwrap();
        let mut s = Sim::new();
        s.r.st = [0, 1 << 14 | 1 << 8, 1 << 15, 2]; // CPL, SXMD, ARMS, SMUL
        for i in 0..8 {
            s.r.ar[i] = 0x1000 * (i as u32 + 1);
        }
        s.r.cdp = 0xa000;
        let base = 0x20000u32;
        for (i, c) in code.chunks(2).enumerate() {
            s.set_word(base / 2 + i as u32, (c[0] as u16) << 8 | *c.get(1).unwrap_or(&0x20) as u16);
        }
        let items = |t: &str| -> Vec<(String, u64)> {
            t.split(',').map(|x| x.split_once('=').unwrap()).map(|(k, v)| (k.to_string(), u64::from_str_radix(v, 16).unwrap())).collect()
        };
        for (k, v) in items(f[1]) {
            set(&mut s, &k, v);
        }
        let mut at = HashMap::new();
        for (k, _) in items(f[2]).iter().filter(|k| k.0.starts_with('*')) {
            let a = addr(&mut s, k);
            at.insert(k.clone(), a);
        }
        s.r.pc = base;
        let end = base + code.len() as u32 - 1;
        let mut err = None;
        for _ in 0..100 {
            if s.r.pc >= end {
                break;
            }
            if let Err(e) = s.step() {
                err = Some(e);
                break;
            }
        }
        let mut d = vec![];
        for (k, v) in items(f[2]) {
            let g = get(&mut s, &k, &at);
            if g != v {
                d.push(format!("{k}: expected {v:x}, got {g:x}"));
            }
        }
        if let Some(e) = err {
            d.push(e);
        }
        if !d.is_empty() {
            bad.push(format!("{}   [{}]  {}", f[0], f[1], d.join("; ")));
        }
    }
    for b in &bad {
        eprintln!("{b}");
    }
    assert!(bad.is_empty(), "{} of {n} vectors fail", bad.len());
}
