//! Lane masks and the numbers in them, in random programs: nested per-lane ifs and loops and
//! wave-wide branches that write a few masks and read their dwords, translated in lockstep
//! (`lockstep.rs`) or as `emit` picks, and run by the test executor (`bitcode::execute`), against
//! a model of the console's wave (one EXEC, whole registers). Some also read and write title
//! memory, or pass values through LDS between the group's barriers, and some write the masks'
//! registers as numbers, one dword at a time too. Then the forms that went wrong, written out.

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
    /// SCC of an operation of `Bin`'s, whose result nothing reads.
    Test(u32, Src, Src),
    /// What reads the SCC an earlier statement left: `s_cselect` and `s_cmov` of masks, a number into
    /// `v2`, and a branch taken if it is as said.
    Select(usize, Src, Src),
    Move(usize, Src),
    Flag,
    On { set: bool, then: Vec<Stmt> },
    /// Branches that keep SCC: one the whole wave takes if the condition holds for no lane (or for
    /// one, `none`), and an if by `v_cmpx`.
    Vote { cond: Cond, none: bool, then: Vec<Stmt> },
    Under { cond: Cond, then: Vec<Stmt> },
    /// An if on a mask, and a branch the whole wave takes if a mask is not 0.
    Masked { mask: usize, skip: bool, then: Vec<Stmt>, other: Vec<Stmt> },
    Any { mask: usize, then: Vec<Stmt> },
    If { cond: Cond, skip: bool, then: Vec<Stmt>, other: Vec<Stmt> },
    /// A branch the whole wave takes: on how many lanes the condition holds for.
    Wave { cond: Cond, more_than: u32, then: Vec<Stmt> },
    /// Each lane runs the body 1 to 4 times, by its own data.
    Loop { reg: usize, body: Vec<Stmt> },
}

/// xorshift64*, and whether the program has [`late`]'s statements.
struct Rng(u64, bool);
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

/// The SCC of a mask operation, most often read past a branch that keeps it.
fn late(r: &mut Rng, numbers: Option<bool>, memory: Memory, depth: u32, loops: u32, out: &mut Vec<Stmt>) {
    let inner = |r: &mut Rng| {
        let mut then = vec![];
        block(r, numbers, memory, depth + 1, loops, &mut then);
        then
    };
    if r.below(4) != 0 {
        out.push(Stmt::Test(r.below(8) as u32, Src::M(r.mask()), r.src()));
    }
    match r.below(if depth < 3 { 4 } else { 1 }) {
        0 => {}
        1 => out.push(Stmt::Under { cond: r.cond(), then: inner(r) }),
        _ => out.push(Stmt::Vote { cond: r.cond(), none: r.below(3) == 0, then: inner(r) }),
    }
    out.push(match r.below(if depth < 3 { 6 } else { 4 }) {
        0 => Stmt::Select(r.mask(), r.src(), r.src()),
        1 => Stmt::Move(r.mask(), r.src()),
        2 | 3 => Stmt::Flag,
        _ => Stmt::On { set: r.below(2) == 0, then: inner(r) },
    });
}

/// `numbers`: with [`number`]'s statements, of a wave64 program or not.
fn block(r: &mut Rng, numbers: Option<bool>, memory: Memory, depth: u32, loops: u32, out: &mut Vec<Stmt>) {
    for _ in 0..1 + r.below(3) {
        if r.1 && r.below(2) == 0 {
            late(r, numbers, memory, depth, loops, out);
            continue;
        }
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

/// One of: no memory, title memory, LDS. The first `each` seeds have neither [`number`]'s nor
/// [`late`]'s statements, the next the first, those after them the second and every other one both.
/// `wide`: for a wave64.
fn program(seed: u64, each: u64, wide: bool) -> Vec<Stmt> {
    let scc = seed >= 2 * each;
    let numbers = (if scc { seed & 1 != 0 } else { seed >= each }).then_some(wide);
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1, scc);
    let mut out = vec![];
    if scc {
        out.push(Stmt::Test(r.below(8) as u32, r.src(), r.src()));
    }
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
            Stmt::Wave { then, .. } | Stmt::Any { then, .. } | Stmt::On { then, .. } => any(then, f),
            Stmt::Vote { then, .. } | Stmt::Under { then, .. } => any(then, f),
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
    scc: bool,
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
    /// SCC of an operation whose result is `x`, and `x`.
    fn tested(&mut self, x: u64) -> u64 {
        self.scc = x != 0;
        x
    }
    /// `s_add_u32`.
    fn add(&mut self, a: u32, b: u32) -> u32 {
        let (x, carry) = a.overflowing_add(b);
        self.scc = carry;
        x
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
        self.exec = self.tested(on);
        if on != 0 || !skip {
            self.run(then, shared);
        }
        if !other.is_empty() {
            self.exec = self.tested(save & !on);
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
                    self.m[d] = self.tested(binary(op, a, b) & self.all());
                }
                Stmt::Not(d, a) => self.m[d] = self.tested(!self.src(a) & self.all()),
                Stmt::Merge(d, old, c) => self.m[d] = self.tested(self.m[old] & !self.exec | self.cmp(c)),
                Stmt::Read(d) => {
                    let m = self.m[d];
                    let x = self.add((m as u32).wrapping_mul(3), ((m >> 32) as u32).wrapping_mul(5));
                    self.take(x);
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
                    if self.tested(self.m[mask]) != 0 {
                        self.run(then, shared);
                    }
                }
                Stmt::Num(d, half, x) => self.set(d, half, x),
                Stmt::Half(op, d, half, a, b) => {
                    let x = binary(op, self.half(a, half).into(), self.half(b, half).into()) as u32;
                    self.scc = x != 0;
                    self.set(d, half, x);
                }
                Stmt::Add(d, half, a, k) => {
                    let x = self.add(self.half(a, half), k);
                    self.set(d, half, x);
                }
                Stmt::Shift(left, d, a, n) => {
                    let a = self.src(a);
                    self.m[d] = self.tested(if left { a << n } else { a >> n } & self.all());
                }
                Stmt::Bfm(d, w, o) => self.m[d] = ((1 << w) - 1) << o & self.all(),
                Stmt::Fetch(d, k) => self.m[d] = (u64::from(title(k + 1)) << 32 | u64::from(title(k))) & self.all(),
                Stmt::Pick(c, more_than, d, a, b) => {
                    self.scc = self.cmp(c).count_ones() > more_than;
                    self.m[d] = self.src(if self.scc { a } else { b });
                }
                Stmt::Use(d, _) => {
                    let (m, first) = (self.m[d], self.first);
                    self.take_each(|id| (m >> (id - first)) as u32 & 1);
                }
                Stmt::Test(op, a, b) => {
                    self.tested(binary(op, self.src(a), self.src(b)) & self.all());
                }
                Stmt::Select(d, a, b) => self.m[d] = self.src(if self.scc { a } else { b }),
                Stmt::Move(d, a) => self.m[d] = if self.scc { self.src(a) } else { self.m[d] },
                Stmt::Flag => self.take(if self.scc { 5 } else { 3 }),
                Stmt::On { set, ref then } => {
                    if self.scc == set {
                        self.run(then, shared);
                    }
                }
                Stmt::Vote { cond, none, ref then } => {
                    if (self.cmp(cond) == 0) == none {
                        self.run(then, shared);
                    }
                }
                Stmt::Under { cond, ref then } => {
                    let save = self.exec;
                    self.exec = self.cmp(cond);
                    if self.exec != 0 {
                        self.run(then, shared);
                    }
                    self.exec = save;
                }
                Stmt::Wave { cond, more_than, ref then } => {
                    self.scc = self.cmp(cond).count_ones() > more_than;
                    if self.scc {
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
                        self.exec = self.tested(self.exec & !brk);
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
            Wave { first: w * lanes, lanes, exec: !0 >> (64 - on), scc: false, m: [0; MASKS], v2: [0; 64] }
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
                Stmt::Test(op, a, b) => self.code.push(sop2(AND[w] + 2 * op, 36, sreg(a), sreg(b))),
                Stmt::Select(d, a, b) => self.code.push(sop2(10 + w as u32, sreg(Src::M(d)), sreg(a), sreg(b))),
                Stmt::Move(d, a) => self.code.push(sop1(5 + w as u32, sreg(Src::M(d)), sreg(a))), // s_cmov
                Stmt::Flag => {
                    self.code.push(sop2(10, 12, 133, 131)); // s_cselect_b32 s12, 5, 3
                    self.code.extend(TAKE);
                }
                Stmt::On { set, ref then } => {
                    let past = self.branch(if set { 4 } else { 5 });
                    self.emit(then);
                    self.land(past);
                }
                Stmt::Vote { cond, none, ref then } => {
                    self.cmp(cond);
                    let past = self.branch(if none { 7 } else { 6 });
                    self.emit(then);
                    self.land(past);
                }
                Stmt::Under { cond, ref then } => {
                    let save = 40 + 2 * self.saves;
                    self.saves += 1;
                    self.code.push(sop1(MOV[w], save, EXEC));
                    self.cmp(cond);
                    *self.code.last_mut().unwrap() += 0x10 << 17; // v_cmpx
                    let past = self.branch(8);
                    self.emit(then);
                    self.land(past);
                    self.code.push(sop1(MOV[w], EXEC, save));
                    self.saves -= 1;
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
    compute(assemble(body, threads, lanes), threads, lanes, any(body, &|s| matches!(s, Stmt::Put)))
}

fn compute(code: Vec<u32>, threads: u32, lanes: u32, lds: bool) -> NativeProgram {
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
            rsrc2: 3 << 1 | 1 << 7 | u32::from(lds) << 15,
            threads: [threads, 1, 1],
        }),
        code: code.iter().flat_map(|w| w.to_le_bytes()).collect(),
    }
}

/// The lanes' values of `body` in lockstep on the 32-lane host.
fn translated(body: &[Stmt], threads: u32, lanes: u32) -> Result<Outcome, ShaderError> {
    Ok(outcome(&lockstep(&native(body, threads, lanes))?, threads))
}

/// The lanes' values of `body` in the form `emit` gives it on the 32-lane host.
fn given(body: &[Stmt], threads: u32, lanes: u32) -> Result<Outcome, ShaderError> {
    emitted(body, threads, lanes)?;
    Ok(outcome(&super::LAST.take().expect("a translation"), threads))
}

fn outcome(program: &TestProgram, threads: u32) -> Outcome {
    outcome_of(program, threads, 0)
}

/// [`outcome`] in a dispatch of `count` threads (0: whole groups).
fn outcome_of(program: &TestProgram, threads: u32, count: u32) -> Outcome {
    let run = |reverse| {
        const BASE: u64 = 0x12_3451_0000;
        let mut memory = Title { base: BASE, words: (0..64).map(|i| (i, title(i as u32))).collect() };
        let user = [0, BASE as u32, (BASE >> 32) as u32, count];
        let v2 = program.run_with_title(threads as usize, &[], reverse, &user, &mut memory).output;
        (v2, memory.words.into_iter().filter(|w| w.0 >= 64).collect())
    };
    let out: Outcome = run(false);
    assert_eq!(out, run(true), "the same whichever thread runs first");
    out
}

/// `native`, a compute program, in lockstep on the 32-lane host.
pub(super) fn lockstep(native: &NativeProgram) -> Result<TestProgram, ShaderError> {
    let p = ir::build(&native.code, native.wave64, native.vgprs)?;
    let fast = structure::structure(&p)?;
    let res = resource::track(&p, &native.layout, native.stage, Some(&fast))?;
    let io = io::raise(&p, native)?;
    let (q, st) = super::lockstep::structured(native, &p, false)?;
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
        Some(&Default::default()),
    )?;
    Ok(l.values.expect("a test's program"))
}

fn check(threads: u32, lanes: u32) {
    for seed in 0..1200 {
        let body = program(seed, 400, lanes == 64);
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
    for (threads, each, least) in [(128, 200, 300), (320, 120, 15)] {
        let mut right = 0;
        for seed in 0..3 * each {
            let body = program(seed, each, true);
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
                        || seed >= each && known.iter().any(|k| e.contains(k));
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
    emit(&native(body, threads, lanes))
}

fn emit(native: &NativeProgram) -> Result<super::HostShader, ShaderError> {
    emit_as(native, super::Options { wave32_host: true, zero_copy_memory: true, ..Default::default() }, false)
}

/// `guess`: without [`super::Strict`].
fn emit_as(native: &NativeProgram, options: super::Options, guess: bool) -> Result<super::HostShader, ShaderError> {
    let p = ir::build(&native.code, native.wave64, native.vgprs)?;
    let st = structure::structure(&p)?;
    let res = resource::track(&p, &native.layout, native.stage, Some(&st))?;
    let io = io::raise(&p, native)?;
    let empty = [&b"DXBC"[..], &[0; 16], &[1, 0, 0, 0], &[32, 0, 0, 0], &[0; 4]].concat();
    let c = crate::dxbc::Container::parse(&empty)?;
    if guess {
        return super::emit_fast(&c, native, &p, &st, &io, &res, options, None, Default::default(), None);
    }
    super::emit_with(&c, native, &p, &st, &io, &res, options)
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

/// `body` as a compiler leaves it: a mask that an if, an else or a loop writes is written again
/// after it, and so is the SCC of an if where one is read. (Lanes that are off in a region the wave
/// runs keep the registers they had, not what the wave wrote: `structure/proof.rs`.)
fn tidy(body: &[Stmt]) -> Vec<Stmt> {
    let reads = |s: &Stmt| matches!(s, Stmt::Select(..) | Stmt::Move(..) | Stmt::Flag | Stmt::On { .. });
    tidied(body, any(body, &reads))
}

fn tidied(body: &[Stmt], late: bool) -> Vec<Stmt> {
    fn made(body: &[Stmt], to: &mut std::collections::BTreeSet<usize>) {
        for s in body {
            match s {
                Stmt::Cmp(d, _) | Stmt::Const(d, _) | Stmt::Copy(d, _) | Stmt::Bin(_, d, ..) | Stmt::Not(d, _)
                | Stmt::Merge(d, ..) | Stmt::Num(d, ..) | Stmt::Half(_, d, ..) | Stmt::Add(d, ..)
                | Stmt::Shift(_, d, ..) | Stmt::Bfm(d, ..) | Stmt::Fetch(d, _) | Stmt::Pick(_, _, d, ..)
                | Stmt::Select(d, ..) | Stmt::Move(d, _) => {
                    to.insert(*d);
                }
                Stmt::Masked { then, other, .. } | Stmt::If { then, other, .. } => {
                    made(then, to);
                    made(other, to);
                }
                Stmt::Any { then, .. } | Stmt::Wave { then, .. } | Stmt::Loop { body: then, .. } => made(then, to),
                Stmt::On { then, .. } | Stmt::Vote { then, .. } | Stmt::Under { then, .. } => made(then, to),
                _ => {}
            }
        }
    }
    let again = |of: &[&[Stmt]]| {
        let mut to = Default::default();
        of.iter().for_each(|b| made(b, &mut to));
        to.into_iter().map(|d| Stmt::Copy(d, Src::Exec)).collect::<Vec<_>>()
    };
    let writes_scc = |s: &Stmt| {
        matches!(
            s,
            Stmt::Bin(..) | Stmt::Not(..) | Stmt::Merge(..) | Stmt::Read(_) | Stmt::Half(..) | Stmt::Add(..)
                | Stmt::Shift(..) | Stmt::Pick(..) | Stmt::Test(..) | Stmt::If { .. } | Stmt::Masked { .. }
                | Stmt::Any { .. } | Stmt::Wave { .. } | Stmt::Loop { .. }
        )
    };
    let scc = |of: &[&[Stmt]]| {
        (late && of.iter().any(|b| any(b, &writes_scc))).then_some(Stmt::Test(0, Src::Exec, Src::Exec))
    };
    let tidy = |body: &[Stmt]| tidied(body, late);
    let after = |then: &[Stmt], other: &[Stmt]| {
        if other.is_empty() { vec![] } else { [again(&[then]), tidy(other)].concat() }
    };
    let mut out = Vec::new();
    for s in body {
        match *s {
            Stmt::Masked { mask, skip, ref then, ref other } => {
                out.push(Stmt::Masked { mask, skip, then: tidy(then), other: after(then, other) });
                out.extend(again(&[then, other]));
                out.extend(scc(&[then, other]));
            }
            Stmt::If { cond, skip, ref then, ref other } => {
                out.push(Stmt::If { cond, skip, then: tidy(then), other: after(then, other) });
                out.extend(again(&[then, other]));
                out.extend(scc(&[then, other]));
            }
            Stmt::Under { cond, ref then } => {
                out.push(Stmt::Under { cond, then: tidy(then) });
                out.extend(again(&[then]));
                out.extend(scc(&[then]));
            }
            Stmt::On { set, ref then } => out.push(Stmt::On { set, then: tidy(then) }),
            Stmt::Vote { cond, none, ref then } => out.push(Stmt::Vote { cond, none, then: tidy(then) }),
            Stmt::Loop { reg, ref body } => {
                out.push(Stmt::Loop { reg, body: tidy(body) });
                out.extend(again(&[body]));
            }
            Stmt::Any { mask, ref then } => out.push(Stmt::Any { mask, then: tidy(then) }),
            Stmt::Wave { cond, more_than, ref then } => {
                out.push(Stmt::Wave { cond, more_than, then: tidy(then) });
            }
            ref s => out.push(s.clone()),
        }
    }
    out
}

/// Whichever form a program is given, lane by lane or in lockstep, its values are the console's.
#[test]
fn the_form_a_program_is_given_has_the_consoles_values() {
    for (threads, lanes) in [(64u32, 32), (64, 64), (48, 64), (128, 64)] {
        let mut right = 0;
        for seed in 0..1200 {
            let body = tidy(&program(seed, 400, lanes == 64));
            if !threads.is_multiple_of(lanes) && any(&body, &|s| matches!(s, Stmt::Get(_)))
                || threads > 64 && any(&body, &|s| matches!(s, Stmt::Load(_)))
            {
                continue;
            }
            // Lockstep refuses a few masks whose dwords are written apart: such a program keeps the
            // values it had, right or not.
            let kept = || seed >= 800 && threads > 64 && translated(&body, threads, lanes).is_err();
            match given(&body, threads, lanes) {
                Ok(got) if got != model(&body, threads, lanes) => {
                    assert!(kept(), "{threads}/{lanes} {seed}: {body:?}");
                    continue;
                }
                Ok(_) => {}
                Err(e) => {
                    let e = e.to_string();
                    let known = ["an opaque lane mask", "loop exchange inside an instruction guard", "on its own value"];
                    assert!(threads > 64 && known.iter().any(|k| e.contains(k)), "{seed}: {e}: {body:?}");
                    continue;
                }
            }
            right += 1;
        }
        assert!(right > 500, "{threads}/{lanes}: {right}");
    }
}

/// Forms that translated lane by lane to other values than the console's, or nearly did.
#[test]
fn a_program_whose_lanes_would_differ_from_the_wave_has_the_consoles_values() {
    use Src::{Exec, M};
    let c = |reg, k, not| Cond { reg, k, not };
    let masked = |mask, then, other| Stmt::Masked { mask, skip: true, then, other };
    let any = |mask, then| Stmt::Any { mask, then };
    let looped = |body| Stmt::Loop { reg: 1, body };
    let halved = Stmt::If {
        cond: c(0, 1, false),
        skip: true,
        then: vec![Stmt::Bin(3, 3, M(2), M(3))],
        other: vec![
            Stmt::Half(0, 1, 1, M(3), Exec),
            Stmt::Loop {
                reg: 0,
                body: vec![
                    masked(3, vec![Stmt::Use(1, false)], vec![Stmt::Copy(2, M(3)), Stmt::Read(3)]),
                    Stmt::Bin(0, 1, M(3), M(1)),
                ],
            },
        ],
    };
    let inner = |then| Stmt::Loop { reg: 0, body: then };
    for (threads, lanes, body) in [
        // Lanes that left the loop are in the mask's number.
        (64, 32, vec![looped(vec![Stmt::Not(3, Exec), Stmt::Read(3)])]),
        (64, 32, vec![looped(vec![Stmt::Read(1), Stmt::Merge(1, 1, c(2, 36, true))])]),
        // And in what a branch tests.
        (64, 32, tidy(&[Stmt::Loop { reg: 0, body: vec![
            Stmt::Scalar(1),
            Stmt::Bin(3, 3, M(2), Exec),
            Stmt::Cmp(2, c(0, 1, true)),
            any(3, vec![Stmt::First(0)]),
        ] }])),
        // So are those a part-full group lacks.
        (48, 64, vec![Stmt::First(0), Stmt::Not(0, Exec), Stmt::Read(0)]),
        (48, 64, vec![Stmt::Not(0, Exec), Stmt::Lane(1, 8), Stmt::Read(0)]),
        (48, 32, vec![Stmt::Not(0, Exec), Stmt::Read(0)]),
        // A branch the wave takes, for lanes whose own bit is off.
        (64, 32, vec![Stmt::Merge(1, 3, c(2, 35, false)), any(1, vec![masked(0, vec![], vec![Stmt::First(2)])])]),
        (64, 32, vec![
            masked(3, vec![], vec![Stmt::Bin(2, 0, M(2), M(1))]),
            any(0, vec![Stmt::Add(0, 0, M(1), 6)]),
            any(0, vec![Stmt::Lane(3, 4)]),
        ]),
        // A wave64 mask one of whose dwords is written alone.
        (64, 64, vec![Stmt::Add(3, 1, M(3), 6), Stmt::Use(3, false), Stmt::First(1)]),
        (128, 64, vec![Stmt::Add(0, 1, M(1), 5), Stmt::Use(0, false)]),
        (128, 64, vec![Stmt::Half(1, 2, 1, M(1), Exec), masked(2, vec![Stmt::Lane(3, 6)], vec![])]),
        // The same in a mask made from it, which only a select reads.
        (64, 64, vec![Stmt::Add(3, 1, M(0), 9), Stmt::Bin(7, 1, M(2), M(3)), Stmt::Use(1, false)]),
        // The same through a scalar select and a join.
        (64, 64, vec![
            Stmt::Add(3, 1, M(0), 4),
            Stmt::Lane(2, 10),
            Stmt::Pick(c(0, 1, true), 22, 1, M(3), Exec),
            Stmt::Read(1),
        ]),
        (64, 64, vec![Stmt::First(0), Stmt::Add(2, 1, M(2), 9), Stmt::Bin(2, 1, M(2), Exec), Stmt::Read(1)]),
        (128, 64, vec![Stmt::Add(3, 1, M(3), 2), Stmt::Bin(2, 2, M(3), Exec), Stmt::Read(2)]),
        // And as data, by the bits of what is made from it.
        (128, 64, vec![Stmt::Add(0, 1, M(1), 5), Stmt::Pick(c(1, 7, false), 0, 3, M(0), Exec), Stmt::Read(3)]),
        (64, 64, tidy(std::slice::from_ref(&halved))),
        (64, 64, vec![any(2, vec![Stmt::Bin(3, 3, M(3), M(1))]), Stmt::Add(3, 1, M(0), 1), Stmt::Use(3, false)]),
        (48, 64, vec![halved]),
        // One low dword with two high ones: the per-lane form is not even made (it panicked).
        (64, 64, vec![Stmt::Wave { cond: c(1, 2, false), more_than: 24, then: vec![
            Stmt::Use(1, false),
            any(0, vec![Stmt::Num(1, 1, 5)]),
            Stmt::Merge(0, 1, c(0, 1, false)),
        ] }]),
        // One high dword with two low ones: its number is the later mask's ballot, and a join reads
        // it before that (the module's writer panicked).
        (64, 64, vec![masked(2, vec![Stmt::Lane(0, 4)], vec![masked(2, vec![
            Stmt::Copy(0, Exec),
            any(2, vec![Stmt::Add(0, 0, M(1), 7), Stmt::Merge(2, 0, c(1, 4, false))]),
            Stmt::Half(1, 3, 1, M(3), M(0)),
            Stmt::Pick(c(3, 56, false), 33, 3, M(0), Exec),
        ], vec![])])]),
        // A loaded mask has bits for the lanes a part-full group lacks, and so has a test of one.
        (48, 64, vec![Stmt::Fetch(1, 6), Stmt::Merge(3, 1, c(1, 5, true)), Stmt::Read(3)]),
        (48, 64, vec![
            Stmt::Bin(6, 1, M(3), Exec),
            Stmt::If { cond: c(0, 1, true), skip: false, then: vec![any(1, vec![Stmt::First(0)])], other: vec![] },
        ]),
        // A mask read as a number through a join the structure takes for data.
        (64, 64, vec![masked(0, vec![], vec![Stmt::Cmp(3, c(2, 42, false))]), Stmt::Read(3)]),
        // A number that is a mask on the loop's next trip.
        (64, 32, vec![looped(vec![inner(vec![Stmt::Use(0, false)]), Stmt::Bfm(0, 10, 3)])]),
        (64, 32, vec![looped(vec![inner(vec![Stmt::Use(0, false)]), Stmt::Const(0, true)])]),
        // The mask a loop is entered with, beside the one its back edge brings.
        (64, 32, vec![
            Stmt::Not(1, Exec),
            looped(vec![looped(vec![masked(3, vec![Stmt::First(1)], vec![]), Stmt::Copy(3, M(1))]), Stmt::Copy(3, Exec)]),
        ]),
        // A mask changed in code some lanes skip, whose bits for them are the wave's.
        (64, 32, vec![Stmt::If { cond: c(1, 2, false), skip: false, other: vec![], then: vec![
            Stmt::Num(0, 0, 0x31E_7533),
            Stmt::Copy(1, Exec),
            any(1, vec![Stmt::Copy(1, M(0))]),
            Stmt::Read(1),
        ] }]),
        // A mask made of EXEC where more lanes were in it than at the branch.
        (64, 32, vec![Stmt::Copy(0, Exec), Stmt::Copy(2, Exec), Stmt::Use(0, false), Stmt::If {
            cond: c(3, 49, true),
            skip: true,
            then: vec![],
            other: vec![Stmt::Bin(2, 2, M(2), Exec), any(2, vec![Stmt::First(1)])],
        }]),
    ] {
        let got = given(&body, threads, lanes).unwrap_or_else(|e| panic!("{e}: {body:?}"));
        assert_eq!(got, model(&body, threads, lanes), "{threads}/{lanes}: {body:?}");
    }
}

/// What a join or a carry in brings of a register that is no mask there, or a mask only the wave's
/// path tells: lockstep's to answer, and still translated on a host without it.
#[test]
fn a_bit_that_is_a_guess_goes_to_lockstep_and_refuses_no_program() {
    let c = |reg, k, not| Cond { reg, k, not };
    let iff = |cond, then, other| Stmt::If { cond, skip: true, then, other };
    let merge = iff(c(1, 3, true), vec![Stmt::Merge(2, 3, c(3, 50, true))], vec![]);
    for body in [
        vec![Stmt::Add(2, 0, Src::M(2), 8), iff(c(1, 3, false), vec![Stmt::Const(2, true)], vec![merge]), Stmt::Use(2, false)],
        vec![Stmt::Const(2, true), Stmt::Masked {
            mask: 2,
            skip: true,
            then: vec![Stmt::Shift(false, 2, Src::M(3), 16)],
            other: vec![Stmt::Use(2, true)],
        }],
        // The compare writes 0 for the lanes that skip it, where the wave comes to it.
        vec![
            Stmt::Const(3, true),
            iff(c(3, 35, true), vec![iff(c(2, 36, false), vec![Stmt::Cmp(3, c(0, 2, true))], vec![])], vec![]),
            Stmt::Use(3, false),
        ],
        // A register an if leaves changed, in a program whose carry in is a constant mask.
        vec![Stmt::Const(1, true), Stmt::Use(1, true), iff(c(1, 6, false), vec![], vec![Stmt::Bfm(3, 19, 6)]), Stmt::Read(3)],
    ] {
        for (threads, lanes) in [(32, 32), (64, 32), (64, 64)] {
            let got = given(&body, threads, lanes).unwrap_or_else(|e| panic!("{e}: {body:?}"));
            assert_eq!(got, model(&body, threads, lanes), "{threads}/{lanes}: {body:?}");
            for host_wave32 in [false, true] {
                let host = super::Options { host_wave32, ..Default::default() };
                let r = emit_as(&native(&body, threads, lanes), host, false);
                assert!(r.is_ok(), "{threads}/{lanes}: {:?}: {body:?}", r.err());
            }
        }
    }
}

/// The same in pixel programs, which have no lockstep: a register an outer if's skip brings data in
/// is read as no mask, and all lanes that a loop's masks keep for the lanes off stay on.
#[test]
fn a_pixel_programs_join_of_a_mask_and_data_is_not_refused() {
    let c = |reg, k, not| Cond { reg, k, not };
    let iff = |cond, then| Stmt::If { cond, skip: true, then, other: vec![] };
    let inner = || iff(c(1, 10, false), vec![iff(c(1, 5, false), vec![Stmt::Cmp(2, c(1, 3, false))])]);
    let looped = Stmt::Loop { reg: 1, body: vec![Stmt::Merge(0, 0, c(2, 36, false))] };
    for lanes in [32, 64] {
        for body in [
            vec![Stmt::Num(2, 0, 5), Stmt::Num(2, 1, 5), inner(), Stmt::Use(2, false)],
            vec![Stmt::Const(0, true), iff(c(0, 9, false), vec![looped.clone()]), Stmt::Use(0, false)],
        ] {
            let whole = assemble(&body, 64, lanes);
            let start = [0xBEFC_0300, 0xC802_0002]; // s_mov_b32 m0, s0; v_interp_mov_f32 v0, p0, attr0.x
            let end = [0xF800_180F, 0x0202_0202, 0xBF81_0000]; // exp mrt0 v2, v2, v2, v2; s_endpgm
            let code = [&start[..], &whole[9..whole.len() - 5], &end].concat();
            let code: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
            let c = super::graphics::container(HwStage::Ps, &code, &[0; 0x10]).unwrap();
            let options = super::Options { wave32_host: true, zero_copy_memory: true, ..Default::default() };
            super::translate_with(&c, options).unwrap_or_else(|e| panic!("{lanes}: {e}: {body:?}"));
            let got = super::LAST.take().unwrap().run(64, &[], false).output;
            assert_eq!(got, model(&body, 64, lanes).0, "{lanes}: {body:?}");
        }
    }
}

/// Refused with the console's lanes and in lockstep (both memories): translated still, as before.
#[test]
fn a_program_refused_every_other_way_keeps_its_guesses() {
    let c = |reg, k, not| Cond { reg, k, not };
    let end = [Stmt::Put, Stmt::Store(false)];
    let inner = vec![Stmt::Pick(c(1, 5, false), 6, 1, Src::M(0), Src::M(2)), Stmt::Shift(false, 2, Src::M(0), 0)];
    let then = vec![Stmt::Half(3, 2, 0, Src::M(3), Src::Exec)];
    let other = vec![Stmt::Loop { reg: 0, body: inner }];
    for (threads, lanes, body) in [
        (128, 64, [Stmt::Any { mask: 2, then: vec![Stmt::Cmp(1, c(1, 2, true))] }, Stmt::Read(1)]),
        (64, 32, [Stmt::Masked { mask: 0, skip: true, then, other }, Stmt::Read(1)]),
        (
            96,
            64,
            [
                Stmt::Masked {
                    mask: 0,
                    skip: true,
                    then: vec![Stmt::Use(2, true)],
                    other: vec![Stmt::Not(3, Src::Exec)],
                },
                Stmt::Read(3),
            ],
        ),
    ] {
        let body = [&body[..], &end].concat();
        if let Err(e) = emitted(&body, threads, lanes) {
            panic!("{threads}/{lanes}: {e}: {body:?}");
        }
    }
}

/// The console's lanes of a wave64 ask for 64-lane host waves, unless the host splits them. One that
/// has none, and does not split (D3DMetal, which then runs nothing), keeps the guess.
#[test]
fn a_host_without_wide_waves_is_not_asked_for_them() {
    let form = [
        sop1(3, 46, 128), // s_mov_b32 s46, 0
        sop2(AND[1] + 4, 42, 20, 22), // s_xor_b64 s[42:43], s[20:21], s[22:23]
        0x7D88_128A,                  // v_cmp_gt_u32 vcc, 10, v9
        sop1(MOV[1], 20, VCC),
        sop2(0, 46, 46, 129), // s_add_u32 s46, s46, 1
        0xBF0A_822E,          // s_cmp_lt_u32 s46, 2
        0xBF85_FFFA,          // s_cbranch_scc1 -6
        0xD501_0002, 128 | 129 << 9 | 42 << 18, // v_cndmask_b32 v2, 0, 1, s[42:43]
    ];
    let mut code = assemble(&[], 64, 64);
    let at = code.len() - 5; // before v2 is stored
    code.splice(at..at, [&[0x3612_00BF][..], &form].concat()); // v_and_b32 v9, 63, v0
    let native = compute(code, 64, 64, false);
    for (narrow_waves, same) in [(true, true), (false, false)] {
        let options = super::Options { narrow_waves, zero_copy_memory: true, ..Default::default() };
        let dxil = |guess| emit_as(&native, options, guess).unwrap().dxil;
        assert_eq!(dxil(false) == dxil(true), same, "{narrow_waves}");
    }
}

/// Branches the wave takes whole on a mask whose lanes the per-lane form does not see disagree, or
/// past which the lanes it leaves are on again. (`victory-gpu`'s `wave_vote_tests` runs most of
/// these on the GPU, and more.)
#[test]
fn a_branch_the_wave_takes_whole_takes_the_outvoted_lanes() {
    let v2 = |k: u32| 0x7E04_0200 | (128 + k); // v_mov_b32 v2, k
    let vccz = |n: u32| 0xBF86_0000 | n;
    for (threads, lanes) in [(128, 64), (64, 64), (32, 64), (64, 32), (32, 32)] {
        let w = usize::from(lanes == 64);
        let (save, back) = (sop1(MOV[w], 40, EXEC), sop1(MOV[w], EXEC, 40));
        let saveexec = sop1(AND_SAVEEXEC[w], 40, VCC);
        let count = lanes.min(threads) - 6;
        type Want = Box<dyn Fn(u32) -> u32>;
        let part = threads % lanes != 0;
        let forms: [(&str, Vec<u32>, Want); 11] = [
            // Set for the lanes a part-full group lacks.
            ("no lane's mask", vec![sop1(NOT[w], VCC, EXEC), vccz(1), v2(5)], Box::new(move |_| if part { 5 } else { 0 })),
            ("a constant mask", vec![sop1(MOV[w], VCC, 255), 0x300, vccz(1), v2(5)], Box::new(|_| 5)),
            (
                "a barrier before the work",
                vec![sop1(MOV[w], VCC, 255), 0x300, vccz(2), 0xBF8A_0000, v2(5)],
                Box::new(|_| 5),
            ),
            (
                "a register written under a constant EXEC",
                vec![
                    0x7E10_0281, // v_mov_b32 v8, 1
                    save, sop1(MOV[w], EXEC, 255), 0x300,
                    0x7E10_0282, // v_mov_b32 v8, 2
                    back,
                    0x7D84_1082, // v_cmp_eq_u32 vcc, 2, v8
                    vccz(1), v2(5),
                ],
                Box::new(|_| 5),
            ),
            // The lanes that EXEC leaves out bring the old value to the join.
            (
                "a register written under a constant EXEC, joined",
                vec![
                    0x7E10_0281, // v_mov_b32 v8, 1
                    save, sop1(MOV[w], EXEC, 255), 0x300,
                    0x7E10_0282, // v_mov_b32 v8, 2
                    back,
                    0x7E38_0509, // v_readfirstlane_b32 s28, v9
                    0xBF0A_A81C, // s_cmp_lt_u32 s28, 40
                    0xBF85_0001, // s_cbranch_scc1 1
                    0x7E10_0281, // v_mov_b32 v8, 1
                    0x7D84_1082, // v_cmp_eq_u32 vcc, 2, v8
                    vccz(1), v2(5),
                ],
                Box::new(|_| 5),
            ),
            // Made of constants, but not one value in every lane.
            (
                "a select by a constant mask",
                vec![
                    sop1(MOV[w], 20, 255), 0x300,
                    0xD501_0008, 129 | 130 << 9 | 20 << 18, // v_cndmask_b32 v8, 1, 2, s[20:21]
                    0x7D84_1082, // v_cmp_eq_u32 vcc, 2, v8
                    vccz(1), v2(5),
                ],
                Box::new(|_| 5),
            ),
            // The same, of an instruction that counts the lanes before each.
            (
                "a compare of the lanes' numbers, joined with another",
                vec![
                    0xD765_0008, 193 | 128 << 9, // v_mbcnt_lo_u32_b32 v8, -1, 0
                    0x7D88_1094, // v_cmp_gt_u32 vcc, 20, v8
                    0x7E38_0509, // v_readfirstlane_b32 s28, v9
                    0xBF0A_A81C, // s_cmp_lt_u32 s28, 40
                    0xBF85_0001, // s_cbranch_scc1 1
                    0x7D88_108A, // v_cmp_gt_u32 vcc, 10, v8
                    vccz(1), v2(5),
                ],
                Box::new(|_| 5),
            ),
            // A test of which the proof does not know the masks.
            (
                "a mask compared with -1",
                vec![
                    0x7D88_1294, // v_cmp_gt_u32 vcc, 20, v9
                    0xBF00_C100 | [7, 0x13][w] << 16 | VCC, // s_cmp_lg_u32, s_cmp_lg_u64
                    0xBF84_0001, // s_cbranch_scc0 1
                    v2(5),
                ],
                Box::new(|_| 5),
            ),
            (
                "an EXEC branch to an else, EXEC whole again on both sides",
                vec![
                    save,
                    0x7DA8_128A, // v_cmpx_gt_u32 10, v9
                    0xBF88_0003, // s_cbranch_execz 3
                    back, v2(5),
                    0xBF82_0002, // s_branch 2
                    back, v2(9),
                ],
                Box::new(|_| 5),
            ),
            (
                "a compare of the region counted",
                vec![
                    v2(1),
                    0x7D88_1294, // v_cmp_gt_u32 vcc, 20, v9
                    vccz(6),
                    0xD4C1_002A, 0x0002_1285, // v_cmp_lt_u32 s[42:43], 5, v9
                    sop1(BCNT[w], 44, 42),
                    saveexec,
                    0x7E04_022C, // v_mov_b32 v2, s44
                    back,
                ],
                Box::new(move |lane| if lane < 20 { count } else { 1 }),
            ),
            (
                "a first lane read in the region",
                vec![
                    v2(1),
                    0x7D82_1289, // v_cmp_lt_u32 vcc, 9, v9
                    vccz(4),
                    0x7E58_0509, // v_readfirstlane_b32 s44, v9
                    saveexec,
                    0x7E04_022C, // v_mov_b32 v2, s44
                    back,
                ],
                Box::new(|lane| if lane > 9 { 0 } else { 1 }),
            ),
        ];
        for (name, form, want) in forms {
            // (Lockstep refuses a wave32's barrier behind a branch, and it hangs as before.)
            if lanes == 32 && form.contains(&0xBF8A_0000) {
                continue;
            }
            let want: Vec<u32> = (0..threads).map(|t| want(t % lanes)).collect();
            assert_eq!(run_words(form, threads, lanes), want, "{name}, {threads}/{lanes}");
        }
    }
}

/// Each thread's `v2` after `form`, which starts with its lane's number in `v9` and `v2` 0.
fn run_words(form: Vec<u32>, threads: u32, lanes: u32) -> Vec<u32> {
    emit(&of_words(&form, threads, lanes)).unwrap_or_else(|e| panic!("{threads}/{lanes}: {e}"));
    outcome(&super::LAST.take().expect("a translation"), threads).0
}

/// The same in lockstep, whichever form `emit` picks.
fn lockstep_words(form: &[u32], threads: u32, lanes: u32) -> Result<Vec<u32>, ShaderError> {
    Ok(outcome(&lockstep(&of_words(form, threads, lanes))?, threads).0)
}

fn of_words(form: &[u32], threads: u32, lanes: u32) -> NativeProgram {
    let mut code = assemble(&[], threads, lanes);
    let at = code.len() - 5; // before v2 is stored
    code.splice(at..at, [&[0x3612_0080 | (lanes - 1)], form].concat()); // v_and_b32 v9, lanes - 1, v0
    compute(code, threads, lanes, false)
}

/// What lanes no longer there leave to a wave: registers and masks of a loop each left in its own
/// turn, of an if some skipped, of an EXEC joined or changed.
#[test]
fn what_lanes_leave_behind_is_the_waves() {
    let v2 = |k: u32| 0x7E04_0200 | (128 + k); // v_mov_b32 v2, k
    let vccz = |n: u32| 0xBF86_0000 | n;
    for (threads, lanes) in [(128, 64), (64, 64), (32, 64), (64, 32), (32, 32)] {
        let w = usize::from(lanes == 64);
        let (save, back) = (sop1(MOV[w], 40, EXEC), sop1(MOV[w], EXEC, 40));
        let saveexec = sop1(AND_SAVEEXEC[w], 40, VCC);
        let (or, andn2) = (AND[w] + 2, AND[w] + 6);
        let part = threads % lanes != 0;
        // Runs `body` with the turn's number in v10; lanes 0, 4, 8... leave after one turn, lanes 1,
        // 5, 9... after two, up to four.
        let turns = |body: &[u32]| {
            let mut code = vec![
                0x3610_1283, // v_and_b32 v8, 3, v9
                0x7E14_0280, // v_mov_b32 v10, 0
                save,
            ];
            code.extend(body);
            code.extend([
                0x4A14_1481, // v_add_nc_u32 v10, 1, v10
                0x7D82_1508, // v_cmp_lt_u32 vcc, v8, v10
                sop2(andn2, EXEC, EXEC, VCC),
                0xBF89_0000 | (body.len() as u32 + 4).wrapping_neg() & 0xFFFF, // s_cbranch_execnz
                back,
            ]);
            code
        };
        type Want = Box<dyn Fn(u32) -> u32>;
        let forms: Vec<(&str, Vec<u32>, Want)> = vec![
            (
                "a loop's counter compared past it",
                [turns(&[]), vec![0x7D84_1482, vccz(1), v2(5)]].concat(), // v_cmp_eq_u32 vcc, 2, v10
                Box::new(|_| 5),
            ),
            (
                "a mask of the loop counted past it",
                [
                    turns(&[0x7D88_1285, sop1(MOV[w], 42, VCC)]), // v_cmp_gt_u32 vcc, 5, v9
                    vec![sop1(BCNT[w], 44, 42), 0x7E04_022C], // v_mov_b32 v2, s44
                ]
                .concat(),
                Box::new(|_| 1),
            ),
            (
                "a mask from before the loop tested in it",
                [
                    vec![
                        0x3610_1283, // v_and_b32 v8, 3, v9
                        0x7D88_1081, // v_cmp_gt_u32 vcc, 1, v8
                        sop1(MOV[w], 42, VCC),
                    ],
                    turns(&[
                        0x7D84_1487, // v_cmp_eq_u32 vcc, 7, v10
                        sop2(or, VCC, VCC, 42),
                        vccz(2),
                        0x7E58_050A, // v_readfirstlane_b32 s44, v10
                        0x7E04_022C, // v_mov_b32 v2, s44
                    ]),
                ]
                .concat(),
                Box::new(|lane| lane & 3),
            ),
            (
                "SCC of the lanes that left",
                turns(&[
                    sop1(NOT[w], 42, EXEC),
                    sop2(10, 44, 133, 131), // s_cselect_b32 s44, 5, 3
                    0x7E04_022C,            // v_mov_b32 v2, s44
                ]),
                Box::new(move |lane| if part || lane & 3 != 0 { 5 } else { 3 }),
            ),
            (
                "the lanes that left as a select's value",
                turns(&[
                    sop1(NOT[w], 42, EXEC),
                    0xD501_0002, 128 | 42 << 9 | EXEC << 18, // v_cndmask_b32 v2, 0, s42, exec
                ]),
                Box::new(|lane| [0, 0x1111_1111, 0x3333_3333, 0x7777_7777][lane as usize & 3]),
            ),
            // Every lane is on again there, those that left too.
            (
                "EXEC counted at the top of a loop that gives it back",
                vec![
                    0x3610_1283, // v_and_b32 v8, 3, v9
                    0x7E14_0280, // v_mov_b32 v10, 0
                    save,
                    sop1(MOV[w], 42, EXEC),
                    sop1(BCNT[w], 44, EXEC),
                    sop1(MOV[w], EXEC, 42),
                    0x7E04_022C, // v_mov_b32 v2, s44
                    0x4A14_1481, // v_add_nc_u32 v10, 1, v10
                    0x7D82_1508, // v_cmp_lt_u32 vcc, v8, v10
                    sop2(andn2, 42, 42, VCC),
                    back,
                    0xBF85_FFF8, // s_cbranch_scc1 -8
                ],
                Box::new(move |_| lanes.min(threads)),
            ),
            (
                "EXEC cleared where one lane asks",
                vec![0x7D84_1280, save, vccz(1), sop1(MOV[w], EXEC, 128), v2(5), back],
                Box::new(|_| 0),
            ),
            (
                "a loop all leave where one lane asks",
                vec![
                    0x7E14_0280, // v_mov_b32 v10, 0
                    save,
                    sop1(MOV[w], 42, EXEC),
                    0x4A14_1481, // v_add_nc_u32 v10, 1, v10
                    0x7D84_1280, // v_cmp_eq_u32 vcc, 0, v9
                    vccz(1),
                    sop2(andn2, 42, 42, EXEC),
                    sop1(MOV[w], EXEC, 42),
                    0xBF88_0004, // s_cbranch_execz 4
                    0x7D88_1483, // v_cmp_gt_u32 vcc, 3, v10
                    sop2(AND[w], 42, 42, VCC),
                    sop1(MOV[w], EXEC, 42),
                    0xBF89_FFF6, // s_cbranch_execnz -10
                    back,
                    0x7E04_030A, // v_mov_b32 v2, v10
                ],
                Box::new(|_| 1),
            ),
            (
                "a register added to in some lanes",
                vec![
                    0x7E18_0281, // v_mov_b32 v12, 1
                    0x7D88_1282, // v_cmp_gt_u32 vcc, 2, v9
                    saveexec,
                    0x4A18_1882, // v_add_nc_u32 v12, 2, v12
                    back,
                    0x7D88_1882, // v_cmp_gt_u32 vcc, 2, v12
                    vccz(1), v2(5),
                ],
                Box::new(|_| 5),
            ),
            (
                "scalars alone on both ways",
                vec![
                    0x7D84_1280, vccz(2),
                    sop1(3, 44, 133), // s_mov_b32 s44, 5
                    0xBF82_0001,      // s_branch 1
                    sop1(3, 44, 131), // s_mov_b32 s44, 3
                    0x7E04_022C,      // v_mov_b32 v2, s44
                ],
                Box::new(|_| 5),
            ),
            (
                "the lanes off at an EXEC two ways bring",
                vec![
                    0x7D88_1294, // v_cmp_gt_u32 vcc, 20, v9
                    saveexec,
                    0xBF88_0008, // s_cbranch_execz 8
                    sop1(BCNT[w], 44, 40),
                    0xBF08_882C, // s_cmp_gt_u32 s44, 8
                    0xBF84_0003, // s_cbranch_scc0 3
                    0x7D88_128A, // v_cmp_gt_u32 vcc, 10, v9
                    sop2(AND[w], EXEC, EXEC, VCC),
                    0xBF88_0002, // s_cbranch_execz 2
                    sop1(NOT[w], 42, EXEC),
                    0x7E04_022A, // v_mov_b32 v2, s42
                    back,
                ],
                Box::new(|lane| if lane < 10 { !0x3FF } else { 0 }),
            ),
            (
                "EXEC partly on again past a skip",
                vec![
                    0x7D88_1294, save,
                    0x7DA8_128A, // v_cmpx_gt_u32 10, v9
                    0xBF88_0002, // s_cbranch_execz 2
                    sop1(MOV[w], EXEC, VCC),
                    v2(5), back,
                ],
                Box::new(|lane| if lane < 20 { 5 } else { 0 }),
            ),
            (
                "a mask changed in a loop on a count, in an if",
                vec![
                    0x7D88_1288, // v_cmp_gt_u32 vcc, 8, v9
                    sop1(MOV[w], 42, VCC),
                    0x7D82_1283, // v_cmp_lt_u32 vcc, 3, v9
                    saveexec,
                    0xBF88_000C,      // s_cbranch_execz 12
                    sop1(3, 46, 128), // s_mov_b32 s46, 0
                    0x7E04_022A, // v_mov_b32 v2, s42
                    0x7D82_1294, // v_cmp_lt_u32 vcc, 20, v9
                    sop2(or, 42, 42, VCC),
                    0x7D82_1289, // v_cmp_lt_u32 vcc, 9, v9
                    sop1(AND_SAVEEXEC[w], 48, VCC),
                    0xBF88_0001, // s_cbranch_execz 1
                    0x7E0E_0309, // v_mov_b32 v7, v9
                    sop1(MOV[w], EXEC, 48),
                    sop2(0, 46, 46, 129), // s_add_u32 s46, s46, 1
                    0xBF0A_822E,          // s_cmp_lt_u32 s46, 2
                    0xBF85_FFF5,          // s_cbranch_scc1 -11
                    back,
                ],
                Box::new(|lane| if lane > 3 { 0xFFE0_00FF } else { 0 }),
            ),
            (
                "the turns of a loop on a mask of the lanes left in it",
                vec![
                    0x3610_1283, // v_and_b32 v8, 3, v9
                    save,
                    0x7D82_1081, // v_cmp_lt_u32 vcc, 1, v8
                    sop1(MOV[w], 42, VCC),
                    0x7D82_1082, // v_cmp_lt_u32 vcc, 2, v8
                    sop1(MOV[w], 44, VCC),
                    sop1(MOV[w], 48, EXEC),
                    sop1(3, 46, 128), // s_mov_b32 s46, 0
                    sop2(AND[w], EXEC, 40, 48),
                    sop2(0, 46, 46, 129), // s_add_u32 s46, s46, 1
                    sop2(AND[w], 48, 48, 42),
                    sop1(MOV[w], 42, 44),
                    sop1(MOV[w], 44, 128),
                    0xBF88_0001, // s_cbranch_execz 1
                    0x7E0E_0309, // v_mov_b32 v7, v9
                    back,
                    sop1(MOV[w], VCC, 48),
                    0xBF87_FFF6, // s_cbranch_vccnz -10
                    0x7E04_022E, // v_mov_b32 v2, s46
                ],
                Box::new(|_| 3),
            ),
        ];
        for (name, form, want) in forms {
            let want: Vec<u32> = (0..threads).map(|t| want(t % lanes)).collect();
            assert_eq!(run_words(form, threads, lanes), want, "{name}, {threads}/{lanes}");
        }
    }
}

/// Masks, SCC and carries that an if, a loop or a vote brings to a join.
#[test]
fn what_a_join_brings_of_a_mask_is_the_waves() {
    // `body`, jumped over or run again by the branch `op`.
    let over = |op: u32, body: Vec<u32>| [vec![0xBF80_0000 | op << 16 | body.len() as u32], body].concat();
    let again = |op: u32, body: Vec<u32>| {
        let from = (body.len() as u32 + 1).wrapping_neg() & 0xFFFF;
        [body, vec![0xBF80_0000 | op << 16 | from]].concat()
    };
    const BRANCH: u32 = 2;
    const SCC0: u32 = 4;
    const SCC1: u32 = 5;
    const EXECZ: u32 = 8;
    const EXECNZ: u32 = 9;
    let gt = |k: u32| 0x7D88_1280 | k; // v_cmp_gt_u32 vcc, k, v9
    let bit = |d: u32, m: u32| [0xD501_0000 | d, 128 | 129 << 9 | m << 18]; // v_cndmask_b32 vd, 0, 1, m
    let first = |d: u32, v: u32| 0x7E00_0500 | d << 17 | v; // v_readfirstlane_b32 sd, vv
    let turn = [sop2(0, 46, 46, 129), 0xBF0A_822E]; // s_add_u32 s46, s46, 1, s_cmp_lt_u32 s46, 2
    let uniform = [first(28, 9), 0xBF0A_A81C]; // s28 = 0, s_cmp_lt_u32 s28, 40
    for (threads, lanes) in [(128, 64), (64, 64), (32, 64), (64, 32), (32, 32)] {
        let w = usize::from(lanes == 64);
        let (save, back) = (sop1(MOV[w], 40, EXEC), sop1(MOV[w], EXEC, 40));
        let saveexec = |d| sop1(AND_SAVEEXEC[w], d, VCC);
        let (or, andn2, nand, cselect) = (AND[w] + 2, AND[w] + 6, AND[w] + 10, 10 + w as u32);
        let mov = |d, s| sop1(MOV[w], d, s);
        // Whether s[22:23] has a lane that is on, for those lanes.
        let any = [sop2(AND[w], 34, 22, EXEC), sop2(cselect, 24, EXEC, 128)];
        // One turn for each value of v8, with its lanes on.
        let waterfall = |body: &[u32]| {
            let head = [first(29, 8), 0x7D84_101D, saveexec(42)]; // v_cmp_eq_u32 vcc, s29, v8
            let wrexec = sop1([0x47, 0x3A][w], 42, 42); // s_andn2_wrexec
            [vec![0x3610_1283, save], again(EXECNZ, [&head, body, &[wrexec]].concat()), vec![back]].concat()
        };
        let select = vec![sop2(10, 44, 133, 131), 0x7E04_022C]; // s_cselect_b32 s44, 5, 3, v_mov_b32 v2, s44
        let v7 = 0x7E0E_0309; // v_mov_b32 v7, v9
        type Want = Box<dyn Fn(u32) -> u32>;
        let forms: Vec<(&str, Vec<u32>, Want)> = vec![
            (
                "a set flag a loop in an if changes",
                [
                    vec![mov(22, 193), 0x2C10_1282, gt(9), saveexec(40)], // v_lshrrev_b32 v8, 2, v9
                    over(EXECZ, [vec![sop1(3, 46, 128)], again(SCC1, [&[
                        0x7D84_1081, // v_cmp_eq_u32 vcc, 1, v8
                        sop2(andn2, 34, 22, EXEC),
                        sop2(or, 22, 34, VCC),
                    ][..], &turn].concat())].concat()),
                    vec![back],
                    bit(2, 22).to_vec(),
                ]
                .concat(),
                Box::new(|lane| u32::from(lane > 8 || lane / 4 == 1)),
            ),
            (
                "a sum with a constant's carry, written again in an if",
                vec![
                    mov(20, 193),
                    0xD528_2208, 133 | (256 + 9) << 9 | 20 << 18, // v_add_co_ci_u32 v8, s34, 5, v9, s20
                    gt(10),
                    saveexec(40),
                    0x7E10_0287, // v_mov_b32 v8, 7
                    back,
                    0x7E04_0308, // v_mov_b32 v2, v8
                ],
                Box::new(|lane| if lane < 10 { 7 } else { lane + 6 }),
            ),
            (
                "a mask counted past an if entered by a branch over a jump",
                [
                    vec![mov(20, 128), gt(9), saveexec(40), 0xBF89_0001], // s_cbranch_execnz 1
                    over(BRANCH, vec![gt(5), mov(20, VCC)]),
                    vec![back, sop1(BCNT[w], 44, 20), 0x7E04_022C],
                ]
                .concat(),
                Box::new(|_| 5),
            ),
            ("SCC a waterfall leaves, selected on", [waterfall(&[v7]), select].concat(), Box::new(|_| 3)),
            (
                "SCC a waterfall leaves, branched on",
                [waterfall(&[v7]), over(SCC0, vec![0x7E04_0285])].concat(),
                Box::new(|_| 0),
            ),
            (
                "a mask moved on a waterfall's SCC",
                [
                    vec![mov(24, 128), 0x3610_1283, 0x7D88_1081, mov(22, VCC)], // v_cmp_gt_u32 vcc, 1, v8
                    waterfall(&[sop1([5, 6][w], 24, 22)]), // s_cmov
                    bit(2, 24).to_vec(),
                ]
                .concat(),
                Box::new(|lane| u32::from(lane & 3 == 0)),
            ),
            (
                "whether any lane is in a mask, in a uniform if",
                [&[mov(24, 128), gt(5), mov(22, VCC)][..], &uniform, &over(SCC0, any.to_vec()), &bit(2, 24)].concat(),
                Box::new(|_| 1),
            ),
            (
                "whether any lane is in a mask, in a uniform loop",
                [
                    vec![mov(24, 128), gt(5), mov(22, VCC), sop1(3, 46, 128)],
                    again(SCC1, [&bit(8, 24)[..], &TAKE_V8, &any, &turn].concat()),
                    [&bit(8, 24)[..], &TAKE_V8].concat(),
                ]
                .concat(),
                Box::new(|_| 8),
            ),
            (
                "whether any lane is in a mask, in an if",
                [
                    vec![mov(24, 128), gt(5), mov(22, VCC), gt(9), saveexec(40)],
                    over(EXECZ, any.to_vec()),
                    vec![back],
                    bit(2, 24).to_vec(),
                ]
                .concat(),
                Box::new(|lane| u32::from(lane < 9)),
            ),
            (
                "a mask kept by a vote in a vote",
                [
                    vec![0x7D84_1281, mov(24, VCC)], // v_cmp_eq_u32 vcc, 1, v9
                    over(EXECZ, [
                        vec![sop2(nand, VCC, EXEC, 24)],
                        over(SCC0, [vec![sop2(or, 34, 24, 128)], over(SCC1, vec![mov(24, 128)])].concat()),
                    ]
                    .concat()),
                    bit(2, 24).to_vec(),
                ]
                .concat(),
                Box::new(|lane| u32::from(lane == 1)),
            ),
        ];
        for (name, form, want) in forms {
            let want: Vec<u32> = (0..threads).map(|t| want(t % lanes)).collect();
            assert_eq!(run_words(form, threads, lanes), want, "{name}, {threads}/{lanes}");
        }
    }
}

/// A program that leaves lockstep no room for the host waves' exchange beside its LDS stays lane by
/// lane: with more than 32 KiB of group-shared memory Metal makes no pipeline.
#[test]
fn a_program_that_fills_group_shared_memory_stays_lane_by_lane() {
    let form = [
        0x3410_0082, // v_lshlrev_b32 v8, 2, v0
        0xD834_0000, 0x0000_0008, // ds_write_b32 v8, v0
        0x7E06_0280, // v_mov_b32 v3, 0
        0x7D88_00C0, // v_cmp_gt_u32 vcc, 64, v0
        sop1(AND_SAVEEXEC[1], 40, VCC),
        0xBF88_0001, // s_cbranch_execz 1
        0x7E06_0281, // v_mov_b32 v3, 1
        sop1(MOV[1], EXEC, 40),
        0x7D84_0681, // v_cmp_eq_u32 vcc, 1, v3
        0xBF86_0001, // s_cbranch_vccz 1
        0x7E04_0285, // v_mov_b32 v2, 5
        0xD8D8_0000, 0x0400_0008, // ds_read_b32 v4, v8
        0x4A04_0902, // v_add_nc_u32 v2, v2, v4
    ];
    for threads in [40, 64, 128] {
        let mut code = assemble(&[], threads, 64);
        let at = code.len() - 5; // before v2 is stored
        code.splice(at..at, form);
        for (granules, lockstep) in [(63, true), (64, false)] {
            let mut native = compute(code.clone(), threads, 64, true);
            let StageIo::Cs(cs) = &mut native.io else { unreachable!() };
            cs.rsrc2 = cs.rsrc2 & !(0x1FF << 15) | granules << 15;
            let options = super::Options { wave32_host: true, zero_copy_memory: true, ..Default::default() };
            let dxil = |guess| emit_as(&native, options, guess).unwrap().dxil;
            assert_eq!(dxil(false) != dxil(true), lockstep, "{threads}, {granules}");
        }
    }
}

/// A wave64 mask one of whose dwords is written alone, where lanes take their bits.
#[test]
fn a_mask_with_one_dword_written_gives_each_lane_its_bit() {
    let v2 = |k: u32| 0x7E04_0200 | (128 + k); // v_mov_b32 v2, k
    let (save, back) = (sop1(MOV[1], 40, EXEC), sop1(MOV[1], EXEC, 40));
    let on = |lane: u32| lane == 32 || lane == 33;
    // s[20:21] = k > v9, s21 = 3
    let mask = |k: u32| [0xD4C4_0014, 0x0002_1280 + k, 0xBE95_0383];
    let and = |d, b| sop2(AND[1], d, 20, b);
    type Want = Box<dyn Fn(u32) -> u32>;
    let some = move |lane| if lane < 10 || on(lane) { 5 } else { 0 };
    let forms: [(&str, Vec<u32>, Want); 8] = [
        (
            "a uniform if's join",
            vec![
                0xD4C4_0014, 0x0002_1280 + 10,
                0x7E38_0509,  // v_readfirstlane_b32 s28, v9
                0xBF0A_A81C,  // s_cmp_lt_u32 s28, 40
                0xBF84_0002,  // s_cbranch_scc0 2
                0xBE95_0383,  // s_mov_b32 s21, 3
                and(20, EXEC),
                0xD501_0002, 128 | 133 << 9 | 20 << 18, // v_cndmask_b32 v2, 0, 5, s[20:21]
            ],
            Box::new(some),
        ),
        ("EXEC", [&mask(10)[..], &[save, and(EXEC, EXEC), v2(5), back]].concat(), Box::new(some)),
        // (The select's own mask is whole.)
        (
            "EXEC, a select alone under it",
            [&mask(10)[..], &[
                0xD4C4_0016, 0x0002_1280 + 40, // v_cmp_gt_u32 s[22:23], 40, v9
                save, and(EXEC, EXEC),
                0xD501_0002, 128 | 133 << 9 | 22 << 18, // v_cndmask_b32 v2, 0, 5, s[22:23]
                back,
            ]].concat(),
            Box::new(some),
        ),
        (
            "SCC selected on",
            [&mask(0)[..], &[and(22, EXEC), sop2(10, 44, 133, 131), 0x7E04_022C]].concat(),
            Box::new(|_| 5),
        ),
        ("SCC branched on", [&mask(0)[..], &[and(22, EXEC), 0xBF84_0001, v2(5)]].concat(), Box::new(|_| 5)),
        (
            "VCC of lanes alike",
            vec![
                0x7E16_0280,              // v_mov_b32 v11, 0
                0xD4C4_0014, 0x0002_1680, // v_cmp_gt_u32 s[20:21], 0, v11
                0xBE95_0383,              // s_mov_b32 s21, 3
                sop1(MOV[1], VCC, 20),
                0xBF86_0001, // s_cbranch_vccz 1
                v2(5),
            ],
            Box::new(|_| 5),
        ),
        (
            "two constants with one low dword",
            vec![
                sop1(3, 20, 131), // s_mov_b32 s20, 3
                sop1(3, 21, 128), // s_mov_b32 s21, 0
                0xD501_0003, 128 | 129 << 9 | 20 << 18, // v_cndmask_b32 v3, 0, 1, s[20:21]
                sop1(3, 21, 131),                       // s_mov_b32 s21, 3
                0xD501_0002, 128 | 133 << 9 | 20 << 18, // v_cndmask_b32 v2, 0, 5, s[20:21]
                0x4A04_0702,                            // v_add_nc_u32 v2, v2, v3
            ],
            Box::new(move |lane| if lane < 2 { 6 } else if on(lane) { 5 } else { 0 }),
        ),
        (
            "a dword written at a loop's top",
            vec![
                0x3610_1283, // v_and_b32 v8, 3, v9
                0x7E14_0280, // v_mov_b32 v10, 0
                save,
                sop1(MOV[1], 42, 128),
                sop1(3, 43, 131), // s_mov_b32 s43, 3
                0xD501_0002, 129 | 133 << 9 | 42 << 18, // v_cndmask_b32 v2, 1, 5, s[42:43]
                0x7D88_128C, // v_cmp_gt_u32 vcc, 12, v9
                sop1(MOV[1], 42, VCC),
                0x4A14_1481, // v_add_nc_u32 v10, 1, v10
                0x7D82_1508, // v_cmp_lt_u32 vcc, v8, v10
                sop2(AND[1] + 6, EXEC, EXEC, VCC),
                0xBF89_FFF7, // s_cbranch_execnz -9
                back,
            ],
            Box::new(move |lane| if on(lane) || lane < 12 && lane & 3 != 0 { 5 } else { 1 }),
        ),
    ];
    for (name, form, want) in forms {
        for threads in [64, 128] {
            let want: Vec<u32> = (0..threads).map(|t| want(t % 64)).collect();
            assert_eq!(run_words(form.clone(), threads, 64), want, "{name}, {threads}");
        }
    }
}

/// `v_writelane_b32` writes the lane it names, which need not be on: here a count kept in lane 6 by
/// lanes 0 to 3, behind a branch only lockstep takes as the wave does.
#[test]
fn a_lane_written_by_name_in_lockstep_may_be_off() {
    for (threads, lanes) in [(64, 64), (128, 64), (32, 32), (64, 32)] {
        let w = usize::from(lanes == 64);
        let form = vec![
            0x7E18_0280, // v_mov_b32 v12, 0
            sop1(MOV[w], VCC, 255), 0x300,
            0xBF86_0001,      // s_cbranch_vccz 1
            0x7E04_0285,      // v_mov_b32 v2, 5
            sop1(3, 46, 128), // s_mov_b32 s46, 0
            0x7D88_1284,      // v_cmp_gt_u32 vcc, 4, v9
            sop1(AND_SAVEEXEC[w], 40, VCC),
            0xD760_002C, (256 + 12) | (134 << 9), // v_readlane_b32 s44, v12, 6
            sop2(0, 44, 44, 129),             // s_add_u32 s44, s44, 1
            0xD761_000C, 44 | 134 << 9,       // v_writelane_b32 v12, s44, 6
            sop1(MOV[w], EXEC, 40),
            sop2(0, 46, 46, 129),             // s_add_u32 s46, s46, 1
            0xBF0A_832E,                      // s_cmp_lt_u32 s46, 3
            0xBF85_FFF5,                      // s_cbranch_scc1 -11
            0xD760_002C, (256 + 12) | (134 << 9), // v_readlane_b32 s44, v12, 6
            0x4A04_042C,                      // v_add_nc_u32 v2, s44, v2
        ];
        assert_eq!(run_words(form, threads, lanes), vec![8; threads as usize], "{threads}/{lanes}");
    }
}

/// Masks an if of a loop writes, where the if's lanes are others each turn, at joins the lowering would
/// have to guess: these go to lockstep. (A mask only set in such an if stays each lane's own, as in
/// [`tidy`].)
#[test]
fn a_mask_written_in_an_if_of_a_loop_is_the_waves() {
    let cmp = |op: u32, a: u32, v: u32| 0x7C00_0000 | op << 17 | v << 9 | a; // v_cmp vcc, a, v
    let (le, all, v) = (0xC3, 193, 256);
    let (old, new) = (20, 22); // s[20:21], s[22:23]
    for (threads, lanes) in [(32, 32), (64, 32), (64, 64), (128, 64)] {
        let w = usize::from(lanes == 64);
        let load = |to: u32, k: u32| [0xF400_0007 | (w as u32) << 18 | to << 6, 0xFA00_0000 | (4 * k)]; // s_load
        // `before`, then `turns` times: `each`, `inside` for the lanes in VCC, and `v2 = v2 * 7` and
        // the lane's bit of `read`.
        let form = |before: &[u32], turns: u32, each: &[u32], inside: &[u32], read: u32| {
            let body = [
                each,
                &[sop1(AND_SAVEEXEC[w], 40, VCC), 0xBF88_0000 | inside.len() as u32], // s_cbranch_execz
                inside,
                &[
                    sop1(MOV[w], EXEC, 40),
                    0xD501_0008,
                    128 | 129 << 9 | read << 18, // v_cndmask_b32 v8, 0, 1, read
                ],
                &TAKE_V8,
                &[sop2(0, 46, 46, 129), 0xBF0A_002E | (128 + turns) << 8], // s_add_u32, s_cmp_lt_u32 s46, turns
            ]
            .concat();
            let back = 0xBF85_0000 | (body.len() as u32 + 1).wrapping_neg() & 0xFFFF; // s_cbranch_scc1
            [before, &[sop1(3, 46, 128)], &body, &[back]].concat()
        };
        let next = [0x4A14_1481, cmp(le, v + 10, 11)]; // v_add_nc_u32 v10, 1, v10; lanes with v11 >= v10
        let quarter = [0x3616_1283, 0x7E14_02C1]; // v_and_b32 v11, 3, v9; v_mov_b32 v10, -1
        let bit = |k: u32, t: u32| {
            let at = t % lanes;
            title(k + at / 32) >> (at % 32) & 1
        };
        type Want<'a> = Box<dyn Fn(u32) -> u32 + 'a>;
        let forms: Vec<(&str, Vec<u32>, Want)> = vec![
            (
                "a mask that loses its lanes turn by turn",
                form(
                    &[&quarter[..], &[sop1(MOV[w], old, all)]].concat(),
                    3,
                    &[&[sop1(MOV[w], new, all)], &next[..]].concat(),
                    &[
                        sop2(ANDN2[w], old, old, EXEC),
                        cmp(le, 131, 11),
                        sop2(OR[w], old, old, VCC),
                        sop1(MOV[w], new, old),
                    ],
                    new,
                ),
                Box::new(|t| if t % 4 == 3 { 57 } else { 0 }),
            ),
            (
                "a number loaded again",
                form(&load(old, 3), 4, &[cmp(le, 138, 9)], &load(old, 12), old),
                Box::new(|t| 400 * bit(12, t)),
            ),
            (
                "a number replaced by no lanes",
                form(
                    &[&quarter[..], &load(new, 3), &[sop1(MOV[w], old, 128)]].concat(),
                    4,
                    &next,
                    &[sop2(ANDN2[w], new, old, old), sop2(ANDN2[w], old, old, EXEC)],
                    new,
                ),
                Box::new(|_| 0),
            ),
        ];
        for (name, form, want) in forms {
            let want: Vec<u32> = (0..threads).map(want).collect();
            assert_eq!(run_words(form, threads, lanes), want, "{threads}/{lanes}, {name}");
        }
    }
}

/// `s_wqm` adds the lanes of the mask's quads, no others: a program where that may leave lanes out goes
/// to lockstep. SCC of it, and of a compare made under it, is the wave's.
#[test]
fn a_quad_mask_in_lockstep_holds_its_quads() {
    for (threads, lanes) in [(32, 32), (64, 32), (64, 64), (128, 64), (192, 64)] {
        let w = usize::from(lanes == 64);
        let wqm = |to: u32, from: u32| sop1([9, 10][w], to, from);
        let form = vec![
            sop1(MOV[w], 40, EXEC),
            0x7DA6_128A,          // v_cmpx_le_u32 10, v9
            0xBF88_0003,          // s_cbranch_execz 3
            wqm(EXEC, EXEC),
            0x7E18_0509,          // v_readfirstlane_b32 s12, v9
            0x7E04_020C,          // v_mov_b32 v2, s12
            sop1(MOV[w], EXEC, 40),
        ];
        let want: Vec<u32> = (0..threads).map(|t| if t % lanes < 8 { 0 } else { 8 }).collect();
        assert_eq!(run_words(form, threads, lanes), want, "{threads}/{lanes}");
        let form = vec![
            sop1(MOV[w], 40, EXEC),
            0x7DA6_128A, // v_cmpx_le_u32 10, v9
            wqm(EXEC, EXEC),
            0x7E04_0285, // v_mov_b32 v2, 5
            sop1(MOV[w], EXEC, 40),
        ];
        let want: Vec<u32> = (0..threads).map(|t| if t % lanes < 8 { 0 } else { 5 }).collect();
        assert_eq!(run_words(form, threads, lanes), want, "{threads}/{lanes}, no branch");
        for (below, want) in [(0, 3), (2, 5)] {
            let form = vec![
                0x7D88_1284, // v_cmp_gt_u32 vcc, 4, v9
                sop1(AND_SAVEEXEC[w], 40, VCC),
                0xBF88_0005, // s_cbranch_execz 5
                sop1(MOV[w], 42, EXEC),
                wqm(EXEC, EXEC),
                0x7D88_1280 | below, // v_cmp_gt_u32 vcc, below, v9
                sop2(OR[w], 24, VCC, VCC),
                sop1(MOV[w], EXEC, 42),
                sop1(MOV[w], EXEC, 40),
                sop2(10, 12, 133, 131), // s_cselect_b32 s12, 5, 3
                0x7E04_020C,            // v_mov_b32 v2, s12
            ];
            assert_eq!(run_words(form, threads, lanes), vec![want; threads as usize], "{threads}/{lanes}, {below}");
        }
        let form = [
            0x7D88_0682,          // v_cmp_gt_u32 vcc, 2, v3
            sop1(MOV[w], 20, VCC),
            wqm(20, 20),
            sop2(10, 12, 133, 131), // s_cselect_b32 s12, 5, 3
            0x7E04_020C,          // v_mov_b32 v2, s12
        ];
        let want: Vec<u32> = (0..threads).map(|t| if t < 128 { 5 } else { 3 }).collect();
        assert_eq!(lockstep_words(&form, threads, lanes).unwrap(), want, "{threads}/{lanes}, its SCC");
    }
}

/// Lockstep in a dispatch counted in threads (`Options::thread_limits`) that ends in a part of a group:
/// the lanes past the count are off from the start, and the rest is as in a whole one. A complement of
/// EXEC has their bits.
#[test]
fn a_dispatch_of_part_of_a_group_stays_in_lockstep() {
    let options = super::Options {
        wave32_host: true,
        zero_copy_memory: true,
        thread_limits: true,
        ..Default::default()
    };
    for (threads, lanes) in [(32, 32), (64, 32), (64, 64), (128, 64)] {
        let w = usize::from(lanes == 64);
        let form = [
            sop1(MOV[w], 40, EXEC),
            0x7DA6_128A, // v_cmpx_le_u32 10, v9
            sop1([9, 10][w], EXEC, EXEC),
            0x7E04_0285, // v_mov_b32 v2, 5
            sop1(MOV[w], EXEC, 40),
            sop1(BCNT[w], 12, EXEC),
            0x4A04_040C, // v_add_nc_u32 v2, s12, v2
        ];
        emit_as(&of_words(&form, threads, lanes), options, false).unwrap();
        let mut program = super::LAST.take().expect("a translation");
        for count in [0, 5, 10, 27, 41, 64, 100].into_iter().filter(|&n| n <= threads) {
            program.parts = lanes == 32 && count > 0; // there those lanes leave at once
            let on = |t: u32| count == 0 || t < count;
            let want: Vec<u32> = (0..threads)
                .map(|t| {
                    let wave = t / lanes * lanes..(t / lanes + 1) * lanes;
                    let quad = t / 4 * 4..t / 4 * 4 + 4;
                    let five = quad.into_iter().any(|t| on(t) && t % lanes >= 10);
                    let sum = wave.filter(|&t| on(t)).count() as u32 + if five { 5 } else { 0 };
                    if on(t) { sum } else { 0xCCCC_CCCC } // not stored
                })
                .collect();
            assert_eq!(outcome_of(&program, threads, count).0, want, "{threads}/{lanes}, {count} threads");
        }
        let form = [
            sop1(NOT[w], 20, EXEC),
            sop1(BCNT[w], 12, 20),
            0x7E04_020C, // v_mov_b32 v2, s12
        ];
        emit_as(&of_words(&form, threads, lanes), options, false).unwrap();
        let mut program = super::LAST.take().expect("a translation");
        for count in [0, 5, 27].map(|n| n + threads - lanes).into_iter().filter(|&n| n != threads) {
            program.parts = lanes == 32 && count > 0;
            let on = |t: u32| count == 0 || t < count;
            let want: Vec<u32> = (0..threads)
                .map(|t| {
                    let off = (t / lanes * lanes..(t / lanes + 1) * lanes).filter(|&t| !on(t)).count();
                    if on(t) { off as u32 } else { 0xCCCC_CCCC }
                })
                .collect();
            assert_eq!(outcome_of(&program, threads, count).0, want, "{threads}/{lanes}, {count} threads, not EXEC");
        }
    }
}

/// VCC no instruction wrote is clear in lockstep, and so is SCC at a join with another SCC. A read that
/// no such join comes before stays refused.
#[test]
fn what_no_instruction_wrote_is_clear_at_a_join() {
    let run = |form: &[u32]| lockstep_words(form, 64, 64);
    let from_s12 = 0x7E04_020C; // v_mov_b32 v2, s12
    assert_eq!(run(&[sop1(BCNT[1], 12, VCC), from_s12]).unwrap(), vec![0; 64]);
    let form = [
        0xBF84_0002, // s_cbranch_scc0 2
        sop2(19, 26, 26, 193), // s_xor_b64 s[26:27], s[26:27], -1
        0xBF85_FFFD, // s_cbranch_scc1 -3
        0x7E04_0285, // v_mov_b32 v2, 5
    ];
    assert_eq!(run(&form).unwrap(), vec![5; 64]);
    let e = run(&[sop2(10, 12, 133, 131), from_s12]).unwrap_err(); // s_cselect_b32 s12, 5, 3
    assert!(e.to_string().contains("SCC on entry"), "{e}");
}

/// `v_permlanex16_b32` without `fi`, in an if, from a lane the if skips: 0 with `bound_ctrl`, else the
/// destination as it was.
#[test]
fn a_lane_read_from_the_other_row_may_be_off() {
    for (threads, lanes, w) in [(32, 32, 0), (64, 32, 0), (64, 64, 1), (128, 64, 1)] {
        for (on, zero) in [(12, false), (12, true), (20, false), (20, true)] {
            let form = vec![
                0x7E04_0287,      // v_mov_b32 v2, 7
                0x4A10_12FF, 100, // v_add_nc_u32 v8, 100, v9
                sop1(MOV[w], 40, EXEC),
                0x7DA8_1280 + on, // v_cmpx_gt_u32 on, v9
                0xBF88_0002,      // s_cbranch_execz 2
                0xD778_0002 | u32::from(zero) << 12, (256 + 8) | 128 << 9 | 128 << 18, // v_permlanex16_b32 v2, v8, 0, 0
                sop1(MOV[w], EXEC, 40),
            ];
            let want: Vec<u32> = (0..threads)
                .map(|t| {
                    let lane = t % lanes;
                    let from = (lane & !15) ^ 16;
                    if lane >= on { 7 } else if from < on { 100 + from } else if zero { 0 } else { 7 }
                })
                .collect();
            assert_eq!(run_words(form, threads, lanes), want, "{threads}/{lanes}, {on} on, {zero}");
        }
    }
}

/// A whole-wave sum reads the lanes a part-full group lacks, which lockstep does not have: such a
/// program stays lane by lane, shown to be right or not.
#[test]
fn a_part_full_groups_whole_wave_sum_is_the_consoles() {
    let mut form = vec![
        0x7D88_12C0, // v_cmp_gt_u32 vcc, 64, v9
        0xBF86_0002, // s_cbranch_vccz 2
        sop1(3, 44, 133), // s_mov_b32 s44, 5
        0xBF82_0001,      // s_branch 1
        sop1(3, 44, 131), // s_mov_b32 s44, 3
        0x7E04_022C,      // v_mov_b32 v2, s44
        sop1(0x25, 18, 193), // s_or_saveexec_b64 s[18:19], -1
        0xD501_0008, 128 | (256 + 9) << 9 | 18 << 18, // v_cndmask_b32 v8, 0, v9, s[18:19]
    ];
    for n in [1, 2, 4, 8] {
        form.extend([0x4A10_10FA, 0xFF08_0008 | (0x110 + n) << 8]); // v_add_nc_u32 v8, v8 row_shr:n, v8
    }
    form.extend([
        0xD778_0009, (256 + 8) | (193 << 9) | (193 << 18), // v_permlanex16_b32 v9, v8, -1, -1
        0x4A10_1109,                                 // v_add_nc_u32 v8, v9, v8
        0xD760_000C, (256 + 8) | ((128 + 31) << 9), // v_readlane_b32 s12, v8, 31
        0xD760_0010, (256 + 8) | ((128 + 63) << 9), // v_readlane_b32 s16, v8, 63
        sop2(0, 12, 12, 16),
        sop1(MOV[1], EXEC, 18),
        0x4A04_040C, // v_add_nc_u32 v2, s12, v2
    ]);
    for threads in [20, 48, 64] {
        let want = 5 + threads * (threads - 1) / 2;
        assert_eq!(run_words(form.clone(), threads, 64), vec![want; threads as usize], "{threads}");
    }
}

/// Lockstep is slower: what a compiler makes of plain ifs, loops and votes stays lane by lane.
#[test]
fn ifs_loops_and_votes_stay_lane_by_lane() {
    let c = |reg, k| Cond { reg, k, not: false };
    let cond = |then, other| Stmt::If { cond: c(2, 30), skip: true, then, other };
    for body in [
        vec![cond(vec![Stmt::First(1), Stmt::Store(false)], vec![Stmt::Scalar(3)])],
        vec![cond(vec![Stmt::Cmp(1, c(0, 2)), Stmt::Use(1, false)], vec![]), Stmt::Cmp(1, c(1, 4)), Stmt::Read(1)],
        vec![Stmt::Loop { reg: 0, body: vec![cond(vec![Stmt::Scalar(8)], vec![]), Stmt::First(2)] }],
        vec![Stmt::Cmp(0, c(1, 4)), Stmt::Any { mask: 0, then: vec![Stmt::Scalar(8), Stmt::First(2)] }],
        vec![Stmt::Cmp(0, c(1, 4)), Stmt::Masked { mask: 0, skip: true, then: vec![Stmt::Scalar(8)], other: vec![] }],
        vec![Stmt::Wave { cond: c(2, 9), more_than: 4, then: vec![cond(vec![Stmt::Lane(0, 3)], vec![])] }],
    ] {
        for lanes in [32, 64] {
            let native = native(&body, 64, lanes);
            let p = ir::build(&native.code, native.wave64, native.vgprs).unwrap();
            assert_eq!(structure::unproved(&p, &structure::structure(&p).unwrap(), false), None, "{lanes}: {body:?}");
        }
    }
}
