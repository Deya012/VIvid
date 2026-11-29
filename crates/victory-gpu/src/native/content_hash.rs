//! The hash that tells whether a texture's title memory changed (the scanner's rounds, the probes
//! and the reads before an upload, `textures.rs`): only equal or not equal, never trusted against
//! an adversary, so it need not be cryptographic.
//!
//! The host is an x86-64 program run by Rosetta, which emulates blake3's AVX2 (and SSE4.1) code:
//! about 0.5 GB/s, against 4.5 to 4.9 GB/s for the multiply-and-fold hash here, whose 64-bit
//! integer steps Rosetta translates one for one (measured on an M4 under Rosetta, 256 MiB). A
//! comparison of memory with a copy ran at 3 to 4 GB/s there. blake3 hashing was the host's
//! largest CPU user in the world (the scanner, then the reads of a submission).
//!
//! The fast hash is the default; `VICTORY_TEXTURE_HASH=blake3` uses blake3 (its first 128 bits)
//! instead, for an A/B. Measured at 1080p in the world (300 s each): the reading threads hashed
//! 0.36 ms a MiB of texture memory against 0.86 with blake3.

/// A content hash of either kind: 128 bits.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Digest(u128);

pub(crate) type Hash = Digest;

fn fast() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| parse(std::env::var("VICTORY_TEXTURE_HASH").ok().as_deref()))
}

fn parse(v: Option<&str>) -> bool {
    v.map(str::trim) != Some("blake3")
}

/// The hash of `data`.
pub(crate) fn hash(data: &[u8]) -> Digest {
    Hasher::new().update(data).finalize()
}

/// The hash of bytes given in pieces: the same as [`hash`] of them joined, however cut.
pub(crate) enum Hasher {
    Blake(Box<blake3::Hasher>),
    Fast(Fast),
}

impl Hasher {
    pub(crate) fn new() -> Self {
        if fast() { Hasher::Fast(Fast::new()) } else { Hasher::Blake(Box::new(blake3::Hasher::new())) }
    }

    pub(crate) fn update(&mut self, data: &[u8]) -> &mut Self {
        match self {
            Hasher::Blake(h) => {
                h.update(data);
            }
            Hasher::Fast(h) => h.update(data),
        }
        self
    }

    pub(crate) fn finalize(&self) -> Digest {
        match self {
            Hasher::Blake(h) => {
                Digest(u128::from_le_bytes(h.finalize().as_bytes()[..16].try_into().expect("16 bytes")))
            }
            Hasher::Fast(h) => h.finalize(),
        }
    }
}

const K: [u64; 4] = [0x9E37_79B9_7F4A_7C15, 0xC2B2_AE3D_27D4_EB4F, 0x1656_67B1_9E37_79F9, 0x85EB_CA77_C2B2_AE63];
const BLOCK: usize = 32;

/// Four lanes of 64 bits, one 8-byte word each per 32-byte block: a lane takes its word with an
/// exclusive or, multiplies by its odd constant into 128 bits and folds the halves back together.
/// The lanes are independent, so the steps of one block overlap.
pub(crate) struct Fast {
    lanes: [u64; 4],
    pending: [u8; BLOCK],
    filled: usize,
    len: u64,
}

#[inline(always)]
fn mix(h: u64, w: u64, k: u64) -> u64 {
    let m = u128::from(h ^ w) * u128::from(k);
    (m as u64) ^ ((m >> 64) as u64)
}

impl Fast {
    fn new() -> Self {
        Fast { lanes: K, pending: [0; BLOCK], filled: 0, len: 0 }
    }

    #[inline(always)]
    fn block(lanes: &mut [u64; 4], b: &[u8]) {
        for (i, lane) in lanes.iter_mut().enumerate() {
            let w = u64::from_le_bytes(b[i * 8..i * 8 + 8].try_into().expect("8 bytes"));
            *lane = mix(*lane, w, K[i]);
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.len += data.len() as u64;
        if self.filled > 0 {
            let take = (BLOCK - self.filled).min(data.len());
            self.pending[self.filled..self.filled + take].copy_from_slice(&data[..take]);
            self.filled += take;
            data = &data[take..];
            if self.filled < BLOCK {
                return;
            }
            let pending = self.pending;
            Self::block(&mut self.lanes, &pending);
            self.filled = 0;
        }
        let blocks = data.chunks_exact(BLOCK);
        let rest = blocks.remainder();
        for b in blocks {
            Self::block(&mut self.lanes, b);
        }
        self.pending[..rest.len()].copy_from_slice(rest);
        self.filled = rest.len();
    }

    fn finalize(&self) -> Digest {
        let mut lanes = self.lanes;
        let mut tail = [0u8; BLOCK];
        tail[..self.filled].copy_from_slice(&self.pending[..self.filled]);
        // The length goes into every lane: a run of zeros longer by a block is another hash.
        for (i, lane) in lanes.iter_mut().enumerate() {
            let w = u64::from_le_bytes(tail[i * 8..i * 8 + 8].try_into().expect("8 bytes"));
            *lane = mix(*lane, w ^ self.len.rotate_left(i as u32 * 16), K[i]);
        }
        let a = mix(lanes[0], lanes[1].rotate_left(29), K[2]);
        let b = mix(lanes[2], lanes[3].rotate_left(29), K[3]);
        Digest(u128::from(mix(a, b, K[0])) << 64 | u128::from(mix(b, a, K[1])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fast_hash(data: &[u8]) -> Digest {
        let mut h = Fast::new();
        h.update(data);
        h.finalize()
    }

    #[test]
    fn the_fast_hash_is_the_default_and_blake3_the_switch() {
        assert!(parse(None));
        assert!(parse(Some("fast")));
        assert!(!parse(Some("blake3")));
        assert!(!parse(Some(" blake3 ")));
    }

    #[test]
    fn the_fast_hash_is_the_same_however_the_bytes_are_cut() {
        let data: Vec<u8> = (0..1000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        let whole = fast_hash(&data);
        for cut in [1, 7, 31, 32, 33, 64, 999] {
            let mut h = Fast::new();
            for piece in data.chunks(cut) {
                h.update(piece);
            }
            assert_eq!(h.finalize(), whole, "pieces of {cut}");
        }
    }

    #[test]
    fn the_fast_hash_sees_a_changed_byte_a_moved_word_and_a_longer_run_of_zeros() {
        let data: Vec<u8> = (0..4096u32).map(|i| (i * 7 + 3) as u8).collect();
        let base = fast_hash(&data);
        for at in [0, 1, 31, 32, 2047, 4095] {
            let mut d = data.clone();
            d[at] ^= 1;
            assert_ne!(fast_hash(&d), base, "byte {at}");
        }
        // Two words of the same lane, swapped.
        let mut d = data.clone();
        let (a, b) = (d[0..8].to_vec(), d[32..40].to_vec());
        d[0..8].copy_from_slice(&b);
        d[32..40].copy_from_slice(&a);
        assert_ne!(fast_hash(&d), base);
        assert_ne!(fast_hash(&[0; 64]), fast_hash(&[0; 96]));
        assert_ne!(fast_hash(&[0; 33]), fast_hash(&[0; 32]));
    }
}
