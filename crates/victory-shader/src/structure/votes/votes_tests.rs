use super::*;

const END: u32 = 0xBF81_0000;

fn votes_of(words: &[u32], wave64: bool) -> Vec<usize> {
    let code: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let p = crate::ir::build(&code, wave64, 16).unwrap();
    let st = structure(&p).unwrap();
    let plain = per_lane(&p).unwrap();
    assert!(plain.votes.is_empty());
    if st.votes.is_empty() {
        assert_eq!((&st.exits, &st.guards), (&plain.exits, &plain.guards));
    }
    let mut v = st.votes;
    v.sort_unstable();
    v
}

const BELOW: u32 = 0x7D88_0094; // v_cmp_gt_u32 vcc, 20, v0
const VCCZ1: u32 = 0xBF86_0001; // s_cbranch_vccz 1
const ADD: u32 = 0x4A02_0281; // v_add_nc_u32 v1, 1, v1
const STORE: [u32; 3] = [0x3404_0082, 0xDC70_8000, 0x0002_0102]; // v2 = v0 << 2; global_store v1, s[2:3]

fn program(words: &[&[u32]]) -> Vec<u32> {
    words.concat()
}

#[test]
fn a_test_of_a_compare_each_lane_has_is_a_vote() {
    let vcc = program(&[&[BELOW, VCCZ1, ADD], &STORE, &[END]]);
    assert_eq!(votes_of(&vcc, true), [0]);
    assert_eq!(votes_of(&vcc, false), [0]);
    // s_and_b64 s[8:9], vcc, exec; s_cbranch_scc0.
    let scc = program(&[&[BELOW, 0x8788_7E6A, 0xBF84_0001, ADD], &STORE, &[END]]);
    assert_eq!(votes_of(&scc, true), [0]);
}

#[test]
fn a_test_the_wave_agrees_on_is_no_vote() {
    // v_mov_b32 v3, 3; v_cmp_eq_u32 vcc, s4, v3.
    let scalar = program(&[&[0x7E06_0283, 0x7D84_0604, VCCZ1, ADD], &STORE, &[END]]);
    assert_eq!(votes_of(&scalar, true), [0usize; 0]);
    assert_eq!(votes_of(&scalar, false), [0usize; 0]);
    // The same, v3 written again where EXEC is partial: s[10:11] = exec, v_cmpx_gt_u32 10, v0.
    let partial = program(&[
        &[0x7E06_0283, 0xBE8A_047E, 0x7DA8_008A, 0x7E06_0281, 0xBEFE_040A, 0x7D84_0604, VCCZ1, ADD],
        &STORE,
        &[END],
    ]);
    assert_eq!(votes_of(&partial, true), [0]);
}

#[test]
fn skips_and_loops_of_exec_are_no_votes() {
    // s_and_saveexec_b64 s[10:11], vcc; s_cbranch_execz; s_mov_b64 exec, s[10:11].
    let skip = program(&[&[BELOW, 0xBE8A_246A, 0xBF88_0001, ADD, 0xBEFE_040A], &STORE, &[END]]);
    assert_eq!(votes_of(&skip, true), [0usize; 0]);
    // The same skip by VCC, EXEC narrowed past it.
    let narrowed = program(&[&[BELOW, 0xBF86_0003, 0xBE8A_246A, ADD, 0xBEFE_040A], &STORE, &[END]]);
    assert_eq!(votes_of(&narrowed, true), [0usize; 0]);
    // EXEC whole again inside the skipped region.
    let widened = program(&[
        &[BELOW, 0xBE8A_246A, 0xBF88_0003, ADD, 0xBEFE_040A, ADD, 0xBEFE_040A],
        &STORE,
        &[END],
    ]);
    assert_eq!(votes_of(&widened, true), [0]);
    // A loop of a live mask: v1 += 1; v_cmp_le_u32 vcc, v0, v1; s_andn2_b64 s[12:13], s[12:13], vcc;
    // s_cbranch_scc0 out; s_mov_b64 exec, s[12:13]; s_branch back.
    let live = program(&[
        &[0xBE8A_047E, 0xBE8C_047E, ADD, 0x7D86_0300, 0x8A8C_6A0C, 0xBF84_0002, 0xBEFE_040C, 0xBF82_FFFA, 0xBEFE_040A],
        &STORE,
        &[END],
    ]);
    assert_eq!(votes_of(&live, true), [0usize; 0]);
    // The same, EXEC left whole: s_cbranch_scc1 back.
    let whole = program(&[
        &[0xBE8C_047E, ADD, 0x7D86_0300, 0x8A8C_6A0C, 0xBF85_FFFC],
        &STORE,
        &[END],
    ]);
    assert_eq!(votes_of(&whole, true).len(), 1);
}
