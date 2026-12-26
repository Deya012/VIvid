//! Lane masks read as numbers in lockstep (`lockstep.rs`), in random programs: nested per-lane ifs
//! and loops and wave-wide branches that write a few masks and read their dwords, translated and
//! run by the test executor (`bitcode::execute`), against a model of the console's wave (one EXEC,
//! whole registers).

use super::lower::{self, Parts};
use crate::native::{ComputeIo, HwStage, NativeProgram, StageIo};
use crate::{ShaderError, io, ir, resource, structure};

const EXEC: u32 = 126;
const VCC: u32 = 106;
const MASKS: usize = 4;

/// A per-lane condition: `v[reg] < k`, or `>=` where `not`.
#[derive(Clone, Copy, Debug)]
struct Cond {
    reg: usize,
    k: u32,
    not: bool,
}

/// A mask operand: a mask register or EXEC.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Src {
    M(usize),
    Exec,
}

#[derive(Clone, Debug)]
enum Stmt {
    /// `v_cmp`: the condition of the lanes in EXEC, 0 for the others.
    Cmp(usize, Cond),
    Const(usize, bool),
    Copy(usize, Src),
    /// `s_and`, `s_or`, `s_xor`, `s_andn2` (0 to 3).
    Bin(u32, usize, Src, Src),
    Not(usize, Src),
    /// The compiler's merge: `s_andn2 vcc, old, exec`, a compare, `s_or d`.
    Merge(usize, usize, Cond),
    /// `v2` of the lanes in EXEC takes both dwords.
    Read(usize),
    /// `v_readfirstlane_b32` of a compared register, taken into `v2` too.
    First(usize),
    /// `v_readlane_b32` of a compared register, that lane in EXEC or not, taken into `v2` too.
    Lane(usize, u32),
    If { cond: Cond, skip: bool, then: Vec<Stmt>, other: Vec<Stmt> },
    /// A branch the whole wave takes: on how many lanes the condition holds for.
    Wave { cond: Cond, more_than: u32, then: Vec<Stmt> },
    /// Each lane runs the body 1 to 4 times, by its own data.
    Loop { reg: usize, body: Vec<Stmt> },
}

/// xorshift64*.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        (self.next() >> 33) % n
    }
    fn mask(&mut self) -> usize {
        self.below(MASKS as u64) as usize
    }
    fn cond(&mut self) -> Cond {
        let reg = self.below(4) as usize;
        let top = [4, 8, 64, 64][reg];
        Cond { reg, k: 1 + self.below(top - 1) as u32, not: self.below(2) == 0 }
    }
    fn src(&mut self) -> Src {
        if self.below(3) == 0 { Src::Exec } else { Src::M(self.mask()) }
    }
}

fn block(r: &mut Rng, depth: u32, loops: u32, out: &mut Vec<Stmt>) {
    for _ in 0..1 + r.below(3) {
        let d = r.mask();
        out.push(match r.below(if depth < 3 { 16 } else { 11 }) {
            0 | 1 => Stmt::Cmp(d, r.cond()),
            2 => Stmt::Const(d, r.below(2) == 0),
            3 => Stmt::Copy(d, r.src()),
            4 | 5 => Stmt::Bin(r.below(4) as u32, d, Src::M(r.mask()), r.src()),
            6 => Stmt::Not(d, r.src()),
            7 => Stmt::Merge(d, r.mask(), r.cond()),
            8 => Stmt::Read(d),
            9 => Stmt::First(r.below(4) as usize),
            10 => Stmt::Lane(r.below(4) as usize, r.below(16) as u32),
            11..=13 => {
                let (mut then, mut other) = (vec![], vec![]);
                block(r, depth + 1, loops, &mut then);
                if r.below(2) == 0 {
                    block(r, depth + 1, loops, &mut other);
                }
                Stmt::If { cond: r.cond(), skip: r.below(3) != 0, then, other }
            }
            14 => {
                let mut then = vec![];
                block(r, depth + 1, loops, &mut then);
                Stmt::Wave { cond: r.cond(), more_than: r.below(40) as u32, then }
            }
            _ if loops < 2 => {
                let mut body = vec![];
                block(r, depth + 1, loops + 1, &mut body);
                Stmt::Loop { reg: r.below(2) as usize, body }
            }
            _ => Stmt::Copy(d, Src::M(r.mask())),
        });
    }
}

fn program(seed: u64) -> Vec<Stmt> {
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut out = vec![];
    block(&mut r, 0, 0, &mut out);
    out.extend((0..MASKS).filter(|_| r.below(2) == 0).map(Stmt::Read).collect::<Vec<_>>());
    out.push(Stmt::Read(r.mask()));
    out
}

// ---- the console's wave ----

/// `v3` to `v6` of thread `id`: what the conditions compare.
fn data(id: u32) -> [u32; 4] {
    [id & 3, id >> 2 & 7, id & 63, id.wrapping_mul(5) & 63]
}

struct Wave {
    first: u32,
    lanes: u32,
    exec: u64,
    m: [u64; MASKS],
    v2: [u32; 64],
}

impl Wave {
    fn all(&self) -> u64 {
        !0 >> (64 - self.lanes)
    }
    fn cmp(&self, c: Cond) -> u64 {
        (0..self.lanes)
            .filter(|&l| (data(self.first + l)[c.reg] < c.k) != c.not)
            .fold(0, |m, l| m | 1 << l)
            & self.exec
    }
    /// `v2 = v2 * 7 + x` in the lanes in EXEC.
    fn take(&mut self, x: u32) {
        for l in (0..64).filter(|l| self.exec >> l & 1 != 0) {
            self.v2[l] = self.v2[l].wrapping_mul(7).wrapping_add(x);
        }
    }
    fn src(&self, s: Src) -> u64 {
        match s {
            Src::M(i) => self.m[i],
            Src::Exec => self.exec,
        }
    }
    fn run(&mut self, body: &[Stmt]) {
        for s in body {
            match *s {
                Stmt::Cmp(d, c) => self.m[d] = self.cmp(c),
                Stmt::Const(d, on) => self.m[d] = if on { self.all() } else { 0 },
                Stmt::Copy(d, a) => self.m[d] = self.src(a),
                Stmt::Bin(op, d, a, b) => {
                    let (a, b) = (self.src(a), self.src(b));
                    self.m[d] = [a & b, a | b, a ^ b, a & !b][op as usize];
                }
                Stmt::Not(d, a) => self.m[d] = !self.src(a) & self.all(),
                Stmt::Merge(d, old, c) => self.m[d] = self.m[old] & !self.exec | self.cmp(c),
                Stmt::Read(d) => {
                    let m = self.m[d];
                    self.take((m as u32).wrapping_mul(3).wrapping_add(((m >> 32) as u32).wrapping_mul(5)));
                }
                // Lane 0 where EXEC is empty.
                Stmt::First(reg) => {
                    let lane = if self.exec == 0 { 0 } else { self.exec.trailing_zeros() };
                    self.take(data(self.first + lane)[reg]);
                }
                Stmt::Lane(reg, lane) => self.take(data(self.first + lane)[reg]),
                Stmt::If { cond, skip, ref then, ref other } => {
                    let save = self.exec;
                    self.exec = self.cmp(cond);
                    let on = self.exec;
                    if on != 0 || !skip {
                        self.run(then);
                    }
                    if !other.is_empty() {
                        self.exec = save & !on;
                        if self.exec != 0 || !skip {
                            self.run(other);
                        }
                    }
                    self.exec = save;
                }
                Stmt::Wave { cond, more_than, ref then } => {
                    if self.cmp(cond).count_ones() > more_than {
                        self.run(then);
                    }
                }
                Stmt::Loop { reg, ref body } => {
                    let (save, mut brk, mut n) = (self.exec, 0u64, 0);
                    loop {
                        self.run(body);
                        n += 1;
                        let out = (0..self.lanes).filter(|&l| data(self.first + l)[reg] & 3 < n);
                        brk |= out.fold(0, |m, l| m | 1 << l) & self.exec;
                        self.exec &= !brk;
                        if self.exec == 0 {
                            break;
                        }
                    }
                    self.exec = save;
                }
            }
        }
    }
}

fn model(body: &[Stmt], threads: u32, lanes: u32) -> Vec<u32> {
    (0..threads.div_ceil(lanes))
        .flat_map(|w| {
            let mut wave = Wave { first: w * lanes, lanes, exec: !0 >> (64 - lanes), m: [0; MASKS], v2: [0; 64] };
            wave.run(body);
            wave.v2[..lanes as usize].to_vec()
        })
        .collect()
}

// ---- its GFX10 code ----

fn sreg(s: Src) -> u32 {
    match s {
        Src::M(i) => 20 + 2 * i as u32,
        Src::Exec => EXEC,
    }
}
fn sop1(op: u32, dst: u32, src: u32) -> u32 {
    0xBE80_0000 | dst << 16 | op << 8 | src
}
fn sop2(op: u32, dst: u32, a: u32, b: u32) -> u32 {
    0x8000_0000 | op << 23 | dst << 16 | b << 8 | a
}
/// Opcodes, `_b32` then `_b64`.
const MOV: [u32; 2] = [3, 4];
const NOT: [u32; 2] = [7, 8];
const BCNT: [u32; 2] = [0x0F, 0x10];
const AND_SAVEEXEC: [u32; 2] = [0x3C, 0x24];
const AND: [u32; 2] = [14, 15];
const OR: [u32; 2] = [16, 17];
const XOR: [u32; 2] = [18, 19];
const ANDN2: [u32; 2] = [20, 21];

/// `v2 = v2 * 7 + s12`.
const TAKE: [u32; 3] = [
    0x340E_0483, // v_lshlrev_b32 v7, 3, v2
    0x4C04_0507, // v_sub_nc_u32 v2, v7, v2
    0x4A04_040C, // v_add_nc_u32 v2, s12, v2
];

struct Asm {
    /// 1 in a wave64 program, 0 in a wave32 one.
    wide: usize,
    code: Vec<u32>,
    /// Save registers in use (pairs from s40), loop counters (from v10).
    saves: u32,
    loops: u32,
}

impl Asm {
    /// `v_cmp_{gt,le}_u32 vcc, k, v[3 + reg]`.
    fn cmp(&mut self, c: Cond) {
        let op = if c.not { 0xC3 } else { 0xC4 };
        self.code.push(0x7C00_0000 | op << 17 | (3 + c.reg as u32) << 9 | (128 + c.k));
    }
    /// A branch laid out by `land`.
    fn branch(&mut self, op: u32) -> usize {
        self.code.push(0xBF80_0000 | op << 16);
        self.code.len()
    }
    fn land(&mut self, from: usize) {
        let to = self.code.len();
        self.code[from - 1] |= (to as i64 - from as i64) as u32 & 0xFFFF;
    }
    fn emit(&mut self, body: &[Stmt]) {
        let w = self.wide;
        for s in body {
            match *s {
                Stmt::Cmp(d, c) => {
                    self.cmp(c);
                    self.code.push(sop1(MOV[w], sreg(Src::M(d)), VCC));
                }
                Stmt::Const(d, on) => self.code.push(sop1(MOV[w], sreg(Src::M(d)), if on { 193 } else { 128 })),
                Stmt::Copy(d, a) => self.code.push(sop1(MOV[w], sreg(Src::M(d)), sreg(a))),
                Stmt::Bin(op, d, a, b) => {
                    self.code.push(sop2([AND, OR, XOR, ANDN2][op as usize][w], sreg(Src::M(d)), sreg(a), sreg(b)));
                }
                Stmt::Not(d, a) => self.code.push(sop1(NOT[w], sreg(Src::M(d)), sreg(a))),
                Stmt::Merge(d, old, c) => {
                    self.code.push(sop2(ANDN2[w], 36, sreg(Src::M(old)), EXEC));
                    self.cmp(c);
                    self.code.push(sop2(OR[w], sreg(Src::M(d)), 36, VCC));
                }
                Stmt::Read(d) => {
                    let m = sreg(Src::M(d));
                    self.code.extend([
                        0x9300_0000 | 12 << 16 | 131 << 8 | m, // s_mul_i32 s12, lo, 3
                        if w == 1 {
                            0x9300_0000 | 13 << 16 | 133 << 8 | (m + 1) // s_mul_i32 s13, hi, 5
                        } else {
                            0xBE8D_0380 // s_mov_b32 s13, 0
                        },
                        sop2(0, 12, 12, 13), // s_add_u32 s12, s12, s13
                    ]);
                    self.code.extend(TAKE);
                }
                Stmt::First(reg) => {
                    // v_readfirstlane_b32 s12, v[3 + reg]
                    self.code.push(0x7E00_0000 | 12 << 17 | 2 << 9 | (256 + 3 + reg as u32));
                    self.code.extend(TAKE);
                }
                Stmt::Lane(reg, lane) => {
                    // v_readlane_b32 s12, v[3 + reg], lane
                    self.code.extend([0xD760_000C, (128 + lane) << 9 | (256 + 3 + reg as u32)]);
                    self.code.extend(TAKE);
                }
                Stmt::If { cond, skip, ref then, ref other } => {
                    let save = 40 + 2 * self.saves;
                    self.saves += 1;
                    self.cmp(cond);
                    self.code.push(sop1(AND_SAVEEXEC[w], save, VCC));
                    let past = skip.then(|| self.branch(8));
                    self.emit(then);
                    if let Some(past) = past {
                        self.land(past);
                    }
                    if !other.is_empty() {
                        self.code.push(sop2(ANDN2[w], EXEC, save, EXEC));
                        let past = skip.then(|| self.branch(8));
                        self.emit(other);
                        if let Some(past) = past {
                            self.land(past);
                        }
                    }
                    self.code.push(sop1(MOV[w], EXEC, save));
                    self.saves -= 1;
                }
                Stmt::Wave { cond, more_than, ref then } => {
                    self.cmp(cond);
                    self.code.push(sop1(BCNT[w], 14, VCC));
                    self.code.push(0xBF08_0000 | (128 + more_than) << 8 | 14); // s_cmp_gt_u32
                    let past = self.branch(4);
                    self.emit(then);
                    self.land(past);
                }
                Stmt::Loop { reg, ref body } => {
                    let (save, brk) = (40 + 2 * self.saves, 42 + 2 * self.saves);
                    let (n, limit) = (10 + 2 * self.loops, 11 + 2 * self.loops);
                    self.saves += 2;
                    self.loops += 1;
                    self.code.extend([
                        sop1(MOV[w], save, EXEC),
                        sop1(MOV[w], brk, 128),
                        0x7E00_0280 | n << 17,                               // v_mov_b32 n, 0
                        0x3600_0083 | limit << 17 | (3 + reg as u32) << 9,   // v_and_b32 limit, 3, reg
                    ]);
                    let top = self.code.len();
                    self.emit(body);
                    self.code.extend([
                        0x4A00_0081 | n << 17 | n << 9,              // v_add_nc_u32 n, 1, n
                        0x7C00_0000 | 0xC1 << 17 | n << 9 | (256 + limit), // v_cmp_lt_u32 vcc, limit, n
                        sop2(OR[w], brk, brk, VCC),
                        sop2(ANDN2[w], EXEC, EXEC, brk),
                    ]);
                    let back = self.branch(9);
                    self.code[back - 1] |= (top as i64 - back as i64) as u32 & 0xFFFF;
                    self.code.push(sop1(MOV[w], EXEC, save));
                    self.loops -= 1;
                    self.saves -= 2;
                }
            }
        }
    }
}

fn assemble(body: &[Stmt], threads: u32, lanes: u32) -> Vec<u32> {
    let wide = usize::from(lanes == 64);
    let mut a = Asm {
        wide,
        code: vec![
            0xBE82_0300, // s_mov_b32 s2, s0
            0xBE83_0380, // s_mov_b32 s3, 0
            0xF408_0101,
            0xFA00_0000, // s_load_dwordx4 s[4:7], s[2:3], 0
            0x9308_FF01,
            threads * 4, // s_mul_i32 s8, s1, threads * 4
            0xBF8C_C07F, // s_waitcnt lgkmcnt(0)
            0x7E04_0280, // v_mov_b32 v2, 0
            0x3606_0083, // v_and_b32 v3, 3, v0
            0x2C08_0082, // v_lshrrev_b32 v4, 2, v0
            0x3608_0887, // v_and_b32 v4, 7, v4
            0x360A_00BF, // v_and_b32 v5, 63, v0
            0x340C_0082, // v_lshlrev_b32 v6, 2, v0
            0x4A0C_0106, // v_add_nc_u32 v6, v6, v0
            0x360C_0CBF, // v_and_b32 v6, 63, v6
        ],
        saves: 0,
        loops: 0,
    };
    a.code.extend((0..MASKS).map(|m| sop1(MOV[wide], sreg(Src::M(m)), 128)));
    a.emit(body);
    a.code.extend([
        0x3406_0082, // v_lshlrev_b32 v3, 2, v0
        0x4A06_0608, // v_add_nc_u32 v3, s8, v3
        0xE070_1000,
        0x8001_0203, // buffer_store_dword v2, v3, s[4:7], 0 offen
        0xBF81_0000, // s_endpgm
    ]);
    a.code
}

fn native(body: &[Stmt], threads: u32, lanes: u32) -> NativeProgram {
    NativeProgram {
        stage: HwStage::Cs,
        wave64: lanes == 64,
        vgprs: 256,
        layout: vec![crate::native::RootParam {
            root: crate::native::RootType::Table,
            table_offset_dwords: 0,
            sgprs: 1,
            base_register: 0,
            user_data: 0,
            slot: 0,
        }],
        used: vec![],
        io: StageIo::Cs(ComputeIo { rsrc2: 1 << 1 | 1 << 7, threads: [threads, 1, 1] }),
        code: assemble(body, threads, lanes).iter().flat_map(|w| w.to_le_bytes()).collect(),
    }
}

/// The lanes' values of `body` in lockstep on the 32-lane host.
fn translated(body: &[Stmt], threads: u32, lanes: u32) -> Result<Vec<u32>, ShaderError> {
    let native = native(body, threads, lanes);
    let p = ir::build(&native.code, native.wave64, native.vgprs)?;
    let fast = structure::structure(&p)?;
    let res = resource::track(&p, &native.layout, native.stage, Some(&fast))?;
    let io = io::raise(&p, &native)?;
    let q = super::lockstep::branches(&p);
    let st = structure::lockstep(&q)?;
    let l = lower::lower_graphics_pruned(
        &Parts {
            atomic_lock_rounds: false,
            atomic_umax: false,
            halves_rendezvous: false,
            host_wave32: false,
            racy_minmax: false,
            uav_size_level0: false,
            native: &native,
            p: &q,
            st: &st,
            io: &io,
            res: &res,
            inputs: vec![],
            outputs: vec![],
            prims: vec![],
            mesh_stride: 0,
            mesh_fit: Default::default(),
            atomic_locks: false,
            bias_as_gradients: false,
            narrow_waves: false,
            wave32_host: true,
            zero_copy_memory: true,
            memory_misses: false,
            rect_list: false,
            copy_params: [0; 32],
            bvh_no_hit: false,
            view_marks: false,
        },
        false,
        None,
        super::Options::default(),
    )?;
    let program = l.values.expect("a test's program");
    let values = program.run(threads as usize, &[], false).output;
    assert_eq!(values, program.run(threads as usize, &[], true).output, "the same in any order");
    Ok(values)
}

fn check(threads: u32, lanes: u32) {
    for seed in 0..400 {
        let body = program(seed);
        let got = translated(&body, threads, lanes).unwrap_or_else(|e| panic!("{seed}: {e}: {body:?}"));
        assert_eq!(got, model(&body, threads, lanes), "{seed}: {body:?}");
    }
}

#[test]
fn a_wave64s_masks_read_as_numbers_are_the_consoles() {
    check(64, 64);
}

/// One console wave, and two whose branches differ.
#[test]
fn a_wave32s_masks_read_as_numbers_are_the_consoles() {
    check(32, 32);
    check(64, 32);
}

/// A join only another join reads as a number (a copy of it in an if's else part, and a loop's
/// join brought to one inside the loop as data) is read while the joins are filled: each of its
/// edges brings its number too, not 0.
#[test]
fn a_join_read_only_by_a_later_join_brings_its_numbers() {
    let c = |reg, k, not| Cond { reg, k, not };
    let copied = vec![
        Stmt::If {
            cond: c(0, 1, true),
            skip: true,
            then: vec![Stmt::Cmp(3, c(0, 1, true))],
            other: vec![Stmt::Copy(1, Src::M(3))],
        },
        Stmt::Read(1),
    ];
    let merged = vec![
        Stmt::If {
            cond: c(2, 28, false),
            skip: true,
            then: vec![Stmt::Cmp(0, c(3, 55, false))],
            other: vec![Stmt::Merge(3, 0, c(3, 10, false))],
        },
        Stmt::Read(3),
    ];
    let looped = vec![
        Stmt::Loop {
            reg: 1,
            body: vec![Stmt::If {
                cond: c(1, 2, false),
                skip: true,
                then: vec![Stmt::Cmp(0, c(3, 37, false))],
                other: vec![],
            }],
        },
        Stmt::Bin(1, 2, Src::M(0), Src::M(3)),
        Stmt::Read(2),
    ];
    for body in [copied, merged, looped] {
        assert_eq!(translated(&body, 64, 64).unwrap(), model(&body, 64, 64), "{body:?}");
    }
}

/// `body` as the title's programs are translated for a 32-lane host, with LDS or not.
fn emitted(body: &[Stmt], threads: u32, lds: bool) -> Result<super::HostShader, ShaderError> {
    let mut native = native(body, threads, 32);
    if let StageIo::Cs(cs) = &mut native.io {
        cs.rsrc2 |= u32::from(lds) << 15;
    }
    let p = ir::build(&native.code, native.wave64, native.vgprs)?;
    let st = structure::structure(&p)?;
    let res = resource::track(&p, &native.layout, native.stage, Some(&st))?;
    let io = io::raise(&p, &native)?;
    let empty = [&b"DXBC"[..], &[0; 16], &[1, 0, 0, 0], &[32, 0, 0, 0], &[0; 4]].concat();
    let c = crate::dxbc::Container::parse(&empty)?;
    let options = super::Options { wave32_host: true, ..Default::default() };
    super::emit_with(&c, &native, &p, &st, &io, &res, options)
}

/// A loop writes a mask in an if some of its lanes skip: the lanes that left the loop hold what
/// the wave wrote last, which no lane's own path tells. Refused lane by lane, so lockstep takes
/// it for any number of full waves, but not with LDS.
#[test]
fn a_wave32_mask_a_divergent_loop_leaves_is_read_in_lockstep() {
    let c = |reg, k| Cond { reg, k, not: true };
    let then = vec![Stmt::Cmp(1, c(3, 3))];
    let body = [
        Stmt::Loop { reg: 0, body: vec![Stmt::If { cond: c(1, 6), skip: true, then, other: vec![] }] },
        Stmt::Read(1),
    ];
    for threads in [32, 64, 128] {
        if let Err(e) = emitted(&body, threads, false) {
            panic!("{threads} threads: {e}");
        }
    }
    for (threads, lds) in [(48, false), (64, true)] {
        let Err(e) = emitted(&body, threads, lds) else { panic!("{threads} threads, LDS {lds}: translated") };
        assert!(e.to_string().contains("a divergent join"), "{e}");
    }
}
