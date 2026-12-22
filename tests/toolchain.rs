//! Runs the command line tools end to end: C and assembly sources are built and
//! executed on the simulator, and the binary utilities are applied to the results.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const CC: &str = env!("CARGO_BIN_EXE_c55-cc");
const AS: &str = env!("CARGO_BIN_EXE_c55-as");
const LD: &str = env!("CARGO_BIN_EXE_c55-ld");
const AR: &str = env!("CARGO_BIN_EXE_c55-ar");
const NM: &str = env!("CARGO_BIN_EXE_c55-nm");
const SIM: &str = env!("CARGO_BIN_EXE_c55-sim");
const SIZE: &str = env!("CARGO_BIN_EXE_c55-size");
const OBJDUMP: &str = env!("CARGO_BIN_EXE_c55-objdump");
const DIS: &str = env!("CARGO_BIN_EXE_c55-dis");
const OBJCOPY: &str = env!("CARGO_BIN_EXE_c55-objcopy");
const TI: &str = env!("CARGO_BIN_EXE_c55-ti");

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
    fn file(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).unwrap();
    }
    fn raw(&self, tool: &str, args: &[&str]) -> Output {
        Command::new(tool).args(args).current_dir(&self.0).output().unwrap()
    }
    fn run(&self, tool: &str, args: &[&str]) -> String {
        let o = self.raw(tool, args);
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success(), "{tool} {args:?}: {}\n{err}{}", o.status, String::from_utf8_lossy(&o.stdout));
        String::from_utf8(o.stdout).unwrap().replace("\r\n", "\n")
    }
    fn fails(&self, tool: &str, args: &[&str]) -> String {
        let o = self.raw(tool, args);
        assert!(!o.status.success(), "{tool} {args:?} should fail");
        String::from_utf8_lossy(&o.stderr).into_owned()
    }
}

fn source(p: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(p).to_str().unwrap().to_string()
}

fn text(p: &str) -> String {
    std::fs::read_to_string(source(p)).unwrap().replace("\r\n", "\n")
}

const LEVELS: [&str; 4] = ["-O0", "-O1", "-O2", "-O3"];

#[test]
fn c_library() {
    let d = Dir::new("c_library");
    for o in LEVELS {
        d.run(CC, &["-w", o, &source("tests/c/library.c"), "-o", "a.out"]);
        assert_eq!(d.run(SIM, &["a.out"]), text("tests/c/library.txt"), "{o}");
    }
}

#[test]
fn intrinsics() {
    let d = Dir::new("intrinsics");
    for o in LEVELS {
        d.run(CC, &[o, &source("tests/c/intrin.c"), "-o", "a.out"]);
        assert_eq!(d.run(SIM, &["a.out"]), "0 differences\n", "{o}");
    }
}

#[test]
fn inline_expansion() {
    let d = Dir::new("inline");
    // the pragma may follow the first declaration and a call
    d.file("no.c", "void h(int);\nstatic volatile int l;\nvoid g(void) { h(3); l = 2; }\n#pragma FUNC_CANNOT_INLINE(h)\nvoid h(int i) { l = i; }\nint main(void) { g(); return 0; }\n");
    d.run(CC, &["-S", "no.c", "-o", "no.asm"]);
    assert!(std::fs::read_to_string(d.0.join("no.asm")).unwrap().contains("CALL _h"));
    for o in LEVELS {
        d.run(CC, &["-w", o, &source("tests/c/inline.c"), "-o", "a.out"]);
        assert_eq!(d.run(SIM, &["a.out"]), text("tests/c/inline.txt"), "{o}");
    }
}

#[test]
fn wide_products() {
    let d = Dir::new("products");
    for o in LEVELS {
        d.run(CC, &["-w", o, &source("tests/c/product.c"), "-o", "a.out"]);
        assert_eq!(d.run(SIM, &["a.out"]), text("tests/c/product.txt"), "{o}");
    }
}

#[test]
fn small_structures_by_value() {
    // f1 has one other word in its frame, f2 two: the parameter must lie at an even address in both
    let d = Dir::new("small_structures_by_value");
    d.file(
        "a.c",
        "#include <stdio.h>
        typedef struct { int i, q; } pair;
        __attribute__((noinline)) static void touch(int *p) { *p += 1; }
        __attribute__((noinline)) static int f1(pair v) { int a = 0; touch(&a); touch(&v.q); return v.i * 100 + v.q * 10 + a; }
        __attribute__((noinline)) static int f2(pair v) { int a = 0, b = 0; touch(&a); touch(&b); touch(&v.q); return v.i * 100 + v.q * 10 + a + b; }
        int main(void) { pair p; p.i = 3; p.q = 4; printf(\"%d %d\\n\", f1(p), f2(p)); return 0; }
",
    );
    for o in LEVELS {
        d.run(CC, &[o, "a.c", "-o", "a.out"]);
        assert_eq!(d.run(SIM, &["a.out"]), "351 352\n", "{o}");
    }
}

#[test]
fn small_inline_functions() {
    // code placed function by function (overlays) relies on small `inline` accessors leaving no call behind
    let d = Dir::new("small_inline_functions");
    d.file(
        "a.c",
        "#define GL(a) (*(volatile unsigned long *)(a))
        static inline unsigned long at(void) { return GL(0x2bb8) & 0x7FFFFFuL; }
        static inline unsigned long get(unsigned long a) { return GL(a) & 0x7FFFFFuL; }
        static inline int *ptr(void) { return (int *)at(); }
        int f(void) { return at() == 0; }
        int g(void) { return at() != 5; }
        int i(void) { return ptr()[3]; }
        int j(void) { return ptr()[4]; }
        int h(unsigned long a) { return get(a) == 0 || get(a + 2) == 7; }
        ",
    );
    for o in ["-O2", "-O3"] {
        d.run(CC, &[o, "-S", "a.c", "-o", "a.asm"]);
        let t = std::fs::read_to_string(d.0.join("a.asm")).unwrap();
        assert!(!t.contains("CALL") && !t.contains("_at:") && !t.contains("_get:") && !t.contains("_ptr:"), "{o}\n{t}");
    }
}

#[test]
fn ti_header_and_map() {
    let d = Dir::new("ti_header_and_map");
    d.file("a.c", "int zeta = 1; int alpha(void) { return zeta; } int main(void) { return alpha() - 1; }");
    d.run(CC, &["-c", "a.c", "-o", "a.obj"]);
    d.run(CC, &["a.obj", "-m", "a.map", "-o", "a.out"]);
    let flags = |n: &str| {
        let b = std::fs::read(d.0.join(n)).unwrap();
        u16::from_le_bytes([b[18], b[19]])
    };
    // the values the TI tools write for the large memory model
    assert_eq!((flags("a.obj"), flags("a.out")), (0x02e0, 0x12e3));
    let m = std::fs::read_to_string(d.0.join("a.map")).unwrap();
    let (_, rest) = m.split_once("GLOBAL SYMBOLS: SORTED ALPHABETICALLY BY Name").unwrap();
    let (names, addrs) = rest.split_once("GLOBAL SYMBOLS: SORTED BY Symbol Address").unwrap();
    let list = |t: &str| -> Vec<(String, String)> {
        t.lines()
            .map(|l| l.split_whitespace().map(String::from).collect::<Vec<_>>())
            .filter(|w| w.len() == 2 && u32::from_str_radix(&w[0], 16).is_ok())
            .map(|w| (w[1].clone(), w[0].clone()))
            .collect()
    };
    let (n, mut a) = (list(names), list(addrs));
    assert!(n.iter().any(|x| x.0 == "_alpha") && n.windows(2).all(|w| w[0].0 <= w[1].0));
    a.sort();
    let mut s = n.clone();
    s.sort();
    assert_eq!(s, a);
}

#[test]
fn interrupts() {
    let d = Dir::new("interrupts");
    for o in LEVELS {
        d.run(CC, &[o, &source("tests/c/interrupt.c"), &source("tests/c/interrupt.asm"), "-o", "a.out"]);
        assert_eq!(d.run(SIM, &["-n", "3000000", "a.out"]), "same same 2075\n", "{o}");
    }
}

#[test]
fn examples() {
    let d = Dir::new("examples");
    d.run(CC, &[&source("examples/hello/hello.c"), "-o", "a.out"]);
    assert_eq!(d.run(SIM, &["a.out"]), "Hello from the C55x! pi = 3.14159, sizeof(long) = 2 words\n");
    d.run(CC, &[&source("examples/asm/main.c"), &source("examples/asm/squares.asm"), "-o", "a.out"]);
    assert_eq!(d.run(SIM, &["a.out"]), "160014\n");
    d.run(CC, &[&source("examples/fir/fir.c"), "-o", "a.out"]);
    assert!(d.run(SIM, &["a.out"]).starts_with("0 -4163 -7697 -10028"));
    d.run(CC, &["-S", &source("examples/fir/fir.c"), "-o", "fir.asm"]);
    assert!(std::fs::read_to_string(d.0.join("fir.asm")).unwrap().contains("MACM"));
    for m in ["c5509a", "c5510", "c5515"] {
        let o = format!("-mcpu={m}");
        d.run(CC, &[&o, &source("examples/device/blink.c"), &source("examples/device/vectors.asm"), "-o", "a.out"]);
    }
}

/// Structures of all sizes as arguments and results, and calls through pointers.
#[test]
fn calls_across_levels() {
    let d = Dir::new("calls");
    d.file("t.h", "struct a { int x; }; struct b { int x, y; }; struct c { long x; int y; long z; };\n\
        struct a fa(struct a, int); struct b fb(long, struct b); struct c fc(struct c, struct a, long long);\n\
        long many(int, long, int *, int, int, long, long, long, int *, struct b, float);\n");
    d.file("f.c", "#include \"t.h\"\n\
        struct a fa(struct a p, int k) { p.x += k; return p; }\n\
        struct b fb(long l, struct b p) { struct b r; r.x = p.y + (int)l; r.y = p.x; return r; }\n\
        struct c fc(struct c p, struct a q, long long w) { p.x += q.x; p.y--; p.z = (long)(w >> 8); return p; }\n\
        long many(int a, long b, int *c, int d, int e, long f, long g, long h, int *i, struct b j, float k)\n\
        { return a + 2*b + 3*(long)*c + 4*d + 5*e + 6*f + 7*g + 8*h + 9*(long)*i + 10L*j.x + 11*j.y + (long)(12*k); }\n");
    d.file("m.c", "#include <stdio.h>\n#include \"t.h\"\n\
        int main(void) { struct a a = {5}; struct b b = {7, 9}; struct c c = {100000, 3, 4}; int u = 11, v = 13;\n\
        struct c (*p)(struct c, struct a, long long) = fc;\n\
        a = fa(a, 6); b = fb(70000L, b); fa(a, 1); c = p(c, a, 0x1234567890LL);\n\
        printf(\"%d %d %d %ld %d %lx \", a.x, b.x, b.y, c.x, c.y, c.z);\n\
        printf(\"%ld\\n\", many(1, 100000, &u, 4, 5, 6, 7, 8, &v, b, 2.5f)); return 0; }\n");
    for (x, y) in [("-O0", "-O0"), ("-O0", "-O2"), ("-O2", "-O0"), ("-O2", "-O2")] {
        d.run(CC, &["-c", x, "f.c", "-o", "f.obj"]);
        d.run(CC, &["-c", y, "m.c", "-o", "m.obj"]);
        d.run(CC, &["f.obj", "m.obj", "-o", "a.out"]);
        let many = 1 + 200000 + 33 + 16 + 25 + 36 + 49 + 64 + 117 + 10 * 4473 + 77 + 30;
        assert_eq!(d.run(SIM, &["a.out"]), format!("11 4473 7 100011 2 12345678 {many}\n"), "{x} {y}");
    }
}

#[test]
fn exit_status_and_streams() {
    let d = Dir::new("exit");
    d.file("a.c", "#include <stdio.h>\n#include <stdlib.h>\nstatic void bye(void) { puts(\"bye\"); }\n\
        int main(void) { atexit(bye); fprintf(stderr, \"oops\\n\"); return 7; }\n");
    d.run(CC, &["a.c", "-o", "a.out"]);
    let o = d.raw(SIM, &["a.out"]);
    assert_eq!(o.status.code(), Some(7));
    assert_eq!(o.stdout, b"bye\n");
    assert!(String::from_utf8_lossy(&o.stderr).contains("oops"));
}

#[test]
fn archive_and_sections() {
    let d = Dir::new("archive");
    d.file("one.asm", "\t.global _one\n\t.text\n_one:\tMOV #1, T0\n\tRET\n");
    d.file("two.asm", "\t.global _two\n\t.text\n_two:\tMOV #2, T0\n\tRET\n");
    d.file("m.c", "extern int one(void); int unused(void) { return 12345; } int main(void) { return one() + 40; }\n");
    d.run(AS, &["one.asm", "-o", "one.obj"]);
    d.run(AS, &["two.asm", "-o", "two.obj"]);
    d.run(AR, &["r", "libx.lib", "one.obj"]);
    d.run(AR, &["r", "libx.lib", "two.obj"]);
    assert_eq!(d.run(AR, &["t", "libx.lib"]), "one.obj\ntwo.obj\n");
    d.run(CC, &["m.c", "libx.lib", "-o", "a.out"]);
    assert_eq!(d.raw(SIM, &["a.out"]).status.code(), Some(41));
    let nm = d.run(NM, &["a.out"]);
    assert!(nm.contains(" _one\n") && !nm.contains(" _two\n") && nm.contains(" _unused\n"));
    // unreferenced functions disappear with one section per function
    d.run(CC, &["-ffunction-sections", "m.c", "libx.lib", "-o", "b.out"]);
    assert_eq!(d.raw(SIM, &["b.out"]).status.code(), Some(41));
    assert!(!d.run(NM, &["b.out"]).contains(" _unused\n"));
    d.run(AR, &["d", "libx.lib", "one.obj"]);
    assert_eq!(d.run(AR, &["t", "libx.lib"]), "two.obj\n");
    assert!(d.fails(CC, &["m.c", "libx.lib", "-o", "c.out"]).contains("_one"));
}

#[test]
fn linker_commands() {
    let d = Dir::new("commands");
    d.file("a.asm", "\t.global start, table, limit\n\t.text\nstart:\tMOV #1, T0\nstop:\tB stop\n\
        \t.data\ntable:\t.word 0x1234, 0xabcd\n\t.sect \"extra\"\n\t.word limit\n");
    d.file("a.cmd", "-e start\nMEMORY {\n  PAGE 0: ROM (RX): origin = 0x10000, length = 0x1000\n  \
        RAM: o = 0x2000 l = 0x400 /* bytes */\n}\n\
        SECTIONS {\n  .text > ROM\n  .data: ALIGN(16) {} > RAM\n  extra: { *(extra) limit = 77; } > RAM\n}\n");
    d.run(AS, &["a.asm", "-o", "a.obj"]);
    d.run(LD, &["a.obj", "a.cmd", "-o", "a.out", "-m", "a.map"]);
    let nm = d.run(NM, &["a.out"]);
    // nm shows byte addresses for code and data
    let at = |s: &str| {
        let l = nm.lines().find(|l| l.split_whitespace().last() == Some(s)).unwrap();
        u32::from_str_radix(l.split_whitespace().next().unwrap(), 16).unwrap()
    };
    assert_eq!((at("start"), at("table"), at("limit")), (0x10000, 0x2000, 77));
    assert!(std::fs::read_to_string(d.0.join("a.map")).unwrap().contains(".text"));
    // no room
    d.file("b.cmd", "MEMORY { ROM: o = 0x10000 l = 2 }\nSECTIONS { .text > ROM .data > ROM extra > ROM }\n");
    d.fails(LD, &["a.obj", "b.cmd", "--defsym", "limit=1", "-o", "b.out"]);
}

/// Addresses and bytes of the data records of an Intel HEX file; checks the checksums.
fn ihex(t: &str) -> Vec<(u32, u8)> {
    let (mut base, mut v) = (0, vec![]);
    for l in t.lines() {
        let b: Vec<u8> = (1..l.len()).step_by(2).map(|k| u8::from_str_radix(&l[k..k + 2], 16).unwrap()).collect();
        assert_eq!(b.iter().fold(0u8, |a, x| a.wrapping_add(*x)), 0);
        let a = (b[1] as u32) << 8 | b[2] as u32;
        let data = &b[4..b.len() - 1];
        match b[3] {
            0 => v.extend(data.iter().enumerate().map(|(k, x)| (base + a + k as u32, *x))),
            4 => base = (data[0] as u32) << 24 | (data[1] as u32) << 16,
            2 => base = ((data[0] as u32) << 8 | data[1] as u32) << 4,
            _ => {}
        }
    }
    v
}

#[test]
fn images() {
    let d = Dir::new("images");
    d.file("a.asm", "\t.global start\n\t.text\nstart:\tMOV #0x1234, T0\nstop:\tB stop\n");
    d.file("a.cmd", "-e start\nSECTIONS { .text > 0x12000 }\n");
    d.run(AS, &["a.asm", "-o", "a.obj"]);
    d.run(LD, &["a.obj", "a.cmd", "-o", "a.out"]);
    d.run(OBJCOPY, &["-O", "binary", "a.out", "a.bin"]);
    let bin = std::fs::read(d.0.join("a.bin")).unwrap();
    assert_eq!(bin[..4], [0x76, 0x12, 0x34, 0x48]);
    d.run(OBJCOPY, &["-O", "ihex", "a.out", "a.hex"]);
    let h = ihex(&std::fs::read_to_string(d.0.join("a.hex")).unwrap());
    assert_eq!(h[0].0, 0x12000);
    assert_eq!(h.iter().map(|x| x.1).collect::<Vec<_>>(), bin);
    d.run(OBJCOPY, &["-O", "srec", "a.out", "a.s"]);
    assert!(std::fs::read_to_string(d.0.join("a.s")).unwrap().contains("012000761234"));
    // C5510: 32-bit fields, sizes in bytes
    d.run(OBJCOPY, &["-O", "boot-c5510", "--reg", "0x1c00=5", "--delay", "100", "a.out", "a.boot"]);
    let b = std::fs::read(d.0.join("a.boot")).unwrap();
    let mut want = vec![0, 1, 0x20, 0, 0, 0, 0, 2, 0x1c, 0, 0, 5, 0xff, 0xff, 0, 100, 0, 0, 0, bin.len() as u8, 0, 1, 0x20, 0];
    want.extend(&bin);
    want.resize((want.len() + 1) & !1, 0);
    want.extend([0; 4]);
    assert_eq!(b, want);
    // C5515: signature, 16-bit counts, sizes and addresses in words, blocks of 64 bits
    d.run(OBJCOPY, &["-O", "boot-c5515", "a.out", "a.boot"]);
    let b = std::fs::read(d.0.join("a.boot")).unwrap();
    let mut want = vec![0x09, 0xaa, 0, 1, 0x20, 0, 0, 0, 0, (bin.len() as u8 + 1) / 2, 0, 0, 0x90, 0];
    want.extend(&bin);
    want.resize((want.len() + 1) & !1, 0);
    want.resize(10 + (4 + bin.len() + 7) / 8 * 8, 0x20);
    want.extend([0; 2]);
    assert_eq!(b, want);
    assert!(d.run(OBJDUMP, &["-d", "a.out"]).contains("MOV #0x1234, T0"));
    assert!(d.run(SIZE, &["a.out"]).contains("a.out"));
}

#[test]
fn diagnostics() {
    let d = Dir::new("diagnostics");
    d.file("a.c", "int main(void)\n{\n    return x;\n}\n");
    let e = d.fails(CC, &["a.c", "-o", "a.out"]);
    assert!(e.contains("a.c:3") && e.contains("'x'"), "{e}");
    d.file("b.asm", "\tMOV #1, T0\n\tBOGUS T0\n");
    let e = d.fails(AS, &["b.asm", "-o", "b.obj"]);
    assert!(e.contains("b.asm:2"), "{e}");
    d.file("c.c", "extern int nowhere(void); int main(void) { return nowhere(); }\n");
    assert!(d.fails(CC, &["c.c", "-o", "c.out"]).contains("_nowhere"));
    d.fails(CC, &["missing.c"]);
    d.fails(SIM, &["a.c"]);
}

#[test]
fn preprocessor_output_and_dependencies() {
    let d = Dir::new("preprocessor");
    std::fs::create_dir_all(d.0.join("inc")).unwrap();
    d.file("inc/k.h", "#define K(x) #x \"-\" x\n");
    d.file("a.c", "#include <k.h>\n#include <stdio.h>\nint main(void) { puts(K(\"q\")); return D; }\n");
    d.run(CC, &["-Iinc", "-DD=3", "-MD", "-c", "a.c", "-o", "a.obj"]);
    assert!(std::fs::read_to_string(d.0.join("a.d")).unwrap().contains("k.h"));
    assert!(d.run(CC, &["-Iinc", "-DD=3", "-E", "a.c"]).contains("puts ( \"\\\"q\\\"\" \"-\" \"q\" )"));
    d.run(CC, &["a.obj", "-o", "a.out"]);
    let o = d.raw(SIM, &["a.out"]);
    assert_eq!((o.status.code(), &o.stdout[..]), (Some(3), &b"\"q\"-q\n"[..]));
}

/// Every access to a volatile or I/O port object is kept, and ports are read with port().
#[test]
fn volatile_and_ports() {
    let d = Dir::new("volatile");
    d.file(
        "a.c",
        "#define R(a) (*(volatile ioport unsigned *)(a))\n\
         volatile int flag;\n\
         int status(void) { return R(0x7014) & 0x8000; }\n\
         void busy(void) { while (R(0x7014) == 0) ; }\n\
         int pair(ioport int *p) { return p[3] + *p; }\n\
         void wait(void) { while (flag == 0) ; }\n\
         int twice(void) { return flag + flag; }\n\
         void drop(void) { flag; }\n",
    );
    for o in LEVELS {
        d.run(CC, &["-w", o, "-S", "a.c", "-o", "a.asm"]);
        let s = std::fs::read_to_string(d.0.join("a.asm")).unwrap();
        let body = |f: &str| {
            let b = s.split(&format!("\n_{f}:\n")).nth(1).unwrap();
            b.split("\n\t.text").next().unwrap().to_string()
        };
        assert_eq!(body("status").matches("port(").count(), 1, "{o}\n{s}");
        assert!(body("busy").contains("port("), "{o}\n{s}");
        assert_eq!(body("pair").matches("port(").count(), 2, "{o}\n{s}");
        assert_eq!(body("twice").matches("#_flag").count(), 2, "{o}\n{s}");
        assert_eq!(body("drop").matches("#_flag").count(), 1, "{o}\n{s}");
        // the load has to be inside the loop
        let w = body("wait");
        let from = w.rfind("_flag").unwrap();
        let label = w.lines().filter(|l| l.ends_with(':')).map(|l| l.trim_end_matches(':')).find(|l| w[from..].contains(&format!("B {l}")) || w[from..].contains(&format!("BCC {l},")));
        assert!(label.map_or(false, |l| w.find(&format!("{l}:")).unwrap() < from), "{o}\n{w}");
    }
}

/// Names and layouts met in existing firmware projects.
#[test]
fn project_sources() {
    let d = Dir::new("project");
    d.file("a.c", "int near = 3; int f(int far) { return far + near + EXTRA; }\nint main(void) { return f(4) - 12; }\n");
    d.file("pre.h", "#define EXTRA 5\n");
    d.run(CC, &["-include", "pre.h", "-heap", "0", "a.c", "-o", "a.out"]);
    d.run(SIM, &["a.out"]);
    d.file("v.asm", "\t.sect \".vec\"\n\t.align 256\n\t.global _v, _h\n_v:\t.ivec _h, USE_RETA\n\t.ivec _h\n\t.text\n_h:\tRETI\n");
    d.file("v.cmd", "-e _h\nMEMORY { V: o=0x100 l=0x100  P: o=0x1000 l=0x100 }\nSECTIONS { .vec > V  .text : palign(16) > P }\n");
    d.run(AS, &["v.asm", "-o", "v.obj"]);
    d.run(LD, &["v.obj", "v.cmd", "-o", "v.out"]);
    let s = d.run(OBJDUMP, &["-d", "v.out"]);
    assert!(s.contains(".ivec _h, USE_RETA"), "{s}");
    let s = d.run(OBJDUMP, &["-h", "v.out"]);
    assert!(s.lines().any(|l| l.contains(".text") && l.contains(" 00000010 00001000")), "{s}");
}

/// Relative operands count from the end of a parallel pair, whichever half they are in.
#[test]
fn branches_in_pairs() {
    let d = Dir::new("pairs");
    d.file(
        "a.asm",
        "\t.global _main\n_main:\n\tMOV #0, T0\n\tB L1 || MOV #1, T1\n\tNOP\n\tADD #1, T0\nL1:\n\tMOV #0, AC0\n\tMOV #3, BRC0\n\
         \tRPTB L2-1 || MOV #0, AR1\n\tADD #1, AR1\n\tADD #1, AR1\nL2:\n\tADD AR1, T0\n\tADD T1, T0\n\tSUB #9, T0\n\
         \tBCC L3, T0 == #0 || MOV #5, T1\n\tMOV #1, T0\nL3:\n\tRET\n",
    );
    d.run(CC, &["a.asm", "-o", "a.out"]);
    d.run(SIM, &["a.out"]);
    d.run(AS, &["a.asm", "-o", "a.obj"]);
    let s = d.run(OBJDUMP, &["-s", "a.obj"]).replace(' ', "");
    // B over 3 bytes, as the vendor's code has it
    assert!(s.contains("4a033d15"), "{s}");
}

/// The TI command lines, used as an existing build script would: through a directory with bin, include and lib.
#[test]
fn ti_command_lines() {
    let d = Dir::new("ti_tools");
    d.run(TI, &["--install", "cgt dir"]);
    d.run(TI, &["--install", "cgt dir"]);
    let cgt = d.0.join("cgt dir");
    let bin = |n: &str| cgt.join("bin").join(format!("{n}{}", std::env::consts::EXE_SUFFIX)).to_str().unwrap().to_string();
    let (cl, hex, dis, ar, nm, asm, strip) = (bin("cl55"), bin("hex55"), bin("dis55"), bin("ar55"), bin("nm55"), bin("asm55"), bin("strip55"));
    let inc = format!("-I{}", cgt.join("include").display());
    let lib = format!("-l{}", cgt.join("lib").join("rts55x.lib").display());
    d.file("pre.h", "#define BASE 40\n");
    d.file("a.c", "#include <stdio.h>\n#include \"a.h\"\nextern int add(int, int);\nint unused(void) { return 7; }\nint main(void) { printf(\"%d\\n\", add(BASE, N)); return 3; }\n");
    d.file("a.h", "/* nothing */\n");
    // -D is for C and --asm_define for assembly
    d.file("add.asm", "\t.global _add\n\t.if $isdefed(\"N\")\n\t.emsg \"N\"\n\t.endif\n\t.text\n_add:\tADD T1, T0\n\tADD #OFS, T0\n\tRET\n");
    let flags = ["-vcpu:3.3", "--memory_model=large", "-O3", "--gen_func_subsections", "--ptrdiff_size=32", "-DN=2", "--gcc", "--preinclude=pre.h", "--diag_suppress=179,552", "--display_error_number", "-ms1", "-q"];
    let with = |x: &[&str]| -> Vec<String> { flags.iter().chain(x).map(|s| s.to_string()).collect() };
    let call = |t: &str, v: &[String]| d.run(t, &v.iter().map(|s| s.as_str()).collect::<Vec<_>>());
    call(&cl, &with(&[&inc, "-c", "a.c", "--output_file=a.obj"]));
    call(&cl, &with(&["--asm_define=OFS=0", "-c", "add.asm"]));
    call(&cl, &with(&["-z", "-m", "a.map", "-o", "a.out", "a.obj", "add.obj", &lib, "-stack=0x800"]));
    let sim = |f: &str| {
        let o = d.raw(SIM, &[f]);
        (o.status.code().unwrap(), String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n"))
    };
    assert_eq!(sim("a.out"), (3, "42\n".into()));
    assert!(std::fs::read_to_string(d.0.join("a.map")).unwrap().contains("GLOBAL SYMBOLS"));
    // everything at once, from a command file, with directories and without a library
    std::fs::create_dir(d.0.join("obj")).unwrap();
    d.file("opts", "; comment\n-O2 -DN=5 \"--preinclude=pre.h\"\n--asm_define OFS=1 --obj_directory=obj -k -fs obj\n");
    d.run(&cl, &["-@opts", "a.c", "add.asm", "-z", "--output_file=b.out", "--map_file=b.map"]);
    assert_eq!(sim("b.out"), (3, "46\n".into()));
    assert!(d.0.join("obj/a.obj").is_file() && d.0.join("obj/a.asm").is_file() && d.0.join("obj/add.obj").is_file());
    // -c wins over -z
    d.run(&cl, &["-DN=1", "-DBASE=1", "-c", "a.c", "-z", "-o", "none.out"]);
    assert!(!d.0.join("none.out").exists());
    // preprocessing only
    d.run(&cl, &["-DN=1", "-DBASE=1", "-ppd=a.d", "a.c"]);
    assert_eq!(std::fs::read_to_string(d.0.join("a.d")).unwrap().trim(), "a.obj: a.c a.h");
    d.run(&cl, &["-DN=8", "-DBASE=1", "-ppo", "a.c"]);
    assert!(std::fs::read_to_string(d.0.join("a.pp")).unwrap().contains("add ( 1 , 8 )") || std::fs::read_to_string(d.0.join("a.pp")).unwrap().replace(' ', "").contains("add(1,8)"));
    // library
    d.run(&ar, &["-rq", "my", "add.obj"]);
    assert_eq!(d.run(&ar, &["t", "my.lib"]), "add.obj\n");
    d.run(&cl, &["-z", "a.obj", "-l", "my.lib", "-i", ".", "-o", "c.out"]);
    d.run(&asm, &["-dOFS=3", "add.asm", "add3.obj"]);
    d.run(&cl, &["-z", "a.obj", "add3.obj", "-o", "c.out"]);
    assert_eq!(sim("c.out").0, 3);
    assert!(d.run(&nm, &["-g", "c.out"]).contains(" T _add\n"));
    assert!(d.run(&nm, &["-u", "a.obj"]).contains(" U _add\n"));
    // images: the same as those of c55-objcopy
    let file = |n: &str| std::fs::read(d.0.join(n)).unwrap();
    for (ti, own) in [(&["-boot", "-v5505", "-serial8", "-b"][..], "boot-c5515"), (&["--boot", "-v5510:2", "-serial8", "-b"], "boot-c5510"), (&["-i", "-memwidth", "8", "-romwidth", "8"], "ihex"), (&["-m3", "--memwidth=8"], "srec")] {
        d.run(&hex, &[ti, &["-o", "x1", "a.out"]].concat());
        d.run(OBJCOPY, &["-O", own, "a.out", "x2"]);
        assert!(file("x1") == file("x2"), "{own}");
    }
    d.file("h.cmd", "a.out /* input */\n-boot -v5505 -serial8\n-intel --bootorg=0x100\n-o x3\n");
    d.run(&hex, &["h.cmd"]);
    d.run(OBJCOPY, &["-O", "boot-c5515", "a.out", "x2"]);
    let h = ihex(&String::from_utf8(file("x3")).unwrap());
    assert_eq!(h[0].0, 0x100);
    assert!(h.iter().map(|x| x.1).collect::<Vec<_>>() == file("x2"));
    // listing
    let l = d.run(&dis, &["-r", "-q", "a.out"]);
    assert!(l.contains("\nTEXT section .text"), "{l}");
    assert!(l.lines().any(|x| x.ends_with(":           _main:")) && l.contains("CALL #_") && l.contains("\nDATA section .const"));
    d.run(&strip, &["-o", "s.out", "a.out"]);
    d.run(OBJCOPY, &["-O", "boot-c5515", "s.out", "x1"]);
    assert!(file("x1") == file("x2"));
    assert_eq!(d.run(&nm, &["s.out"]), "");
    // options that would change the program are refused, not ignored
    for (o, m) in [("--entry_hook=f", "hooks"), ("--memory_model=small", "large memory model"), ("-mg", "algebraic"), ("--small_enum", "unsupported"), ("--no_such", "unsupported")] {
        assert!(d.fails(&cl, &["-DN=1", "-DBASE=1", o, "-c", "a.c"]).contains(m), "{o}");
    }
    d.fails(&hex, &["-boot", "-v5505", "-x", "a.out"]);
    d.fails(&hex, &["-i", "a.out"]);
    // a directory with tools that are not ours stays as it is
    std::fs::create_dir_all(d.0.join("real/bin")).unwrap();
    std::fs::write(d.0.join("real/bin").join(format!("cl55{}", std::env::consts::EXE_SUFFIX)), "real").unwrap();
    assert!(d.fails(TI, &["--install", "real"]).contains("did not write"));
}

/// The same input gives the same output, in every run of the compiler.
#[test]
fn reproducible_output() {
    let d = Dir::new("reproducible");
    for f in ["tests/c/library.c", "tests/c/inline.c"] {
        let one = || d.run(CC, &["-w", "-S", "-O2", &source(f), "-o", "a.asm"]) + &std::fs::read_to_string(d.0.join("a.asm")).unwrap();
        let first = one();
        for _ in 0..5 {
            assert!(one() == first, "{f}");
        }
    }
}

/// Every constant and variable has a section of its own: they fill ranges that the sections of a file do not fit in,
/// and constants that nothing refers to are left out.
#[test]
fn data_in_small_ranges() {
    let d = Dir::new("ranges");
    let mut c = String::from("#include <stdio.h>\n#pragma DATA_SECTION(far1, \".far\")\nstatic int far1[300];\n#pragma DATA_SECTION(far2, \".far\")\nstatic int far2[200];\nstatic const int nobody[400] = {7};\n");
    for k in 0..6 {
        c += &format!("static const int k{k}[250] = {{{k} + 1, 2}};\nstatic int v{k}[250];\n");
    }
    c += "int main(void) { long s = 0; int i;\n for (i = 0; i < 250; i++) s += far1[i] + far2[i % 200]";
    (0..6).for_each(|k| c += &format!(" + v{k}[i]"));
    c += ";\n if (s) return 1;\n for (i = 0; i < 200; i++) { far1[i] = 1; far2[i] = 2;";
    (0..6).for_each(|k| c += &format!(" v{k}[i] = k{k}[i];"));
    c += " }\n for (i = 0; i < 250; i++) s += far1[i] + far2[i % 200]";
    (0..6).for_each(|k| c += &format!(" + v{k}[i]"));
    c += ";\n printf(\"%ld\\n\", s); return 0; }\n";
    d.file("a.c", &c);
    // 500-word holes for 1500 words of constants and as many of variables
    d.file("a.cmd", "-stack 0x800\n-sysstack 0x400\nMEMORY {\n  A: o = 0x200 l = 0x500\n  B: o = 0x1000 l = 0x500\n  C: o = 0x2000 l = 0x500\n  D: o = 0x3000 l = 0x500\n  \
        E: o = 0x4000 l = 0x500\n  F: o = 0x5000 l = 0x500\n  G: o = 0x6000 l = 0x280\n  H: o = 0x7000 l = 0x280\n  R: o = 0x8000 l = 0x6000\n  T: o = 0x10000 l = 0x10000\n}\n\
        SECTIONS {\n  .text > T\n  .stack > R\n  .sysstack > R\n  .cinit > R\n  .cio > R\n  .far : >> G|H\n  .bss : { a.obj(.bss) } >> A|B|C\n  .const : { a.obj(.const) } >> D|E|F\n  rest : { *(.bss) } > R\n  crest : { *(.const) } > R\n}\n");
    for o in ["-O0", "-O2", "-O3"] {
        d.run(CC, &[o, "-c", "a.c", "-o", "a.obj"]);
        let l = d.raw(CC, &["a.obj", "a.cmd", "-Wl,-m,a.map", "-o", "a.out"]);
        let l = (l.status.success(), String::from_utf8_lossy(&l.stderr).into_owned());
        assert!(l.0 && l.1.contains("does not clear it"), "{}", l.1);
        assert_eq!(d.run(SIM, &["a.out"]), format!("{}\n", 200 + 500 + 21 + 12), "{o}");
        let map = std::fs::read_to_string(d.0.join("a.map")).unwrap();
        assert!(map.contains("(.const:_k5)") && !map.contains("_nobody") && map.contains(" __STACK_END\n"), "{map}");
        let row = |n: &str| map.lines().find(|l| l.starts_with(n)).unwrap().to_string();
        assert!(row(".bss.1").contains("UNINITIALIZED") && row(".far.1").contains("UNINITIALIZED") && !row(".const.1").contains("UNINITIALIZED"));
    }
}

/// Images without symbols: the code must be found again from the entry point and the vectors.
#[test]
fn disassemble_images() {
    let d = Dir::new("dis");
    d.file(
        "a.asm",
        r#"
        .global _c_int00, helper, irq
        .sect "vectors"
        .align 256
        .ivec _c_int00, USE_RETA
        .ivec irq
        .text
_c_int00: MOV #0x1234, T0
        CALL helper
        XCC T0 == #0
        B skip
        MOV #1, T1
        B _c_int00
        .word 0x6c6c, 0x0041, 0x0042    ; looks like the start of a CALL
        .byte 0x6c
helper: BCC skip, T0 == #0
        RPTBLOCAL last
        NOP
last:   ADD #1, T0
skip:   RET
unused: MOV #7, T2
        RET
irq:    RETI
"#,
    );
    d.file("a.cmd", "-e _c_int00\nMEMORY { V: o=0x100 l=0x100  P: o=0x10000 l=0x1000 }\nSECTIONS { vectors > V  .text > P }\n");
    d.run(AS, &["-o", "a.obj", "a.asm"]);
    d.run(LD, &["-o", "a.out", "a.obj", "a.cmd"]);
    for f in ["ihex", "srec", "boot-c5510", "boot-c5515", "binary"] {
        d.run(OBJCOPY, &["-O", f, "a.out", f]);
    }
    let body = |s: &str| s.lines().filter(|l| l.starts_with("  ")).map(|l| l.split(" ; ").next().unwrap().to_string()).collect::<Vec<_>>();
    let want = d.run(DIS, &["--flow", "--vectors", "0x100", "--range", "0x10000:0x11000", "ihex"]);
    for t in ["entry:  ; vector: 000100  ; jump: ", "MOV #0x1234, T0", "CALL sub_", "XCC T0 == #0", "0x6c, 0x6c, 0x00, 0x41", "sub_0100", "isr_0100", "RETI", "RPTBLOCAL loc_"] {
        assert!(want.contains(t), "{t}\n{want}");
    }
    assert!(!want.contains("MOV #7, T2"), "{want}");
    assert!(d.run(DIS, &["--vectors", "0x100", "ihex"]).contains("MOV #7, T2"));
    for f in ["srec", "boot-c5510"] {
        let s = d.run(DIS, &["--flow", "--vectors", "0x100", "--range", "0x10000:0x11000", f]);
        assert_eq!(body(&s), body(&want), "{f}");
    }
    let boot = d.run(DIS, &["--flow", "--vectors", "0x100", "boot-c5515"]);
    assert!(boot.contains("boot image (C5515), entry 0x010000") && boot.contains(".ivec entry") && boot.contains(".ivec isr_0100"), "{boot}");
    let bin = d.run(DIS, &["--flow", "--base", "0x100", "-e", "0x10000", "binary"]);
    assert!(bin.contains("loc_010000:  ; jump: ") && bin.contains("MOV #0x1234, T0"), "{bin}");
    // names
    d.file("names", &d.run(NM, &["a.out"]));
    let s = d.run(DIS, &["--flow", "--sym", "names", "binary", "--base", "0x100"]);
    assert!(s.contains("\nhelper:  ; call: ") && s.contains("CALL helper"), "{s}");
    let s = d.run(DIS, &["a.out"]);
    assert!(s.contains("\nhelper:  ; call: ") && s.contains(".ivec irq") && s.contains("\nirq:  ; vector: 000108"), "{s}");
    // a boot image inside a HEX file
    d.run(TI, &["hex55", "-boot", "-v5505", "-serial8", "-intel", "-o", "boot.hex", "a.out"]);
    let s = d.run(DIS, &["--flow", "--vectors", "0x100", "boot.hex"]);
    assert_eq!(body(&s), body(&boot));
    // object files and errors
    assert!(d.run(DIS, &["a.obj"]).contains("MOV #0x1234, T0"));
    assert!(d.fails(DIS, &["--flow", "binary"]).contains("needs a place to start"));
    assert!(d.fails(DIS, &["-e", "0x500000", "a.out"]).contains("nothing at 0x500000"));
    assert!(d.fails(DIS, &["-I", "boot-c5515", "binary"]).contains("not a complete"));
    let t = std::fs::read_to_string(d.0.join("ihex")).unwrap();
    d.file("bad", &t.replacen("76", "77", 1));
    assert!(d.fails(DIS, &["-I", "ihex", "bad"]).contains("checksum"));
}
