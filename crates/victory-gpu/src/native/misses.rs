//! `VICTORY_TRACE_MISSES=1`: which title pages shaders ask for by address and do not find.
//!
//! A shader that finds the null view for an address it computed reads zeros there, unrecorded. With
//! this on, translated shaders set the page's bit in one bitmap of the whole 40-bit address space
//! (`victory_shader::emit::MISS_BITS`), which the GPU only ever sets and the host only reads; every
//! [`EVERY`] it logs the pool windows ([`super::windows`]) with pages missed since the last line.
//! With `VICTORY_POOL_WINDOWS_LOOK=0` those are the windows shaders read that nothing else makes
//! live. Off, shaders, root layouts and cache keys' meaning are unchanged.
//!
//! What a line does not say: when the miss was (a window can have become live since), whether the
//! value mattered, and accesses whose first byte was found and whose rest was not. A fragment
//! shader that stores loses its early depth test and a pass may be slower: not for measuring speed.

use super::addr::{Mapping, Pages};
use super::windows::{self, window};
use std::collections::BTreeMap;
use victory_backend::backend::ComputeBackend;
use victory_shader::emit::{MISS_BITS, MISS_HIGH, MISS_WRITES};

/// How often the bitmap is read.
const EVERY: std::time::Duration = std::time::Duration::from_secs(5);

/// Whether shaders mark the pages they miss (`VICTORY_TRACE_MISSES=1`).
pub fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("VICTORY_TRACE_MISSES").as_deref() == Ok("1"))
}

/// Pages missed in a window, or outside every mapping.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Count {
    pub reads: u32,
    pub writes: u32,
}

/// The pages of `bits` by `(pool, window)`, `None` for pages no mapping holds wholly or in part.
/// `maps` in title-address order; a page is the mapping's that holds its first byte, or else the
/// one that starts inside it.
pub fn by_window(bits: &[u32], maps: &[Mapping]) -> BTreeMap<Option<(usize, u64)>, Count> {
    let mut out: BTreeMap<_, Count> = BTreeMap::new();
    for (k, &word) in bits.iter().enumerate().take(MISS_HIGH as usize / 32) {
        let mut word = word;
        while word != 0 {
            let bit = (k * 32) as u32 + word.trailing_zeros();
            word &= word - 1;
            let at = u64::from(bit % MISS_WRITES) << 16;
            // Page 0 of nothing: no mapping.
            let next = maps.partition_point(|m| m.at <= at);
            let held = maps[..next].last().filter(|m| at - m.at < m.len).map(|m| (m, at - m.at));
            let held = held.or_else(|| maps.get(next).filter(|m| m.at < at + super::addr::PAGE).map(|m| (m, 0)));
            let n = out.entry(held.map(|(m, off)| (m.pool, (m.offset + off) / window()))).or_default();
            if bit < MISS_WRITES { n.reads += 1 } else { n.writes += 1 }
        }
    }
    out
}

/// The bitmap the GPU sets, and what of it was logged.
pub struct Misses<B: ComputeBackend> {
    pub pages: Pages<B>,
    seen: Vec<u32>,
    last: std::time::Instant,
}

impl<B: ComputeBackend> Misses<B> {
    pub fn new(backend: &B) -> Result<Self, String> {
        let words = MISS_BITS as usize / 32;
        Ok(Misses { pages: Pages::new(backend, words * 4)?, seen: vec![0; words], last: std::time::Instant::now() })
    }

    pub fn due(&self) -> bool {
        self.last.elapsed() >= EVERY
    }

    /// The bits set since the last call.
    pub fn take_new(&mut self) -> Vec<u32> {
        let p = self.pages.ptr().cast::<u32>();
        self.seen
            .iter_mut()
            .enumerate()
            .map(|(k, seen)| {
                // SAFETY: inside the buffer `pages` keeps, dword aligned; the GPU's racing atomics
                // only add bits, which the next call sees.
                let now = unsafe { p.add(k).read_volatile() };
                let new = now & !*seen;
                *seen = now;
                new
            })
            .collect()
    }

    /// Logs what was missed since the last call; `live`: whether window `w` of a pool is live.
    pub fn log(&mut self, maps: &[Mapping], live: impl Fn(usize, u64) -> bool) {
        self.last = std::time::Instant::now();
        let new = self.take_new();
        let high = new[MISS_HIGH as usize / 32];
        for (place, n) in by_window(&new, maps) {
            let mib = window() >> 20;
            match place {
                Some((pool, w)) => {
                    let windows = maps.iter().find(|m| m.pool == pool).map_or(0, |m| windows::count(m.pool_len));
                    tracing::info!(pool, window = w, windows, mib, live_now = live(pool, w), read_pages = n.reads, write_pages = n.writes, "pages shaders missed by address");
                }
                None => tracing::info!(read_pages = n.reads, write_pages = n.writes, "pages shaders missed by address, in no mapping"),
            }
        }
        if high != 0 {
            tracing::info!(reads = high & 1 != 0, writes = high & 2 != 0, "shaders asked for an address past 40 bits");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_count_in_the_window_of_the_mapping_that_holds_them() {
        let w = window();
        let map = |at, len, pool, offset| Mapping { at, len, pool, base: 0, pool_len: 8 * w, offset };
        // Pool 7 from its second window on, over three windows; pool 8 off the 64 KiB grid.
        let maps = [map(0x10_0000_0000, 3 * w, 7, w), map(0x20_0000_4000, 0x1_0000, 8, 0)];
        let mut bits = vec![0u32; MISS_BITS as usize / 32];
        let mut set = |at: u64, write: bool| {
            let bit = (at >> 16) as u32 + if write { MISS_WRITES } else { 0 };
            bits[bit as usize / 32] |= 1 << (bit % 32);
        };
        set(0x10_0000_0000, false);
        set(0x10_0000_0000 + w - 1, false);
        set(0x10_0000_0000 + w, true);
        set(0x10_0000_0000 + 3 * w, false); // past it
        set(0x20_0000_0000, false); // the mapping starts inside the page
        set(0xFF_FFFF_0000, true); // the last page
        set(0, false);
        let got = by_window(&bits, &maps);
        let c = |reads, writes| Count { reads, writes };
        assert_eq!(got, BTreeMap::from([(None, c(2, 1)), (Some((7, 1)), c(2, 0)), (Some((7, 2)), c(0, 1)), (Some((8, 0)), c(1, 0))]));
        // The words past the addresses are not pages.
        bits.fill(0);
        bits[MISS_HIGH as usize / 32] = 3;
        assert!(by_window(&bits, &maps).is_empty());
    }
}
