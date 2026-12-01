//! A few GFX10 instructions ([`I`]) as machine code ([`assemble`]) and as the console runs them
//! ([`run`]: one wave, every lane, scalar registers shared), for the adversarial tests of
//! [`super::g1_tests`]. Written from the RDNA2 ISA; nothing here comes from the translator.

/// An operand: an SGPR (VCC, EXEC, M0 by their codes), a VGPR or an inline integer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum O {
    S(u32),
    V(u32),
    K(i32),
}
use O::*;
/// 1.0 (the inline constant; a number no other has).
pub(super) const ONE: O = K(0x3F80_0000);
pub(super) const VCC: O = S(106);
pub(super) const M0: O = S(124);
pub(super) const EXEC: O = S(126);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Op {
    And,
    Or,
    Xor,
    Andn2,
    Orn2,
    Nand,
    Nor,
    Xnor,
}
use Op::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Cmp {
    Lt,
    Eq,
    Le,
    Gt,
    Ne,
    Ge,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Cc {
    Always,
    Scc0,
    Scc1,
    Vccz,
    Vccnz,
    Execz,
    Execnz,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Dpp {
    /// `row_shr:n`, with `fi`.
    Shr(u32, bool),
    /// `quad_perm:[a,b,c,d]`, with `fi`.
    Quad([u32; 4], bool),
}

/// Mask instructions are as wide as the wave unless they say (`W`: 32 or 64 bits).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum I {
    Lop(Op, O, O, O),
    /// The same with a width of its own.
    LopW(Op, u32, O, O, O),
    Mov(O, O),
    MovW(u32, O, O),
    Not(O, O),
    /// `s_and_saveexec` and kin: `(saved, with)`. Andn2 is `with & ~exec`, Orn2 `with | ~exec`.
    Save(Op, O, O),
    /// `s_andn2_wrexec`: `exec = d = a & ~exec`.
    Wrexec(O, O),
    Cselect(O, O, O),
    Wqm(O, O),
    /// `s_bcnt1_i32`, into one SGPR.
    Bcnt(O, O),
    Add(O, O, O),
    Scmp(Cmp, O, O),
    /// `s_cmp_eq_u64` (wave64) or `s_cmp_eq_u32` against 0.
    MaskZero(O),
    Vcmp(Cmp, O, O, O),
    Vcmpx(Cmp, O, O),
    Cnd(O, O, O, O),
    VMov(O, O),
    /// `v_add_nc_u32`, `v_lshlrev_b32`, `v_and_b32` of (dst, src0, VGPR).
    VAdd(O, O, O),
    VShl(O, O, O),
    VAnd(O, O, O),
    /// `v_fmac_f32 dst, src0, VGPR`.
    Fmac(O, O, O),
    Swap(O, O),
    /// `v_mov_b32_sdwa dst, src dst_sel:WORD_1 dst_unused:UNUSED_PRESERVE src0_sel:WORD_0`.
    SdwaHi(O, O),
    /// `v_mov_b32_dpp`.
    DppMov(O, O, Dpp),
    WriteLane(O, O, O),
    ReadLane(O, O, O),
    First(O, O),
    /// `v_mbcnt_lo_u32_b32` then `_hi` (wave64): the number of set bits of the mask below.
    Mbcnt(O, O),
    /// `global_store_dword v1, v, s[2:3]` `offset` (v1 is `4 * v0`).
    Store(O, u32),
    Br(Cc, u8),
    Label(u8),
    Nop,
}

fn enc(o: O) -> u32 {
    match o {
        S(n) => n,
        V(n) => 256 + n,
        K(k @ 0..=64) => 128 + k as u32,
        K(k @ -16..=-1) => 192 + (-k) as u32,
        ONE => 242,
        K(_) => panic!("no inline constant"),
    }
}

fn r(o: O) -> u32 {
    match o {
        S(n) | V(n) => n,
        K(_) => panic!("a register"),
    }
}

fn sop2(op: u32, d: O, a: O, b: O) -> Vec<u32> {
    vec![0x8000_0000 | op << 23 | r(d) << 16 | enc(b) << 8 | enc(a)]
}

fn sop1(op: u32, d: O, a: O) -> Vec<u32> {
    vec![0xBE80_0000 | r(d) << 16 | op << 8 | enc(a)]
}

fn vop3(op: u32, d: u32, a: u32, b: u32, c: u32) -> Vec<u32> {
    vec![0xD400_0000 | op << 16 | d, a | b << 9 | c << 18]
}

fn lop(op: Op) -> u32 {
    match op {
        And => 0x0E,
        Or => 0x10,
        Xor => 0x12,
        Andn2 => 0x14,
        Orn2 => 0x16,
        Nand => 0x18,
        Nor => 0x1A,
        Xnor => 0x1C,
    }
}

fn vcmp(c: Cmp) -> u32 {
    0xC1 + match c {
        Cmp::Lt => 0,
        Cmp::Eq => 1,
        Cmp::Le => 2,
        Cmp::Gt => 3,
        Cmp::Ne => 4,
        Cmp::Ge => 5,
    }
}

fn one(i: I, w64: bool) -> Vec<u32> {
    let w = u32::from(w64);
    match i {
        I::Lop(op, d, a, b) => sop2(lop(op) + w, d, a, b),
        I::LopW(op, n, d, a, b) => sop2(lop(op) + u32::from(n == 64), d, a, b),
        I::Mov(d, a) => sop1(3 + w, d, a),
        I::MovW(n, d, a) => sop1(3 + u32::from(n == 64), d, a),
        I::Not(d, a) => sop1(7 + w, d, a),
        I::Save(op, d, a) => {
            let n = match op {
                And => 0,
                Or => 1,
                Xor => 2,
                Andn2 => 3,
                Orn2 => 4,
                Nand => 5,
                Nor => 6,
                Xnor => 7,
            };
            sop1(if w64 { 0x24 } else { 0x3C } + n, d, a)
        }
        I::Wrexec(d, a) => sop1(if w64 { 0x3A } else { 0x47 }, d, a),
        I::Cselect(d, a, b) => sop2(0x0A + w, d, a, b),
        I::Wqm(d, a) => sop1(9 + w, d, a),
        I::Bcnt(d, a) => sop1(0x0F + w, d, a),
        I::Add(d, a, b) => sop2(0, d, a, b),
        I::Scmp(c, a, b) => {
            let op = match c {
                Cmp::Eq => 6,
                Cmp::Ne => 7,
                Cmp::Gt => 8,
                Cmp::Ge => 9,
                Cmp::Lt => 10,
                Cmp::Le => 11,
            };
            vec![0xBF00_0000 | op << 16 | enc(b) << 8 | enc(a)]
        }
        I::MaskZero(a) => {
            vec![0xBF00_0000 | (if w64 { 0x12 } else { 6 }) << 16 | enc(K(0)) << 8 | enc(a)]
        }
        I::Vcmp(c, d, a, b) => vop3(vcmp(c), r(d), enc(a), enc(b), 0),
        I::Vcmpx(c, a, b) => vop3(vcmp(c) + 0x10, 126, enc(a), enc(b), 0),
        I::Cnd(d, a, b, m) => vop3(0x101, r(d), enc(a), enc(b), enc(m)),
        I::VMov(d, a) => vec![0x7E00_0200 | r(d) << 17 | enc(a)],
        I::VAdd(d, a, b) => vec![0x25 << 25 | r(d) << 17 | r(b) << 9 | enc(a)],
        I::VShl(d, a, b) => vec![0x1A << 25 | r(d) << 17 | r(b) << 9 | enc(a)],
        I::VAnd(d, a, b) => vec![0x1B << 25 | r(d) << 17 | r(b) << 9 | enc(a)],
        I::Fmac(d, a, b) => vec![0x2B << 25 | r(d) << 17 | r(b) << 9 | enc(a)],
        I::Swap(d, a) => vec![0x7E00_0000 | r(d) << 17 | 0x65 << 9 | enc(a)],
        I::SdwaHi(d, a) => {
            vec![0x7E00_0000 | r(d) << 17 | 1 << 9 | 249, r(a) | 5 << 8 | 2 << 11 | 4 << 16]
        }
        I::DppMov(d, a, p) => {
            let (ctl, fi) = match p {
                Dpp::Shr(n, fi) => (0x110 + n, fi),
                Dpp::Quad(q, fi) => (q[0] | q[1] << 2 | q[2] << 4 | q[3] << 6, fi),
            };
            vec![
                0x7E00_0000 | r(d) << 17 | 1 << 9 | 250,
                r(a) | ctl << 8 | u32::from(fi) << 18 | 0xFF << 24,
            ]
        }
        I::WriteLane(d, a, l) => vop3(0x361, r(d), enc(a), enc(l), 0),
        I::ReadLane(d, a, l) => vop3(0x360, r(d), enc(a), enc(l), 0),
        I::First(d, a) => vec![0x7E00_0000 | r(d) << 17 | 2 << 9 | enc(a)],
        I::Mbcnt(d, m) => {
            let mut v = vop3(0x365, r(d), enc(m), enc(K(0)), 0);
            if w64 {
                v.extend(vop3(0x366, r(d), r(m) + 1, enc(d), 0));
            }
            v
        }
        I::Store(v, off) => vec![0xDC70_8000 | off, r(v) << 8 | 2 << 16 | 1],
        I::Br(..) | I::Nop => vec![0xBF80_0000],
        I::Label(_) => vec![],
    }
}

/// The machine code, with `s_endpgm` at the end.
pub(super) fn assemble(p: &[I], w64: bool) -> Vec<u32> {
    let mut at = std::collections::HashMap::new();
    let mut n = 0usize;
    for &i in p {
        if let I::Label(l) = i {
            assert!(at.insert(l, n).is_none(), "label {l} twice");
        }
        n += one(i, w64).len();
    }
    let mut w = Vec::new();
    for &i in p {
        if let I::Br(c, l) = i {
            let op = match c {
                Cc::Always => 2,
                Cc::Scc0 => 4,
                Cc::Scc1 => 5,
                Cc::Vccz => 6,
                Cc::Vccnz => 7,
                Cc::Execz => 8,
                Cc::Execnz => 9,
            };
            let off = at[&l] as i64 - (w.len() as i64 + 1);
            w.push(0xBF80_0000 | op << 16 | (off as u32 & 0xFFFF));
        } else {
            w.extend(one(i, w64));
        }
    }
    w.push(0xBF81_0000);
    w
}

fn apply(op: Op, a: u64, b: u64) -> u64 {
    match op {
        And => a & b,
        Or => a | b,
        Xor => a ^ b,
        Andn2 => a & !b,
        Orn2 => a | !b,
        Nand => !(a & b),
        Nor => !(a | b),
        Xnor => !(a ^ b),
    }
}

/// One wave: `s0..` and each lane's `v0`; `store(lane's v1 + offset, value)` as it stores.
/// `None`: the program runs on and on.
pub(super) fn run(
    p: &[I],
    w64: bool,
    user: &[u32],
    v0: &[u32],
    mut store: impl FnMut(u32, u32),
) -> Option<()> {
    let lanes = if w64 { 64 } else { 32 };
    let mut s = [0u32; 256];
    s[..user.len()].copy_from_slice(user);
    let mut v = vec![[0u32; 32]; lanes];
    for (l, &x) in v0.iter().enumerate() {
        v[l][0] = x;
    }
    let all = if v0.len() >= 64 { !0u64 } else { (1 << v0.len()) - 1 };
    (s[126], s[127]) = (all as u32, if w64 { (all >> 32) as u32 } else { 0 });
    let mut scc = false;
    // Registers written so far: a program that reads another is not a case.
    let mut sdef = [false; 256];
    sdef[..user.len()].fill(true);
    (sdef[126], sdef[127]) = (true, true);
    let mut vdef = [0u64; 32];
    vdef[0] = all;
    let wave = if w64 { 64 } else { 32 };
    let k = |x: i32, n: u32| if n == 64 { x as i64 as u64 } else { u64::from(x as u32) };
    fn get(s: &[u32; 256], o: O, n: u32, k: impl Fn(i32, u32) -> u64) -> u64 {
        match o {
            S(c) => u64::from(s[c as usize]) | if n == 64 { u64::from(s[c as usize + 1]) << 32 } else { 0 },
            K(x) => k(x, n),
            V(_) => panic!("a scalar"),
        }
    }
    fn set(s: &mut [u32; 256], o: O, n: u32, x: u64) {
        let c = r(o) as usize;
        s[c] = x as u32;
        if n == 64 {
            s[c + 1] = (x >> 32) as u32;
        }
    }
    let full = |x: u64, n: u32| if n == 64 { x } else { x & 0xFFFF_FFFF };
    let mut pc = 0;
    let mut steps = 0;
    while pc < p.len() {
        steps += 1;
        if steps > 20_000 {
            return None;
        }
        let exec = get(&s, EXEC, wave, k);
        let on = |l: usize| exec >> l & 1 != 0;
        let src = |s: &[u32; 256], v: &Vec<[u32; 32]>, l: usize, o: O| match o {
            V(n) => v[l][n as usize],
            S(n) => s[n as usize],
            K(x) => x as u32,
        };
        let i = p[pc];
        pc += 1;
        if !defined(i, w64, &mut sdef, &mut vdef, exec, all, lanes as u32, &s) {
            return None;
        }
        match i {
            I::Lop(op, d, a, b) | I::LopW(op, _, d, a, b) => {
                let n = if let I::LopW(_, n, ..) = i { n } else { wave };
                let x = full(apply(op, get(&s, a, n, k), get(&s, b, n, k)), n);
                set(&mut s, d, n, x);
                scc = x != 0;
            }
            I::Mov(d, a) => {
                let x = get(&s, a, wave, k);
                set(&mut s, d, wave, x);
            }
            I::MovW(n, d, a) => {
                let x = get(&s, a, n, k);
                set(&mut s, d, n, x);
            }
            I::Not(d, a) => {
                let x = full(!get(&s, a, wave, k), wave);
                set(&mut s, d, wave, x);
                scc = x != 0;
            }
            I::Save(op, d, a) => {
                let x = full(apply(op, get(&s, a, wave, k), exec), wave);
                set(&mut s, d, wave, exec);
                set(&mut s, EXEC, wave, x);
                scc = x != 0;
            }
            I::Wrexec(d, a) => {
                let x = full(get(&s, a, wave, k) & !exec, wave);
                set(&mut s, d, wave, x);
                set(&mut s, EXEC, wave, x);
                scc = x != 0;
            }
            I::Cselect(d, a, b) => {
                let x = get(&s, if scc { a } else { b }, wave, k);
                set(&mut s, d, wave, x);
            }
            I::Wqm(d, a) => {
                let m = get(&s, a, wave, k);
                let mut x = 0;
                for q in 0..wave / 4 {
                    if m >> (4 * q) & 15 != 0 {
                        x |= 15 << (4 * q);
                    }
                }
                set(&mut s, d, wave, x);
                scc = x != 0;
            }
            I::Bcnt(d, a) => {
                let x = get(&s, a, wave, k).count_ones();
                set(&mut s, d, 32, u64::from(x));
                scc = x != 0;
            }
            I::Add(d, a, b) => {
                let x = get(&s, a, 32, k) + get(&s, b, 32, k);
                set(&mut s, d, 32, x);
                scc = x >> 32 != 0;
            }
            I::Scmp(c, a, b) => scc = cmp(c, get(&s, a, 32, k) as u32, get(&s, b, 32, k) as u32),
            I::MaskZero(a) => scc = get(&s, a, wave, k) == 0,
            I::Vcmp(c, _, a, b) | I::Vcmpx(c, a, b) => {
                let mut x = 0u64;
                for l in (0..lanes).filter(|&l| on(l)) {
                    x |= u64::from(cmp(c, src(&s, &v, l, a), src(&s, &v, l, b))) << l;
                }
                set(&mut s, if let I::Vcmp(_, d, ..) = i { d } else { EXEC }, wave, x);
            }
            I::Cnd(d, a, b, m) => {
                let m = get(&s, m, wave, k);
                for l in (0..lanes).filter(|&l| on(l)) {
                    v[l][r(d) as usize] = src(&s, &v, l, if m >> l & 1 != 0 { b } else { a });
                }
            }
            I::VMov(d, a) => {
                for l in (0..lanes).filter(|&l| on(l)) {
                    v[l][r(d) as usize] = src(&s, &v, l, a);
                }
            }
            I::VAdd(d, a, b) | I::VShl(d, a, b) | I::VAnd(d, a, b) | I::Fmac(d, a, b) => {
                for l in (0..lanes).filter(|&l| on(l)) {
                    let (x, y, z) = (src(&s, &v, l, a), src(&s, &v, l, b), v[l][r(d) as usize]);
                    v[l][r(d) as usize] = match i {
                        I::VAdd(..) => x.wrapping_add(y),
                        I::VShl(..) => y << (x & 31),
                        I::VAnd(..) => x & y,
                        _ => {
                            // (Only used on small whole floats.)
                            (f32::from_bits(x) * f32::from_bits(y) + f32::from_bits(z)).to_bits()
                        }
                    };
                }
            }
            I::Swap(d, a) => {
                for l in (0..lanes).filter(|&l| on(l)) {
                    v[l].swap(r(d) as usize, r(a) as usize);
                }
            }
            I::SdwaHi(d, a) => {
                for l in (0..lanes).filter(|&l| on(l)) {
                    let x = v[l][r(a) as usize];
                    let y = &mut v[l][r(d) as usize];
                    *y = *y & 0xFFFF | x << 16;
                }
            }
            I::DppMov(d, a, p) => {
                let old: Vec<u32> = v.iter().map(|x| x[r(a) as usize]).collect();
                for l in (0..lanes).filter(|&l| on(l)) {
                    let (from, fi) = match p {
                        Dpp::Shr(n, fi) => ((l as u32 & 15).checked_sub(n).map(|x| x as usize + (l & !15)), fi),
                        Dpp::Quad(q, fi) => (Some((l & !3) + q[l & 3] as usize), fi),
                    };
                    // An invalid source without bound_ctrl leaves the destination.
                    if let Some(f) = from.filter(|&f| fi || on(f)) {
                        v[l][r(d) as usize] = old[f];
                    }
                }
            }
            I::WriteLane(d, a, l) => {
                let l = src(&s, &v, 0, l) as usize & (lanes - 1);
                v[l][r(d) as usize] = get(&s, a, 32, k) as u32;
            }
            I::ReadLane(d, a, l) => {
                let l = src(&s, &v, 0, l) as usize & (lanes - 1);
                s[r(d) as usize] = v[l][r(a) as usize];
            }
            I::First(d, a) => {
                let l = if exec == 0 { 0 } else { exec.trailing_zeros() as usize };
                s[r(d) as usize] = v[l][r(a) as usize];
            }
            I::Mbcnt(d, m) => {
                let m = get(&s, m, wave, k);
                for l in (0..lanes).filter(|&l| on(l)) {
                    v[l][r(d) as usize] = (m & ((1u64 << l) - 1)).count_ones();
                }
            }
            I::Store(x, off) => {
                for l in (0..lanes).filter(|&l| on(l)) {
                    store(v[l][1] + off, v[l][r(x) as usize]);
                }
            }
            I::Br(c, l) => {
                let vcc = get(&s, VCC, wave, k);
                if match c {
                    Cc::Always => true,
                    Cc::Scc0 => !scc,
                    Cc::Scc1 => scc,
                    Cc::Vccz => vcc == 0,
                    Cc::Vccnz => vcc != 0,
                    Cc::Execz => exec == 0,
                    Cc::Execnz => exec != 0,
                } {
                    pc = p.iter().position(|&x| x == I::Label(l)).expect("label");
                }
            }
            I::Label(_) | I::Nop => {}
        }
    }
    Some(())
}

/// Whether all `i` reads was written (and what it writes is, from then on). SCC is not followed.
#[allow(clippy::too_many_arguments)]
fn defined(
    i: I,
    w64: bool,
    sdef: &mut [bool; 256],
    vdef: &mut [u64; 32],
    exec: u64,
    all: u64,
    lanes: u32,
    s: &[u32; 256],
) -> bool {
    let w = if w64 { 2 } else { 1 };
    let sr = |sdef: &[bool; 256], o: O, n: u32| match o {
        S(c) => (c..c + n).all(|c| sdef[c as usize]),
        _ => true,
    };
    // A lane operand: each active lane's, or the scalar.
    let lr = |sdef: &[bool; 256], vdef: &[u64; 32], o: O| match o {
        V(n) => exec & !vdef[n as usize] == 0,
        o => sr(sdef, o, 1),
    };
    let (reads, sw, vw): (bool, Option<(O, u32)>, Option<O>) = match i {
        I::Lop(_, d, a, b) | I::Cselect(d, a, b) => (sr(sdef, a, w) && sr(sdef, b, w), Some((d, w)), None),
        I::LopW(_, n, d, a, b) => (sr(sdef, a, n / 32) && sr(sdef, b, n / 32), Some((d, n / 32)), None),
        I::Mov(d, a) | I::Not(d, a) | I::Save(_, d, a) | I::Wrexec(d, a) | I::Wqm(d, a) => {
            (sr(sdef, a, w), Some((d, w)), None)
        }
        I::MovW(n, d, a) => (sr(sdef, a, n / 32), Some((d, n / 32)), None),
        I::Bcnt(d, a) => (sr(sdef, a, w), Some((d, 1)), None),
        I::Add(d, a, b) => (sr(sdef, a, 1) && sr(sdef, b, 1), Some((d, 1)), None),
        I::Scmp(_, a, b) => (sr(sdef, a, 1) && sr(sdef, b, 1), None, None),
        I::MaskZero(a) => (sr(sdef, a, w), None, None),
        I::Vcmp(_, d, a, b) => (lr(sdef, vdef, a) && lr(sdef, vdef, b), Some((d, w)), None),
        I::Vcmpx(_, a, b) => (lr(sdef, vdef, a) && lr(sdef, vdef, b), None, None),
        I::Cnd(d, a, b, m) => (lr(sdef, vdef, a) && lr(sdef, vdef, b) && sr(sdef, m, w), None, Some(d)),
        I::VMov(d, a) => (lr(sdef, vdef, a), None, Some(d)),
        I::VAdd(d, a, b) | I::VShl(d, a, b) | I::VAnd(d, a, b) => {
            (lr(sdef, vdef, a) && lr(sdef, vdef, b), None, Some(d))
        }
        I::Fmac(d, a, b) => (lr(sdef, vdef, a) && lr(sdef, vdef, b) && lr(sdef, vdef, d), None, Some(d)),
        I::Swap(d, a) => (lr(sdef, vdef, a) && lr(sdef, vdef, d), None, None),
        I::SdwaHi(d, a) => (lr(sdef, vdef, a) && lr(sdef, vdef, d), None, None),
        // (The lanes read: all of them, to be simple.)
        I::DppMov(d, a, _) => (vdef[r(a) as usize] & all == all, None, Some(d)),
        I::WriteLane(d, a, l) => {
            let ok = sr(sdef, a, 1) && sr(sdef, l, 1);
            let l = match l {
                S(c) => s[c as usize],
                K(x) => x as u32,
                V(_) => return false,
            };
            let bit = 1 << (l & (lanes - 1));
            if ok {
                vdef[r(d) as usize] |= bit;
            } else {
                vdef[r(d) as usize] &= !bit;
            }
            (true, None, None)
        }
        I::ReadLane(d, a, l) => {
            let ok = sr(sdef, l, 1);
            let x = match l {
                S(c) => s[c as usize],
                K(x) => x as u32,
                V(_) => return false,
            };
            // (An undefined dword moves on as one; its reads are what count.)
            sdef[r(d) as usize] = vdef[r(a) as usize] >> (x & (lanes - 1)) & 1 != 0;
            (ok, None, None)
        }
        I::First(d, a) => {
            let l = if exec == 0 { 0 } else { exec.trailing_zeros() };
            (vdef[r(a) as usize] >> l & 1 != 0, Some((d, 1)), None)
        }
        I::Mbcnt(d, m) => (sr(sdef, m, w), None, Some(d)),
        I::Store(x, _) => (lr(sdef, vdef, x), None, None),
        I::Br(Cc::Vccz | Cc::Vccnz, _) => (sr(sdef, VCC, w), None, None),
        I::Br(..) | I::Label(_) | I::Nop => (true, None, None),
    };
    if let Some((d, n)) = sw {
        for c in r(d)..r(d) + n {
            sdef[c as usize] = true;
        }
    }
    if let Some(V(n)) = vw {
        vdef[n as usize] |= exec;
    }
    reads
}

fn cmp(c: Cmp, a: u32, b: u32) -> bool {
    match c {
        Cmp::Lt => a < b,
        Cmp::Eq => a == b,
        Cmp::Le => a <= b,
        Cmp::Gt => a > b,
        Cmp::Ne => a != b,
        Cmp::Ge => a >= b,
    }
}
