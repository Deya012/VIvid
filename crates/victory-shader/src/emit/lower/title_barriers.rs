//! Which of the title's own `s_barrier`s the synchronized schedule (`synchronized.rs`) can
//! take: those every wave of the group that has not ended reaches, the same number of times.
//!
//! The console's barrier waits for every wave of the group that has not ended (RDNA2 ISA,
//! `S_BARRIER`), and pairs each wave's n-th barrier with the others' n-th. The schedule visits
//! every console block in one topological order, all threads at every barrier, each wave doing
//! the work of the blocks its PC names. That is a run of the console's when the waves' barriers
//! pair up as the schedule's do: every live wave at the schedule's barrier is at that barrier,
//! has ended, or skipped it together with every other wave.
//!
//! [`once_blocks`] proved it for a barrier on every path from the entry to an end. Here a
//! barrier may also be skipped
//! * by a branch whose condition is the same in every wave of the group
//!   ([`group_uniform_values`]): all waves take it the same way, so all skip the barrier
//!   (the G-buffer cullers' passes chosen by a constant-buffer flag);
//! * by a wave that leaves for an end that does nothing: a branch straight to a bare
//!   `s_endpgm` (a wave whose lanes are all culled). Such a wave has ended for the console's
//!   barrier, and in the schedule it does nothing more either, so the order of its end against
//!   the others' work cannot be seen.
//!
//! So a barrier block passes when it is outside any cycle and no branch it is control dependent
//! on, in the control flow without those leaving edges, directly or through the blocks of other
//! such branches, can go differently in two waves. (Transitively: a branch every wave would
//! take alike, in a block only some waves reach, does not keep the others at the barrier.)
//! Within a cycle a barrier stays refused; the waves' trip counts may differ.

use super::*;

/// Per block: whether the title barriers it holds (if any) pass the proof above.
pub(super) fn proved_title_barriers(p: &Program, native: &NativeProgram) -> Vec<bool> {
    let n = p.blocks.len();
    let holds = |b: usize| p.blocks[b].insts.iter().any(|i| i.name() == "s_barrier");
    let mut proved: Vec<bool> = (0..n).map(|b| !holds(b)).collect();
    if p.blocks.iter().any(|b| b.exit == Exit::Indirect) {
        return proved;
    }
    let bare_end = |b: usize| {
        let b = &p.blocks[b];
        b.exit == Exit::End
            && b.phis.is_empty()
            && b.insts.iter().all(|i| matches!(i.name(), "s_endpgm" | "s_inst_prefetch" | "s_nop"))
    };
    // The successors, without a branch's edge to a bare end (when the branch has another way).
    let succ: Vec<Vec<usize>> = (0..n)
        .map(|b| {
            let mut s = p.blocks[b].exit.successors();
            s.dedup();
            if s.len() == 2 && s.iter().any(|&q| bare_end(q)) && !s.iter().all(|&q| bare_end(q)) {
                s.retain(|&q| !bare_end(q));
            }
            s
        })
        .collect();
    let cyclic = |b: usize| {
        let mut seen = vec![false; n];
        let mut stack = succ[b].clone();
        while let Some(x) = stack.pop() {
            if x == b {
                return true;
            }
            if !std::mem::replace(&mut seen[x], true) {
                stack.extend(&succ[x]);
            }
        }
        false
    };
    // Post-dominators, as bit sets, with a virtual exit `n` after every end.
    let words = (n + 1).div_ceil(64);
    let full = vec![u64::MAX; words];
    let mut pdom = vec![full; n + 1];
    pdom[n] = vec![0; words];
    pdom[n][n / 64] |= 1 << (n % 64);
    let order = crate::ir::reverse_postorder(&p.blocks);
    loop {
        let mut changed = false;
        for &b in order.iter().rev() {
            let mut set = vec![u64::MAX; words];
            let outs: Vec<usize> = if succ[b].is_empty() { vec![n] } else { succ[b].clone() };
            for q in outs {
                for (w, x) in set.iter_mut().zip(&pdom[q]) {
                    *w &= x;
                }
            }
            set[b / 64] |= 1 << (b % 64);
            if set != pdom[b] {
                pdom[b] = set;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let has = |set: &[u64], x: usize| set[x / 64] >> (x % 64) & 1 != 0;
    // A block that cannot reach an end has no post-dominators to speak of.
    if order.iter().any(|&b| !has(&pdom[b], n)) {
        return proved;
    }
    let uniform = group_uniform_values(p, native);
    let alike = |b: usize| {
        p.blocks[b].insts.last().is_some_and(|i| {
            matches!(i.name(), "s_cbranch_scc0" | "s_cbranch_scc1")
                && i.read(Reg::Scc).is_some_and(|v| uniform.contains(&v))
        })
    };
    let branches: Vec<usize> = order.iter().copied().filter(|&b| succ[b].len() == 2).collect();
    // The branches `b` is control dependent on: it post-dominates one of their successors but
    // does not strictly post-dominate them.
    let depends = |b: usize| -> Vec<usize> {
        branches
            .iter()
            .copied()
            .filter(|&q| {
                let strictly = b != q && has(&pdom[q], b);
                !strictly && succ[q].iter().any(|&s| has(&pdom[s], b))
            })
            .collect()
    };
    for (b, ok) in proved.iter_mut().enumerate() {
        if *ok || !order.contains(&b) || cyclic(b) {
            continue;
        }
        // Every branch the block depends on, and every branch those depend on: a branch every
        // wave takes alike, reached only by waves some other branch sent there, is not.
        let mut seen = vec![false; n];
        let mut work = depends(b);
        *ok = true;
        while let Some(q) = work.pop() {
            if std::mem::replace(&mut seen[q], true) {
                continue;
            }
            if !alike(q) {
                *ok = false;
                break;
            }
            work.extend(depends(q));
        }
    }
    proved
}

/// Values every wave of a compute group holds alike where they are made: user-data and
/// thread-group id SGPRs, scalar ALU results of such values, and scalar memory loads at such
/// addresses that read before any wave of the group can have written memory (by the title's
/// barrier phases: every load in an earlier phase than every buffer, global, image or scalar
/// store or atomic, so each wave that reaches a write has waited for every live wave's loads).
/// Not EXEC (each wave's own), not the thread-group info or scratch SGPRs, not lane reads.
pub(super) fn group_uniform_values(p: &Program, native: &NativeProgram) -> Set<Value> {
    let mut uniform = Set::default();
    let StageIo::Cs(cs) = native.io else {
        return uniform;
    };
    let (ids, _) = cs.system_sgprs();
    for &(reg, v) in &p.inputs {
        if let Reg::S(s) = reg
            && (s < cs.user_sgprs() || ids.contains(&Some(s)))
        {
            uniform.insert(v);
        }
    }
    let phases = barrier_phases(p);
    let phase = |b: usize, i: usize| {
        let before = p.blocks[b].insts[..i].iter().filter(|x| x.name() == "s_barrier").count() as u32;
        phases[b].and_then(|m| shift_phases(m, before))
    };
    let writes_memory = |i: &Inst| {
        matches!(i.fields, Fields::Buffer { .. } | Fields::Flat { .. } | Fields::Image { .. } | Fields::Smem { .. })
            && (i.name().contains("store") || i.name().contains("atomic"))
    };
    // The first barrier phase any memory write can run in (64: none can).
    let mut first_write = 64u32;
    for (b, block) in p.blocks.iter().enumerate() {
        for (i, inst) in block.insts.iter().enumerate() {
            if writes_memory(inst) {
                first_write = first_write.min(phase(b, i).map_or(0, u64::trailing_zeros));
            }
        }
    }
    let order = crate::ir::reverse_postorder(&p.blocks);
    loop {
        let before = uniform.len();
        for &b in &order {
            let block = &p.blocks[b];
            for phi in &block.phis {
                // One value whichever way the waves came (a register no edge changes).
                let mut args = phi.args.iter().filter(|&&a| a != phi.value);
                if let Some(&first) = args.next()
                    && uniform.contains(&first)
                    && args.all(|&a| a == first)
                {
                    uniform.insert(phi.value);
                }
            }
            for (i, inst) in block.insts.iter().enumerate() {
                let name = inst.name();
                let alike = match inst.fields {
                    Fields::Sop { .. } => !matches!(
                        name,
                        "s_getreg_b32" | "s_memtime" | "s_memrealtime" | "s_getpc_b64"
                    ),
                    Fields::Smem { .. } if name.starts_with("s_load_") || name.starts_with("s_buffer_load_") => {
                        phase(b, i).is_some_and(|m| 64 - m.leading_zeros() <= first_write)
                    }
                    _ => false,
                };
                if alike && inst.reads.iter().all(|r| uniform.contains(&r.1)) {
                    uniform.extend(inst.writes.iter().map(|w| w.1));
                }
            }
        }
        if uniform.len() == before {
            return uniform;
        }
    }
}
