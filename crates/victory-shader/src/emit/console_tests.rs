//! Translation-only #439 regression programs. No GPU or validator is opened.
use super::lower::{self, Lowered, Parts};
use crate::native::{ComputeIo, HwStage, NativeProgram, RootParam, RootType, StageIo};
use crate::{ShaderError, io, ir, resource, structure};

pub(super) fn lower_body(body: &[u32], threads: u32, lds: bool) -> Result<Lowered, ShaderError> {
    lower_body_with_lds(body, threads, u32::from(lds) * 512)
}

pub(super) fn lower_body_with_lds(
    body: &[u32],
    threads: u32,
    lds_bytes: u32,
) -> Result<Lowered, ShaderError> {
    lower_body_options(body, threads, lds_bytes, super::Options::default())
}

pub(super) fn lower_body_options(
    body: &[u32], threads: u32, lds_bytes: u32, options: super::Options,
) -> Result<Lowered, ShaderError> {
    let mut words = vec![
        0xBE82_0300,
        0xBE83_0380,
        0xF408_0101,
        0xFA00_0000,
        0x9308_FF01,
        threads * 4,
        0xBF8C_C07F,
    ];
    words.extend_from_slice(body);
    words.extend_from_slice(&[
        0x3406_0082,
        0x4A06_0608,
        0xE070_1000,
        0x8001_0203,
        0xBF81_0000,
    ]);
    let native = NativeProgram {
        stage: HwStage::Cs,
        wave64: true,
        vgprs: 256,
        layout: vec![RootParam {
            root: RootType::Table,
            table_offset_dwords: 0,
            sgprs: 1,
            base_register: 0,
            user_data: 0,
            slot: 0,
        }],
        used: vec![],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 1 << 1 | 1 << 7 | lds_bytes.div_ceil(512) << 15,
            threads: [threads, 1, 1],
        }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    };
    let mut p = ir::build(&native.code, native.wave64, native.vgprs)?;
    p.thread_counts = options.thread_counts;
    lower_native_options(&native, &p, options)
}

pub(super) fn lower_native(native: &NativeProgram) -> Result<Lowered, ShaderError> {
    let p = ir::build(&native.code, native.wave64, native.vgprs)?;
    lower_native_program(native, &p)
}

pub(super) fn lower_native_program(
    native: &NativeProgram,
    p: &ir::Program,
) -> Result<Lowered, ShaderError> {
    lower_native_options(native, p, super::Options::default())
}

fn lower_native_options(native: &NativeProgram, p: &ir::Program, options: super::Options) -> Result<Lowered, ShaderError> {
    let st = structure::structure(p)?;
    let res = resource::track(p, &native.layout, native.stage, Some(&st))?;
    let io = io::raise(p, native)?;
    lower::lower_graphics_pruned(&Parts {
        atomic_lock_rounds: false,
        atomic_umax: false,
        halves_rendezvous: false,
        host_wave32: false,
        racy_minmax: false,
        uav_size_level0: false,
        native,
        p,
        st: &st,
        io: &io,
        res: &res,
        inputs: vec![],
        outputs: vec![],
        prims: vec![],
        mesh_stride: 0, mesh_fit: Default::default(),
        view_marks: false,
        atomic_locks: false,
        bias_as_gradients: false,
        narrow_waves: false,
        wave32_host: true,
        zero_copy_memory: true,
        rect_list: false,
        copy_params: [0; 32],
        bvh_no_hit: false,
    }, false, None, options)
}

#[test]
fn exchanges_inside_a_branch_one_half_skips() {
    let body = [
        0x7E04_0281, // v_mov_b32 v2, 1
        0x7D88_0094, // v_cmp_gt_u32 vcc, 20, v0
        0xBE8A_246A, // s_and_saveexec_b64 s[10:11], vcc
        0xBF88_0003, // s_cbranch_execz +3
        0xD760_0009,
        0x0001_1500, // v_readlane_b32 s9, v0, 10
        0x7E04_0209, // v_mov_b32 v2, s9
        0x88FE_0A7E, // s_or_b64 exec, exec, s[10:11]
    ];
    let l = lower_body(&body, 64, false).unwrap();
    assert_eq!(l.wave_size, Some(32));
    assert!(l.exchanges);
}

#[test]
fn loops_run_while_any_lane_of_the_console_wave_does() {
    let body = [
        0xBE89_0380, // s_mov_b32 s9, 0
        0x7E04_0280, // v_mov_b32 v2, 0
        0x7D8A_0080, // v_cmp_ne_u32 vcc, 0, v0
        0xBE8A_246A, // s_and_saveexec_b64 s[10:11], vcc
        0xBF88_0006, // s_cbranch_execz end
        // loop:
        0xD760_0009,
        0x0001_5100, // v_readlane_b32 s9, v0, 40
        0x4A04_0481, // v_add_nc_u32 v2, 1, v2
        0x7D82_0102, // v_cmp_lt_u32 vcc, v2, v0
        0x87FE_6A7E, // s_and_b64 exec, exec, vcc
        0xBF89_FFFA, // s_cbranch_execnz loop
        // end:
        0x88FE_0A7E, // s_or_b64 exec, exec, s[10:11]
        0x4A04_0409, // v_add_nc_u32 v2, s9, v2
    ];
    let l = lower_body(&body, 64, false).unwrap();
    assert_eq!(l.wave_size, Some(32));
    assert!(l.exchanges);
}

#[test]
fn first_lane_reads_are_the_console_waves() {
    let body = [
        0x7E06_02FA,
        0xFF00_E400, // v_mov_b32_dpp v3, v0 quad_perm:[0,1,2,3]
        0x7E12_0500, // v_readfirstlane_b32 s9, v0
        0x7E04_0209, // v_mov_b32 v2, s9
    ];
    let l = lower_body(&body, 64, false).unwrap();
    assert_eq!(l.wave_size, Some(32));
    assert!(l.exchanges);
}

#[test]
fn lane_writes_reach_lanes_outside_the_branch() {
    let body = [
        0x7E04_0281, // v_mov_b32 v2, 1
        0x7D88_0094, // v_cmp_gt_u32 vcc, 20, v0
        0xBE8A_246A, // s_and_saveexec_b64 s[10:11], vcc
        0xBF88_0004, // s_cbranch_execz +4
        0xBE89_03FF,
        0x0000_004D, // s_mov_b32 s9, 77
        0xD761_0002,
        0x0001_5009, // v_writelane_b32 v2, s9, 40
        0x88FE_0A7E, // s_or_b64 exec, exec, s[10:11]
    ];
    let l = lower_body(&body, 64, false).unwrap();
    assert_eq!(l.wave_size, Some(32));
    assert!(l.exchanges);
}

#[test]
fn loops_with_an_exit_mask_grown_from_zero() {
    let body = [
        0x4A02_0081, // v_add_nc_u32 v1, 1, v0
        0xBE8A_0480, // s_mov_b64 s[10:11], 0
        0xBE89_0380, // s_mov_b32 s9, 0
        // loop:
        0xD760_0009,
        0x0001_5100, // v_readlane_b32 s9, v0, 40
        0x4E02_0281, // v_subrev_nc_u32 v1, 1, v1
        0x7D84_0280, // v_cmp_eq_u32 vcc, 0, v1
        0x888A_0A6A, // s_or_b64 s[10:11], vcc, s[10:11]
        0x8AFE_0A7E, // s_andn2_b64 exec, exec, s[10:11]
        0xBF89_FFF9, // s_cbranch_execnz loop
        0x88FE_0A7E, // s_or_b64 exec, exec, s[10:11]
        0xBE8C_100A, // s_bcnt1_i32_b64 s12, s[10:11]
        0x7E04_0209, // v_mov_b32 v2, s9
        0x4A04_040C, // v_add_nc_u32 v2, s12, v2
    ];
    let l = lower_body(&body, 64, false).unwrap();
    assert_eq!(l.wave_size, Some(32));
    assert!(l.exchanges);
}

#[test]
fn saveexec_scc_tests_new_exec_not_saved_exec() {
    let body = [
        0xBE89_03AA, // s_mov_b32 s9, 42
        0x7D88_0080, // v_cmp_gt_u32 vcc, 0, v0 (false in every lane)
        0xBE8C_246A, // s_and_saveexec_b64 s[12:13], vcc (old != 0, new == 0 -> SCC = 0)
        0xBF84_0003, // s_cbranch_scc0 +3 (must skip the body)
        0xD760_000E,
        0x0001_1500, // v_readlane_b32 s14, v0, 10 (takes the console flow)
        0xBE89_03BC, // s_mov_b32 s9, 60 (must not run)
        0x88FE_0C7E, // s_or_b64 exec, exec, s[12:13]
        0x7E04_0209, // v_mov_b32 v2, s9
    ];
    let l = lower_body(&body, 64, false).unwrap();
    assert_eq!(l.wave_size, Some(32));
    assert!(l.exchanges);
}

#[test]
fn loops_leave_on_the_new_exec_of_saveexec() {
    let body = [
        0xD760_000E,
        0x0001_1500, // v_readlane_b32 s14, v0, 10 (takes the console flow)
        0x4A02_0081, // v_add_nc_u32 v1, 1, v0
        0xBE8A_047E, // s_mov_b64 s[10:11], exec
        0xBE89_0380, // s_mov_b32 s9, 0
        // loop:
        0x8009_8109, // s_add_u32 s9, s9, 1
        0x4E02_0281, // v_subrev_nc_u32 v1, 1, v1
        0x7D82_0280, // v_cmp_lt_u32 vcc, 0, v1
        0xBE8C_246A, // s_and_saveexec_b64 s[12:13], vcc
        0xBF85_FFFB, // s_cbranch_scc1 loop
        0x88FE_0A7E, // s_or_b64 exec, exec, s[10:11]
        0x7E04_0209, // v_mov_b32 v2, s9
    ];
    let l = lower_body(&body, 64, false).unwrap();
    assert_eq!(l.wave_size, Some(32));
    assert!(l.exchanges);
}

#[test]
fn copied_masks_terminate_without_recursing() {
    let body = [
        0x7D88_0094, // v_cmp_gt_u32 vcc, 20, v0
        0xBE8A_047E, // s_mov_b64 s[10:11], exec
        0x878C_6A7E, // s_and_b64 s[12:13], exec, vcc
        0xBEFE_030C, // s_mov_b32 exec_lo, s12
        0xBEFF_030D, // s_mov_b32 exec_hi, s13
        0xD760_0009,
        0x0001_1500, // v_readlane_b32 s9, v0, 10
        0x7E04_0209, // v_mov_b32 v2, s9
        0xBEFE_040A, // s_mov_b64 exec, s[10:11]
    ];
    let _ = lower_body(&body, 64, false);
}

#[test]
fn several_console_waves_if_convert_acyclic_divergent_flow() {
    let body = [
        0x7E04_0281, // v2 = 1
        0x7D88_0094, // v_cmp_gt_u32 vcc, 20, v0
        0xBE8A_246A, // s_and_saveexec_b64 s[10:11], vcc
        0xBF88_0003, // skip readlane and move
        0xD760_0009,
        0x0001_5100, // readlane s9, v0, 40
        0x7E04_0209, // v2 = s9
        0x88FE_0A7E, // restore EXEC
    ];
    assert!(lower_body(&body, 64, false).unwrap().console_flow);
    let l = lower_body(&body, 128, false).unwrap();
    assert!(l.predicated && l.uniform_barriers);
}

#[test]
fn title_memory_with_lds_does_not_enter_console_flow() {
    let branch = [
        0x7E04_0281,
        0x7D88_0094,
        0xBE8A_246A,
        0xBF88_0003,
        0xD760_0009,
        0x0001_5100,
        0x7E04_0209,
        0x88FE_0A7E,
    ];
    assert!(lower_body(&branch, 64, true).unwrap().console_flow);
    let mut body = vec![
        0xBE8C_03FF,
        0x0000_1000, // s12 = an arbitrary address
        0xBE8D_0380, // s13 = 0
        0xF400_0386,
        0xFA00_0000, // s_load_dword s14, s[12:13], null
    ];
    body.extend(branch);
    body.push(0x4A04_040E); // consume the title-memory load
    let err = lower_body(&body, 64, true)
        .err()
        .expect("conservative #439 exclusion");
    assert!(
        err.to_string()
            .contains("cross-lane operation between host waves"),
        "{err}"
    );
}

#[test]
fn a_whole_wave_section_outside_the_sum_simulator_uses_console_flow() {
    // LDEXP is not a reduction step the section simulator recognizes.
    // Use the result in a store so silently dropping it cannot pass the test.
    let body = [
        0xBE8A_25C1, // s_or_saveexec_b64 s[10:11], -1
        0x7E04_0300, // v_mov_b32 v2, v0
        0xD762_0002,
        0x0001_0302, // v_ldexp_f32 v2, v2, 1
        0xD760_000C,
        0x0001_5102, // v_readlane_b32 s12, v2, 40
        0xBEFE_040A, // s_mov_b64 exec, s[10:11]
        0x7E04_020C, // v_mov_b32 v2, s12
    ];
    let l = lower_body(&body, 64, false).unwrap();
    assert!(l.console_flow && l.exchanges);
    assert_eq!(l.wave_size, Some(32));
}

/// [`lower_body_options`] for a wave32 program of `threads` lanes, with the native host's options.
fn lower_body32(body: &[u32], threads: u32) -> Result<Lowered, ShaderError> {
    let mut words = vec![
        0xBE82_0300, // s_mov_b32 s2, s0
        0xBE83_0380, // s_mov_b32 s3, 0
        0xF408_0101,
        0xFA00_0000, // s_load_dwordx4 s[4:7], s[2:3], 0
        0x9308_FF01,
        threads * 4, // s_mul_i32 s8, s1, threads * 4
        0xBF8C_C07F, // s_waitcnt lgkmcnt(0)
    ];
    words.extend_from_slice(body);
    words.extend_from_slice(&[
        0x3406_0082, // v_lshlrev_b32 v3, 2, v0
        0x4A06_0608, // v_add_nc_u32 v3, s8, v3
        0xE070_1000,
        0x8001_0203, // buffer_store_dword v2, v3, s[4:7], 0 offen
        0xBF81_0000, // s_endpgm
    ]);
    let native = NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 256,
        layout: vec![RootParam {
            root: RootType::Table,
            table_offset_dwords: 0,
            sgprs: 1,
            base_register: 0,
            user_data: 0,
            slot: 0,
        }],
        used: vec![],
        io: StageIo::Cs(ComputeIo { rsrc2: 1 << 1 | 1 << 7, threads: [threads, 1, 1] }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    };
    let p = ir::build(&native.code, native.wave64, native.vgprs)?;
    lower_native_options(&native, &p, super::Options::default())
}

/// A wave32 compute program copies the EXEC it saved (every lane) into `s9` on the path of the
/// lanes below 16 only, and reads `s9` as a mask after the join, where the other lanes bring the
/// data 5 it held before. On the console the wave runs that path (some lane takes it), so every
/// lane then reads its bit of the saved EXEC: 1. Per lane, the lanes from 16 up bring 5, and the
/// join was refused ("a lane-mask join of an untracked mask: data, on the host's lanes"). A group
/// of one console wave runs on one 32-lane host wave with the console's lanes, so it is retried in
/// console flow, where every lane follows the wave and `s9` is a number. The prologue's world
/// compute programs (32 threads) were refused at such joins.
const SAVED_EXEC_JOINED_WITH_DATA: &[u32] = &[
    0x7E04_0280, // v_mov_b32 v2, 0
    0xBE89_0385, // s_mov_b32 s9, 5
    0x7D88_0090, // v_cmp_gt_u32 vcc_lo, 16, v0
    0xBE8A_3C6A, // s_and_saveexec_b32 s10, vcc_lo
    0xBF88_0001, // s_cbranch_execz JOIN
    0xBE89_030A, // s_mov_b32 s9, s10 (the saved EXEC: every lane)
    0x887E_0A7E, // JOIN: s_or_b32 exec_lo, exec_lo, s10
    0xD501_0002,
    0x0025_0280, // v_cndmask_b32 v2, 0, 1, s9
];

#[test]
fn a_wave32_group_of_one_wave_joins_a_mask_with_data_in_console_flow() {
    let l = lower_body32(SAVED_EXEC_JOINED_WITH_DATA, 32).unwrap_or_else(|e| panic!("{e}"));
    assert!(l.console_flow);
    assert_eq!(l.wave_size, Some(32));
    let got = l.values.as_ref().expect("a value test").run(32, &[], false);
    assert_eq!(got.writes, vec![1; 32]);
    assert_eq!(got.output, vec![1; 32], "every lane reads its bit of the saved EXEC");
    // Fewer threads than a wave: the console's EXEC holds only those.
    let l = lower_body32(SAVED_EXEC_JOINED_WITH_DATA, 20).unwrap_or_else(|e| panic!("{e}"));
    assert!(l.console_flow);
    let got = l.values.as_ref().expect("a value test").run(20, &[], false);
    assert_eq!(got.output, vec![1; 20]);
}

/// [`SAVED_EXEC_JOINED_WITH_DATA`] in a group of two console waves: each is one host wave, but
/// the console flow is not tried there (one wave's branches are not the other's), and the join
/// keeps its refusal.
#[test]
fn a_wave32_group_of_two_waves_keeps_the_join_refused() {
    let err = lower_body32(SAVED_EXEC_JOINED_WITH_DATA, 64).err().expect("refused").to_string();
    assert!(err.contains("a lane-mask join of an untracked mask"), "{err}");
}

/// [`SAVED_EXEC_JOINED_WITH_DATA`] in a program that loads from title memory by an address of
/// its own: kept out of the wave32 console flow, as #439 keeps such programs out where they
/// exchange, so the join keeps its refusal.
#[test]
fn a_wave32_group_of_one_wave_reaching_title_memory_keeps_the_join_refused() {
    let mut body = vec![
        0xBE8C_03FF,
        0x0000_1000, // s_mov_b32 s12, 0x1000 (an address)
        0xBE8D_0380, // s_mov_b32 s13, 0
        0xF400_0386,
        0xFA00_0000, // s_load_dword s14, s[12:13], null
        0xBF8C_C07F, // s_waitcnt lgkmcnt(0)
    ];
    body.extend_from_slice(SAVED_EXEC_JOINED_WITH_DATA);
    body.push(0x4A04_040E); // v_add_nc_u32 v2, s14, v2
    let err = lower_body32(&body, 32).err().expect("refused").to_string();
    assert!(err.contains("a lane-mask join of an untracked mask"), "{err}");
}

/// A wave32 group of one wave in console flow reads the first lane of the wave's EXEC: after a
/// branch only lanes 5 and up take, `v_readfirstlane_b32` of the thread id reads lane 5's (the
/// same join as above keeps it in console flow).
#[test]
fn a_wave32_group_of_one_wave_reads_its_first_lane_in_console_flow() {
    let mut body = SAVED_EXEC_JOINED_WITH_DATA.to_vec();
    body.extend([
        0x7D88_0085, // v_cmp_gt_u32 vcc_lo, 5, v0
        0x8A7E_6A7E, // s_andn2_b32 exec_lo, exec_lo, vcc_lo (lanes 5 and up)
        0x7E16_0500, // v_readfirstlane_b32 s11, v0
        0x887E_6A7E, // s_or_b32 exec_lo, exec_lo, vcc_lo
        0x4A04_040B, // v_add_nc_u32 v2, s11, v2
    ]);
    let l = lower_body32(&body, 32).unwrap_or_else(|e| panic!("{e}"));
    assert!(l.console_flow);
    let got = l.values.as_ref().expect("a value test").run(32, &[], false);
    assert_eq!(got.output, vec![6; 32], "lane 5's id, plus the mask's bit");
}

/// A buffer descriptor's dword 3 left in a register the console compiler reuses for a lane mask:
/// the mask is copied there in an EXEC region only (`s_mov_b32 s15, s17`), and after the join
/// the register is read ANDed with that region's EXEC. In console flow the wave comes along the
/// EXEC skip only with that EXEC empty, where the AND gives 0 whatever the register holds, so
/// the dword (no host value: the format and type) is not needed (`console_unneeded`). The
/// prologue's lighting programs (`2a87fe37ec7fc5ff`, `c22779675a2f025d` and kin) were refused
/// "a buffer's dword 3 (format and type)" there. Read any other way, it stays refused.
#[test]
fn a_buffers_dword_3_read_only_anded_with_an_empty_exec_in_console_flow_translates() {
    // `reader`: what reads the join (none: the mask's use reads it as it is); `relay`: the skip
    // goes through a block that only moves another register on.
    let body = |reader: Option<u32>, relay: bool| {
        let mut body = SAVED_EXEC_JOINED_WITH_DATA.to_vec();
        body.extend([
            0xF408_0301,
            0xFA00_0010, // s_load_dwordx4 s[12:15], s[2:3], 0x10 (a buffer's view)
            0xBF8C_C07F, // s_waitcnt lgkmcnt(0)
            0xE030_1000,
            0x8003_0400, // buffer_load_dword v4, v0, s[12:15], 0 offen
            0xBF8C_3F70, // s_waitcnt vmcnt(0)
            0xD4C4_0011,
            0x0002_0088, // v_cmp_gt_u32 s17, 8, v0 (lanes below 8)
            0x7D88_0084, // v_cmp_gt_u32 vcc_lo, 4, v0
            0xBE92_3C6A, // s_and_saveexec_b32 s18, vcc_lo (lanes below 4)
        ]);
        if relay {
            body.extend([
                0xBF88_0002, // s_cbranch_execz RELAY
                0xBE8F_0311, // s_mov_b32 s15, s17
                0xBF82_0001, // s_branch JOIN
                0xBE93_0380, // RELAY: s_mov_b32 s19, 0
            ]);
        } else {
            body.extend([
                0xBF88_0001, // s_cbranch_execz JOIN
                0xBE8F_0311, // s_mov_b32 s15, s17
            ]);
        }
        body.extend(reader); // JOIN: the read of the join with EXEC
        body.extend([
            0xBEFE_0312, // (JOIN:) s_mov_b32 exec_lo, s18
            0xD501_0002,
            0x003D_0280, // v_cndmask_b32 v2, 0, 1, s15
            0x4A04_0504, // v_add_nc_u32 v2, v4, v2
        ]);
        body
    };
    let and = 0x870F_7E0F; // s_and_b32 s15, s15, exec_lo
    let nand = 0x8C0F_7E0F; // s_nand_b32 s15, s15, exec_lo
    for (reader, relay) in [(and, false), (and, true), (nand, false)] {
        let l = lower_body32(&body(Some(reader), relay), 32).unwrap_or_else(|e| panic!("{reader:x} {relay}: {e}"));
        assert!(l.console_flow);
    }
    // Read as a mask whatever EXEC holds, the dword is needed on that edge.
    let err = lower_body32(&body(None, false), 32).err().expect("refused").to_string();
    assert!(err.contains("a buffer's dword 3 (format and type)"), "{err}");
}

/// A buffer descriptor's dword 3 left in the register a loop's number takes (`s15`): a loop
/// that ends before its first trip copies it to a VGPR (`v5`) for the lanes that leave without
/// finding, and those lanes are first taken out of EXEC (`s_or` of EXEC into `s18`,
/// `s_andn2` of EXEC by it) before anything reads that VGPR. No lane reads the dword
/// (`dead_through_lanes`: the lane's bit of the joined `s18` is the one its edge brought, set),
/// so the program translates per lane. The prologue's pixel programs (`f01d663d977e1ce7` and
/// kin) were refused "a buffer's dword 3 (format and type)" there. Where those lanes read the
/// VGPR, the dword stays refused.
#[test]
fn a_buffers_dword_3_a_zero_trip_loop_copies_for_lanes_it_takes_out_translates() {
    let body = |taken_out: bool| {
        vec![
            0x7E04_0280, // v_mov_b32 v2, 0
            0xF408_0301,
            0xFA00_0010, // s_load_dwordx4 s[12:15], s[2:3], 0x10 (a buffer's view)
            0xBF8C_C07F, // s_waitcnt lgkmcnt(0)
            0xE030_1000,
            0x8003_0400, // buffer_load_dword v4, v0, s[12:15], 0 offen
            0xBF8C_3F70, // s_waitcnt vmcnt(0)
            0x8710_8101, // s_and_b32 s16, s1, 1 (the trip count: 0 or 1)
            0xBE91_0380, // s_mov_b32 s17, 0 (the trip)
            0xBE92_0380, // s_mov_b32 s18, 0 (the lanes that leave without finding)
            0xBE95_037E, // s_mov_b32 s21, exec_lo
            0xBE94_037E, // s_mov_b32 s20, exec_lo (the lanes still looking)
            0x7E0A_0280, // v_mov_b32 v5, 0
            0xBF82_0002, // s_branch HEAD
            0xBEFE_0314, // LATCH: s_mov_b32 exec_lo, s20
            0x8011_8111, // s_add_u32 s17, s17, 1
            0xBF09_1011, // HEAD: s_cmp_ge_u32 s17, s16
            0xBF84_0003, // s_cbranch_scc0 BODY
            0x8812_7E12, // s_or_b32 s18, s18, exec_lo
            0x7E0A_020F, // v_mov_b32 v5, s15 (the dword 3 on a zero trip)
            0xBF82_0006, // s_branch AFTER
            0xBE8F_0311, // BODY: s_mov_b32 s15, s17 (the loop's number)
            0x7D84_0011, // v_cmp_eq_u32 vcc_lo, s17, v0
            0x877E_7E6A, // s_and_b32 exec_lo, vcc_lo, exec_lo (the lanes that find)
            0x7E0A_020F, // v_mov_b32 v5, s15
            0x8A14_7E14, // s_andn2_b32 s20, s20, exec_lo
            0xBF85_FFF3, // s_cbranch_scc1 LATCH
            0xBEFE_0315, // AFTER: s_mov_b32 exec_lo, s21
            if taken_out { 0x8A7E_127E } else { 0xBF80_0000 }, // s_andn2_b32 exec_lo, exec_lo, s18
            0xBF88_0001, // s_cbranch_execz END
            0x4A04_0505, // v_add_nc_u32 v2, v5, v2
            0xBEFE_0315, // END: s_mov_b32 exec_lo, s21
            0x4A04_0504, // v_add_nc_u32 v2, v4, v2
        ]
    };
    let l = lower_body32(&body(true), 32).unwrap_or_else(|e| panic!("{e}"));
    assert!(!l.console_flow);
    let err = lower_body32(&body(false), 32).err().expect("refused").to_string();
    assert!(err.contains("a buffer's dword 3 (format and type)"), "{err}");
}
