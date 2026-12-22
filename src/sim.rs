//! Instruction-set simulator for the C55x CPU.
//!
//! Functional, not cycle accurate: one packet (instruction or parallel pair) counts as one
//! cycle. Peripherals are not modelled; I/O space is plain storage.
use crate::coff::{self, Object};
use crate::isa::{isa, Decoded, Entry, Packet, Qual};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::rc::Rc;

// status bits as (register, mask)
const ACOV: [(usize, u16); 4] = [(0, 1 << 10), (0, 1 << 9), (0, 1 << 15), (0, 1 << 14)];
const TC1: (usize, u16) = (0, 1 << 13);
const TC2: (usize, u16) = (0, 1 << 12);
const CARRY: (usize, u16) = (0, 1 << 11);
const CPL: (usize, u16) = (1, 1 << 14);
const INTM: (usize, u16) = (1, 1 << 11);
const M40: (usize, u16) = (1, 1 << 10);
const SATD: (usize, u16) = (1, 1 << 9);
const SXMD: (usize, u16) = (1, 1 << 8);
const FRCT: (usize, u16) = (1, 1 << 6);
const DBGM: (usize, u16) = (2, 1 << 12);
const RDM: (usize, u16) = (2, 1 << 10);
const SATA: (usize, u16) = (3, 1 << 5);
const SMUL: (usize, u16) = (3, 1 << 1);

/// Architectural registers. `Copy`, because every packet reads the state from before it started.
#[derive(Clone, Copy, Debug)]
pub struct Regs {
    pub pc: u32,
    /// sign-extended 40-bit values
    pub ac: [i64; 4],
    pub t: [u16; 4],
    /// 23-bit XAR0-7
    pub ar: [u32; 8],
    pub cdp: u32,
    pub dp: u32,
    pub sp: u32,
    pub ssp: u32,
    pub pdp: u16,
    pub bk: [u16; 3],
    pub bsa: [u16; 5],
    pub trn: [u16; 2],
    pub brc: [u16; 2],
    pub brs1: u16,
    pub csr: u16,
    pub rptc: u16,
    pub rsa: [u32; 2],
    pub rea: [u32; 2],
    pub reta: u32,
    pub cfct: u8,
    /// number of active block-repeat levels
    pub level: u8,
    pub st: [u16; 4],
    pub ivp: [u16; 2],
    pub ier: [u16; 4],
}

impl Regs {
    fn b(&self, s: (usize, u16)) -> bool {
        self.st[s.0] & s.1 != 0
    }
    fn set(&mut self, s: (usize, u16), v: bool) {
        if v {
            self.st[s.0] |= s.1
        } else {
            self.st[s.0] &= !s.1
        }
    }
    /// 16-bit register read of a 4-bit register number
    fn lo(&self, i: u64) -> u16 {
        match i {
            0..=3 => self.ac[i as usize] as u16,
            4..=7 => self.t[i as usize - 4],
            _ => self.ar[i as usize & 7] as u16,
        }
    }
    /// Source operand of a D-unit operation: AC content or sign/zero-extended TAx
    fn wide(&self, i: u64) -> i64 {
        if i < 4 {
            self.ac[i as usize]
        } else {
            ext16(self.lo(i), self.b(SXMD))
        }
    }
    /// 23-bit register read (XAR/XSP/XSSP/XDP/XCDP or AC)
    fn xreg(&self, i: u64) -> u32 {
        match i {
            0..=3 => self.ac[i as usize] as u32 & 0x7f_ffff,
            4 => self.sp,
            5 => self.ssp,
            6 => self.dp,
            7 => self.cdp,
            _ => self.ar[i as usize & 7],
        }
    }
    fn set_xreg(&mut self, i: u64, v: u32) {
        let v = v & 0x7f_ffff;
        match i {
            0..=3 => self.ac[i as usize] = v as i64,
            4 => self.sp = v,
            5 => self.ssp = v,
            6 => self.dp = v,
            7 => self.cdp = v,
            _ => self.ar[i as usize & 7] = v,
        }
    }
    fn set_ta(&mut self, i: u64, v: u16) {
        match i {
            4..=7 => self.t[i as usize - 4] = v,
            _ => set16(&mut self.ar[i as usize & 7], v),
        }
    }
}

fn ext16(v: u16, signed: bool) -> i64 {
    if signed {
        v as i16 as i64
    } else {
        v as i64
    }
}
fn set16(r: &mut u32, v: u16) {
    *r = *r & 0x7f_0000 | v as u32;
}
fn wrap40(v: i128) -> i64 {
    ((v as i64) << 24) >> 24
}
fn sx(v: u64, bits: u32) -> i64 {
    ((v << (64 - bits)) as i64) >> (64 - bits)
}

#[derive(Clone, Copy, Debug)]
enum Ea {
    Mem(u32),
    Io(u16),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    Exit(i32),
    Limit,
    Error(String),
}

enum Next {
    Go(u32),
    Call(u32),
    Ret,
    Reti,
    Int(u8),
}

struct Op {
    p: Packet,
    /// an address-phase register update may be observed by the execute phase of the same packet
    early: bool,
    e: [&'static Entry; 2],
}

pub struct Sim {
    pub r: Regs,
    mem: Vec<u8>,
    pub io: HashMap<u16, u16>,
    cache: HashMap<u32, Rc<Op>>,
    code: (u32, u32),
    writes: Vec<(Ea, u16)>,
    next: Option<Next>,
    /// single repeat: remaining count, optional condition
    rpt: Option<(u16, Option<u8>)>,
    /// condition result for the next packet: (execute, address phase still runs)
    skip: Option<(bool, bool)>,
    /// registers seen by address generation (the state before the packet)
    ad: Regs,
    nowrite: bool,
    pub cycles: u64,
    pub symbols: HashMap<String, u32>,
    pub trace: bool,
    semihost: Option<u32>,
    /// lowest word of the stack, if known
    stack_low: Option<u32>,
    exit_at: Option<u32>,
    cio: Option<u32>,
    pub output: Vec<u8>,
    /// keep output in memory instead of writing it to stdout
    pub capture: bool,
    pub input: Option<Vec<u8>>,
    names: Vec<(u32, String)>,
    pub args: Vec<String>,
}

impl Default for Sim {
    fn default() -> Self {
        Self::new()
    }
}

impl Sim {
    pub fn new() -> Sim {
        let r = Regs {
            pc: 0,
            ac: [0; 4],
            t: [0; 4],
            ar: [0; 8],
            cdp: 0,
            dp: 0,
            sp: 0,
            ssp: 0,
            pdp: 0,
            bk: [0; 3],
            bsa: [0; 5],
            trn: [0; 2],
            brc: [0; 2],
            brs1: 0,
            csr: 0,
            rptc: 0,
            rsa: [0; 2],
            rea: [0; 2],
            reta: 0,
            cfct: 0,
            level: 0,
            st: [0; 4],
            ivp: [0xffff; 2],
            ier: [0; 4],
        };
        let mut s = Sim {
            r,
            mem: vec![0; 1 << 24],
            io: HashMap::new(),
            cache: HashMap::new(),
            code: (u32::MAX, 0),
            writes: vec![],
            next: None,
            rpt: None,
            skip: None,
            ad: r,
            nowrite: false,
            cycles: 0,
            symbols: HashMap::new(),
            trace: false,
            semihost: None,
            stack_low: None,
            exit_at: None,
            cio: None,
            output: vec![],
            capture: false,
            input: None,
            names: vec![],
            args: vec![],
        };
        s.reset();
        s
    }

    /// Register values after a CPU reset.
    fn reset(&mut self) {
        self.r.st = [0x3800, 0x2920, 0xf000, 0x1c02];
        self.r.ivp = [0xffff; 2];
        self.r.level = 0;
    }

    pub fn load(&mut self, o: &Object) -> Result<(), String> {
        for s in &o.sections {
            if s.flags & (coff::STYP_COPY | coff::STYP_NOLOAD) != 0 || s.page == 2 {
                continue;
            }
            if let Some(d) = &s.data {
                let a = s.paddr as usize;
                if a + d.len() > self.mem.len() {
                    return Err(format!("section {} lies outside the 16 MB address space", s.name));
                }
                self.mem[a..a + d.len()].copy_from_slice(d);
            }
        }
        for y in o.symbols.iter().filter(|y| matches!(y.class, coff::C_EXT | coff::C_LABEL) && y.sect != 0) {
            if y.class == coff::C_EXT {
                self.symbols.insert(y.name.clone(), y.value);
            }
            if y.sect > 0 && o.sections.get(y.sect as usize - 1).map_or(false, |s| s.is_text()) {
                self.names.push((y.value, y.name.clone()));
            }
        }
        self.names.sort();
        self.semihost = self.symbols.get("__c55_semihost").copied();
        self.stack_low = self.symbols.get("__stack").map(|a| a / 2);
        self.exit_at = self.symbols.get("C$$EXIT").copied();
        self.cio = self.symbols.get("C$$IO$$").copied();
        self.r.pc = o.entry;
        Ok(())
    }

    // ------------------------------------------------------------ memory

    /// Data word at a 23-bit word address, without side effects on registers.
    pub fn word(&self, a: u32) -> u16 {
        let i = (a as usize & 0x7f_ffff) * 2;
        (self.mem[i] as u16) << 8 | self.mem[i + 1] as u16
    }
    pub fn set_word(&mut self, a: u32, v: u16) {
        let i = (a & 0x7f_ffff) * 2;
        self.mem[i as usize] = (v >> 8) as u8;
        self.mem[i as usize + 1] = v as u8;
        if i + 1 >= self.code.0 && i < self.code.1 {
            self.cache.clear();
            self.code = (u32::MAX, 0);
        }
    }
    fn rd(&self, o: &Regs, a: Ea) -> u16 {
        match a {
            Ea::Mem(a) if a < 0x60 => mmr_read(o, a),
            Ea::Mem(a) => self.word(a),
            Ea::Io(a) => self.io.get(&a).copied().unwrap_or(0),
        }
    }
    fn wr(&mut self, a: Ea, v: u16) {
        if !self.nowrite {
            self.writes.push((a, v));
        }
    }
    /// 32-bit access: the first word is the more significant one, the second is at address ^ 1
    fn rd2(&self, o: &Regs, a: Ea) -> u32 {
        (self.rd(o, a) as u32) << 16 | self.rd(o, pair(a)) as u32
    }
    fn wr2(&mut self, a: Ea, v: u32) {
        self.wr(a, (v >> 16) as u16);
        self.wr(pair(a), v as u16);
    }

    // ------------------------------------------------------------ addressing

    fn circ(&self, o: &Regs, n: usize, q: Qual) -> Option<(u16, u16)> {
        let on = match q {
            Qual::Linear => false,
            Qual::Circular => true,
            _ => o.st[2] >> n & 1 == 1,
        };
        if !on {
            return None;
        }
        Some(match n {
            8 => (o.bk[2], o.bsa[4]),
            _ => (o.bk[n / 4], o.bsa[n / 2]),
        })
    }

    /// Low 16 bits of a pointer after adding `d`, honouring circular mode.
    fn bump(&self, o: &Regs, n: usize, q: Qual, v: u16, d: i32) -> u16 {
        match self.circ(o, n, q) {
            None => v.wrapping_add(d as u16),
            Some((bk, _)) => {
                let (bk, x) = (bk as i32, v as i32 + d);
                (if x >= bk && d >= 0 {
                    x - bk
                } else if x < 0 {
                    x + bk
                } else {
                    x
                }) as u16
            }
        }
    }
    fn eff(&self, o: &Regs, n: usize, q: Qual, v: u16) -> u32 {
        let x = if n == 8 { o.cdp } else { o.ar[n] };
        let lo = match self.circ(o, n, q) {
            None => v,
            Some((_, bsa)) => bsa.wrapping_add(v),
        };
        x & 0x7f_0000 | lo as u32
    }
    /// Pointer access: `pre` is added before the access without being written back (offset),
    /// `post` is written back after it.
    fn ptr(&mut self, o: &Regs, n: usize, q: Qual, offset: i32, pre: i32, post: i32) -> u32 {
        let v = if n == 8 { o.cdp } else { o.ar[n] } as u16;
        let v = self.bump(o, n, q, v, pre);
        let a = self.eff(o, n, q, self.bump(o, n, q, v, offset));
        if pre != 0 || post != 0 {
            let w = self.bump(o, n, q, v, post);
            if n == 8 {
                set16(&mut self.r.cdp, w)
            } else {
                set16(&mut self.r.ar[n], w)
            }
        }
        a
    }

    fn smem(&mut self, a: u8, ext: u32, q: Qual, dbl: bool) -> Ea {
        let o = &{ self.ad };
        let one = if dbl { 2 } else { 1 };
        let port = matches!(q, Qual::PortRead | Qual::PortWrite);
        let k = ext as u16 as i16 as i32;
        let (t0, t1) = (o.t[0] as i16 as i32, o.t[1] as i16 as i32);
        if a & 1 == 0 {
            let k = (a >> 1) as u32;
            return match q {
                Qual::Mmap => Ea::Mem(k),
                _ if port => Ea::Io(o.pdp << 7 | k as u16),
                _ => {
                    let b = if o.b(CPL) { o.sp } else { o.dp };
                    Ea::Mem(b & 0x7f_0000 | (b + k) & 0xffff)
                }
            };
        }
        let x = match a {
            0x11 => o.dp & 0x7f_0000 | ext & 0xffff,
            0x31 => ext & 0x7f_ffff,
            0x51 => return Ea::Io(ext as u16),
            0x71 => self.ptr(o, 8, q, 0, 0, 0),
            0x91 => self.ptr(o, 8, q, 0, 0, one),
            0xb1 => self.ptr(o, 8, q, 0, 0, -one),
            0xd1 => self.ptr(o, 8, q, k, 0, 0),
            0xf1 => self.ptr(o, 8, q, 0, k, 0),
            _ => {
                let n = a as usize >> 5;
                let arms = o.st[2] >> 15 & 1 == 1;
                match a & 0x1f {
                    0x01 => self.ptr(o, n, q, 0, 0, 0),
                    0x03 => self.ptr(o, n, q, 0, 0, one),
                    0x05 => self.ptr(o, n, q, 0, 0, -one),
                    0x07 => self.ptr(o, n, q, 0, 0, t0),
                    0x09 => self.ptr(o, n, q, 0, 0, -t0),
                    0x0b => self.ptr(o, n, q, t0, 0, 0),
                    0x0d => self.ptr(o, n, q, k, 0, 0),
                    0x0f => self.ptr(o, n, q, 0, k, 0),
                    m if arms => self.ptr(o, n, q, (m as i32 - 0x11) / 2, 0, 0),
                    0x13 => self.ptr(o, n, q, 0, 0, t1),
                    0x15 => self.ptr(o, n, q, 0, 0, -t1),
                    0x17 => self.ptr(o, n, q, t1, 0, 0),
                    0x19 => self.ptr(o, n, q, 0, one, 0),
                    0x1b => self.ptr(o, n, q, 0, -one, 0),
                    m => {
                        // bit-reversed update: carries propagate towards the LSB
                        let (v, d) = ((o.ar[n] as u16).reverse_bits(), o.t[0].reverse_bits());
                        let w = if m == 0x1d { v.wrapping_add(d) } else { v.wrapping_sub(d) };
                        let e = self.eff(o, n, q, o.ar[n] as u16);
                        set16(&mut self.r.ar[n], w.reverse_bits());
                        e
                    }
                }
            }
        };
        if port {
            Ea::Io(x as u16)
        } else {
            Ea::Mem(x)
        }
    }
    fn xmem(&mut self, x: u64, q: Qual, dbl: bool) -> Ea {
        let o = &{ self.ad };
        let n = x as usize >> 3;
        let one = if dbl { 2 } else { 1 };
        let (t0, t1) = (o.t[0] as i16 as i32, o.t[1] as i16 as i32);
        let (off, post) = match x & 7 {
            0 => (0, 0),
            1 => (0, one),
            2 => (0, -one),
            3 => (0, t0),
            4 => (0, t1),
            5 => (0, -t0),
            6 => (0, -t1),
            _ => (t0, 0),
        };
        Ea::Mem(self.ptr(o, n, q, off, 0, post))
    }
    fn cmem(&mut self, m: u64, q: Qual, dbl: bool) -> Ea {
        let o = &{ self.ad };
        let one = if dbl { 2 } else { 1 };
        let post = match m {
            0 => 0,
            1 => one,
            2 => -one,
            _ => o.t[0] as i16 as i32,
        };
        Ea::Mem(self.ptr(o, 8, q, 0, 0, post))
    }

    // ------------------------------------------------------------ arithmetic

    /// Store a D-unit result: overflow detection, saturation, 40-bit wrap.
    fn acc(&mut self, o: &Regs, d: u64, v: i128, m40: bool) {
        let v = self.ovf(o, d, v, m40);
        self.r.ac[d as usize] = v;
    }
    fn ovf(&mut self, o: &Regs, d: u64, v: i128, m40: bool) -> i64 {
        let n = if m40 { 39 } else { 31 };
        let (hi, lo) = ((1i128 << n) - 1, -(1i128 << n));
        if v > hi || v < lo {
            self.r.set(ACOV[d as usize], true);
            if o.b(SATD) {
                return if v > hi { hi as i64 } else { lo as i64 };
            }
        }
        wrap40(v)
    }
    fn addc(&mut self, o: &Regs, a: i128, b: i128, c: u64) {
        let n = if o.b(M40) { 40 } else { 32 };
        let m = (1u64 << n) - 1;
        self.r.set(CARRY, (a as u64 & m) + (b as u64 & m) + c > m);
    }
    fn subb(&mut self, o: &Regs, a: i128, b: i128, c: u64) {
        let n = if o.b(M40) { 40 } else { 32 };
        let m = (1u64 << n) - 1;
        self.r.set(CARRY, (a as u64 & m) >= (b as u64 & m) + c);
    }
    /// ACd = a + b
    fn add(&mut self, o: &Regs, d: u64, a: i128, b: i128) {
        self.addc(o, a, b, 0);
        self.acc(o, d, a + b, o.b(M40));
    }
    fn sub(&mut self, o: &Regs, d: u64, a: i128, b: i128) {
        self.subb(o, a, b, 0);
        self.acc(o, d, a - b, o.b(M40));
    }
    /// 16-bit A-unit result
    fn ta(&mut self, o: &Regs, d: u64, v: i32) {
        let v = if o.b(SATA) { v.clamp(-32768, 32767) } else { v };
        self.r.set_ta(d, v as u16);
    }
    /// dst = a +/- b with `a` a register and `b` a 16-bit operand already extended for the D unit
    fn alu(&mut self, o: &Regs, d: u64, a: u64, b: i64, neg: bool) {
        if d < 4 {
            let x = o.wide(a) as i128;
            if neg {
                self.sub(o, d, x, b as i128)
            } else {
                self.add(o, d, x, b as i128)
            }
        } else {
            let (x, y) = (o.lo(a) as i16 as i32, b as i16 as i32);
            let (ux, uy) = (x as u16 as u32, y as u16 as u32);
            self.r.set(CARRY, if neg { ux >= uy } else { ux + uy > 0xffff });
            self.ta(o, d, if neg { x - y } else { x + y });
        }
    }
    /// Shifter input: guard bits are replaced when M40 = 0
    fn shin(&self, o: &Regs, v: i64) -> i64 {
        if o.b(M40) {
            if o.b(SXMD) {
                v
            } else {
                v & 0xff_ffff_ffff
            }
        } else if o.b(SXMD) {
            v as i32 as i64
        } else {
            v as u32 as i64
        }
    }
    fn shift(v: i64, n: i32) -> i128 {
        if n >= 0 {
            (v as i128) << n
        } else {
            (v >> (-n).min(63)) as i128
        }
    }
    fn tshift(o: &Regs, t: u64) -> i32 {
        (o.t[t as usize] as i16 as i32).clamp(-32, 31)
    }
    fn rnd(&self, o: &Regs, v: i128) -> i128 {
        let up = if o.b(RDM) {
            let l = v & 0xffff;
            l > 0x8000 || l == 0x8000 && v >> 16 & 1 == 1
        } else {
            true
        };
        (if up { v + 0x8000 } else { v }) & !0xffff
    }
    /// 17x17-bit multiply with FRCT and SMUL handling
    fn mul(&self, o: &Regs, a: i64, b: i64) -> i128 {
        let p = (a * b) as i128;
        if o.b(FRCT) {
            if a == -32768 && b == -32768 && o.b(SMUL) && o.b(SATD) {
                return 0x7fff_ffff;
            }
            return p << 1;
        }
        p
    }
    fn mac(&mut self, o: &Regs, d: u64, v: i128, r: bool, m40: bool) {
        let v = if r { self.rnd(o, v) } else { v };
        self.acc(o, d, v, m40 || o.b(M40));
    }
    /// Dual 16-bit operation: sub-operations are (a op b) on 24-bit high and 16-bit low halves
    fn dual(&mut self, o: &Regs, d: u64, hi: (i64, i64, bool), lo: (i64, i64, bool)) {
        let h = if hi.2 { hi.0 - hi.1 } else { hi.0 + hi.1 };
        let l = if lo.2 { lo.0 - lo.1 } else { lo.0 + lo.1 };
        let (a, b) = (hi.0 as u16 as u32, hi.1 as u16 as u32);
        self.r.set(CARRY, if hi.2 { a >= b } else { a + b > 0xffff });
        let (mut h, mut l) = (h, l);
        for v in [&mut h, &mut l] {
            if *v > 32767 || *v < -32768 {
                self.r.set(ACOV[d as usize], true);
                if o.b(SATD) {
                    *v = (*v).clamp(-32768, 32767);
                }
            }
        }
        self.r.ac[d as usize] = wrap40((h as i128) << 16 | (l as u16) as i128);
    }

    fn cond(&self, o: &Regs, c: u64) -> bool {
        let tc = |i: u64| o.b(if i == 0 { TC1 } else { TC2 });
        match c {
            0..=0x5f => {
                let r = c & 15;
                let v = if r < 4 {
                    if o.b(M40) {
                        o.ac[r as usize]
                    } else {
                        o.ac[r as usize] as i32 as i64
                    }
                } else {
                    o.lo(r) as i16 as i64
                };
                match c >> 4 {
                    0 => v == 0,
                    1 => v != 0,
                    2 => v < 0,
                    3 => v <= 0,
                    4 => v > 0,
                    _ => v >= 0,
                }
            }
            0x60..=0x63 => o.b(ACOV[c as usize & 3]),
            0x70..=0x73 => !o.b(ACOV[c as usize & 3]),
            0x64 | 0x65 => tc(c & 1),
            0x74 | 0x75 => !tc(c & 1),
            0x66 => o.b(CARRY),
            0x76 => !o.b(CARRY),
            0x68..=0x6b | 0x78..=0x7f => {
                let (a, b) = (tc(0) ^ (c & 2 != 0), tc(1) ^ (c & 1 != 0));
                if c < 0x70 {
                    a && b
                } else if c < 0x7c {
                    a || b
                } else {
                    a ^ b
                }
            }
            _ => false,
        }
    }

    fn cmp(o: &Regs, s: u64, d: u64, op: u64, uns: bool) -> bool {
        let (a, b) = if s < 4 && d < 4 {
            let f = |i: u64| {
                let v = o.ac[i as usize];
                match (o.b(M40), uns) {
                    (true, false) => v,
                    (true, true) => v & 0xff_ffff_ffff,
                    (false, false) => v as i32 as i64,
                    (false, true) => v as u32 as i64,
                }
            };
            (f(s), f(d))
        } else {
            (ext16(o.lo(s), !uns), ext16(o.lo(d), !uns))
        };
        match op {
            0 => a == b,
            1 => a < b,
            2 => a >= b,
            _ => a != b,
        }
    }

    fn push(&mut self, o: &Regs, k: u32, v: u16) {
        // k: words already below the old SP
        let a = o.sp & 0x7f_0000 | o.sp.wrapping_sub(k) & 0xffff;
        self.wr(Ea::Mem(a), v);
        set16(&mut self.r.sp, a as u16);
    }
    fn popw(&mut self, o: &Regs, k: u32) -> u16 {
        let a = o.sp & 0x7f_0000 | o.sp.wrapping_add(k) & 0xffff;
        set16(&mut self.r.sp, (a as u16).wrapping_add(1));
        self.rd(o, Ea::Mem(a))
    }
    fn set_low(&mut self, o: &Regs, d: u64, v: u16) {
        if d < 4 {
            self.r.ac[d as usize] = o.ac[d as usize] & !0xffff | v as i64
        } else {
            self.r.set_ta(d, v)
        }
    }
    fn put(&mut self, d: u64, v: i64) {
        if d < 4 {
            self.r.ac[d as usize] = v
        } else {
            self.r.set_ta(d, v as u16)
        }
    }

    /// CPU registers selected by the 4-bit code of `MOV Smem, reg` / `MOV reg, Smem`
    fn special_set(&mut self, code: u64, v: u16) {
        let r = &mut self.r;
        match code {
            0 => set16(&mut r.dp, v),
            1 => set16(&mut r.cdp, v),
            2..=6 => r.bsa[code as usize - 2] = v,
            7 => set16(&mut r.sp, v),
            8 => set16(&mut r.ssp, v),
            9..=11 => r.bk[code as usize - 9] = v,
            12 => r.dp = r.dp & 0xffff | (v as u32 & 0x7f) << 16,
            13 | 14 => {} // MDP05, MDP67
            _ => r.pdp = v & 0x1ff,
        }
    }
    fn special_get(o: &Regs, code: u64) -> u16 {
        match code {
            0 => o.dp as u16,
            1 => o.cdp as u16,
            2..=6 => o.bsa[code as usize - 2],
            7 => o.sp as u16,
            8 => o.ssp as u16,
            9..=11 => o.bk[code as usize - 9],
            12 => (o.dp >> 16) as u16,
            13 | 14 => 0,
            _ => o.pdp,
        }
    }

    // ------------------------------------------------------------ execution

    fn exec(&mut self, o: &Regs, d: &Decoded, e: &'static Entry, end: u32) -> Result<(), String> {
        let w = d.word;
        let g = |f: u8| e.get(w, f);
        let q = d.qual;
        let sxmd = o.b(SXMD);
        let m40 = o.b(M40);
        let rel = |n: u32| end.wrapping_add(sx(g(b'L'), n) as u32) & 0xff_ffff;
        let op = e.first_byte;
        let ac = |f: u8| o.ac[e.get(w, f) as usize];
        let hi17 = |v: i64| (v << 31) >> 47;
        // last byte carries the sub-operation in most formats
        let lb = w as u8;
        match op {
            0x00 => {
                self.r.rptc = g(b'k') as u16;
                self.rpt = Some((g(b'k') as u16, Some(g(b'c') as u8)));
            }
            0x02 => {
                if self.cond(o, g(b'c')) {
                    self.next = Some(Next::Ret)
                }
            }
            0x04 => {
                if self.cond(o, g(b'c')) {
                    self.next = Some(Next::Go(rel(8)))
                }
            }
            0x06 => self.next = Some(Next::Go(rel(16))),
            0x08 => self.next = Some(Next::Call(rel(16))),
            0x0c | 0x4c => {
                self.r.rptc = g(b'k') as u16;
                self.rpt = Some((g(b'k') as u16, None));
            }
            0x0e | 0x4a if e.has_field(b'l') => {
                let l = o.level as usize;
                if l >= 2 {
                    return Err("more than two nested block repeats".into());
                }
                self.r.rsa[l] = end;
                self.r.rea[l] = end + g(b'l') as u32;
                if l == 1 {
                    self.r.brc[1] = o.brs1;
                }
                self.r.level = o.level + 1;
            }
            0x4a => self.next = Some(Next::Go(rel(7))),
            0x10 => {
                let dd = g(b'd');
                let v = ac(b's');
                let n = sx(g(b'w'), 6) as i32;
                match lb_sub(w) {
                    k @ 0..=2 => {
                        // unsigned shift of the source, independent of SXMD
                        let v = if m40 { v & 0xff_ffff_ffff } else { v as u32 as i64 };
                        let x = wrap40(Self::shift(v, n));
                        let x = if m40 { x } else { x as u32 as i64 };
                        let a = ac(b'd');
                        self.r.ac[dd as usize] = match k {
                            0 => a & x,
                            1 => a | x,
                            _ => a ^ x,
                        };
                    }
                    3 => self.add(o, dd, ac(b'd') as i128, Self::shift(self.shin(o, v), n)),
                    4 => self.sub(o, dd, ac(b'd') as i128, Self::shift(self.shin(o, v), n)),
                    5 => self.acc(o, dd, Self::shift(self.shin(o, v), n), m40),
                    6 => self.sftsc(o, dd, v, n),
                    7 => self.sftl(o, dd, v, n),
                    8 => self.r.t[g(b't') as usize] = exponent(v) as u16,
                    9 => {
                        let x = exponent(v);
                        self.r.t[g(b't') as usize] = if v == 0 { 0x8000 } else { (-x) as u16 };
                        self.r.ac[dd as usize] = wrap40(Self::shift(v, x));
                    }
                    10 => {
                        let c = (v & ac(b'a') & 0xff_ffff_ffff).count_ones();
                        self.r.t[g(b't') as usize] = c as u16;
                        self.r.set(if g(b'z') == 0 { TC1 } else { TC2 }, c & 1 == 1);
                    }
                    k @ (12 | 14) => {
                        // dual 16-bit search
                        let (x, y) = (v, ac(b'a'));
                        self.dual(o, g(b'e'), (y >> 16, x >> 16, true), (y as i16 as i64, x as i16 as i64, true));
                        let (xh, yh) = ((x >> 16) as i16, (y >> 16) as i16);
                        let (xl, yl) = (x as i16, y as i16);
                        let (th, tl) = if k == 12 { (xh > yh, xl > yl) } else { (xh < yh, xl < yl) };
                        self.r.trn[0] = o.trn[0] >> 1 | if th { 0 } else { 0x8000 };
                        self.r.trn[1] = o.trn[1] >> 1 | if tl { 0 } else { 0x8000 };
                        let h = if th { x } else { y } & !0xffff;
                        let l = if tl { x } else { y } & 0xffff;
                        self.r.ac[dd as usize] = h | l;
                    }
                    k => {
                        let y = ac(b'a');
                        self.sub(o, g(b'e'), y as i128, v as i128);
                        let f = |v: i64| if m40 { v } else { v as i32 as i64 };
                        let t = if k == 13 { f(v) > f(y) } else { f(v) < f(y) };
                        let n = g(b'r') as usize;
                        self.r.trn[n] = o.trn[n] >> 1 | if t { 0 } else { 0x8000 };
                        self.r.ac[dd as usize] = if t { v } else { y };
                    }
                }
            }
            0x12 => {
                let (s, dd) = (g(b's'), g(b'd'));
                let kind = w >> 8 & 3;
                if kind == 3 {
                    let bi = o.b(if g(b'i') == 0 { CARRY } else { TC2 }) as i64;
                    let bo = if g(b'o') == 0 { CARRY } else { TC2 };
                    let left = w >> 3 & 1 == 0;
                    if dd < 4 {
                        let v = if s < 4 { o.ac[s as usize] } else { o.lo(s) as i64 };
                        let n = if m40 { 39 } else { 31 };
                        let v = v & ((1i64 << (n + 1)) - 1);
                        let (x, out) = if left { (v << 1 | bi, v >> n & 1) } else { (v >> 1 | bi << n, v & 1) };
                        let x = if m40 { x } else { x as u32 as i64 };
                        self.r.ac[dd as usize] = wrap40(x as i128);
                        self.r.set(bo, out == 1);
                    } else {
                        let v = o.lo(s);
                        let (x, out) = if left { (v << 1 | bi as u16, v >> 15) } else { (v >> 1 | (bi as u16) << 15, v & 1) };
                        self.r.set_ta(dd, x);
                        self.r.set(bo, out == 1);
                    }
                    return Ok(());
                }
                let c = Self::cmp(o, s, dd, g(b'c'), g(b'u') == 1);
                let neg = w >> 3 & 1 == 1;
                let y = o.b(if g(b'y') == 0 { TC1 } else { TC2 }) ^ neg;
                let v = match kind {
                    0 => c,
                    1 => c && y,
                    _ => c || y,
                };
                self.r.set(if g(b't') == 0 { TC1 } else { TC2 }, v);
            }
            0x14 => {
                let dd = g(b'd');
                let imm = w >> 2 & 1 == 1;
                let x = e.has_field(b'X') && g(b'X') == 1;
                if x && !imm {
                    let (a, b) = (o.xreg(g(b's')), o.xreg(dd));
                    let v = match w & 3 {
                        0 => b.wrapping_add(a),
                        1 => a,
                        _ => b.wrapping_sub(a),
                    };
                    self.r.set_xreg(dd, v);
                    return Ok(());
                }
                let v = if imm { g(b'k') as u16 } else { o.lo(g(b's')) };
                let k = match w & 3 {
                    0 => v as i16 as i32,
                    1 => {
                        self.r.set_ta(dd, v);
                        return Ok(());
                    }
                    _ => -(v as i16 as i32),
                };
                if dd >= 8 {
                    let n = dd as usize - 8;
                    let x = self.bump(o, n, q, o.ar[n] as u16, k);
                    set16(&mut self.r.ar[n], x);
                } else {
                    self.r.set_ta(dd, o.lo(dd).wrapping_add(k as u16));
                }
            }
            0x16 => {
                let k = g(b'k') as u16;
                match lb & 15 {
                    0 => self.r.dp = o.dp & 0xffff | (k as u32 & 0x7f) << 16,
                    1 | 2 => {} // MDP05/MDP67: no effect on later CPUs
                    3 => self.r.pdp = k & 0x1ff,
                    n @ 4..=6 => self.r.bk[n as usize - 4] = k,
                    8 => self.r.csr = k,
                    9 => self.r.brc[0] = k,
                    _ => {
                        self.r.brc[1] = k;
                        self.r.brs1 = k;
                    }
                }
            }
            0x18 | 0x1a | 0x1c | 0x7d | 0x7e | 0x7f => {
                let k = g(b'k') as i64;
                let kind = if op < 0x20 { (op - 0x18) / 2 } else { op - 0x7d };
                self.logic(o, g(b'd'), g(b's'), k, kind);
            }
            0x1e | 0x79 => {
                let k = sx(g(b'k'), if op == 0x1e { 8 } else { 16 });
                if w & 2 == 0 {
                    let p = self.mul(o, hi17(ac(b's')), k);
                    self.mac(o, g(b'd'), p, g(b'R') == 1, false);
                } else {
                    let p = self.mul(o, o.t[g(b't') as usize] as i16 as i64, k);
                    self.mac(o, g(b'd'), ac(b's') as i128 + p, g(b'R') == 1, false);
                }
            }
            0x20 => {}
            0x22 => {
                let (s, dd) = (g(b's'), g(b'd'));
                if dd < 4 {
                    let v = o.wide(s) as i128;
                    self.acc(o, dd, v, m40)
                } else {
                    self.r.set_ta(dd, o.lo(s))
                }
            }
            0x24 | 0x26 => {
                let (s, dd) = (g(b's'), g(b'd'));
                let b = if dd < 4 { o.wide(s) } else { o.lo(s) as i64 };
                self.alu(o, dd, dd, b, op == 0x26);
            }
            0x28 | 0x2a | 0x2c => {
                let s = g(b's');
                let v = if s < 4 { o.ac[s as usize] } else { o.lo(s) as i64 };
                self.logic(o, g(b'd'), g(b'd'), v, (op - 0x28) / 2);
            }
            0x2e | 0x30 => {
                let (s, dd) = (g(b's'), g(b'd'));
                let max = op == 0x2e;
                if dd < 4 {
                    let f = |v: i64| if m40 { v } else { v as i32 as i64 };
                    let (a, b) = (o.wide(s), o.ac[dd as usize]);
                    let take = if max { f(a) > f(b) } else { f(a) < f(b) };
                    self.r.set(CARRY, !take);
                    if take {
                        self.r.ac[dd as usize] = a;
                    }
                } else {
                    let (a, b) = (o.lo(s) as i16, o.lo(dd) as i16);
                    let take = if max { a > b } else { a < b };
                    self.r.set(CARRY, !take);
                    if take {
                        self.r.set_ta(dd, a as u16);
                    }
                }
            }
            0x32 | 0x34 => {
                let (s, dd) = (g(b's'), g(b'd'));
                if dd < 4 {
                    let v = o.wide(s);
                    let neg = op == 0x34 || if m40 { v < 0 } else { v >> 31 & 1 == 1 };
                    let x = if neg { -(v as i128) } else { v as i128 };
                    self.acc(o, dd, x, m40);
                    let m = if m40 { 0xff_ffff_ffff } else { 0xffff_ffff };
                    self.r.set(CARRY, x as i64 & m == 0);
                } else {
                    let v = o.lo(s) as i16 as i32;
                    self.ta(o, dd, if op == 0x34 || v < 0 { -v } else { v });
                }
            }
            0x36 => {
                let (s, dd) = (g(b's'), g(b'd'));
                if dd < 4 {
                    self.r.ac[dd as usize] = !o.wide(s)
                } else {
                    self.r.set_ta(dd, !o.lo(s))
                }
            }
            0x38 => {
                self.push(o, 1, o.lo(g(b'd')));
                self.push(o, 2, o.lo(g(b's')));
            }
            0x3a => {
                let (a, b) = (self.popw(o, 0), self.popw(o, 1));
                self.set_low(o, g(b's'), a);
                self.set_low(o, g(b'd'), b);
            }
            0x3c => self.put(g(b'd'), g(b'k') as i64),
            0x3e => {
                let v = -(g(b'k') as i64);
                self.put(g(b'd'), if sxmd { v } else { v & 0xffff });
            }
            0x40 | 0x42 => self.alu(o, g(b'd'), g(b'd'), g(b'k') as i64, op == 0x42),
            0x44 => {
                let dd = g(b'd');
                match lb >> 4 {
                    0..=3 => {
                        let v = (ac(b's') >> 16) as u16;
                        if dd < 4 {
                            self.r.ac[dd as usize] = ext16(v, sxmd)
                        } else {
                            self.r.set_ta(dd, v)
                        }
                    }
                    k @ 4..=7 => {
                        let n = if k & 1 == 0 { -1 } else { 1 };
                        if dd < 4 {
                            self.acc(o, dd, Self::shift(self.shin(o, o.ac[dd as usize]), n), m40)
                        } else {
                            let v = o.lo(dd) as i16 as i32;
                            self.ta(o, dd, if n < 0 { v >> 1 } else { v << 1 })
                        }
                    }
                    k => {
                        let v = match k {
                            8 => o.sp as u16,
                            9 => o.ssp as u16,
                            10 => o.cdp as u16,
                            12 => o.brc[0],
                            13 => o.brc[1],
                            _ => o.rptc,
                        };
                        self.put(dd, if dd < 4 { ext16(v, sxmd) } else { v as i64 });
                    }
                }
            }
            0x46 => {
                let n = lb >> 1 & 3;
                self.r.set((n as usize, 1 << g(b'k')), lb & 1 == 1);
            }
            0x48 => match lb & 7 {
                0..=3 => {
                    self.r.rptc = o.csr;
                    self.rpt = Some((o.csr, None));
                    self.r.csr = match lb & 7 {
                        0 => o.csr,
                        1 => o.csr.wrapping_add(o.lo(g(b's'))),
                        2 => o.csr.wrapping_add(g(b'k') as u16),
                        _ => o.csr.wrapping_sub(g(b'k') as u16),
                    };
                }
                4 => self.next = Some(Next::Ret),
                _ => self.next = Some(Next::Reti),
            },
            0x4e => {
                let v = (o.sp as u16).wrapping_add(sx(g(b'k'), 8) as u16);
                set16(&mut self.r.sp, v);
            }
            0x50 => {
                let dd = g(b'd');
                match lb & 7 {
                    k @ (0 | 1) => {
                        let n = if k == 0 { 1 } else { -1 };
                        if dd < 4 {
                            self.sftl(o, dd, o.ac[dd as usize], n)
                        } else {
                            let v = o.lo(dd);
                            self.r.set(CARRY, if n > 0 { v >> 15 } else { v & 1 } == 1);
                            self.r.set_ta(dd, if n > 0 { v << 1 } else { v >> 1 });
                        }
                    }
                    2 => {
                        let v = self.popw(o, 0);
                        self.set_low(o, dd, v);
                    }
                    3 => {
                        let v = (self.popw(o, 0) as i64) << 16 | self.popw(o, 1) as i64;
                        self.r.ac[dd as usize] = o.ac[dd as usize] & !0xffff_ffff | v;
                    }
                    6 => self.push(o, 1, o.lo(g(b's'))),
                    7 => {
                        let v = ac(b's');
                        self.push(o, 1, v as u16);
                        self.push(o, 2, (v >> 16) as u16);
                    }
                    4 => {
                        let l = self.popw(o, 0) as u32;
                        let h = self.rd(o, Ea::Mem(o.ssp)) as u32;
                        set16(&mut self.r.ssp, (o.ssp as u16).wrapping_add(1));
                        if dd < 4 {
                            self.r.ac[dd as usize] = o.ac[dd as usize] & !0xffff_ffff | (h << 16 | l) as i64;
                        } else {
                            self.r.set_xreg(dd, h << 16 | l)
                        }
                    }
                    _ => {
                        let s = g(b's');
                        let v = if s < 4 { o.ac[s as usize] as u32 } else { o.xreg(s) };
                        self.push(o, 1, v as u16);
                        let a = o.ssp & 0x7f_0000 | o.ssp.wrapping_sub(1) & 0xffff;
                        self.wr(Ea::Mem(a), (v >> 16) as u16);
                        self.r.ssp = a;
                    }
                }
            }
            0x52 => {
                let v = o.lo(g(b's'));
                match lb & 15 {
                    0..=3 => self.acc(o, g(b'd'), (ext16(v, sxmd) as i128) << 16, m40),
                    8 => set16(&mut self.r.sp, v),
                    9 => set16(&mut self.r.ssp, v),
                    10 => set16(&mut self.r.cdp, v),
                    12 => self.r.csr = v,
                    13 => {
                        self.r.brc[1] = v;
                        self.r.brs1 = v;
                    }
                    _ => self.r.brc[0] = v,
                }
            }
            0x54 => {
                let (dd, r) = (g(b'd'), g(b'R') == 1);
                let (s, a) = (ac(b's'), ac(b'd') as i128);
                let h = hi17(s);
                match lb >> 1 & 7 {
                    0 => {
                        let p = self.mul(o, h, if s >> 32 & 1 == 1 { -1 } else { 1 });
                        self.mac(o, dd, a + p, r, false)
                    }
                    1 => {
                        let p = self.mul(o, h, h);
                        self.mac(o, dd, a + p, r, false)
                    }
                    2 => {
                        let p = self.mul(o, h, h);
                        self.mac(o, dd, a - p, r, false)
                    }
                    3 => {
                        let p = self.mul(o, h, hi17(ac(b'd')));
                        self.mac(o, dd, p, r, false)
                    }
                    4 => {
                        let p = self.mul(o, h, h);
                        self.mac(o, dd, p, r, false)
                    }
                    5 => self.mac(o, dd, s as i128, true, false),
                    _ => {
                        let v = if r { self.rnd(o, s as i128) } else { s as i128 };
                        let c = v.clamp(-0x8000_0000, 0x7fff_ffff);
                        if c != v {
                            self.r.set(ACOV[dd as usize], true);
                        }
                        self.r.ac[dd as usize] = if c != v && r { (c & !0xffff) as i64 } else { c as i64 };
                    }
                }
            }
            0x56 | 0x58 => {
                let (dd, r) = (g(b'd'), g(b'R') == 1);
                let t = o.t[g(b't') as usize] as i16 as i64;
                match (op, lb >> 1 & 1) {
                    (0x56, 0) => {
                        let p = self.mul(o, hi17(ac(b's')), t);
                        self.mac(o, dd, ac(b'd') as i128 + p, r, false)
                    }
                    (0x56, _) => {
                        let p = self.mul(o, hi17(ac(b's')), t);
                        self.mac(o, dd, ac(b'd') as i128 - p, r, false)
                    }
                    (_, 0) => {
                        let p = self.mul(o, hi17(ac(b's')), t);
                        self.mac(o, dd, p, r, false)
                    }
                    _ => {
                        let p = self.mul(o, hi17(ac(b'd')), t);
                        self.mac(o, dd, ac(b's') as i128 + p, r, false)
                    }
                }
            }
            0x5a => {
                let dd = g(b'd');
                match lb & 3 {
                    k @ (0 | 1) => {
                        let v = Self::shift(self.shin(o, ac(b's')), Self::tshift(o, g(b't')));
                        if k == 0 {
                            self.add(o, dd, ac(b'd') as i128, v)
                        } else {
                            self.sub(o, dd, ac(b'd') as i128, v)
                        }
                    }
                    _ => {
                        let v = ac(b'd');
                        let two = (v >> 31 ^ v >> 30) & 1 == 0;
                        let tc = if g(b'z') == 0 { TC1 } else { TC2 };
                        if v != 0 && two {
                            self.r.ac[dd as usize] = ((v << 1) as i32) as i64;
                            self.r.set(tc, false);
                        } else {
                            self.r.set(tc, true);
                        }
                    }
                }
            }
            0x5c => {
                let (dd, v, n) = (g(b'd'), ac(b's'), Self::tshift(o, g(b't')));
                match lb & 3 {
                    0 => self.sftl(o, dd, v, n),
                    1 => self.acc(o, dd, Self::shift(self.shin(o, v), n), m40),
                    _ => self.sftsc(o, dd, v, n),
                }
            }
            0x5e => self.swap(o, lb),
            0x60..=0x67 => {
                if self.cond(o, g(b'c')) {
                    self.next = Some(Next::Go(end + g(b'l') as u32))
                }
            }
            0x68 => {
                if self.cond(o, g(b'c')) {
                    self.next = Some(Next::Go(g(b'P') as u32))
                }
            }
            0x69 => {
                if self.cond(o, g(b'c')) {
                    self.next = Some(Next::Call(g(b'P') as u32))
                }
            }
            0x6a => self.next = Some(Next::Go(g(b'P') as u32)),
            0x6c => self.next = Some(Next::Call(g(b'P') as u32)),
            0x6d => {
                if self.cond(o, g(b'c')) {
                    self.next = Some(Next::Go(rel(16)))
                }
            }
            0x6e => {
                if self.cond(o, g(b'c')) {
                    self.next = Some(Next::Call(rel(16)))
                }
            }
            0x6f => {
                let (s, u) = (g(b's'), g(b'u') == 1);
                let k = if u { g(b'k') as i64 } else { sx(g(b'k'), 8) };
                let v = if s < 4 {
                    match (m40, u) {
                        (true, false) => o.ac[s as usize],
                        (true, true) => o.ac[s as usize] & 0xff_ffff_ffff,
                        (false, false) => o.ac[s as usize] as i32 as i64,
                        (false, true) => o.ac[s as usize] as u32 as i64,
                    }
                } else {
                    ext16(o.lo(s), !u)
                };
                if match g(b'c') {
                    0 => v == k,
                    1 => v < k,
                    2 => v >= k,
                    _ => v != k,
                } {
                    self.next = Some(Next::Go(rel(8)))
                }
            }
            0x70..=0x75 | 0x7a => {
                let k = g(b'k') as u16;
                let (kind, n) = if op == 0x7a { (lb >> 1 & 7, 16) } else { (op - 0x70, g(b'w') as i32) };
                let dd = g(b'd');
                match kind {
                    0 => self.add(o, dd, ac(b's') as i128, (ext16(k, sxmd) as i128) << n),
                    1 => self.sub(o, dd, ac(b's') as i128, (ext16(k, sxmd) as i128) << n),
                    2..=4 => {
                        let x = (k as i64) << n;
                        let a = ac(b's');
                        self.r.ac[dd as usize] = match kind {
                            2 => a & x,
                            3 => a | x,
                            _ => a ^ x,
                        };
                    }
                    5 => self.acc(o, dd, (ext16(k, sxmd) as i128) << n, m40),
                    _ => return Err("IDLE: the CPU would stop here and wait for an interrupt".into()),
                }
            }
            0x76 => {
                let (k, dd) = (g(b'k') as u16, g(b'd'));
                match lb >> 2 & 3 {
                    2 => self.put(dd, if dd < 4 { ext16(k, sxmd) } else { k as i64 }),
                    kind => {
                        let src = ac(b's') as u16;
                        let (mut v, mut j) = (0u16, 0);
                        for i in 0..16 {
                            if k >> i & 1 == 1 {
                                v |= if kind == 0 { (src >> i & 1) << j } else { (src >> j & 1) << i };
                                j += 1;
                            }
                        }
                        self.put(dd, v as i64);
                    }
                }
            }
            0x77 => self.r.set_ta(g(b'd'), g(b'k') as u16),
            0x78 => {
                let k = g(b'k') as u16;
                match lb >> 1 & 15 {
                    0 => set16(&mut self.r.dp, k),
                    1 => set16(&mut self.r.ssp, k),
                    2 => set16(&mut self.r.cdp, k),
                    n @ 3..=7 => self.r.bsa[n as usize - 3] = k,
                    _ => set16(&mut self.r.sp, k),
                }
            }
            0x7b | 0x7c => {
                let (k, dd) = (g(b'k') as u16, g(b'd'));
                let v = if dd < 4 { ext16(k, sxmd) } else { k as i64 };
                self.alu(o, dd, g(b's'), v, op == 0x7c);
            }
            0x80..=0x87 => return self.xy(o, d, e),
            0x90 => {
                let (s, dd) = (g(b's'), g(b'd'));
                if s < 4 && dd < 4 {
                    self.acc(o, dd, o.ac[s as usize] as i128, m40)
                } else {
                    self.r.set_xreg(dd, o.xreg(s))
                }
            }
            0x91 => self.next = Some(Next::Go(ac(b's') as u32 & 0xff_ffff)),
            0x92 => self.next = Some(Next::Call(ac(b's') as u32 & 0xff_ffff)),
            0x94 => {
                self.reset();
            }
            0x95 => self.next = Some(Next::Int(g(b'k') as u8 | if e.name == "INTR" { 0x80 } else { 0 })),
            0x96 | 0x9e | 0x9f => {
                // handled by `step_packet`
            }
            _ => return self.memop(o, d, e, end),
        }
        Ok(())
    }

    fn logic(&mut self, o: &Regs, d: u64, s: u64, k: i64, kind: u8) {
        if d < 4 {
            let a = if s < 4 { o.ac[s as usize] } else { o.lo(s) as i64 };
            self.r.ac[d as usize] = match kind {
                0 => a & k,
                1 => a | k,
                _ => a ^ k,
            };
        } else {
            let (a, k) = (o.lo(s), k as u16);
            self.r.set_ta(
                d,
                match kind {
                    0 => a & k,
                    1 => a | k,
                    _ => a ^ k,
                },
            );
        }
    }

    fn sftl(&mut self, o: &Regs, d: u64, v: i64, n: i32) {
        let bits = if o.b(M40) { 40 } else { 32 };
        let u = v as u64 & ((1u64 << bits) - 1);
        let (x, c) = match n {
            0 => (u, 0),
            n if n > 0 => ((u as u128) << n, (u as u128) >> (bits - n) & 1).into_u64(bits),
            n => (u.checked_shr(-n as u32).unwrap_or(0), u.checked_shr(-n as u32 - 1).unwrap_or(0) & 1),
        };
        self.r.ac[d as usize] = wrap40(x as i128);
        self.r.set(CARRY, c == 1);
    }
    fn sftsc(&mut self, o: &Regs, d: u64, v: i64, n: i32) {
        let bits = if o.b(M40) { 40 } else { 32 };
        let x = self.shin(o, v);
        let c = match n {
            0 => 0,
            n if n > 0 => (x as i128) >> (bits - n) & 1,
            n => (x >> (-n - 1)) as i128 & 1,
        };
        self.acc(o, d, Self::shift(x, n), o.b(M40));
        self.r.set(CARRY, c == 1);
    }

    fn swap(&mut self, o: &Regs, k: u8) {
        let mut sw = |a: u64, b: u64| {
            for (x, y) in [(a, b), (b, a)] {
                if x < 4 {
                    self.r.ac[x as usize] = o.ac[y as usize]
                } else {
                    self.r.set_ta(x, o.lo(y))
                }
            }
        };
        match k {
            0 | 1 => sw(k as u64, k as u64 + 2),
            4 | 5 => sw(k as u64, k as u64 + 2),
            8 | 9 => sw(k as u64, k as u64 + 2),
            0x0c..=0x0f => sw(k as u64, k as u64 - 8),
            0x10 => {
                sw(0, 2);
                sw(1, 3)
            }
            0x14 => {
                sw(4, 6);
                sw(5, 7)
            }
            0x18 => {
                sw(8, 10);
                sw(9, 11)
            }
            0x1c => {
                sw(12, 4);
                sw(13, 5)
            }
            0x1e => {
                sw(14, 6);
                sw(15, 7)
            }
            0x2c => {
                for i in 0..4 {
                    sw(12 + i, 4 + i)
                }
            }
            0x38 => sw(8, 9),
            _ => {} // NOP_16
        }
    }

    /// Dual-memory instructions, opcodes 80-87.
    fn xy(&mut self, o: &Regs, d: &Decoded, e: &'static Entry) -> Result<(), String> {
        let w = d.word;
        let g = |f: u8| e.get(w, f);
        let q = d.qual;
        let op = e.first_byte;
        let sxmd = o.b(SXMD);
        let m40 = o.b(M40);
        let dbl = op == 0x80 && g(b'X') < 64 && e.text.starts_with("MOV dbl");
        let ex = self.xmem(g(b'X'), q, dbl);
        let save = self.r;
        let ey = self.xmem(g(b'Y'), q, dbl);
        // both pointers may be the same register: apply the updates one after the other
        if g(b'X') >> 3 == g(b'Y') >> 3 {
            let n = g(b'X') as usize >> 3;
            let dx = (save.ar[n] as u16).wrapping_sub(o.ar[n] as u16);
            let y = self.r.ar[n] as u16;
            if y == o.ar[n] as u16 || dx != 0 {
                set16(&mut self.r.ar[n], y.wrapping_add(dx));
            }
        }
        let port = |a: Ea, on: bool| if let (Ea::Mem(a), true) = (a, on) { Ea::Io(a as u16) } else { a };
        if op == 0x80 {
            let (ex, ey) = (port(ex, q == Qual::PortRead), port(ey, q == Qual::PortWrite));
            match w >> 2 & 3 {
                0 => {
                    let v = self.rd2(o, ex);
                    self.wr2(ey, v)
                }
                1 => {
                    let v = self.rd(o, ex);
                    self.wr(ey, v)
                }
                _ => {
                    let v = o.ac[g(b's') as usize];
                    self.wr(ex, v as u16);
                    self.wr(ey, (v >> 16) as u16);
                }
            }
            return Ok(());
        }
        let ac = |f: u8| o.ac[e.get(w, f) as usize];
        let hi17 = |v: i64| (v << 31) >> 47;
        let (x, y) = (self.rd(o, ex), self.rd(o, ey));
        if op == 0x81 {
            let (a, b) = ((ext16(x, sxmd) as i128) << 16, (ext16(y, sxmd) as i128) << 16);
            let dd = g(b'd');
            match w >> 2 & 3 {
                0 => self.add(o, dd, a, b),
                1 => self.sub(o, dd, a, b),
                _ => self.acc(o, dd, (ext16(y, sxmd) as i128) << 16 | x as i128, m40),
            }
            return Ok(());
        }
        if op <= 0x85 {
            let c = self.cmem(g(b'm'), q, false);
            let c = self.rd(o, c);
            let sub = w >> 8 & 0xf;
            let sub = (sub >> 2) & 3;
            let r = g(b'R') == 1;
            let opt = g(b'g') == 1;
            // (first operation, second operation): 0 none, 1 mpy, 2 mac, 3 mas, 4 mac with ACx >> 16
            let (f, s) = match (op, sub) {
                (0x82, 0) => (1, 1),
                (0x82, 1) => (2, 1),
                (0x82, 2) => (3, 1),
                (0x82, _) => (0, 1),
                (0x83, 0) => (2, 2),
                (0x83, 1) => (3, 2),
                (0x83, 2) => (4, 2),
                (0x83, _) => (0, 2),
                (0x84, 0) => (3, 4),
                (0x84, 1) => (0, 4),
                (0x84, 2) => (1, 4),
                (0x84, _) => (4, 4),
                (_, 0) => (0, 3),
                (_, 1) => (3, 3),
                (_, 2) => return Ok(()), // AMAR X, Y, C
                _ => {
                    // FIRSADD / FIRSSUB
                    let (dd, ee) = (g(b'd'), g(b'e'));
                    let p = self.mul(o, hi17(ac(b'd')), c as i16 as i64);
                    self.mac(o, ee, ac(b'e') as i128 + p, false, false);
                    let (a, b) = ((ext16(x, sxmd) as i128) << 16, (ext16(y, sxmd) as i128) << 16);
                    if w >> 4 & 1 == 0 {
                        self.add(o, dd, a, b)
                    } else {
                        self.sub(o, dd, a, b)
                    }
                    return Ok(());
                }
            };
            for (k, m, u, dst) in [(f, x, b'u', b'd'), (s, y, b'v', b'e')] {
                if k == 0 {
                    continue;
                }
                let sg = g(u) == 0;
                let p = self.mul(o, ext16(m, sg), ext16(c, sg));
                let a = ac(dst) as i128;
                let v = match k {
                    1 => p,
                    2 => a + p,
                    3 => a - p,
                    _ => (a >> 16) + p,
                };
                self.mac(o, g(dst), v, r, opt);
            }
            return Ok(());
        }
        let sub = lbyte(w) >> 5;
        let (dd, r) = (g(b'd'), g(b'R') == 1);
        if g(b'U') == 1 && e.has_field(b'U') {
            self.r.t[3] = x;
        }
        if op == 0x86 {
            match sub {
                0..=3 => {
                    let p = self.mul(o, ext16(x, g(b'u') == 0), ext16(y, g(b'v') == 0));
                    let a = ac(b's') as i128;
                    let v = match sub {
                        0 => p,
                        1 => a + p,
                        2 => (a >> 16) + p,
                        _ => a - p,
                    };
                    self.mac(o, dd, v, r, g(b'g') == 1);
                }
                4 | 5 => {
                    let p = self.mul(o, x as i16 as i64, o.t[g(b't') as usize] as i16 as i64);
                    let a = ac(b'd') as i128;
                    self.mac(o, dd, if sub == 4 { a - p } else { a + p }, r, false);
                    self.acc(o, g(b'e'), (ext16(y, sxmd) as i128) << 16, m40);
                }
                6 => {
                    let ee = g(b'e');
                    let p = self.mul(o, x as i16 as i64, y as i16 as i64);
                    self.mac(o, ee, ac(b'e') as i128 + p, false, false);
                    let b = (ext16(x, sxmd) as i128) << 16;
                    let a = ac(b'd') as i128;
                    self.addc(o, a, b, 0);
                    self.mac(o, dd, a + b, true, false);
                }
                _ => {
                    // SQDST / ABDST
                    let ee = g(b'e');
                    let v = ac(b'd');
                    let h = hi17(v);
                    let p = if w >> 4 & 1 == 0 { self.mul(o, h, h) } else { self.mul(o, h, if v >> 32 & 1 == 1 { -1 } else { 1 }) };
                    self.mac(o, ee, ac(b'e') as i128 + p, false, false);
                    self.sub(o, dd, (ext16(x, sxmd) as i128) << 16, (ext16(y, sxmd) as i128) << 16);
                }
            }
            return Ok(());
        }
        // 0x87: operation in parallel with a store of HI(ACx << T2)
        let ext = (ext16(x, sxmd) as i128) << 16;
        let st = if sub == 4 || sub == 5 { ac(b'd') } else { ac(b's') };
        let v = Self::shift(self.shin(o, st), Self::tshift(o, 2));
        self.wr(ey, (v >> 16) as u16);
        match sub {
            0..=2 => {
                let p = self.mul(o, x as i16 as i64, o.t[g(b't') as usize] as i16 as i64);
                let a = ac(b'd') as i128;
                self.mac(o, dd, [p, a + p, a - p][sub as usize], r, false);
            }
            4 => self.add(o, dd, ac(b's') as i128, ext),
            5 => self.sub(o, dd, ac(b's') as i128, ext),
            _ => self.acc(o, dd, ext, m40),
        }
        Ok(())
    }

    /// Instructions with one memory operand, opcodes A0-FF.
    fn memop(&mut self, o: &Regs, d: &Decoded, e: &'static Entry, end: u32) -> Result<(), String> {
        let w = d.word;
        let g = |f: u8| e.get(w, f);
        let q = d.qual;
        let op = e.first_byte;
        let sxmd = o.b(SXMD);
        let m40 = o.b(M40);
        let lb = w as u8;
        let ac = |f: u8| o.ac[e.get(w, f) as usize];
        let hi17 = |v: i64| (v << 31) >> 47;
        let ta = |f: u8| o.t[e.get(w, f) as usize] as i16 as i64;
        let a = g(b'A') as u8;
        if op == 0xec {
            // register-bit operations and address loads: no data access
            if lb & 0x0e == 0x0e {
                let ea = self.smem(a, d.ext, q, false);
                // AMAR does not modify the pointer it is based on
                self.r.ar = o.ar;
                self.r.cdp = o.cdp;
                if let Ea::Mem(x) = ea {
                    self.r.set_xreg(g(b'd'), x);
                }
                return Ok(());
            }
            let ea = if a & 1 == 0 { Ea::Mem(a as u32 >> 1) } else { self.smem(a, d.ext, q, false) };
            let Ea::Mem(n) = ea else { return Err("port access used as a bit address".into()) };
            let s = g(b's');
            let n = if s < 4 { n & 63 } else { n & 15 };
            let rd = |n: u32| {
                if s < 4 {
                    n < 40 && o.ac[s as usize] >> n & 1 == 1
                } else {
                    n < 16 && o.lo(s) >> n & 1 == 1
                }
            };
            let k = lb >> 1 & 7;
            match k {
                0 | 1 | 3 => {
                    let v = match k {
                        0 => true,
                        1 => false,
                        _ => !rd(n),
                    };
                    if s < 4 {
                        if n < 40 {
                            let x = o.ac[s as usize];
                            self.r.ac[s as usize] = wrap40((if v { x | 1 << n } else { x & !(1 << n) }) as i128);
                        }
                    } else {
                        let x = o.lo(s);
                        self.r.set_ta(s, if v { x | 1 << n } else { x & !(1 << n) });
                    }
                }
                2 => {
                    self.r.set(TC1, rd(n));
                    self.r.set(TC2, rd(n + 1));
                }
                _ => self.r.set(if lb & 1 == 0 { TC1 } else { TC2 }, rd(n)),
            }
            return Ok(());
        }
        if op == 0xfc {
            // BCC ARn_mod != #0
            let n = a as usize >> 5;
            let _ = self.smem(a, d.ext, q, false);
            let v = match a & 0x1f {
                0x0f | 0x19 | 0x1b => self.r.ar[n],
                _ => o.ar[n],
            };
            if v as u16 != 0 {
                self.next = Some(Next::Go(end.wrapping_add(sx(g(b'L'), 16) as u32) & 0xff_ffff));
            }
            return Ok(());
        }
        let dbl = matches!(op, 0xb7 | 0xb8 | 0xeb | 0xed | 0xee) || op == 0xef && lb & 8 != 0;
        let m = self.smem(a, d.ext, q, dbl);
        let r = g(b'R') == 1;
        if e.has_field(b'U') && g(b'U') == 1 {
            self.r.t[3] = self.rd(o, m);
        }
        let s16 = |v: u16| ext16(v, sxmd) as i128;
        match op {
            0xa0 => {
                let v = self.rd(o, m);
                let dd = g(b'd');
                self.put(dd, if dd < 4 { ext16(v, sxmd) } else { v as i64 });
            }
            0xb0 => {
                let v = self.rd(o, m);
                self.acc(o, g(b'd'), s16(v) << 16, m40)
            }
            0xb4 => {}
            0xb5 => {
                let v = self.rd(o, m);
                self.push(o, 1, v)
            }
            0xb6 => {
                let v = self.rd(o, m);
                if let Ea::Mem(x) = m {
                    self.wr(Ea::Mem((x + 1) & 0x7f_ffff), v)
                }
            }
            0xb7 => {
                let v = self.rd2(o, m);
                self.push(o, 1, v as u16);
                self.push(o, 2, (v >> 16) as u16);
            }
            0xb8 => {
                let v = (self.popw(o, 0) as u32) << 16 | self.popw(o, 1) as u32;
                self.wr2(m, v)
            }
            0xbb => {
                let v = self.popw(o, 0);
                self.wr(m, v)
            }
            0xbc => self.wr(m, (ac(b's') >> 16) as u16),
            0xc0 => self.wr(m, o.lo(g(b's'))),
            0xd0 | 0xd1 => {
                let c = self.cmem(g(b'm'), q, false);
                let (v, c) = (self.rd(o, m), self.rd(o, c));
                let p = self.mul(o, v as i16 as i64, c as i16 as i64);
                let x = ac(b'd') as i128;
                if op == 0xd0 {
                    self.mac(o, g(b'd'), x + p, r, false);
                    if let Ea::Mem(x) = m {
                        self.wr(Ea::Mem((x + 1) & 0x7f_ffff), v)
                    }
                } else {
                    self.mac(o, g(b'd'), [p, x + p, x - p][(lb >> 2 & 3) as usize], r, false);
                }
            }
            0xd2 => {
                let v = self.rd(o, m) as i16 as i64;
                let (x, s) = (ac(b'd') as i128, ac(b's'));
                let p = if lb & 8 == 0 { self.mul(o, v, hi17(s)) } else { self.mul(o, v, v) };
                // MACM/MASM accumulate into ACy; SQAM/SQSM start from ACx
                let base = if lb & 8 == 0 { x } else { s as i128 };
                self.mac(o, g(b'd'), if lb & 4 == 0 { base + p } else { base - p }, r, false);
            }
            0xd3 => {
                let v = self.rd(o, m);
                let sv = v as i16 as i64;
                let p = if lb & 4 != 0 {
                    let u = g(b'u') == 1;
                    self.mul(o, ext16(v, !u), ext16(o.t[g(b't') as usize], !u))
                } else if lb & 8 == 0 {
                    self.mul(o, sv, hi17(ac(b's')))
                } else {
                    self.mul(o, sv, sv)
                };
                self.mac(o, g(b'd'), p, r, false);
            }
            0xd4 | 0xd5 => {
                let v = self.rd(o, m) as i16 as i64;
                let p = self.mul(o, v, ta(b't'));
                let x = ac(b's') as i128;
                self.mac(o, g(b'd'), if op == 0xd4 { x + p } else { x - p }, r, false);
            }
            0xd6 | 0xd7 => {
                let v = self.rd(o, m);
                let dd = g(b'd');
                self.alu(o, dd, g(b's'), if dd < 4 { ext16(v, sxmd) } else { v as i64 }, op == 0xd7);
            }
            0xd8 => {
                let v = self.rd(o, m);
                let dd = g(b'd');
                if dd < 4 {
                    self.sub(o, dd, s16(v), o.wide(g(b's')) as i128)
                } else {
                    self.ta(o, dd, v as i16 as i32 - o.lo(g(b's')) as i16 as i32)
                }
            }
            0xd9..=0xdb => {
                let v = self.rd(o, m) as i64;
                self.logic(o, g(b'd'), g(b's'), v, op - 0xd9);
            }
            0xdc => {
                let v = self.rd(o, m);
                match lb & 3 {
                    k @ (0 | 1) => self.r.set(if k == 0 { TC1 } else { TC2 }, v >> g(b'k') & 1 == 1),
                    2 => self.special_set((lb >> 4) as u64, v),
                    _ => match lb >> 4 & 7 {
                        0 => self.r.csr = v,
                        1 => self.r.brc[0] = v,
                        2 => {
                            self.r.brc[1] = v;
                            self.r.brs1 = v;
                        }
                        n => self.r.trn[n as usize - 3] = v,
                    },
                }
            }
            0xdd => {
                let v = self.rd(o, m);
                let (dd, x) = (g(b'd'), ac(b's') as i128);
                let n = Self::tshift(o, g(b't'));
                let sh = Self::shift(ext16(v, sxmd), n);
                match lb & 3 {
                    0 => self.add(o, dd, x, sh),
                    1 => self.sub(o, dd, x, sh),
                    2 => {
                        let y = if o.b(TC2) { s16(v) << 16 } else { sh };
                        if o.b(TC1) {
                            self.add(o, dd, x, y)
                        } else {
                            self.sub(o, dd, x, y)
                        }
                    }
                    _ => {
                        let y = if r { self.rnd(o, sh) } else { sh };
                        self.acc(o, dd, y, m40)
                    }
                }
            }
            0xde => {
                let v = self.rd(o, m);
                let h = s16(v) << 16;
                let dd = g(b'd');
                match lb & 15 {
                    k @ 0..=2 => {
                        let x = ac(b's') as i128;
                        let t = if k == 1 { TC2 } else { TC1 };
                        if k == 2 && o.b(TC2) {
                            self.acc(o, dd, x, m40)
                        } else if o.b(t) {
                            self.add(o, dd, x, h)
                        } else {
                            self.sub(o, dd, x, h)
                        }
                    }
                    3 => {
                        let x = ac(b's') as i128;
                        let y = s16(v) << 15;
                        let z = x - y;
                        self.r.set(CARRY, x as u32 >= y as u32);
                        if z > 0x7fff_ffff || z < -0x8000_0000 {
                            self.r.set(ACOV[dd as usize], true);
                        }
                        self.r.ac[dd as usize] = wrap40(if z >= 0 { (z << 1) + 1 } else { x << 1 });
                    }
                    4 | 5 => {
                        let x = ac(b's') as i128;
                        let c = o.b(CARRY);
                        if lb & 1 == 0 {
                            self.add(o, dd, x, h);
                            // the carry can only be set by this form, the borrow only cleared
                            if c {
                                self.r.set(CARRY, true);
                            }
                        } else {
                            self.sub(o, dd, x, h);
                            if !c {
                                self.r.set(CARRY, false);
                            }
                        }
                    }
                    6 => self.sub(o, dd, h, ac(b's') as i128),
                    k => {
                        // ADDSUB / SUBADD Tx, Smem
                        let t = ext16(o.t[g(b't') as usize], sxmd);
                        let y = ext16(v, sxmd);
                        self.dual(o, dd, (y, t, k == 9), (y, t, k == 8));
                    }
                }
            }
            0xdf => {
                let v = self.rd(o, m);
                let u = g(b'u') == 1;
                let dd = g(b'd');
                let x = ext16(v, !u && sxmd);
                match lb >> 1 & 7 {
                    k @ (0 | 1) => {
                        let b = if k == 0 { (v >> 8) as u8 } else { v as u8 };
                        let x = if u { b as i64 } else { b as i8 as i64 };
                        self.put(dd, if dd < 4 && !sxmd { b as i64 } else { x });
                    }
                    2 => self.r.ac[dd as usize] = x,
                    4 => {
                        let c = o.b(CARRY) as u64;
                        let s = ac(b's') as i128;
                        self.addc(o, s, x as i128, c);
                        self.acc(o, dd, s + x as i128 + c as i128, m40);
                    }
                    5 => {
                        let b = !o.b(CARRY) as u64;
                        let s = ac(b's') as i128;
                        self.subb(o, s, x as i128, b);
                        self.acc(o, dd, s - x as i128 - b as i128, m40);
                    }
                    6 => self.add(o, dd, ac(b's') as i128, x as i128),
                    _ => self.sub(o, dd, ac(b's') as i128, x as i128),
                }
            }
            0xe0 => {
                let v = self.rd(o, m);
                self.r.set(if g(b't') == 0 { TC1 } else { TC2 }, v >> (o.lo(g(b's')) & 15) & 1 == 1);
            }
            0xe1 | 0xe2 => {
                let v = self.rd(o, m);
                let b = if op == 0xe1 { v as u8 } else { (v >> 8) as u8 };
                let x = if sxmd { b as i8 as i64 } else { b as i64 };
                self.acc(o, g(b'd'), Self::shift(x, sx(g(b'w'), 6) as i32), m40);
            }
            0xe3 => {
                let v = self.rd(o, m);
                let k = lb >> 1 & 7;
                if k >= 6 {
                    let b = 1u16 << (o.lo(g(b's')) & 15);
                    self.wr(m, if k == 7 { v ^ b } else if lb & 1 == 0 { v | b } else { v & !b });
                } else {
                    let b = 1u16 << g(b'k');
                    self.r.set(if k & 1 == 0 { TC1 } else { TC2 }, v & b != 0);
                    self.wr(m, [v | b, v & !b, v ^ b][k as usize / 2]);
                }
            }
            0xe4 => {
                if lb & 4 == 0 {
                    let v = self.rd(o, m);
                    self.push(o, 1, v);
                    self.push(o, 2, o.lo(g(b's')));
                } else {
                    let (x, y) = (self.popw(o, 0), self.popw(o, 1));
                    self.set_low(o, g(b'd'), x);
                    self.wr(m, y);
                }
            }
            0xe5 => {
                if e.has_field(b's') {
                    let v = self.rd(o, m);
                    let b = o.lo(g(b's')) & 0xff;
                    self.wr(m, if lb & 1 == 0 { v & 0xff | b << 8 } else { v & 0xff00 | b });
                } else if lb & 4 == 0 {
                    self.wr(m, Self::special_get(o, (lb >> 4) as u64));
                } else {
                    let v = match lb >> 4 & 7 {
                        0 => o.csr,
                        1 => o.brc[0],
                        2 => o.brc[1],
                        n => o.trn[n as usize - 3],
                    };
                    self.wr(m, v);
                }
            }
            0xe6 => self.wr(m, sx(g(b'k'), 8) as u16),
            0xe7..=0xea | 0xfa => {
                let v = ac(b's');
                let n = match op {
                    0xe7 => Self::tshift(o, g(b't')),
                    0xe8 => 0,
                    _ => sx(g(b'w'), 6) as i32,
                };
                let (sat, low) = match op {
                    0xe7 => (lb & 4 != 0, lb & 8 == 0),
                    0xe8 | 0xfa => (lb & 4 != 0, false),
                    0xe9 => (false, true),
                    _ => (false, false),
                };
                // saturating stores look at the full 40-bit value
                let x = if sat {
                    if g(b'u') == 1 {
                        v & 0xff_ffff_ffff
                    } else {
                        v
                    }
                } else {
                    self.shin(o, v)
                };
                let mut x = Self::shift(x, n);
                if r {
                    x = self.rnd(o, x);
                }
                if sat {
                    x = if g(b'u') == 1 { x.clamp(0, 0xffff_ffff) } else { x.clamp(-0x8000_0000, 0x7fff_ffff) };
                }
                self.wr(m, if low { x as u16 } else { (x >> 16) as u16 });
            }
            0xeb => {
                let v = match lb & 15 {
                    4 => o.reta & 0xff_ffff | (o.cfct as u32) << 24,
                    5 => o.xreg(g(b's')),
                    8 | 10 => ac(b's') as u32,
                    9 => ac(b's').clamp(-0x8000_0000, 0x7fff_ffff) as u32,
                    11 => {
                        let v = ac(b's') & 0xff_ffff_ffff;
                        v.min(0xffff_ffff) as u32
                    }
                    12 => {
                        let s = g(b's');
                        (o.lo(s) as u32) << 16 | o.lo(s + 1 & 15) as u32
                    }
                    13 => {
                        let v = ac(b's');
                        let h = (v >> 17) as u16;
                        let l = ext16(v as u16, sxmd) >> 1;
                        (h as u32) << 16 | l as u16 as u32
                    }
                    k => {
                        let i = g(b's') as usize;
                        let (x, y) = (o.ac[i], o.ac[i + 1 & 3]);
                        if k == 14 {
                            (x as u32) & 0xffff_0000 | (y as u32) >> 16
                        } else {
                            (x as u32) << 16 | y as u32 & 0xffff
                        }
                    }
                };
                self.wr2(m, v);
            }
            0xed => {
                let v = self.rd2(o, m);
                let x = if sxmd { v as i32 as i128 } else { v as i128 };
                let k = lb >> 1 & 7;
                match k {
                    0 => self.add(o, g(b'd'), ac(b's') as i128, x),
                    1 => self.sub(o, g(b'd'), ac(b's') as i128, x),
                    2 => self.sub(o, g(b'd'), x, ac(b's') as i128),
                    3 => {
                        self.r.reta = v & 0xff_ffff;
                        self.r.cfct = (v >> 24) as u8;
                    }
                    4 => self.acc(o, g(b'd'), x, m40 || g(b'g') == 1),
                    5 => {
                        let i = g(b'd');
                        self.acc(o, i, s16((v >> 16) as u16) << 16, m40);
                        self.acc(o, i + 1 & 3, s16(v as u16) << 16, m40);
                    }
                    6 => {
                        let i = g(b'd') as usize;
                        self.r.ac[i] = ext16((v >> 16) as u16, sxmd);
                        self.r.ac[i + 1 & 3] = ext16(v as u16, sxmd);
                    }
                    _ if lb & 1 == 0 => {
                        let i = g(b'd');
                        self.put(i, (v >> 16) as i64);
                        self.put(i + 1 & 15, v as u16 as i64);
                    }
                    _ => {
                        let i = g(b'd');
                        self.r.set_xreg(i, v)
                    }
                }
            }
            0xee => {
                let v = self.rd2(o, m);
                let (vh, vl) = (ext16((v >> 16) as u16, sxmd), v as i16 as i64);
                let dd = g(b'd');
                let k = lb >> 1 & 7;
                if k < 3 {
                    let s = ac(b's');
                    let (sh, sl) = (s >> 16, s as i16 as i64);
                    match k {
                        0 => self.dual(o, dd, (sh, vh, false), (sl, vl, false)),
                        1 => self.dual(o, dd, (sh, vh, true), (sl, vl, true)),
                        _ => self.dual(o, dd, (vh, sh, true), (vl, sl, true)),
                    }
                } else {
                    let t16 = o.t[g(b't') as usize];
                    let (th, tl) = (ext16(t16, sxmd), t16 as i16 as i64);
                    match k {
                        3 => self.dual(o, dd, (vh, th, true), (vl, tl, true)),
                        4 => self.dual(o, dd, (vh, th, false), (vl, tl, false)),
                        5 => self.dual(o, dd, (th, vh, true), (tl, vl, true)),
                        6 => self.dual(o, dd, (vh, th, false), (vl, tl, true)),
                        _ => self.dual(o, dd, (vh, th, true), (vl, tl, false)),
                    }
                }
            }
            0xef => {
                let c = self.cmem(g(b'm'), q, dbl);
                match lb >> 2 & 3 {
                    0 => {
                        let v = self.rd(o, c);
                        self.wr(m, v)
                    }
                    1 => {
                        let v = self.rd(o, m);
                        self.wr(c, v)
                    }
                    2 => {
                        let v = self.rd2(o, c);
                        self.wr2(m, v)
                    }
                    _ => {
                        let v = self.rd2(o, m);
                        self.wr2(c, v)
                    }
                }
            }
            0xf0..=0xf3 => {
                let v = self.rd(o, m);
                let k = g(b'k') as u16;
                let t = if op < 0xf2 { v == k } else { v & k != 0 };
                self.r.set(if op & 1 == 0 { TC1 } else { TC2 }, t);
            }
            0xf4..=0xf6 => {
                let (v, k) = (self.rd(o, m), g(b'k') as u16);
                self.wr(m, [v & k, v | k, v ^ k][op as usize - 0xf4]);
            }
            0xf7 => {
                let (v, k) = (self.rd(o, m), g(b'k') as u16);
                let x = ext16(v, sxmd) + ext16(k, sxmd);
                self.r.set(CARRY, v as u32 + k as u32 > 0xffff);
                let over = !(-32768..=32767).contains(&(v as i16 as i32 + k as i16 as i32));
                if over {
                    self.r.set(ACOV[0], true);
                }
                let y = if over && o.b(SATD) { if (v as i16) < 0 { 0x8000 } else { 0x7fff } } else { x as u16 };
                self.wr(m, y);
            }
            0xf8 => {
                let v = self.rd(o, m) as i16 as i64;
                let p = self.mul(o, v, sx(g(b'k'), 8));
                let base = if lb & 4 == 0 { 0 } else { ac(b's') as i128 };
                self.mac(o, g(b'd'), base + p, r, false);
            }
            0xf9 => {
                let v = self.rd(o, m);
                let x = Self::shift(ext16(v, sxmd && g(b'u') == 0), sx(g(b'w'), 6) as i32);
                match lb >> 2 & 3 {
                    0 => self.add(o, g(b'd'), ac(b's') as i128, x),
                    1 => self.sub(o, g(b'd'), ac(b's') as i128, x),
                    _ => self.acc(o, g(b'd'), x, m40),
                }
            }
            0xfb => self.wr(m, g(b'k') as u16),
            _ => return Err(format!("instruction not implemented: {}", e.text)),
        }
        Ok(())
    }

    // ------------------------------------------------------------ control

    fn fetch(&mut self, pc: u32) -> Result<Rc<Op>, String> {
        if let Some(x) = self.cache.get(&pc) {
            return Ok(x.clone());
        }
        let i = pc as usize;
        let hi = (i + 16).min(self.mem.len());
        let p = crate::isa::decode(&self.mem[i.min(hi)..hi]).ok_or_else(|| format!("illegal instruction {:02x} at {pc:#08x} ({})", self.mem.get(i).copied().unwrap_or(0), self.whereis(pc)))?;
        let en = &isa().entries;
        let e = [&en[p.insns[0].entry], &en[p.insns.last().unwrap().entry]];
        self.code = (self.code.0.min(pc), self.code.1.max(pc + p.len as u32));
        // address-phase results matter only when the packet also reads an address or temporary register
        let is_ad = |e: &Entry, w: u64| e.is_amod() || matches!(e.first_byte, 0x4e | 0x5e | 0xb4) || e.first_byte == 0xec && w & 0xe == 0xe;
        let moves = |d: &Decoded, e: &Entry| match (e.has_mem(), e.is_xy()) {
            (true, _) => {
                let a = e.get(d.word, b'A') as u8;
                a & 1 == 1 && !matches!(a, 0x11 | 0x31 | 0x51 | 0x71 | 0xd1) && !matches!(a & 0x1f, 1 | 0x0b | 0x0d)
            }
            (_, xy) => xy,
        };
        let reads = |d: &Decoded, e: &Entry| [b's', b'd'].iter().any(|f| e.field_bits(*f) == 4 && e.get(d.word, *f) >= 4);
        let l = || p.insns.iter().zip(e.iter());
        let early = p.insns.len() > 1 && l().any(|(d, e)| is_ad(e, d.word)) || l().any(|(d, e)| moves(d, e)) && l().any(|(d, e)| reads(d, e));
        let r = Rc::new(Op { p, early, e });
        self.cache.insert(pc, r.clone());
        Ok(r)
    }

    /// Nearest preceding label, for messages.
    pub fn whereis(&self, pc: u32) -> String {
        let i = self.names.partition_point(|n| n.0 <= pc);
        match self.names[..i].last() {
            Some((a, n)) if *a == pc => n.clone(),
            Some((a, n)) => format!("{n}+{:#x}", pc - a),
            None => "?".into(),
        }
    }

    /// Run only the address phase of an instruction: pointer updates and AADD/AMOV/ASUB/AMAR/SWAP.
    fn address_phase(&mut self, o: &Regs, d: &Decoded, e: &'static Entry, end: u32) -> Result<(), String> {
        let ad_only = e.is_amod() || matches!(e.first_byte, 0x4e | 0xb4) || e.first_byte == 0x5e && e.name != "NOP_16" && d.word as u8 & 0xfe != 0 && d.word as u8 != 0x10;
        if !(ad_only || e.has_mem() || e.is_xy()) {
            return Ok(());
        }
        let before = self.r;
        let (nx, rp, w) = (self.next.take(), self.rpt, std::mem::replace(&mut self.nowrite, true));
        let res = self.exec(o, d, e, end);
        self.nowrite = w;
        self.next = nx;
        self.rpt = rp;
        res?;
        if ad_only || e.first_byte == 0xec {
            return Ok(());
        }
        let after = self.r;
        self.r = before;
        self.r.ar = after.ar;
        self.r.cdp = after.cdp;
        // a pointer register loaded in the execute phase does not change yet
        for f in [b'd', b's'] {
            if e.field_bits(f) == 4 && e.get(d.word, f) >= 8 && !e.is_xy() {
                let i = e.get(d.word, f) as usize - 8;
                let own = e.has_mem() && matches!(e.get(d.word, b'A') & 0x1f, 3 | 5 | 7 | 9 | 15 | 0x13 | 0x15 | 0x19 | 0x1b | 0x1d | 0x1f) && (e.get(d.word, b'A') >> 5) as usize == i;
                if !own {
                    self.r.ar[i] = before.ar[i];
                }
            }
        }
        Ok(())
    }

    fn step_packet(&mut self) -> Result<(), String> {
        let pc = self.r.pc;
        let op = self.fetch(pc)?;
        let end = pc + op.p.len as u32;
        if self.trace {
            let t = crate::disasm::packet_text(&op.p, pc, &|_, _| None).join(" ");
            eprintln!(
                "{pc:06x} {:<44} AC {:010x} {:010x} {:010x} {:010x} T {:04x?} AR {:06x?} SP {:06x} ST0 {:04x}",
                t,
                self.r.ac[0] & 0xff_ffff_ffff,
                self.r.ac[1] & 0xff_ffff_ffff,
                self.r.ac[2] & 0xff_ffff_ffff,
                self.r.ac[3] & 0xff_ffff_ffff,
                self.r.t,
                self.r.ar,
                self.r.sp,
                self.r.st[0]
            );
        }
        self.r.pc = end;
        self.next = None;
        let mut o = self.r;
        self.ad = o;
        let skip = self.skip.take();
        if op.early && skip.map_or(true, |s| s.0) {
            for (d, e) in op.p.insns.iter().zip(op.e.iter()) {
                self.address_phase(&o, d, e, end)?;
            }
            // the execute phase sees the updated pointers, address generation does not
            let x = self.r;
            self.r = o;
            (o.ar, o.cdp, o.t, o.sp) = (x.ar, x.cdp, x.t, x.sp);
        }
        let new_rpt_before = self.rpt.is_some();
        // XCC inside this packet: 9E governs the paired instruction, 96/9F the next packet
        let mut own = None;
        for (d, e) in op.p.insns.iter().zip(op.e.iter()) {
            let f = e.first_byte;
            if matches!(f, 0x96 | 0x9e | 0x9f) {
                let c = self.cond(&o, e.get(d.word, b'c'));
                let part = e.name == "XCCPART";
                if f == 0x9e {
                    own = Some((c, part));
                } else if skip.map_or(true, |s| s.0) {
                    self.skip = Some((c, part));
                }
            }
        }
        for (d, e) in op.p.insns.iter().zip(op.e.iter()) {
            let xcc = matches!(e.first_byte, 0x96 | 0x9e | 0x9f);
            if xcc {
                continue;
            }
            let c = match (skip, own) {
                (Some((false, p)), _) => (false, p),
                (_, Some(c)) => c,
                _ => (true, false),
            };
            if c.0 {
                // instructions of the address phase itself work on the old state
                let ad = self.ad;
                let st = if e.is_amod() || matches!(e.first_byte, 0x4e | 0x5e) { &ad } else { &o };
                self.exec(st, d, e, end)?;
            } else if c.1 {
                let ad = self.ad;
                self.address_phase(&ad, d, e, end)?;
            }
        }
        for (a, v) in std::mem::take(&mut self.writes) {
            match a {
                Ea::Mem(a) if a < 0x60 => mmr_write(&mut self.r, a, v),
                Ea::Mem(a) => self.set_word(a, v),
                Ea::Io(a) => {
                    self.io.insert(a, v);
                }
            }
        }
        self.cycles += 1;
        // single repeat: the instruction after RPT runs count + 1 times
        if new_rpt_before {
            if let Some((n, c)) = self.rpt {
                let go = n > 0 && c.map_or(true, |c| self.cond(&self.r, c as u64));
                if go && self.next.is_none() {
                    self.rpt = Some((n - 1, c));
                    self.r.rptc = n - 1;
                    self.r.pc = pc;
                    return Ok(());
                }
                self.rpt = None;
            }
        }
        if let Some(n) = self.next.take() {
            match n {
                Next::Go(a) => {
                    self.r.pc = a;
                    // a branch out of the block ends the block repeat
                    while self.r.level > 0 {
                        let l = self.r.level as usize - 1;
                        if (self.r.rsa[l]..=self.r.rea[l]).contains(&a) {
                            break;
                        }
                        self.r.level -= 1;
                    }
                }
                Next::Call(a) => {
                    // a call at the end of a block repeat returns to the start of the block
                    self.r.pc = end;
                    self.block_end(&o, pc, end);
                    let back = self.r.pc;
                    self.enter();
                    self.r.reta = back;
                    self.r.pc = a;
                }
                Next::Ret => self.leave(),
                Next::Reti => {
                    self.leave();
                    let (o, mut p) = (self.r, [0u16; 3]);
                    p[0] = self.word(o.sp);
                    p[1] = self.word(o.sp + 1);
                    p[2] = self.word(o.ssp + 1);
                    self.r.st[1] = p[0];
                    self.r.st[2] = p[1];
                    self.r.st[0] = p[2];
                    set16(&mut self.r.sp, (o.sp as u16).wrapping_add(2));
                    set16(&mut self.r.ssp, (o.ssp as u16).wrapping_add(2));
                }
                Next::Int(k) => self.interrupt(k & 0x1f, k & 0x80 != 0, end),
            }
            return Ok(());
        }
        self.block_end(&o, pc, end);
        Ok(())
    }

    /// The packet containing REA ends the body of a block repeat.
    fn block_end(&mut self, o: &Regs, pc: u32, end: u32) {
        if self.r.level > 0 && o.level == self.r.level {
            let l = self.r.level as usize - 1;
            if pc <= self.r.rea[l] && self.r.rea[l] < end {
                if self.r.brc[l] != 0 {
                    self.r.brc[l] -= 1;
                    self.r.pc = self.r.rsa[l];
                } else {
                    self.r.level -= 1;
                }
            }
        }
    }

    /// Push RETA/CFCT (fast-return mode) and save the loop context.
    fn enter(&mut self) {
        let sp = self.r.sp & 0x7f_0000 | self.r.sp.wrapping_sub(1) & 0xffff;
        let ssp = self.r.ssp & 0x7f_0000 | self.r.ssp.wrapping_sub(1) & 0xffff;
        self.set_word(sp, self.r.reta as u16);
        self.set_word(ssp, (self.r.cfct as u16) << 8 | (self.r.reta >> 16) as u16 & 0xff);
        self.r.sp = sp;
        self.r.ssp = ssp;
        self.r.cfct = self.r.level;
        self.r.level = 0;
    }
    fn leave(&mut self) {
        self.r.pc = self.r.reta;
        self.r.level = self.r.cfct & 3;
        let (l, h) = (self.word(self.r.sp), self.word(self.r.ssp));
        self.r.reta = l as u32 | (h as u32 & 0xff) << 16;
        self.r.cfct = (h >> 8) as u8;
        let (sp, ssp) = (self.r.sp as u16, self.r.ssp as u16);
        set16(&mut self.r.sp, sp.wrapping_add(1));
        set16(&mut self.r.ssp, ssp.wrapping_add(1));
    }

    /// Take interrupt vector `n`. `mask`: also set INTM (INTR and hardware interrupts).
    pub fn interrupt(&mut self, n: u8, mask: bool, ret: u32) {
        let (sp, ssp) = (self.r.sp, self.r.ssp);
        self.set_word(sp - 1, self.r.st[2]);
        self.set_word(ssp - 1, self.r.st[0]);
        self.set_word(sp - 2, self.r.st[1]);
        self.set_word(ssp - 2, 0);
        self.r.sp = sp - 2;
        self.r.ssp = ssp - 2;
        self.enter();
        self.r.reta = ret;
        if mask {
            self.r.set(INTM, true);
        }
        self.r.set(DBGM, true);
        let base = (self.r.ivp[if (16..24).contains(&n) { 1 } else { 0 }] as u32) << 8;
        let v = (base + 8 * n as u32) as usize;
        self.r.pc = (self.mem[v + 1] as u32) << 16 | (self.mem[v + 2] as u32) << 8 | self.mem[v + 3] as u32;
    }

    fn out(&mut self, err: bool, b: &[u8]) {
        if self.capture {
            self.output.extend_from_slice(b);
        } else if err {
            let _ = std::io::stderr().write_all(b);
        } else {
            let mut o = std::io::stdout();
            let _ = o.write_all(b);
            if b.contains(&b'\n') {
                let _ = o.flush();
            }
        }
    }

    /// Requests made through `__c55_semihost`: T0 = function, T1 = argument, result in T0 (AC0 for 3).
    fn semihosting(&mut self) -> Option<Stop> {
        let a = self.r.t[1];
        match self.r.t[0] {
            0 => return Some(Stop::Exit(a as i16 as i32)),
            1 => self.out(false, &[a as u8]),
            2 => self.out(true, &[a as u8]),
            3 => self.r.ac[0] = self.cycles as u32 as i64,
            4 => {
                let mut b = [0u8];
                let ok = match &mut self.input {
                    Some(v) if v.is_empty() => false,
                    Some(v) => {
                        b[0] = v.remove(0);
                        true
                    }
                    None => std::io::stdin().read(&mut b).map_or(false, |n| n == 1),
                };
                self.r.t[0] = if ok { b[0] as u16 } else { 0xffff };
            }
            _ => {}
        }
        None
    }

    /// Minimal host side of the vendor run-time's console I/O protocol (write to stdout/stderr).
    fn ti_cio(&mut self) {
        let Some(b) = self.symbols.get("__CIOBUF_").map(|a| a / 2) else { return };
        // word 0: data length, word 1: command, then bytes packed two per word: 8 parameters, data
        let (len, cmd) = (self.word(b), self.word(b + 1));
        let byte = |s: &Sim, i: u32| (s.word(b + 2 + i / 2) >> (8 * (1 - i % 2))) & 0xff;
        let mut ret = 0xffffu16;
        if cmd == 0xf3 {
            let fd = byte(self, 0);
            let d: Vec<u8> = (0..len as u32).map(|i| byte(self, 8 + i) as u8).collect();
            self.out(fd == 2, &d);
            ret = len;
        }
        self.set_word(b, 0);
        // the reply has no command word: its parameters start at word 1
        self.set_word(b + 1, ret << 8 | ret >> 8);
    }

    /// Run until the program exits, fails or `limit` packets have been executed.
    pub fn run(&mut self, limit: u64) -> Stop {
        let end = self.cycles.saturating_add(limit);
        while self.cycles < end {
            let pc = Some(self.r.pc);
            if pc == self.semihost {
                if let Some(s) = self.semihosting() {
                    return s;
                }
            } else if pc == self.exit_at {
                return Stop::Exit(0);
            } else if pc == self.cio {
                self.ti_cio();
            }
            let at = self.r.pc;
            if let Some(low) = self.stack_low {
                // the start-up code has not set the pointer yet while it is zero
                let sp = self.r.sp;
                if sp < low && sp != 0 && low - sp < 0x400 {
                    eprintln!("c55-sim: warning: stack overflow at {at:#08x} ({}); use a larger -stack", self.whereis(at));
                    self.stack_low = None;
                }
            }
            if let Err(e) = self.step_packet() {
                return Stop::Error(format!("{e} [at {at:#08x}, {}]", self.whereis(at)));
            }
        }
        Stop::Limit
    }

    /// Execute one packet.
    pub fn step(&mut self) -> Result<(), String> {
        self.step_packet()
    }
}

fn lbyte(w: u64) -> u8 {
    w as u8
}
fn lb_sub(w: u64) -> u8 {
    (w >> 8 & 15) as u8
}
trait IntoU64 {
    fn into_u64(self, bits: i32) -> (u64, u64);
}
impl IntoU64 for (u128, u128) {
    fn into_u64(self, bits: i32) -> (u64, u64) {
        (self.0 as u64 & ((1u64 << bits) - 1), self.1 as u64)
    }
}

/// Left shift that normalizes a 40-bit value to 32 bits (-8..31), 0 for 0.
fn exponent(v: i64) -> i32 {
    if v == 0 {
        return 0;
    }
    let x = if v < 0 { !v } else { v };
    // redundant sign bits in 40-bit representation, minus the 8 guard bits
    x.leading_zeros() as i32 - 24 - 1 - 8
}

fn pair(a: Ea) -> Ea {
    match a {
        Ea::Mem(a) => Ea::Mem(a ^ 1),
        Ea::Io(a) => Ea::Io(a ^ 1),
    }
}

fn mmr_read(o: &Regs, a: u32) -> u16 {
    let g = |i: usize, p: u32| match p {
        0 => o.ac[i] as u16,
        1 => (o.ac[i] >> 16) as u16,
        _ => (o.ac[i] >> 32) as u16 & 0xff,
    };
    match a {
        0x00 => o.ier[0],
        0x01 => o.ier[2],
        0x02 | 0x06 => o.st[0],
        0x03 | 0x07 => o.st[1],
        0x04 => o.st[3],
        0x08..=0x0a => g(0, a - 0x08),
        0x0b..=0x0d => g(1, a - 0x0b),
        0x0e | 0x23 => o.t[3],
        0x0f => o.trn[0],
        0x10..=0x17 => o.ar[a as usize - 0x10] as u16,
        0x18 | 0x4d => o.sp as u16,
        0x19 => o.bk[0],
        0x1a => o.brc[0],
        0x1b | 0x3d => o.rsa[0] as u16,
        0x1c | 0x3f => o.rea[0] as u16,
        0x20..=0x22 => o.t[a as usize - 0x20],
        0x24..=0x26 => g(2, a - 0x24),
        0x27 => o.cdp as u16,
        0x28..=0x2a => g(3, a - 0x28),
        0x2b => (o.dp >> 16) as u16,
        0x2e => o.dp as u16,
        0x2f => o.pdp,
        0x30 | 0x31 => o.bk[a as usize - 0x2f],
        0x32..=0x36 => o.bsa[a as usize - 0x32],
        0x38 => o.trn[1],
        0x39 => o.brc[1],
        0x3a => o.brs1,
        0x3b => o.csr,
        0x3c => (o.rsa[0] >> 16) as u16,
        0x3e => (o.rea[0] >> 16) as u16,
        0x40 => (o.rsa[1] >> 16) as u16,
        0x41 => o.rsa[1] as u16,
        0x42 => (o.rea[1] >> 16) as u16,
        0x43 => o.rea[1] as u16,
        0x44 => o.rptc,
        0x45 => o.ier[1],
        0x46 => o.ier[3],
        0x49 | 0x4a => o.ivp[a as usize - 0x49],
        0x4b => o.st[2],
        0x4c => o.ssp as u16,
        0x4e => (o.sp >> 16) as u16,
        0x4f => (o.cdp >> 16) as u16,
        _ => 0,
    }
}

fn mmr_write(r: &mut Regs, a: u32, v: u16) {
    let mut g = |i: usize, p: u32| {
        let x = r.ac[i];
        r.ac[i] = wrap40(match p {
            0 => x & !0xffff | v as i64,
            1 => x & !0xffff_0000 | (v as i64) << 16,
            _ => x & 0xffff_ffff | (v as i64 & 0xff) << 32,
        } as i128)
    };
    let hi = |x: &mut u32, m: u32| *x = *x & 0xffff | (v as u32 & m) << 16;
    let lo = |x: &mut u32| *x = *x & !0xffff | v as u32;
    match a {
        0x00 => r.ier[0] = v,
        0x01 => r.ier[2] &= !v,
        0x02 | 0x06 => r.st[0] = v,
        0x03 | 0x07 => r.st[1] = v,
        0x04 => r.st[3] = v,
        0x08..=0x0a => g(0, a - 0x08),
        0x0b..=0x0d => g(1, a - 0x0b),
        0x0e | 0x23 => r.t[3] = v,
        0x0f => r.trn[0] = v,
        0x10..=0x17 => lo(&mut r.ar[a as usize - 0x10]),
        0x18 | 0x4d => lo(&mut r.sp),
        0x19 => r.bk[0] = v,
        0x1a => r.brc[0] = v,
        0x1b | 0x3d => lo(&mut r.rsa[0]),
        0x1c | 0x3f => lo(&mut r.rea[0]),
        0x20..=0x22 => r.t[a as usize - 0x20] = v,
        0x24..=0x26 => g(2, a - 0x24),
        0x27 => lo(&mut r.cdp),
        0x28..=0x2a => g(3, a - 0x28),
        0x2b => hi(&mut r.dp, 0x7f),
        0x2e => lo(&mut r.dp),
        0x2f => r.pdp = v & 0x1ff,
        0x30 | 0x31 => r.bk[a as usize - 0x2f] = v,
        0x32..=0x36 => r.bsa[a as usize - 0x32] = v,
        0x38 => r.trn[1] = v,
        0x39 => {
            r.brc[1] = v;
            r.brs1 = v;
        }
        0x3a => r.brs1 = v,
        0x3b => r.csr = v,
        0x3c => hi(&mut r.rsa[0], 0xff),
        0x3e => hi(&mut r.rea[0], 0xff),
        0x40 => hi(&mut r.rsa[1], 0xff),
        0x41 => lo(&mut r.rsa[1]),
        0x42 => hi(&mut r.rea[1], 0xff),
        0x43 => lo(&mut r.rea[1]),
        0x44 => r.rptc = v,
        0x45 => r.ier[1] = v,
        0x46 => r.ier[3] &= !v,
        0x49 | 0x4a => r.ivp[a as usize - 0x49] = v,
        0x4b => r.st[2] = v,
        0x4c => lo(&mut r.ssp),
        0x4e => {
            // SPH is shared by both stack pointers
            hi(&mut r.sp, 0x7f);
            hi(&mut r.ssp, 0x7f);
        }
        0x4f => hi(&mut r.cdp, 0x7f),
        _ => {}
    }
}
