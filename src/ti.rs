//! Command lines of the TI C5500 tools (SPRU280I, SPRU281G): one program that acts as `cl55`, `hex55` and so on,
//! depending on the name it is started by, so that existing build scripts work unchanged.
//!
//! An option that would change the meaning of the program and is not supported is an error; an option that only
//! asks for an extra report or another way to optimize is accepted.
use crate::cli::{self, objects, print, read, run, save};
use crate::{ar, asm, coff, disasm, hex, isa, ld, rt};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::rc::Rc;

type Res<T> = Result<T, String>;

const TOOLS: [&str; 8] = ["cl55", "lnk55", "asm55", "ar55", "hex55", "dis55", "nm55", "strip55"];
/// Marks a directory made by --install, so that a real TI installation is never overwritten.
const MARK: &str = "c55-toolchain.txt";

const USAGE: &str = "c55-ti --install DIR      make DIR/bin/cl55, hex55, ..., DIR/include and DIR/lib/rts55x.lib
       c55-ti TOOL [options...]  act as one of cl55 lnk55 asm55 ar55 hex55 dis55 nm55 strip55
  A copy of this program named cl55, hex55, ... acts as that tool.";

pub fn main(a: Vec<String>) -> i32 {
    let me = Path::new(a.first().map_or("", |s| s)).file_stem().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    if TOOLS.contains(&&*me) {
        return tool(&me, a[1..].to_vec());
    }
    let a = a.get(1..).unwrap_or(&[]).to_vec();
    match a.first() {
        Some(t) if TOOLS.contains(&&**t) => tool(t, a[1..].to_vec()),
        Some(t) if t == "--install" => run("c55-ti", || install(a.get(1).ok_or("--install needs a directory")?)),
        _ if cli::common("c55-ti", &a, USAGE) => a.is_empty() as i32,
        Some(t) => run("c55-ti", || Err(format!("unknown tool '{t}'"))),
        None => 1,
    }
}

fn tool(name: &str, a: Vec<String>) -> i32 {
    if a.is_empty() || a.iter().any(|x| x == "--help" || x == "--version" || x == "--compiler_revision") {
        print(&format!("{name} (c55-toolchain) {}: TI command line for the c55-* tools, see docs/ti-tools.md\n", cli::VERSION));
        return a.is_empty() as i32;
    }
    run(name, || {
        let a = expand(a, 0)?;
        match name {
            "cl55" => cl(a, false),
            "lnk55" => cl(a, true),
            "asm55" => asm55(a),
            "ar55" => ar55(a),
            "hex55" => hex55(a),
            "dis55" => dis55(a),
            "nm55" => nm55(a),
            _ => strip55(a),
        }
    })
}

fn install(dir: &str) -> Res<i32> {
    let d = Path::new(dir);
    let exe = std::env::current_exe().map_err(|e| format!("cannot find this program: {e}"))?;
    let ext = std::env::consts::EXE_SUFFIX;
    let bin = d.join("bin");
    if !d.join(MARK).is_file() {
        for t in TOOLS {
            if bin.join(format!("{t}{ext}")).exists() {
                return Err(format!("{} already has a {t} that this program did not write; choose another directory", bin.display()));
            }
        }
        if d.join("lib/rts55x.lib").exists() {
            return Err(format!("{dir} already has a lib/rts55x.lib that this program did not write; choose another directory"));
        }
    }
    let make = |p: &Path| std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()));
    for p in [&bin, &d.join("include"), &d.join("lib")] {
        make(p)?;
    }
    save(&d.join(MARK).to_string_lossy(), format!("Written by c55-ti --install (c55-toolchain {}).\n", cli::VERSION).as_bytes())?;
    for t in TOOLS {
        let to = bin.join(format!("{t}{ext}"));
        // through a new file: the old one may be running, or be the program that runs now
        let tmp = bin.join(format!("{t}.new"));
        std::fs::copy(&exe, &tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &to).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    for (n, t) in rt::HEADERS {
        save(&d.join("include").join(n).to_string_lossy(), t.as_bytes())?;
    }
    save(&d.join("lib/rts55x.lib").to_string_lossy(), &rt::library()?)?;
    print(&format!("installed in {dir}; use it as the TI code generation tools directory (bin, include, lib)\n"));
    Ok(0)
}

/// Words of a command file or environment variable; quotes keep spaces.
fn words(t: &str) -> Vec<String> {
    let (mut v, mut cur, mut quote, mut any) = (vec![], String::new(), None, false);
    for c in t.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                any = true;
            }
            None if c.is_whitespace() => {
                if any || !cur.is_empty() {
                    v.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            None => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        v.push(cur);
    }
    v
}

/// Replace `-@file` and `--cmd_file=file` by the contents of the file.
fn expand(a: Vec<String>, depth: u32) -> Res<Vec<String>> {
    if depth > 8 {
        return Err("command files are nested too deeply".into());
    }
    let (mut v, mut i) = (vec![], 0);
    while i < a.len() {
        let f = ["--cmd_file=", "--cmd_file", "-@", "@"].iter().find_map(|p| a[i].strip_prefix(p));
        i += 1;
        let Some(f) = f else {
            v.push(a[i - 1].clone());
            continue;
        };
        let f = match f.trim_start_matches('=') {
            "" => {
                i += 1;
                a.get(i - 1).ok_or("a command file name is missing")?
            }
            f => f,
        };
        let t = String::from_utf8_lossy(&read(f)?).into_owned();
        // comments: a line that starts with * or ;, or the rest of a line after " ;"
        let t: Vec<&str> = t.lines().filter(|l| !l.starts_with(['*', ';'])).map(|l| l.split(" ;").next().unwrap()).collect();
        v.extend(expand(words(&t.join("\n")), depth + 1)?);
    }
    Ok(v)
}

/// Value of an option: `--long=value`, `--long value`, `-xvalue`, `-x=value` or `-x value`.
fn value(a: &[String], i: &mut usize, names: &[&str]) -> Option<Res<String>> {
    let x = &a[*i];
    for n in names {
        let Some(r) = x.strip_prefix(n) else { continue };
        if let Some(r) = r.strip_prefix('=') {
            return Some(Ok(r.into()));
        }
        if r.is_empty() {
            *i += 1;
            return Some(a.get(*i).cloned().ok_or(format!("{n} needs a value")));
        }
        if !n.starts_with("--") {
            return Some(Ok(r.into()));
        }
    }
    None
}

fn num(s: &str) -> Res<u32> {
    ld::number(s).map(|v| v as u32).ok_or(format!("bad number '{s}'"))
}

fn ext(f: &str) -> String {
    Path::new(f).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

fn warn(x: &str, why: &str) {
    eprintln!("warning: option '{x}' is ignored: {why}");
}

/// Options of any tool that change neither the program nor the files asked for.
/// `Some(None)`: nothing to say; `Some(Some(reason))`: worth a warning.
fn ignored(x: &str) -> Option<Option<&'static str>> {
    const EXACT: &[&str] = &[
        "-q", "-qq", "--quiet", "--super_quiet", "--verbose", "-g", "-gw", "-gt", "-gp", "-mn", "--optimize_with_debug", "--gcc", "-b", "--gen_aux_user_info",
        "-pr", "--relaxed_ansi", "-ps", "--strict_ansi", "-pc", "--multibyte_chars", "-pm", "--program_level_compile", "-pden", "--display_error_number", "-pdr",
        "--issue_remarks", "-pdv", "--verbose_diagnostics", "-mt", "--no_bad_aliases", "-ma", "--aliased_variables", "-mb", "--assume_bss_onchip",
        "--align_functions", "--single_inline", "--remove_hooks_when_inlining", "--no_mac_expand", "--nomacx", "-os", "--optimizer_interlist",
        "--no_byte_operands", "--no_byte_io_operands", "--check_32bit_int_portability", "--keep_unneeded_statics", "-as", "--output_all_syms", "-atb",
        "--bus_conflict", "-ath", "--port_for_speed", "-atw", "--suppress_asm_warnings", "-ats", "--hash_optional_shift_count", "-atv", "--use_long_branch",
        "-atc", "--assert_cpl_set", "-ata", "--assert_arms_set", "-att", "--assert_sst_zero", "--assume_smul_off", "--no_const_clink", "--no_demangle",
        "-ml", "-mc", "--const_in_cinit",
    ];
    const START: &[&str] = &[
        "--symdebug:", "-pds", "--diag_suppress", "--diag_error", "--diag_warning", "--diag_remark",
        "-pdel", "--set_error_limit", "--auto_inline", "--call_assumptions", "--gen_opt_info", "--std_lib_func_", "--fp_reassoc", "--sat_reassoc",
        "--predication_level", "--printf_support", "-ar", "--suppress_remark", "--ptrdiff_size", "--profile:",
    ];
    const REPORTS: &[&str] = &[
        "-al", "--asm_listing", "-aa", "--absolute_listing", "-ax", "--cross_reference", "-s", "--src_interlist", "-ss", "--c_src_interlist", "-pl", "--gen_acp_raw",
        "-px", "--gen_acp_xref", "-pdf", "--write_diagnostics_file",
    ];
    if EXACT.contains(&x) || START.iter().any(|p| x.starts_with(p)) {
        return Some(None);
    }
    if REPORTS.contains(&x) {
        return Some(Some("this report is not produced"));
    }
    if ["-mr", "--no_block_repeat"].contains(&x) {
        return Some(Some("hardware loops are still used"));
    }
    if ["-pi", "--no_inlining"].contains(&x) {
        return Some(Some("small functions are still expanded; use #pragma FUNC_CANNOT_INLINE"));
    }
    if x.starts_with("--check_misra") || x.starts_with("--misra_") {
        return Some(Some("MISRA rules are not checked"));
    }
    None
}

/// Reasons for options that cannot be honoured.
fn refused(x: &str) -> String {
    let why = if ["-mg", "--algebraic"].contains(&x) || x.starts_with("--asm_source") {
        "algebraic assembly is not supported"
    } else if x.starts_with("--entry_hook") || x.starts_with("--exit_hook") || x.starts_with("--entry_parm") || x.starts_with("--exit_parm") {
        "entry and exit hooks are not supported"
    } else if ["-fg", "--cpp_default", "-pe", "--embedded_cpp", "--exceptions", "-rtti", "--rtti"].contains(&x) || x.starts_with("-fp") || x.starts_with("--cpp_") {
        "C++ is not supported"
    } else if x.starts_with("--memory_model") {
        "only the large memory model is supported"
    } else {
        return format!("unknown or unsupported option '{x}'");
    };
    format!("option '{x}': {why}")
}

/// Built-in memory map for a `-v` value.
fn device(v: &str) -> &'static str {
    match v.trim_start_matches(['=', ':']) {
        d if d.starts_with("5509") => "c5509a",
        d if d.starts_with("5510") => "c5510",
        d if ["5504", "5505", "5514", "5515", "5517", "5535", "cpu:3.3"].iter().any(|p| d.starts_with(p)) => "c5515",
        _ => "sim",
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    C,
    Asm,
    Link,
}

/// `cl55 [options] files [-z [linker options] files]`, and `lnk55` with `link` set.
fn cl(mut a: Vec<String>, link: bool) -> Res<i32> {
    for v in ["C55X_C_OPTION", "C_OPTION"] {
        if let Ok(t) = std::env::var(v) {
            a.extend(words(&t));
            break;
        }
    }
    let mut l = ld::Options::default();
    let (mut cc, mut asm_defs): (Vec<String>, Vec<String>) = (vec![], vec![]);
    let mut files: Vec<(Kind, String)> = vec![];
    let (mut linking, mut only) = (link, false);
    let (mut out, mut cpu) = (None::<String>, "sim");
    let (mut skip_asm, mut keep, mut pp, mut deps, mut go_on) = (false, false, false, None::<String>, false);
    let (mut obj_dir, mut asm_dir, mut pp_dir) = (None::<String>, None::<String>, None::<String>);
    let (mut c_ext, mut asm_ext, mut obj_ext) = ("c".to_string(), "asm".to_string(), "obj".to_string());
    let mut auto_rts = true;
    let mut small = false;
    let mut i = 0;
    while i < a.len() {
        let x = a[i].clone();
        let mut val = |n: &[&str]| value(&a, &mut i, n).transpose();
        if x == "-z" || x == "--run_linker" {
            linking = true;
        } else if !x.starts_with('-') || x == "-" {
            let e = ext(&x);
            let k = if e == c_ext || e == "c" || e == "i" {
                Kind::C
            } else if e == asm_ext || e == "asm" || e == "s55" || e.starts_with('s') && e.len() == 1 {
                Kind::Asm
            } else if ["cpp", "cc", "cxx"].contains(&&*e) {
                return Err(format!("{x}: C++ is not supported"));
            } else {
                Kind::Link
            };
            files.push((k, x));
        } else if linking {
            if x == "--disable_auto_rts" {
                auto_rts = false;
            } else if x == "-I" || x.starts_with("-I") || x.starts_with("--include_path") {
                l.libdirs.push(val(&["--include_path", "-I"])?.unwrap().into());
            } else if let Some(v) = val(&["--silicon_version", "-silicon_version", "-v"])? {
                cpu = device(&v);
            } else if let Some(v) = val(&["--library", "-l"])? {
                files.push((Kind::Link, format!("-l{v}")));
            } else if ["-priority", "--disable_pp", "--no_warnings", "--emit_warnings_as_errors"].contains(&&*x) {
            } else if x.starts_with("-D") || x.starts_with("--preinclude") || x.starts_with("--define") && !x.contains('=') {
                val(&["-D", "--preinclude", "--define"])?;
            } else {
                // attached values, which the linker takes only for one-letter options
                let mut v = a[i..].to_vec();
                for n in ["--stack", "-stack", "--sysstack", "-sysstack", "--heap", "-heap", "-l", "-o", "-m", "-i", "-e", "-u"] {
                    if let Some(r) = x.strip_prefix(n).filter(|r| r.starts_with('=') || n.len() > 3 && r.starts_with(|c: char| c.is_ascii_digit())) {
                        v.splice(0..1, [n.to_string(), r.trim_start_matches('=').to_string()]);
                        break;
                    }
                }
                let split = v.len() - (a.len() - i);
                match l.option(&v) {
                    Ok(n) if n > 0 => i += n - split - 1,
                    e => match ignored(&x) {
                        Some(w) => w.into_iter().for_each(|w| warn(&x, w)),
                        // options for the compiler that stand after -z
                        None if x.starts_with("-O") || x.starts_with("--opt_level") || x == "--memory_model=large" || x.starts_with("--gen_func_subsections") => {}
                        None => return Err(e.err().filter(|e| !e.starts_with("unknown")).unwrap_or_else(|| refused(&x))),
                    },
                }
            }
        } else if x == "-c" || x == "--compile_only" {
            only = true;
        } else if x == "-n" || x == "--skip_assembler" {
            skip_asm = true;
        } else if x == "-k" || x == "--keep_asm" {
            keep = true;
        } else if x == "-pdw" || x == "--no_warnings" {
            cc.push("-w".into());
        } else if x == "-pdew" || x == "--emit_warnings_as_errors" {
            cc.push("-Werror".into());
        } else if x == "--gen_func_subsections" || x == "--gen_func_subsections=on" {
            cc.push("-ffunction-sections".into());
        } else if x == "--gen_func_subsections=off" {
            cc.retain(|c| c != "-ffunction-sections");
        } else if x == "--memory_model=large" || x == "--asm_source=mnemonic" {
        } else if ["-ppo", "-ppc", "-ppl", "--preproc_only", "--preproc_with_comment", "--preproc_with_line"].contains(&&*x) {
            pp = true;
        } else if x == "-ppa" || x == "--preproc_with_compile" {
            go_on = true;
        } else if let Some(v) = x.strip_prefix("--preproc_dependency").or(x.strip_prefix("-ppd")) {
            deps = Some(v.trim_start_matches('=').into());
        } else if let Some(v) = x.strip_prefix("--opt_level=").or(x.strip_prefix("-O")).or(x.strip_prefix("-o").filter(|v| ["0", "1", "2", "3"].contains(v))) {
            let n = match v.trim_start_matches('=') {
                "" | "2" => 2,
                "3" => 3,
                "0" => 0,
                "1" => 1,
                _ => return Err(refused(&x)),
            };
            cc.push(format!("-O{n}"));
        } else if ["-oi", "-op", "-on", "-ol", "-oL"].iter().any(|p| x.strip_prefix(p).map_or(false, |r| r.chars().all(|c| c.is_ascii_digit()))) {
        } else if x.starts_with("-fa") || x.starts_with("--asm_file") {
            files.push((Kind::Asm, val(&["--asm_file", "-fa"])?.unwrap()));
        } else if x.starts_with("-fc") || x.starts_with("--c_file") {
            files.push((Kind::C, val(&["--c_file", "-fc"])?.unwrap()));
        } else if x.starts_with("-fo") || x.starts_with("--obj_file") {
            files.push((Kind::Link, val(&["--obj_file", "-fo"])?.unwrap()));
        } else if let Some(v) = val(&["--output_file", "-fe"])? {
            out = Some(v);
        } else if let Some(v) = val(&["--obj_directory", "-fr"])? {
            obj_dir = Some(v);
        } else if let Some(v) = val(&["--asm_directory", "-fs"])? {
            asm_dir = Some(v);
        } else if let Some(v) = val(&["--pp_directory"])? {
            pp_dir = Some(v);
        } else if val(&["--temp_directory", "-ft", "--list_directory", "-ff", "--abs_directory", "-fb", "--listing_extension", "-es"])?.is_some() {
        } else if let Some(v) = val(&["--c_extension", "-ec"])? {
            c_ext = v.trim_start_matches('.').to_ascii_lowercase();
        } else if let Some(v) = val(&["--asm_extension", "-ea"])? {
            asm_ext = v.trim_start_matches('.').to_ascii_lowercase();
        } else if let Some(v) = val(&["--obj_extension", "-eo"])? {
            obj_ext = v.trim_start_matches('.').into();
        } else if let Some(v) = val(&["--define", "-D"])? {
            cc.push(format!("-D{v}"));
        } else if let Some(v) = val(&["--undefine", "-U"])? {
            cc.push(format!("-U{v}"));
        } else if let Some(v) = val(&["--include_path", "-I"])? {
            cc.push(format!("-I{v}"));
        } else if let Some(v) = val(&["--preinclude"])? {
            cc.extend(["-include".into(), v]);
        } else if let Some(v) = val(&["--asm_define", "-ad"])? {
            asm_defs.push(format!("-D{v}"));
        } else if let Some(v) = val(&["--silicon_version", "-silicon_version", "-v"])? {
            cpu = device(&v);
        } else if let Some(v) = x.strip_prefix("--opt_for_speed").or(x.strip_prefix("-mf")) {
            small = ["0", "1"].contains(&v.trim_start_matches('='));
        } else if let Some(v) = x.strip_prefix("--opt_for_space").or(x.strip_prefix("-ms")) {
            small = v.trim_start_matches('=') != "0";
        } else if let Some(w) = ignored(&x) {
            w.into_iter().for_each(|w| warn(&x, w));
        } else if let Some(v) = val(&["-o"])? {
            out = Some(v);
        } else {
            return Err(refused(&x));
        }
        i += 1;
    }
    if small {
        // what -O3 adds is speed for size
        cc.retain(|c| c != "-O3");
    }
    let linking = linking && !only && !skip_asm && (go_on || !pp && deps.is_none());
    if files.is_empty() && l.inputs.is_empty() {
        return Err("no input files".into());
    }
    let sources = files.iter().filter(|f| f.0 != Kind::Link).count();
    if sources == 0 && !linking {
        return Err("nothing to compile, and no -z to link".into());
    }
    if out.is_some() && !linking && sources > 1 {
        return Err("--output_file with several source files works only when linking".into());
    }
    let to = |dir: &Option<String>, f: &str, e: &str| {
        let n = Path::new(Path::new(f).file_name().unwrap_or_default()).with_extension(e);
        dir.as_ref().map_or(n.clone(), |d| Path::new(d).join(&n)).to_string_lossy().into_owned()
    };
    let mut failed = false;
    for (k, f) in &mut files {
        if *k == Kind::Link {
            continue;
        }
        let obj = out.clone().filter(|_| !linking && !skip_asm && !(pp && !go_on)).unwrap_or_else(|| to(&obj_dir, f, &obj_ext));
        // the extension decides what c55-cc does, so files with another one are named by their kind
        let lang = if *k == Kind::C { "-xc" } else { "-xasm" };
        let mut call = |mode: &[&str]| {
            let mut v: Vec<String> = mode.iter().map(|s| s.to_string()).collect();
            if *k == Kind::C {
                v.extend(cc.iter().cloned());
            } else {
                // -D is for C only; -I is shared
                v.extend(cc.iter().filter(|c| c.starts_with("-I") || *c == "-w").cloned());
                v.extend(asm_defs.iter().cloned());
            }
            v.extend([lang.to_string(), f.clone()]);
            let bad = cli::cc_main(v) != 0;
            failed |= bad;
            !bad
        };
        if *k == Kind::C {
            if let Some(d) = &deps {
                let d = if d.is_empty() { to(&pp_dir, f, "pp") } else { d.clone() };
                if !call(&["-M", "-MT", &obj, "-MF", &d]) {
                    continue;
                }
            }
            if pp && !call(&["-E", "-o", &out.clone().filter(|_| !go_on).unwrap_or_else(|| to(&pp_dir, f, "pp"))]) {
                continue;
            }
            if (pp || deps.is_some()) && !go_on {
                continue;
            }
            if (keep || skip_asm) && !call(&["-S", "-o", &out.clone().filter(|_| skip_asm).unwrap_or_else(|| to(&asm_dir, f, "asm"))]) || skip_asm {
                continue;
            }
        } else if skip_asm || (pp || deps.is_some()) && !go_on {
            continue;
        }
        call(&["-c", "-o", &obj]);
        *f = obj;
    }
    if failed || !linking {
        return Ok(failed as i32);
    }
    if let Some(o) = out {
        l.out = o;
    }
    let early = std::mem::take(&mut l.inputs);
    for (_, f) in files {
        l.inputs.push(match f.strip_prefix("-l") {
            Some(n) => ld::Input::Lib(n.into()),
            None => ld::Input::File(f),
        });
    }
    l.inputs.extend(early);
    link_ti(l, cpu, auto_rts)
}

fn link_ti(mut l: ld::Options, cpu: &str, auto_rts: bool) -> Res<i32> {
    let (mut has_cmd, mut has_main) = (false, false);
    for x in &l.inputs {
        match x {
            ld::Input::File(f) => {
                let Ok(b) = std::fs::read(f) else { continue };
                if coff::is_coff(&b) {
                    let o = coff::Object::parse(&b).map_err(|e| format!("{f}: {e}"))?;
                    has_main |= o.symbols.iter().any(|y| y.name == "_main" && y.sect != 0);
                } else {
                    has_cmd |= !ar::is_archive(&b);
                }
            }
            ld::Input::Lib(f) => has_cmd |= ext(f) == "cmd",
            _ => {}
        }
    }
    if has_main {
        if l.cmode == ld::CMode::None {
            l.cmode = ld::CMode::Rom;
        }
        if !has_cmd {
            let c = rt::COMMANDS.iter().find(|c| c.0.trim_end_matches(".cmd") == cpu).unwrap();
            l.inputs.push(ld::Input::Data(c.0.into(), Rc::new(c.1.as_bytes().to_vec())));
        }
    }
    if auto_rts {
        // last: whatever the libraries on the command line lack (a TI library does not have the helpers of this compiler)
        l.inputs.push(ld::Input::Data(rt::NAME.into(), Rc::new(rt::library()?)));
    }
    cli::link_and_save(l)
}

/// `asm55 [options] input [object [listing]]`
fn asm55(a: Vec<String>) -> Res<i32> {
    let mut o = asm::Options::default();
    let (mut files, mut list, mut i) = (vec![], false, 0);
    while i < a.len() {
        let x = a[i].clone();
        let mut val = |n: &[&str]| value(&a, &mut i, n).transpose();
        if !x.starts_with('-') {
            files.push(x);
        } else if x == "-l" || x == "--asm_listing" {
            list = true;
        } else if x == "-as" || x == "-s" || x == "--output_all_syms" {
            o.keep_locals = true;
        } else if x == "--memory_model=large" || x == "--asm_source=mnemonic" {
        } else if let Some(v) = val(&["--asm_define", "-ad", "-d"])? {
            let (n, v) = v.split_once('=').unwrap_or((&v, "1"));
            o.defines.push((n.into(), v.into()));
        } else if let Some(v) = val(&["--include_path", "-I", "-i"])? {
            o.include.push(v.into());
        } else if val(&["--silicon_version", "-v"])?.is_some() {
        } else if let Some(w) = ignored(&x) {
            w.into_iter().for_each(|w| warn(&x, w));
        } else {
            return Err(refused(&x));
        }
        i += 1;
    }
    let inp = files.first().ok_or("no input file")?.clone();
    if files.len() > 3 {
        return Err(format!("too many files: {}", files[3]));
    }
    let with = |e: &str| Path::new(&inp).with_extension(e).to_string_lossy().into_owned();
    let mut v = vec!["-o".to_string(), files.get(1).cloned().unwrap_or_else(|| with("obj"))];
    if list || files.len() > 2 {
        v.extend(["-l".into(), files.get(2).cloned().unwrap_or_else(|| with("lst"))]);
    }
    v.extend(o.keep_locals.then(|| "-g".to_string()));
    v.extend(o.include.iter().flat_map(|p| ["-I".to_string(), p.to_string_lossy().into_owned()]));
    v.extend(o.defines.iter().map(|(n, x)| format!("-D{n}={x}")));
    v.push(inp);
    Ok(cli::as_main(v))
}

/// `ar55 [-]command[options] library [files]`
fn ar55(a: Vec<String>) -> Res<i32> {
    let mut op = String::new();
    let mut rest = vec![];
    for x in a {
        match x.strip_prefix('-') {
            Some(o) => op += o,
            None if op.chars().all(|c| "qsuv".contains(c)) && rest.is_empty() => op += &x,
            None => rest.push(x),
        }
    }
    if let Some(c) = op.chars().find(|c| !"adrtxqsuv".contains(*c)) {
        return Err(format!("unknown command or option '{c}'"));
    }
    let cmd: String = op.chars().filter(|c| "adrtx".contains(*c)).collect();
    if cmd.len() != 1 {
        return Err("exactly one of the commands a d r t x is needed".into());
    }
    let lib = rest.first_mut().ok_or("no library given")?;
    if Path::new(&lib).extension().is_none() {
        lib.push_str(".lib");
    }
    if cmd == "r" && rest.len() == 1 {
        // without names: every member that has a file of the same name here
        let m = ar::parse(&read(&rest[0])?)?;
        rest.extend(m.into_iter().map(|m| m.name).filter(|n| !n.contains(['/', '\\']) && Path::new(n).is_file()));
    }
    let v = if op.contains('v') { "v" } else { "" };
    let r = cli::ar_main([vec![format!("{cmd}{v}")], rest.clone()].concat());
    if r == 0 && op.contains('s') && "adr".contains(&cmd) {
        for (_, o) in objects(&rest[0])? {
            for y in o.symbols.iter().filter(|y| y.class == coff::C_EXT && y.sect != 0) {
                print(&format!("  ==> symbol defined: '{}'\n", y.name));
            }
        }
    }
    Ok(r)
}

/// Input name as given, or with the extensions the TI tools try.
fn find(f: &str) -> String {
    let try_ = |e: &str| Some(format!("{f}{e}")).filter(|p| Path::new(p).is_file());
    try_("").or_else(|| try_(".out")).or_else(|| try_(".obj")).unwrap_or_else(|| f.into())
}

fn hex_commands(name: &str, b: &[u8]) -> Res<Vec<String>> {
    let mut t = String::from_utf8_lossy(b).into_owned();
    while let Some(p) = t.find("/*") {
        let e = t[p..].find("*/").map_or(t.len(), |e| p + e + 2);
        t.replace_range(p..e, " ");
    }
    let w = words(&t);
    match w.iter().find(|w| ["ROMS", "SECTIONS"].iter().any(|d| w.to_ascii_uppercase().starts_with(d))) {
        Some(d) => Err(format!("{name}: the {d} directive is not supported")),
        None => Ok(w),
    }
}

/// `hex55 [options] file.out`, or a command file with the same options.
fn hex55(a: Vec<String>) -> Res<i32> {
    let mut a = a;
    let (mut fmt, mut boot, mut dev, mut out, mut inp) = (None::<char>, false, String::new(), None, None);
    let (mut fill, mut image, mut zero, mut org, mut entry) = (0u8, false, false, 0, None::<String>);
    let (mut memw, mut romw, mut skip, mut regs) = (None, None, vec![], vec![]);
    let (mut smodel, mut nested, mut i) = (2, 0, 0);
    while i < a.len() {
        // both --name and -name are accepted, in any case
        let x = a[i].clone();
        if !x.starts_with('-') {
            let b = std::fs::read(&x).unwrap_or_default();
            if b.is_empty() || coff::is_coff(&b) {
                if inp.replace(x).is_some() {
                    return Err("only one input file is accepted".into());
                }
                i += 1;
            } else {
                // a command file: its contents take the place of its name
                nested += 1;
                if nested > 8 {
                    return Err("command files are nested too deeply".into());
                }
                a.splice(i..=i, hex_commands(&x, &b)?);
            }
            continue;
        }
        let body = x.trim_start_matches('-');
        let (name, attached) = body.split_once('=').map_or((body, None), |(n, v)| (n, Some(v.to_string())));
        let name = name.to_ascii_lowercase();
        let mut val = || match attached.clone() {
            Some(v) => Ok(v),
            None => {
                i += 1;
                a.get(i).cloned().ok_or(format!("{x} needs a value"))
            }
        };
        match &*name {
            "boot" => boot = true,
            "b" | "binary" => fmt = Some('b'),
            "i" | "intel" => fmt = Some('i'),
            "m" | "m1" | "m2" | "m3" | "motorola" => {
                fmt = Some('m');
                smodel = match (&*name, attached.as_deref()) {
                    ("m1", _) | (_, Some("1")) => 1,
                    ("m3", _) | (_, Some("3")) => 3,
                    _ => 2,
                };
            }
            "a" | "ascii" | "t" | "ti_tagged" | "ti_txt" | "x" | "tektronix" => return Err(format!("output format '{x}' is not supported; use -b, -i or -m")),
            "o" | "outfile" | "output_file" => {
                if out.replace(val()?).is_some() {
                    return Err("splitting the output over several files is not supported".into());
                }
            }
            "serial8" => (memw, romw) = (Some(8), Some(8)),
            "serial16" | "parallel16" => (memw, romw) = (Some(16), Some(16)),
            "parallel32" => (memw, romw) = (Some(16), Some(32)),
            "memwidth" => memw = Some(num(&val()?)?),
            "romwidth" => romw = Some(num(&val()?)?),
            "fill" => fill = num(&val()?)? as u8,
            "image" => image = true,
            "zero" | "z" => zero = true,
            "bootorg" => org = num(&val()?)?,
            "e" | "entry_point" => entry = Some(val()?),
            "exclude" => skip.push(val()?),
            "delay" => regs.push((0xffff, num(&val()?)? as u16)),
            "reg_config" => {
                let v = val()?;
                let w: Vec<u32> = v.split(',').map(num).collect::<Res<_>>()?;
                if w.len() < 2 {
                    return Err("-reg_config needs address,value".into());
                }
                regs.extend(w[1..].iter().enumerate().map(|(k, d)| (w[0] as u16 + k as u16, *d as u16)));
            }
            "order" => {
                if !val()?.eq_ignore_ascii_case("ms") {
                    return Err("only -order MS is supported".into());
                }
            }
            "map" => {
                val()?;
                warn(&x, "this report is not produced");
            }
            "q" | "quiet" | "linkerfill" | "display_error_number" | "issue_remarks" | "no_warnings" => {}
            "v" | "versiondevice" => dev = val()?,
            n if n.starts_with("diag_") || n == "set_error_limit" => {
                val()?;
            }
            n if n.starts_with('v') && n[1..].starts_with(|c: char| c.is_ascii_digit() || c == ':') => dev = n[1..].trim_start_matches(':').into(),
            _ => return Err(refused(&x)),
        }
        i += 1;
    }
    let inp = find(&inp.ok_or("no input file")?);
    let mut o = coff::Object::parse(&read(&inp)?).map_err(|e| format!("{inp}: {e}"))?;
    if o.flags & coff::F_EXEC == 0 {
        return Err(format!("{inp}: not a linked executable"));
    }
    if let Some(e) = entry {
        o.entry = match o.symbols.iter().find(|y| y.name == e) {
            Some(y) => y.value,
            None => num(&e).map_err(|_| format!("undefined symbol '{e}'"))?,
        };
    }
    // file(section) or section
    o.sections.retain(|s| !skip.iter().any(|x| *x == s.name || x.ends_with(&format!("({})", s.name))));
    let fmt = fmt.ok_or("no output format; use -b, -i or -m")?;
    // addresses count memory words of `memwidth` bits; only bytes are written here
    if fmt != 'b' && (memw.unwrap_or(16), romw.unwrap_or(memw.unwrap_or(16))) != (8, 8) || fmt == 'b' && memw.map_or(false, |w| w != 8) {
        return Err("only byte-wide output is supported: use -serial8, or -memwidth 8 -romwidth 8".into());
    }
    let flat = |org: u32, d: Vec<u8>, entry: u32| coff::Object {
        entry,
        sections: vec![coff::Section { paddr: org, vaddr: org, size: d.len() as u32, data: Some(d), flags: coff::STYP_DATA, ..Default::default() }],
        ..Default::default()
    };
    if boot {
        let d = match dev.trim_start_matches(':').split(':').next().unwrap() {
            d if ["5504", "5505", "5514", "5515", "5517", "5535"].iter().any(|p| d.starts_with(p)) => hex::boot_c5515(&o, &regs),
            d if d.is_empty() || ["5501", "5502", "5503", "5506", "5507", "5509", "5510"].iter().any(|p| d.starts_with(p)) => hex::boot_c5510(&o, &regs)?,
            d => return Err(format!("no boot table format for device '{d}'")),
        };
        o = flat(org, d, o.entry);
    } else if image || fmt == 'b' {
        let (lo, d) = hex::binary(&o, fill)?;
        o = flat(if zero { 0 } else { lo }, d, o.entry);
    }
    let (d, e) = match fmt {
        'b' => (o.sections[0].data.take().unwrap_or_default(), "bin"),
        'i' => (hex::intel(&o).into_bytes(), "i00"),
        _ => (hex::srec(&o, smodel)?.into_bytes(), "m00"),
    };
    save(&out.unwrap_or_else(|| Path::new(&inp).with_extension(e).to_string_lossy().into_owned()), &d)?;
    Ok(0)
}

/// The notation of dis55 for an operand text of this toolchain.
fn ti_text(t: &str) -> String {
    let mut t = t.replace("@#", "#");
    if let Some(p) = t.find("MOV #0xff") {
        let h = &t[p + 7..];
        if let (Ok(v), Some(", ")) = (u16::from_str_radix(h.get(..4).unwrap_or(""), 16), h.get(4..6)) {
            if v >= 0xff80 {
                t.replace_range(p + 5..p + 11, &(v as i16).to_string());
            }
        }
    }
    if let Some(p) = t.find("mmap(").map(|p| p + 5) {
        let n = t[p..].find(')').unwrap_or(0);
        if n > 0 && t[p..p + n].chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            t.insert(p, '@');
        }
    }
    t
}

/// Address, length and texts of the instructions of a section.
fn packets(s: &coff::Section, data: &[u8]) -> Vec<(u32, usize, Vec<String>)> {
    let none = |_: u32, _: bool| None;
    let (mut v, mut i) = (vec![], 0);
    while i < data.len() {
        let a = s.vaddr + i as u32;
        let (n, t) = if s.flags & coff::STYP_VECTOR != 0 && i % 8 == 0 && data.len() >= i + 8 {
            let mode = [(0xca, ", USE_RETA"), (0xda, ", NO_RETA")].iter().find(|m| m.0 == data[i]).map_or("", |m| m.1);
            (8, vec![format!(".ivec 0x{}{mode}", bytes(&data[i + 1..i + 4]))])
        } else if let Some(p) = isa::decode(&data[i..]) {
            (p.len, disasm::packet_text(&p, a, &none))
        } else {
            (1, vec![format!(".byte {:#04x}", data[i])])
        };
        v.push((a, n, t));
        i += n;
    }
    v
}

fn bytes(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// `dis55 [options] input [output]`
fn dis55(a: Vec<String>) -> Res<i32> {
    let (mut fl, mut files) = (String::new(), vec![]);
    for x in a {
        match x.strip_prefix('-') {
            Some(o) => fl += o,
            None => files.push(x),
        }
    }
    if let Some(c) = fl.chars().find(|c| !"abcdeilmnqrstL".contains(*c)) {
        return Err(if c == 'g' { "algebraic assembly is not supported".into() } else { format!("unknown option '-{c}'") });
    }
    let on = |c: char| fl.contains(c);
    let inp = find(files.first().ok_or("no input file")?);
    let mut out = String::new();
    if !on('q') {
        out += &format!("dis55 (c55-toolchain) {}\n\nDisassembly of {inp}:\n", cli::VERSION);
    }
    for (_, o) in objects(&inp)? {
        listing(&o, &fl, &mut out);
    }
    match files.get(1) {
        Some(f) => save(f, out.as_bytes())?,
        None => print(&out),
    }
    Ok(0)
}

fn listing(o: &coff::Object, fl: &str, out: &mut String) {
    let on = |c: char| fl.contains(c);
    let quiet = fl.matches('q').count() > 1;
    if on('c') {
        *out += &format!("\n>> Target is C55x, mem=large\n   File is {}executable\n", if o.flags & coff::F_EXEC != 0 { "" } else { "not " });
    }
    if on('n') {
        *out += "\nSymbols:\n";
        for y in &o.symbols {
            *out += &format!("  {:08x} {:3} {:3} {}\n", y.value, y.sect, y.class, y.name);
        }
    }
    let label = |y: &&coff::Symbol| y.sect > 0 && matches!(y.class, coff::C_EXT | coff::C_LABEL);
    // names for branch targets: those that stand for one address only
    let word = |n: &str| n.starts_with('_') && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let mut at: HashMap<&str, Vec<u32>> = HashMap::new();
    for y in o.symbols.iter().filter(label).filter(|y| word(&y.name)) {
        let v = at.entry(&y.name).or_default();
        if !v.contains(&y.value) {
            v.push(y.value);
        }
    }
    let in_code = |y: &coff::Symbol| o.section_of(y).map_or(false, |s| s.is_text() || on('i'));
    let mut names: HashMap<u32, &str> = HashMap::new();
    for y in o.symbols.iter().filter(label).filter(|y| word(&y.name) && at[&*y.name].len() == 1 && in_code(y)) {
        names.insert(y.value, &y.name);
    }
    let code: HashMap<usize, _> =
        o.sections.iter().enumerate().filter(|(_, s)| s.is_text() || on('i')).filter_map(|(i, s)| s.data.as_ref().map(|d| (i, packets(s, d)))).collect();
    // a block repeat that ends in the second half of a pair is shown with the address of the pair, in whatever section
    let inner: HashMap<u32, u32> = code.values().flatten().flat_map(|(a, n, _)| (1..*n as u32).map(move |k| (a + k, *a))).collect();
    let start = |x: u32| inner.get(&x).copied().unwrap_or(x);
    for (si, s) in o.sections.iter().enumerate() {
        let Some(data) = &s.data else { continue };
        let text = s.is_text() || on('i');
        if text && on('t') || !text && on('d') || s.flags & coff::STYP_COPY != 0 && !text {
            continue;
        }
        let mut labels: BTreeMap<u32, Vec<&str>> = BTreeMap::new();
        for y in o.symbols.iter().filter(|y| y.sect == si as i16 + 1).filter(label) {
            labels.entry(y.value).or_default().push(&y.name);
        }
        let run = if on('l') { s.paddr } else { s.vaddr };
        let (unit, what) = if text { (1, "bytes") } else { (2, "words") };
        if !quiet {
            *out += &format!("\n{} section {}, {:#x} {what} at {:#x}", if text { "TEXT" } else { "DATA" }, s.name, (data.len() as u32 + unit - 1) / unit, run / unit);
            *out += &if on('L') || s.paddr != s.vaddr { format!(", load at {:#x}\n", s.paddr / unit) } else { "\n".into() };
        }
        let line = |a: u32, hex: &str, t: &str| if on('s') { format!("          {t}\n") } else { format!("{a:06x}: {hex:<20} {t}\n") };
        let mark = |a: u32, shown: u32| -> String {
            let one = |l: &&str| if on('s') { format!("{l}:\n") } else { format!("{shown:06x}:           {l}:\n") };
            labels.get(&a).into_iter().flatten().map(one).collect()
        };
        if !text {
            for (k, w) in data.chunks(2).enumerate() {
                let a = run / 2 + k as u32;
                *out += &mark(s.vaddr + 2 * k as u32, a);
                *out += &line(a, &bytes(w), &format!(".word 0x{:0<4}", bytes(w)));
            }
            continue;
        }
        for (a, n, t) in &code[&si] {
            let i = (a - s.vaddr) as usize;
            let t: Vec<String> = t
                .iter()
                .map(|t| {
                    let (bar, t) = t.strip_prefix("|| ").map_or(("", &**t), |t| ("|| ", t));
                    let t = ti_text(t);
                    let target = |m: &str| t.strip_prefix(m).and_then(|r| r.strip_prefix("0x").or(r.strip_prefix("#0x"))).and_then(|h| u32::from_str_radix(h, 16).ok());
                    let mut r = None;
                    for m in ["CALL ", "B "] {
                        // '#' marks the absolute forms; the short ones are relative
                        let h = if *n >= 4 { "#" } else { "" };
                        r = r.or(target(m).and_then(|x| names.get(&x)).map(|n| format!("{m}{h}{n}")));
                    }
                    for m in ["RPTB ", "RPTBLOCAL "] {
                        r = r.or(target(m).map(|x| format!("{m}0x{:06x}", start(x))));
                    }
                    format!("{bar}{}", r.unwrap_or(t))
                })
                .collect();
            let shown = a - s.vaddr + run;
            *out += &mark(*a, shown);
            *out += &line(shown, &bytes(&data[i..i + n]), &t.join(" "));
        }
    }
}

/// `nm55 [options] files`
fn nm55(a: Vec<String>) -> Res<i32> {
    let (mut fl, mut files, mut out, mut i) = (String::new(), vec![], None, 0);
    while i < a.len() {
        match a[i].strip_prefix('-') {
            Some(o) if o.eq_ignore_ascii_case("o") => {
                i += 1;
                out = Some(a.get(i).ok_or("-o needs a file name")?.clone());
            }
            Some(o) => fl += &o.to_ascii_lowercase(),
            None => files.push(find(&a[i])),
        }
        i += 1;
    }
    if let Some(c) = fl.chars().find(|c| !"acdgnpqrtuf".contains(*c)) {
        return Err(format!("unknown option '-{c}'"));
    }
    let t = cli::nm_text(&files, &fl)?;
    match out {
        Some(f) => save(&f, t.as_bytes())?,
        None => print(&t),
    }
    Ok(0)
}

/// `strip55 [-p] [-o output] files`
fn strip55(a: Vec<String>) -> Res<i32> {
    let (mut files, mut out, mut i) = (vec![], None, 0);
    while i < a.len() {
        match &*a[i] {
            "-p" | "-q" => {}
            "-o" => {
                i += 1;
                out = Some(a.get(i).ok_or("-o needs a file name")?.clone());
            }
            x if x.starts_with('-') => return Err(refused(x)),
            x => files.push(x.to_string()),
        }
        i += 1;
    }
    if files.is_empty() || out.is_some() && files.len() > 1 {
        return Err("one input file is needed, or several without -o".into());
    }
    for f in files {
        let mut o = coff::Object::parse(&read(&f)?).map_err(|e| format!("{f}: {e}"))?;
        if o.flags & coff::F_EXEC != 0 {
            o.symbols.clear();
        } else {
            // relocations refer to symbols by number: an object file keeps them
            eprintln!("strip55: {f}: object files are left as they are");
        }
        save(out.as_ref().unwrap_or(&f), &o.write())?;
    }
    Ok(0)
}
