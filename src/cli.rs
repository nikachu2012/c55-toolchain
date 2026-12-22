//! Command-line front ends.
use crate::{ar, asm, coff, disasm, hex, isa};
use std::path::{Path, PathBuf};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn read(p: &str) -> Result<Vec<u8>, String> {
    std::fs::read(p).map_err(|e| format!("{p}: {e}"))
}
pub fn save(p: &str, d: &[u8]) -> Result<(), String> {
    std::fs::write(p, d).map_err(|e| format!("{p}: {e}"))
}

/// Run a tool body, printing its error with the tool's name.
pub fn run(tool: &str, f: impl FnOnce() -> Result<i32, String>) -> i32 {
    match f() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{tool}: error: {e}");
            1
        }
    }
}

/// Write to stdout, ignoring a closed pipe.
pub fn print(s: &str) {
    use std::io::Write;
    let _ = std::io::stdout().write_all(s.as_bytes());
}

/// Handle --help and --version; returns true when the program should exit.
pub fn common(tool: &str, a: &[String], usage: &str) -> bool {
    if a.iter().any(|x| x == "--version") {
        print(&format!("{tool} (c55-toolchain) {VERSION}\n"));
        return true;
    }
    if a.is_empty() || a.iter().any(|x| x == "--help") {
        print(&format!("usage: {usage}\n"));
        return true;
    }
    false
}

/// Value of an option written `-oX` or `-o X`.
pub fn optval(a: &[String], i: &mut usize, name: &str) -> Option<Result<String, String>> {
    let x = &a[*i];
    if x == name {
        *i += 1;
        return Some(a.get(*i).cloned().ok_or(format!("{name} needs a value")));
    }
    x.strip_prefix(name).filter(|r| !r.is_empty()).map(|r| Ok(r.to_string()))
}

pub fn as_main(a: Vec<String>) -> i32 {
    if common("c55-as", &a, "c55-as [-o out.obj] [-I dir] [-D name[=value]] [-l listing] [-g] input.asm") {
        return a.is_empty() as i32;
    }
    run("c55-as", || {
        let mut o = asm::Options::default();
        let (mut input, mut out, mut lst) = (None, None, None);
        let mut i = 0;
        while i < a.len() {
            if a[i] == "-g" {
                o.keep_locals = true;
            } else if let Some(v) = optval(&a, &mut i, "-o") {
                out = Some(v?);
            } else if let Some(v) = optval(&a, &mut i, "-I") {
                o.include.push(PathBuf::from(v?));
            } else if let Some(v) = optval(&a, &mut i, "-D") {
                let v = v?;
                let (n, x) = v.split_once('=').unwrap_or((&v, "1"));
                o.defines.push((n.into(), x.into()));
            } else if let Some(v) = optval(&a, &mut i, "-l") {
                lst = Some(v?);
                o.listing = true;
            } else if a[i].starts_with('-') {
                return Err(format!("unknown option '{}'", a[i]));
            } else if input.replace(a[i].clone()).is_some() {
                return Err("only one input file is accepted".into());
            }
            i += 1;
        }
        let input = input.ok_or("no input file")?;
        let out = out.unwrap_or_else(|| Path::new(&input).with_extension("obj").display().to_string());
        match asm::assemble_file(Path::new(&input), o) {
            Ok(r) => {
                for w in r.warnings {
                    eprintln!("{w}");
                }
                if let Some(l) = lst {
                    save(&l, r.listing.as_bytes())?;
                }
                save(&out, &r.object.write())?;
                Ok(0)
            }
            Err(e) => {
                for m in &e {
                    eprintln!("{m}");
                }
                Ok(1)
            }
        }
    })
}

/// Objects contained in a file: the file itself, or every member of an archive.
pub fn objects(p: &str) -> Result<Vec<(String, coff::Object)>, String> {
    let b = read(p)?;
    if ar::is_archive(&b) {
        let mut v = vec![];
        for m in ar::parse(&b).map_err(|e| format!("{p}: {e}"))? {
            v.push((format!("{p}({})", m.name), coff::Object::parse(&m.data).map_err(|e| format!("{p}({}): {e}", m.name))?));
        }
        return Ok(v);
    }
    Ok(vec![(p.to_string(), coff::Object::parse(&b).map_err(|e| format!("{p}: {e}"))?)])
}

pub fn objdump_main(a: Vec<String>) -> i32 {
    if common("c55-objdump", &a, "c55-objdump [-d] [-h] [-t] [-r] [-s] [-n] [-j section] file...\n  -d disassemble (-D every section)  -n addresses instead of names in operands\n  -h section headers  -t symbols  -r relocations  -s raw contents") {
        return a.is_empty() as i32;
    }
    run("c55-objdump", || {
        let (mut fl, mut files, mut only) = (String::new(), vec![], None);
        let mut i = 0;
        while i < a.len() {
            if let Some(v) = optval(&a, &mut i, "-j") {
                only = Some(v?);
            } else if let Some(x) = a[i].strip_prefix('-') {
                if let Some(c) = x.chars().find(|c| !"dhtrsDn".contains(*c)) {
                    return Err(format!("unknown option '-{c}'"));
                }
                fl += x;
            } else {
                files.push(a[i].clone());
            }
            i += 1;
        }
        if fl.is_empty() || fl == "n" {
            fl += "d";
        }
        for f in files {
            for (n, o) in objects(&f)? {
                let mut s = format!("\n{n}:  TI COFF2, C55x{}\n", if o.flags & coff::F_EXEC != 0 { format!(", executable, entry {:#08x}", o.entry) } else { String::new() });
                let sel = |x: &coff::Section| only.as_ref().map_or(true, |j| *j == x.name);
                if fl.contains('h') {
                    s += "\nIdx Name                     Size     VMA      LMA      Align Flags  (sizes and addresses in bytes)\n";
                    for (i, x) in o.sections.iter().enumerate().filter(|x| sel(x.1)) {
                        s += &format!("{i:3} {:24} {:08x} {:08x} {:08x} {:5} {:#x}\n", x.name, x.size, x.vaddr, x.paddr, x.align(), x.flags);
                    }
                }
                if fl.contains('t') {
                    s += "\nSymbols:\n";
                    for (i, y) in o.symbols.iter().enumerate().filter(|y| y.1.class != 0xff) {
                        s += &format!("{i:5} {:08x} {:3} {:3} {}\n", y.value, y.sect, y.class, y.name);
                    }
                }
                if fl.contains('r') {
                    for x in o.sections.iter().filter(|x| !x.relocs.is_empty() && sel(x)) {
                        s += &format!("\nRelocations of {}:\n", x.name);
                        for r in &x.relocs {
                            let n = if r.ty >= 0x4000 && r.ty != 0x4011 { format!("{:#x}", r.sym) } else { o.symbols.get(r.sym as usize).map_or("*section*".into(), |y| y.name.clone()) };
                            s += &format!("  {:06x} {:04x} {n}\n", r.addr, r.ty);
                        }
                    }
                }
                for (i, x) in o.sections.iter().enumerate().filter(|x| sel(x.1)) {
                    if fl.contains('s') {
                        if let Some(d) = &x.data {
                            s += &format!("\nContents of {}:\n", x.name);
                            for (k, c) in d.chunks(16).enumerate() {
                                s += &format!("  {:06x} ", x.vaddr as usize + 16 * k);
                                for w in c.chunks(2) {
                                    s += " ";
                                    for b in w {
                                        s += &format!("{b:02x}");
                                    }
                                }
                                s += "\n";
                            }
                        }
                    }
                    if fl.contains('D') || fl.contains('d') && x.is_text() {
                        disasm::dump_section(&o, i, fl.contains('n'), &mut s);
                    }
                }
                print(&s);
            }
        }
        Ok(0)
    })
}

pub fn nm_main(a: Vec<String>) -> i32 {
    if common("c55-nm", &a, "c55-nm [-g] [-u] [-n] [-p] [-r] file...\n  -g external symbols only  -u undefined symbols only\n  -n sort by address  -p do not sort  -r reverse order") {
        return a.is_empty() as i32;
    }
    run("c55-nm", || {
        let (fl, files): (Vec<_>, Vec<_>) = a.into_iter().partition(|x| x.starts_with('-'));
        let fl = fl.concat().replace('-', "");
        if let Some(c) = fl.chars().find(|c| !"gnpru".contains(*c)) {
            return Err(format!("unknown option '-{c}'"));
        }
        print(&nm_text(&files, &fl)?);
        Ok(0)
    })
}

/// Symbols of the files. Flags: g external only, u undefined only, n by address, p unsorted, r reversed, f with file names.
pub fn nm_text(files: &[String], flags: &str) -> Result<String, String> {
    let on = |c: char| flags.contains(c);
    let mut s = String::new();
    for f in files {
        let v = objects(f)?;
        let many = v.len() > 1;
        for (n, o) in v {
            if many {
                s += &format!("\n{n}:\n");
            }
            let mut l: Vec<_> = o.symbols.iter().filter(|y| y.class == coff::C_EXT || !on('g') && y.class == coff::C_LABEL).filter(|y| !on('u') || y.sect == 0).collect();
            if !on('p') {
                l.sort_by(|a, b| a.name.cmp(&b.name));
            }
            if on('n') {
                l.sort_by_key(|y| y.value);
            }
            if on('r') {
                l.reverse();
            }
            for y in l {
                let c = match (y.sect, o.section_of(y)) {
                    (0, _) => 'U',
                    (_, Some(s)) if s.is_text() => 'T',
                    (_, Some(s)) if s.flags & coff::STYP_BSS != 0 => 'B',
                    (_, Some(_)) => 'D',
                    _ => 'A',
                };
                let c = if y.class == coff::C_EXT { c } else { c.to_ascii_lowercase() };
                if on('f') {
                    s += &format!("{n}: ");
                }
                s += &if c == 'U' { format!("         U {}\n", y.name) } else { format!("{:08x} {c} {}\n", y.value, y.name) };
            }
        }
    }
    Ok(s)
}

pub fn size_main(a: Vec<String>) -> i32 {
    if common("c55-size", &a, "c55-size file...") {
        return a.is_empty() as i32;
    }
    run("c55-size", || {
        print("    code     data      bss    total  file (bytes)\n");
        for f in &a {
            for (n, o) in objects(f)? {
                let sum = |k: u32| o.sections.iter().filter(|s| s.flags & coff::STYP_COPY == 0 && s.flags & k != 0).map(|s| s.size).sum::<u32>();
                let (t, d, b) = (sum(coff::STYP_TEXT), sum(coff::STYP_DATA), sum(coff::STYP_BSS));
                print(&format!("{t:8} {d:8} {b:8} {:8}  {n}\n", t + d + b));
            }
        }
        Ok(0)
    })
}

pub fn ar_main(a: Vec<String>) -> i32 {
    if common("c55-ar", &a, "c55-ar {r|t|x|d}[v] archive [file...]\n  r add or replace  t list  x extract  d delete") {
        return a.is_empty() as i32;
    }
    run("c55-ar", || {
        let op = a[0].trim_start_matches('-');
        let lib = a.get(1).ok_or("no archive given")?;
        let files = &a[2..];
        let base = |f: &str| Path::new(f).file_name().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
        let mut m = match std::fs::read(lib) {
            Ok(b) => ar::parse(&b).map_err(|e| format!("{lib}: {e}"))?,
            Err(_) if op.contains('r') => vec![],
            Err(e) => return Err(format!("{lib}: {e}")),
        };
        match op.chars().find(|c| "rtxda".contains(*c)) {
            Some('r') | Some('a') => {
                for f in files {
                    let x = ar::Member { name: base(f), data: read(f)? };
                    match m.iter_mut().find(|y| y.name == x.name) {
                        Some(y) => *y = x,
                        None => m.push(x),
                    }
                }
                save(lib, &ar::write(&m))?;
            }
            Some('t') => {
                for x in &m {
                    print(&if op.contains('v') { format!("{:8} {}\n", x.data.len(), x.name) } else { format!("{}\n", x.name) });
                }
            }
            Some('x') => {
                for x in m.iter().filter(|x| files.is_empty() || files.contains(&x.name)) {
                    // member names come from the archive: never write outside the current directory
                    save(&base(&x.name), &x.data)?;
                }
            }
            Some('d') => {
                m.retain(|x| !files.contains(&x.name));
                save(lib, &ar::write(&m))?;
            }
            _ => return Err(format!("unknown operation '{op}'")),
        }
        Ok(0)
    })
}

pub fn objcopy_main(a: Vec<String>) -> i32 {
    if common(
        "c55-objcopy",
        &a,
        "c55-objcopy -O FORMAT [options] input.out output\n  ihex, srec    Intel HEX, Motorola S-records (byte addresses)\n  binary        memory image; --fill BYTE: value for gaps (default 0xFF)\n  boot-c5510    table for the ROM bootloader of the C5501/02/03/06/07/09/10\n  boot-c5515    unencrypted image for the ROM bootloader of the C5504/05/14/15\n    --reg ADDR=VALUE  I/O register to set before loading (repeatable)\n    --delay CYCLES    wait at this point of the register settings",
    ) {
        return a.is_empty() as i32;
    }
    run("c55-objcopy", || {
        let num = |s: &str| -> Result<u32, String> {
            match s.strip_prefix("0x") {
                Some(h) => u32::from_str_radix(h, 16),
                None => s.parse(),
            }
            .map_err(|_| format!("bad number '{s}'"))
        };
        let (mut fmt, mut regs, mut fill, mut files) = (None, vec![], 0xff, vec![]);
        let mut i = 0;
        while i < a.len() {
            if let Some(v) = optval(&a, &mut i, "-O") {
                fmt = Some(v?);
            } else if a[i] == "--delay" {
                i += 1;
                regs.push((0xffff, num(a.get(i).ok_or("--delay needs a cycle count")?)? as u16));
            } else if a[i] == "--reg" {
                i += 1;
                let (x, y) = a.get(i).and_then(|s| s.split_once('=')).ok_or("--reg needs ADDR=VALUE")?;
                regs.push((num(x)? as u16, num(y)? as u16));
            } else if a[i] == "--fill" {
                i += 1;
                fill = num(a.get(i).ok_or("--fill needs a value")?)? as u8;
            } else if a[i].starts_with('-') {
                return Err(format!("unknown option '{}'", a[i]));
            } else {
                files.push(a[i].clone());
            }
            i += 1;
        }
        let [inp, out] = &files[..] else { return Err("need an input and an output file".into()) };
        let o = coff::Object::parse(&read(inp)?).map_err(|e| format!("{inp}: {e}"))?;
        if o.flags & coff::F_EXEC == 0 {
            return Err(format!("{inp}: not a linked executable"));
        }
        let d = match fmt.as_deref() {
            Some("ihex") => hex::intel(&o).into_bytes(),
            Some("srec") => hex::srec(&o, 3)?.into_bytes(),
            Some("binary") => {
                let (lo, d) = hex::binary(&o, fill)?;
                eprintln!("c55-objcopy: image starts at byte address {lo:#x}");
                d
            }
            Some("boot-c5510") => hex::boot_c5510(&o, &regs)?,
            Some("boot-c5515") => hex::boot_c5515(&o, &regs),
            Some(f) => return Err(format!("unknown format '{f}'")),
            None => return Err("no output format (-O)".into()),
        };
        save(out, &d)?;
        Ok(0)
    })
}

/// Number of table entries, for `--version`-style diagnostics and tests.
pub fn isa_size() -> usize {
    isa::isa().entries.len()
}

pub fn ld_main(a: Vec<String>) -> i32 {
    if common(
        "c55-ld",
        &a,
        "c55-ld [options] file.obj... [file.cmd] [-lname]\n  -o FILE       output file (default a.out)\n  -m FILE       write a link map\n  -e SYM        entry point\n  -c / -cr      C conventions: initialize variables at run time / by the loader\n  -stack N, -sysstack N, -heap N   sizes in bytes\n  -l NAME, -L DIR   library and search path (also C55X_C_DIR, C55_LIB)\n  -u SYM        force a symbol to be linked\n  --defsym N=V  define an absolute symbol\n  -j            keep unreferenced .clink sections\n  -s            strip symbols",
    ) {
        return a.is_empty() as i32;
    }
    run("c55-ld", || {
        let mut o = crate::ld::Options::default();
        let mut i = 0;
        while i < a.len() {
            let n = o.option(&a[i..])?;
            if n == 0 {
                o.inputs.push(crate::ld::Input::File(a[i].clone()));
            }
            i += n.max(1);
        }
        link_and_save(o)
    })
}

/// Link and write the executable and map file.
pub fn link_and_save(o: crate::ld::Options) -> Result<i32, String> {
    match crate::ld::link(o) {
        Ok((l, out, map)) => {
            for w in l.warnings {
                eprintln!("c55-ld: warning: {w}");
            }
            save(&out, &l.object.write())?;
            if let Some(m) = map {
                save(&m, l.map.as_bytes())?;
            }
            Ok(0)
        }
        Err(e) => {
            for m in e {
                eprintln!("c55-ld: error: {m}");
            }
            Ok(1)
        }
    }
}

pub fn sim_main(a: Vec<String>) -> i32 {
    if common(
        "c55-sim",
        &a,
        "c55-sim [options] program.out\n  -t            trace every instruction to stderr\n  -n COUNT      stop after COUNT instructions (default 2000000000)\n  -c            print the instruction count when the program ends\n  -d ADDR[,N]   dump N words at a word address or data symbol at the end",
    ) {
        return a.is_empty() as i32;
    }
    run("c55-sim", || {
        let (mut s, mut limit, mut count, mut file, mut dumps) = (crate::sim::Sim::new(), 2_000_000_000u64, false, None, vec![]);
        let mut i = 0;
        while i < a.len() {
            if a[i] == "-t" {
                s.trace = true;
            } else if a[i] == "-c" {
                count = true;
            } else if let Some(v) = optval(&a, &mut i, "-n") {
                let v = v?;
                limit = v.parse().map_err(|_| format!("bad count '{v}'"))?;
            } else if let Some(v) = optval(&a, &mut i, "-d") {
                dumps.push(v?);
            } else if a[i].starts_with('-') {
                return Err(format!("unknown option '{}'", a[i]));
            } else if file.replace(a[i].clone()).is_some() {
                return Err("only one program is accepted".into());
            }
            i += 1;
        }
        let f = file.ok_or("no program given")?;
        let o = coff::Object::parse(&read(&f)?).map_err(|e| format!("{f}: {e}"))?;
        if o.flags & coff::F_EXEC == 0 {
            return Err(format!("{f}: not a linked executable"));
        }
        s.load(&o)?;
        let r = s.run(limit);
        for d in dumps {
            let (x, n) = d.split_once(',').unwrap_or((&d, "16"));
            let n: u32 = n.parse().map_err(|_| format!("bad count '{n}'"))?;
            let w = match s.symbols.get(x) {
                Some(v) => v / 2,
                None => crate::ld::number(x).ok_or(format!("unknown symbol '{x}'"))? as u32,
            };
            for k in 0..n {
                if k % 8 == 0 {
                    print(&format!("{}{:06x}:", if k > 0 { "\n" } else { "" }, w + k));
                }
                print(&format!(" {:04x}", s.word(w + k)));
            }
            print("\n");
        }
        if count {
            eprintln!("c55-sim: {} instructions", s.cycles);
        }
        match r {
            crate::sim::Stop::Exit(c) => Ok(c & 0xff),
            crate::sim::Stop::Limit => Err(format!("instruction limit reached at {:#08x} ({})", s.r.pc, s.whereis(s.r.pc))),
            crate::sim::Stop::Error(e) => Err(e),
        }
    })
}

const CC_USAGE: &str = "c55-cc [options] file...
  files: .c .i (C), .asm .s (assembly), .obj .lib (link), .cmd (linker command file)
  -c            compile and assemble only (.obj)
  -S            compile only (.asm)
  -E            preprocess only, to standard output
  -o FILE       output file (default a.out)
  -O0 -O1 -O2   optimization level (default -O2); -O3 expands more functions
  -I DIR, -D NAME[=VALUE], -U NAME
  -include FILE read FILE before the source
  -mcpu=NAME    built-in memory map when no .cmd file is given: sim (default), c5509a, c5510, c5515
  -stack N, -sysstack N, -heap N   sizes in bytes (default 4096, 1024, 4096)
  -m FILE       link map
  -l NAME, -L DIR, -Wl,OPTION[,OPTION...]   passed to the linker
  -nostdlib     do not link the built-in run-time library
  -ffunction-sections   let the linker drop unused functions
  -M            print the files read as a make rule, do not compile (-MF FILE, -MT TARGET)
  -xc, -xasm    treat the files that follow as C or assembly, whatever their names
  -MD           write the files read to a .d file (-MF FILE, -MT TARGET)
  -w, -Werror   no warnings, warnings as errors
  -v            show what is done
  --print-cmd NAME      print a built-in linker command file
  --write-lib FILE      write the run-time library as an archive
  --write-headers DIR   write the built-in headers";

fn stem(p: &str, ext: &str) -> String {
    Path::new(Path::new(p).file_name().unwrap_or_default()).with_extension(ext).display().to_string()
}

pub fn cc_main(a: Vec<String>) -> i32 {
    if common("c55-cc", &a, CC_USAGE) {
        return a.is_empty() as i32;
    }
    run("c55-cc", || cc_run(a))
}

fn cc_run(a: Vec<String>) -> Result<i32, String> {
    use crate::{cc, ld, rt};
    use std::rc::Rc;
    let mut o = cc::Options::default();
    let mut l = ld::Options::default();
    l.cmode = ld::CMode::Rom;
    l.stack = 0x1000;
    l.heap = 0x1000;
    let (mut mode, mut out, mut cpu) = ('l', None::<String>, "sim".to_string());
    let (mut deps, mut quiet, mut strict, mut verbose, mut std) = (false, false, false, false, true);
    let mut pre = String::new();
    let mut lang = "";
    let (mut dep_file, mut dep_target) = (None::<String>, None::<String>);
    let mut files = vec![];
    let mut langs = std::collections::BTreeMap::new();
    let mut i = 0;
    while i < a.len() {
        let x = a[i].as_str();
        match x {
            "-include" => {
                i += 1;
                let f = a.get(i).ok_or("-include needs a file name")?;
                // looked up from the current directory first, then as #include "file"
                let f = std::fs::canonicalize(f).map_or(f.clone(), |p| p.to_string_lossy().trim_start_matches(r"\\?\").to_string());
                pre += &format!("#include \"{}\"\n", f.replace('\\', "/"));
            }
            "-MF" | "-MT" => {
                i += 1;
                let v = Some(a.get(i).ok_or(format!("{x} needs an argument"))?.clone());
                if x == "-MF" {
                    dep_file = v
                } else {
                    dep_target = v
                }
            }
            "-c" | "-S" | "-E" | "-M" => mode = x.as_bytes()[1] as char,
            "-xc" | "-xasm" => lang = &x[2..],
            "-MD" | "-MMD" => deps = true,
            "-w" => quiet = true,
            "-Werror" => strict = true,
            "-v" => verbose = true,
            "-nostdlib" => std = false,
            "-ffunction-sections" => o.function_sections = true,
            "-O0" => o.opt = 0,
            "-O" | "-O1" => o.opt = 1,
            "-O2" | "-Os" => o.opt = 2,
            "-O3" => o.opt = 3,
            // accepted so that common makefiles work
            "-g" | "-Wall" | "-Wextra" | "-std=c99" | "-std=c89" | "-ansi" | "-pedantic" | "-ml" => {}
            "--print-cmd" => {
                let n = a.get(i + 1).map_or("sim", |s| s.as_str());
                let c = rt::COMMANDS.iter().find(|c| c.0.trim_end_matches(".cmd") == n).ok_or(format!("unknown device '{n}'"))?;
                print(c.1);
                return Ok(0);
            }
            "--write-lib" => {
                let n = a.get(i + 1).ok_or("--write-lib needs a file name")?;
                save(n, &rt::library()?)?;
                return Ok(0);
            }
            "--write-headers" => {
                let d = Path::new(a.get(i + 1).ok_or("--write-headers needs a directory")?);
                std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
                for (n, t) in rt::HEADERS {
                    save(&d.join(n).display().to_string(), t.as_bytes())?;
                }
                return Ok(0);
            }
            _ => {
                if let Some(v) = x.strip_prefix("-mcpu=") {
                    cpu = v.to_ascii_lowercase();
                } else if let Some(v) = x.strip_prefix("-Wl,") {
                    let v: Vec<String> = v.split(',').map(|s| s.to_string()).collect();
                    let mut k = 0;
                    while k < v.len() {
                        let n = l.option(&v[k..])?;
                        if n == 0 {
                            return Err(format!("unknown linker option '{}'", v[k]));
                        }
                        k += n;
                    }
                } else if ["-stack", "-sysstack", "-heap", "-m", "-u", "-e"].contains(&x) || x.starts_with("-l") || x.starts_with("-L") {
                    if x.starts_with("-l") && x.len() > 2 {
                        files.push(x.to_string());
                    } else {
                        i += l.option(&a[i..])? - 1;
                    }
                } else if let Some(v) = optval(&a, &mut i, "-o") {
                    out = Some(v?);
                } else if let Some(v) = optval(&a, &mut i, "-I") {
                    o.include.push(v?.into());
                } else if let Some(v) = optval(&a, &mut i, "-D") {
                    let v = v?;
                    let (n, x) = v.split_once('=').unwrap_or((&v, "1"));
                    o.defines.push((n.into(), x.into()));
                } else if let Some(v) = optval(&a, &mut i, "-U") {
                    o.undefs.push(v?);
                } else if x.starts_with('-') {
                    return Err(format!("unknown option '{x}'"));
                } else {
                    files.push(x.to_string());
                    langs.insert(files.len() - 1, lang.to_string());
                }
            }
        }
        i += 1;
    }
    if files.is_empty() {
        return Err("no input files".into());
    }
    if mode != 'l' && out.is_some() && files.len() > 1 {
        return Err("-o with several files works only when linking".into());
    }
    let mut failed = false;
    let mut has_cmd = false;
    let mut vectors = false;
    let note = |e: Vec<String>, kind: &str| e.iter().for_each(|m| eprintln!("{m}{kind}"));
    for (k, f) in files.iter().enumerate() {
        let ext = match langs.get(&k) {
            Some(l) if !l.is_empty() => l.clone(),
            _ => Path::new(f).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default(),
        };
        if verbose {
            eprintln!("c55-cc: {f}");
        }
        let text = match &*ext {
            "c" | "i" => {
                let mut src = String::from_utf8_lossy(&read(f)?).into_owned();
                if !pre.is_empty() {
                    src = format!("{pre}#line 1 \"{}\"\n{src}", f.replace('\\', "/"));
                }
                let r = if mode == 'E' || mode == 'M' { cc::preprocess(f, &src, &o) } else { cc::compile(f, &src, &o) };
                match r {
                    Ok(r) => {
                        if !quiet {
                            note(r.warnings.clone(), if strict { " [-Werror]" } else { " [warning]" });
                        }
                        failed |= strict && !r.warnings.is_empty();
                        if deps || mode == 'M' {
                            let t = out.clone().filter(|_| mode != 'l' && mode != 'M').unwrap_or_else(|| stem(f, "obj"));
                            let v: Vec<&str> = r.files.iter().filter(|x| !x.starts_with('<')).map(|x| x.as_str()).collect();
                            let v: Vec<String> = v.iter().map(|x| x.replace('\\', "/").replace(' ', "\\ ")).collect();
                            let to = dep_file.clone().unwrap_or_else(|| Path::new(&t).with_extension("d").display().to_string());
                            let t = dep_target.clone().unwrap_or(t);
                            let rule = format!("{t}: {}\n", v.join(" "));
                            if mode == 'M' && dep_file.is_none() {
                                print(&rule);
                                continue;
                            }
                            save(&to, rule.as_bytes())?;
                            if mode == 'M' {
                                continue;
                            }
                        }
                        Some(r.text)
                    }
                    Err(e) => {
                        note(e, "");
                        failed = true;
                        continue;
                    }
                }
            }
            "asm" | "s" | "s55" => None,
            _ if mode != 'l' => return Err(format!("{f}: only useful when linking")),
            _ => {
                has_cmd |= ext == "cmd";
                if let Some(n) = f.strip_prefix("-l") {
                    l.inputs.push(ld::Input::Lib(n.into()));
                } else {
                    l.inputs.push(ld::Input::File(f.clone()));
                }
                continue;
            }
        };
        if mode == 'E' || mode == 'S' {
            let Some(t) = text else { return Err(format!("{f}: nothing to compile")) };
            match (&out, mode) {
                (Some(p), _) => save(p, t.as_bytes())?,
                (None, 'E') => print(&t),
                _ => save(&stem(f, "asm"), t.as_bytes())?,
            }
            continue;
        }
        let ao = asm::Options {
            include: o.include.clone(),
            defines: if text.is_none() { o.defines.clone() } else { vec![] },
            ..Default::default()
        };
        let r = match &text {
            Some(t) => asm::assemble_str(&stem(f, "asm"), t, ao),
            None => asm::assemble_file(Path::new(f), ao),
        };
        match r {
            Ok(r) => {
                if !quiet {
                    note(r.warnings, "");
                }
                vectors |= r.object.sections.iter().any(|s| s.name.trim_start_matches('.').starts_with("vectors") && s.data.is_some());
                if mode == 'c' {
                    save(&out.clone().unwrap_or_else(|| stem(f, "obj")), &r.object.write())?;
                } else {
                    l.inputs.push(ld::Input::Data(stem(f, "obj"), Rc::new(r.object.write())));
                }
            }
            Err(e) => {
                note(e, "");
                failed = true;
            }
        }
    }
    if failed || mode != 'l' {
        return Ok(failed as i32);
    }
    if let Some(p) = out {
        l.out = p;
    }
    if !has_cmd {
        let c = rt::COMMANDS.iter().find(|c| c.0.trim_end_matches(".cmd") == cpu).ok_or(format!("unknown device '{cpu}'"))?;
        // -stack and similar options given by the user stay in force
        l.inputs.push(ld::Input::Data(c.0.into(), Rc::new(c.1.as_bytes().to_vec())));
    }
    if std {
        if !vectors && !has_cmd && cpu != "sim" {
            l.undef.push("__vectors".into());
        }
        l.inputs.push(ld::Input::Data(rt::NAME.into(), Rc::new(rt::library()?)));
    }
    link_and_save(l)
}
