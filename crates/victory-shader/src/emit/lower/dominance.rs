//! [`Lower::dominates`] answered from one dominator tree, made at the first question: a walk of
//! the whole program per question made lowering a large program's lane masks quadratic (a search
//! for a post-loop ballot block asks it of every block). [`once_blocks`] from the same tree.

use crate::ir::Block;

/// Dominance between IR blocks as [`Lower::dominates`] defines it: no path from the entry
/// (block 0) gets to `q` but through `b`.
pub(super) struct Dominance {
    /// Blocks the entry reaches.
    reached: Vec<bool>,
    /// Each reached block's interval in a walk of the dominator tree: the intervals nest
    /// exactly where one block dominates another.
    tin: Vec<usize>,
    tout: Vec<usize>,
}

impl Dominance {
    pub(super) fn new(blocks: &[Block]) -> Self {
        let n = blocks.len();
        let order = crate::ir::reverse_postorder(blocks);
        let mut index = vec![usize::MAX; n];
        for (i, &b) in order.iter().enumerate() {
            index[b] = i;
        }
        // Predecessors from the exits the walk follows, among the reached blocks.
        let mut preds = vec![Vec::new(); n];
        for &b in &order {
            for s in blocks[b].exit.successors() {
                preds[s].push(b);
            }
        }
        // Cooper, Harvey and Kennedy's iteration over reverse postorder.
        let mut idom = vec![usize::MAX; n];
        let entry = order[0];
        idom[entry] = entry;
        let intersect = |idom: &[usize], mut a: usize, mut b: usize| {
            while a != b {
                while index[a] > index[b] {
                    a = idom[a];
                }
                while index[b] > index[a] {
                    b = idom[b];
                }
            }
            a
        };
        let mut changed = true;
        while changed {
            changed = false;
            for &b in &order[1..] {
                let mut new = usize::MAX;
                for &q in preds[b].iter().filter(|&&q| idom[q] != usize::MAX) {
                    new = if new == usize::MAX { q } else { intersect(&idom, q, new) };
                }
                if idom[b] != new {
                    idom[b] = new;
                    changed = true;
                }
            }
        }
        let mut children = vec![Vec::new(); n];
        for &b in &order[1..] {
            children[idom[b]].push(b);
        }
        let (mut tin, mut tout) = (vec![0; n], vec![0; n]);
        let (mut stack, mut time) = (vec![(entry, false)], 0);
        while let Some((b, exiting)) = stack.pop() {
            if exiting {
                tout[b] = time;
            } else {
                tin[b] = time;
                stack.push((b, true));
                stack.extend(children[b].iter().map(|&c| (c, false)));
            }
            time += 1;
        }
        let mut reached = vec![false; n];
        for &b in &order {
            reached[b] = true;
        }
        Dominance { reached, tin, tout }
    }

    /// A block dominates itself; every block dominates one the entry does not reach, and a block
    /// the entry does not reach dominates no other.
    pub(super) fn dominates(&self, b: usize, q: usize) -> bool {
        b == q
            || !self.reached[q]
            || self.reached[b] && self.tin[b] <= self.tin[q] && self.tout[q] <= self.tout[b]
    }
}

/// [`super::once_blocks`]: blocks on no cycle that every path from the entry to an end goes
/// through. A block on a cycle is one its strongly connected component holds with another, or
/// that branches to itself; an end goes around block `b` where `b` does not dominate it.
/// A walk of the program per block, twice, made this quadratic in the number of blocks.
pub(super) fn once_blocks(blocks: &[Block]) -> Vec<bool> {
    let n = blocks.len();
    if n == 0 {
        return Vec::new();
    }
    let succ: Vec<Vec<usize>> = blocks.iter().map(|b| b.exit.successors()).collect();
    let cycle = on_cycles(&succ);
    let d = Dominance::new(blocks);
    let ends: Vec<usize> = (0..n).filter(|&q| d.reached[q] && succ[q].is_empty()).collect();
    (0..n)
        .map(|b| {
            let ends_around = b != 0 && ends.iter().any(|&q| !d.dominates(b, q));
            !cycle[b] && !ends_around
        })
        .collect()
}

/// Per block, whether a path of one edge or more leads from it back to itself (Tarjan's
/// strongly connected components, without recursion).
fn on_cycles(succ: &[Vec<usize>]) -> Vec<bool> {
    let n = succ.len();
    let (mut index, mut low) = (vec![usize::MAX; n], vec![0; n]);
    let (mut on_stack, mut stack) = (vec![false; n], Vec::new());
    let mut cycle: Vec<bool> = (0..n).map(|b| succ[b].contains(&b)).collect();
    let mut next = 0;
    for root in 0..n {
        if index[root] != usize::MAX {
            continue;
        }
        // (block, next successor to look at).
        let mut walk = vec![(root, 0)];
        index[root] = next;
        low[root] = next;
        next += 1;
        stack.push(root);
        on_stack[root] = true;
        while let Some(&mut (b, ref mut i)) = walk.last_mut() {
            if let Some(&s) = succ[b].get(*i) {
                *i += 1;
                if index[s] == usize::MAX {
                    index[s] = next;
                    low[s] = next;
                    next += 1;
                    stack.push(s);
                    on_stack[s] = true;
                    walk.push((s, 0));
                } else if on_stack[s] {
                    low[b] = low[b].min(index[s]);
                }
                continue;
            }
            walk.pop();
            if let Some(&(parent, _)) = walk.last() {
                low[parent] = low[parent].min(low[b]);
            }
            if low[b] == index[b] {
                let mut component = Vec::new();
                loop {
                    let x = stack.pop().expect("on the stack");
                    on_stack[x] = false;
                    component.push(x);
                    if x == b {
                        break;
                    }
                }
                if component.len() > 1 {
                    for x in component {
                        cycle[x] = true;
                    }
                }
            }
        }
    }
    cycle
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::Exit;

    /// [`Lower::dominates`] as it was: a walk from the entry that does not go through `b`.
    fn by_walk(blocks: &[Block], b: usize, q: usize) -> bool {
        let mut seen = vec![false; blocks.len()];
        seen[b] = true;
        let mut stack = vec![0];
        while let Some(x) = stack.pop() {
            if !std::mem::replace(&mut seen[x], true) {
                if x == q {
                    return false;
                }
                stack.extend(blocks[x].exit.successors());
            }
        }
        true
    }

    #[test]
    fn dominance_matches_the_walk() {
        // A small xorshift: graphs with loops, unreached blocks, self loops and both
        // targets of a branch the same.
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = |m: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % m as u64) as usize
        };
        for _ in 0..400 {
            let n = 1 + next(24);
            let mut blocks: Vec<Block> = (0..n)
                .map(|_| Block {
                    offset: 0,
                    preds: Vec::new(),
                    phis: Vec::new(),
                    insts: Vec::new(),
                    exit: Exit::End,
                })
                .collect();
            for block in &mut blocks {
                block.exit = match next(4) {
                    0 => Exit::End,
                    1 => Exit::Jump(next(n)),
                    _ => Exit::Branch {
                        taken: next(n),
                        not_taken: next(n),
                    },
                };
            }
            let d = Dominance::new(&blocks);
            for b in 0..n {
                for q in 0..n {
                    assert_eq!(d.dominates(b, q), by_walk(&blocks, b, q), "{b} {q} {blocks:?}");
                }
            }
            assert_eq!(once_blocks(&blocks), once_by_walks(&blocks), "{blocks:?}");
        }
    }

    /// [`super::super::once_blocks`] as it was: two walks of the program per block.
    fn once_by_walks(blocks: &[Block]) -> Vec<bool> {
        let n = blocks.len();
        let succ = |b: usize| blocks[b].exit.successors();
        let reach = |from: usize, start: bool, avoid: Option<usize>| {
            let mut seen = vec![false; n];
            let mut stack = if start { vec![from] } else { succ(from) };
            while let Some(b) = stack.pop() {
                if Some(b) == avoid || std::mem::replace(&mut seen[b], true) {
                    continue;
                }
                stack.extend(succ(b));
            }
            seen
        };
        (0..n)
            .map(|b| {
                let ends_around = b != 0
                    && reach(0, true, Some(b))
                        .iter()
                        .enumerate()
                        .any(|(q, &r)| r && succ(q).is_empty());
                !reach(b, false, None)[b] && !ends_around
            })
            .collect()
    }
}
