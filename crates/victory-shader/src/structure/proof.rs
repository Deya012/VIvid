//! Whether the per-lane form of a compute program is shown to give the console's values.
//!
//! [`structure`] follows one lane. The console's wave has one program counter and one set of
//! scalar registers, so the two differ where a lane skips code the wave runs and would have done
//! something there ([`Lanes::branches`], [`Lanes::on_again`]), where a wave64 mask's dwords are
//! written apart ([`Lanes::halves`]), where a mask's number is taken from the lanes that are there
//! while others are not, or that skipped a change to it ([`Lanes::absent`]), and where `s_wqm`
//! leaves lanes out ([`Lanes::quads`]). `emit` translates a program not shown to be free of all four
//! in lockstep, where that takes it, and keeps the per-lane form where it does not.
//!
//! A proof may fail for a program that is right: a branch on a loaded value the compiler took for
//! uniform, say. That costs speed, not values.

use super::votes::lanes_work;
use super::*;

impl Lanes<'_> {
    /// The offset of the first instruction found not shown, and why.
    pub(super) fn unproved(&mut self, cond: &[Bool], execs: &Execs) -> Option<(usize, &'static str)> {
        let mut loops = self.loops();
        let early: Map<_, _> =
            loops.iter().filter(|l| self.left_early(l.1)).map(|(&h, of)| (h, of.clone())).collect();
        // Those lanes leave at different times, and those only some of the lanes come to.
        loops.retain(|h, _| early.contains_key(h) || cond[*h] != Bool::TRUE);
        let pdom = self.post_dominators();
        let idom = crate::ir::idoms(&self.p.blocks, &self.order, &self.index);
        let on_again = self.on_again(cond, &pdom, &idom);
        let left = self.absent(&loops, false);
        on_again
            .or_else(|| self.branches(cond, execs, &left, &early, &pdom, &idom))
            .map(|at| (at, "a branch lanes may take apart"))
            .or_else(|| self.halves(execs).map(|at| (at, "a mask whose dwords are written apart")))
            .or_else(|| {
                let lacks = || {
                    let lacks = self.partial.then(|| self.absent(&Map::default(), true))?;
                    // (Console flow, where a part-full group may go, ballots every mask where it is
                    // written, and the lanes such a group lacks count in a test of the mask too.)
                    self.number_of(true, |v, _| lacks.contains(&v) && self.masks.keys().any(|k| k.0 == v))
                        .or_else(|| self.scc_of(true, &lacks, |_, _| false))
                };
                // Past the loop, each lane has the number of its own last trip.
                let past = |v: Value, b: usize| {
                    let d = self.def_block(v);
                    early.values().any(|of| !of.contains(&b) && d.is_some_and(|d| of.contains(&d)))
                };
                // (A join is balloted where its lanes are, from the bit each brings.)
                let skewed = if self.skewed.is_empty() { Set::default() } else { self.absent(&Map::default(), false) };
                let joined = |v| skewed.contains(&v) && self.phis.contains_key(&v) && self.masks.keys().any(|k| k.0 == v);
                let missed = |v, b| self.active.contains(&v) && (left.contains(&v) || past(v, b)) || joined(v);
                self.number_of(false, missed)
                    .or_else(|| self.scc_of(false, &left, past))
                    .or_else(lacks)
                    .map(|at| (at, "a mask's number may miss lanes that are not there"))
            })
            .or_else(|| self.quads().map(|at| (at, "whole quads, taken as all lanes")))
            .or_else(|| self.b.overflow.then_some((0, "too large to tell")))
    }

    /// An `s_wqm` that may leave lanes out. Only lockstep has their bits.
    fn quads(&self) -> Option<usize> {
        let part = |v| self.masks.iter().any(|(k, &m)| k.0 == v && self.b.support(m).contains(&Atom::Quad(v)));
        let mut insts = self.order.iter().flat_map(|&b| &self.p.blocks[b].insts);
        insts.find(|i| i.writes.iter().any(|w| part(w.1))).map(|i| i.machine.offset)
    }

    /// A branch left to each lane where a lane off there may be on again past it with work to do
    /// (`votes.rs` looks where the ways meet at one of the two). Finds what else the wave leaves
    /// changed for such lanes (`skewed`).
    fn on_again(&mut self, cond: &[Bool], pdom: &[Vec<u64>], idom: &[usize]) -> Option<usize> {
        let p = self.p;
        for (b, block) in p.blocks.iter().enumerate() {
            if self.wide.contains(&b) || self.forced.contains(&b) || self.index[b] == usize::MAX {
                continue;
            }
            let Some(t) = self.test(b) else { continue };
            let exec = self.exec_out(b, idom).unwrap_or(Bool::TRUE);
            let (ne, nb) = (self.b.not(exec), self.b.not(t.bit));
            let off = self.b.and(cond[b], ne);
            let off = self.b.and(off, nb);
            if self.work(b, &t, off, pdom, idom) {
                return block.insts.last().map(|i| i.machine.offset);
            }
        }
        None
    }

    /// A branch left to each lane where a lane may be outvoted with work to do: on there, its bit
    /// may be off while another's is on (their masks are made from what may differ between lanes,
    /// [`Lanes::own`], or hold lanes that are not there, `absent`), and it is not shown to be off
    /// wherever something is done on the way the console's wave takes, or to be off on its own way
    /// ([`Lanes::idle`]).
    ///
    /// Guess: registers a region leaves changed for the lanes that are off in it do not count (but
    /// for a mask read as a number, `skewed`). The title's compiler reuses registers so
    /// (`CS_RTShadowTrace32HQ_TiledFarOnly`): what those lanes then read they do not need. See
    /// `docs/native-host.md`, "Programs that translated lane by lane".
    fn branches(
        &mut self,
        cond: &[Bool],
        execs: &Execs,
        absent: &Set<Value>,
        early: &Map<usize, Set<usize>>,
        pdom: &[Vec<u64>],
        idom: &[usize],
    ) -> Option<usize> {
        let p = self.p;
        let mut own = None;
        for b in 0..p.blocks.len() {
            if self.forced.contains(&b) || self.index[b] == usize::MAX {
                continue;
            }
            let Some(t) = self.test(b) else { continue };
            let at = p.blocks[b].insts.last().map(|i| i.machine.offset);
            if self.wide.contains(&b) {
                // The wave's already, by a ballot of the lanes that are there.
                if t.masks.iter().flatten().any(|k| absent.contains(&k.0) && self.active.contains(&k.0)) {
                    return at;
                }
                continue;
            }
            let exec = self.exec_out(b, idom).unwrap_or(Bool::TRUE);
            let nb = self.b.not(t.bit);
            let on = self.b.and(cond[b], exec);
            let clear = self.b.and(on, nb);
            let outvoted = clear != Bool::FALSE && {
                let own = own.get_or_insert_with(|| self.own(cond, execs, early));
                t.masks.iter().flatten().any(|k| absent.contains(&k.0))
                    || self.parted(b, &t, clear, cond, |a| own.lanes(a, b), idom) != Some(false)
            };
            if outvoted && self.work(b, &t, clear, pdom, idom) {
                return at;
            }
        }
        None
    }

    /// Where a lane takes its bit of a wave64 mask whose dwords are not one 64-bit value, or of one
    /// made from it, or a number is made of such bits: the low dword alone stands for the mask
    /// here, and gives the bit of another.
    fn halves(&self, execs: &Execs) -> Option<usize> {
        let p = self.p;
        if !p.wave64 {
            return None;
        }
        let mut bits: Map<Value, Bool> = Map::default();
        let (mut both, mut halved): (Set<Value>, Set<Value>) = Default::default();
        for (&k, &m) in self.masks.iter().chain(&self.other) {
            // Known by its low dword, which another mask has too.
            if *bits.entry(k.0).or_insert(m) != m {
                both.insert(k.0);
            }
            // Known by one of its dwords only.
            let alone = |a: &Atom| matches!(a, Atom::Opaque(v) | Atom::Phi(v) if *v == k.0 || *v == k.1);
            if self.b.support(m).iter().any(alone) && self.split(k) {
                halved.extend([k.0, k.1]);
            }
        }
        halved.extend(&both);
        if halved.is_empty() {
            return None;
        }
        // And a join such a mask comes to, or one made from it.
        loop {
            let size = halved.len();
            for k in self.masks.keys().chain(self.other.keys()) {
                let from = |a: &Value| halved.contains(a) || bits.get(a).is_some_and(|&m| self.made_of(m, &halved));
                if self.phis.get(&k.0).is_some_and(|&(b, i)| p.blocks[b].phis[i].args.iter().any(from)) {
                    halved.extend([k.0, k.1]);
                }
            }
            if halved.len() == size {
                break;
            }
        }
        let of = |m: Bool| self.made_of(m, &halved);
        for &b in &self.order {
            for (inst, exec) in p.blocks[b].insts.iter().zip(&execs[b]) {
                let test = || inst.read(Reg::Scc).and_then(|v| self.scc_lane.get(&v)).is_some_and(|&m| of(m));
                let takes = match &inst.fields {
                    Fields::Sop { .. } => test(),
                    // (Branches: `branches`, where such a bit counts as the lane's own.)
                    Fields::Smem { .. } | Fields::Sopp { .. } => false,
                    Fields::Valu(v) if inst.name().starts_with("v_cndmask") || inst.name().contains("_co_ci_") => {
                        let code = match v.src.get(2) {
                            Some(&Operand::Scalar { code, .. }) => code,
                            _ => VCC,
                        };
                        exec.is_some_and(of)
                            || self.key(|r| inst.read(r), code).is_some_and(|k| {
                                halved.contains(&k.0) || bits.get(&k.0).is_some_and(|&m| of(m))
                            })
                    }
                    _ => exec.is_some_and(of),
                };
                if takes {
                    return Some(inst.machine.offset);
                }
            }
        }
        // (A mask known only as its own number is read as that.)
        self.number_of(false, |v, _| {
            both.contains(&v)
                || bits.get(&v).is_some_and(|&m| of(m) && !self.b.support(m).contains(&Atom::Opaque(v)))
        })
    }

    /// Whether `m` is made of a mask of `of`.
    fn made_of(&self, m: Bool, of: &Set<Value>) -> bool {
        self.b.support(m).iter().any(|&a| match a {
            Atom::Opaque(v) | Atom::Phi(v) | Atom::Vote(v) | Atom::Quad(v) => of.contains(&v),
            Atom::OpaquePair(v, _) | Atom::PairPhi(v, _) => of.contains(&v),
            Atom::Any(m) => self.made_of(m, of),
            _ => false,
        })
    }

    /// Where SCC is made that something reads and that says whether a mask of `absent` has a lane.
    /// `branches`: a branch too, which [`Lanes::branches`] looks at otherwise. `past`: whether a value
    /// read in a block is each lane's own there.
    fn scc_of(&self, branches: bool, absent: &Set<Value>, past: impl Fn(Value, usize) -> bool) -> Option<usize> {
        let p = self.p;
        let mut read: Vec<(Value, usize)> = Vec::new();
        for (at, inst) in self.order.iter().flat_map(|&b| p.blocks[b].insts.iter().map(move |i| (b, i))) {
            if let Some(v) = inst.read(Reg::Scc)
                && (branches || !matches!(inst.fields, Fields::Sopp { .. }) || past(v, at))
            {
                read.push((v, at));
            }
        }
        let mut seen: Set<(Value, usize)> = Set::default();
        while let Some((v, at)) = read.pop() {
            if !seen.insert((v, at)) {
                continue;
            }
            if let Some(&(b, i)) = self.phis.get(&v) {
                read.extend(p.blocks[b].phis[i].args.iter().map(|&a| (a, b)));
            } else if self.scc_lane.contains_key(&v)
                && let Some(&(b, i)) = self.defs.get(&v)
                && let def = &p.blocks[b].insts[i]
                && (past(v, at) || self.tested(def).is_none_or(|t| t.iter().any(|k| absent.contains(&k.0))))
            {
                return Some(def.machine.offset);
            }
        }
        None
    }

    /// Follows each number the program reads back to what it is made from, and gives the offset of
    /// the first value for which `found` holds, asked with its low dword and a block that reads it.
    /// `branches`: a branch on a mask reads its number too. (Its other tests: `scc_of`.)
    fn number_of(&self, branches: bool, found: impl Fn(Value, usize) -> bool) -> Option<usize> {
        let p = self.p;
        let lows: Map<Value, Value> = self.masks.keys().flat_map(|k| [(k.0, k.0), (k.1, k.0)]).collect();
        let mut seen: Set<(Value, usize)> = Set::default();
        let mut read: Vec<(Value, usize)> = Vec::new();
        for (at, inst) in self.order.iter().flat_map(|&b| p.blocks[b].insts.iter().map(move |i| (b, i))) {
            let name = inst.name();
            let test = inst.write(Reg::Scc).is_some_and(|v| self.scc_lane.contains_key(&v));
            let number = match &inst.fields {
                Fields::Sop { .. } if test => false,
                Fields::Sop { .. } => {
                    !inst.writes.iter().any(|(r, v)| matches!(r, Reg::S(_)) && lows.contains_key(v))
                }
                Fields::Sopp { .. } => branches,
                Fields::Valu(_) => true,
                _ => false,
            };
            if number {
                // (The mask of a select or a carry in gives each lane its bit.)
                let bits = name.starts_with("v_cndmask") || name.contains("_co_ci_");
                let whole = |r: Reg| match (&inst.fields, r) {
                    (Fields::Valu(v), Reg::S(r)) if bits => {
                        v.src.iter().take(2).any(|s| matches!(s, Operand::Scalar { code, .. } if *code == r))
                    }
                    (Fields::Valu(_), Reg::S(EXEC | 127)) => false,
                    _ => matches!(r, Reg::S(_)),
                };
                read.extend(inst.reads.iter().filter(|r| whole(r.0)).map(|r| (r.1, at)));
            }
        }
        while let Some((v, at)) = read.pop() {
            let v = lows.get(&v).copied().unwrap_or(v);
            if !seen.insert((v, at)) {
                continue;
            }
            if found(v, at) {
                return Some(self.defs.get(&v).map_or(0, |&(b, i)| p.blocks[b].insts[i].machine.offset));
            }
            if self.active.contains(&v) {
                continue;
            } else if let Some(&(b, i)) = self.phis.get(&v) {
                read.extend(p.blocks[b].phis[i].args.iter().map(|&a| (a, b)));
            } else if let Some(&(b, i)) = self.defs.get(&v)
                && matches!(p.blocks[b].insts[i].fields, Fields::Sop { .. })
            {
                let scalars = p.blocks[b].insts[i].reads.iter().filter(|r| matches!(r.0, Reg::S(_)));
                read.extend(scalars.map(|r| (r.1, b)));
            }
        }
        None
    }

    /// The values not shown to be the same in every lane of a wave, as a compiler would show it:
    /// what comes from [`Lanes::apart`]'s sources, from a join of different values where lanes
    /// part, from a register some lanes keep, or from a loop they left at different times (`early`).
    fn own<'l>(&mut self, cond: &[Bool], execs: &Execs, early: &'l Map<usize, Set<usize>>) -> Own<'l> {
        let p = self.p;
        let blocks: Vec<usize> = self.order.clone();
        let masks: Map<Value, Bool> = self.masks.iter().chain(&self.other).map(|(k, &m)| (k.0, m)).collect();
        let parts = |l: &Self, m: Bool, own: &Own, b: usize| l.b.support(m).iter().any(|&a| own.lanes(a, b));
        // Of each join, the ways in by the condition that takes one.
        let mut ways: Map<usize, Vec<Bool>> = Map::default();
        // The lanes on at a register write that leaves some there out: the same in those only.
        let mut kept: Map<Value, Bool> = Map::default();
        for &b in &blocks {
            for n in 0..self.incoming[b].len() {
                let (q, taken) = self.incoming[b][n];
                let e = self.edge(cond[q], q, taken);
                let e = self.b.given(e, cond[b]);
                ways.entry(b).or_default().push(e);
            }
            for (inst, e) in p.blocks[b].insts.iter().zip(&execs[b]) {
                if let Some(e) = *e
                    && !self.b.implies(cond[b], e)
                {
                    let old = |r: Reg| matches!(r, Reg::V(_)) && inst.read(r).is_some();
                    kept.extend(inst.writes.iter().filter(|w| old(w.0)).map(|w| (w.1, e)));
                }
            }
        }
        let made = early.values().flatten().flat_map(|&d| {
            let block = &p.blocks[d];
            let writes = block.insts.iter().flat_map(|i| i.writes.iter().map(|w| w.1));
            block.phis.iter().map(|f| f.value).chain(writes).map(move |v| (v, d))
        });
        let mut own = Own {
            values: p.inputs.iter().filter(|i| matches!(i.0, Reg::V(_))).map(|i| i.1).collect(),
            made: made.collect(),
            early,
        };
        loop {
            let size = own.values.len();
            for &b in &blocks {
                let block = &p.blocks[b];
                // The loop's own ways and the ways into it each bring one trip's lanes.
                let (back, front): (Vec<usize>, Vec<usize>) =
                    (0..block.preds.len()).partition(|&n| self.index[self.incoming[b][n].0] >= self.index[b]);
                for phi in &block.phis {
                    let split = [&front, &back].iter().any(|n| {
                        n.iter().any(|&k| phi.args[k] != phi.args[n[0]])
                            && n.iter().any(|&k| parts(self, ways[&b][k], &own, b))
                    });
                    let from = phi.args.iter().any(|a| match phi.reg {
                        Reg::V(_) => own.has(*a, b) || kept.contains_key(a),
                        _ => masks.get(a).is_none_or(|&m| parts(self, m, &own, b)),
                    });
                    if split || from {
                        own.values.insert(phi.value);
                    }
                }
                for (i, inst) in block.insts.iter().enumerate() {
                    if matches!(inst.fields, Fields::Sop { .. } | Fields::Sopp { .. } | Fields::Smem { .. }) {
                        continue;
                    }
                    let name = inst.name();
                    if matches!(name, "v_readlane_b32" | "v_readfirstlane_b32") {
                        continue;
                    }
                    let mask = name.starts_with("v_cndmask") || name.contains("_co_ci_");
                    let old = self.old_reads(b, i);
                    let on = execs[b][i].unwrap_or(Bool::TRUE);
                    let on = self.b.and(cond[b], on);
                    let made = lanes_work(inst)
                        || inst.reads.iter().any(|&(r, x)| match r {
                            Reg::V(_) => {
                                !old.contains(&x)
                                    && (own.has(x, b) || kept.get(&x).is_some_and(|&e| !self.b.implies(on, e)))
                            }
                            Reg::S(EXEC | 127) | Reg::Scc => false,
                            Reg::S(_) => mask && masks.get(&x).is_some_and(|&m| parts(self, m, &own, b)),
                        });
                    if made {
                        own.values.extend(inst.writes.iter().map(|w| w.1));
                    }
                }
            }
            if own.values.len() == size {
                return own;
            }
        }
    }

    /// The blocks of each loop, by header.
    fn loops(&self) -> Map<usize, Set<usize>> {
        let mut loops: Map<usize, Set<usize>> = Map::default();
        for &h in &self.order {
            for &(q, _) in &self.incoming[h] {
                if self.index[q] < self.index[h] {
                    continue;
                }
                let of = loops.entry(h).or_default();
                of.insert(h);
                let mut todo = vec![q];
                while let Some(b) = todo.pop() {
                    if of.insert(b) {
                        todo.extend(self.incoming[b].iter().map(|x| x.0));
                    }
                }
            }
        }
        loops
    }

    /// Whether lanes may leave the loop of blocks `of` at different times.
    fn left_early(&self, of: &Set<usize>) -> bool {
        let wave = |a: &Atom| matches!(a, Atom::Uniform(_) | Atom::Vote(_) | Atom::Any(_));
        of.iter().any(|&b| {
            self.p.blocks[b].exit.successors().iter().any(|t| !of.contains(t))
                && self.when[b].is_some_and(|w| !self.b.support(w).iter().all(wave))
        })
    }

    /// The masks whose ballot, taken where the mask is made, may miss lanes or have a bit of theirs
    /// wrong: lanes that left one of `loops` or never came to it, that a part-full group lacks
    /// (`partial`), or that skipped a change (`skewed`). EXEC and compares have none of them; what
    /// is carried into a loop, made by a complement, or data (loaded, a lane's, the program's input)
    /// may.
    fn absent(&self, loops: &Map<usize, Set<usize>>, partial: bool) -> Set<Value> {
        let p = self.p;
        // Joins taken as set in the lanes that arrive: a complement of one has the others.
        let set: Set<Value> = self.joins.iter().filter(|j| j.value).map(|j| j.id).collect();
        if !partial && loops.is_empty() && set.is_empty() && self.skewed.is_empty() {
            return Set::default();
        }
        let there = |b: usize, v: Value| {
            loops.values().all(|of| !of.contains(&b) || self.def_block(v).is_some_and(|d| of.contains(&d)))
        };
        let w = if p.wave64 { "_b64" } else { "_b32" };
        let data = |i: &&Inst| {
            matches!(i.fields, Fields::Smem { .. }) || matches!(i.name(), "v_readlane_b32" | "v_readfirstlane_b32")
        };
        let mut holds: Set<Value> = p.inputs.iter().filter(|i| !matches!(i.0, Reg::S(EXEC | 127))).map(|i| i.1).collect();
        holds.extend(&self.skewed);
        holds.extend(p.blocks.iter().flat_map(|b| &b.insts).filter(data).flat_map(|i| i.writes.iter().map(|w| w.1)));
        loop {
            let size = holds.len();
            for &b in &self.order {
                let clear = |holds: &Set<Value>, v: Value| {
                    let v = self.restored.get(&v).copied().unwrap_or(v);
                    !holds.contains(&v) && there(b, v)
                };
                for phi in &p.blocks[b].phis {
                    let exec = matches!(phi.reg, Reg::S(EXEC | 127));
                    if !exec && phi.args.iter().any(|&a| !clear(&holds, a))
                        || exec && phi.args.iter().any(|a| holds.contains(a))
                    {
                        holds.insert(phi.value);
                    }
                }
                let outside = !partial && !loops.values().any(|of| of.contains(&b));
                for inst in &p.blocks[b].insts {
                    // (There, only complements of such joins, and what is made from them.)
                    if outside
                        && (inst.write(Reg::S(EXEC)).is_some()
                            || !inst.reads.iter().any(|(_, v)| set.contains(v) || holds.contains(v)))
                    {
                        continue;
                    }
                    let Fields::Sop { src, .. } = &inst.fields else { continue };
                    let op = inst.name().strip_prefix("s_").and_then(|n| n.strip_suffix(w)).unwrap_or("");
                    let saves = op.ends_with("_saveexec");
                    let f = op.trim_end_matches("_saveexec").trim_end_matches("_wrexec");
                    let exec = inst.read(Reg::S(EXEC)).is_none_or(|v| !holds.contains(&v));
                    let is = |n: usize| match src.get(n) {
                        Some(&Operand::Scalar { code: NULL, .. }) | Some(Operand::Const(128)) => true,
                        Some(&Operand::Scalar { code: EXEC, .. }) => exec,
                        Some(&Operand::Scalar { code, .. }) => {
                            let none = |v| clear(&holds, v) && (!outside || self.active.contains(&v));
                            (code..=code + u8::from(p.wave64)).all(|r| inst.read(Reg::S(r)).is_some_and(none))
                        }
                        _ => false,
                    };
                    let (a, c) = (is(0), if f == op { is(1) } else { exec });
                    let none = match f {
                        "and" => a || c,
                        "andn2" => a,
                        "andn1" => c,
                        "or" | "xor" | "cselect" => a && c,
                        "mov" => a,
                        _ => false,
                    };
                    for &(r, v) in &inst.writes {
                        let old = saves && !matches!(r, Reg::S(EXEC | 127));
                        if matches!(r, Reg::S(_)) && !(if old { exec } else { none }) {
                            holds.insert(v);
                        }
                    }
                }
            }
            if holds.len() == size {
                return holds;
            }
        }
    }
}

/// What [`Lanes::own`] finds.
struct Own<'a> {
    values: Set<Value>,
    /// The block of each value made in a loop that lanes leave at different times.
    made: Map<Value, usize>,
    early: &'a Map<usize, Set<usize>>,
}

impl Own<'_> {
    /// Whether lanes of one wave may have `v` differ in block `b`. Past a loop, each has the value
    /// of its own last trip.
    fn has(&self, v: Value, b: usize) -> bool {
        let past = |d: &usize| self.early.values().any(|of| of.contains(d) && !of.contains(&b));
        self.values.contains(&v) || self.made.get(&v).is_some_and(past)
    }

    fn lanes(&self, a: Atom, b: usize) -> bool {
        match a {
            Atom::Uniform(_) | Atom::Vote(_) | Atom::Any(_) => false,
            Atom::Lane(v) | Atom::Phi(v) => self.has(v, b),
            _ => true,
        }
    }
}
