//! Scalar branches on a lane mask (`s_cbranch_vccz`, SCC of a mask operation, `s_cbranch_execz`):
//! the console's wave takes one whole, on every lane's bit (`victory_shader::structure`,
//! `votes.rs`). Hand-written GFX10 programs run on the GPU and compared with the console's values,
//! worked out by hand from the RDNA2 ISA. A refused program is never wrong; `must` says one has to
//! translate. `s[2:3]` is `dst`, `s4` a flag. The cases marked `votes` are wrong without the rule
//! (`VICTORY_NO_WAVE_VOTES=1`). The assembler and the first cases are the review's
//! (`a/revue-readfirstlane`). Skipped without the Metal Shader Converter.

use super::addr_tests::{CANARY, Fixture, VA_A, dispatch, halves, title, try_translate_wave};
use super::mesh_tests::{RED, TRIANGLE, list_into, pixels, translate};
use crate::native::shaders;
use crate::native::state::Graphics;
use crate::native::title::Pipe;
use victory_backend::resources::Format;
use victory_shader::native::HwStage;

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
    /// It has to translate.
    must: bool,
    /// Wrong without the rule.
    votes: bool,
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
        must: false,
        votes: false,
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
    fn must(self) -> Case {
        Case { must: true, ..self }
    }
    fn votes(self) -> Case {
        Case { votes: true, ..self }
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

/// Runs the cases, prints the table, and fails on any wrong one (or one refused that must not be).
/// Without the rule, fails where a case that needs it is right.
fn table(cases: Vec<Case>) {
    let off = std::env::var_os("VICTORY_NO_WAVE_VOTES").is_some_and(|v| v == "1");
    let mut bad = Vec::new();
    for c in &cases {
        let got = run(c);
        let fine = match &got {
            Got::Skipped => true,
            Got::Wrong(_) => off && c.votes,
            Got::Refused(_) => !c.must,
            Got::Right => !(off && c.votes),
        };
        let line = match got {
            Got::Refused(why) => format!("refused | {why}"),
            Got::Skipped => "skipped |".to_string(),
            Got::Right => "right   |".to_string(),
            Got::Wrong(how) => format!("WRONG   | {how}"),
        };
        if !fine {
            bad.push(format!("{}: {line}", c.name));
        }
        println!("{:60} | {line}", format!("{} ({})", c.name, c.threads));
    }
    assert!(bad.is_empty(), "\n{}", bad.join("\n"));
}

fn lane(t: u32) -> u32 {
    t % 64
}

const VCCNZ: u32 = 7;
const GE: u32 = 0xC6;
const ADD_S: u32 = 0;
const AND32: u32 = 0x0E;
const AND64: u32 = 0x0F;
const OR32: u32 = 0x10;
const OR64: u32 = 0x11;
const ANDN2: u32 = 0x15;
const EQ64: u32 = 0x12;
const LG64: u32 = 0x13;
const BRANCH: u32 = 2;
/// `s7 += 64`.
const PLUS: [u32; 1] = [sop2(ADD_S, 7, 7, k(64))];
/// Lanes 6 to 47, and the mask's compares under the EXEC there.
fn some_lanes() -> Vec<u32> {
    code![vop3(LT, 16, k(5), v(6), 0), vop3(GT, 12, k(48), v(6), 0), [sop2(AND64, 18, 12, 16)]]
}
/// `s7 = 1`, plus 64 past `test`, stored by EXEC's lanes.
fn voted(before: &[u32], test: &[u32]) -> Vec<u32> {
    code![before, smov(7, k(1)), test, PLUS, OUT]
}

#[test]
fn a_branch_on_a_mask_is_the_waves() {
    let mask = some_lanes();
    let vcc = code![[vopc(LT, k(5), 6)], [br(VCCZ, 1)]];
    let scc = code![[sop2(OR64, 14, 18, 18)], [br(SCC0, 1)]];
    table(vec![
        case("VCCZ of a compare", voted(&[], &vcc), |_| 65).must().votes(),
        case("VCCZ of a compare, one wave", voted(&[], &vcc), |_| 65).threads(64).must().votes(),
        case("VCCZ of a compare, a wave without its upper half", voted(&[], &vcc), |_| 65).threads(96).must().votes(),
        case("VCCZ of a compare in the upper half", voted(&[], &code![[vopc(EQ, k(40), 6)], [br(VCCZ, 1)]]), |_| 65)
            .must().votes(),
        case(
            "VCCZ of a compare one wave has",
            voted(&[], &code![[vopc(LT, LIT, 0), 99], [br(VCCZ, 1)]]),
            |t| if t < 64 { 1 } else { 65 },
        ).must().votes(),
        case(
            "VCCNZ of a compare no lane has",
            voted(&[], &code![[vopc(LT, LIT, 0), 99], [br(VCCNZ, 1)]]),
            |t| if t < 64 { 65 } else { 1 },
        ).must().votes(),
        case(
            "VCCZ of a compare ANDed with EXEC",
            voted(&[], &code![[vopc(LT, k(5), 6)], [sop2(AND64, VCC, EXEC, VCC)], [br(VCCZ, 1)]]),
            |_| 65,
        ).must().votes(),
        case(
            "SCC of a compare ANDed with EXEC",
            voted(&[], &code![[vopc(LT, k(5), 6)], [sop2(AND64, 14, VCC, EXEC)], [br(SCC0, 1)]]),
            |_| 65,
        ).must().votes(),
        case("SCC of a mask", voted(&mask, &scc), |_| 65).must().votes(),
        case("VCCZ of a mask", voted(&mask, &code![smov64(VCC, 18), [br(VCCZ, 1)]]), |_| 65).must().votes(),
        case("SCC of a mask's dwords", voted(&mask, &code![[sop2(OR32, 14, 18, 19)], [br(SCC0, 1)]]), |_| 65)
            .must().votes(),
        case(
            "SCC of a mask compared with 0",
            voted(&mask, &code![[sopc(LG64, 18, k(0))], [br(SCC0, 1)]]),
            |_| 65,
        ).must().votes(),
        case(
            "every lane in the mask: no",
            voted(&[], &code![[vopc(LT, k(5), 6)], [sopc(EQ64, VCC, EXEC)], [br(SCC0, 1)]]),
            |_| 1,
        ).must().votes(),
        case(
            "wave32, two waves: SCC of a mask",
            voted(&[], &code![vop3(LT, 16, k(5), v(0), 0), [sop2(OR32, 18, 16, 16)], [br(SCC0, 1)]]),
            |_| 65,
        ).threads(64).wave32().must().votes(),
        case("wave32, two waves: VCCZ", voted(&[], &code![[vopc(LT, k(40), 0)], [br(VCCZ, 1)]]), |t| if t < 32 { 1 } else { 65 })
            .threads(64).wave32().must().votes(),
        case("wave32, one wave: VCCZ", voted(&[], &code![[vopc(LT, k(5), 0)], [br(VCCZ, 1)]]), |_| 65)
            .threads(32).wave32().must().votes(),
        case(
            "a register alike but where EXEC was partial",
            voted(
                &code![mov(8, k(0)), SAVE, below(10), mov(8, k(1)), BACK],
                &code![[vopc(EQ, k(0), 8)], [br(VCCZ, 1)]],
            ),
            |_| 65,
        ).must().votes(),
    ]);
}

/// The lanes of the mask are not the lanes at the branch.
#[test]
fn a_mask_of_lanes_elsewhere() {
    let mask = some_lanes();
    let vcc_tail = code![smov64(VCC, 18), [br(VCCZ, 1)]];
    let tail = |test: &[u32]| {
        let body = code![smov(7, k(1)), test, PLUS, OUT];
        code![mask, [vopc(EQ + X, k(0), 0)], [br(EXECZ, body.len() as i32 - 1)], body]
    };
    let only = |t: u32| if t == 0 { 65 } else { CANARY };
    // Lanes past 40, tested by the lanes below 32 only.
    let past = {
        let body = code![smov(7, k(1)), [sopc(LG64, 16, k(0))], [br(SCC0, 1)], PLUS, OUT];
        code![vop3(LT, 16, k(40), v(6), 0), below(32), [br(EXECZ, body.len() as i32 - 1)], body]
    };
    let inside = {
        let body = code![[vopc(GT, k(10), 0)], [sop2(AND64, 14, VCC, EXEC)], smov(7, k(7)), [br(SCC0, 3)], OUT];
        code![below(32), [br(EXECZ, body.len() as i32 - 1)], body]
    };
    table(vec![
        case("SCC of a mask without lane 0, in lane 0's tail", tail(&code![[sop2(OR64, 14, 18, 18)], [br(SCC0, 1)]]), only).votes(),
        case("VCCZ of a mask without lane 0, in lane 0's tail", tail(&vcc_tail), only).votes(),
        case("SCC of a mask without lane 0, one wave", tail(&code![[sop2(OR64, 14, 18, 18)], [br(SCC0, 1)]]), only).threads(64).votes(),
        case("VCCZ of a mask without lane 0, one wave", tail(&vcc_tail), only).threads(64).votes(),
        case("lanes past 40, tested by the lanes below 32", past.clone(), |t| if lane(t) < 32 { 65 } else { CANARY }).votes(),
        case("lanes past 40, tested by the lanes below 32, one wave", past, |t| if t < 32 { 65 } else { CANARY }).threads(64).votes(),
        case("ten lanes of a tail", inside.clone(), |t| if lane(t) < 32 { if t < 64 { 7 } else { CANARY } } else { CANARY }).votes(),
        case("ten lanes of a tail, one wave", inside, |t| if t < 32 { 7 } else { CANARY }).threads(64).votes(),
    ]);
}

#[test]
fn loops_and_regions() {
    // do { s7 += 1 } while (some lane: s7 < its v8): the most turns of the wave.
    let turns = |wave32: bool| {
        let and = if wave32 { sop2(AND32, VCC, EXEC, VCC) } else { sop2(AND64, VCC, EXEC, VCC) };
        code![
            smov(7, k(0)), [vop2(AND, 8, k(7), 0)],
            PLUS.map(|_| sop2(ADD_S, 7, 7, k(1))), [vopc(LT, 7, 8)], [and], [br(VCCNZ, -4)],
            OUT
        ]
    };
    // Each lane's own turns, by EXEC and by a live mask.
    let own_exec = code![
        SAVE, mov(7, k(0)), [vop2(AND, 8, k(7), 0)],
        [vop2(ADD, 7, k(1), 7)], [vopc(LT, v(7), 8)], [sop2(AND64, EXEC, EXEC, VCC)], [br(EXECNZ, -4)],
        BACK, store(7, 0), [END]
    ];
    let own_live = code![
        SAVE, smov64(12, EXEC), mov(7, k(0)), [vop2(AND, 8, k(7), 0)],
        [vop2(ADD, 7, k(1), 7)], [vopc(GE, v(7), 8)], [sop2(ANDN2, 12, 12, VCC)], [br(SCC0, 2)],
        smov64(EXEC, 12), [br(BRANCH, -6)],
        BACK, store(7, 0), [END]
    ];
    // A live mask that EXEC does not follow: the wave's turns.
    let live_all = code![
        smov64(12, EXEC), mov(7, k(0)), [vop2(AND, 8, k(7), 0)],
        [vop2(ADD, 7, k(1), 7)], [vopc(GE, v(7), 8)], [sop2(ANDN2, 12, 12, VCC)], [br(SCC1, -4)],
        store(7, 0), [END]
    ];
    // EXEC narrowed, skipped where empty, and whole again inside the region.
    let widened = |exec: u32| {
        code![
            mov(7, k(1)), SAVE, [vopc(exec + X, k(10), 6)], [br(EXECZ, 2)], BACK, mov(7, k(5)),
            BACK, store(7, 0), [END]
        ]
    };
    // The skip of an `if` whose then part narrows EXEC to the vote first.
    let narrowed = code![
        mov(7, k(1)), [vopc(GT, k(10), 6)], [br(VCCZ, 3)],
        [sop1(SAVEEXEC, 10, VCC)], mov(7, k(5)), BACK,
        store(7, 0), [END]
    ];
    let plain_if = code![
        mov(7, k(1)), [vopc(GT, k(10), 6)], [sop1(SAVEEXEC, 10, VCC)], [br(EXECZ, 1)], mov(7, k(5)),
        BACK, store(7, 0), [END]
    ];
    let turn = |t: u32| (t & 7).max(1);
    table(vec![
        case("a loop's vote, wave32", turns(true), |_| 7).threads(64).wave32().must().votes(),
        case("a loop's vote, one wave32", turns(true), |_| 7).threads(32).wave32().must().votes(),
        case("a loop's vote, one wave", turns(false), |_| 7).threads(64).votes(),
        case("a loop's vote", turns(false), |_| 7).votes(),
        case("a loop by EXEC", own_exec, turn).must(),
        case("a loop by a live mask", own_live, turn).must(),
        case("a live mask EXEC does not follow", live_all.clone(), |_| 7).votes(),
        case("a live mask EXEC does not follow, one wave", live_all, |_| 7).threads(64).votes(),
        case("EXEC whole again past its skip", widened(GT), |_| 5).must().votes(),
        case("EXEC whole again past its skip, no lane", widened(0xC0), |_| 1).must(),
        case("a then part that narrows EXEC to the vote", narrowed, |t| if lane(t) < 10 { 5 } else { 1 }).must(),
        case("an if", plain_if, |t| if lane(t) < 10 { 5 } else { 1 }).must(),
    ]);
}

/// Tests the wave agrees on (`structure::votes_tests` has that they are no votes).
#[test]
fn a_test_the_wave_agrees_on_stays_the_lanes() {
    let cases = [
        ("a compare of a scalar", voted(&[], &code![mov(8, k(3)), [vopc(EQ, 4, 8)], [br(VCCZ, 1)]])),
        ("ANDed with EXEC", voted(&[], &code![mov(8, k(3)), [vopc(EQ, 4, 8)], [sop2(AND64, VCC, EXEC, VCC)], [br(VCCZ, 1)]])),
        ("its SCC", voted(&[], &code![mov(8, k(3)), [vopc(EQ, 4, 8)], [sop2(AND64, 14, EXEC, VCC)], [br(SCC0, 1)]])),
    ];
    for (name, body) in cases {
        for (flag, want) in [(3, 65), (2, 1)] {
            table(vec![case(name, body.clone(), move |_| want).flag(flag).must()]);
        }
    }
}

/// The 8x8 pixels `vs` and `ps` draw (three vertices, or one group of a mesh program).
fn drawn(vs: &[u32], ps: &[u32]) -> Option<Vec<[u8; 4]>> {
    let (vs, ps) = (translate(HwStage::Vs, vs), translate(HwStage::Ps, ps));
    let mut t = title()?;
    let state = Graphics::guess_base().for_draw(vec![Format::Rgba8Unorm], None, vec![], &[], false);
    let Pipe::Render(pso, binding) = t.render_pipe(&vs, Some(&ps), &state, "wave vote") else {
        panic!("{:?}", t.shaders);
    };
    let (color, mut list) = list_into(&t, &pso, binding);
    match vs.stage {
        HwStage::Ms => list.dispatch_mesh(1, 1, 1).unwrap(),
        _ => list.draw_instanced(3, 1, 0, 0).unwrap(),
    }
    super::run(&t.host, &[&list]);
    assert_eq!(t.shaders.refusals(), 0, "{:?}", t.shaders.refused);
    Some(pixels(&t, &color))
}

/// One pixel of each quad (x even, y odd, which the half-covering triangle covers in each quad it
/// touches) has the vote's bit, so every wave has one, however the host packs them. The voted part
/// sets red and the pixel's x, whose difference across the quad (its helper lanes included) is
/// green and blue.
#[test]
fn a_pixel_vote_reaches_every_lane_and_helper() {
    let triangle = |corner: f32| {
        let corner = corner.to_bits();
        [
            0x7D84_0081, // v_cmp_eq_u32 vcc, 1, v0
            0xD501_0001, 0x01A9_FEF3, corner, // v_cndmask_b32 v1, -1.0, corner, vcc
            0x7D84_0082, // v_cmp_eq_u32 vcc, 2, v0
            0xD501_0002, 0x01A9_FEF3, corner, // v_cndmask_b32 v2, -1.0, corner, vcc
            0x7E06_0280, // v_mov_b32 v3, 0
            0x7E08_02F2, // v_mov_b32 v4, 1.0
            0xF800_08CF, 0x0403_0201, // exp pos0 v1, v2, v3, v4 done
            0xBF81_0000, // s_endpgm
        ]
    };
    let pixel = |wave64: bool| {
        let [save, wqm, back] = if wave64 {
            [0xBE94_047E, 0xBEFE_0A7E, 0xBEFE_0414] // s_mov_b64 s[20:21], exec; s_wqm_b64 exec, exec
        } else {
            [0xBE94_037E, 0xBEFE_097E, 0xBEFE_0314] // the same of exec_lo
        };
        [
            save, wqm,
            0x7E04_0F00, // v_cvt_u32_f32 v2, v0 (x)
            0x7E06_0F01, // v_cvt_u32_f32 v3, v1 (y)
            0x3604_0481, // v_and_b32 v2, 1, v2
            0x3606_0681, // v_and_b32 v3, 1, v3
            0x3A06_0681, // v_xor_b32 v3, 1, v3
            0x3804_0702, // v_or_b32 v2, v2, v3
            0x7E08_0280, // v_mov_b32 v4, 0
            0x7E0A_0280, // v_mov_b32 v5, 0
            0x7D84_0480, // v_cmp_eq_u32 vcc, 0, v2
            0xBF86_0002, // s_cbranch_vccz 2
            0x7E08_02F2, // v_mov_b32 v4, 1.0
            0x7E0A_0300, // v_mov_b32 v5, v0
            0x7E0C_02FA, 0xFF00_A005, // v_mov_b32_dpp v6, v5 quad_perm:[0,0,2,2]
            0x7E0E_02FA, 0xFF00_F505, // v_mov_b32_dpp v7, v5 quad_perm:[1,1,3,3]
            0x0810_0D07, // v_sub_f32 v8, v7, v6
            back,
            0x7E12_02F2, // v_mov_b32 v9, 1.0
            0xF800_180F, 0x0908_0804, // exp mrt0 v4, v8, v8, v9 done vm
            0xBF81_0000, // s_endpgm
        ]
    };
    for wave64 in [false, true] {
        for corner in [3.0f32, 1.0] {
            let Some(p) = drawn(&triangle(corner), &pixel(wave64)) else { return };
            let drawn: Vec<_> = p.iter().filter(|p| p[3] != 0).collect();
            assert!(drawn.len() >= 28, "{}", drawn.len());
            assert!(drawn.iter().all(|p| **p == [255; 4]), "wave64 {wave64}, corner {corner}: {p:?}");
        }
    }
}

/// Lane 40's bit, in the other host wave from the lanes that export the triangle, gives them the
/// position's w; without it they export 0 and nothing is drawn.
#[test]
fn a_mesh_vote_is_both_host_waves() {
    let mut words = TRIANGLE.to_vec();
    let at = words.iter().position(|&w| w == 0x7E0C_02F2).unwrap(); // v_mov_b32 v6, 1.0
    words.splice(at..=at, [
        0x7E0C_0280, // v_mov_b32 v6, 0
        0x7D84_02A8, // v_cmp_eq_u32 vcc, 40, v1
        0xBF86_0001, // s_cbranch_vccz 1
        0x7E0C_02F2, // v_mov_b32 v6, 1.0
    ]);
    let Some(p) = drawn(&words, RED) else { return };
    assert!(p.iter().all(|p| *p == [255, 128, 128, 255]), "{p:?}");
}

/// Writes the DXIL of each container of `VICTORY_COST_IN` (a folder outside the repository) into
/// `VICTORY_COST_OUT`, to count what the votes add.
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

// ---- the review of 7b314fdd8 ----

/// Scalar operations of the wave's width.
fn saveexec(w64: bool) -> [u32; 1] {
    [sop1(if w64 { SAVEEXEC } else { 0x3C }, 10, VCC)]
}
fn back(w64: bool) -> [u32; 1] {
    if w64 { BACK } else { smov(EXEC, 10) }
}
fn save(w64: bool) -> [u32; 1] {
    if w64 { SAVE } else { smov(10, EXEC) }
}
fn constant(w64: bool, d: u32, n: u32) -> Vec<u32> {
    code![[sop1(if w64 { SMOV64 } else { SMOV }, d, LIT), n]]
}
fn bcnt(w64: bool, d: u32, s: u32) -> [u32; 1] {
    [sop1(if w64 { 0x10 } else { 0x0F }, d, s)]
}
/// The body made for each width, in two waves and in one; `v6` is the lane. `want(lane, lanes)`.
fn both(
    out: &mut Vec<Case>,
    name: &'static str,
    body: impl Fn(bool) -> Vec<u32>,
    flag: u32,
    want: impl Fn(u32, u32) -> u32 + Copy + 'static,
) {
    for (w64, threads) in [(true, 128), (true, 64), (true, 32), (false, 64), (false, 32)] {
        let lanes = if w64 { 64 } else { 32 };
        let words = code![[vop2(AND, 6, k(lanes - 1), 0)], body(w64)];
        let c = case(name, words, move |t| want(t % lanes, lanes.min(threads))).threads(threads).flag(flag);
        out.push(if w64 { c } else { c.wave32() });
    }
}
const OUT7: [u32; 3] = [store(7, 0)[0], store(7, 0)[1], END];

fn review_outvoted_lanes_partly_on_cases() -> Vec<Case> {
    let mut c = Vec::new();
    both(&mut c, "a region that narrows EXEC to other lanes", |w| code![
        mov(7, k(1)), [vopc(GT, k(20), 6)], [br(VCCZ, 4)],
        [vopc(GT, k(30), 6)], saveexec(w), mov(7, k(5)), back(w), OUT7
    ], 0, |l, _| if l < 30 { 5 } else { 1 });
    both(&mut c, "the same, EXEC narrowed before by a mask made before", |w| code![
        mov(7, k(1)), vop3(GT, 12, k(30), v(6), 0), [vopc(GT, k(20), 6)], [br(VCCZ, 4)],
        smov64_or_32(w, VCC, 12), saveexec(w), mov(7, k(5)), back(w), OUT7
    ], 0, |l, _| if l < 30 { 5 } else { 1 });
    both(&mut c, "an else of other lanes", |w| code![
        mov(7, k(1)), [vopc(GT, k(20), 6)], [br(VCCZ, 5)],
        [vopc(GT, k(30), 6)], saveexec(w), mov(7, k(5)), back(w), [br(BRANCH, 4)],
        [vopc(LT, k(25), 6)], saveexec(w), mov(7, k(9)), back(w), OUT7
    ], 0, |l, _| if l < 30 { 5 } else { 1 });
    c
}

#[test]
#[ignore = "wrong at 7b314fdd8: outvoted lanes on in part are Idle::No, left per lane"]
fn review_outvoted_lanes_partly_on() {
    table(review_outvoted_lanes_partly_on_cases());
}

fn smov64_or_32(w64: bool, d: u32, s: u32) -> [u32; 1] {
    if w64 { smov64(d, s) } else { smov(d, s) }
}

fn review_masks_that_are_no_compares_cases() -> Vec<Case> {
    let mut c = Vec::new();
    both(&mut c, "VCCZ of a constant mask", |w| voted(&[], &code![constant(w, VCC, 0x300), [br(VCCZ, 1)]]), 0, |_, _| 65);
    both(&mut c, "SCC of a constant mask ANDed with EXEC", |w| {
        let and = if w { sop2(AND64, 14, VCC, EXEC) } else { sop2(AND32, 14, VCC, EXEC) };
        voted(&[], &code![constant(w, VCC, 0x300), [and], [br(SCC0, 1)]])
    }, 0, |_, _| 65);
    both(&mut c, "VCCZ of user data", |_| voted(&[], &code![smov(VCC, 4), smov(VCC + 1, k(0)), [br(VCCZ, 1)]]), 0x300, |_, _| 65);
    both(&mut c, "a select by a constant mask", |w| voted(
        &code![constant(w, 8, 0x300), vop3(0x101, 3, k(1), k(2), 8)],
        &code![[vopc(EQ, k(2), 3)], [br(VCCZ, 1)]],
    ), 0, |_, _| 65);
    both(&mut c, "a register written under a constant EXEC", |w| voted(
        &code![mov(3, k(1)), save(w), constant(w, EXEC, 0x300), mov(3, k(2)), back(w)],
        &code![[vopc(EQ, k(2), 3)], [br(VCCZ, 1)]],
    ), 0, |_, _| 65);
    both(&mut c, "a register written under user data as EXEC", |w| voted(
        &code![
            mov(3, k(1)), save(w), smov(EXEC, 4), if w { smov(EXEC + 1, k(0)).to_vec() } else { vec![] }, mov(3, k(2)), back(w)
        ],
        &code![[vopc(EQ, k(2), 3)], [br(VCCZ, 1)]],
    ), 0x300, |_, _| 65);
    both(&mut c, "two compares joined on a scalar branch", |_| voted(
        &[],
        &code![
            [sopc(6, 4, k(3))], [br(SCC0, 2)], [vopc(GT, k(5), 6)], [br(BRANCH, 1)], [vopc(GT, k(9), 6)], [br(VCCZ, 1)]
        ],
    ), 3, |_, _| 65);
    both(&mut c, "two registers joined on a scalar branch", |_| voted(
        &[],
        &code![
            [sopc(6, 4, k(3))], [br(SCC0, 2)], mov(3, v(6)), [br(BRANCH, 1)], mov(3, k(9)), [vopc(GT, k(5), 3)], [br(VCCZ, 1)]
        ],
    ), 3, |_, _| 65);
    both(&mut c, "constants joined on a lane's branch", |w| voted(
        &code![mov(3, k(1)), [vopc(GT, k(20), 6)], saveexec(w), [br(EXECZ, 1)], mov(3, k(2)), back(w)],
        &code![[vopc(EQ, k(2), 3)], [br(VCCZ, 1)]],
    ), 0, |_, _| 65);
    both(&mut c, "a lane's LDS word", |_| voted(
        &code![ds(0x0D, 0, 6, 1), [WAITCNT, BARRIER], mov(4, v(1)), ds(0x36, 3, 0, 4), [WAITCNT]],
        &code![[vopc(GT, k(5), 3)], [br(VCCZ, 1)]],
    ), 0, |_, _| 65);
    for x in c.iter_mut().filter(|x| x.name == "a lane's LDS word") {
        x.rsrc2 |= 1 << 15;
    }
    c
}

#[test]
#[ignore = "wrong at 7b314fdd8: masks of constants, user data and joins are not shown to part, left per lane"]
fn review_masks_that_are_no_compares() {
    table(review_masks_that_are_no_compares_cases());
}

fn review_scalars_and_lane_reads_in_the_region_cases() -> Vec<Case> {
    let mut c = Vec::new();
    both(&mut c, "a scalar made under a narrowed EXEC", |w| code![
        smov(7, k(1)), [vopc(GT, k(20), 6)], [br(VCCZ, 3)], saveexec(w), PLUS, back(w), OUT
    ], 0, |_, _| 65);
    both(&mut c, "a scalar made past an EXEC skip", |w| code![
        smov(7, k(1)), [vopc(GT, k(20), 6)], saveexec(w), [br(EXECZ, 1)], PLUS, back(w), OUT
    ], 0, |_, _| 65);
    both(&mut c, "a compare of the region counted", |w| code![
        mov(7, k(1)), [vopc(GT, k(20), 6)], [br(VCCZ, 6)],
        vop3(LT, 12, k(5), v(6), 0), bcnt(w, 8, 12), saveexec(w), mov(7, 8), back(w), OUT7
    ], 0, |l, n| if l < 20 { n - 6 } else { 1 });
    both(&mut c, "EXEC counted in the region", |w| code![
        mov(7, k(1)), [vopc(GT, k(20), 6)], [br(VCCZ, 4)],
        bcnt(w, 8, EXEC), saveexec(w), mov(7, 8), back(w), OUT7
    ], 0, |l, n| if l < 20 { n } else { 1 });
    both(&mut c, "a first lane read in the region", |w| code![
        mov(7, k(1)), [vopc(LT, k(9), 6)], [br(VCCZ, 4)],
        rfl(8, 6), saveexec(w), mov(7, 8), back(w), OUT7
    ], 0, |l, _| if l > 9 { 0 } else { 1 });
    both(&mut c, "a named lane read in the region", |w| code![
        mov(7, k(1)), [vopc(LT, k(9), 6)], [br(VCCZ, 5)],
        vop3(0x360, 8, v(6), k(3), 0), saveexec(w), mov(7, 8), back(w), OUT7
    ], 0, |l, _| if l > 9 { 3 } else { 1 });
    both(&mut c, "mbcnt of EXEC in the region", |w| code![
        mov(7, k(1)), [vopc(LT, k(9), 6)], [br(VCCZ, if w { 7 } else { 5 })],
        vop3(0x365, 8, EXEC, k(0), 0), if w { vop3(0x366, 8, EXEC + 1, v(8), 0).to_vec() } else { vec![] },
        saveexec(w), mov(7, v(8)), back(w), OUT7
    ], 0, |l, _| if l > 9 { l } else { 1 });
    c
}

#[test]
#[ignore = "wrong at 7b314fdd8: scalars and lane reads where outvoted lanes are off, left per lane"]
fn review_scalars_and_lane_reads_in_the_region() {
    table(review_scalars_and_lane_reads_in_the_region_cases());
}

fn review_ways_that_widen_and_nested_votes_cases() -> Vec<Case> {
    let mut c = Vec::new();
    both(&mut c, "an EXEC branch to an else, EXEC whole again on both sides", |w| code![
        mov(7, k(1)), save(w), below(10), [br(EXECZ, 3)], back(w), mov(7, k(5)), [br(BRANCH, 2)], back(w), mov(7, k(9)), OUT7
    ], 0, |_, _| 5);
    both(&mut c, "a VCC branch to an else", |_| code![
        mov(7, k(1)), [vopc(GT, k(20), 6)], [br(VCCZ, 2)], mov(7, k(5)), [br(BRANCH, 1)], mov(7, k(9)), OUT7
    ], 0, |_, _| 5);
    both(&mut c, "a vote in an if", |w| code![
        mov(7, k(1)), save(w), below(16), [br(EXECZ, 3)], [vopc(EQ, k(3), 6)], [br(VCCZ, 1)], mov(7, k(5)), back(w), OUT7
    ], 0, |l, _| if l < 16 { 5 } else { 1 });
    both(&mut c, "a vote in an if none of whose lanes has the bit", |w| code![
        mov(7, k(1)), save(w), below(16), [br(EXECZ, 3)], [vopc(EQ, k(20), 6)], [br(VCCZ, 1)], mov(7, k(5)), back(w), OUT7
    ], 0, |_, _| 1);
    both(&mut c, "a vote on a mask made before the if it is in", |w| code![
        mov(7, k(1)), [vopc(EQ, k(20), 6)], save(w), below(16), [br(EXECZ, 2)], [br(VCCZ, 1)], mov(7, k(5)), back(w), OUT7
    ], 0, |l, _| if l < 16 { 5 } else { 1 });
    both(&mut c, "a vote in a vote", |_| code![
        mov(7, k(1)), [vopc(GT, k(20), 6)], [br(VCCZ, 3)], [vopc(EQ, k(25), 6)], [br(VCCZ, 1)], mov(7, k(5)), OUT7
    ], 0, |_, _| 5);
    both(&mut c, "a vote in a loop lanes leave, each turn counted", |w| code![
        save(w), smov(7, k(0)), mov(9, k(0)), [vop2(AND, 8, k(7), 6)], [vop2(ADD, 8, k(1), 8)],
        [vop2(ADD, 9, k(1), 9)], [vopc(EQ, v(8), 9)], [br(VCCZ, 1)], [sop2(ADD_S, 7, 7, k(1))],
        [vopc(GT + X, v(8), 9)], [br(EXECNZ, -6)], back(w), OUT
    ], 0, |_, _| 8);
    both(&mut c, "a vote's value kept around a loop", |w| code![
        smov(12, k(0)), mov(7, k(0)), save(w),
        [vop2(AND, 8, k(3), 6)], [vopc(EQ, 12, 8)], [br(VCCZ, 1)], [vop2(ADD, 7, k(1), 7)],
        [sop2(ADD_S, 12, 12, k(1))], [sopc(0x0A, 12, k(6))], [br(SCC1, -7)], back(w), OUT7
    ], 0, |_, _| 4);
    both(&mut c, "a break of the whole wave", |w| code![
        smov(12, k(0)), mov(7, k(0)), save(w),
        [vop2(ADD, 7, k(1), 7)], [vopc(EQ, 12, 6)], [sop2(ADD_S, 12, 12, k(1))], [sopc(0x0A, 12, k(40))],
        [br(SCC0, 1)], [br(VCCNZ, -6)], back(w), OUT7
    ], 0, |_, n| if n == 64 { 40 } else { 33 });
    both(&mut c, "the old VCC after a way round that writes it", |w| code![
        mov(7, k(1)), [vopc(GT, k(20), 6)], [br(VCCZ, 1)], [vopc(LT, k(50), 6)],
        saveexec(w), mov(7, k(5)), back(w), OUT7
    ], 0, |l, _| if l > 50 { 5 } else { 1 });
    c
}

#[test]
#[ignore = "wrong at 7b314fdd8: an EXEC branch to an else, a vote in a loop lanes leave"]
fn review_ways_that_widen_and_nested_votes() {
    table(review_ways_that_widen_and_nested_votes_cases());
}

/// A vote only a helper lane's bit carries: the console's EXEC in whole-quad mode holds the
/// helper, and so does the mask its compare makes.
fn pixel_vote_of_a_helper_lane(wave64: bool) {
    // A triangle over the centre of one pixel of even x; its quad's odd x are helper lanes.
    let vs = [
        0x7E0A_02FF, 0.10f32.to_bits(), // v_mov_b32 v5
        0x7E0C_02FF, 0.19f32.to_bits(), // v_mov_b32 v6
        0x7E0E_02FF, (-0.16f32).to_bits(), // v_mov_b32 v7
        0x7E10_02FF, (-0.06f32).to_bits(), // v_mov_b32 v8
        0x7D84_0081, // v_cmp_eq_u32 vcc, 1, v0
        0x0202_0D05, // v_cndmask_b32 v1, v5, v6, vcc
        0x7D84_0082, // v_cmp_eq_u32 vcc, 2, v0
        0x0204_1107, // v_cndmask_b32 v2, v7, v8, vcc
        0x7E06_0280, // v_mov_b32 v3, 0
        0x7E08_02F2, // v_mov_b32 v4, 1.0
        0xF800_08CF, 0x0403_0201, // exp pos0 v1, v2, v3, v4 done
        0xBF81_0000,
    ];
    {
        let [save, wqm, back] = if wave64 {
            [0xBE94_047E, 0xBEFE_0A7E, 0xBEFE_0414]
        } else {
            [0xBE94_037E, 0xBEFE_097E, 0xBEFE_0314]
        };
        let ps = [
            save, wqm,
            0x7E04_0F00, // v_cvt_u32_f32 v2, v0 (x)
            0x3604_0481, // v_and_b32 v2, 1, v2
            0x7E08_0280, // v_mov_b32 v4, 0
            0x7D84_0481, // v_cmp_eq_u32 vcc, 1, v2
            0xBF86_0001, // s_cbranch_vccz 1
            0x7E08_02F2, // v_mov_b32 v4, 1.0
            back,
            0x7E12_02F2, // v_mov_b32 v9, 1.0
            0xF800_180F, 0x0904_0404, // exp mrt0 v4, v4, v4, v9 done vm
            0xBF81_0000,
        ];
        let Some(p) = drawn(&vs, &ps) else { return };
        let got: Vec<_> = p.iter().filter(|p| p[3] != 0).collect();
        println!("wave64 {wave64}: {got:?}");
        assert_eq!(got.len(), 1);
        assert_eq!(*got[0], [255; 4], "wave64 {wave64}");
    }
}

#[test]
#[ignore = "wrong at 7b314fdd8: the ballot leaves out helper lanes"]
fn review_a_pixel_vote_of_a_helper_lane() {
    pixel_vote_of_a_helper_lane(false);
}

#[test]
#[ignore = "wrong at 7b314fdd8: the ballot leaves out helper lanes"]
fn review_a_pixel_vote_of_a_helper_lane_wave64() {
    pixel_vote_of_a_helper_lane(true);
}

/// The review's forms that were wrong at 7b314fdd8 (74 of them): what the per-lane flow still
/// takes by the lane's own bit.
fn known_wrong(c: &Case) -> bool {
    match c.name {
        "a region that narrows EXEC to other lanes"
        | "the same, EXEC narrowed before by a mask made before"
        | "an else of other lanes"
        | "VCCZ of a constant mask"
        | "SCC of a constant mask ANDed with EXEC"
        | "VCCZ of user data"
        | "a select by a constant mask"
        | "a register written under a constant EXEC"
        | "a register written under user data as EXEC"
        | "two compares joined on a scalar branch"
        | "constants joined on a lane's branch"
        | "a scalar made past an EXEC skip"
        | "an EXEC branch to an else, EXEC whole again on both sides" => true,
        // The two halves of a wave64 exchange, in console flow or if-converted; one host wave does not.
        "a compare of the region counted" | "a vote in a loop lanes leave, each turn counted" => {
            !(c.wave64 && c.threads > 32)
        }
        // Console flow, for its lane read.
        "a first lane read in the region" => !(c.wave64 && c.threads <= 64),
        _ => false,
    }
}

/// The review's other forms.
#[test]
fn review_forms_that_hold() {
    if std::env::var_os("VICTORY_NO_WAVE_VOTES").is_some() {
        return;
    }
    let lists = [
        review_outvoted_lanes_partly_on_cases(),
        review_masks_that_are_no_compares_cases(),
        review_scalars_and_lane_reads_in_the_region_cases(),
        review_ways_that_widen_and_nested_votes_cases(),
    ];
    let (wrong, hold): (Vec<Case>, Vec<Case>) = lists.into_iter().flatten().partition(known_wrong);
    assert_eq!(wrong.len(), 74);
    table(hold);
}

/// The EXEC skip passes the restore (`victory_shader`'s `mask_tests::DIV_BCNT`): where a lane of
/// the wave is below 10 the wave takes the count and is on again; where none is, EXEC stays empty.
#[test]
fn a_count_behind_an_exec_skip_past_the_restore() {
    let body = |n: u32, v: u32| code![
        mov(7, k(1)), [vopc(GT, k(n), v)], [sop1(SAVEEXEC, 10, VCC)], [br(EXECZ, 4)],
        [vopc(LT, k(5), v)], [sop1(0x10, 4, VCC)], mov(7, 4), [sop2(OR64, EXEC, EXEC, 10)],
        OUT7
    ];
    let want = |t: u32| if t < 10 { 4 } else { 1 };
    table(vec![
        case("one wave", body(10, 6), want).threads(64).must(),
        case("two waves", body(10, 6), move |t| want(lane(t))),
        case("a wave with no lane below 10", body(10, 0), move |t| if t < 64 { want(t) } else { CANARY }),
    ]);
}
