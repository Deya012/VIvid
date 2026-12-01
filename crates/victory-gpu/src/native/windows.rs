//! Buffers over windows of the title's pools, and which windows are live (`VICTORY_POOL_WINDOWS=1`,
//! #79).
//!
//! One `MTLBuffer` over a whole pool wires all of it as soon as residency names the buffer: the
//! largest pool (4 GiB) went from 511 MiB in memory to all of it in ten seconds, and the 7.7 GiB
//! of pools from about 1 GiB touched to 7.7 GiB, which a 16 GB Mac runs out of. What the title
//! touches gathers in a few windows of a pool, so the host wraps runs of *live* [`WINDOW`]s
//! instead: a range is shown through the one buffer over the run holding it (no byte of a pool in
//! two buffers: Metal counts each whole), and the pool-offset contract's view pairs
//! ([`super::addr`]) show those runs only, so residency names only them. When a run grows, the
//! host writes the entries again onto the new run's buffer and lets the old one go.
//!
//! A window is live once one of its pages is in memory when the host looks, or once a resolve for
//! the GPU (a buffer view, root view, vertex, index or indirect buffer) named it. It stays live
//! until its pool goes: the residency the host gave it wires its pages anyway.

use std::collections::HashMap;

/// Bytes of a window, from the pool's start (its last window is shorter). A multiple of the
/// 16 KiB host page, the alignment a no-copy wrap needs.
pub const WINDOW: u64 = 64 << 20;

/// The window size in use: [`WINDOW`], or `VICTORY_POOL_WINDOW_MIB=<n>` (a power of two from 1 to
/// 64). On a 16 GB M4 in the prologue the bytes buffer views cover took 4,672 MiB of 64 MiB
/// windows, 2,992 MiB of 16 MiB ones, 1,940 of 4 MiB and 1,314 of 1 MiB: smaller windows wire
/// less around each view, at the cost of more runs (merged past the view pairs' count) and of more
/// title pages a pass reading by address finds outside every live window (it reads zeros there).
pub fn window() -> u64 {
    static SIZE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *SIZE.get_or_init(|| {
        std::env::var("VICTORY_POOL_WINDOW_MIB")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&n| n.is_power_of_two() && (1..=64).contains(&n))
            .map_or(WINDOW, |n| n << 20)
    })
}

/// Windows of a pool of `len` bytes.
pub fn count(len: u64) -> u64 {
    len.div_ceil(window())
}

/// The bytes `[from, end)` of a pool of `len` that windows `first..=last` cover.
pub fn span(len: u64, first: u64, last: u64) -> (u64, u64) {
    let w = window();
    (first * w, ((last + 1) * w).min(len))
}

/// The windows `[offset, offset + size)` of a pool of `len` touches (the range clipped to the
/// pool, at least a byte); `None` if it starts past the pool.
pub fn covering(len: u64, offset: u64, size: u64) -> Option<(u64, u64)> {
    if offset >= len {
        return None;
    }
    let end = offset.saturating_add(size.max(1)).min(len);
    let w = window();
    Some((offset / w, (end - 1) / w))
}

/// The live windows of each pool, and their maximal runs.
#[derive(Default, Debug)]
pub struct Live {
    /// Per pool: whether each window is live.
    pools: HashMap<usize, Vec<bool>>,
    /// Per pool: its runs of live windows `(first, last)`, in order.
    runs: HashMap<usize, Vec<(u64, u64)>>,
    /// Changes whenever a window becomes live or a pool goes: what a page table was built for.
    pub version: u64,
}

impl Live {
    /// Windows `first..=last` of pool `pool` (of `len` bytes) are live from now on. Whether one
    /// was not before.
    pub fn mark(&mut self, pool: usize, len: u64, first: u64, last: u64) -> bool {
        self.mark_count(pool, len, first, last) > 0
    }

    /// [`Self::mark`], counting the windows that were not live before.
    pub fn mark_count(&mut self, pool: usize, len: u64, first: u64, last: u64) -> u64 {
        let n = count(len) as usize;
        let windows = self.pools.entry(pool).or_insert_with(|| vec![false; n]);
        let mut made = 0;
        for w in windows.iter_mut().take((last as usize).saturating_add(1)).skip(first as usize) {
            made += u64::from(!std::mem::replace(w, true));
        }
        if made > 0 {
            self.runs.insert(pool, runs_of(windows));
            self.version += 1;
        }
        made
    }

    pub fn is_live(&self, pool: usize, w: u64) -> bool {
        self.pools.get(&pool).and_then(|v| v.get(w as usize)).copied().unwrap_or(false)
    }

    /// The run of live windows window `w` of `pool` is in.
    pub fn run_of(&self, pool: usize, w: u64) -> Option<(u64, u64)> {
        let runs = self.runs.get(&pool)?;
        let i = runs.partition_point(|r| r.1 < w);
        runs.get(i).copied().filter(|r| r.0 <= w)
    }

    pub fn runs(&self, pool: usize) -> &[(u64, u64)] {
        self.runs.get(&pool).map_or(&[], |r| r.as_slice())
    }

    /// Runs over every pool.
    pub fn run_count(&self) -> usize {
        self.runs.values().map(Vec::len).sum()
    }

    /// Pool `pool` went: its windows are forgotten.
    pub fn release(&mut self, pool: usize) {
        if self.pools.remove(&pool).is_some() {
            self.runs.remove(&pool);
            self.version += 1;
        }
    }

    /// While there are more runs than `budget`, the two closest runs of one pool become one (the
    /// windows between them live: the buffer of the run wires them anyway). Whether anything
    /// changed. With more pools than `budget` it stops at a run a pool.
    pub fn merge_to(&mut self, budget: usize, len_of: impl Fn(usize) -> u64) -> bool {
        let mut changed = false;
        while self.run_count() > budget {
            let closest = self
                .runs
                .iter()
                .flat_map(|(&pool, runs)| runs.windows(2).map(move |r| (r[1].0 - r[0].1, pool, r[0].1 + 1, r[1].0 - 1)))
                .min();
            let Some((_, pool, first, last)) = closest else { break };
            changed |= self.mark(pool, len_of(pool), first, last);
        }
        changed
    }

    /// Live windows and their bytes, over every pool (`len_of`: a pool's length).
    pub fn totals(&self, len_of: impl Fn(usize) -> u64) -> (u64, u64) {
        let (mut windows, mut bytes) = (0, 0);
        for (&pool, runs) in &self.runs {
            let len = len_of(pool);
            for &(first, last) in runs {
                let (from, end) = span(len, first, last);
                windows += last - first + 1;
                bytes += end - from;
            }
        }
        (windows, bytes)
    }
}

fn runs_of(windows: &[bool]) -> Vec<(u64, u64)> {
    let mut runs = Vec::new();
    let mut start = None;
    for (w, &live) in windows.iter().chain([&false]).enumerate() {
        match (live, start) {
            (true, None) => start = Some(w as u64),
            (false, Some(s)) => {
                runs.push((s, w as u64 - 1));
                start = None;
            }
            _ => {}
        }
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_tile_a_pool_and_the_last_is_shorter() {
        let len = 3 * WINDOW + 0x4_0000;
        assert_eq!(count(len), 4);
        assert_eq!(count(WINDOW), 1);
        assert_eq!(span(len, 0, 0), (0, WINDOW));
        assert_eq!(span(len, 3, 3), (3 * WINDOW, len));
        assert_eq!(span(len, 1, 3), (WINDOW, len));
        // Each window's bytes are whole 16 KiB host pages.
        for w in 0..count(len) {
            let (from, end) = span(len, w, w);
            assert!(from.is_multiple_of(1 << 14) && (end - from).is_multiple_of(1 << 14));
        }
    }

    #[test]
    fn a_range_covers_the_windows_it_touches_and_stops_at_the_pool() {
        let len = 4 * WINDOW;
        assert_eq!(covering(len, 0, 1), Some((0, 0)));
        assert_eq!(covering(len, WINDOW - 4, 4), Some((0, 0)));
        assert_eq!(covering(len, WINDOW - 4, 8), Some((0, 1)));
        assert_eq!(covering(len, WINDOW, 0), Some((1, 1)));
        assert_eq!(covering(len, WINDOW + 5, 2 * WINDOW), Some((1, 3)));
        // Past the pool's end the range is clipped; from past it, nothing.
        assert_eq!(covering(len, 3 * WINDOW, 10 * WINDOW), Some((3, 3)));
        assert_eq!(covering(len, len, 4), None);
    }

    #[test]
    fn live_windows_make_maximal_runs() {
        let len = 63 * WINDOW + 0x10_0000;
        let mut live = Live::default();
        assert!(live.mark(20, len, 0, 3));
        assert!(live.mark(20, len, 6, 10));
        let v = live.version;
        // Marked again: nothing changes.
        assert!(!live.mark(20, len, 1, 2));
        assert_eq!(live.version, v);
        assert_eq!(live.runs(20), [(0, 3), (6, 10)]);
        assert_eq!(live.run_of(20, 2), Some((0, 3)));
        assert_eq!(live.run_of(20, 4), None);
        assert_eq!(live.run_of(20, 10), Some((6, 10)));
        assert_eq!(live.run_of(21, 0), None);
        // Windows 4-5 join the two runs; the last window stays apart.
        assert!(live.mark(20, len, 4, 5));
        assert!(live.mark(20, len, 63, 63));
        assert_eq!(live.runs(20), [(0, 10), (63, 63)]);
        assert!(live.is_live(20, 63) && !live.is_live(20, 11));
        assert_eq!(live.totals(|_| len), (12, 11 * WINDOW + 0x10_0000));
        // A pool that goes takes its windows.
        live.release(20);
        assert_eq!(live.runs(20), []);
        assert_ne!(live.version, v);
    }

    #[test]
    fn too_many_runs_merge_the_closest() {
        let len = 40 * WINDOW;
        let mut live = Live::default();
        for w in [0, 2, 10, 11, 30] {
            live.mark(1, len, w, w);
        }
        live.mark(2, len, 0, 0);
        assert_eq!(live.run_count(), 5);
        // The gap of one window (0 and 2) goes first, then 2-10.
        assert!(live.merge_to(4, |_| len));
        assert_eq!(live.runs(1), [(0, 2), (10, 11), (30, 30)]);
        assert!(live.merge_to(3, |_| len));
        assert_eq!(live.runs(1), [(0, 11), (30, 30)]);
        // At a run a pool it stops.
        live.merge_to(0, |_| len);
        assert_eq!((live.runs(1), live.runs(2)), (&[(0, 30)][..], &[(0, 0)][..]));
        assert!(!live.merge_to(5, |_| len));
    }
}
