//! Attacks on `v_readfirstlane_b32` in per-lane flow (`Lower::wide_first_lane` and the reads each
//! host half keeps to itself, `halves::lane_uniform` and `first_lane` in `victory_shader`):
//! hand-written GFX10 wave64 programs run on the GPU and compared with the console's values, worked
//! out by hand from the RDNA2 ISA. A refused program is never wrong. `s[2:3]` is `dst`, `s4` a flag.
//! Encodings are made by the small assembler below. Skipped without the Metal Shader Converter.

use super::addr_tests::{CANARY, Fixture, VA_A, dispatch, halves, title, try_translate_wave};
use crate::native::list::NativeList;
use crate::native::shaders;
use crate::native::title::Pipe;

const DST: usize = 0x6_0000;

// ---- a small assembler ----

const VCC: u32 = 106;
const M0: u32 = 124;
const EXEC: u32 = 126;
const END: u32 = 0xBF81_0000;
const BARRIER: u32 = 0xBF8A_0000;
const WAITCNT: u32 = 0xBF8C_0000;
const LIT: u32 = 255;

/// VGPR `n` as a nine-bit source.
const fn v(n: u32) -> u32 {
    256 + n
}
/// An inline integer constant (0..=64).
const fn k(n: u32) -> u32 {
    128 + n
}
const fn vop1(op: u32, d: u32, a: u32) -> u32 {
    0x7E00_0000 | d << 17 | op << 9 | a
}
const fn vop2(op: u32, d: u32, a: u32, b: u32) -> u32 {
    op << 25 | d << 17 | b << 9 | a
}
/// `v_cmp_*_u32 vcc, a, v[b]`.
const fn vopc(op: u32, a: u32, b: u32) -> u32 {
    0x7C00_0000 | op << 17 | b << 9 | a
}
const fn vop3(op: u32, d: u32, a: u32, b: u32, c: u32) -> [u32; 2] {
    [0xD400_0000 | op << 16 | d, a | b << 9 | c << 18]
}
const fn sop1(op: u32, d: u32, a: u32) -> u32 {
    0xBE80_0000 | d << 16 | op << 8 | a
}
const fn sop2(op: u32, d: u32, a: u32, b: u32) -> u32 {
    0x8000_0000 | op << 23 | d << 16 | b << 8 | a
}
const fn sopc(op: u32, a: u32, b: u32) -> u32 {
    0xBF00_0000 | op << 16 | b << 8 | a
}
/// A branch of `n` words past the next one (negative: back).
const fn br(op: u32, n: i32) -> u32 {
    0xBF80_0000 | op << 16 | (n as u32 & 0xFFFF)
}
const fn ds(op: u32, dst: u32, data: u32, addr: u32) -> [u32; 2] {
    [0xD800_0000 | op << 18, dst << 24 | data << 8 | addr]
}
/// `global_store_dword v1, v[data], s[2:3] offset`.
const fn store(data: u32, offset: u32) -> [u32; 2] {
    [0xDC70_8000 | offset, 2 << 16 | data << 8 | 1]
}
const LT: u32 = 0xC1;
const EQ: u32 = 0xC2;
const GT: u32 = 0xC4;
const NE: u32 = 0xC5;
const X: u32 = 0x10;
const MOV: u32 = 1;
const RFL: u32 = 2;
const ADD: u32 = 0x25;
const AND: u32 = 0x1B;
const SHL: u32 = 0x1A;
const SHR: u32 = 0x16;
const SMOV: u32 = 3;
const SMOV64: u32 = 4;
const SAVEEXEC: u32 = 0x24;
const SCC0: u32 = 4;
const SCC1: u32 = 5;
const VCCZ: u32 = 6;
const EXECZ: u32 = 8;
const EXECNZ: u32 = 9;

macro_rules! code {
    ($($e:expr),* $(,)?) => {{
        let mut w: Vec<u32> = Vec::new();
        $(w.extend_from_slice($e.as_ref());)*
        w
    }};
}

const fn mov(d: u32, a: u32) -> [u32; 1] {
    [vop1(MOV, d, a)]
}
const fn rfl(s: u32, a: u32) -> [u32; 1] {
    [vop1(RFL, s, v(a))]
}
const fn smov64(d: u32, a: u32) -> [u32; 1] {
    [sop1(SMOV64, d, a)]
}
const fn smov(d: u32, a: u32) -> [u32; 1] {
    [sop1(SMOV, d, a)]
}
/// EXEC keeps the console lanes past `n`.
const fn past(n: u32) -> [u32; 1] {
    [vopc(LT + X, k(n), 6)]
}
/// EXEC keeps the console lanes below `n`.
const fn below(n: u32) -> [u32; 1] {
    [vopc(GT + X, k(n), 6)]
}
const SAVE: [u32; 1] = smov64(10, EXEC);
const BACK: [u32; 1] = smov64(EXEC, 10);
const ALL: [u32; 1] = smov64(EXEC, 193);
/// `v5 = 1000 + v0`, `v6` the console lane, `v1` the slot's byte.
const PRE: [u32; 4] =
    [vop2(ADD, 5, LIT, 0), 1000, vop2(AND, 6, k(63), 0), vop2(SHL, 1, k(2), 0)];
/// EXEC's lanes store `s7`.
const OUT: [u32; 4] = [vop1(MOV, 2, 7), store(2, 0)[0], store(2, 0)[1], END];

// ---- running ----

struct Case {
    name: &'static str,
    body: Vec<u32>,
    threads: u32,
    wave64: bool,
    rsrc2: u32,
    flag: u32,
    /// The console's value per thread (`None`: not compared).
    want: Box<dyn Fn(u32) -> Option<u32>>,
}

fn case(name: &'static str, body: Vec<u32>, want: impl Fn(u32) -> u32 + 'static) -> Case {
    Case {
        name,
        body,
        threads: 128,
        wave64: true,
        rsrc2: 0,
        flag: 0,
        want: Box::new(move |t| Some(want(t))),
    }
}

impl Case {
    fn threads(self, threads: u32) -> Case {
        Case { threads, ..self }
    }
    fn wave32(self) -> Case {
        Case { wave64: false, ..self }
    }
    fn lds(self) -> Case {
        Case { rsrc2: self.rsrc2 | 1 << 15, ..self }
    }
    fn rsrc2(self, bits: u32) -> Case {
        Case { rsrc2: self.rsrc2 | bits, ..self }
    }
    fn flag(self, flag: u32) -> Case {
        Case { flag, ..self }
    }
}

enum Got {
    Refused(String),
    Skipped,
    Right,
    Wrong(String),
}

fn run(c: &Case) -> Got {
    let words = [&PRE[..], &c.body].concat();
    let cs = match try_translate_wave(&words, 5, c.rsrc2, c.threads, c.wave64, shaders::options()) {
        Ok(cs) => cs,
        Err(e) => return Got::Refused(e.to_string()),
    };
    let Some(mut t) = title() else { return Got::Skipped };
    let f = Fixture::new(&t);
    let [lo, hi] = halves(VA_A + 0x4_0000);
    dispatch(&mut t, &cs, &[0, 0, lo, hi, c.flag], false);
    assert_eq!(t.shaders.refusals(), 0, "{}: {:?}", c.name, t.shaders.refused);
    let got = f.get(DST, c.threads as usize);
    let bad: Vec<String> = (0..c.threads)
        .filter_map(|i| {
            let want = (c.want)(i)?;
            let g = got[i as usize];
            (g != want).then(|| format!("{i}:{g} (console {want})"))
        })
        .collect();
    if bad.is_empty() {
        Got::Right
    } else {
        Got::Wrong(format!("{} threads, {}", bad.len(), bad[..bad.len().min(6)].join(", ")))
    }
}

/// Runs the cases, prints the table, and fails on any wrong one.
fn table(cases: Vec<Case>) {
    let mut wrong = Vec::new();
    for c in &cases {
        let line = match run(c) {
            Got::Refused(why) => format!("refused | {why}"),
            Got::Skipped => "skipped |".to_string(),
            Got::Right => "right   |".to_string(),
            Got::Wrong(how) => {
                wrong.push(format!("{}: {how}", c.name));
                format!("WRONG   | {how}")
            }
        };
        println!("{:60} | {line}", format!("{} ({})", c.name, c.threads));
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

fn lane(t: u32) -> u32 {
    t % 64
}
fn wave(t: u32) -> u32 {
    t / 64
}
/// `x` for the lanes past `n`, the canary for the others.
fn on(t: u32, n: u32, x: u32) -> u32 {
    if lane(t) > n { x } else { CANARY }
}

// ---- lane_uniform ----

#[test]
fn values_lane_uniform_may_take_for_the_waves() {
    table(vec![
        // v8 = (lane < 20 ? v0 : 7) >> 6: 1 in wave 1's lanes below 20, 0 in the others.
        case(
            "thread id copied under a partial EXEC, then >> 6",
            code![mov(7, k(7)), SAVE, below(20), mov(7, v(0)), BACK, [vop2(SHR, 8, k(6), 7)], rfl(7, 8), OUT],
            |t| wave(t),
        ),
        case(
            "the same, masked with ~63",
            code![
                mov(7, k(7)), SAVE, below(20), mov(7, v(0)), BACK,
                [vop2(AND, 8, LIT, 7), 0xFFFF_FFC0], rfl(7, 8), OUT
            ],
            |t| 64 * wave(t),
        ),
        case(
            "thread id copied on one arm of a branch, then >> 6",
            code![
                mov(7, k(7)), SAVE, below(20), [br(EXECZ, 1)], mov(7, v(0)), BACK,
                [vop2(SHR, 8, k(6), 7)], rfl(7, 8), OUT
            ],
            |t| wave(t),
        ),
        case(
            "thread id >> 6 (uniform)",
            code![[vop2(SHR, 8, k(6), 0)], past(20), rfl(7, 8), OUT],
            |t| on(t, 20, wave(t)),
        ),
        case(
            "a join of two constants on a per-lane branch",
            code![
                mov(3, k(20)), SAVE, below(40), [br(EXECZ, 1)], mov(3, k(10)), BACK, past(35), rfl(7, 3), OUT
            ],
            |t| on(t, 35, 10),
        ),
        case(
            "a constant over another under a partial EXEC",
            code![mov(3, k(10)), SAVE, past(31), mov(3, k(20)), BACK, past(9), rfl(7, 3), OUT],
            |t| on(t, 9, 10),
        ),
        case(
            "a select by a constant lane mask",
            code![
                smov64(8, LIT), [0x00FF_0000], vop3(0x101, 3, k(1), k(2), 8), past(20), rfl(7, 3), OUT
            ],
            |t| on(t, 20, 2),
        ),
        case(
            "a select by a uniform condition",
            code![
                [sop1(SMOV, 8, k(3))], vop3(LT, 8, k(1), k(2), 0), vop3(0x101, 3, k(1), k(2), 8), past(20),
                rfl(7, 3), OUT
            ],
            |t| on(t, 20, 2),
        ),
        case(
            "exec_lo moved to a VGPR",
            code![mov(3, EXEC), past(20), rfl(7, 3), OUT],
            |t| on(t, 20, u32::MAX),
        ),
        case(
            "exec_lo moved to a VGPR under a partial EXEC",
            code![mov(3, k(5)), past(40), mov(3, EXEC + 1), rfl(7, 3), OUT],
            |t| on(t, 40, 0xFFFF_FE00),
        ),
        case(
            "a lane's value read by name, moved to every lane",
            code![vop3(0x360, 8, v(0), k(37), 0), mov(3, 8), past(20), rfl(7, 3), OUT],
            |t| on(t, 20, 64 * wave(t) + 37),
        ),
        case(
            "a DPP quad permute of the lane",
            code![[vop1(MOV, 3, 0xFA), 0xFF00_0000 | 0x1B << 8], past(8), rfl(7, 3), OUT],
            // quad_perm [3,2,1,0]: lane 9 of quad 8..11 reads 10.
            |t| on(t, 8, 64 * wave(t) + 10),
        ),
        case(
            "a DPP permute of a uniform value",
            code![mov(4, 4), [vop1(MOV, 3, 0xFA), 0xFF00_0004 | 0x1B << 8], past(40), rfl(7, 3), OUT],
            |t| on(t, 40, 77),
        )
        .flag(77),
        case(
            "v_permlanex16 of the lane",
            code![vop3(0x378, 3, v(0), 193, 193), past(40), rfl(7, 3), OUT],
            // Lane 41 is in row 32..47, the other row is 48..63; selector 15: lane 63.
            |t| on(t, 40, 64 * wave(t) + 63),
        ),
        case(
            "a 16-bit write over a lane's value",
            // v_add_nc_u16 v3.lo, 3, 4 keeps the high half, the lane's.
            code![[vop2(SHL, 3, k(20), 0)], vop3(0x303, 3, k(3), k(4), 0), past(40), rfl(7, 3), OUT],
            |t| on(t, 40, (64 * wave(t) + 41) << 20 | 7),
        ),
        case(
            "v_cvt_f16_f32 over a lane's value",
            code![[vop2(SHL, 3, k(20), 0)], [vop1(0x0A, 3, 242)], past(40), rfl(7, 3), OUT],
            |t| on(t, 40, ((64 * wave(t) + 41) << 20) & 0xFFFF_0000 | 0x3C00),
        ),
        case(
            "v_fmac over a lane's value",
            // v3 = float(v0); v3 += 1.0 * 1.0
            code![[vop1(0x06, 3, v(0))], mov(4, 242), [vop2(0x2B, 3, 242, 4)], past(40), rfl(7, 3), OUT],
            |t| on(t, 40, ((64 * wave(t) + 42) as f32).to_bits()),
        ),
        case(
            "v_swap with a lane's value",
            code![mov(3, v(0)), mov(4, 4), [vop1(0x65, 3, v(4))], past(40), rfl(7, 4), OUT],
            |t| on(t, 40, 64 * wave(t) + 41),
        )
        .flag(9),
        case(
            "v_movrels of a lane's value",
            code![mov(8, 4), mov(9, v(0)), smov(M0, k(1)), [vop1(0x43, 3, v(8))], past(40), rfl(7, 3), OUT],
            |t| on(t, 40, 64 * wave(t) + 41),
        )
        .flag(9),
    ]);
}

// ---- LDS that changes between a divergent loop's turns ----

#[test]
fn an_lds_word_read_in_a_loop_lanes_leave_at_different_turns() {
    // Lane l runs 1 + l/32 turns; each turn reads the word into v3, thread 0 adds one, barriers
    // around. After the loop v3 is the turn of the lane's own last: 0 in half 0, 1 in half 1.
    table(vec![case(
        "LDS word of each lane's last turn",
        code![
            mov(4, k(0)), mov(7, k(0)),
            vop3(GT, 8, k(1), v(0), 0), // s[8:9]: thread 0
            SAVE,
            [vop2(SHR, 9, k(5), 6)],
            smov(12, k(0)),
            ds(0x0D, 0, 7, 4), [WAITCNT, BARRIER],
            // loop:
            ds(0x36, 3, 0, 4), [WAITCNT, BARRIER],
            vop3(0x101, 8, k(0), k(1), 8),
            ds(0x00, 0, 8, 4), [WAITCNT, BARRIER],
            [vopc(LT + X, 12, 9)],
            [sop2(0, 12, 12, k(1)), br(EXECNZ, -13)],
            BACK, past(20), rfl(7, 3), OUT
        ],
        |t| on(t, 20, 0),
    )
    .lds()]);
}

// ---- read_alone ----

#[test]
fn reads_read_alone_may_take() {
    table(vec![
        case(
            "v_swap of a lane's value into a uniform register, under the read's EXEC",
            code![past(9), mov(3, v(0)), mov(4, 4), [vop1(0x65, 3, v(4))], rfl(7, 4), OUT],
            |t| on(t, 9, 64 * wave(t) + 10),
        )
        .flag(9),
        case(
            "v_movrels past a uniform register, under the read's EXEC",
            code![
                past(9), mov(8, 4), mov(9, v(0)), smov(M0, k(1)), [vop1(0x43, 3, v(8))], rfl(7, 3), OUT
            ],
            |t| on(t, 9, 64 * wave(t) + 10),
        )
        .flag(9),
        case(
            "v_movreld of a uniform value elsewhere, under the read's EXEC",
            code![
                past(9), mov(8, v(0)), mov(10, 4), smov(M0, k(1)), [vop1(0x42, 8, v(10))], rfl(7, 8), OUT
            ],
            |t| on(t, 9, 64 * wave(t) + 10),
        )
        .flag(9),
        case(
            "a uniform value under the read's EXEC (exact alone)",
            code![past(9), [vop2(ADD, 3, 4, 6)], mov(3, 4), rfl(7, 3), OUT],
            |t| on(t, 9, 9),
        )
        .flag(9),
        case(
            "v_fmac into a lane's value under the read's EXEC",
            code![past(9), [vop1(0x06, 3, v(0))], mov(4, 242), [vop2(0x2B, 3, 242, 4)], rfl(7, 3), OUT],
            |t| on(t, 9, ((64 * wave(t) + 11) as f32).to_bits()),
        ),
        case(
            "a 16-bit write over a lane's value under the read's EXEC",
            code![past(9), [vop2(SHL, 3, k(20), 0)], vop3(0x303, 3, k(3), k(4), 0), rfl(7, 3), OUT],
            |t| on(t, 9, (64 * wave(t) + 10) << 20 | 7),
        ),
        case(
            "the result seen by lanes EXEC did not have",
            code![mov(3, k(0)), past(40), mov(3, 4), rfl(7, 3), ALL, OUT],
            |_| 9,
        )
        .flag(9),
        case(
            "the result compared and branched on",
            code![
                mov(3, k(0)), past(40), mov(3, 4), rfl(8, 3), smov(7, k(1)), [sopc(6, 8, k(9)), br(SCC0, 1)],
                smov(7, k(2)), ALL, OUT
            ],
            |_| 2,
        )
        .flag(9),
        case(
            "the result through s_cselect to every lane",
            code![
                mov(3, k(0)), past(40), mov(3, 4), rfl(8, 3), [sopc(6, 8, k(9))], [sop2(0x0A, 7, k(5), k(6))],
                ALL, OUT
            ],
            |_| 5,
        )
        .flag(9),
        case(
            "EXEC saved, widened, narrowed again to the same SGPRs",
            code![
                mov(3, v(0)), SAVE, past(9), smov64(12, EXEC), mov(3, 4), BACK, past(5), rfl(7, 3), OUT
            ],
            |t| on(t, 5, 64 * wave(t) + 6),
        )
        .flag(9),
    ]);
}

// ---- results outliving the lanes that read ----

#[test]
fn results_seen_by_lanes_that_skipped_the_read() {
    table(vec![
        // Wave 0's threads below 40 run it; the wave's s7 is the flag for all of its lanes.
        case(
            "a uniform value read in an if, used by every lane after",
            code![
                mov(3, 4), smov(7, k(5)), SAVE, [vopc(GT + X, k(40), 0)], [br(EXECZ, 1)], rfl(7, 3), BACK, OUT
            ],
            |t| if wave(t) == 0 { 9 } else { 5 },
        )
        .flag(9),
        case(
            "a lane's value read in an if, used by every lane after",
            code![
                smov(7, k(5)), SAVE, [vopc(GT, k(40), 0)], [sop1(SAVEEXEC, 12, VCC), br(EXECZ, 1)], rfl(7, 5),
                BACK, OUT
            ],
            |t| if wave(t) == 0 { 1000 } else { 5 },
        ),
        case(
            "a lane's value read in a nested if, used by every lane after",
            code![
                smov(7, k(5)), SAVE, below(50), [br(EXECZ, 4)], past(3), [br(EXECZ, 2)], past(36), rfl(7, 5),
                BACK, OUT
            ],
            |t| 1000 + 64 * wave(t) + 37,
        ),
        case(
            "a loop lanes leave at different turns, its last read used by all",
            // Each turn reads the first lane left and drops it and the 15 after it.
            code![
                SAVE, smov(8, k(0)),
                rfl(7, 6), // loop
                [vop2(ADD, 9, 7, 6)], [sop2(0, 12, 7, k(15))], [vopc(LT + X, 12, 6)], [br(EXECNZ, -5)], BACK, OUT
            ],
            |_| 48,
        ),
        case(
            "a read after a loop lanes left at different turns",
            code![
                SAVE, mov(3, v(6)),
                [vop2(ADD, 3, k(16), 3)], // loop
                [vopc(GT + X, k(50), 3)], [br(EXECNZ, -3)], BACK, past(20), rfl(7, 3), OUT
            ],
            // lane 21: 37, 53
            |t| on(t, 20, 53),
        ),
    ]);
}

// ---- waterfalls ----

/// `v8..v11` = 100 + thread, 200 +, 300 +, 400 +; `v7` = lane & 3.
fn waterfall(before: &[u32], body: &[u32], after: &[u32]) -> Vec<u32> {
    let mut w = code![
        [vop2(AND, 7, k(3), 6)],
        [vop2(ADD, 8, LIT, 0), 100],
        [vop2(ADD, 9, LIT, 0), 200],
        [vop2(ADD, 10, LIT, 0), 300],
        [vop2(ADD, 11, LIT, 0), 400],
        mov(2, k(0)),
        mov(12, k(0)),
        SAVE,
        before,
    ];
    let mut turn = code![rfl(7, 7), [vopc(EQ, 7, 7), sop1(SAVEEXEC, 12, VCC)], smov(M0, 7), body];
    turn.push(sop2(0x13, EXEC, EXEC, 12));
    turn.push(br(EXECNZ, -(turn.len() as i32 + 1)));
    w.extend(turn);
    w.extend(BACK);
    w.extend(after);
    w.extend(code![store(2, 0), [END]]);
    w
}

const MOVRELS: [u32; 1] = [vop1(0x43, 2, v(8))];

fn picked(t: u32) -> u32 {
    t + 100 * (1 + (t & 3))
}

#[test]
fn index_waterfalls() {
    table(vec![
        case("a register-index waterfall", waterfall(&[], &MOVRELS, &[]), picked),
        case(
            "its body changes the index",
            waterfall(&[], &code![MOVRELS, [vop2(ADD, 7, k(1), 7)]], &[]),
            picked,
        ),
        case(
            "its body writes the next index of every lane",
            waterfall(&[], &code![MOVRELS, mov(7, k(2))], &[]),
            picked,
        ),
        case(
            "its body counts the lane's turns",
            waterfall(&[], &code![MOVRELS, [vop2(ADD, 12, k(1), 12)]], &code![[vop2(SHL, 12, k(16), 12)], [vop2(ADD, 2, v(2), 12)]]),
            |t| picked(t) + 0x1_0000,
        ),
        case(
            "its body keeps the index read",
            waterfall(&[], &code![MOVRELS, mov(12, 7)], &code![[vop2(SHL, 12, k(16), 12)], [vop2(ADD, 2, v(2), 12)]]),
            |t| picked(t) + ((t & 3) << 16),
        ),
        case(
            "the index read last is used after the loop",
            waterfall(&[], &MOVRELS, &code![mov(12, 7), [vop2(SHL, 12, k(16), 12)], [vop2(ADD, 2, v(2), 12)]]),
            |t| picked(t) + (3 << 16),
        ),
        case(
            "m0 is used after the loop",
            waterfall(&[], &MOVRELS, &code![mov(12, M0), [vop2(SHL, 12, k(16), 12)], [vop2(ADD, 2, v(2), 12)]]),
            |t| picked(t) + (3 << 16),
        ),
        case(
            "the mask of the lanes left is data in the body",
            // s12 = the low lanes on before the turn's drop: lanes whose index is not yet done.
            waterfall(&[], &code![MOVRELS, mov(12, 12)], &code![mov(2, v(12))]),
            |t| [0xFFFF_FFFF, 0xEEEE_EEEE, 0xCCCC_CCCC, 0x8888_8888][(t & 3) as usize],
        ),
        case(
            "entered with lanes of half 0 alone",
            waterfall(&below(20), &MOVRELS, &[]),
            |t| if lane(t) < 20 { picked(t) } else { 0 },
        ),
        case(
            "entered with lanes of half 1 alone",
            waterfall(&past(40), &MOVRELS, &[]),
            |t| if lane(t) > 40 { picked(t) } else { 0 },
        ),
        case("entered with EXEC empty", waterfall(&smov64(EXEC, k(0)), &MOVRELS, &[]), |_| 0),
        case(
            "entered with EXEC empty, the index then used",
            // The console runs the turn once, EXEC empty: s7 = lane 0's index.
            waterfall(&smov64(EXEC, k(0)), &MOVRELS, &mov(2, 7)),
            |_| 0,
        ),
        case(
            "two in turn",
            {
                let mut w = waterfall(&[], &MOVRELS, &[]);
                w.truncate(w.len() - 3);
                w.extend(code![mov(8, v(2)), mov(12, v(2)), SAVE]);
                w.extend(code![
                    rfl(7, 7), [vopc(EQ, 7, 7), sop1(SAVEEXEC, 12, VCC)], smov(M0, 7), [vop1(0x42, 8, v(12))],
                    [sop2(0x13, EXEC, EXEC, 12), br(EXECNZ, -7)], BACK, mov(2, v(11)), store(2, 0), [END]
                ]);
                w
            },
            |t| if t & 3 == 3 { picked(t) } else { t + 400 },
        ),
        case(
            "inside a loop on a count",
            {
                // Two turns of the waterfall, the index one further the second time; v14 sums.
                let mut inner = waterfall(&[], &MOVRELS, &[]);
                inner.truncate(inner.len() - 3);
                let head = 10; // up to mov v12
                let mut w = inner[..head].to_vec();
                w.extend(code![mov(14, k(0)), smov(13, k(0))]);
                let mut turn = inner[head..].to_vec();
                turn.extend(code![
                    [vop2(ADD, 14, v(2), 14)], [vop2(ADD, 7, k(1), 7)], [vop2(AND, 7, k(3), 7)],
                    [sop2(0, 14, 14, k(1))], [sopc(0x0A, 14, k(2))]
                ]);
                turn.push(br(SCC1, -(turn.len() as i32 + 1)));
                w.extend(code![smov(14, k(0))]);
                w.extend(turn);
                w.extend(code![mov(2, v(14)), store(2, 0), [END]]);
                w
            },
            |t| 2 * t + 100 * (1 + (t & 3)) + 100 * (1 + ((t + 1) & 3)),
        ),
    ]);
}

// ---- EXEC ----

#[test]
fn exec_empty_remade_and_in_one_half() {
    table(vec![
        case(
            "EXEC empty, a lane's value",
            code![smov64(EXEC, k(0)), rfl(7, 5), ALL, OUT],
            |t| 1000 + 64 * wave(t),
        ),
        case(
            "EXEC empty by a compare, lanes leave for the end after",
            code![SAVE, [vopc(GT + X, k(0), 6)], rfl(7, 5), BACK, OUT],
            |t| 1000 + 64 * wave(t),
        ),
        case(
            "EXEC empty in wave 1 alone",
            code![SAVE, [vopc(GT, k(60), 0), sop1(SAVEEXEC, 12, VCC)], past(3), rfl(7, 5), BACK, OUT],
            |t| if wave(t) == 0 { 1004 } else { 1064 },
        ),
        case(
            "lane 0's stale value with EXEC empty: not the lanes' since",
            // v5 += 7 in lanes past 0, then EXEC empty: lane 0's v5 is the old one.
            code![SAVE, past(0), [vop2(ADD, 5, k(7), 5)], smov64(EXEC, k(0)), rfl(7, 5), BACK, OUT],
            |t| 1000 + 64 * wave(t),
        ),
        case(
            "EXEC remade each turn of a loop on a count",
            code![
                smov(8, k(0)), smov(9, k(0)),
                // loop: lanes past 20 * turn
                ALL, [sop2(0x26, 12, 9, k(20))], [vopc(LT + X, 12, 6)], rfl(7, 5),
                [sop2(0, 8, 8, 7)], [sop2(0, 9, 9, k(1))], [sopc(0x0A, 9, k(3))], [br(SCC1, -8)],
                ALL, smov(7, 8), OUT
            ],
            |t| 3 * (1000 + 64 * wave(t)) + 1 + 21 + 41,
        ),
        case(
            "EXEC alternating between two saved masks in a loop",
            code![
                SAVE, vop3(LT, 12, k(40), v(6), 0), vop3(GT, 14, k(10), v(6), 0), smov(8, k(0)), smov(9, k(0)),
                // loop
                smov64(EXEC, 12), rfl(7, 5), [sop2(0, 8, 8, 7)], smov64(16, 12), smov64(12, 14), smov64(14, 16),
                [sop2(0, 9, 9, k(1))], [sopc(0x0A, 9, k(3))], [br(SCC1, -9)],
                BACK, smov(7, 8), OUT
            ],
            |t| 3 * (1000 + 64 * wave(t)) + 41 + 0 + 41,
        ),
        case(
            "a half with no lane on keeps a stale register, then reads it",
            // v8 = s7 under lanes 40+; half 0's v8 stays 3.
            code![mov(8, k(3)), SAVE, past(40), rfl(7, 5), mov(8, 7), BACK, rfl(7, 8), OUT],
            |_| 3,
        ),
        case(
            "the first lane only in half 1 of wave 1",
            code![[vopc(LT + X, LIT, 0), 100], rfl(7, 5), ALL, OUT],
            |t| if wave(t) == 0 { 1000 } else { 1101 },
        ),
    ]);
}

// ---- lane 0 never reaches ----

/// The lanes `test` (a compare into EXEC) keeps go on through `at` and store; the others end.
fn left(test: u32, at: &[u32]) -> Vec<u32> {
    let body = code![at, OUT];
    code![[test], [br(EXECZ, body.len() as i32 - 1)], body]
}

#[test]
fn blocks_lane_0_never_reaches() {
    table(vec![
        case(
            "EXEC empty in a block only thread 5 reaches",
            left(vopc(EQ + X, k(5), 0), &code![SAVE, smov64(EXEC, k(0)), rfl(7, 5), BACK]),
            |t| if t == 5 { 1000 } else { CANARY },
        ),
        case(
            "EXEC empty in a block lanes 1 to 31 reach by two branches",
            {
                let body = code![SAVE, smov64(EXEC, k(0)), rfl(7, 5), BACK, OUT];
                code![
                    below(32), [br(EXECZ, body.len() as i32 + 1)], past(0), [br(EXECZ, body.len() as i32 - 1)], body
                ]
            },
            |t| if (1..32).contains(&lane(t)) { 1000 + 64 * wave(t) } else { CANARY },
        ),
        case(
            "a title barrier past lanes that ended: first lane on is 10",
            left(past(9)[0], &code![[BARRIER], rfl(7, 5)]),
            |t| on(t, 9, 1010 + 64 * wave(t)),
        ),
        case(
            "the same after an earlier exchange",
            code![rfl(8, 5), [vop2(ADD, 5, 8, 5)], left(past(9)[0], &code![[BARRIER], rfl(7, 5)])],
            |t| on(t, 9, 2010 + 128 * wave(t)),
        ),
        case(
            "a title barrier past lanes that ended: only half 1 goes on",
            left(past(40)[0], &code![[BARRIER], rfl(7, 5)]),
            |t| on(t, 40, 1041 + 64 * wave(t)),
        ),
        case(
            "the same after an earlier exchange (half 1 alone)",
            code![rfl(8, 5), [vop2(ADD, 5, 8, 5)], left(past(40)[0], &code![[BARRIER], rfl(7, 5)])],
            |t| on(t, 40, 2041 + 128 * wave(t)),
        ),
        case(
            "a title barrier past lanes that ended, EXEC then narrowed",
            left(past(9)[0], &code![[BARRIER], past(35), rfl(7, 5)]),
            |t| on(t, 35, 1036 + 64 * wave(t)),
        ),
        case(
            "a title barrier past lanes that ended, EXEC then empty",
            left(past(9)[0], &code![[BARRIER], SAVE, smov64(EXEC, k(0)), rfl(7, 5), BACK]),
            |t| on(t, 9, 1000 + 64 * wave(t)),
        ),
        case(
            "one wave, LDS: a title barrier past lanes that ended",
            left(past(9)[0], &code![[BARRIER], rfl(7, 5)]),
            |t| on(t, 9, 1010),
        )
        .threads(64)
        .lds(),
        case(
            "one wave, LDS: the same, only half 1 goes on",
            left(past(40)[0], &code![[BARRIER], rfl(7, 5)]),
            |t| on(t, 40, 1041),
        )
        .threads(64)
        .lds(),
        case(
            "a ballot (not a first lane) past a title barrier and lanes that ended",
            left(past(9)[0], &code![[BARRIER], [sop1(0x10, 7, EXEC)]]),
            |t| on(t, 9, 54),
        ),
        case(
            "a ballot past a title barrier, half 0 ended",
            left(past(40)[0], &code![[BARRIER], [sop1(0x10, 7, EXEC)]]),
            |t| on(t, 40, 23),
        ),
        case(
            "a title barrier one wave never reaches",
            left(vopc(GT + X, k(64), 0), &code![[BARRIER], rfl(7, 5)]),
            |t| if t < 64 { 1000 } else { CANARY },
        ),
        case(
            "a title barrier wave 1 skips by the wave number in an SGPR",
            {
                let body = code![[BARRIER], rfl(7, 5), OUT];
                code![
                    [sop2(0x0E, 8, 5, LIT), 0xFC0], [sopc(6, 8, k(0))], [br(SCC0, body.len() as i32 - 1)], body
                ]
            },
            |t| if t < 64 { 1000 } else { CANARY },
        )
        .rsrc2(1 << 10),
        case(
            "a read wave 1 skips by the wave number in an SGPR",
            {
                let body = code![rfl(7, 5)];
                code![
                    smov(7, k(3)), [sop2(0x0E, 8, 5, LIT), 0xFC0], [sopc(6, 8, k(0))],
                    [br(SCC0, body.len() as i32)], body, OUT
                ]
            },
            |t| if t < 64 { 1000 } else { 3 },
        )
        .rsrc2(1 << 10),
    ]);
}

// ---- where the halves cannot meet ----

#[test]
fn reads_the_halves_cannot_meet_at() {
    table(vec![
        case(
            "an SCC of a wave's own first lane read, another read behind it",
            code![
                smov(7, k(3)), [vop2(SHR, 8, k(6), 0)], rfl(8, 8), [sopc(6, 8, k(1)), br(SCC0, 1)], rfl(7, 5), OUT
            ],
            |t| if wave(t) == 1 { 1064 } else { 3 },
        ),
        case(
            "an SCC of a wide first lane read, another read behind it",
            code![
                smov(7, k(3)), past(33), rfl(8, 0), [sopc(6, 8, k(34)), br(SCC0, 1)], rfl(7, 5), ALL, OUT
            ],
            |t| if wave(t) == 0 { 1034 } else { 3 },
        ),
        case(
            "reads in both arms of a per-lane branch",
            code![
                smov(7, k(3)), SAVE, below(40), [br(EXECZ, 1)], rfl(7, 5), [sop2(0x15, EXEC, 10, EXEC)],
                [br(EXECZ, 1)], rfl(8, 5), BACK, [sop2(0, 7, 7, 8)], OUT
            ],
            |t| 2 * (1000 + 64 * wave(t)) + 40,
        ),
        case(
            "a read in a per-lane loop, each wave its own turns",
            code![
                SAVE, smov(8, k(0)), [vop2(SHR, 9, k(6), 0)], [vop2(ADD, 9, k(1), 9)],
                rfl(7, 5), [sop2(0, 8, 8, 7)], [vop2(ADD, 9, 193, 9)], [vopc(LT + X, k(0), 9)], [br(EXECNZ, -5)],
                BACK, smov(7, 8), OUT
            ],
            |t| (1 + wave(t)) * (1000 + 64 * wave(t)),
        ),
        case(
            "lanes leave a loop by a read that half 1 alone still makes",
            code![
                SAVE, smov(8, k(0)),
                rfl(7, 5), [sop2(0, 8, 8, 7)], [vopc(LT + X, 7, 5)], [vopc(LT + X, k(31), 6)],
                [sopc(0x0A, 8, LIT), 3000], [br(SCC1, -7)],
                BACK, smov(7, 8), OUT
            ],
            // Turn 1: 1000 + 64w. EXEC then lanes past 31: 1032 + 64w, 1033 + 64w, ...
            |t| {
                let w = 64 * wave(t);
                let mut s = 1000 + w;
                let mut n = 32;
                while s < 3000 {
                    s += 1000 + w + n;
                    n += 1;
                }
                s
            },
        ),
    ]);
}

/// `v8 = (v_cvt_u32_f32 of 65536 / float(s4))`, the start of the console compiler's division by a
/// scalar (here without `v_rcp`: the numbers are small and whole).
const DIVISOR: [u32; 4] = [
    vop1(6, 8, 4),          // v_cvt_f32_u32 v8, s4
    vop2(0x08, 8, LIT, 8),  // v_mul_f32 v8, 4.0, v8
    0x4080_0000,
    vop1(7, 8, v(8)),       // v_cvt_u32_f32 v8, v8
];

/// `v2`, stored by every lane.
const OUT_V2: [u32; 3] = [store(2, 0)[0], store(2, 0)[1], END];

/// Programs the halves cannot meet in, whose read is of one value in every lane that runs it.
fn one_value() -> Vec<Case> {
    let flag = 11;
    let gated = |n: u32, inner: Vec<u32>| {
        code![mov(2, k(7)), SAVE, past(n), [br(EXECZ, inner.len() as i32)], inner, BACK, OUT_V2]
    };
    let mut all = Vec::new();
    for n in [0, 20, 31, 40, 62] {
        all.push(
            case(
                "a divisor read in an if",
                gated(n, code![DIVISOR, rfl(9, 8), [sop2(0, 9, 9, 9)], mov(2, 9)]),
                move |t| if lane(t) > n { 88 } else { 7 },
            )
            .flag(flag),
        );
        // The shape of a title's program refused after the wide reads came: a title barrier each
        // turn of a loop the whole group takes.
        all.push(
            case(
                "a divisor read in an if of a loop with a title barrier",
                code![
                    mov(2, k(0)), smov(13, k(0)),
                    SAVE, past(n), [br(EXECZ, 7)], DIVISOR, rfl(9, 8), [sop2(0, 9, 9, 9)], [vop2(ADD, 2, 9, 2)],
                    BACK, [BARRIER], [sop2(0, 13, 13, k(1))], [sopc(0x0A, 13, k(3))], [br(SCC1, -15)],
                    OUT_V2
                ],
                move |t| if lane(t) > n { 3 * 88 } else { 0 },
            )
            .flag(flag),
        );
        // Each wave its own turns, some lanes more than others, a title barrier behind the loop.
        all.push(
            case(
                "a divisor read in a per-lane loop, a title barrier after it",
                code![
                    mov(2, k(0)), SAVE, [vop2(AND, 9, k(3), 0)], [vop2(ADD, 9, k(1), 9)], past(n), [br(EXECZ, 11)],
                    DIVISOR, rfl(9, 8), [sop2(0, 9, 9, 9)], [vop2(ADD, 2, 9, 2)], [vop2(ADD, 9, 193, 9)],
                    [vopc(LT + X, k(0), 9)], [br(EXECNZ, -10)],
                    [br(0, 0)], BACK, [BARRIER], OUT_V2
                ],
                move |t| if lane(t) > n { 88 * ((t & 3) + 1) } else { 0 },
            )
            .flag(flag),
        );
    }
    all
}

#[test]
fn one_value_in_every_lane_that_runs_the_read() {
    for c in &one_value() {
        match run(c) {
            Got::Right | Got::Skipped => {}
            Got::Refused(why) => panic!("{} refused: {why}", c.name),
            Got::Wrong(how) => panic!("{}: {how}", c.name),
        }
    }
}

/// Near misses: a lane that did not run the read sees it, or lanes hold other values.
#[test]
fn not_one_value_in_every_lane_that_runs_the_read() {
    let flag = 11;
    let gated = |n: u32, inner: Vec<u32>, after: Vec<u32>| {
        code![mov(2, k(7)), smov(7, k(3)), SAVE, past(n), [br(EXECZ, inner.len() as i32)], inner, BACK, after]
    };
    let mut all = Vec::new();
    for n in [20u32, 31, 40] {
        // The wave's lanes that skipped see the read: a join.
        all.push(
            case("the read joined after the if", gated(n, code![DIVISOR, rfl(7, 8)], OUT.to_vec()), |_| 44).flag(flag),
        );
        all.push(
            case(
                "a scalar made of it joined after the if",
                gated(n, code![DIVISOR, rfl(9, 8), [sop2(0, 7, 9, 9)]], OUT.to_vec()),
                |_| 88,
            )
            .flag(flag),
        );
        // No branch: the lanes past EXEC see it too.
        all.push(
            case(
                "no branch round it",
                code![smov(7, k(3)), SAVE, past(n), DIVISOR, rfl(7, 8), BACK, OUT],
                |_| 44,
            )
            .flag(flag),
        );
        // Each lane its own value.
        all.push(
            case(
                "an operand of the lane's",
                gated(n, code![DIVISOR, [vop2(ADD, 8, v(6), 8)], rfl(9, 8), mov(2, 9)], OUT_V2.to_vec()),
                move |t| if lane(t) > n { 44 + n + 1 } else { 7 },
            )
            .flag(flag),
        );
        // Written under a wider EXEC, then in some lanes only.
        all.push(
            case(
                "partly written before",
                code![
                    mov(2, k(7)), mov(8, k(5)), SAVE, below(50), [br(EXECZ, 1)], mov(8, 4), BACK, past(n),
                    [br(EXECZ, 2)], rfl(9, 8), mov(2, 9), BACK, OUT_V2
                ],
                move |t| if lane(t) > n { 11 } else { 7 },
            )
            .flag(flag),
        );
        // A scalar of the turn.
        all.push(
            case(
                "a scalar counted in the loop",
                code![
                    mov(2, k(0)), smov(12, k(0)), SAVE, [vop2(AND, 9, k(3), 0)], [vop2(ADD, 9, k(1), 9)], past(n), [br(EXECZ, 9)],
                    [sop2(0, 12, 12, k(1))], mov(8, 12), rfl(9, 8), mov(2, 9), [vop2(ADD, 9, 193, 9)],
                    [vopc(LT + X, k(0), 9)], [br(EXECNZ, -7)], [br(0, 0)], [br(0, 0)], BACK, OUT_V2
                ],
                move |t| if lane(t) > n { (t & 3) + 1 } else { 0 },
            )
            .flag(flag),
        );
    }
    table(all);
}

// ---- group sizes ----

fn sized(name: &'static str, threads: u32, n: u32) -> Case {
    case(name, code![past(n), rfl(7, 5), OUT], move |t| {
        on(t, n, 1000 + 64 * wave(t) + n + 1)
    })
    .threads(threads)
}

#[test]
fn group_sizes() {
    let mut all = Vec::new();
    for threads in [33, 34, 48, 63, 64, 65, 66, 95, 96, 97, 100, 127, 128, 160, 161, 192, 200, 256] {
        for n in [0, 20, 31, 32, 40] {
            all.push(sized("first lane on", threads, n));
            // LDS declared keeps a group of one wave out of console flow (it reaches memory).
            if threads <= 64 {
                all.push(sized("first lane on, LDS declared", threads, n).lds());
            }
        }
        all.push(
            case("every lane", code![rfl(7, 5), OUT], |t| 1000 + 64 * wave(t)).threads(threads),
        );
        if threads <= 64 {
            all.push(
                case("every lane, LDS declared", code![rfl(7, 5), OUT], |t| 1000 + 64 * wave(t))
                    .threads(threads)
                    .lds(),
            );
        }
        all.push(
            case(
                "in an if",
                code![
                    smov(7, k(3)), SAVE, past(20), [br(EXECZ, 1)], rfl(7, 5), BACK, OUT
                ],
                |t| 1021 + 64 * wave(t),
            )
            .threads(threads),
        );
    }
    // The last wave has no lane past 20 in some sizes: nothing is read there.
    for c in &mut all {
        if c.name == "in an if" {
            let threads = c.threads;
            c.want = Box::new(move |t| {
                Some(if threads > 64 * wave(t) + 21 { 1021 + 64 * wave(t) } else { 3 })
            });
        }
    }
    table(all);
}

/// A dispatch counted in threads: the last group's lanes past the count are off.
#[test]
fn thread_counts() {
    for (per, count, n) in [(128, 100, 10), (128, 100, 40), (128, 40, 35), (96, 100, 2), (64, 100, 33)] {
        let words = [
            &PRE[..],
            &code![
                // s5: the group's number, per threads each; v1 = 4 * (s5 * per + v0)
                [sop2(0x26, 8, 5, LIT), per], [vop2(ADD, 1, 8, 0)], [vop2(SHL, 1, k(2), 1)],
                past(n), rfl(7, 5), OUT
            ],
        ]
        .concat();
        let options = victory_shader::emit::Options { thread_counts: true, ..shaders::options() };
        let cs = match try_translate_wave(&words, 5, 1 << 7, per, true, options) {
            Ok(cs) => cs,
            Err(e) => {
                println!("{per} {count} {n}: refused {e}");
                continue;
            }
        };
        let Some(mut t) = title() else { return };
        let f = Fixture::new(&t);
        let Pipe::Compute(pso) = t.compute_pipe(&cs, "threads") else { panic!("{:?}", t.shaders) };
        let mut l = NativeList::default();
        l.set_compute_pipeline(&pso);
        let [lo, hi] = halves(VA_A + 0x4_0000);
        l.set_compute_root_constants(0, &[0, 0, lo, hi, 0]);
        l.dispatch_threads([count, 1, 1]).unwrap();
        super::run(&t.host, &[&l]);
        let want: Vec<u32> = (0..256)
            .map(|i| {
                let at = i % per;
                if i < count && at % 64 > n { 1000 + at / 64 * 64 + n + 1 } else { CANARY }
            })
            .collect();
        assert_eq!(f.get(DST, 256), want, "{per} {count} {n}");
        println!("{per} {count} {n}: right");
    }
}

// ---- what the read feeds ----

#[test]
fn widths_and_uses() {
    table(vec![
        case(
            "a 64-bit pair of reads",
            code![
                [vop2(ADD, 4, k(5), 0)], past(40), rfl(12, 5), rfl(13, 4), smov64(14, 12),
                [sop2(0, 7, 14, 15)], OUT
            ],
            |t| on(t, 40, 1000 + 5 + 2 * (64 * wave(t) + 41)),
        ),
        case(
            "a 16-bit float's register",
            code![[vop1(0x06, 3, v(6))], mov(4, k(0)), [vop1(0x0A, 4, v(3))], past(40), rfl(7, 4), OUT],
            |t| on(t, 40, 0x5120), // 41.0 in half
        ),
        case(
            "a float's register",
            code![[vop1(0x06, 3, v(0))], past(40), rfl(7, 3), OUT],
            |t| on(t, 40, ((64 * wave(t) + 41) as f32).to_bits()),
        ),
        case(
            "an SCC branch",
            code![
                past(40), rfl(8, 5), smov(7, k(1)), [sopc(6, 8, LIT), 1041], [br(SCC0, 1)], smov(7, k(2)), OUT
            ],
            |t| on(t, 40, if wave(t) == 0 { 2 } else { 1 }),
        ),
        case(
            "m0 of a relative move",
            // s7 = lane 41 & 1 = 1: v9.
            code![
                [vop2(AND, 4, k(1), 6)], [vop2(ADD, 8, LIT, 0), 100], [vop2(ADD, 9, LIT, 0), 200], past(40),
                rfl(8, 4), smov(M0, 8), [vop1(0x43, 2, v(8))], store(2, 0), [END]
            ],
            |t| on(t, 40, 200 + t),
        ),
        case(
            "an LDS address",
            // lds[4 * v0] = v0 + 500; barrier; read at the first lane's address.
            code![
                [vop2(ADD, 4, LIT, 0), 500], ds(0x0D, 0, 4, 1), [WAITCNT, BARRIER], past(40), rfl(8, 1),
                mov(4, 8), ds(0x36, 2, 0, 4), [WAITCNT], store(2, 0), [END]
            ],
            |t| on(t, 40, 500 + 64 * wave(t) + 41),
        )
        .lds(),
        case(
            "an LDS address, one wave",
            code![
                [vop2(ADD, 4, LIT, 0), 500], ds(0x0D, 0, 4, 1), [WAITCNT, BARRIER], past(40), rfl(8, 1),
                mov(4, 8), ds(0x36, 2, 0, 4), [WAITCNT], store(2, 0), [END]
            ],
            |t| on(t, 40, 541),
        )
        .threads(64)
        .lds(),
        case(
            "the value added by an atomic, and a read after it",
            // global_atomic_add v1-slot += s7 under lanes past 40, then another read.
            code![
                mov(3, k(0)), store(3, 0), [WAITCNT], past(40), rfl(8, 5), mov(2, 8),
                [0xDCC8_8000, 2 << 16 | 2 << 8 | 1], [WAITCNT], past(50), rfl(8, 0), mov(2, 8),
                [0xDCC8_8000, 2 << 16 | 2 << 8 | 1], [END]
            ],
            |t| {
                let w = 64 * wave(t);
                match lane(t) {
                    0..=40 => 0,
                    41..=50 => 1041 + w,
                    _ => 1041 + w + 51 + w,
                }
            },
        ),
        case(
            "a store's address",
            // Lane l stores its thread at the slot of the first lane on + l - ... itself: s8 = 4 * first.
            code![
                past(40), rfl(8, 1), [vop2(ADD, 3, k(0), 6)], [vop2(SHL, 3, k(2), 6)],
                [vop2(ADD, 1, 8, 3)], mov(2, v(0)), [vop2(ADD, 1, LIT, 1), 0u32.wrapping_sub(4 * 41)],
                store(2, 0), [END]
            ],
            |t| on(t, 40, t),
        ),
        case(
            "two reads under different EXECs from one register",
            code![past(5), rfl(8, 5), past(45), rfl(9, 5), [sop2(0, 7, 8, 9)], ALL, OUT],
            |t| 2 * (1000 + 64 * wave(t)) + 6 + 46,
        ),
    ]);
}

// ---- masks tested by a scalar branch; narrow waves ----

/// Not `v_readfirstlane`: an SCC or VCCZ of a lane mask is the whole wave's on the console.
#[test]
#[ignore = "not v_readfirstlane: an SCC or VCCZ of a lane mask is tested per lane"]
fn a_scalar_test_of_a_lane_mask_is_the_waves() {
    let mask = code![vop3(LT, 16, k(5), v(6), 0), vop3(GT, 12, k(48), v(6), 0), [sop2(0x0F, 18, 12, 16)]];
    let in_tail = |test: &[u32]| {
        let body = code![smov(7, k(1)), test, [sop2(0, 7, 7, k(64))], OUT];
        code![mask, [vopc(EQ + X, k(0), 0)], [br(EXECZ, body.len() as i32 - 1)], body]
    };
    let scc = code![[sop2(0x11, 14, 18, 18)], [br(SCC0, 1)]];
    let vccz = code![smov64(VCC, 18), [br(VCCZ, 1)]];
    let only = |t: u32| if t == 0 { 65 } else { CANARY };
    table(vec![
        case("SCC of a mask without lane 0, thread 0's tail", in_tail(&scc), only),
        case("VCCZ of a mask without lane 0, thread 0's tail", in_tail(&vccz), only),
        case("SCC of a mask without lane 0, one wave", in_tail(&scc), only).threads(64),
        case("SCC of a mask without lane 0, one wave, LDS", in_tail(&scc), only).threads(64).lds(),
        case(
            "SCC of a mask some lanes have, every lane on",
            code![mask, smov(7, k(1)), scc, [sop2(0, 7, 7, k(64))], OUT],
            |_| 65,
        ),
        case(
            "VCCZ of a mask some lanes have, every lane on",
            code![mask, smov(7, k(1)), vccz, [sop2(0, 7, 7, k(64))], OUT],
            |_| 65,
        ),
        case(
            "SCC of VCC & EXEC, ten lanes of a tail",
            {
                let body = code![[vopc(GT, k(10), 0)], [sop2(0x0F, 14, VCC, EXEC)], smov(7, k(7)), [br(SCC0, 3)], OUT];
                code![below(32), [br(EXECZ, body.len() as i32 - 1)], body]
            },
            |t| if t < 32 { 7 } else { CANARY },
        ),
    ]);
}

#[test]
#[ignore = "before the fix too: an empty EXEC in a block lane 0 never reaches reads 0"]
fn an_empty_exec_in_a_block_lane_0_never_reaches() {
    table(vec![
        case(
            "EXEC empty, uniform register, in a block only thread 5 reaches",
            left(vopc(EQ + X, k(5), 0), &code![mov(3, 4), SAVE, smov64(EXEC, k(0)), rfl(7, 3), BACK]),
            // Lane 0's v3 was written by nobody: undefined.
            |t| if t == 5 { 9 } else { CANARY },
        )
        .flag(9),
    ]);
}

#[test]
#[ignore = "before the fix too: an empty EXEC in a block lane 0 never reaches reads 0"]
fn narrow_waves() {
    // Wave32 programs (and wave64 groups of one host wave): `first_lane_in_wave` with no lane on.
    let empty = code![smov(10, EXEC), smov(EXEC, k(0)), rfl(7, 5), smov(EXEC, 10)];
    let thread5 = |empty: &[u32]| {
        let body = code![empty, OUT];
        code![[vopc(EQ + X, k(5), 0)], [br(EXECZ, body.len() as i32 - 1)], body]
    };
    let only5 = |t: u32| if t == 5 { 1000 } else { CANARY };
    let empty64 = code![SAVE, smov64(EXEC, k(0)), rfl(7, 5), BACK];
    table(vec![
        case("wave32: EXEC empty in a block only thread 5 reaches", thread5(&empty), only5).threads(32).wave32(),
        case("wave32, two waves: the same", thread5(&empty), only5).threads(64).wave32(),
        case("wave32: EXEC empty, every lane there", code![empty, OUT], |t| 1000 + t / 32 * 32).threads(64).wave32(),
        case("wave64 in one host wave: thread 5 alone", thread5(&empty64), only5).threads(32),
        case("wave64 in one host wave, LDS: thread 5 alone", thread5(&empty64), only5).threads(32).lds(),
        case("wave64 of one wave, LDS: thread 5 alone", thread5(&empty64), only5).threads(64).lds(),
    ]);
}

/// Writes the DXIL of each container of `VICTORY_COST_IN` (a folder outside the repository) into
/// `VICTORY_COST_OUT`, to count what a change adds.
#[test]
#[ignore = "a tool: needs containers of the title"]
fn write_dxil_of_containers() {
    let dir = |name: &str| std::path::PathBuf::from(std::env::var_os(name).expect(name));
    let out = dir("VICTORY_COST_OUT");
    for e in std::fs::read_dir(dir("VICTORY_COST_IN")).unwrap() {
        let path = e.unwrap().path();
        let s = victory_shader::emit::translate_with(&std::fs::read(&path).unwrap(), shaders::options()).unwrap();
        std::fs::write(out.join(path.file_name().unwrap()), &s.dxil).unwrap();
    }
}
