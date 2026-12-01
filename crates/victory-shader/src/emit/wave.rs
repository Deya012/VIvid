//! Whole-wave sections (decision 0003): code between `s_or_saveexec -1`
//! (or `s_nand_saveexec 0`) and the restore of the saved mask runs in every lane of the console's
//! wave, the inactive ones included, which is how the compiler expands
//! HLSL wave reductions and prefix sums (an identity put into the inactive
//! lanes with `v_cndmask`, then DPP, `v_permlanex16` and `v_readlane`
//! steps). A host lane that is elsewhere cannot run that code, so each
//! section is simulated on the console's lanes with symbolic values, and a
//! value it leaves is lowered by what it turned out to be, such as a lane
//! read or a reduction or prefix over the lanes' (masked) inputs. No
//! instruction sequence is matched. Any unmodelled step leaves the values
//! it writes unknown.

use std::collections::HashMap;

use crate::gfx10::{Dpp, Fields, NULL, Operand};
use crate::ir::{EXEC, Inst, Program, Reg, Value};

/// An associative operation and its identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    AddU,
    MulU,
    AddF,
    MulF,
    MinU,
    MaxU,
    MinI,
    MaxI,
    MinF,
    MaxF,
    Or,
    And,
    Xor,
    /// `v_add_f16`: on the low halves (see [`Sym::Half`]).
    AddH,
}

impl Op {
    fn of(name: &str) -> Option<Op> {
        Some(match name {
            // The low dwords of a 64-bit sum (the carry is not followed).
            "v_add_nc_u32" | "v_add_co_u32" => Op::AddU,
            "v_mul_lo_u32" => Op::MulU,
            "v_add_f32" => Op::AddF,
            "v_mul_f32" => Op::MulF,
            "v_min_u32" => Op::MinU,
            "v_max_u32" => Op::MaxU,
            "v_min_i32" => Op::MinI,
            "v_max_i32" => Op::MaxI,
            "v_min_f32" => Op::MinF,
            "v_max_f32" => Op::MaxF,
            "v_or_b32" => Op::Or,
            "v_and_b32" => Op::And,
            "v_xor_b32" => Op::Xor,
            _ => return None,
        })
    }

    fn salu_of(name: &str) -> Option<Op> {
        Some(match name {
            "s_add_u32" | "s_add_i32" => Op::AddU,
            "s_mul_i32" => Op::MulU,
            "s_min_u32" => Op::MinU,
            "s_max_u32" => Op::MaxU,
            "s_min_i32" => Op::MinI,
            "s_max_i32" => Op::MaxI,
            "s_or_b32" => Op::Or,
            "s_and_b32" => Op::And,
            "s_xor_b32" => Op::Xor,
            _ => return None,
        })
    }

    /// Whether `k` leaves the other operand unchanged.
    fn identity(self, k: u32) -> bool {
        match self {
            Op::AddU | Op::Or | Op::Xor | Op::MaxU => k == 0,
            Op::MulU => k == 1,
            Op::AddF => k == 0 || k == 0x8000_0000,
            Op::MulF => k == 0x3F80_0000,
            Op::MinU | Op::And => k == u32::MAX,
            Op::MinI => k == 0x7FFF_FFFF,
            Op::MaxI => k == 0x8000_0000,
            Op::MinF => k == 0x7F80_0000,
            Op::MaxF => k == 0xFF80_0000,
            Op::AddH => k & 0x7FFF == 0,
        }
    }

    /// Counting a lane twice changes the result.
    fn counts(self) -> bool {
        matches!(
            self,
            Op::AddU | Op::MulU | Op::AddF | Op::MulF | Op::Xor | Op::AddH
        )
    }
}

/// Active-lane contribution to a masked reduction or prefix term: a pre-section
/// value (VGPR or uniform SGPR) or a constant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RedSrc {
    Val(Value),
    Const(u32),
}

/// A lane's value inside a section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sym {
    Unknown,
    K(u32),
    /// A VGPR value from before the section and the source lane that held it.
    Lane(Value, u32),
    /// A uniform value from before the section.
    Uni(Value),
    /// `op` over `lanes` of `mask ? src : ident` (`op` none: one lane).
    Red {
        op: Option<Op>,
        src: RedSrc,
        mask: Value,
        ident: u32,
        lanes: u64,
    },
    /// A 16-bit operation's result: the low half is `op` over `lanes` of
    /// the low halves of `mask ? src : ident`; the high half is that of
    /// lane `hi`'s `mask ? src : ident` (16-bit results keep the
    /// register's high half).
    Half {
        op: Op,
        src: RedSrc,
        mask: Value,
        ident: u32,
        lanes: u64,
        hi: u32,
    },
    /// Low (`hi == false`) or high (`hi == true`) dword of the IEEE-754
    /// binary64 sum over `lanes` of `mask ? 1.0_f64 : 0.0_f64`.
    CountF64 {
        mask: Value,
        lanes: u64,
        hi: bool,
    },
}

/// What a value a section leaves holds in every lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shape {
    K(u32),
    Value(Value),
    /// A uniform SGPR value from before the section, equal in every lane.
    Uniform(Value),
    /// Every lane reads the same source lane's VGPR value.
    ReadLane(Value, u32),
    /// The lane's own `mask ? src : ident`.
    Masked(RedSrc, Value, u32),
    /// `op` over every lane.
    Active(Op, RedSrc, Value, u32),
    /// `op` over the lanes below (`inclusive`: and including) each lane.
    Prefix(Op, RedSrc, Value, u32, bool),
    /// [`Sym::Half`] over every lane: `op`, src, mask, identity, the lane
    /// giving the high half.
    Half(Op, RedSrc, Value, u32, u32),
    /// High dword of IEEE-754 binary64 `(double)popcount(mask)` across the
    /// whole wave (its low dword is always `0` for counts `0..=64`).
    CountF64Hi(Value),
}

/// The section starting at instruction `start` of a block: its restore
/// index and the shapes of the values it writes.
pub(crate) struct Section {
    pub end: usize,
    pub shapes: HashMap<Value, Shape>,
    /// Per-lane shapes `(v, lane)` for VGPR values whose lanes do not all agree (for example a
    /// wave64 reduction whose second half combines into lane 63 only, read by `v_readlane_b32`).
    pub lane_shapes: HashMap<(Value, u32), Shape>,
    /// The first step the simulation does not model, if any: why a value
    /// the section leaves may have no shape.
    pub why: Option<&'static str>,
}

/// A refusal of a value a section leaves: the first step not modelled.
macro_rules! unfollowed {
    ($what:literal) => {
        concat!("a whole-wave section step the simulation does not follow: ", $what)
    };
}
const EXEC_WRITE: &str = unfollowed!("an EXEC write that is no constant");
const SCALAR: &str = unfollowed!("a scalar ALU result");
const NOT_VALU: &str = unfollowed!("an instruction that is no VALU operation");
const READLANE: &str = unfollowed!("a v_readlane at a lane it does not know");
const VALU_SGPR: &str = unfollowed!("a VALU result in an SGPR");
const DPP_LANES_OFF: &str = unfollowed!("a DPP step with lanes off");
const DPP: &str = unfollowed!("a DPP control it does not model");
const MODIFIERS: &str = unfollowed!("an operand or result modifier");
const PERMLANE: &str = unfollowed!("a v_permlane with computed lane selects");
const VALU: &str = unfollowed!("a VALU operation it does not model");
/// Every step modelled, but the value is no single reduction or prefix.
pub(crate) const NO_SHAPE: &str = unfollowed!("a value that is no reduction or prefix");

/// Section lowering can replace register results, but cannot replay effects on
/// lanes the host is not executing. Admit register operations conservatively.
pub(super) fn register_only(inst: &Inst) -> bool {
    match &inst.fields {
        Fields::Valu(v) => v.dst.is_some(),
        Fields::Sop { .. } => {
            matches!(inst.name(), "s_mov_b32" | "s_mov_b64" | "s_and_b32" | "s_and_b64")
                || Op::salu_of(inst.name()).is_some()
                // A constant lane set for EXEC (`simulate` follows it); other `s_bfm`s and
                // `s_bitreplicate`s are data.
                || ((inst.name().starts_with("s_bfm_") || inst.name() == "s_bitreplicate_b64_b32")
                    && inst.write(Reg::S(EXEC)).is_some()
                    && exec_constant(inst).is_some())
        }
        _ => false,
    }
}

/// A scalar ALU step inside a section that only writes SGPRs (or SCC) and does
/// not touch EXEC: it runs once for the wave whatever the lanes, so it is
/// lowered as anywhere else. (`s_setreg` writes no register: still refused.)
pub(super) fn scalar_alone(inst: &Inst) -> bool {
    matches!(inst.fields, Fields::Sop { .. })
        && !register_only(inst)
        && !inst.writes.is_empty()
        && [EXEC, EXEC + 1]
            .iter()
            .all(|&r| inst.read(Reg::S(r)).is_none() && inst.write(Reg::S(r)).is_none())
}

/// Every whole-wave section of `block`, by start index.
/// Every whole-wave section of `block`, by start index, the rounding mode at
/// the block's entry taken to be round-to-nearest.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn sections(p: &Program, block: usize) -> HashMap<usize, Section> {
    sections_with_mode(p, block, Some(0))
}

/// Every whole-wave section of `block`, by start index, tracking the 16/64-bit
/// rounding mode starting from `entry_mode16` at the block entry, and the
/// constants proven to hold in every active lane before each section.
pub(crate) fn sections_with_mode(
    p: &Program,
    block: usize,
    entry_mode16: Option<u8>,
) -> HashMap<usize, Section> {
    let insts = &p.blocks[block].insts;
    let wave: u32 = if p.wave64 { 64 } else { 32 };
    let mut out = HashMap::new();
    // Constant values proven to hold in every currently active lane of `block`.
    // `(value, is_vgpr)`: VGPR constants are cleared on any EXEC widening.
    let mut consts: HashMap<Value, (u32, bool)> = HashMap::new();
    let mut mode16 = entry_mode16;
    let mut from = 0;
    while let Some((start, end, saved)) = next_section(insts, from) {
        for inst in &insts[from..start] {
            record_block_const(inst, &mut consts);
            mode16 = super::lower::round16_after(inst, mode16);
        }
        out.insert(start, simulate(&insts[start + 1..end], end, wave, saved, &consts, mode16));
        for inst in &insts[start..=end] {
            mode16 = super::lower::round16_after(inst, mode16);
        }
        // The section ran every lane: VGPR constants of the active ones no longer hold.
        consts.retain(|_, &mut (_, is_v)| !is_v);
        from = end + 1;
    }
    out
}

/// Whether any block has a whole-wave section, including one with unmodelled steps.
pub(super) fn has_sections(p: &Program) -> bool {
    p.blocks.iter().any(|b| next_section(&b.insts, 0).is_some())
}

/// Section boundaries without simulating their values, for selecting the control-flow path.
pub(crate) fn section_ranges(p: &Program, block: usize) -> impl Iterator<Item = std::ops::RangeInclusive<usize>> + '_ {
    let mut from = 0;
    std::iter::from_fn(move || {
        let (start, end, _) = next_section(&p.blocks[block].insts, from)?;
        from = end + 1;
        Some(start..=end)
    })
}

/// The next save and restore indices and the saved EXEC value.
fn next_section(insts: &[Inst], from: usize) -> Option<(usize, usize, Value)> {
    for (i, inst) in insts.iter().enumerate().skip(from) {
        // EXEC becomes every lane: `s_or_saveexec -1` or `s_nand_saveexec 0`.
        let all = match inst.name() {
            "s_or_saveexec_b64" | "s_or_saveexec_b32" => Some(Operand::Const(193)),
            "s_nand_saveexec_b64" | "s_nand_saveexec_b32" => Some(Operand::Const(128)),
            _ => None,
        };
        let start = all.is_some_and(
            |k| matches!(&inst.fields, Fields::Sop { src, .. } if src.first() == Some(&k)),
        );
        let saved = match &inst.fields {
            Fields::Sop {
                dst: Some(Operand::Scalar { code, .. }),
                ..
            } if start => inst.write(Reg::S(*code)),
            _ => None,
        };
        let Some(saved) = saved else {
            continue;
        };
        let end = (i + 1..insts.len()).find(|&j| {
            insts[j].write(Reg::S(EXEC)).is_some()
                && insts[j].read(Reg::S(saved_code(inst))) == Some(saved)
        })?;
        return Some((i, end, saved));
    }
    None
}

fn record_block_const(inst: &Inst, consts: &mut HashMap<Value, (u32, bool)>) {
    let name = inst.name();
    if inst.write(Reg::S(EXEC)).is_some() || inst.write(Reg::S(EXEC + 1)).is_some() {
        let narrowing = matches!(
            name,
            "s_and_saveexec_b64" | "s_and_saveexec_b32" | "s_and_b64" | "s_and_b32"
        ) || name.starts_with("v_cmpx_");
        if !narrowing {
            consts.retain(|_, &mut (_, is_v)| !is_v);
        }
        return;
    }
    match &inst.fields {
        Fields::Valu(v)
            if name == "v_mov_b32"
                && v.abs == 0
                && v.neg == 0
                && !v.clamp
                && v.omod == 0
                && v.sdwa.is_none()
                && v.dpp.is_none() =>
        {
            if let (Some(Operand::Vector { reg, .. }), Some(src)) = (v.dst, v.src.first())
                && let Some(k) = const_u32(src)
                && let Some(w) = inst.write(Reg::V(reg))
            {
                consts.insert(w, (k, true));
            }
        }
        Fields::Sop {
            dst: Some(Operand::Scalar { code, .. }),
            src,
            ..
        } if name == "s_mov_b32" => {
            if let Some(src) = src.first()
                && let Some(k) = const_u32(src)
                && let Some(w) = inst.write(Reg::S(*code))
            {
                consts.insert(w, (k, false));
            }
        }
        _ => {}
    }
}

fn const_u32(op: &Operand) -> Option<u32> {
    match *op {
        Operand::Scalar { code: NULL, .. } => Some(0),
        Operand::Const(c) => crate::resource::inline(c),
        Operand::Literal(x) => Some(x),
        _ => None,
    }
}

fn saved_code(inst: &Inst) -> u8 {
    match &inst.fields {
        Fields::Sop {
            dst: Some(Operand::Scalar { code, .. }),
            ..
        } => *code,
        _ => NULL,
    }
}

/// The lane `l` reads with DPP, whether it reads 0 instead, and whether it
/// writes; `None` for patterns not modelled.
fn dpp_lane(d: Dpp, l: u32) -> Option<(u32, bool, bool)> {
    match d {
        Dpp::Lanes { sel, .. } => Some(((l & !7) | (sel >> (3 * (l & 7)) & 7), false, true)),
        Dpp::Row {
            ctrl,
            row_mask,
            bank_mask,
            bound_ctrl,
            ..
        } => {
            let (row, pos, n) = (l & !15, l & 15, u32::from(ctrl & 15));
            let enabled = row_mask >> (l >> 4 & 3) & 1 != 0 && bank_mask >> (l >> 2 & 3) & 1 != 0;
            let (src, inside) = match ctrl {
                0..=0xFF => ((l & !3) | (u32::from(ctrl) >> (2 * (l & 3)) & 3), true),
                0x101..=0x10F => (l + n, pos + n < 16),
                0x111..=0x11F => (l.wrapping_sub(n), pos >= n),
                0x121..=0x12F => (row | (pos.wrapping_sub(n) & 15), true),
                0x140 => (l ^ 15, true),
                0x141 => (l ^ 7, true),
                0x150..=0x15F => (row | n, true),
                0x160..=0x16F => (l ^ n, true),
                _ => return None,
            };
            match (inside, bound_ctrl) {
                (true, _) => Some((src, false, enabled)),
                (false, true) => Some((l, true, enabled)),
                (false, false) => Some((l, false, false)),
            }
        }
    }
}

fn combine(op: Op, a: Sym, b: Sym) -> Sym {
    match (a, b) {
        (Sym::K(k), x) | (x, Sym::K(k)) if op.identity(k) => x,
        (
            Sym::Red {
                op: oa,
                src,
                mask,
                ident,
                lanes: la,
            },
            Sym::Red {
                op: ob,
                src: sb,
                mask: mb,
                ident: ib,
                lanes: lb,
            },
        ) if (src, mask, ident) == (sb, mb, ib)
            && op.identity(ident)
            && oa.is_none_or(|o| o == op)
            && ob.is_none_or(|o| o == op)
            && (!op.counts() || la & lb == 0) =>
        {
            Sym::Red {
                op: Some(op),
                src,
                mask,
                ident,
                lanes: la | lb,
            }
        }
        _ => Sym::Unknown,
    }
}

/// A lane of 16-bit `op` on the low halves of `a` and `b`, the high half
/// kept from the destination's `old` value.
fn half(op: Op, a: Sym, b: Option<Sym>, old: Sym) -> Sym {
    // A low half: the identity, or `op` over lanes of one masked source.
    let low = |s: Sym| match s {
        Sym::K(k) if op.identity(k) => Some(None),
        Sym::Red {
            op: None,
            src,
            mask,
            ident,
            lanes,
        } if op.identity(ident) => Some(Some((src, mask, ident, lanes))),
        Sym::Half {
            op: o,
            src,
            mask,
            ident,
            lanes,
            ..
        } if o == op => Some(Some((src, mask, ident, lanes))),
        _ => None,
    };
    let (src, mask, ident, hi) = match old {
        Sym::Red {
            op: None,
            src,
            mask,
            ident,
            lanes,
        } if lanes.is_power_of_two() => (src, mask, ident, lanes.trailing_zeros()),
        Sym::Half {
            src,
            mask,
            ident,
            hi,
            ..
        } => (src, mask, ident, hi),
        _ => return Sym::Unknown,
    };
    let (Some(x), Some(y)) = (low(a), b.and_then(low)) else {
        return Sym::Unknown;
    };
    let mut lanes = 0;
    for (s, m, i, l) in [x, y].into_iter().flatten() {
        if (s, m, i) != (src, mask, ident) || lanes & l != 0 {
            return Sym::Unknown;
        }
        lanes |= l;
    }
    if lanes == 0 {
        return Sym::Unknown;
    }
    Sym::Half {
        op,
        src,
        mask,
        ident,
        lanes,
        hi,
    }
}

/// `(lo, hi)` as a binary64 count of a mask's lanes: `Some(None)` for 0.0,
/// `Some(Some((mask, lanes)))` for the count over `lanes`, `None` otherwise.
/// One lane's term is `mask ? 1.0 : 0.0`, its dwords selected from constants
/// (`consts`: values proven to hold in every active lane before the section).
fn as_count_f64(
    lo: Sym,
    hi: Sym,
    consts: &HashMap<Value, (u32, bool)>,
) -> Option<Option<(Value, u64)>> {
    let holds = |src: RedSrc, k: u32| match src {
        RedSrc::Const(c) => c == k,
        RedSrc::Val(v) => consts.get(&v).map(|&(c, _)| c) == Some(k),
    };
    match (lo, hi) {
        (Sym::K(0), Sym::K(0)) => Some(None),
        (
            Sym::CountF64 {
                mask: m1,
                lanes: l1,
                hi: false,
            },
            Sym::CountF64 {
                mask: m2,
                lanes: l2,
                hi: true,
            },
        ) if (m1, l1) == (m2, l2) => Some(Some((m1, l1))),
        (
            lo,
            Sym::Red {
                op: None,
                src: hi_src,
                mask: m,
                ident: 0,
                lanes,
            },
        ) if holds(hi_src, 0x3FF0_0000) => match lo {
            Sym::K(0) => Some(Some((m, lanes))),
            Sym::Red {
                op: None,
                src: lo_src,
                mask: m_lo,
                ident: 0,
                lanes: l_lo,
            } if (m_lo, l_lo) == (m, lanes) && holds(lo_src, 0) => Some(Some((m, lanes))),
            _ => None,
        },
        _ => None,
    }
}

fn combine_count_f64(
    a: (Sym, Sym),
    b: (Sym, Sym),
    consts: &HashMap<Value, (u32, bool)>,
) -> (Sym, Sym) {
    match (as_count_f64(a.0, a.1, consts), as_count_f64(b.0, b.1, consts)) {
        (Some(None), Some(None)) => (Sym::K(0), Sym::K(0)),
        (Some(None), Some(Some((mask, lanes)))) | (Some(Some((mask, lanes))), Some(None)) => (
            Sym::CountF64 {
                mask,
                lanes,
                hi: false,
            },
            Sym::CountF64 {
                mask,
                lanes,
                hi: true,
            },
        ),
        (Some(Some((m1, l1))), Some(Some((m2, l2)))) if m1 == m2 && l1 & l2 == 0 => {
            let lanes = l1 | l2;
            (
                Sym::CountF64 {
                    mask: m1,
                    lanes,
                    hi: false,
                },
                Sym::CountF64 {
                    mask: m1,
                    lanes,
                    hi: true,
                },
            )
        }
        _ => (Sym::Unknown, Sym::Unknown),
    }
}

#[cfg(test)]
std::thread_local! {
    pub(super) static SIMULATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn simulate(
    insts: &[Inst],
    end: usize,
    wave: u32,
    saved: Value,
    consts: &HashMap<Value, (u32, bool)>,
    mut mode16: Option<u8>,
) -> Section {
    #[cfg(test)]
    SIMULATIONS.set(SIMULATIONS.get() + 1);
    let mut why = None;
    let all = if wave == 64 {
        u64::MAX
    } else {
        u64::from(u32::MAX)
    };
    let mut exec = all;
    let mut vec: HashMap<Value, Vec<Sym>> = HashMap::new();
    let mut uni: HashMap<Value, Sym> = HashMap::new();
    // Masks the section derives from the saved EXEC (`s_and` with it).
    let mut masked = vec![saved];
    for inst in insts {
        let name = inst.name();
        mode16 = super::lower::round16_after(inst, mode16);
        if inst.write(Reg::S(EXEC)).is_some() {
            // Constant lane sets (prefix sums); anything else ends what
            // the simulation can follow.
            let Some(k) = exec_constant_or_uni(inst, &uni) else {
                let (shapes, lane_shapes) = shapes(vec, uni, wave);
                return Section { end, shapes, lane_shapes, why: why.or(Some(EXEC_WRITE)) };
            };
            exec = (if matches!(name, "s_mov_b64" | "s_bfm_b64" | "s_bitreplicate_b64_b32") {
                k
            } else {
                (exec & !0xFFFF_FFFF) | (k & 0xFFFF_FFFF)
            }) & all;
            continue;
        }
        if inst.write(Reg::S(EXEC + 1)).is_some() {
            let Some(k) = exec_constant_or_uni(inst, &uni) else {
                let (shapes, lane_shapes) = shapes(vec, uni, wave);
                return Section { end, shapes, lane_shapes, why: why.or(Some(EXEC_WRITE)) };
            };
            exec = ((exec & 0xFFFF_FFFF) | ((k & 0xFFFF_FFFF) << 32)) & all;
            continue;
        }
        if let Fields::Sop { dst, src, .. } = &inst.fields {
            // A reduction or prefix can load its inactive-lane identity or a constant lane-select
            // mask into SGPRs (`s_mov_b32` / `s_mov_b64`).
            if (name == "s_mov_b32" || name == "s_mov_b64")
                && let Some(k) = constant_or_uni(inst, &uni)
            {
                if name == "s_mov_b32"
                    && let [(Reg::S(_), dst)] = inst.writes.as_slice()
                {
                    uni.insert(*dst, Sym::K(k as u32));
                    continue;
                }
                if name == "s_mov_b64"
                    && let [(Reg::S(_), lo), (Reg::S(_), hi)] = inst.writes.as_slice()
                {
                    uni.insert(*lo, Sym::K(k as u32));
                    uni.insert(*hi, Sym::K((k >> 32) as u32));
                    continue;
                }
            }
            // A copy of an SGPR keeps what it holds (an identity or lane mask loaded
            // before the section, a value read across lanes).
            if name == "s_mov_b32"
                && let (Some(Operand::Scalar { code: dcode, .. }), Some(op)) = (dst, src.first())
                && let Some(w) = inst.write(Reg::S(*dcode))
            {
                let s = match *op {
                    Operand::Scalar { code: scode, .. } if scode != NULL => inst
                        .read(Reg::S(scode))
                        .map_or(Sym::Unknown, |x| uni.get(&x).copied().unwrap_or(Sym::Uni(x))),
                    _ => const_u32(op).map_or(Sym::Unknown, Sym::K),
                };
                uni.insert(w, s);
                continue;
            } else if name == "s_mov_b64"
                && let (
                    Some(Operand::Scalar { code: dcode, .. }),
                    Some(Operand::Scalar { code: scode, .. }),
                ) = (dst, src.first())
                && *scode != NULL
            {
                for off in 0..2u8 {
                    if let Some(w) = inst.write(Reg::S(dcode + off)) {
                        let s = inst
                            .read(Reg::S(scode + off))
                            .map_or(Sym::Unknown, |x| uni.get(&x).copied().unwrap_or(Sym::Uni(x)));
                        uni.insert(w, s);
                    }
                }
                continue;
            }
            if name.starts_with("s_and_b")
                && src.iter().any(|o| matches!(*o, Operand::Scalar { code, .. } if inst.read(Reg::S(code)).is_some_and(|v| masked.contains(&v))))
                && let Some(&(_, w)) = inst.writes.iter().find(|w| matches!(w.0, Reg::S(_)))
            {
                masked.push(w);
            } else if let Some(op) = Op::salu_of(name) {
                let sym_of = |o: &Operand| match *o {
                    Operand::Scalar { code, .. } if code != NULL => {
                        inst.read(Reg::S(code)).and_then(|x| uni.get(&x).copied())
                    }
                    Operand::Const(c) => crate::resource::inline(c).map(Sym::K),
                    Operand::Literal(x) => Some(Sym::K(x)),
                    _ => None,
                };
                let combined = match (src.first().and_then(sym_of), src.get(1).and_then(sym_of)) {
                    (Some(a), Some(b)) => combine(op, a, b),
                    _ => Sym::Unknown,
                };
                if combined != Sym::Unknown
                    && let Some(&(_, w)) = inst.writes.iter().find(|w| matches!(w.0, Reg::S(_)))
                {
                    uni.insert(w, combined);
                } else {
                    why.get_or_insert(SCALAR);
                }
            } else {
                why.get_or_insert(SCALAR);
            }
            for &(_, w) in &inst.writes {
                uni.entry(w).or_insert(Sym::Unknown);
            }
            continue;
        }
        let Fields::Valu(v) = &inst.fields else {
            why.get_or_insert(NOT_VALU);
            for &(_, w) in &inst.writes {
                vec.insert(w, vec![Sym::Unknown; wave as usize]);
            }
            continue;
        };
        let f16_inline = name == "v_add_f16";
        let lanes = |op: &Operand,
                     vec: &HashMap<Value, Vec<Sym>>,
                     uni: &HashMap<Value, Sym>|
         -> Vec<Sym> {
            let one = |s: Sym| vec![s; wave as usize];
            match *op {
                Operand::Vector { reg, .. } => match inst.read(Reg::V(reg)) {
                    Some(x) => vec
                        .get(&x)
                        .cloned()
                        .unwrap_or_else(|| (0..wave).map(|l| Sym::Lane(x, l)).collect()),
                    None => one(Sym::Unknown),
                },
                Operand::Scalar { code, .. } if code != NULL => match inst.read(Reg::S(code)) {
                    Some(x) => one(uni.get(&x).copied().unwrap_or(Sym::Uni(x))),
                    None => one(Sym::Unknown),
                },
                Operand::Const(c @ 240..=248) if f16_inline => {
                    let h = [
                        0x3800, 0xB800, 0x3C00, 0xBC00, 0x4000, 0xC000, 0x4400, 0xC400, 0x3118,
                    ][usize::from(c - 240)];
                    one(Sym::K(h))
                }
                Operand::Const(c) => one(crate::resource::inline(c).map_or(Sym::Unknown, Sym::K)),
                Operand::Literal(x) => one(Sym::K(x)),
                _ => one(Sym::Unknown),
            }
        };
        let modifiers = v.abs != 0 || v.neg != 0 || v.clamp || v.omod != 0 || v.sdwa.is_some();
        if name == "v_readfirstlane_b32" {
            let (Some(Operand::Scalar { code, .. }), Some(src)) = (v.dst, v.src.first()) else {
                continue;
            };
            let x = lanes(src, &vec, &uni);
            if let Some(w) = inst.write(Reg::S(code)) {
                let s = (exec != 0).then(|| x[exec.trailing_zeros() as usize]);
                if s.is_none() {
                    why.get_or_insert(READLANE);
                }
                uni.insert(w, s.unwrap_or(Sym::Unknown));
            }
            continue;
        }
        if name == "v_add_f64" {
            if let Some(Operand::Vector { reg: dreg, .. }) = v.dst {
                let lanes_pair = |op: &Operand| -> (Vec<Sym>, Vec<Sym>) {
                    let one = |s: Sym| vec![s; wave as usize];
                    match *op {
                        Operand::Vector { reg, .. } => (
                            lanes(&Operand::Vector { reg, dwords: 1 }, &vec, &uni),
                            lanes(&Operand::Vector { reg: reg + 1, dwords: 1 }, &vec, &uni),
                        ),
                        Operand::Scalar { code, .. } if code != NULL => (
                            lanes(&Operand::Scalar { code, dwords: 1 }, &vec, &uni),
                            lanes(&Operand::Scalar { code: code + 1, dwords: 1 }, &vec, &uni),
                        ),
                        Operand::Const(128) => (one(Sym::K(0)), one(Sym::K(0))),
                        Operand::Literal(x) => (one(Sym::K(0)), one(Sym::K(x))),
                        _ => (one(Sym::Unknown), one(Sym::Unknown)),
                    }
                };
                let (old_lo, old_hi) = lanes_pair(&Operand::Vector {
                    reg: dreg,
                    dwords: 2,
                });
                let (res_lo, res_hi): (Vec<Sym>, Vec<Sym>) = if modifiers
                    || v.dpp.is_some()
                    || mode16 != Some(0)
                {
                    (
                        vec![Sym::Unknown; wave as usize],
                        vec![Sym::Unknown; wave as usize],
                    )
                } else if let (Some(op0), Some(op1)) = (v.src.first(), v.src.get(1)) {
                    let (a_lo, a_hi) = lanes_pair(op0);
                    let (b_lo, b_hi) = lanes_pair(op1);
                    (0..wave as usize)
                        .map(|l| combine_count_f64((a_lo[l], a_hi[l]), (b_lo[l], b_hi[l]), consts))
                        .unzip()
                } else {
                    (
                        vec![Sym::Unknown; wave as usize],
                        vec![Sym::Unknown; wave as usize],
                    )
                };
                if let Some(dst_lo) = inst.write(Reg::V(dreg)) {
                    let merged = (0..wave as usize)
                        .map(|l| if exec >> l & 1 != 0 { res_lo[l] } else { old_lo[l] })
                        .collect();
                    vec.insert(dst_lo, merged);
                }
                if let Some(dst_hi) = inst.write(Reg::V(dreg + 1)) {
                    let merged = (0..wave as usize)
                        .map(|l| if exec >> l & 1 != 0 { res_hi[l] } else { old_hi[l] })
                        .collect();
                    vec.insert(dst_hi, merged);
                }
            }
            continue;
        }
        if name == "v_readlane_b32" {
            let (Some(Operand::Scalar { code, .. }), Some(src), Some(lane)) =
                (v.dst, v.src.first(), v.src.get(1))
            else {
                continue;
            };
            let l = match *lane {
                Operand::Const(c) => crate::resource::inline(c),
                Operand::Literal(x) => Some(x),
                _ => None,
            };
            let x = lanes(src, &vec, &uni);
            if let Some(w) = inst.write(Reg::S(code)) {
                let s = l.and_then(|l| x.get(l as usize).copied());
                if s.is_none() {
                    why.get_or_insert(READLANE);
                }
                uni.insert(w, s.unwrap_or(Sym::Unknown));
            }
            continue;
        }
        let Some(Operand::Vector { reg: dreg, .. }) = v.dst else {
            why.get_or_insert(VALU_SGPR);
            for &(_, w) in &inst.writes {
                uni.insert(w, Sym::Unknown);
            }
            continue;
        };
        let Some(dst) = inst.write(Reg::V(dreg)) else {
            continue;
        };
        let old = lanes(
            &Operand::Vector {
                reg: dreg,
                dwords: 1,
            },
            &vec,
            &uni,
        );
        // src0 as each lane fetches it (DPP), with the lanes that write.
        let src0 = v.src.first().map(|o| lanes(o, &vec, &uni));
        let mut writes = exec;
        let fetched: Option<Vec<Sym>> = match (v.dpp, &src0) {
            (Some(d), Some(s)) => {
                if exec != all {
                    why.get_or_insert(DPP_LANES_OFF);
                    vec.insert(dst, vec![Sym::Unknown; wave as usize]);
                    continue;
                }
                let mut f = Vec::with_capacity(wave as usize);
                let mut ok = true;
                for l in 0..wave {
                    match dpp_lane(d, l) {
                        Some((src, zero, on)) if src < wave => {
                            f.push(if zero { Sym::K(0) } else { s[src as usize] });
                            if !on {
                                writes &= !(1u64 << l);
                            }
                        }
                        _ => ok = false,
                    }
                }
                if !ok {
                    why.get_or_insert(DPP);
                }
                ok.then_some(f)
            }
            (None, Some(s)) => Some(s.clone()),
            _ => None,
        };
        let src = |k: usize| v.src.get(k).map(|o| lanes(o, &vec, &uni));
        let result: Vec<Sym> = match (name, fetched) {
            _ if modifiers => {
                why.get_or_insert(MODIFIERS);
                vec![Sym::Unknown; wave as usize]
            }
            ("v_mov_b32", Some(a)) => a,
            ("v_bfrev_b32", Some(a)) => a
                .into_iter()
                .map(|s| match s {
                    Sym::K(k) => Sym::K(k.reverse_bits()),
                    _ => Sym::Unknown,
                })
                .collect(),
            ("v_cndmask_b32", Some(a)) => {
                let b = src(1).unwrap_or_default();
                if let Some(kmask) = v
                    .src
                    .get(2)
                    .and_then(|op| const_lane_mask(op, inst, &uni, wave))
                {
                    a.into_iter()
                        .enumerate()
                        .map(|(l, a)| {
                            if kmask >> l & 1 != 0 {
                                b.get(l).copied().unwrap_or(Sym::Unknown)
                            } else {
                                a
                            }
                        })
                        .collect()
                } else {
                    let mask = match v.src.get(2) {
                        Some(&Operand::Scalar { code, .. }) => inst.read(Reg::S(code)),
                        _ => None,
                    };
                    a.into_iter()
                        .enumerate()
                        .map(|(l, a)| match (a, b.get(l).copied(), mask) {
                            // This reduction term uses the same lane for the value and mask, or a
                            // uniform/constant active-lane contribution (`WavePrefixSum(1)`, etc.).
                            (Sym::K(ident), Some(Sym::Lane(x, source)), Some(m))
                                if source as usize == l && masked.contains(&m) =>
                            {
                                Sym::Red {
                                    op: None,
                                    src: RedSrc::Val(x),
                                    mask: m,
                                    ident,
                                    lanes: 1 << l,
                                }
                            }
                            (Sym::K(ident), Some(Sym::Uni(x)), Some(m))
                                if masked.contains(&m) =>
                            {
                                Sym::Red {
                                    op: None,
                                    src: RedSrc::Val(x),
                                    mask: m,
                                    ident,
                                    lanes: 1 << l,
                                }
                            }
                            (Sym::K(ident), Some(Sym::K(val)), Some(m))
                                if masked.contains(&m) =>
                            {
                                Sym::Red {
                                    op: None,
                                    src: RedSrc::Const(val),
                                    mask: m,
                                    ident,
                                    lanes: 1 << l,
                                }
                            }
                            (
                                Sym::K(ident),
                                Some(Sym::Red {
                                    op: None,
                                    src,
                                    mask: m0,
                                    ident: id0,
                                    lanes,
                                }),
                                Some(m),
                            ) if m0 == m && id0 == ident && lanes == 1 << l => Sym::Red {
                                op: None,
                                src,
                                mask: m,
                                ident,
                                lanes,
                            },
                            _ => Sym::Unknown,
                        })
                        .collect()
                }
            }
            ("v_permlane16_b32" | "v_permlanex16_b32", Some(a)) => {
                // Lanes of each row read their own (`v_permlane16`) or the other
                // (`v_permlanex16`) row of their half; lane i's pick is nibble i
                // of {src2, src1}.
                let cross = inst.name() == "v_permlanex16_b32";
                let sel = |k: usize| match v.src.get(k) {
                    Some(&Operand::Const(c)) => crate::resource::inline(c),
                    Some(&Operand::Literal(x)) => Some(x),
                    Some(&Operand::Scalar { code, .. }) if code != NULL => {
                        match uni.get(&inst.read(Reg::S(code))?) {
                            Some(&Sym::K(x)) => Some(x),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                match (sel(1), sel(2)) {
                    (Some(s1), Some(s2)) => {
                        let s = u64::from(s1) | u64::from(s2) << 32;
                        (0..wave)
                            .map(|l| {
                                let row = if cross { (l & !15) ^ 16 } else { l & !15 };
                                let pick = (s >> (4 * (l & 15)) & 15) as u32;
                                a[(row | pick) as usize]
                            })
                            .collect()
                    }
                    _ => {
                        why.get_or_insert(PERMLANE);
                        vec![Sym::Unknown; wave as usize]
                    }
                }
            }
            ("v_writelane_b32", Some(a)) => {
                writes = all;
                let lane = match v.src.get(1) {
                    Some(&Operand::Const(c)) => crate::resource::inline(c),
                    Some(&Operand::Literal(x)) => Some(x),
                    Some(&Operand::Scalar { code, .. }) if code != NULL => {
                        inst.read(Reg::S(code)).and_then(|v| match uni.get(&v) {
                            Some(&Sym::K(k)) => Some(k),
                            _ => None,
                        })
                    }
                    _ => None,
                };
                match lane.filter(|&l| l < wave) {
                    Some(target) => (0..wave as usize)
                        .map(|l| if l == target as usize { a[l] } else { old[l] })
                        .collect(),
                    None => {
                        why.get_or_insert(VALU);
                        vec![Sym::Unknown; wave as usize]
                    }
                }
            }
            ("v_sub_nc_u32" | "v_sub_co_u32" | "v_subrev_nc_u32" | "v_subrev_co_u32", Some(a)) => {
                // A prefix sum less the lane's own term: the exclusive one.
                let b = src(1).unwrap_or_default();
                let rev = name.starts_with("v_subrev_");
                (0..wave as usize)
                    .map(|l| {
                        let (lhs, rhs) = if rev {
                            (b.get(l).copied(), Some(a[l]))
                        } else {
                            (Some(a[l]), b.get(l).copied())
                        };
                        match (lhs, rhs) {
                            (
                                Some(Sym::Red {
                                    op: None | Some(Op::AddU),
                                    src,
                                    mask,
                                    ident: 0,
                                    lanes,
                                }),
                                Some(Sym::Red {
                                    op: None | Some(Op::AddU),
                                    src: s2,
                                    mask: m2,
                                    ident: 0,
                                    lanes: l2,
                                }),
                            ) if (src, mask) == (s2, m2) && lanes & l2 == l2 => {
                                let rest = lanes & !l2;
                                if rest == 0 {
                                    Sym::K(0)
                                } else {
                                    Sym::Red {
                                        op: Some(Op::AddU),
                                        src,
                                        mask,
                                        ident: 0,
                                        lanes: rest,
                                    }
                                }
                            }
                            _ => Sym::Unknown,
                        }
                    })
                    .collect()
            }
            ("v_add_f16", Some(a)) if v.opsel == 0 => {
                let b = src(1).unwrap_or_default();
                (0..wave as usize)
                    .map(|l| half(Op::AddH, a[l], b.get(l).copied(), old[l]))
                    .collect()
            }
            (n, Some(a)) => match (Op::of(n), src(1)) {
                (Some(op), Some(b)) => (0..wave as usize)
                    .map(|l| combine(op, a[l], b[l]))
                    .collect(),
                _ => {
                    why.get_or_insert(VALU);
                    vec![Sym::Unknown; wave as usize]
                }
            },
            _ => {
                why.get_or_insert(VALU);
                vec![Sym::Unknown; wave as usize]
            }
        };
        let merged = (0..wave as usize)
            .map(|l| {
                if writes >> l & 1 != 0 {
                    result[l]
                } else {
                    old[l]
                }
            })
            .collect();
        vec.insert(dst, merged);
        for &(_, w) in &inst.writes {
            if w != dst {
                vec.entry(w)
                    .or_insert_with(|| vec![Sym::Unknown; wave as usize]);
            }
        }
        for &(r, w) in &inst.writes {
            if matches!(r, Reg::S(_)) {
                uni.insert(w, Sym::Unknown);
            }
        }
    }
    let (shapes, lane_shapes) = shapes(vec, uni, wave);
    Section { end, shapes, lane_shapes, why }
}

/// The constant lane set an EXEC write gives: a constant `s_mov`, an `s_bfm` of two constant
/// counts (`((1 << S0) - 1) << S1`, RDNA2 ISA SOP2 opcodes 36 and 37, with counts of five and six
/// bits), or an `s_bitreplicate_b64_b32` of a constant (bit `i` to bits `2i` and `2i + 1`, SOP1
/// opcode 59). A wave32 prefix sum selects its upper sixteen lanes with `s_bfm_b32 exec_lo, 16,
/// 16`; a wave64 one the upper row of each half with `s_bitreplicate_b64_b32 exec, 0xff00ff00`,
/// then the upper half with `s_bfm_b64 exec, 32, 32`.
fn exec_constant(inst: &Inst) -> Option<u64> {
    let name = inst.name();
    if name.starts_with("s_mov_b") {
        return constant(inst);
    }
    if name == "s_bitreplicate_b64_b32" {
        let Fields::Sop { src, .. } = &inst.fields else {
            return None;
        };
        let x = match *src.first()? {
            Operand::Const(c @ 128..=208) => crate::resource::inline(c)?,
            Operand::Literal(x) => x,
            _ => return None,
        };
        return Some((0..32).filter(|i| x >> i & 1 != 0).fold(0, |m, i| m | 3 << (2 * i)));
    }
    let bits = match name {
        "s_bfm_b32" => 31,
        "s_bfm_b64" => 63,
        _ => return None,
    };
    let Fields::Sop { src, .. } = &inst.fields else {
        return None;
    };
    let count = |o: Option<&Operand>| match *o? {
        Operand::Const(c @ 128..=208) => crate::resource::inline(c).map(|x| u64::from(x) & bits),
        Operand::Literal(x) => Some(u64::from(x) & bits),
        _ => None,
    };
    let (width, offset) = (count(src.first())?, count(src.get(1))?);
    let mask = if bits == 31 { u64::from(u32::MAX) } else { u64::MAX };
    Some((((1u64 << width) - 1) << offset) & mask)
}

fn exec_constant_or_uni(inst: &Inst, uni: &HashMap<Value, Sym>) -> Option<u64> {
    if let Some(k) = exec_constant(inst) {
        return Some(k);
    }
    constant_or_uni(inst, uni)
}

fn constant_or_uni(inst: &Inst, uni: &HashMap<Value, Sym>) -> Option<u64> {
    if let Some(k) = constant(inst) {
        return Some(k);
    }
    let Fields::Sop { src, .. } = &inst.fields else {
        return None;
    };
    let Operand::Scalar { code, .. } = *src.first()? else {
        return None;
    };
    if code == NULL {
        return Some(0);
    }
    if inst.name() == "s_mov_b32" {
        let lo = inst.read(Reg::S(code))?;
        match uni.get(&lo)? {
            &Sym::K(kl) => Some(u64::from(kl)),
            _ => None,
        }
    } else if inst.name() == "s_mov_b64" {
        let (lo, hi) = (inst.read(Reg::S(code))?, inst.read(Reg::S(code + 1))?);
        match (uni.get(&lo)?, uni.get(&hi)?) {
            (&Sym::K(kl), &Sym::K(kh)) => Some(u64::from(kl) | (u64::from(kh) << 32)),
            _ => None,
        }
    } else {
        None
    }
}

fn const_lane_mask(
    op: &Operand,
    inst: &Inst,
    uni: &HashMap<Value, Sym>,
    wave: u32,
) -> Option<u64> {
    match *op {
        Operand::Scalar { code: NULL, .. } | Operand::Const(NULL) => Some(0),
        Operand::Const(c @ 128..=208) => {
            let x = crate::resource::inline(c)?;
            Some(i64::from(x as i32) as u64)
        }
        Operand::Literal(x) => Some(u64::from(x)),
        Operand::Scalar { code, .. } => {
            if wave == 64 {
                let (lo, hi) = (inst.read(Reg::S(code))?, inst.read(Reg::S(code + 1))?);
                match (uni.get(&lo)?, uni.get(&hi)?) {
                    (&Sym::K(kl), &Sym::K(kh)) => Some(u64::from(kl) | (u64::from(kh) << 32)),
                    _ => None,
                }
            } else {
                let lo = inst.read(Reg::S(code))?;
                match uni.get(&lo)? {
                    &Sym::K(kl) => Some(u64::from(kl)),
                    _ => None,
                }
            }
        }
        _ => None,
    }
}

fn constant(inst: &Inst) -> Option<u64> {
    let Fields::Sop { src, .. } = &inst.fields else {
        return None;
    };
    let wide = inst.name() == "s_mov_b64";
    match *src.first()? {
        Operand::Scalar { code: NULL, .. } => Some(0),
        Operand::Const(c @ 128..=208) => {
            let x = crate::resource::inline(c)?;
            Some(if wide {
                i64::from(x as i32) as u64
            } else {
                u64::from(x)
            })
        }
        Operand::Const(c) if !wide => crate::resource::inline(c).map(u64::from),
        Operand::Literal(x) => Some(u64::from(x)),
        _ => None,
    }
}

/// The shape of each value where every lane agrees on one, plus per-lane
/// uniform shapes `(v, lane)` for VGPR values where only specific lanes hold
/// the finished reduction.
fn shapes(
    vec: HashMap<Value, Vec<Sym>>,
    uni: HashMap<Value, Sym>,
    wave: u32,
) -> (HashMap<Value, Shape>, HashMap<(Value, u32), Shape>) {
    let all = if wave == 64 {
        u64::MAX
    } else {
        u64::from(u32::MAX)
    };
    let mut out = HashMap::new();
    let mut lane_out = HashMap::new();
    for (v, s) in uni {
        if let Some(sh) = uniform_shape(s, all) {
            out.insert(v, sh);
        }
    }
    for (v, lanes) in vec {
        if let Some(sh) = per_lane(&lanes, all) {
            if matches!(sh, Shape::Prefix(..)) {
                for (l, &s) in lanes.iter().enumerate() {
                    if let Some(lsh) = uniform_shape(s, all) {
                        lane_out.insert((v, l as u32), lsh);
                    }
                }
            }
            out.insert(v, sh);
        } else {
            for (l, &s) in lanes.iter().enumerate() {
                if let Some(sh) = uniform_shape(s, all) {
                    lane_out.insert((v, l as u32), sh);
                }
            }
        }
    }
    (out, lane_out)
}

fn uniform_shape(s: Sym, all: u64) -> Option<Shape> {
    match s {
        Sym::K(k) => Some(Shape::K(k)),
        Sym::Uni(x) => Some(Shape::Uniform(x)),
        Sym::Lane(x, source) => Some(Shape::ReadLane(x, source)),
        Sym::Red {
            op: Some(op),
            src,
            mask,
            ident,
            lanes,
        } if lanes == all => Some(Shape::Active(op, src, mask, ident)),
        Sym::Half {
            op,
            src,
            mask,
            ident,
            lanes,
            hi,
        } if lanes == all => Some(Shape::Half(op, src, mask, ident, hi)),
        Sym::CountF64 {
            lanes, hi: false, ..
        } if lanes == all => Some(Shape::K(0)),
        Sym::CountF64 {
            mask,
            lanes,
            hi: true,
        } if lanes == all => Some(Shape::CountF64Hi(mask)),
        _ => None,
    }
}

fn per_lane(lanes: &[Sym], all: u64) -> Option<Shape> {
    let first = lanes[0];
    if let Sym::Lane(x, 0) = first
        && lanes
            .iter()
            .enumerate()
            .all(|(l, &s)| s == Sym::Lane(x, l as u32))
    {
        return Some(Shape::Value(x));
    }
    let own = |l: usize, s: Sym| match s {
        Sym::Red {
            op: None,
            src,
            mask,
            ident,
            lanes,
        } if lanes == 1 << l => Some((src, mask, ident)),
        _ => None,
    };
    if let Some(m) = own(0, first)
        && lanes.iter().enumerate().all(|(l, &s)| own(l, s) == Some(m))
    {
        return Some(Shape::Masked(m.0, m.1, m.2));
    }
    if lanes.iter().all(|&s| s == first) {
        return uniform_shape(first, all);
    }
    // Prefixes: lane l holds lanes 0..l (exclusive) or 0..=l (inclusive).
    let mut meta: Option<(RedSrc, Value, u32, bool)> = None;
    let mut op_found: Option<Op> = None;
    for (l, &s) in lanes.iter().enumerate() {
        let below = (1u64 << l) - 1;
        let (op, src, mask, ident, set) = match s {
            Sym::Red {
                op,
                src,
                mask,
                ident,
                lanes,
            } => (op, src, mask, ident, lanes),
            // Lane 0 of an exclusive prefix holds the identity.
            Sym::K(_) if l == 0 => continue,
            _ => return None,
        };
        let inclusive = set == below | (1u64 << l);
        if !inclusive && set != below {
            return None;
        }
        if l == 0 && !inclusive {
            return None;
        }
        if op.is_none() && set.count_ones() != 1 {
            return None;
        }
        let lane_meta = (src, mask, ident, inclusive);
        match meta {
            None => meta = Some(lane_meta),
            Some(prev) if prev == lane_meta => {}
            _ => return None,
        }
        if let Some(o) = op {
            match op_found {
                None => op_found = Some(o),
                Some(prev) if prev == o => {}
                _ => return None,
            }
        }
    }
    let (src, mask, ident, inclusive) = meta?;
    let op = op_found?;
    if !op.identity(ident) {
        return None;
    }
    match lanes[0] {
        Sym::K(k) if !inclusive && k == ident => {}
        Sym::Red { .. } if inclusive => {}
        _ => return None,
    }
    Some(Shape::Prefix(op, src, mask, ident, inclusive))
}

#[cfg(test)]
mod tests {
    use super::*;

    const S_ENDPGM: u32 = 0xBF81_0000;

    const fn sop1(sdst: u8, op: u8, ssrc0: u8) -> u32 {
        0xBE80_0000 | (sdst as u32) << 16 | (op as u32) << 8 | ssrc0 as u32
    }

    const fn vop1(vdst: u8, op: u8, src0: u16) -> u32 {
        (0x3F << 25) | (vdst as u32) << 17 | (op as u32) << 9 | (src0 as u32 & 0x1FF)
    }

    const fn vop2(vdst: u8, op: u8, src0: u16, vsrc1: u8) -> u32 {
        (op as u32) << 25 | (vdst as u32) << 17 | (vsrc1 as u32) << 9 | (src0 as u32 & 0x1FF)
    }

    const fn dpp16(vsrc0: u8, ctrl: u16, row_mask: u8, bank_mask: u8, bound_ctrl: bool) -> u32 {
        (row_mask as u32) << 28
            | (bank_mask as u32) << 24
            | (bound_ctrl as u32) << 19
            | (ctrl as u32) << 8
            | vsrc0 as u32
    }

    const fn vop3(vdst: u8, op: u16, src0: u16, src1: u16, src2: u16) -> [u32; 2] {
        [
            0xD400_0000 | (op as u32) << 16 | vdst as u32,
            (src0 as u32 & 0x1FF) | ((src1 as u32 & 0x1FF) << 9) | ((src2 as u32 & 0x1FF) << 18),
        ]
    }

    fn build(words: &[u32], wave64: bool) -> Program {
        let code: Vec<u8> = words
            .iter()
            .copied()
            .chain(std::iter::once(S_ENDPGM))
            .flat_map(u32::to_le_bytes)
            .collect();
        crate::ir::build(&code, wave64, 256).unwrap()
    }

    #[test]
    fn dpp_lanes_follow_the_isa() {
        // row_shr:1 with bound_ctrl: lane 16 reads 0, lane 17 lane 16.
        let shr = Dpp::Row {
            ctrl: 0x111,
            row_mask: 0xF,
            bank_mask: 0xF,
            bound_ctrl: true,
            fi: false,
        };
        assert_eq!(dpp_lane(shr, 16), Some((16, true, true)));
        assert_eq!(dpp_lane(shr, 17), Some((16, false, true)));
        // row_mirror: lane 3 reads lane 12.
        let mirror = Dpp::Row {
            ctrl: 0x140,
            row_mask: 0xF,
            bank_mask: 0xF,
            bound_ctrl: true,
            fi: false,
        };
        assert_eq!(dpp_lane(mirror, 3), Some((12, false, true)));
        // dpp8 [1,0,3,2,5,4,7,6] swaps neighbours.
        let swap = Dpp::Lanes {
            sel: 1 | 3 << 6 | 2 << 9 | 5 << 12 | 4 << 15 | 7 << 18 | 6 << 21,
            fi: false,
        };
        assert_eq!(dpp_lane(swap, 8), Some((9, false, true)));
    }

    #[test]
    fn prefixes_are_recognised() {
        let (x, m) = (RedSrc::Val(Value(1)), Value(2));
        let red = |lanes: u64| Sym::Red {
            op: Some(Op::AddU),
            src: x,
            mask: m,
            ident: 0,
            lanes,
        };
        let inclusive: Vec<Sym> = (0..64).map(|l| red(u64::MAX >> (63 - l))).collect();
        assert_eq!(
            per_lane(&inclusive, u64::MAX),
            Some(Shape::Prefix(Op::AddU, x, m, 0, true))
        );
        let mut exclusive: Vec<Sym> = (0..64).map(|l| red((1u64 << l) - 1)).collect();
        exclusive[0] = Sym::K(0);
        assert_eq!(
            per_lane(&exclusive, u64::MAX),
            Some(Shape::Prefix(Op::AddU, x, m, 0, false))
        );
        assert_eq!(
            per_lane(&vec![red(u64::MAX); 64], u64::MAX),
            Some(Shape::Active(Op::AddU, x, m, 0))
        );
    }

    #[test]
    fn constant_decodes_width_and_inline_kinds() {
        let b64 = 0x04;
        let b32 = 0x03;
        let check = |words: &[u32], wave64: bool| -> Option<u64> {
            let p = build(words, wave64);
            constant(&p.blocks[0].insts[0])
        };

        assert_eq!(
            check(&[sop1(EXEC, b64, 194)], true),
            Some(0xFFFF_FFFF_FFFF_FFFE)
        );
        assert_eq!(
            check(&[sop1(EXEC, b64, 196)], true),
            Some(0xFFFF_FFFF_FFFF_FFFC)
        );
        assert_eq!(
            check(&[sop1(EXEC, b64, 208)], true),
            Some(0xFFFF_FFFF_FFFF_FFF0)
        );
        assert_eq!(check(&[sop1(EXEC, b64, 193)], true), Some(u64::MAX));
        assert_eq!(check(&[sop1(EXEC, b64, NULL)], true), Some(0));
        assert_eq!(check(&[sop1(EXEC, b64, 243)], true), None);
        assert_eq!(
            check(&[sop1(EXEC, b64, 255), 0x1234_5678], true),
            Some(0x1234_5678)
        );

        assert_eq!(check(&[sop1(EXEC, b32, 194)], false), Some(0xFFFF_FFFE));
        assert_eq!(check(&[sop1(EXEC, b32, 243)], false), Some(0xBF80_0000));
        assert_eq!(check(&[sop1(EXEC, b32, NULL)], false), Some(0));
        assert_eq!(
            check(&[sop1(EXEC, b32, 255), 0x1234_5678], false),
            Some(0x1234_5678)
        );
        assert_eq!(check(&[sop1(EXEC, b32, 0)], false), None);
    }

    #[test]
    fn exec_minus_two_masks_lane_zero_and_enforces_dpp_guard() {
        for wave64 in [false, true] {
            let mut w = Vec::new();
            let save_op = if wave64 { 0x25 } else { 0x3D };
            let mov_exec = if wave64 { 0x04 } else { 0x03 };
            let push_exec = |w: &mut Vec<u32>, k: u8| w.push(sop1(EXEC, mov_exec, k));
            let push_exec_lit = |w: &mut Vec<u32>, lit: u32| {
                w.push(sop1(EXEC, mov_exec, 255));
                w.push(lit);
            };

            w.push(sop1(0, save_op, 193));
            w.extend(vop3(1, 0x101, 128, 256, 0));
            for shift in [1u16, 2, 4, 8] {
                w.push(vop2(1, 0x25, 0xFA, 1));
                w.push(dpp16(1, 0x110 + shift, 0xF, 0xF, false));
            }
            w.extend(vop3(2, 0x360, 257, 128 + 15, 0));
            push_exec_lit(&mut w, 0xFFFF_0000);
            w.push(vop2(1, 0x25, 2, 1));

            if wave64 {
                w.extend(vop3(2, 0x360, 257, 128 + 31, 0));
                w.push(sop1(EXEC, 0x03, 128));
                w.push(sop1(EXEC + 1, 0x03, 255));
                w.push(0x0000_FFFF);
                w.push(vop2(1, 0x25, 2, 1));

                w.extend(vop3(2, 0x360, 257, 128 + 47, 0));
                w.push(sop1(EXEC, 0x03, 128));
                w.push(sop1(EXEC + 1, 0x03, 255));
                w.push(0xFFFF_0000);
                w.push(vop2(1, 0x25, 2, 1));
            }

            push_exec(&mut w, 193);
            w.push(vop1(3, 0x01, 257));
            w.push(vop1(3, 0x01, 0xFA));
            w.push(dpp16(1, 0x111, 0xF, 0xF, false));

            w.extend(vop3(2, 0x360, 257, 128 + 15, 0));
            push_exec_lit(&mut w, 0x0001_0000);
            w.push(vop1(3, 0x01, 2));

            if wave64 {
                w.extend(vop3(2, 0x360, 257, 128 + 31, 0));
                w.push(sop1(EXEC, 0x03, 128));
                w.push(sop1(EXEC + 1, 0x03, 129));
                w.push(vop1(3, 0x01, 2));

                w.extend(vop3(2, 0x360, 257, 128 + 47, 0));
                w.push(sop1(EXEC, 0x03, 128));
                w.push(sop1(EXEC + 1, 0x03, 255));
                w.push(0x0001_0000);
                w.push(vop1(3, 0x01, 2));
            }

            push_exec(&mut w, 193);
            w.push(vop1(2, 0x01, 128));
            w.push(vop1(5, 0x01, 135));
            push_exec(&mut w, 194);
            w.push(vop1(2, 0x01, 259));
            w.push(vop1(4, 0x01, 0xFA));
            w.push(dpp16(5, 0xE4, 0xF, 0xF, false));
            w.push(sop1(EXEC, mov_exec, 0));

            let p = build(&w, wave64);
            let insts = &p.blocks[0].insts;
            let saved = insts[0].write(Reg::S(0)).unwrap();
            let v0_in = p
                .inputs
                .iter()
                .find_map(|&(r, v)| (r == Reg::V(0)).then_some(v))
                .unwrap();
            let v2_val = insts[insts.len() - 4].write(Reg::V(2)).unwrap();
            let v4_val = insts[insts.len() - 3].write(Reg::V(4)).unwrap();
            let sec = &sections(&p, 0)[&0];
            assert_eq!(
                sec.shapes.get(&v2_val),
                Some(&Shape::Prefix(Op::AddU, RedSrc::Val(v0_in), saved, 0, false))
            );
            assert_eq!(sec.shapes.get(&v4_val), None);
        }
    }

    #[test]
    fn s_bfm_gives_exec_its_field_of_constant_counts() {
        let bfm = |op: u32, s0: u32, s1: u32| 0x8000_0000 | op << 23 | (EXEC as u32) << 16 | s1 << 8 | s0;
        let k = |w: &[u32], wave64| exec_constant(&build(w, wave64).blocks[0].insts[0]);
        // Counts are inline constants (128 + n) or literals; S0 is the width, S1 the offset.
        assert_eq!(k(&[bfm(0x24, 128 + 16, 128 + 16)], false), Some(0xFFFF_0000));
        assert_eq!(k(&[bfm(0x24, 128 + 8, 128 + 4)], false), Some(0x0000_0FF0));
        // Five bits of each count in the 32-bit form: 33 & 31 = 1.
        assert_eq!(k(&[bfm(0x24, 255, 128), 33], false), Some(1));
        assert_eq!(k(&[bfm(0x25, 128 + 32, 128 + 32)], true), Some(0xFFFF_FFFF_0000_0000));
        // A count in an SGPR is not a constant.
        assert_eq!(k(&[bfm(0x24, 2, 128 + 16)], false), None);
        // s_bitreplicate_b64_b32 exec, 0xff00ff00 (SOP1 opcode 59): the upper row of each half.
        let rep = |s0: u8| 0xBE80_0000 | (EXEC as u32) << 16 | 59 << 8 | s0 as u32;
        assert_eq!(k(&[rep(255), 0xFF00_FF00], true), Some(0xFFFF_0000_FFFF_0000));
        assert_eq!(k(&[rep(128 + 5)], true), Some(0b11_0011));
        assert_eq!(k(&[rep(2)], true), None);
    }

    #[test]
    fn wave32_mov_b64_all_lanes_keeps_exec_masked_for_dpp() {
        let w = [
            sop1(0, 0x3D, 193),
            vop1(1, 0x01, 135),
            sop1(EXEC, 0x04, 193),
            vop1(2, 0x01, 0xFA),
            dpp16(1, 0xE4, 0xF, 0xF, false),
            sop1(EXEC + 1, 0x03, 193),
            vop1(3, 0x01, 0xFA),
            dpp16(1, 0xE4, 0xF, 0xF, false),
            sop1(EXEC, 0x03, 0),
        ];
        let p = build(&w, false);
        let insts = &p.blocks[0].insts;
        let v2_val = insts[3].write(Reg::V(2)).unwrap();
        let v3_val = insts[5].write(Reg::V(3)).unwrap();
        let sec = &sections(&p, 0)[&0];
        assert_eq!(sec.shapes.get(&v2_val), Some(&Shape::K(7)));
        assert_eq!(sec.shapes.get(&v3_val), Some(&Shape::K(7)));
    }

    #[test]
    fn per_lane_prefix_soundness() {
        let (v0, v_other, m0, m_other) = (
            RedSrc::Val(Value(1)),
            RedSrc::Val(Value(2)),
            Value(3),
            Value(4),
        );
        let red = |op: Option<Op>, src: RedSrc, mask: Value, ident: u32, lanes: u64| Sym::Red {
            op,
            src,
            mask,
            ident,
            lanes,
        };

        for (wave, all) in [(32usize, u64::from(u32::MAX)), (64usize, u64::MAX)] {
            let below_mask = |l: usize| if l == 0 { 0 } else { (1u64 << l) - 1 };

            let mut valid_inc: Vec<Sym> = (0..wave)
                .map(|l| red(Some(Op::AddU), v0, m0, 0, below_mask(l) | (1u64 << l)))
                .collect();
            valid_inc[0] = red(None, v0, m0, 0, 1);
            assert_eq!(
                per_lane(&valid_inc, all),
                Some(Shape::Prefix(Op::AddU, v0, m0, 0, true))
            );

            let mut valid_exc: Vec<Sym> = (0..wave)
                .map(|l| red(Some(Op::AddU), v0, m0, 0, below_mask(l)))
                .collect();
            valid_exc[0] = Sym::K(0);
            valid_exc[1] = red(None, v0, m0, 0, 1);
            assert_eq!(
                per_lane(&valid_exc, all),
                Some(Shape::Prefix(Op::AddU, v0, m0, 0, false))
            );

            // Lane 0 holding `-0.0` (`0x8000_0000`) when `ident` is `+0.0` (`0`) must not match.
            let mut neg_zero_lane0: Vec<Sym> = (0..wave)
                .map(|l| red(Some(Op::AddF), v0, m0, 0, below_mask(l)))
                .collect();
            neg_zero_lane0[0] = Sym::K(0x8000_0000);
            neg_zero_lane0[1] = red(None, v0, m0, 0, 1);
            assert_eq!(per_lane(&neg_zero_lane0, all), None);

            let mut mixed_other_src = valid_exc.clone();
            mixed_other_src[0] = red(None, v_other, m0, 0, 1);
            assert_eq!(per_lane(&mixed_other_src, all), None);

            let mut mixed_same_src = valid_exc.clone();
            mixed_same_src[0] = red(None, v0, m0, 0, 1);
            assert_eq!(per_lane(&mixed_same_src, all), None);

            let mut exc_bad_lane1_src = valid_exc.clone();
            exc_bad_lane1_src[1] = red(None, v_other, m0, 0, 1);
            assert_eq!(per_lane(&exc_bad_lane1_src, all), None);

            let mut exc_bad_lane1_set = valid_exc.clone();
            exc_bad_lane1_set[1] = red(None, v0, m0, 0, 0b11);
            assert_eq!(per_lane(&exc_bad_lane1_set, all), None);

            for bad0 in [
                red(None, v0, m0, 1, 1),
                red(None, v_other, m0, 0, 1),
                red(None, v0, m_other, 0, 1),
                red(None, v0, m0, 0, 0),
                Sym::K(0),
            ] {
                let mut bad_inc = valid_inc.clone();
                bad_inc[0] = bad0;
                assert_eq!(per_lane(&bad_inc, all), None);
            }

            let mut bad_ident: Vec<Sym> = (0..wave)
                .map(|l| red(Some(Op::AddU), v0, m0, 1, below_mask(l) | (1u64 << l)))
                .collect();
            bad_ident[0] = red(None, v0, m0, 1, 1);
            assert_eq!(per_lane(&bad_ident, all), None);
        }
    }

    #[test]
    fn wave64_single_lane_and_salu_reductions_lower_while_partial_lanes_stay_refused() {
        use crate::emit::lower::{self, Parts};
        use crate::native::{ComputeIo, HwStage, NativeProgram, StageIo};

        let lower_cs = |body: &[u32], lanes: u32| {
            let mut words = vec![
                vop1(2, 1, 128), // v_mov_b32 v2, 0
                vop1(3, 1, 128), // v_mov_b32 v3, 0
                vop1(8, 1, 128), // v_mov_b32 v8, 0
                vop1(9, 1, 128), // v_mov_b32 v9, 0
            ];
            words.extend_from_slice(body);
            words.extend([
                0xDC70_8000,
                0x007D_0308, // global_store_dword v[8:9], v3, off
                S_ENDPGM,
            ]);
            let native = NativeProgram {
                stage: HwStage::Cs,
                wave64: true,
                vgprs: 256,
                layout: vec![],
                used: vec![],
                io: StageIo::Cs(ComputeIo {
                    rsrc2: 2 << 1,
                    threads: [lanes, 1, 1],
                }),
                code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
            };
            let p = crate::ir::build(&native.code, true, 256).unwrap();
            let st = crate::structure::structure(&p).unwrap();
            let res = crate::resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
            let io = crate::io::raise(&p, &native).unwrap();
            lower::lower(&Parts {
                atomic_lock_rounds: false,
                atomic_umax: false,
                halves_rendezvous: false,
                host_wave32: false,
                racy_minmax: false,
                uav_size_level0: false,
                native: &native,
                p: &p,
                st: &st,
                io: &io,
                res: &res,
                inputs: vec![],
                outputs: vec![],
                prims: vec![],
                mesh_stride: 0, mesh_fit: Default::default(),
                atomic_locks: false,
        bvh_no_hit: false,
                bias_as_gradients: false,
                narrow_waves: false,
                wave32_host: true,
                zero_copy_memory: false,
                memory_misses: false,
                rect_list: false,
                copy_params: [0; 32],
                view_marks: false,
            })
        };

        let mut half_or = vec![sop1(0, 0x25, 193)]; // s_or_saveexec_b64 s[0:1], -1
        half_or.extend(vop3(1, 0x101, 128, 256, 0)); // v_cndmask_b32 v1, 0, v0, s[0:1]
        for ctrl in [0xB1, 0x4E, 0x141, 0x140] {
            half_or.push(vop2(1, 0x1C, 0xFA, 1)); // v_or_b32_dpp v1, v1, v1
            half_or.push(dpp16(1, ctrl, 0xF, 0xF, false));
        }
        half_or.extend([0xD778_0002, 0x0305_8301]); // v_permlanex16_b32 v2, v1, -1, -1
        half_or.push(vop2(1, 0x1C, 256 + 1, 2)); // v_or_b32 v1, v1, v2

        // Variant 1: combine lower half into lane 63 only (`v_writelane_b32`), then read lane 63
        // outside the section after narrowing `EXEC` (`s_mov_b64 exec, 1`) in 64- and 128-lane groups.
        let mut lane63 = half_or.clone();
        lane63.push(vop1(2, 1, 128)); // v_mov_b32 v2, 0
        lane63.extend(vop3(4, 0x360, 256 + 1, 128, 0)); // v_readlane_b32 s4, v1, 0
        lane63.extend(vop3(2, 0x361, 4, 128 + 63, 0)); // v_writelane_b32 v2, s4, 63
        lane63.push(vop2(1, 0x1C, 256 + 2, 1)); // v_or_b32 v1, v2, v1
        lane63.extend([
            0xBEFE_0400, // s_mov_b64 exec, s[0:1]
            0xBEFE_0481, // s_mov_b64 exec, 1
        ]);
        lane63.extend(vop3(5, 0x360, 256 + 1, 128 + 63, 0)); // v_readlane_b32 s5, v1, 63
        lane63.push(vop1(3, 1, 5)); // v_mov_b32 v3, s5
        lane63.push(0xBEFE_0400); // s_mov_b64 exec, s[0:1]
        for group in [64, 128] {
            lower_cs(&lane63, group).expect("lane 63 holds all 64 lanes and lowers at the section");
        }

        // Negative 1: lane 0 only holds lanes 0..31, so reading lane 0 stays refused.
        let mut lane0_partial = half_or.clone();
        lane0_partial.push(vop1(2, 1, 128));
        lane0_partial.extend(vop3(4, 0x360, 256 + 1, 128, 0));
        lane0_partial.extend(vop3(2, 0x361, 4, 128 + 63, 0));
        lane0_partial.push(vop2(1, 0x1C, 256 + 2, 1));
        lane0_partial.extend([0xBEFE_0400, 0xBEFE_0481]);
        lane0_partial.extend(vop3(5, 0x360, 256 + 1, 128, 0)); // v_readlane_b32 s5, v1, 0
        lane0_partial.push(vop1(3, 1, 5));
        lane0_partial.push(0xBEFE_0400);
        assert!(matches!(
            lower_cs(&lane0_partial, 128).err(),
            Some(crate::ShaderError::Unsupported { what: NO_SHAPE, .. })
        ));

        // Negative 2: reading a non-constant lane (`s2` live-in) after the section stays refused.
        let mut read_nonconst = half_or.clone();
        read_nonconst.push(vop1(2, 1, 128));
        read_nonconst.extend(vop3(4, 0x360, 256 + 1, 128, 0));
        read_nonconst.extend(vop3(2, 0x361, 4, 128 + 63, 0));
        read_nonconst.push(vop2(1, 0x1C, 256 + 2, 1));
        read_nonconst.push(0xBEFE_0400); // s_mov_b64 exec, s[0:1]
        read_nonconst.extend(vop3(5, 0x360, 256 + 1, 2, 0)); // v_readlane_b32 s5, v1, s2
        read_nonconst.push(vop1(3, 1, 5));
        assert!(matches!(
            lower_cs(&read_nonconst, 128).err(),
            Some(crate::ShaderError::Unsupported { what: NO_SHAPE, .. })
        ));

        // Negative 3: `v_writelane_b32` with a non-constant lane (`s2`) stays refused (`VALU`).
        let mut write_nonconst = half_or.clone();
        write_nonconst.push(vop1(2, 1, 128));
        write_nonconst.extend(vop3(4, 0x360, 256 + 1, 128, 0));
        write_nonconst.extend(vop3(2, 0x361, 4, 2, 0)); // v_writelane_b32 v2, s4, s2
        write_nonconst.push(vop2(1, 0x1C, 256 + 2, 1));
        write_nonconst.extend([0xBEFE_0400, 0xBEFE_0481]);
        write_nonconst.extend(vop3(5, 0x360, 256 + 1, 128 + 63, 0));
        write_nonconst.push(vop1(3, 1, 5));
        write_nonconst.push(0xBEFE_0400);
        assert!(matches!(
            lower_cs(&write_nonconst, 128).err(),
            Some(crate::ShaderError::Unsupported { what: VALU, .. })
        ));

        // Variant 2: combine the two 32-lane halves in SALU (`s_or_b32`) inside the section.
        let mut salu_or = half_or;
        salu_or.extend(vop3(4, 0x360, 256 + 1, 128, 0)); // v_readlane_b32 s4, v1, 0
        salu_or.extend(vop3(5, 0x360, 256 + 1, 128 + 32, 0)); // v_readlane_b32 s5, v1, 32
        salu_or.extend([
            0x8806_0504,   // s_or_b32 s6, s4, s5
            0xBEFE_0400,   // s_mov_b64 exec, s[0:1]
            vop1(3, 1, 6), // v_mov_b32 v3, s6
        ]);
        for group in [64, 128] {
            lower_cs(&salu_or, group).expect("SALU-combined wave64 reduction lowers");
        }

        // Negative 4: `s_add_u32` of the same partial value twice (`s4 + s4`, overlapping lanes
        // `0..31`) stays `Sym::Unknown` (`SCALAR`).
        let mut half_sum = vec![sop1(0, 0x25, 193)]; // s_or_saveexec_b64 s[0:1], -1
        half_sum.extend(vop3(1, 0x101, 128, 256, 0)); // v_cndmask_b32 v1, 0, v0, s[0:1]
        for ctrl in [0xB1, 0x4E, 0x141, 0x140] {
            half_sum.push(vop2(1, 0x25, 0xFA, 1)); // v_add_nc_u32_dpp v1, v1, v1
            half_sum.push(dpp16(1, ctrl, 0xF, 0xF, false));
        }
        half_sum.extend([0xD778_0002, 0x0305_8301]); // v_permlanex16_b32 v2, v1, -1, -1
        half_sum.push(vop2(1, 0x25, 256 + 1, 2)); // v_add_nc_u32 v1, v1, v2
        let mut dup_salu = half_sum;
        dup_salu.extend(vop3(4, 0x360, 256 + 1, 128, 0)); // v_readlane_b32 s4, v1, 0 (lanes 0..31)
        dup_salu.extend([
            0x8006_0404,   // s_add_u32 s6, s4, s4 (duplicate lanes)
            0xBEFE_0400,   // s_mov_b64 exec, s[0:1]
            vop1(3, 1, 6), // v_mov_b32 v3, s6
        ]);
        assert!(matches!(
            lower_cs(&dup_salu, 128).err(),
            Some(crate::ShaderError::Unsupported { what: SCALAR, .. })
        ));

        // Exclusive prefix difference (`v_sub_co_u32` and `v_subrev_nc_u32`):
        // Build an inclusive prefix sum across all 64 lanes in `v1` from each lane's masked term `v4`.
        let mut incl = vec![sop1(0, 0x25, 193)]; // s_or_saveexec_b64 s[0:1], -1
        incl.extend(vop3(4, 0x101, 128, 256, 0)); // v_cndmask_b32 v4, 0, v0, s[0:1]
        incl.push(vop1(1, 1, 256 + 4)); // v_mov_b32 v1, v4
        for shift in [1u16, 2, 4, 8] {
            incl.push(vop2(1, 0x25, 0xFA, 1)); // v_add_nc_u32_dpp v1, v1, v1 row_shr:shift
            incl.push(dpp16(1, 0x110 + shift, 0xF, 0xF, false));
        }
        incl.extend(vop3(2, 0x360, 256 + 1, 128 + 15, 0)); // v_readlane_b32 s2, v1, 15
        incl.extend([sop1(EXEC, 0x04, 255), 0xFFFF_0000]); // s_mov_b64 exec, 0xffff0000
        incl.push(vop2(1, 0x25, 2, 1)); // v_add_nc_u32 v1, s2, v1
        incl.extend(vop3(2, 0x360, 256 + 1, 128 + 31, 0)); // v_readlane_b32 s2, v1, 31
        incl.extend([sop1(EXEC, 0x03, 128), sop1(EXEC + 1, 0x03, 255), 0x0000_FFFF]);
        incl.push(vop2(1, 0x25, 2, 1));
        incl.extend(vop3(2, 0x360, 256 + 1, 128 + 47, 0)); // v_readlane_b32 s2, v1, 47
        incl.extend([sop1(EXEC, 0x03, 128), sop1(EXEC + 1, 0x03, 255), 0xFFFF_0000]);
        incl.push(vop2(1, 0x25, 2, 1));
        incl.push(sop1(EXEC, 0x04, 193)); // s_mov_b64 exec, -1

        // Positive `v_subrev_nc_u32 v3, v4, v1` (`v1 - v4` = exclusive prefix).
        let mut subrev_ok = incl.clone();
        subrev_ok.push(vop2(3, 0x27, 256 + 4, 1)); // v_subrev_nc_u32 v3, v4, v1
        subrev_ok.push(0xBEFE_0400);
        lower_cs(&subrev_ok, 128).expect("v_subrev_nc_u32 (v1 - v4) lowers as exclusive prefix");

        // Negative 5: reversed `v_subrev_nc_u32 v3, v1, v4` (`v4 - v1`) stays refused (`NO_SHAPE`).
        let mut subrev_bad = incl.clone();
        subrev_bad.push(vop2(3, 0x27, 256 + 1, 4)); // v_subrev_nc_u32 v3, v1, v4
        subrev_bad.push(0xBEFE_0400);
        assert!(matches!(
            lower_cs(&subrev_bad, 128).err(),
            Some(crate::ShaderError::Unsupported { what: NO_SHAPE, .. })
        ));

        // Positive `v_sub_co_u32 v3, s[6:7], v1, v4` when carry-out `s[6:7]` is unread outside.
        let mut sub_co_ok = incl.clone();
        sub_co_ok.extend([
            0xD710_0603,
            0x0002_0901, // v_sub_co_u32 v3, s[6:7], v1, v4
            0xBEFE_0400, // s_mov_b64 exec, s[0:1]
        ]);
        lower_cs(&sub_co_ok, 128).expect("v_sub_co_u32 exclusive prefix lowers when carry is unread");

        // Negative 6: reading the carry-out `s6` of `v_sub_co_u32` after the section stays refused.
        let mut sub_co_carry_read = incl;
        sub_co_carry_read.extend([
            0xD710_0603,
            0x0002_0901,   // v_sub_co_u32 v3, s[6:7], v1, v4
            0xBEFE_0400,   // s_mov_b64 exec, s[0:1]
            vop1(3, 1, 6), // v_mov_b32 v3, s6 (reads carry-out outside section)
        ]);
        assert!(matches!(
            lower_cs(&sub_co_carry_read, 128).err(),
            Some(crate::ShaderError::Unsupported { what: NO_SHAPE, .. })
        ));

        // Variant 3: single-lane reduction into lane 0 read outside via `v_readfirstlane_b32`
        // under `s_mov_b64 exec, 1` lowers, whereas reading via `v_readfirstlane_b32` under
        // variable `s[0:1]` stays refused (`NO_SHAPE`).
        let mut half_or_lane0 = vec![sop1(0, 0x25, 193)];
        half_or_lane0.extend(vop3(1, 0x101, 128, 256, 0));
        for ctrl in [0xB1, 0x4E, 0x141, 0x140] {
            half_or_lane0.push(vop2(1, 0x1C, 0xFA, 1));
            half_or_lane0.push(dpp16(1, ctrl, 0xF, 0xF, false));
        }
        half_or_lane0.extend([0xD778_0002, 0x0305_8301]);
        half_or_lane0.push(vop2(1, 0x1C, 256 + 1, 2));
        half_or_lane0.push(vop1(2, 1, 128));
        half_or_lane0.extend(vop3(4, 0x360, 256 + 1, 128 + 32, 0)); // v_readlane_b32 s4, v1, 32
        half_or_lane0.extend(vop3(2, 0x361, 4, 128, 0)); // v_writelane_b32 v2, s4, 0
        half_or_lane0.push(vop2(1, 0x1C, 256 + 2, 1)); // v_or_b32 v1, v2, v1 (lane 0 holds 0..63)

        let mut rfl_const_exec = half_or_lane0.clone();
        rfl_const_exec.extend([
            0xBEFE_0400, // s_mov_b64 exec, s[0:1]
            0xBEFE_0481, // s_mov_b64 exec, 1
            0x7E0A_0501, // v_readfirstlane_b32 s5, v1
            vop1(3, 1, 5),
            0xBEFE_0400,
        ]);
        lower_cs(&rfl_const_exec, 128)
            .expect("v_readfirstlane_b32 under s_mov_b64 exec, 1 reads lane 0's reduction");

        let mut rfl_var_exec = half_or_lane0;
        rfl_var_exec.extend([
            0xBEFE_0400, // s_mov_b64 exec, s[0:1] (arbitrary mask: lane 0 might be off)
            0x7E0A_0501, // v_readfirstlane_b32 s5, v1
            vop1(3, 1, 5),
        ]);
        assert!(matches!(
            lower_cs(&rfl_var_exec, 128).err(),
            Some(crate::ShaderError::Unsupported { what: NO_SHAPE, .. })
        ));

        // Negative 7: `v_mul_lo_u32` with inactive identity `0` instead of `1` stays refused.
        let mut bad_mul_ident = vec![sop1(0, 0x25, 193)];
        bad_mul_ident.extend(vop3(1, 0x101, 128, 256, 0)); // v_cndmask_b32 v1, 0, v0, s[0:1]
        for ctrl in [0xB1, 0x4E, 0x141, 0x140] {
            bad_mul_ident.extend([0x7E04_02FA, dpp16(1, ctrl, 0xF, 0xF, false)]);
            bad_mul_ident.extend([0xD569_0001, 0x0202_0501]); // v_mul_lo_u32 v1, v1, v2
        }
        bad_mul_ident.extend([
            0xD778_0002,
            0x0305_8301,
            0xD569_0001,
            0x0202_0501,
            0x7E08_0501, // v_readfirstlane_b32 s4, v1
            0xD760_0005,
            0x0201_4101, // v_readlane_b32 s5, v1, 32
            0x9306_0504, // s_mul_i32 s6, s4, s5
            0xBEFE_0400,
            vop1(3, 1, 6),
        ]);
        assert!(matches!(
            lower_cs(&bad_mul_ident, 128).err(),
            Some(crate::ShaderError::Unsupported { what: SCALAR, .. })
        ));
    }

    #[test]
    fn v_add_f16_inline_float_constants_are_not_zero_identity() {
        // Wave32 f16 sum reduction with an extra `v_add_f16 v1, <const>, v1`
        // step: 0 (code 128) is a true additive identity, whereas inline float
        // constants (240..=248: 0.5, -0.5, 1.0, ..., 1/(2*pi)) are non-zero
        // f16 values on GFX10 and must not be decoded as f32 bits whose low 15
        // bits happen to be zero.
        let run = |src_const: u16| -> (Option<Shape>, Value, Value) {
            let mut w = vec![sop1(0, 0x3D, 193)]; // s_or_saveexec_b32 s0, -1
            w.extend(vop3(1, 0x101, 128, 256, 0)); // v_cndmask_b32 v1, 0, v0, s0
            w.push(vop2(1, 0x32, src_const, 1)); // v_add_f16 v1, <const>, v1
            for ctrl in [0x00B1u16, 0x004E, 0x0164, 0x0168] {
                w.push(vop2(1, 0x32, 0xFA, 1));
                w.push(dpp16(1, ctrl, 0xF, 0xF, false));
            }
            w.extend(vop3(2, 0x378, 257, 128, 128)); // v_permlanex16_b32 v2, v1, 0, 0
            w.push(vop2(1, 0x32, 258, 1)); // v_add_f16 v1, v2, v1
            w.extend(vop3(1, 0x360, 257, 128 + 31, 0)); // v_readlane_b32 s1, v1, 31
            w.push(sop1(EXEC, 0x03, 0)); // s_mov_b32 exec_lo, s0

            let p = build(&w, false);
            let insts = &p.blocks[0].insts;
            let saved = insts[0].write(Reg::S(0)).unwrap();
            let v0_in = insts[1].read(Reg::V(0)).unwrap();
            let s1 = insts[insts.len() - 3].write(Reg::S(1)).unwrap();
            let sec = &sections(&p, 0)[&0];
            (sec.shapes.get(&s1).copied(), v0_in, saved)
        };

        let (zero_shape, v0_in, saved) = run(128);
        assert_eq!(
            zero_shape,
            Some(Shape::Half(Op::AddH, RedSrc::Val(v0_in), saved, 0, 31))
        );
        for c in 240..=248u16 {
            let (shape, _, _) = run(c);
            assert_eq!(shape, None, "inline float const {c} was treated as identity");
        }
    }
}
