//! Scalar branches on a lane mask: the console's wave takes one whole, on a test of every lane's
//! bit (`s_cbranch_vccz`, SCC of a mask operation, `s_cbranch_execz`). The per-lane form lets each
//! lane decide by its own bit, which gives the console's values where the lanes of the wave agree,
//! or where a lane the console sends the other way would do nothing there ([`Lanes::idle`]).
//!
//! A branch whose lanes are shown to disagree (its mask holds compares of values each lane has its
//! own of, [`Lanes::apart`]; or the mask has lanes that are not at the branch), and whose outvoted
//! lanes have work (their EXEC bit on) on the side the console does not send them or the one it
//! does, tests the console's whole mask ([`Lanes::wide`]): its number, which
//! the lowering makes (or refuses) as for a mask read as data. So does an EXEC skip over code that
//! turns the skipping lanes on again.
//!
//! The rest stays per lane here, right or wrong. Masks of constants, of loaded or joined values, or
//! made from joins of different vector values, whose lanes may disagree (the console compiler
//! branches so on conditions it proved uniform too); outvoted lanes that are on in part, or come
//! back on in an else: `proof.rs` finds these in a compute program, which then runs in lockstep if
//! that takes it. Not found: scalars made past an EXEC skip, or in a loop's turns, that the lanes
//! off there read; graphics programs, a pixel's vote that only helper lanes carry among them.
//! `victory-gpu`'s `wave_vote_tests` has the known wrong forms, with their reasons.
//!
//! `VICTORY_NO_WAVE_VOTES=1` keeps every branch per lane, and turns `proof.rs` off: it sends no
//! program to lockstep, for any of its reasons. `VICTORY_TRACE_WAVE_VOTES=1` prints one line for
//! each branch made a vote, and for each compute program not shown to have the console's values,
//! why and where.
//!
//! The idea of the vote atom and what makes a value apart are after Divyanshu Garg's
//! (scarlett-project `native-runtime`, PR 73, 8758d6fd3, GPL-3.0-or-later).

use super::*;

pub(super) fn off() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var_os("VICTORY_NO_WAVE_VOTES").is_some_and(|v| v == "1"))
}

pub(super) fn trace() -> bool {
    static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TRACE.get_or_init(|| std::env::var_os("VICTORY_TRACE_WAVE_VOTES").is_some())
}

/// A branch's test of a mask.
pub(super) struct Test {
    /// The mask, or the two whose difference it is (`s_cmp` of masks); `None`: one the pass does
    /// not know as a mask.
    pub(super) masks: Option<Vec<Key>>,
    /// The side taken where some lane is in it, and the other.
    pub(super) some: usize,
    pub(super) none: usize,
    /// The lane's own bit, in terms of the branch's condition.
    pub(super) bit: Bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Idle {
    Yes,
    /// The lanes are on at an instruction that does something.
    On,
    /// Not shown.
    No,
}

/// A mask's bit in the lanes a walk is of ([`Lanes::idle`]).
#[derive(Clone, Copy, PartialEq)]
enum Bit {
    /// Not met yet.
    Top,
    Is(Bool),
    Unknown,
}

fn has(set: &[u64], b: usize) -> bool {
    set[b / 64] >> (b % 64) & 1 == 1
}

/// Whether an instruction does something besides writing registers, or waits for other lanes.
fn effect(inst: &Inst) -> bool {
    let name = inst.name();
    match &inst.fields {
        Fields::Exp { .. } => true,
        Fields::Ds { .. } => {
            !(name.starts_with("ds_read") || name.starts_with("ds_swizzle") || name.contains("permute"))
        }
        _ => name.contains("store") || name.contains("atomic") || whole(inst),
    }
}

/// An effect EXEC does not hold back.
fn whole(inst: &Inst) -> bool {
    let name = inst.name();
    name.starts_with("s_sendmsg")
        || name == "s_barrier"
        || matches!(inst.fields, Fields::Smem { .. }) && (name.contains("store") || name.contains("atomic"))
}

impl Lanes<'_> {
    /// The blocks whose branch on the lane's own bit of a mask is shown not to be the console's.
    pub(super) fn votes(&mut self, cond: &[Bool], execs: &Execs) -> Vec<usize> {
        let p = self.p;
        let mut tests: Vec<(usize, Test)> = Vec::new();
        for b in 0..p.blocks.len() {
            let kept = !self.wide.contains(&b) && !self.forced.contains(&b) && self.index[b] != usize::MAX;
            if kept && let Some(t) = self.test(b) {
                tests.push((b, t));
            }
        }
        if tests.is_empty() {
            return Vec::new();
        }
        let pdom = self.post_dominators();
        let idom = crate::ir::idoms(&p.blocks, &self.order, &self.index);
        let mut apart = None;
        let mut found = Vec::new();
        for (b, t) in tests {
            let known = self.exec_out(b, &idom);
            let exec = known.unwrap_or(Bool::TRUE);
            let on = self.b.and(cond[b], exec);
            let nb = self.b.not(t.bit);
            let clear = self.b.and(on, nb);
            let parted = clear != Bool::FALSE && {
                let d = apart.get_or_insert_with(|| self.apart(cond, execs));
                // What is not shown to differ between lanes is taken as the wave's.
                let differs = |a| matches!(a, Atom::Lane(c) if d.contains(&c));
                self.parted(b, &t, clear, cond, differs, &idom) == Some(true)
            };
            let why = if parted && self.work(b, &t, clear, &pdom, &idom) {
                Some("its lanes disagree")
            } else if let Some(e) = known.filter(|_| has(&pdom[t.some], t.none)) {
                // Lanes off at the branch, their bit too.
                let ne = self.b.not(e);
                let off = self.b.and(cond[b], ne);
                let off = self.b.and(off, nb);
                (self.idle(b, t.some, t.none, off, &pdom, &idom) == Idle::On)
                    .then_some("a lane off there is on again on the other side")
            } else {
                None
            };
            if let Some(why) = why {
                if trace() {
                    let last = p.blocks[b].insts.last().expect("a branch");
                    eprintln!("wave vote: {} at {:#x}: {why}", last.name(), last.machine.offset);
                }
                found.push(b);
            }
        }
        found
    }

    /// Whether the lanes `clear`, outvoted at block `b`'s test, are on where something is done, on
    /// either way.
    pub(super) fn work(&mut self, b: usize, t: &Test, clear: Bool, pdom: &[Vec<u64>], idom: &[usize]) -> bool {
        self.idle(b, t.some, t.none, clear, pdom, idom) == Idle::On
            || !self.leads(t.some, t.none, &pdom[b])
                && self.idle(b, t.none, t.some, clear, pdom, idom) == Idle::On
    }

    /// The mask test that ends block `b`.
    pub(super) fn test(&mut self, b: usize) -> Option<Test> {
        let p = self.p;
        let Exit::Branch { taken, not_taken } = p.blocks[b].exit else {
            return None;
        };
        if taken == not_taken {
            return None;
        }
        let last = p.blocks[b].insts.last()?;
        let w = self.when[b]?;
        let name = last.name();
        let (masks, some_taken) = match name {
            "s_cbranch_execz" | "s_cbranch_execnz" => {
                (self.key(|r| last.read(r), EXEC).map(|k| vec![k]), name.ends_with("nz"))
            }
            "s_cbranch_vccz" | "s_cbranch_vccnz" => {
                (self.key(|r| last.read(r), VCC).map(|k| vec![k]), name.ends_with("nz"))
            }
            _ => {
                let scc = last.read(Reg::Scc)?;
                self.scc_lane.get(&scc)?;
                let &(d, i) = self.defs.get(&scc)?;
                let def = &p.blocks[d].insts[i];
                let equal = def.name().starts_with("s_cmp_eq") || def.name().starts_with("s_cmpk_eq");
                (self.tested(def), (name == "s_cbranch_scc1") != equal)
            }
        };
        let (some, none) = if some_taken { (taken, not_taken) } else { (not_taken, taken) };
        let bit = if some_taken { w } else { self.b.not(w) };
        Some(Test { masks, some, none, bit })
    }

    /// The masks the instruction writing a SCC value tests.
    pub(super) fn tested(&self, def: &Inst) -> Option<Vec<Key>> {
        let Fields::Sop { dst, src, .. } = &def.fields else {
            return None;
        };
        let name = def.name();
        if name.starts_with("s_cmp") {
            return src
                .iter()
                .map(|s| match *s {
                    Operand::Scalar { code, .. } if code != NULL => {
                        Some(Some(self.key(|r| def.read(r), code)?))
                    }
                    Operand::Const(128) => Some(None),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()
                .map(|v| v.into_iter().flatten().collect());
        }
        if let Some(k) = self.key(|r| def.write(r), EXEC) {
            return Some(vec![k]);
        }
        // A wave64 mask's dwords ORed.
        if self.p.wave64
            && name == "s_or_b32"
            && let [Operand::Scalar { code: a, .. }, Operand::Scalar { code: c, .. }] = src[..]
            && let (Some(a), Some(c)) = (def.read(Reg::S(a)), def.read(Reg::S(c)))
        {
            return [(a, c), (c, a)].into_iter().find(|&k| self.masks.contains_key(&self.unwrap_key(k))).map(|k| vec![k]);
        }
        match *dst {
            Some(Operand::Scalar { code, .. }) if code != NULL => {
                let k = self.key(|r| def.write(r), code)?;
                self.masks.contains_key(&k).then(|| vec![k])
            }
            _ => None,
        }
    }

    /// Whether, for some value of what is the wave's, a lane on at the branch `t` of block `b` has
    /// its bit off (`clear`) and another of the wave has it on.
    pub(super) fn parted(
        &mut self,
        b: usize,
        t: &Test,
        clear: Bool,
        cond: &[Bool],
        differs: impl Fn(Atom) -> bool,
        idom: &[usize],
    ) -> Option<bool> {
        let keys = t.masks.as_ref()?;
        let mut parts = Vec::new();
        for &k in keys {
            let k = self.unwrap_key(k);
            let &m = self.masks.get(&k).or(self.other.get(&k))?;
            // The lanes of a mask only lanes reaching its instruction are in (`active`) need not
            // be here.
            let active = self.active.contains(&k.0);
            let made = self.def_block(k.0).filter(|&d| active && self.dominates(d, b, idom));
            // (For `proof.rs`, nor need those of any other.)
            let here = if self.prove && !active { Bool::TRUE } else { cond[made.unwrap_or(b)] };
            parts.push(self.b.and(m, here));
        }
        let any = match parts[..] {
            [m] => m,
            [a, c] => self.b.xor(a, c),
            _ => return None,
        };
        let mut vars = self.b.vars(any);
        vars.extend(self.b.vars(clear));
        let mut keep = vec![false; self.b.atoms.len()];
        for v in vars {
            // What does not differ between lanes is the wave's.
            keep[v as usize] = !differs(self.b.atoms[v as usize]);
        }
        let mut memo = Map::default();
        let any = self.b.exists(any, &keep, &mut memo);
        let clear = self.b.exists(clear, &keep, &mut memo);
        Some(self.b.and(any, clear) != Bool::FALSE)
    }

    pub(super) fn dominates(&self, a: usize, mut b: usize, idom: &[usize]) -> bool {
        loop {
            if a == b {
                return true;
            }
            let up = idom[b];
            if up == b || up == usize::MAX {
                return false;
            }
            b = up;
        }
    }

    /// Post-dominators, as bitsets over the blocks.
    pub(super) fn post_dominators(&self) -> Vec<Vec<u64>> {
        let p = self.p;
        let n = p.blocks.len();
        let succ = |b: usize| p.blocks[b].exit.successors();
        let words = n.div_ceil(64);
        let mut pdom: Vec<Vec<u64>> = (0..n)
            .map(|b| {
                let mut v = vec![if succ(b).is_empty() { 0 } else { u64::MAX }; words];
                v[b / 64] |= 1 << (b % 64);
                v
            })
            .collect();
        let mut changed = true;
        while changed {
            changed = false;
            for b in (0..n).rev() {
                let s = succ(b);
                if s.is_empty() {
                    continue;
                }
                let mut v = vec![u64::MAX; words];
                for t in s {
                    for (w, x) in v.iter_mut().zip(&pdom[t]) {
                        *w &= x;
                    }
                }
                v[b / 64] |= 1 << (b % 64);
                if v != pdom[b] {
                    pdom[b] = v;
                    changed = true;
                }
            }
        }
        pdom
    }

    /// EXEC at the end of block `b`, where the pass knows it.
    pub(super) fn exec_out(&self, mut b: usize, idom: &[usize]) -> Option<Bool> {
        let known = |k: Key| self.masks.get(&k).or(self.other.get(&k)).copied();
        loop {
            if let Some(k) = self.exec_key(b)? {
                return known(k);
            }
            let up = idom[b];
            if up == b || up == usize::MAX {
                let input = |r: Reg| self.p.inputs.iter().find(|i| i.0 == r).map(|i| i.1);
                let lo = input(Reg::S(EXEC))?;
                let hi = if self.p.wave64 { input(Reg::S(EXEC + 1)).unwrap_or(lo) } else { lo };
                return known((lo, hi));
            }
            b = up;
        }
    }

    /// EXEC's value at the end of block `b` as the block shows it (`Some(None)`: it does not);
    /// `None` where only one half is written.
    fn exec_key(&self, b: usize) -> Option<Option<Key>> {
        let block = &self.p.blocks[b];
        for inst in block.insts.iter().rev() {
            if let Some(k) = self.key(|r| inst.write(r), EXEC) {
                return Some(Some(k));
            }
            if inst.write(Reg::S(EXEC)).is_some() || inst.write(Reg::S(EXEC + 1)).is_some() {
                return None;
            }
            if let Some(k) = self.key(|r| inst.read(r), EXEC) {
                return Some(Some(k));
            }
        }
        let phi = |r: Reg| block.phis.iter().find(|f| f.reg == r).map(|f| f.value);
        let hi = Reg::S(if self.p.wave64 { EXEC + 1 } else { EXEC });
        match (phi(Reg::S(EXEC)), phi(hi)) {
            (Some(lo), Some(hi)) => Some(Some((lo, hi))),
            (None, None) => Some(None),
            _ => None,
        }
    }

    /// Whether block `a` leads to `b` before where the branch's ways meet (`pdom`, its
    /// post-dominators).
    fn leads(&self, a: usize, b: usize, pdom: &[u64]) -> bool {
        let mut seen = vec![false; self.p.blocks.len()];
        let mut stack = vec![a];
        while let Some(x) = stack.pop() {
            if x == b {
                return true;
            }
            if !has(pdom, x) && !std::mem::replace(&mut seen[x], true) {
                stack.extend(self.p.blocks[x].exit.successors());
            }
        }
        false
    }

    /// Whether a lane of `lanes`, sent by the branch of block `q` to `start` by the console's wave,
    /// does nothing up to block `stop`, which every path from there comes to, and brings there
    /// what it would straight from the branch.
    ///
    /// Its EXEC bit must be off at each instruction that does something; then its VGPRs are as
    /// they were. The masks and scalars read later that the two ways bring must be the same: a
    /// mask's bit is followed through scalar operations ([`Bit`]), from what it is in `lanes` at
    /// the branch.
    fn idle(
        &mut self,
        q: usize,
        start: usize,
        stop: usize,
        lanes: Bool,
        pdom: &[Vec<u64>],
        idom: &[usize],
    ) -> Idle {
        if lanes == Bool::FALSE || self.b.overflow {
            return Idle::Yes;
        }
        let p = self.p;
        if start == stop {
            return Idle::No;
        }
        // Where the two ways do not lead to one another, only whether the lanes have work on this
        // one, up to where they meet, or the branch again.
        let met = has(&pdom[start], stop);
        let ends = |t: usize| t == stop || !met && (t == q || has(&pdom[q], t));
        let mut region = vec![false; p.blocks.len()];
        let mut stack = vec![start];
        while let Some(b) = stack.pop() {
            if ends(b) || std::mem::replace(&mut region[b], true) {
                continue;
            }
            stack.extend(p.blocks[b].exit.successors());
        }
        let blocks = self.order.iter().copied().filter(|&b| region[b]).collect();
        let exec = self.exec_out(q, idom).unwrap_or(Bool::TRUE);
        let on = self.prove && self.b.implies(lanes, exec);
        let (bits, pairs) = Default::default();
        let mut walk = Walk { q, start, lanes, on, idom, region, bits, blocks, pairs, at: None };
        // Every bit the region makes, to a fixpoint from `Top`.
        for _ in 0..64 {
            let mut changed = false;
            for k in 0..walk.blocks.len() {
                let b = walk.blocks[k];
                changed |= self.walk_block(&mut walk, b);
            }
            if self.b.overflow {
                return self.unknown();
            }
            if !changed {
                return match self.idle_region(&mut walk, stop) {
                    Idle::Yes if !met => Idle::No,
                    i => i,
                };
            }
        }
        self.unknown()
    }

    /// What a walk that cannot tell says: for `proof.rs`, that the lanes may have work.
    fn unknown(&self) -> Idle {
        if self.prove { Idle::On } else { Idle::No }
    }

    fn idle_region(&mut self, w: &mut Walk, stop: usize) -> Idle {
        let p = self.p;
        for k in 0..w.blocks.len() {
            let b = w.blocks[k];
            w.at = Some(b);
            // A whole-wave section (a reduction) runs in every lane, off or not.
            let sections: Vec<_> = crate::emit::section_ranges(p, b).collect();
            for (i, inst) in p.blocks[b].insts.iter().enumerate() {
                if sections.iter().any(|r| r.contains(&i)) {
                    continue;
                }
                if whole(inst) {
                    return self.unknown();
                }
                let vector = !matches!(inst.fields, Fields::Sop { .. } | Fields::Sopp { .. } | Fields::Smem { .. });
                let written = inst.writes.iter().any(|x| matches!(x.0, Reg::V(_)))
                    && inst.name() != "v_writelane_b32";
                // (For `proof.rs`, too: a compare, a first-lane read, whose result has the lanes in.)
                let others = self.prove && inst.name() != "v_readlane_b32";
                if !(vector && (written || effect(inst) || others)) {
                    continue;
                }
                let Some(key) = self.key(|r| inst.read(r), EXEC) else { return self.unknown() };
                match self.walk_bit(w, key) {
                    Bit::Is(x) if self.b.and(x, w.lanes) == Bool::FALSE => {}
                    Bit::Is(x) if self.b.implies(w.lanes, x) => return Idle::On,
                    _ => return self.unknown(),
                }
            }
        }
        w.at = None;
        // What is read past the region, or in it on a later visit.
        let mut live: Set<Value> = Set::default();
        let mut later: Vec<Value> = Vec::new();
        for (b, block) in p.blocks.iter().enumerate().filter(|&(b, _)| self.index[b] != usize::MAX) {
            let reads = block.insts.iter().flat_map(|i| i.reads.iter().map(|r| r.1));
            let phis = block.phis.iter().flat_map(|f| f.args.iter().copied());
            if !w.region[b] {
                later.extend(reads);
            } else {
                later.extend(reads.chain(phis).filter(|&v| self.def_block(v).is_some_and(|d| !w.region[d])));
            }
        }
        while let Some(v) = later.pop() {
            if live.insert(v)
                && let Some(&(b, i)) = self.phis.get(&v)
                && !w.region[b]
            {
                later.extend(p.blocks[b].phis[i].args.iter().copied());
            }
        }
        // Made in the region and read past it (its blocks dominate the branch): the lane's, as it
        // leaves, and the one the console's last visit makes.
        let made: Vec<(Reg, Value)> = w
            .blocks
            .iter()
            .flat_map(|&b| {
                let block = &p.blocks[b];
                let phis = block.phis.iter().map(|f| (f.reg, f.value));
                phis.chain(block.insts.iter().flat_map(|i| i.writes.iter().copied()))
            })
            .filter(|(r, v)| !matches!(r, Reg::V(_)) && live.contains(v))
            .collect();
        let mut idle = Idle::Yes;
        for (_, v) in made {
            let Some(&(b, _)) = self.defs.get(&v).or(self.phis.get(&v)) else { return self.unknown() };
            // Read through a join at the stop only: compared there.
            if b != w.q && !self.dominates(b, w.q, w.idom) {
                continue;
            }
            if !self.kept(w, v) {
                if w.on || self.on_in(w, b) {
                    return Idle::On;
                }
                self.skewed.insert(v);
                idle = Idle::No;
            }
        }
        // Where the ways meet past both, what this one makes is not what the other brings.
        for (_, block) in p.blocks.iter().enumerate().filter(|&(b, _)| b != stop && !w.region[b]) {
            for f in block.phis.iter().filter(|f| !matches!(f.reg, Reg::V(_)) && live.contains(&f.value)) {
                let made = |v: Value| self.def_block(v).is_some_and(|d| w.region[d]);
                if block.preds.iter().zip(&f.args).any(|(&q, &a)| w.region[q] && made(a)) {
                    if w.on {
                        return Idle::On;
                    }
                    self.skewed.insert(f.value);
                }
            }
        }
        let Some(block) = p.blocks.get(stop) else { return idle };
        for (i, phi) in block.phis.iter().enumerate() {
            if matches!(phi.reg, Reg::V(_)) || !live.contains(&phi.value) {
                continue;
            }
            let from = |k: usize| w.region[block.preds[k]] || block.preds[k] == w.q;
            let args: Vec<usize> = (0..block.preds.len()).filter(|&k| from(k)).collect();
            if args.iter().all(|&k| phi.args[k] == phi.args[args[0]]) {
                continue;
            }
            // The other half of the register's pair.
            let pair = self.pair_of(block, i).filter(|_| !self.number(phi.value));
            let mut now = Bit::Top;
            for &k in &args {
                let Some(key) = pair.map(|(lo, hi)| (block.phis[lo].args[k], block.phis[hi].args[k])) else {
                    now = Bit::Unknown;
                    break;
                };
                if block.preds[k] == w.q {
                    let x = self.bit_now(key);
                    now = self.join_bits(w, now, x);
                }
                if w.region[block.preds[k]] {
                    let x = self.walk_bit(w, key);
                    now = self.join_bits(w, now, x);
                }
            }
            if !matches!(now, Bit::Is(_)) {
                // Made where the lanes are on: theirs on the way they do not take.
                if args.iter().any(|&k| {
                    self.def_block(phi.args[k]).is_some_and(|d| w.region[d] && (w.on || self.on_in(w, d)))
                }) {
                    return Idle::On;
                }
                self.skewed.insert(phi.value);
                idle = Idle::No;
            }
        }
        idle
    }

    /// Whether the lanes of the walk are on at the end of the region's block `b`.
    fn on_in(&mut self, w: &Walk, mut b: usize) -> bool {
        let exec = loop {
            if !w.region[b] {
                break self.exec_out(b, w.idom).map_or(Bit::Unknown, Bit::Is);
            }
            match self.exec_key(b) {
                Some(Some(k)) => break self.walk_bit(w, k),
                Some(None) if w.idom[b] != b && w.idom[b] != usize::MAX => b = w.idom[b],
                _ => break Bit::Unknown,
            }
        };
        matches!(exec, Bit::Is(x) if self.b.implies(w.lanes, x))
    }

    /// The phis of the register pair phi `i` of `block` is a dword of.
    fn pair_of(&self, block: &crate::ir::Block, i: usize) -> Option<(usize, usize)> {
        let Reg::S(code) = block.phis[i].reg else { return None };
        if !self.p.wave64 {
            return Some((i, i));
        }
        let of = |c: u8| block.phis.iter().position(|f| f.reg == Reg::S(c));
        if code % 2 == 0 { Some((i, of(code + 1)?)) } else { Some((of(code - 1)?, i)) }
    }

    /// For `proof.rs`: whether `v` is no mask but the number each lane brings, whatever its bit.
    fn number(&self, v: Value) -> bool {
        self.prove && !self.masks.keys().any(|k| k.0 == v || k.1 == v)
    }

    /// Whether the value `v` a region's block makes, and that a block past it reads, is in the
    /// lanes of the walk what it was as they left.
    fn kept(&mut self, w: &mut Walk, v: Value) -> bool {
        let key = if !self.p.wave64 {
            Some((v, v))
        } else {
            // The pair `v` is a dword of.
            w.pairs.get(&v).copied()
        };
        let Some(key) = key else { return false };
        let a = self.bit_now(key);
        let b = self.walk_bit(w, key);
        a != Bit::Top && b != Bit::Top && matches!(self.join_bits(w, a, b), Bit::Is(_))
    }

    /// A mask's bit at the branch itself, in the lanes that reach it.
    fn bit_now(&mut self, k: Key) -> Bit {
        match self.masks.get(&k).or(self.other.get(&k)) {
            Some(&m) if !self.has_opaque(m) => Bit::Is(m),
            _ if self.source(k) != k => self.bit_now(self.source(k)),
            _ => match (self.const32(k.0), self.const32(k.1)) {
                (Some(lo), Some(hi)) => {
                    let v = u64::from(lo) | u64::from(hi) << 32;
                    Bit::Is(self.constant(v))
                }
                _ => Bit::Unknown,
            },
        }
    }

    fn made_in(&self, w: &Walk, k: Key) -> bool {
        [k.0, k.1]
            .iter()
            .any(|v| self.defs.get(v).or(self.phis.get(v)).is_some_and(|&(b, _)| w.region[b]))
    }

    /// The bit of a mask an instruction of the region reads: what the walk makes, and, for one
    /// made there before the branch too, what it was then.
    fn walk_bit(&mut self, w: &Walk, k: Key) -> Bit {
        let u = if self.made_in(w, k) { self.source(k) } else { k };
        if !self.made_in(w, u) {
            return self.bit_now(u);
        }
        if !self.one_write(u) {
            return Bit::Unknown;
        }
        let next = w.bits.get(&u).copied().unwrap_or(Bit::Top);
        // Read, on a way that does not make it again, as it was at the branch.
        let before = self
            .def_block(u.0)
            .is_some_and(|b| w.start != b && self.dominates(b, w.start, w.idom));
        if before && !(self.prove && self.remade(w, u.0)) {
            let now = self.bit_now(u);
            return self.join_bits(w, now, next);
        }
        next
    }

    /// Whether every way through the region to the block that reads makes `v` again first.
    fn remade(&self, w: &Walk, v: Value) -> bool {
        let (Some(d), Some(at)) = (self.def_block(v), w.at) else { return false };
        let mut seen = vec![false; w.region.len()];
        let mut stack = vec![w.start];
        while let Some(b) = stack.pop() {
            if b == d || !w.region[b] || std::mem::replace(&mut seen[b], true) {
                continue;
            }
            if b == at {
                return false;
            }
            stack.extend(self.p.blocks[b].exit.successors());
        }
        true
    }

    /// Whether one instruction, or one block's joins, write both dwords.
    fn one_write(&self, k: Key) -> bool {
        match (self.phis.get(&k.0), self.phis.get(&k.1)) {
            (Some(&(b, i)), Some(&(c, j))) => {
                b == c && self.pair_of(&self.p.blocks[b], i) == Some((i, j))
            }
            (None, None) => self.defs.contains_key(&k.0) && self.defs.get(&k.0) == self.defs.get(&k.1),
            _ => false,
        }
    }

    /// `k` through copies and spills read back, each dword on its own.
    fn source(&self, mut k: Key) -> Key {
        for _ in 0..16 {
            let next = (
                self.unwrap_half_step(k.0).unwrap_or(k.0),
                self.unwrap_half_step(k.1).unwrap_or(k.1),
            );
            if next == k {
                break;
            }
            k = next;
        }
        k
    }

    pub(super) fn def_block(&self, v: Value) -> Option<usize> {
        self.defs.get(&v).or(self.phis.get(&v)).map(|x| x.0)
    }

    fn join_bits(&mut self, w: &Walk, a: Bit, b: Bit) -> Bit {
        match (a, b) {
            (Bit::Top, x) | (x, Bit::Top) => x,
            (Bit::Is(x), Bit::Is(y)) => {
                let d = self.b.xor(x, y);
                if self.b.and(d, w.lanes) == Bool::FALSE { Bit::Is(x) } else { Bit::Unknown }
            }
            _ => Bit::Unknown,
        }
    }

    fn walk_block(&mut self, w: &mut Walk, b: usize) -> bool {
        let p = self.p;
        let block = &p.blocks[b];
        let mut changed = false;
        let mut set = |w: &mut Walk, k: Key, x: Bit| {
            w.pairs.insert(k.0, k);
            w.pairs.insert(k.1, k);
            if x != Bit::Top && w.bits.get(&k) != Some(&x) {
                // Down only: a bit once unknown stays so.
                if w.bits.get(&k) == Some(&Bit::Unknown) {
                    return;
                }
                w.bits.insert(k, x);
                changed = true;
            }
        };
        for i in 0..block.phis.len() {
            let Some((lo, hi)) = self.pair_of(block, i).filter(|x| x.0 == i) else {
                continue;
            };
            let k = (block.phis[lo].value, block.phis[hi].value);
            let mut x = Bit::Top;
            for (n, &pred) in block.preds.iter().enumerate() {
                let a = (block.phis[lo].args[n], block.phis[hi].args[n]);
                if pred == w.q && b == w.start {
                    let now = self.bit_now(a);
                    x = self.join_bits(w, x, now);
                }
                if w.region[pred] {
                    w.at = Some(pred);
                    let next = self.walk_bit(w, a);
                    x = self.join_bits(w, x, next);
                }
            }
            let x = self.lower_bit(w, k, x);
            set(w, k, x);
        }
        w.at = Some(b);
        for inst in &block.insts {
            let scalar = matches!(inst.fields, Fields::Sop { .. });
            let mut out: Vec<(Key, Bit)> = Vec::new();
            let mut done: Set<u8> = Set::default();
            for &(r, _) in &inst.writes {
                let Reg::S(code) = r else { continue };
                if done.contains(&code) {
                    continue;
                }
                let Some(k) = self.key(|r| inst.write(r), code) else { continue };
                done.insert(code + u8::from(p.wave64));
                let x = if scalar {
                    self.walk_sop(w, inst, code)
                } else if matches!(inst.fields, Fields::Valu(_)) {
                    // A compare's or a carry's lanes are EXEC's.
                    match self.key(|r| inst.read(r), EXEC).map(|e| self.walk_bit(w, e)) {
                        Some(Bit::Top) => Bit::Top,
                        Some(Bit::Is(e)) if self.b.and(e, w.lanes) == Bool::FALSE => Bit::Is(Bool::FALSE),
                        _ => Bit::Unknown,
                    }
                } else {
                    Bit::Unknown
                };
                out.push((k, x));
            }
            for (k, x) in out {
                let x = self.lower_bit(w, k, x);
                set(w, k, x);
            }
        }
        changed
    }

    /// `x` no higher than what `k` was found before.
    fn lower_bit(&mut self, w: &Walk, k: Key, x: Bit) -> Bit {
        match w.bits.get(&k) {
            Some(&was) => self.join_bits(w, was, x),
            None => x,
        }
    }

    /// The bit a scalar operation of the region gives register `code` (or EXEC).
    fn walk_sop(&mut self, w: &Walk, inst: &Inst, code: u8) -> Bit {
        let Fields::Sop { src, .. } = &inst.fields else { return Bit::Unknown };
        let width = if self.p.wave64 { "_b64" } else { "_b32" };
        let Some(op) = inst.name().strip_prefix("s_").and_then(|n| n.strip_suffix(width)) else {
            return Bit::Unknown;
        };
        let (save, f) = match (op.strip_suffix("_saveexec"), op.strip_suffix("_wrexec")) {
            (Some(f), _) => (Some(true), f),
            (_, Some(f)) => (Some(false), f),
            _ => (None, op),
        };
        let arg = |l: &mut Self, n: usize| match src.get(n) {
            Some(&Operand::Scalar { code: NULL, .. }) => Bit::Is(Bool::FALSE),
            Some(&Operand::Scalar { code, .. }) => match l.key(|r| inst.read(r), code) {
                Some(k) => l.walk_bit(w, k),
                None => Bit::Unknown,
            },
            Some(&Operand::Const(c @ 128..=208)) => {
                let v = if c <= 192 { i64::from(c) - 128 } else { 192 - i64::from(c) };
                Bit::Is(l.constant(v as u64))
            }
            Some(&Operand::Literal(x)) => Bit::Is(l.constant(u64::from(x))),
            _ => Bit::Unknown,
        };
        let exec = |l: &mut Self| match l.key(|r| inst.read(r), EXEC) {
            Some(k) => l.walk_bit(w, k),
            None => Bit::Unknown,
        };
        if save == Some(true) && code != EXEC {
            return exec(self);
        }
        let (a, c) = match (save, f) {
            (Some(_), _) => (arg(self, 0), exec(self)),
            (None, "mov") => return arg(self, 0),
            (None, "not") => {
                return match arg(self, 0) {
                    Bit::Is(x) => Bit::Is(self.b.not(x)),
                    x => x,
                };
            }
            (None, "cselect") => {
                let (a, c) = (arg(self, 0), arg(self, 1));
                return self.join_bits(w, a, c);
            }
            (None, "and" | "or" | "xor" | "andn2" | "orn2" | "nand" | "nor" | "xnor") => {
                (arg(self, 0), arg(self, 1))
            }
            _ => return Bit::Unknown,
        };
        let is = |l: &mut Self, x: Bit, want: Bool| match x {
            Bit::Is(x) => {
                let d = l.b.xor(x, want);
                l.b.and(d, w.lanes) == Bool::FALSE
            }
            _ => false,
        };
        // One operand decides.
        let (zero, one) = (Bool::FALSE, Bool::TRUE);
        match f {
            "and" if is(self, a, zero) || is(self, c, zero) => return Bit::Is(zero),
            "or" if is(self, a, one) || is(self, c, one) => return Bit::Is(one),
            "andn2" if is(self, a, zero) || is(self, c, one) => return Bit::Is(zero),
            "andn1" if is(self, a, one) || is(self, c, zero) => return Bit::Is(zero),
            "orn2" if is(self, a, one) || is(self, c, zero) => return Bit::Is(one),
            "orn1" if is(self, a, zero) || is(self, c, one) => return Bit::Is(one),
            "nand" if is(self, a, zero) || is(self, c, zero) => return Bit::Is(one),
            "nor" if is(self, a, one) || is(self, c, one) => return Bit::Is(zero),
            _ => {}
        }
        match (a, c) {
            (Bit::Top, _) | (_, Bit::Top) => Bit::Top,
            (Bit::Is(a), Bit::Is(c)) => self.combine(f, a, c).map_or(Bit::Unknown, Bit::Is),
            _ => Bit::Unknown,
        }
    }

    /// The old values of the VGPRs instruction `i` of block `b` writes that it reads only to keep
    /// them in the lanes off.
    pub(super) fn old_reads(&self, b: usize, i: usize) -> Vec<Value> {
        let p = self.p;
        let inst = &p.blocks[b].insts[i];
        let mut old: Vec<(Reg, Value)> = inst
            .reads
            .iter()
            .copied()
            .filter(|(r, _)| matches!(r, Reg::V(_)) && inst.write(*r).is_some())
            .collect();
        if !old.is_empty() {
            let operands = crate::ir::operand_reads(p, 256, inst);
            old.retain(|(r, _)| !operands.contains(r));
        }
        old.into_iter().map(|x| x.1).collect()
    }

    /// The values a wave's lanes hold differently, as far as what they are made from shows: the
    /// vector inputs; what reads or writes other lanes, interpolates or returns from an atomic;
    /// a register written with EXEC off in some lanes, by a compare of such values; and what is
    /// made from one. Not joins of different values for being so.
    fn apart(&mut self, cond: &[Bool], execs: &Execs) -> Set<Value> {
        let p = self.p;
        let mut olds: Vec<Vec<Vec<Value>>> = Vec::with_capacity(p.blocks.len());
        for (b, block) in p.blocks.iter().enumerate() {
            let mut of = Vec::with_capacity(block.insts.len());
            for i in 0..block.insts.len() {
                of.push(self.old_reads(b, i));
            }
            olds.push(of);
        }
        let masks: Map<Value, Bool> = self.masks.iter().map(|(k, &m)| (k.0, m)).collect();
        let parts = |l: &Self, m: Bool, apart: &Set<Value>| {
            l.b.support(m).iter().any(|a| matches!(a, Atom::Lane(c) if apart.contains(c)))
        };
        let mut apart: Set<Value> =
            p.inputs.iter().filter(|i| matches!(i.0, Reg::V(_))).map(|i| i.1).collect();
        loop {
            let size = apart.len();
            for (b, block) in p.blocks.iter().enumerate() {
                for phi in &block.phis {
                    if matches!(phi.reg, Reg::V(_)) && phi.args.iter().any(|a| apart.contains(a)) {
                        apart.insert(phi.value);
                    }
                }
                for (i, inst) in block.insts.iter().enumerate() {
                    if matches!(inst.fields, Fields::Sop { .. } | Fields::Sopp { .. } | Fields::Smem { .. }) {
                        continue;
                    }
                    let name = inst.name();
                    let own = lanes_work(inst);
                    let reads = inst.reads.iter().any(|&(r, x)| match r {
                        Reg::V(_) => apart.contains(&x) && !olds[b][i].contains(&x),
                        Reg::S(EXEC | 127) | Reg::Scc => false,
                        Reg::S(_) => {
                            masks.get(&x).is_some_and(|&m| parts(self, m, &apart))
                        }
                    });
                    // Some lanes keep an old value.
                    let kept = !olds[b][i].is_empty()
                        && execs[b][i].is_some_and(|e| {
                            let n = self.b.not(e);
                            self.b.and(cond[b], n) != Bool::FALSE && parts(self, e, &apart)
                        });
                    let lanes = matches!(name, "v_readlane_b32" | "v_readfirstlane_b32");
                    if !lanes && (own || reads || kept) {
                        apart.extend(inst.writes.iter().filter(|w| matches!(w.0, Reg::V(_))
                            || (own || reads) && matches!(w.0, Reg::S(_))).map(|w| w.1));
                    }
                }
            }
            if apart.len() == size {
                return apart;
            }
        }
    }
}

/// Whether an instruction gives each lane a value of its own.
pub(super) fn lanes_work(inst: &Inst) -> bool {
    let name = inst.name();
    name.contains("atomic")
        || match &inst.fields {
            Fields::Valu(x) => {
                x.dpp.is_some()
                    || ["v_mbcnt", "v_writelane", "v_permlane", "v_interp"].iter().any(|n| name.starts_with(n))
            }
            Fields::Vintrp { .. } => true,
            Fields::Ds { .. } => name.contains("swizzle") || name.contains("permute"),
            _ => false,
        }
}

/// A walk of the blocks between a branch and where its ways meet ([`Lanes::idle`]).
struct Walk<'a> {
    q: usize,
    start: usize,
    lanes: Bool,
    /// For `proof.rs`: they are on at the branch, so any mask or scalar that comes out of the walk
    /// another than it went in counts.
    on: bool,
    idom: &'a [usize],
    region: Vec<bool>,
    bits: Map<Key, Bit>,
    /// The region's blocks, in reverse postorder.
    blocks: Vec<usize>,
    /// The pair each dword the region makes is of.
    pairs: Map<Value, Key>,
    /// The block that reads, where one does.
    at: Option<usize>,
}

#[cfg(test)]
mod votes_tests;
