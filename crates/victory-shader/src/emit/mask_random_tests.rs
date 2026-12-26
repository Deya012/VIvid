//! Lane masks read as numbers in lockstep (`lockstep.rs`), in random programs: nested per-lane ifs
//! and loops and wave-wide branches that write a few masks and read their dwords, translated and
//! run by the test executor (`bitcode::execute`), against a model of the console's wave (one EXEC,
//! whole registers). Some also read and write title memory, or pass values through LDS between
//! the group's barriers, and some write the masks' registers as numbers, one dword at a time too.

use super::bitcode::{TestProgram, Title};
use super::lower::{self, Parts};
use crate::native::{ComputeIo, HwStage, NativeProgram, RootParam, RootType, StageIo};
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
    /// `s_and`, `s_or`, `s_xor`, `s_andn2`, `s_orn2`, `s_nand`, `s_nor`, `s_xnor` (0 to 7).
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
    /// A dword of title memory into `v2`: thread `id ^ k`'s, or for the whole wave (`s_load`) `k`.
    Load(u32),
    Scalar(u32),
    /// `v2` to the thread's own dword of title memory, the second of two if set.
    Store(bool),
    /// `v2` to the thread's own LDS dword, and thread `id ^ k`'s dword into `v2`.
    Put,
    Get(u32),
    /// The group's barrier, only at the top.
    Barrier,
    /// A mask's register written as a number: one dword of it (0 or 1), by a literal, by a 32-bit
    /// operation of `Bin`'s on two masks' dwords, or by adding a constant to one.
    Num(usize, u32, u32),
    Half(u32, usize, u32, Src, Src),
    Add(usize, u32, Src, u32),
    /// `s_lshl` (or `s_lshr`), `s_bfm` and `s_load_dword(x2)` from title memory's dword.
    Shift(bool, usize, Src, u32),
    Bfm(usize, u32, u32),
    Fetch(usize, u32),
    /// `s_cselect` on how many lanes the condition holds for.
    Pick(Cond, u32, usize, Src, Src),
    /// The lane's own bit of a mask into `v2`, by `v_cndmask` or as a carry in.
    Use(usize, bool),
    /// An if on a mask, and a branch the whole wave takes if a mask is not 0.
    Masked { mask: usize, skip: bool, then: Vec<Stmt>, other: Vec<Stmt> },
    Any { mask: usize, then: Vec<Stmt> },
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

/// The memory statements a block may hold: title memory's, or one side of the LDS between two
/// barriers (each thread writes its own dword, or all only read).
#[derive(Clone, Copy, PartialEq)]
enum Memory {
    None,
    Title,
    Put,
    Get,
}

/// A statement that reads or writes a mask's register as a number, or uses a mask as one.
fn number(r: &mut Rng, wide: bool, memory: Memory, depth: u32, loops: u32) -> Stmt {
    let (d, half) = (r.mask(), if wide { r.below(2) as u32 } else { 0 });
    match r.below(if depth < 3 { 13 } else { 10 }) {
        0 => Stmt::Num(d, half, [5, 0xFFFF, 0x8000_0001, r.next() as u32][r.below(4) as usize]),
        1 => Stmt::Half(r.below(4) as u32, d, half, Src::M(r.mask()), r.src()),
        2 => Stmt::Add(d, half, Src::M(r.mask()), 1 + r.below(9) as u32),
        3 => Stmt::Shift(r.below(2) == 0, d, r.src(), r.below(if wide { 64 } else { 32 }) as u32),
        4 => Stmt::Bfm(d, r.below(32) as u32, r.below(32) as u32),
        5 if memory == Memory::Title => Stmt::Fetch(d, r.below(63) as u32),
        5 | 6 => Stmt::Pick(r.cond(), r.below(40) as u32, d, Src::M(r.mask()), r.src()),
        7 => Stmt::Bin(4 + r.below(4) as u32, d, Src::M(r.mask()), r.src()),
        8 | 9 => Stmt::Use(d, r.below(4) == 0),
        10 | 11 => {
            let (mut then, mut other) = (vec![], vec![]);
            block(r, Some(wide), memory, depth + 1, loops, &mut then);
            if r.below(2) == 0 {
                block(r, Some(wide), memory, depth + 1, loops, &mut other);
            }
            Stmt::Masked { mask: d, skip: r.below(3) != 0, then, other }
        }
        _ => {
            let mut then = vec![];
            block(r, Some(wide), memory, depth + 1, loops, &mut then);
            Stmt::Any { mask: d, then }
        }
    }
}

/// `numbers`: with [`number`]'s statements, of a wave64 program or not.
fn block(r: &mut Rng, numbers: Option<bool>, memory: Memory, depth: u32, loops: u32, out: &mut Vec<Stmt>) {
    for _ in 0..1 + r.below(3) {
        if let Some(wide) = numbers && r.below(2) == 0 {
            out.push(number(r, wide, memory, depth, loops));
            continue;
        }
        let d = r.mask();
        if memory != Memory::None && r.below(4) == 0 {
            let k = r.below(32) as u32;
            out.push(match (memory, r.below(3)) {
                (Memory::Put, _) => Stmt::Put,
                (Memory::Get, _) => Stmt::Get(k),
                (_, 0) => Stmt::Load(k),
                (_, 1) => Stmt::Scalar(k),
                _ => Stmt::Store(k & 1 != 0),
            });
        }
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
                block(r, numbers, memory, depth + 1, loops, &mut then);
                if r.below(2) == 0 {
                    block(r, numbers, memory, depth + 1, loops, &mut other);
                }
                Stmt::If { cond: r.cond(), skip: r.below(3) != 0, then, other }
            }
            14 => {
                let mut then = vec![];
                block(r, numbers, memory, depth + 1, loops, &mut then);
                Stmt::Wave { cond: r.cond(), more_than: r.below(40) as u32, then }
            }
            _ if loops < 2 => {
                let mut body = vec![];
                block(r, numbers, memory, depth + 1, loops + 1, &mut body);
                Stmt::Loop { reg: r.below(2) as usize, body }
            }
            _ => Stmt::Copy(d, Src::M(r.mask())),
        });
    }
}

/// One of: no memory, title memory, LDS.
fn program(seed: u64, numbers: Option<bool>) -> Vec<Stmt> {
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut out = vec![];
    match seed % 3 {
        0 => block(&mut r, numbers, Memory::None, 0, 0, &mut out),
        1 => block(&mut r, numbers, Memory::Title, 0, 0, &mut out),
        _ => {
            for _ in 0..1 + r.below(2) {
                out.push(Stmt::Put);
                block(&mut r, numbers, Memory::Put, 1, 0, &mut out);
                out.push(Stmt::Barrier);
                block(&mut r, numbers, Memory::Get, 1, 0, &mut out);
                out.push(Stmt::Barrier);
            }
        }
    }
    out.extend((0..MASKS).filter(|_| r.below(2) == 0).map(Stmt::Read).collect::<Vec<_>>());
    out.push(Stmt::Read(r.mask()));
    out
}

/// Whether `f` holds for a statement of `body`, inside others too.
fn any(body: &[Stmt], f: &dyn Fn(&Stmt) -> bool) -> bool {
    body.iter().any(|s| {
        f(s) || match s {
            Stmt::If { then, other, .. } => any(then, f) || any(other, f),
            Stmt::Masked { then, other, .. } => any(then, f) || any(other, f),
            Stmt::Wave { then, .. } | Stmt::Any { then, .. } => any(then, f),
            Stmt::Loop { body, .. } => any(body, f),
            _ => false,
        }
    })
}

// ---- the console's wave ----

/// `v3` to `v6` of thread `id`: what the conditions compare. Each 64 threads have others, so waves
/// take different branches and leave loops at different turns.
fn data(id: u32) -> [u32; 4] {
    let w = id >> 6;
    [(id & 3) + w, (id >> 2 & 7).checked_shr(2 * w).unwrap_or(0), (id & 63) + 32 * w, id.wrapping_mul(5) & 63]
}

/// Title memory's dword `i` before the program: threads read the first 64 and write the next.
fn title(i: u32) -> u32 {
    i.wrapping_mul(0x9E37_79B1) ^ 0x5A5A
}

/// What the group's waves share.
struct Shared {
    lds: [u32; 128],
    stored: std::collections::BTreeMap<usize, u32>,
}

/// `Bin`'s operations.
fn binary(op: u32, a: u64, b: u64) -> u64 {
    [a & b, a | b, a ^ b, a & !b, a | !b, !(a & b), !(a | b), !(a ^ b)][op as usize]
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
        self.take_each(|_| x);
    }
    fn take_each(&mut self, x: impl Fn(u32) -> u32) {
        for l in self.lanes_on() {
            self.v2[l] = self.v2[l].wrapping_mul(7).wrapping_add(x(self.first + l as u32));
        }
    }
    fn src(&self, s: Src) -> u64 {
        match s {
            Src::M(i) => self.m[i],
            Src::Exec => self.exec,
        }
    }
    fn lanes_on(&self) -> impl Iterator<Item = usize> + use<> {
        let exec = self.exec;
        (0..64).filter(move |l| exec >> l & 1 != 0)
    }
    /// Writes dword `half` of mask `d`.
    fn set(&mut self, d: usize, half: u32, x: u32) {
        self.m[d] = self.m[d] & !(0xFFFF_FFFF << (32 * half)) | u64::from(x) << (32 * half);
    }
    fn half(&self, s: Src, half: u32) -> u32 {
        (self.src(s) >> (32 * half)) as u32
    }
    /// Runs `then` with EXEC `on`, `other` with the rest of EXEC.
    fn split(&mut self, on: u64, skip: bool, then: &[Stmt], other: &[Stmt], shared: &mut Shared) {
        let save = self.exec;
        self.exec = on;
        if on != 0 || !skip {
            self.run(then, shared);
        }
        if !other.is_empty() {
            self.exec = save & !on;
            if self.exec != 0 || !skip {
                self.run(other, shared);
            }
        }
        self.exec = save;
    }
    fn run(&mut self, body: &[Stmt], shared: &mut Shared) {
        for s in body {
            match *s {
                Stmt::Cmp(d, c) => self.m[d] = self.cmp(c),
                Stmt::Const(d, on) => self.m[d] = if on { self.all() } else { 0 },
                Stmt::Copy(d, a) => self.m[d] = self.src(a),
                Stmt::Bin(op, d, a, b) => {
                    let (a, b) = (self.src(a), self.src(b));
                    self.m[d] = binary(op, a, b) & self.all();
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
                Stmt::Load(k) => self.take_each(|id| title((id ^ k) & 63)),
                Stmt::Scalar(k) => self.take(title(k)),
                Stmt::Store(second) => {
                    for l in self.lanes_on() {
                        let at = 64 + 128 * usize::from(second) + self.first as usize + l;
                        shared.stored.insert(at, self.v2[l]);
                    }
                }
                Stmt::Put => self.lanes_on().for_each(|l| shared.lds[self.first as usize + l] = self.v2[l]),
                Stmt::Get(k) => self.take_each(|id| shared.lds[(id ^ k) as usize]),
                Stmt::Barrier => unreachable!("only at the top"),
                Stmt::If { cond, skip, ref then, ref other } => {
                    self.split(self.cmp(cond), skip, then, other, shared);
                }
                Stmt::Masked { mask, skip, ref then, ref other } => {
                    self.split(self.m[mask] & self.exec, skip, then, other, shared);
                }
                Stmt::Any { mask, ref then } => {
                    if self.m[mask] != 0 {
                        self.run(then, shared);
                    }
                }
                Stmt::Num(d, half, x) => self.set(d, half, x),
                Stmt::Half(op, d, half, a, b) => {
                    let x = binary(op, self.half(a, half).into(), self.half(b, half).into());
                    self.set(d, half, x as u32);
                }
                Stmt::Add(d, half, a, k) => self.set(d, half, self.half(a, half).wrapping_add(k)),
                Stmt::Shift(left, d, a, n) => {
                    let a = self.src(a);
                    self.m[d] = if left { a << n } else { a >> n } & self.all();
                }
                Stmt::Bfm(d, w, o) => self.m[d] = ((1 << w) - 1) << o & self.all(),
                Stmt::Fetch(d, k) => self.m[d] = (u64::from(title(k + 1)) << 32 | u64::from(title(k))) & self.all(),
                Stmt::Pick(c, more_than, d, a, b) => {
                    self.m[d] = self.src(if self.cmp(c).count_ones() > more_than { a } else { b });
                }
                Stmt::Use(d, _) => {
                    let (m, first) = (self.m[d], self.first);
                    self.take_each(|id| (m >> (id - first)) as u32 & 1);
                }
                Stmt::Wave { cond, more_than, ref then } => {
                    if self.cmp(cond).count_ones() > more_than {
                        self.run(then, shared);
                    }
                }
                Stmt::Loop { reg, ref body } => {
                    let (save, mut brk, mut n) = (self.exec, 0u64, 0);
                    loop {
                        self.run(body, shared);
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

/// Each thread's `v2`, and the dwords of title memory written.
type Outcome = (Vec<u32>, std::collections::BTreeMap<usize, u32>);

fn model(body: &[Stmt], threads: u32, lanes: u32) -> Outcome {
    let mut shared = Shared { lds: [0; 128], stored: Default::default() };
    let mut waves: Vec<_> = (0..threads.div_ceil(lanes))
        .map(|w| {
            let on = lanes.min(threads - w * lanes);
            Wave { first: w * lanes, lanes, exec: !0 >> (64 - on), m: [0; MASKS], v2: [0; 64] }
        })
        .collect();
    for part in body.split(|s| matches!(s, Stmt::Barrier)) {
        waves.iter_mut().for_each(|w| w.run(part, &mut shared));
    }
    let v2 = waves.iter().flat_map(|w| w.v2[..lanes as usize].to_vec());
    (v2.take(threads as usize).collect(), shared.stored)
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
const ANDN2: [u32; 2] = [20, 21];

/// `v2 = v2 * 7 + s12`.
const TAKE: [u32; 3] = [
    0x340E_0483, // v_lshlrev_b32 v7, 3, v2
    0x4C04_0507, // v_sub_nc_u32 v2, v7, v2
    0x4A04_040C, // v_add_nc_u32 v2, s12, v2
];

/// `v2 = v2 * 7 + v8`.
const TAKE_V8: [u32; 3] = [TAKE[0], TAKE[1], 0x4A04_0508];

struct Asm {
    /// 1 in a wave64 program, 0 in a wave32 one.
    wide: usize,
    one_wave: bool,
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
    /// `v9` = 4 * (thread ^ `k`).
    fn address(&mut self, k: u32) {
        self.code.push(0x3A12_0000 | (128 + k)); // v_xor_b32 v9, k, v0
        self.code.push(0x3412_1282); // v_lshlrev_b32 v9, 2, v9
    }
    fn land(&mut self, from: usize) {
        let to = self.code.len();
        self.code[from - 1] |= (to as i64 - from as i64) as u32 & 0xFFFF;
    }
    /// SCC: whether `c` holds for more lanes than `k`.
    fn more_than(&mut self, c: Cond, k: u32) {
        self.cmp(c);
        self.code.push(sop1(BCNT[self.wide], 16, VCC));
        self.code.push(0xBF08_0000 | (128 + k) << 8 | 16); // s_cmp_gt_u32
    }
    /// `then` for the lanes in `mask`, `other` for the rest.
    fn split(&mut self, mask: u32, skip: bool, then: &[Stmt], other: &[Stmt]) {
        let (w, save) = (self.wide, 40 + 2 * self.saves);
        self.saves += 1;
        self.code.push(sop1(AND_SAVEEXEC[w], save, mask));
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
                    self.code.push(sop2(AND[w] + 2 * op, sreg(Src::M(d)), sreg(a), sreg(b)));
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
                Stmt::Load(k) => {
                    self.address(k);
                    self.code.extend([0xDC30_8000, 0x080E_0009]); // global_load_dword v8, v9, s[14:15]
                    self.code.extend(TAKE_V8);
                }
                Stmt::Scalar(k) => {
                    self.code.extend([0xF400_0307, 0xFA00_0000 | (k * 4)]); // s_load_dword s12, s[14:15], k * 4
                    self.code.extend(TAKE);
                }
                Stmt::Store(second) => {
                    self.address(0);
                    let offset = 256 + 512 * u32::from(second);
                    self.code.extend([0xDC70_8000 | offset, 0x000E_0209]); // global_store_dword v9, v2, s[14:15]
                }
                Stmt::Put => {
                    self.address(0);
                    self.code.extend([0xD834_0000, 0x0000_0209]); // ds_write_b32 v9, v2
                }
                Stmt::Get(k) => {
                    self.address(k);
                    self.code.extend([0xD8D8_0000, 0x0800_0009]); // ds_read_b32 v8, v9
                    self.code.extend(TAKE_V8);
                }
                // The console compiler leaves out the barrier of a group that is one wave.
                Stmt::Barrier if self.one_wave => {}
                Stmt::Barrier => self.code.push(0xBF8A_0000), // s_barrier
                Stmt::Num(d, half, x) => self.code.extend([sop1(MOV[0], sreg(Src::M(d)) + half, 255), x]),
                Stmt::Half(op, d, half, a, b) => {
                    self.code.push(sop2(AND[0] + 2 * op, sreg(Src::M(d)) + half, sreg(a) + half, sreg(b) + half));
                }
                Stmt::Add(d, half, a, k) => {
                    self.code.push(sop2(0, sreg(Src::M(d)) + half, sreg(a) + half, 128 + k)); // s_add_u32
                }
                Stmt::Shift(left, d, a, n) => {
                    let op = if left { 30 } else { 32 } + w as u32; // s_lshl, s_lshr
                    self.code.push(sop2(op, sreg(Src::M(d)), sreg(a), 128 + n));
                }
                Stmt::Bfm(d, bits, o) => self.code.push(sop2(36 + w as u32, sreg(Src::M(d)), 128 + bits, 128 + o)),
                Stmt::Fetch(d, k) => {
                    let d = sreg(Src::M(d));
                    self.code.extend([0xF400_0007 | (w as u32) << 18 | d << 6, 0xFA00_0000 | (k * 4)]);
                }
                Stmt::Pick(c, more_than, d, a, b) => {
                    self.more_than(c, more_than);
                    self.code.push(sop2(10 + w as u32, sreg(Src::M(d)), sreg(a), sreg(b))); // s_cselect
                }
                Stmt::Use(d, carry) => {
                    // v_cndmask_b32 v8, 0, 1, m, or v_add_co_ci_u32 v8, vcc, 0, 0, m
                    let (op, one) = if carry { (0xD528_6A08, 128) } else { (0xD501_0008, 129) };
                    self.code.extend([op, 128 | one << 9 | sreg(Src::M(d)) << 18]);
                    self.code.extend(TAKE_V8);
                }
                Stmt::If { cond, skip, ref then, ref other } => {
                    self.cmp(cond);
                    self.split(VCC, skip, then, other);
                }
                Stmt::Masked { mask, skip, ref then, ref other } => {
                    self.split(sreg(Src::M(mask)), skip, then, other);
                }
                Stmt::Any { mask, ref then } => {
                    let ne = [7, 0x13][w]; // s_cmp_lg_u32, s_cmp_lg_u64
                    self.code.push(0xBF00_8000 | ne << 16 | sreg(Src::M(mask)));
                    let past = self.branch(4);
                    self.emit(then);
                    self.land(past);
                }
                Stmt::Wave { cond, more_than, ref then } => {
                    self.more_than(cond, more_than);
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
        one_wave: threads <= lanes,
        code: vec![
            0xBE8E_0301, // s_mov_b32 s14, s1
            0xBE8F_0302, // s_mov_b32 s15, s2
            0x9308_FF03,
            threads * 4, // s_mul_i32 s8, s3, threads * 4
            0xBE82_0300, // s_mov_b32 s2, s0
            0xBE83_0380, // s_mov_b32 s3, 0
            0xF408_0101,
            0xFA00_0000, // s_load_dwordx4 s[4:7], s[2:3], 0
            0xBF8C_C07F, // s_waitcnt lgkmcnt(0)
            0x7E04_0280, // v_mov_b32 v2, 0
            0x3606_0083, // v_and_b32 v3, 3, v0
            0x2C08_0082, // v_lshrrev_b32 v4, 2, v0
            0x3608_0887, // v_and_b32 v4, 7, v4
            0x360A_00BF, // v_and_b32 v5, 63, v0
            0x340C_0082, // v_lshlrev_b32 v6, 2, v0
            0x4A0C_0106, // v_add_nc_u32 v6, v6, v0
            0x360C_0CBF, // v_and_b32 v6, 63, v6
            0x2C0E_0086, // v_lshrrev_b32 v7, 6, v0
            0x4A06_0707, // v_add_nc_u32 v3, v7, v3
            0x2C08_0907, // v_lshrrev_b32 v4, v7, v4
            0x2C08_0907, // v_lshrrev_b32 v4, v7, v4
            0x340E_0E85, // v_lshlrev_b32 v7, 5, v7
            0x4A0A_0B07, // v_add_nc_u32 v5, v7, v5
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
        // The output's table in s0, title memory's address in s[1:2]; the group's id is s3.
        layout: [(RootType::Table, 1, 0), (RootType::Constants, 2, 1)]
            .into_iter()
            .enumerate()
            .map(|(slot, (root, sgprs, user_data))| RootParam {
                root,
                table_offset_dwords: 0,
                sgprs,
                base_register: 0,
                user_data,
                slot: slot as u8,
            })
            .collect(),
        used: vec![],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 3 << 1 | 1 << 7 | u32::from(any(body, &|s| matches!(s, Stmt::Put))) << 15,
            threads: [threads, 1, 1],
        }),
        code: assemble(body, threads, lanes).iter().flat_map(|w| w.to_le_bytes()).collect(),
    }
}

/// The lanes' values of `body` in lockstep on the 32-lane host.
fn translated(body: &[Stmt], threads: u32, lanes: u32) -> Result<Outcome, ShaderError> {
    let program = lockstep(&native(body, threads, lanes))?;
    let run = |reverse| {
        const BASE: u64 = 0x12_3451_0000;
        let mut memory = Title { base: BASE, words: (0..64).map(|i| (i, title(i as u32))).collect() };
        let user = [0, BASE as u32, (BASE >> 32) as u32, 0];
        let v2 = program.run_with_title(threads as usize, &[], reverse, &user, &mut memory).output;
        (v2, memory.words.into_iter().filter(|w| w.0 >= 64).collect())
    };
    let out: Outcome = run(false);
    assert_eq!(out, run(true), "the same whichever thread runs first");
    Ok(out)
}

/// `native`, a compute program, in lockstep on the 32-lane host.
pub(super) fn lockstep(native: &NativeProgram) -> Result<TestProgram, ShaderError> {
    let p = ir::build(&native.code, native.wave64, native.vgprs)?;
    let fast = structure::structure(&p)?;
    let res = resource::track(&p, &native.layout, native.stage, Some(&fast))?;
    let io = io::raise(&p, native)?;
    let (q, st) = super::lockstep::structured(native, &p)?;
    let l = lower::lower_graphics_pruned(
        &Parts {
            atomic_lock_rounds: false,
            atomic_umax: false,
            halves_rendezvous: false,
            host_wave32: false,
            racy_minmax: false,
            uav_size_level0: false,
            native,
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
    Ok(l.values.expect("a test's program"))
}

fn check(threads: u32, lanes: u32) {
    for seed in 0..800 {
        let body = program(seed, (seed >= 400).then_some(lanes == 64));
        // A thread that is not there writes no LDS another could read.
        if !threads.is_multiple_of(lanes) && any(&body, &|s| matches!(s, Stmt::Get(_))) {
            continue;
        }
        let got = translated(&body, threads, lanes).unwrap_or_else(|e| panic!("{seed}: {e}: {body:?}"));
        assert_eq!(got, model(&body, threads, lanes), "{seed}: {body:?}");
    }
}

#[test]
fn a_wave64s_masks_read_as_numbers_are_the_consoles() {
    check(64, 64);
}

/// Groups that leave lanes out of their last wave: `s_not` of EXEC sets those lanes' bits.
#[test]
fn a_part_full_waves_masks_read_as_numbers_are_the_consoles() {
    for (threads, lanes) in [(48, 64), (32, 64), (20, 64), (20, 32), (48, 32)] {
        check(threads, lanes);
    }
}

/// One console wave, and two whose branches differ.
#[test]
fn a_wave32s_masks_read_as_numbers_are_the_consoles() {
    check(32, 32);
    check(64, 32);
}

/// Groups of several wave64 waves, each with its own program counter (`lower/synchronized.rs`). A
/// few that write a mask's dwords as numbers in an if stay refused, and over 256 threads those with
/// no loop, LDS or atomic.
#[test]
fn several_wave64s_masks_read_as_numbers_are_the_consoles() {
    for (threads, seeds, least) in [(128, 400, 300), (320, 240, 15)] {
        let mut right = 0;
        for seed in 0..seeds {
            let body = program(seed, (seed >= seeds / 2).then_some(true));
            // The model has title memory for 64 threads' reads, and LDS for 128.
            let beyond = |s: &Stmt| match s {
                Stmt::Load(_) => true,
                Stmt::Store(_) | Stmt::Put | Stmt::Get(_) => threads > 128,
                _ => false,
            };
            if any(&body, &beyond) {
                continue;
            }
            match translated(&body, threads, 64) {
                Ok(got) => {
                    assert_eq!(got, model(&body, threads, 64), "{seed}: {body:?}");
                    right += 1;
                }
                Err(e) => {
                    let e = e.to_string();
                    let known = ["an opaque lane mask", "lanes depend on its own value"];
                    let large = threads > 256 && !any(&body, &|s| matches!(s, Stmt::Loop { .. }));
                    let known = large && e.contains(lower::DIVERGENT_EXCHANGE)
                        || seed >= seeds / 2 && known.iter().any(|k| e.contains(k));
                    assert!(known, "{seed}: {e}: {body:?}");
                }
            }
        }
        assert!(right > least, "{threads} threads: {right}");
    }
}

/// A mask read where lanes that skipped its write join: refused lane by lane, so lockstep takes it
/// for full groups of one wave64 wave or several, but not where the last of several has lanes
/// missing (values were wrong there).
#[test]
fn a_wave64_mask_read_at_a_divergent_join_runs_in_lockstep() {
    let c = Cond { reg: 0, k: 2, not: false };
    let then = vec![Stmt::Bin(1, 0, Src::M(2), Src::Exec)];
    let body = [Stmt::If { cond: c, skip: true, then, other: vec![] }, Stmt::Read(0)];
    for threads in [64, 128, 256] {
        if let Err(e) = emitted(&body, threads, 64) {
            panic!("{threads} threads: {e}");
        }
    }
    let Err(e) = emitted(&body, 96, 64) else { panic!("translated") };
    assert!(e.to_string().contains("a lane mask read as data"), "{e}");
}

/// A mask one of whose dwords an instruction writes alone (on one path, or after the other): each
/// lane's bit is of the two numbers its registers hold, not of the mask the low dword came from.
#[test]
fn a_mask_whose_dwords_are_written_apart_is_the_numbers_in_them() {
    let c = Cond { reg: 1, k: 1, not: false };
    for body in [
        vec![Stmt::Add(3, 1, Src::M(3), 6), Stmt::Use(3, false)],
        vec![Stmt::Add(3, 1, Src::M(3), 6), Stmt::Use(3, true)],
        vec![
            Stmt::Masked { mask: 2, skip: false, then: vec![Stmt::Num(1, 1, 5)], other: vec![] },
            Stmt::Use(1, false),
        ],
        vec![Stmt::Any { mask: 2, then: vec![Stmt::Add(3, 0, Src::M(2), 1)] }, Stmt::Use(3, false)],
        vec![
            Stmt::Cmp(3, c),
            Stmt::Any { mask: 3, then: vec![Stmt::Add(3, 0, Src::M(0), 8)] },
            Stmt::Merge(2, 3, c),
            Stmt::Read(2),
        ],
        vec![
            Stmt::Bin(5, 3, Src::M(1), Src::Exec),
            Stmt::If { cond: c, skip: true, then: vec![Stmt::Add(3, 1, Src::M(3), 9)], other: vec![] },
            Stmt::Pick(c, 34, 2, Src::M(0), Src::M(3)),
            Stmt::Read(3),
        ],
        vec![
            Stmt::Bin(5, 0, Src::M(1), Src::Exec),
            Stmt::Masked {
                mask: 3,
                skip: true,
                then: vec![Stmt::Masked { mask: 1, skip: true, then: vec![Stmt::Num(0, 0, 65535)], other: vec![] }],
                other: vec![],
            },
            Stmt::Use(0, false),
            Stmt::Read(3),
            Stmt::Read(1),
        ],
    ] {
        assert_eq!(translated(&body, 64, 64).unwrap(), model(&body, 64, 64), "{body:?}");
    }
}

/// A mask joined with data where nothing else needs a thread's console lane: lockstep has it.
#[test]
fn a_wave32_join_of_a_mask_and_data_takes_the_lanes_bit() {
    for body in [
        vec![Stmt::Any { mask: 2, then: vec![Stmt::Add(2, 0, Src::M(2), 5)] }, Stmt::Use(2, false)],
        vec![Stmt::Num(1, 0, 65535), Stmt::Any { mask: 2, then: vec![Stmt::Use(1, false)] }],
    ] {
        assert_eq!(translated(&body, 64, 32).unwrap(), model(&body, 64, 32), "{body:?}");
    }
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

/// `body` as the title's programs are translated for a 32-lane host.
fn emitted(body: &[Stmt], threads: u32, lanes: u32) -> Result<super::HostShader, ShaderError> {
    let native = native(body, threads, lanes);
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
/// it for any number of waves, with title memory or LDS, but not where some waves may miss
/// a barrier or with both memories.
#[test]
fn a_wave32_mask_a_divergent_loop_leaves_is_read_in_lockstep() {
    let c = |reg, k| Cond { reg, k, not: true };
    let with = |more: &[Stmt]| {
        let then = vec![Stmt::Cmp(1, c(3, 3))];
        let body = vec![Stmt::If { cond: c(1, 6), skip: true, then, other: vec![] }];
        [&[Stmt::Loop { reg: 0, body }, Stmt::Read(1)], more].concat()
    };
    let title = [Stmt::Load(5), Stmt::Scalar(3), Stmt::Store(false)];
    let lds = [Stmt::Put, Stmt::Barrier, Stmt::Get(3)];
    for more in [&[][..], &title, &lds] {
        for threads in [20, 32, 48, 64, 128] {
            if let Err(e) = emitted(&with(more), threads, 32) {
                panic!("{threads} threads, {more:?}: {e}");
            }
        }
    }
    let missed = [Stmt::Wave { cond: c(3, 3), more_than: 30, then: vec![Stmt::Barrier] }];
    for more in [&missed[..], &[&title[..], &lds].concat()] {
        let Err(e) = emitted(&with(more), 64, 32) else { panic!("{more:?}: translated") };
        assert!(e.to_string().contains("a divergent join"), "{e}");
    }
}
