//! Mono DSP convolution for 1,024-frame blocks on Rosetta. From BareMetalVI's 4af221f15 (pull
//! request 716) by Demir Bülbüloğlu (GPL-3.0).
//! Layout and gain follow Yve's VIctory-NVIDIA eca45ac, via
//! readmet3xt-lab/foxhound 5126fa3 (GPL-3.0).
//!
//! Each response window is a 2,048-point FFT of the previous and current
//! response blocks. The stored bins are interleaved real and imaginary
//! values, without the Nyquist bin. Transform each input block with zeros
//! after it, then sum its products with the matching response windows.
//! The second half of the inverse transform is the current output block.

use std::sync::OnceLock;

use super::{CONVOLUTION, Complex, FftPlan, StreamDesc};

const FRAMES: usize = 1024;
const FFT_SIZE: usize = FRAMES * 2;
const SCHEDULE: u32 = 0xFFFF_ACE1;
/// Bound the per-stream history, allocation and work per audio block.
const MAX_WINDOWS: usize = 256;
/// The hardware's gain is unknown. Use FoxHound's default playback scale.
const GAIN: f32 = 2.0;

fn plan() -> &'static FftPlan {
    static PLAN: OnceLock<FftPlan> = OnceLock::new();
    PLAN.get_or_init(|| FftPlan::new(FFT_SIZE))
}

fn enabled() -> bool {
    #[cfg(test)]
    if TEST_ENABLED.with(std::cell::Cell::get) {
        return true;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("VICTORY_DSP_CONVOLVE").as_deref() == Ok("1"))
}

pub(super) fn activate(desc: &StreamDesc) -> Option<Convolver> {
    let len = desc.ir_floats as usize;
    if !enabled()
        || desc.kind != CONVOLUTION
        || desc.frames as usize != FRAMES
        || desc.channels != 1
        || desc.ir.is_null()
        || !(FFT_SIZE..=(MAX_WINDOWS + 1) * FFT_SIZE).contains(&len)
        || !len.is_multiple_of(FFT_SIZE)
    {
        return None;
    }

    let mut ir = vec![0.0f32; len];
    // SAFETY: All f32 bit patterns are valid. This view covers the owned buffer exactly.
    let bytes =
        unsafe { std::slice::from_raw_parts_mut(ir.as_mut_ptr().cast(), len * size_of::<f32>()) };
    if !victory_gpu::native::safe_read(desc.ir.cast(), bytes) {
        return None;
    }
    Convolver::new(&ir)
}

pub(super) struct Convolver {
    response: Vec<Complex>,
    history: Vec<Complex>,
    work: Vec<Complex>,
    cursor: usize,
    silent: usize,
}

impl Convolver {
    fn new(ir: &[f32]) -> Option<Self> {
        let (windows, remainder) = ir.as_chunks::<FFT_SIZE>();
        if !remainder.is_empty() {
            return None;
        }
        let windows = match windows.split_last()? {
            (last, data) if last[0].to_bits() == SCHEDULE => data,
            _ => windows,
        };
        if windows.is_empty() || windows.len() > MAX_WINDOWS {
            return None;
        }
        let count = windows
            .iter()
            .rposition(|window| window.iter().any(|&value| value != 0.0))
            .map_or(1, |index| index + 1);
        let response: Vec<_> = windows[..count]
            .iter()
            .flat_map(|window| {
                window
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| Complex::new(finite(pair[0]), finite(pair[1])))
            })
            .collect();
        let _ = plan();
        Some(Self {
            history: vec![Complex::default(); response.len()],
            response,
            work: vec![Complex::default(); FFT_SIZE],
            cursor: 0,
            silent: count,
        })
    }

    /// Read the entire input before the caller writes the output. This also
    /// supports in-place and overlapping command buffers without allocation.
    pub(super) fn process(&mut self, input: &[f32], gain: f32) -> &[Complex] {
        debug_assert_eq!(input.len(), FRAMES);
        let count = self.response.len() / FRAMES;
        let slot = self.cursor * FRAMES;
        self.work.fill(Complex::default());

        if input.iter().any(|&value| finite(value) != 0.0) {
            self.silent = 0;
            for (bin, &sample) in self.work.iter_mut().zip(input) {
                bin.re = finite(sample);
            }
            plan().transform(&mut self.work, false);
        } else {
            self.silent = (self.silent + 1).min(count);
        }
        self.history[slot..slot + FRAMES].copy_from_slice(&self.work[..FRAMES]);
        self.work.fill(Complex::default());

        if self.silent < count {
            for (index, response) in self.response.chunks_exact(FRAMES).enumerate() {
                let slot = ((self.cursor + count - index) % count) * FRAMES;
                let previous = &self.history[slot..slot + FRAMES];
                for ((sum, &sample), &response) in self.work.iter_mut().zip(previous).zip(response)
                {
                    *sum = sum.add(sample.mul(response));
                }
            }
            self.work[0].im = 0.0;
            for k in 1..FRAMES {
                let bin = self.work[k];
                self.work[FFT_SIZE - k] = Complex::new(bin.re, -bin.im);
            }
            plan().transform(&mut self.work, true);
            let scale = finite(gain) * GAIN;
            for bin in &mut self.work[FRAMES..] {
                bin.re = finite(bin.re * scale);
            }
        }
        self.cursor = (self.cursor + 1) % count;
        &self.work[FRAMES..]
    }
}

fn finite(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

#[cfg(test)]
thread_local! {
    static TEST_ENABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::dsp::{
        Command, S_OK, XDspActivate, XDspConnectWithMaximumStreamLimit, XDspDeactivate,
        XDspDisconnect, XDspSubmitCommand,
    };

    fn encode(taps: &[f32]) -> Vec<f32> {
        let windows = taps.len().div_ceil(FRAMES) + 1;
        let mut ir = Vec::new();
        for window in 0..windows {
            let mut samples = vec![Complex::default(); FFT_SIZE];
            for (index, sample) in samples.iter_mut().enumerate() {
                if let Some(tap) = (window * FRAMES + index)
                    .checked_sub(FRAMES)
                    .and_then(|index| taps.get(index))
                {
                    sample.re = *tap;
                }
            }
            plan().transform(&mut samples, false);
            for bin in &samples[..FRAMES] {
                ir.extend([bin.re, bin.im]);
            }
        }
        ir.resize(ir.len() + FFT_SIZE, 0.0);
        ir[windows * FFT_SIZE] = f32::from_bits(SCHEDULE);
        ir
    }

    #[test]
    fn submit_in_place_preserves_a_delayed_response_and_publishes_completion() {
        const DELAY: usize = 17;
        TEST_ENABLED.with(|enabled| enabled.set(true));
        let mut taps = vec![0.0; FRAMES + DELAY + 2];
        // Adjacent taps cancel the omitted Nyquist bin exactly.
        taps[0..2].fill(0.5);
        taps[FRAMES + DELAY..].fill(0.25);
        let ir = encode(&taps);
        let mut base = vec![0u8; 0x1_0000];
        let mut dsp = std::ptr::null_mut();
        assert_eq!(
            XDspConnectWithMaximumStreamLimit(
                base.as_mut_ptr().cast(),
                0x1_0000,
                1,
                1,
                1,
                &mut dsp
            ),
            S_OK,
        );
        let desc = StreamDesc {
            kind: CONVOLUTION,
            options: 0,
            frames: FRAMES as u32,
            channels: 1,
            ir_floats: ir.len() as u32,
            ir: ir.as_ptr(),
        };
        let mut stream = std::ptr::null_mut();
        let mut status = std::ptr::null();
        assert_eq!(XDspActivate(dsp, &desc, &mut status, &mut stream), S_OK);

        let mut samples = [0.0; FRAMES];
        let ptr = samples.as_mut_ptr();
        let command = Command {
            gains: [0.5, 0.0],
            input: ptr,
            output: ptr,
            reserved: 0,
        };
        let mut ticket = 0;
        for block in 0..5 {
            samples.fill(0.0);
            if block == 0 {
                samples[0] = 1.0;
            }
            assert_eq!(XDspSubmitCommand(stream, &command, &mut ticket), S_OK);
            for (index, &sample) in samples.iter().enumerate() {
                let expected = taps.get(block * FRAMES + index).copied().unwrap_or(0.0);
                assert!(
                    (sample - expected).abs() < 1e-5,
                    "block {block}, sample {index}"
                );
            }
            // SAFETY: The activated stream owns this status block until deactivation.
            assert_eq!(unsafe { (*status).completed }, ticket);
        }

        assert_eq!(XDspDeactivate(stream), S_OK);
        assert_eq!(XDspDisconnect(dsp), S_OK);
        TEST_ENABLED.with(|enabled| enabled.set(false));
    }

    #[test]
    fn activation_declines_an_unreadable_response() {
        let desc = StreamDesc {
            kind: CONVOLUTION,
            options: 0,
            frames: FRAMES as u32,
            channels: 1,
            ir_floats: FFT_SIZE as u32,
            ir: std::ptr::dangling(),
        };
        TEST_ENABLED.with(|enabled| enabled.set(true));
        assert!(activate(&desc).is_none());
        TEST_ENABLED.with(|enabled| enabled.set(false));
    }

    #[test]
    fn rejects_incomplete_or_schedule_only_responses() {
        assert!(Convolver::new(&[0.0; FFT_SIZE - 1]).is_none());
        let mut schedule = [0.0; FFT_SIZE];
        schedule[0] = f32::from_bits(SCHEDULE);
        assert!(Convolver::new(&schedule).is_none());
    }
}
