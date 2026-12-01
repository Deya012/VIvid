//! Lane-mask joins whose data no lane needs (`Lower::unneeded_edges`) round loops: programs a rule
//! took a back edge's condition of the trip before in, and near misses, each run on Metal and
//! compared with the console's own run of it ([`super::g1_sim`]). `s[2:3]` is `dst`, `s4..s7` root
//! constants, `v0` the thread. Skipped without the Metal Shader Converter.

use super::addr_tests::{CANARY, Fixture, VA_A, dispatch, halves, title, try_translate_wave};
use super::g1_sim::{Cc, Cmp, EXEC, I, O, Op, assemble, run};
use crate::native::shaders;
use O::{K, S, V};

const DST: usize = 0x6_0000;
const BYTES: u32 = 1024;

#[derive(Debug, PartialEq, Clone)]
enum Got {
    Refused(String),
    Right,
    /// Thread, dword, the console's, the host's.
    Wrong(Vec<(usize, u32, u32)>),
}

/// [`I`]s with the start (`v1 = 4 * v0`) and the end (`v2`, then `v3` 512 bytes on) around them.
fn framed(body: &[I]) -> Vec<I> {
    let mut p = vec![
        I::VShl(V(1), K(2), V(0)),
        I::VMov(V(2), K(0)),
        I::VMov(V(3), K(0)),
    ];
    p.extend_from_slice(body);
    p.extend([I::Store(V(2), 0), I::Store(V(3), 512)]);
    p
}

fn translated(
    p: &[I],
    w64: bool,
    threads: u32,
) -> Result<victory_shader::emit::HostShader, String> {
    try_translate_wave(&assemble(p, w64), 8, 0, threads, w64, shaders::options())
        .map_err(|e| e.to_string())
}

fn console(p: &[I], w64: bool, threads: u32, user: [u32; 4]) -> Option<Vec<u32>> {
    let mut out = vec![CANARY; BYTES as usize / 4];
    let wave = if w64 { 64 } else { 32 };
    let [c, d] = halves(VA_A + 0x4_0000);
    let root = [0, 0, c, d, user[0], user[1], user[2], user[3]];
    for w in 0..threads.div_ceil(wave) {
        let v0: Vec<u32> = (w * wave..threads.min((w + 1) * wave)).collect();
        run(p, w64, &root, &v0, |at, x| out[at as usize / 4] = x)?;
    }
    Some(out)
}

fn gpu(cs: &victory_shader::emit::HostShader, user: [u32; 4]) -> Option<Vec<u32>> {
    let mut t = title()?;
    let f = Fixture::new(&t);
    let [c, d] = halves(VA_A + 0x4_0000);
    dispatch(
        &mut t,
        cs,
        &[0, 0, c, d, user[0], user[1], user[2], user[3]],
        false,
    );
    assert_eq!(t.shaders.refusals(), 0, "{:?}", t.shaders.refused);
    Some(f.get(DST, BYTES as usize / 4))
}

/// Every set of root constants, on the console and on the host.
fn check(p: &[I], w64: bool, threads: u32) -> Got {
    let cs = match translated(p, w64, threads) {
        Ok(x) => x,
        Err(e) => return Got::Refused(e),
    };
    for user in USERS {
        let Some(want) = console(p, w64, threads, user) else {
            continue;
        };
        let Some(got) = gpu(&cs, user) else {
            return Got::Right;
        };
        let bad: Vec<_> = (0..want.len())
            .filter(|&i| want[i] != got[i])
            .map(|i| (i, want[i], got[i]))
            .take(6)
            .collect();
        if !bad.is_empty() {
            return Got::Wrong(bad);
        }
    }
    Got::Right
}

/// The data: none, all and some of a mask's bits set; `s6`, `s7`: numbers the compares use.
const USERS: [[u32; 4]; 4] = [
    [0, 0, 8, 20],
    [!0, !0, 8, 20],
    [0x5A5A_A5A5, 0xC3C3_3C3C, 5, 50],
    [!0, !0, 0, 100],
];

/// Wave32 groups of one wave; wave64 groups of one wave and of two.
const SHAPES: [(bool, u32); 3] = [(false, 32), (true, 64), (true, 128)];

/// Pixels: `v9` is `x & 7 | (y & 3) << 3` (0 to 31), `s[0:7]` root constants (`s4..s7` as in
/// compute), and the colour is the low bytes of `v2` and `v3`.
const SIDE: usize = 32;

fn pixel_words(body: &[I], w64: bool) -> Vec<u32> {
    let mut w = vec![
        0x7E12_0F00, // v_cvt_u32_f32 v9, v0
        0x7E14_0F01, // v_cvt_u32_f32 v10, v1
        0x3612_1287, // v_and_b32 v9, 7, v9
        0x3614_1483, // v_and_b32 v10, 3, v10
        0x3414_1483, // v_lshlrev_b32 v10, 3, v10
        0x4A12_1509, // v_add_nc_u32 v9, v9, v10
        0x7E04_0280, // v_mov_b32 v2, 0
        0x7E06_0280, // v_mov_b32 v3, 0
    ];
    let b = assemble(body, w64);
    w.extend(&b[..b.len() - 1]);
    w.extend([
        0x7E04_2302, // v_cvt_f32_ubyte0 v2, v2
        0x7E06_2303, // v_cvt_f32_ubyte0 v3, v3
        0x1004_04FF,
        0x3B80_8081, // v_mul_f32 v2, 1/255, v2
        0x1006_06FF,
        0x3B80_8081, // v_mul_f32 v3, 1/255, v3
        0x7E08_0280, // v_mov_b32 v4, 0
        0x7E0A_02F2, // v_mov_b32 v5, 1.0
        0xF800_180F,
        0x0504_0302, // exp mrt0 v2, v3, v4, v5 done vm
        0xBF81_0000,
    ]);
    w
}

fn pixel_translated(body: &[I], w64: bool) -> Result<victory_shader::emit::HostShader, String> {
    use victory_shader::native::HwStage;
    let bytes: Vec<_> = pixel_words(body, w64)
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    let mut meta = [0; 0x30];
    meta[12..15].copy_from_slice(&[0x40, 0, 1]);
    meta[0x10] = 0x41;
    meta[0x14] = 2; // Root constants in slot 0.
    let c = victory_shader::emit::graphics::container_with_inputs(
        HwStage::Ps,
        &bytes,
        &meta,
        Some(0x300),
        Some(8),
    )
    .map_err(|e| e.to_string())?;
    victory_shader::emit::translate_with(&c, shaders::options()).map_err(|e| e.to_string())
}

/// Each of the 32 pixel classes' `(v2, v3)` on the console, where it is the same however the
/// hardware packs the pixels in waves; `None` where it is not.
fn pixel_console(body: &[I], w64: bool, user: [u32; 4]) -> Vec<Option<[u32; 2]>> {
    let lanes = if w64 { 64 } else { 32 };
    let mut out: Vec<Option<Option<[u32; 2]>>> = vec![None; 32];
    let mut p = vec![
        I::VShl(V(1), K(2), V(0)),
        I::VAnd(V(9), K(31), V(0)),
        I::VMov(V(2), K(0)),
        I::VMov(V(3), K(0)),
    ];
    p.extend_from_slice(body);
    p.extend([I::Store(V(2), 0), I::Store(V(3), 1)]);
    let mut seed = 7u64;
    let mut wave = |v0: Vec<u32>| {
        // (Lanes of one class may differ: each lane's `v0` names it too.)
        let ids: Vec<u32> = v0
            .iter()
            .enumerate()
            .map(|(i, &c)| c | (i as u32) << 5)
            .collect();
        let root = [0, 0, 0, 0, user[0], user[1], user[2], user[3]];
        let mut got = std::collections::HashMap::<u32, [u32; 2]>::new();
        let done = run(&p, w64, &root, &ids, |at, x| {
            got.entry(at / 4).or_default()[at as usize & 1] = x
        });
        for &id in &ids {
            let g = done
                .and_then(|()| got.get(&id).copied())
                .map(|g| g.map(|x| x & 255));
            let o = &mut out[id as usize & 31];
            *o = Some(match *o {
                None => g,
                Some(old) if old == g => g,
                Some(_) => None,
            });
        }
    };
    for n in 0..40u32 {
        wave(
            (0..lanes)
                .map(|i| match n {
                    0 => i & 31,
                    1 => (i * 7 + 3) & 31,
                    2..=33 => n - 2,
                    _ => {
                        seed = seed
                            .wrapping_mul(6364136223846793005)
                            .wrapping_add(1442695040888963407);
                        (seed >> 40) as u32 & 31
                    }
                })
                .collect(),
        );
    }
    out.into_iter().map(|o| o.flatten()).collect()
}

fn pixel_gpu(ps: &victory_shader::emit::HostShader, user: [u32; 4]) -> Option<Vec<[u8; 4]>> {
    use super::addr_tests::SCREEN_TRIANGLE;
    use crate::native::list::NativeList;
    use crate::native::state::Graphics;
    use crate::native::title::Pipe;
    use victory_backend::resources::{Format, ResourceBackend, TextureDesc, Topology};
    use victory_shader::native::HwStage;
    let mut t = title()?;
    let bytes: Vec<_> = SCREEN_TRIANGLE
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    let c = victory_shader::emit::graphics::container(HwStage::Vs, &bytes, &[0; 0x10]).unwrap();
    let vs = shaders::translate(&c).unwrap();
    let state = Graphics::guess_base().for_draw(vec![Format::Rgba8Unorm], None, vec![], &[], false);
    let Pipe::Render(pso, binding) = t.render_pipe(&vs, Some(ps), &state, "g1") else {
        panic!("{:?}", t.shaders);
    };
    let mut desc = TextureDesc::d2(Format::Rgba8Unorm, SIDE, SIDE);
    desc.render_target = true;
    let color = t.host.texture(&desc).unwrap();
    let mut list = NativeList::default();
    list.set_render_targets(std::slice::from_ref(&color), None);
    list.set_graphics_pipeline(&pso, Topology::Triangles);
    list.set_graphics_binding(binding);
    list.set_graphics_root_constants(0, &[0, 0, 0, 0, user[0], user[1], user[2], user[3]]);
    list.draw_instanced(3, 1, 0, 0).unwrap();
    super::run(&t.host, &[&list]);
    let mut pixels = vec![0u8; SIDE * SIDE * 4];
    t.host
        .backend
        .read_texture(&color, 0, 0, &mut pixels, SIDE * 4, 0);
    Some(pixels.chunks(4).map(|p| [p[0], p[1], p[2], p[3]]).collect())
}

/// [`check`] of a pixel program, and how many (class, constants) had a wave-independent value.
fn pixel_check(body: &[I], w64: bool) -> (Got, usize) {
    let ps = match pixel_translated(body, w64) {
        Ok(x) => x,
        Err(e) => return (Got::Refused(e), 0),
    };
    let mut known = 0;
    for user in USERS {
        let want = pixel_console(body, w64, user);
        let here = want.iter().flatten().count();
        known += here;
        if here == 0 {
            continue;
        }
        let Some(got) = pixel_gpu(&ps, user) else {
            return (Got::Right, known);
        };
        let mut bad = Vec::new();
        for (i, g) in got.iter().enumerate() {
            let (x, y) = (i % SIDE, i / SIDE);
            let class = x & 7 | (y & 3) << 3;
            if let Some(w) = want[class] {
                for k in 0..2 {
                    if w[k] != u32::from(g[k]) {
                        bad.push((class * 2 + k, w[k], u32::from(g[k])));
                    }
                }
            }
        }
        bad.sort_unstable();
        bad.dedup();
        bad.truncate(6);
        if !bad.is_empty() {
            return (Got::Wrong(bad), known);
        }
    }
    (Got::Right, known)
}

fn m(n: u32) -> O {
    S(20 + 2 * n)
}
/// `v9` is the lane.
fn lane() -> Vec<I> {
    vec![I::VAnd(V(9), K(31), V(0))]
}
/// `v2 = 2 * v2 + bit of mask`.
fn take(mask: O) -> Vec<I> {
    vec![
        I::Cnd(V(5), K(0), K(1), mask),
        I::VAdd(V(2), V(2), V(2)),
        I::VAdd(V(2), V(5), V(2)),
    ]
}
fn cat(parts: &[Vec<I>]) -> Vec<I> {
    parts.concat()
}

/// A loop whose back edge brings data (`s4`), read on the next trip ANDed with (or andn2ed by,
/// `op`) an EXEC that trip makes again from its own compare; `two`: the read is in a block of
/// its own after the join's.
fn compare_back_edge(two: bool, op: Op) -> Vec<I> {
    cat(&[
        lane(),
        vec![
            I::Vcmp(Cmp::Gt, m(0), S(7), V(9)),
            I::Mov(m(4), EXEC),
            I::VMov(V(7), K(0)),
            I::Label(0),
            I::VAdd(V(9), K(3), V(9)),
            I::Vcmp(Cmp::Gt, m(1), S(6), V(9)),
        ],
        if two {
            vec![I::Br(Cc::Always, 1), I::Label(1)]
        } else {
            vec![]
        },
        vec![
            I::Save(if op == Op::And { Op::Andn2 } else { Op::And }, m(2), m(1)),
            I::Lop(op, m(3), m(0), EXEC),
            I::Mov(EXEC, m(2)),
        ],
        take(m(3)),
        vec![
            I::Mov(m(0), S(4)),
            I::Lop(Op::And, EXEC, EXEC, m(1)),
            I::Br(Cc::Execnz, 0),
            I::Mov(EXEC, m(4)),
        ],
    ])
}

/// A loop left when EXEC is not empty: its back edge, taken on an empty one, brings data read
/// ANDed with the EXEC the next trip makes.
fn execz_back_edge(two: bool, br: Vec<I>) -> Vec<I> {
    cat(&[
        lane(),
        vec![
            I::Vcmp(Cmp::Gt, m(0), S(7), V(9)),
            I::Mov(m(4), EXEC),
            I::MovW(32, S(40), K(0)),
            I::VMov(V(4), K(2)),
            I::Label(0),
            I::Mov(EXEC, m(4)),
            I::Add(S(40), S(40), K(1)),
        ],
        if two {
            vec![I::Br(Cc::Always, 1), I::Label(1)]
        } else {
            vec![]
        },
        vec![
            I::Vcmpx(Cmp::Eq, S(40), V(4)),
            I::Lop(Op::And, m(5), m(0), EXEC),
            I::Mov(m(0), S(4)),
        ],
        br,
        vec![I::Mov(EXEC, m(4))],
        take(m(5)),
    ])
}

/// [`execz_back_edge`] through a block of its own, the join of two ways back to the loop's start;
/// the other way brings `other`, or (`None`) a compare of the lanes in EXEC.
fn relayed_back_edge(other: Option<O>) -> Vec<I> {
    cat(&[
        lane(),
        vec![
            I::Vcmp(Cmp::Gt, m(0), S(7), V(9)),
            I::Vcmp(Cmp::Gt, m(6), S(6), V(9)),
            I::Mov(m(4), EXEC),
            I::MovW(32, S(40), K(0)),
            I::VMov(V(4), K(2)),
            I::Label(0),
            I::Mov(EXEC, m(4)),
            I::Add(S(40), S(40), K(1)),
            I::Vcmpx(Cmp::Eq, S(40), V(4)),
            I::Lop(Op::And, m(5), m(0), EXEC),
            I::Mov(m(0), S(4)),
            I::MaskZero(EXEC),
            I::Br(Cc::Scc1, 2),
            match other {
                Some(x) => I::Mov(m(0), x),
                None => I::Vcmp(Cmp::Gt, m(0), S(7), V(9)),
            },
            I::Scmp(Cmp::Ne, S(40), K(2)),
            I::Br(Cc::Scc1, 2),
            I::Br(Cc::Always, 3),
            I::Label(2),
            I::Nop,
            I::Br(Cc::Always, 0),
            I::Label(3),
            I::Mov(EXEC, m(4)),
        ],
        take(m(5)),
    ])
}

/// Lanes leave a loop; the wave's later trips write data over the mask they left with.
fn left_loop() -> Vec<I> {
    cat(&[
        lane(),
        vec![
            I::Vcmp(Cmp::Gt, m(0), S(7), V(9)),
            I::Mov(m(4), EXEC),
            I::Label(0),
            I::VAdd(V(9), K(3), V(9)),
            I::Vcmp(Cmp::Gt, m(1), S(6), V(9)),
            I::Lop(Op::And, EXEC, EXEC, m(1)),
            I::Br(Cc::Execz, 1),
            I::Mov(m(0), S(4)),
            I::Br(Cc::Scc1, 0),
            I::Label(1),
            I::Mov(EXEC, m(4)),
        ],
        take(m(0)),
    ])
}

/// Near miss: the data comes along the forward edge an `s_cbranch_execz` takes, and is read in
/// the join's block ANDed with the EXEC that edge found empty; three trips of a loop where `trips`.
fn execz_forward(trips: bool) -> Vec<I> {
    let body = vec![
        I::Mov(m(0), S(4)),
        I::Vcmp(Cmp::Gt, m(6), S(7), V(9)),
        I::Vcmp(Cmp::Gt, m(1), S(6), V(9)),
        I::Save(Op::And, m(3), m(1)),
        I::Br(Cc::Execz, 1),
        I::Mov(m(0), m(6)),
        I::Label(1),
        I::Lop(Op::And, m(5), m(0), EXEC),
        I::Mov(EXEC, m(3)),
    ];
    let next = vec![
        I::VAdd(V(9), K(1), V(9)),
        I::Add(S(40), S(40), K(-1)),
        I::Scmp(Cmp::Ne, S(40), K(0)),
        I::Br(Cc::Scc1, 0),
    ];
    cat(&[
        lane(),
        vec![I::MovW(32, S(40), K(3)), I::Label(0)],
        body,
        take(m(5)),
        if trips { next } else { vec![] },
    ])
}

/// Near miss: the same read in a later block of the trip (`same_trip`), the data cleared of the
/// lanes that skipped the region.
fn same_trip() -> Vec<I> {
    cat(&[
        lane(),
        vec![
            I::Mov(m(0), S(4)),
            I::MovW(32, S(40), K(3)),
            I::Label(0),
            I::Vcmp(Cmp::Gt, m(1), S(6), V(9)),
            I::Save(Op::And, m(3), m(1)),
            I::Br(Cc::Execz, 1),
            I::Mov(m(0), K(-1)),
            I::Label(1),
            I::Lop(Op::Andn2, EXEC, m(3), EXEC),
            I::Br(Cc::Execz, 2),
            I::Vcmp(Cmp::Gt, m(2), S(7), V(9)),
            I::Lop(Op::Andn2, m(0), m(0), EXEC),
            I::Lop(Op::Or, m(0), m(0), m(2)),
            I::Label(2),
            I::Mov(EXEC, m(3)),
        ],
        take(m(0)),
        vec![
            I::VAdd(V(9), K(1), V(9)),
            I::Add(S(40), S(40), K(-1)),
            I::Scmp(Cmp::Ne, S(40), K(0)),
            I::Br(Cc::Scc1, 0),
        ],
    ])
}

/// Near miss: the relay of an empty EXEC along forward edges.
fn relayed_forward() -> Vec<I> {
    cat(&[
        lane(),
        vec![
            I::Mov(m(0), S(4)),
            I::Vcmp(Cmp::Gt, m(1), S(6), V(9)),
            I::Vcmp(Cmp::Gt, m(2), S(7), V(9)),
            I::Save(Op::And, m(3), m(1)),
            I::MaskZero(EXEC),
            I::Br(Cc::Scc1, 0),
            I::Mov(m(0), m(2)),
            I::Label(0),
            I::Nop,
            I::Br(Cc::Always, 1),
            I::Label(1),
            I::Lop(Op::And, m(4), m(0), EXEC),
            I::Mov(EXEC, m(3)),
        ],
        take(m(4)),
    ])
}

/// Near miss of [`left_loop`]: in a loop, data along a forward edge whose lanes leave the join's
/// block for a write of the register, not for the block that takes the join.
fn dead_relay_forward() -> Vec<I> {
    cat(&[
        lane(),
        vec![
            I::MovW(32, S(40), K(3)),
            I::Label(0),
            I::Mov(m(0), S(4)),
            I::Vcmp(Cmp::Gt, m(6), S(7), V(9)),
            I::Vcmp(Cmp::Gt, m(1), S(6), V(9)),
            I::Save(Op::And, m(3), m(1)),
            I::Br(Cc::Execz, 1),
            I::Mov(m(0), m(6)),
            I::Label(1),
            I::Nop,
            I::Br(Cc::Execnz, 2),
            I::Mov(m(0), K(0)),
            I::Label(2),
            I::Mov(EXEC, m(3)),
            I::Lop(Op::And, m(5), m(0), m(1)),
        ],
        take(m(5)),
        vec![
            I::VAdd(V(9), K(1), V(9)),
            I::Add(S(40), S(40), K(-1)),
            I::Scmp(Cmp::Ne, S(40), K(0)),
            I::Br(Cc::Scc1, 0),
        ],
    ])
}

fn no_lane(p: &[I]) -> Vec<I> {
    // (`v9` is the pixel's class already: the compute start reads `v0`.)
    p.iter()
        .copied()
        .filter(|&i| i != I::VAnd(V(9), K(31), V(0)))
        .collect()
}

/// `p` in every shape: (shape, result).
fn results(p: &[I]) -> Vec<(String, Got)> {
    let mut out = Vec::new();
    for (w, t) in SHAPES {
        out.push((
            format!("CS wave{} x{t}", if w { 64 } else { 32 }),
            check(&framed(p), w, t),
        ));
    }
    for w in [false, true] {
        out.push((
            format!("PS wave{}", if w { 64 } else { 32 }),
            pixel_check(&no_lane(p), w).0,
        ));
    }
    for (shape, got) in &out {
        eprintln!("{shape}: {got:?}");
    }
    out
}

/// Nothing wrong in any shape (a refusal is right; so is the console's flow, lanes together).
fn held(p: &[I]) {
    let bad: Vec<_> = results(p)
        .into_iter()
        .filter(|x| matches!(x.1, Got::Wrong(_)))
        .collect();
    assert!(bad.is_empty(), "{bad:?}");
}

/// Translated, and right, in every shape.
fn taken(p: &[I]) {
    for (shape, got) in results(p) {
        assert_eq!(got, Got::Right, "{shape}");
    }
}

#[test]
fn a_back_edge_taken_on_an_empty_exec_is_not_the_next_trips_exec() {
    held(&execz_back_edge(
        true,
        vec![I::MaskZero(EXEC), I::Br(Cc::Scc1, 0)],
    ));
}

#[test]
#[ignore = "wrong with unneeded_edges off too, refused without the reused-register guess of wave32 \
            compute joins (e14aa90a1, VIctory-macOS 6f8fe556: made_without_masks)"]
fn a_wave32_compute_back_edge_keeps_its_data() {
    for p in [
        execz_back_edge(true, vec![I::Br(Cc::Execz, 0)]),
        compare_back_edge(true, Op::Andn2),
    ] {
        held(&p);
    }
}

#[test]
#[ignore = "wrong with unneeded_edges off too, and with no_mask_lane_on_edge (4a3166e68) off as \
            well: the base's, not attributed"]
fn a_back_edge_past_a_compare_keeps_its_data() {
    held(&relayed_back_edge(None));
}

#[test]
fn a_back_edge_taken_on_an_empty_exec_is_not_this_trips_in_the_joins_own_block() {
    held(&execz_back_edge(
        false,
        vec![I::MaskZero(EXEC), I::Br(Cc::Scc1, 0)],
    ));
    held(&execz_back_edge(false, vec![I::Br(Cc::Execz, 0)]));
    held(&execz_back_edge(
        false,
        vec![I::First(S(50), V(4)), I::Br(Cc::Execz, 0)],
    ));
}

#[test]
fn a_back_edge_read_in_the_joins_own_block_keeps_its_data() {
    held(&compare_back_edge(false, Op::Andn2));
    held(&compare_back_edge(false, Op::And));
}

#[test]
fn a_back_edges_data_taken_out_of_the_loop_is_kept() {
    held(&left_loop());
}

#[test]
fn a_back_edge_relayed_on_an_empty_exec_is_not_the_next_trips_exec() {
    held(&relayed_back_edge(Some(m(6))));
}

#[test]
fn a_forward_edge_taken_on_an_empty_exec_needs_no_data() {
    taken(&execz_forward(false));
}

#[test]
fn a_forward_edge_in_a_loop_taken_on_an_empty_exec_needs_no_data() {
    taken(&execz_forward(true));
}

#[test]
fn a_forward_edges_data_read_later_in_the_trip_is_not_needed() {
    taken(&same_trip());
}

#[test]
fn a_forward_relay_of_an_empty_exec_needs_no_data() {
    taken(&relayed_forward());
}

#[test]
fn a_forward_edge_whose_lanes_do_not_take_the_exit_needs_no_data() {
    taken(&dead_relay_forward());
}

/// A near relay: another way into the read's block makes a join of it there. The relay block
/// writes `exec_hi` (`again`) or nothing.
fn joined_relay(again: bool, data: I) -> Vec<I> {
    cat(&[
        lane(),
        vec![
            data,
            I::Vcmp(Cmp::Gt, m(1), S(6), V(9)),
            I::Vcmp(Cmp::Gt, m(2), S(7), V(9)),
            I::Save(Op::And, m(3), m(1)),
            I::MaskZero(EXEC),
            I::Br(Cc::Scc1, 0),
            I::Mov(m(0), m(2)),
            I::Scmp(Cmp::Ne, S(6), K(5)),
            I::Br(Cc::Scc1, 0),
            I::Mov(m(0), m(1)),
            I::Br(Cc::Always, 1),
            I::Label(0),
            if again {
                I::MovW(32, S(127), K(-1))
            } else {
                I::Nop
            },
            I::Br(Cc::Always, 1),
            I::Label(1),
            I::Lop(Op::And, m(4), m(0), EXEC),
            I::Mov(EXEC, m(3)),
        ],
        take(m(4)),
    ])
}

/// Where `s_mov_b32 exec_hi, -1` is, past an `s_cbranch_execz` that found EXEC empty.
#[derive(Clone, Copy, Debug)]
enum Hi {
    /// The block the skip lands in, which jumps to the read's.
    Relay,
    /// The read's own block, before the read.
    Read,
}

/// Wave64: [`relayed_forward`] (`relay`), or the skip straight to the read's block, with the upper
/// lanes put back in EXEC by its high half alone: the low half, whose value the read names, is
/// still the empty one. `data` is what the skip brings.
fn exec_hi_again(relay: bool, hi: Hi, data: I, op: Op) -> Vec<I> {
    let again = I::MovW(32, S(127), K(-1));
    let at = |here: bool| if here { vec![again] } else { vec![I::Nop] };
    cat(&[
        lane(),
        vec![
            data,
            I::Vcmp(Cmp::Gt, m(1), S(6), V(9)),
            I::Vcmp(Cmp::Gt, m(2), S(7), V(9)),
            I::Save(Op::And, m(3), m(1)),
            I::MaskZero(EXEC),
            I::Br(Cc::Scc1, 0),
            I::Mov(m(0), m(2)),
            I::Label(0),
        ],
        if relay {
            [
                at(matches!(hi, Hi::Relay)),
                vec![I::Br(Cc::Always, 1), I::Label(1)],
            ]
            .concat()
        } else {
            vec![]
        },
        at(matches!(hi, Hi::Read)),
        vec![I::Lop(op, m(4), m(0), EXEC), I::Mov(EXEC, m(3))],
        take(m(4)),
    ])
}

/// `p`'s result in the wave64 shapes (in wave32 `exec_hi` is a number's register).
fn wave64_results(p: &[I]) -> Vec<(String, Got)> {
    let mut out = Vec::new();
    for t in [64, 128] {
        out.push((format!("CS wave64 x{t}"), check(&framed(p), true, t)));
    }
    out.push(("PS wave64".into(), pixel_check(&no_lane(p), true).0));
    for (shape, got) in &out {
        eprintln!("{shape}: {got:?}");
    }
    out
}

/// [`exec_hi_again`] everywhere, `data` from the skip: what is wrong.
fn exec_hi_wrong(data: I, shapes: &[&str]) -> Vec<String> {
    let mut bad = Vec::new();
    for (relay, hi) in [(true, Hi::Relay), (true, Hi::Read), (false, Hi::Read)] {
        for op in [Op::And, Op::Nand] {
            eprintln!("relay {relay}, {hi:?}, {op:?}");
            for (shape, got) in wave64_results(&exec_hi_again(relay, hi, data, op)) {
                if shapes.contains(&shape.as_str()) && matches!(got, Got::Wrong(_)) {
                    bad.push(format!("relay {relay}, {hi:?}, {op:?}, {shape}: {got:?}"));
                }
            }
        }
    }
    bad
}

/// A skip's empty EXEC whose high half is made again is not the read's: in per-lane flow (two
/// waves) the data needed was taken as nothing.
#[test]
fn an_empty_exec_whose_high_half_is_made_again_before_the_read_needs_the_data() {
    let bad = exec_hi_wrong(I::Mov(m(0), S(4)), &["CS wave64 x128", "PS wave64"]);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    for (shape, got) in wave64_results(&joined_relay(true, I::Mov(m(0), S(4)))) {
        assert!(!matches!(got, Got::Wrong(_)), "{shape}: {got:?}");
    }
}

/// Near misses: the relay writes no half of EXEC.
#[test]
fn a_joined_relay_of_an_empty_exec_needs_no_data() {
    taken(&joined_relay(false, I::Mov(m(0), S(4))));
    taken(&joined_relay(false, I::Vcmp(Cmp::Lt, m(0), S(7), V(9))));
}

#[test]
#[ignore = "wrong with a mask in the data's place too (no join rule is asked): a mask ANDed with an \
            EXEC whose high half alone was made again; the base's"]
fn a_mask_anded_with_an_exec_whose_high_half_is_made_again() {
    let all = ["CS wave64 x64", "CS wave64 x128", "PS wave64"];
    let mut bad = exec_hi_wrong(I::Mov(m(0), S(4)), &all);
    bad.extend(exec_hi_wrong(I::Vcmp(Cmp::Lt, m(0), S(7), V(9)), &all));
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
