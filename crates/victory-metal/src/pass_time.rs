//! Diagnostics, `VICTORY_GPU_PASS_TIME`: GPU time per pass from Metal's timestamp counters, read
//! at stage boundaries (the only sampling point Apple GPUs offer). `1` times each compute and
//! render pass; `dispatch` also puts each compute dispatch in its own encoder (chained by a
//! fence, so they still run one after the other), which makes a compute shader's time its own.
//! Every 30 s one line ranks what took the GPU's time since the last one.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_foundation::NSRange;
use objc2_metal::{
    MTLCommonCounterSetTimestamp, MTLCounterSampleBuffer, MTLCounterSampleBufferDescriptor,
    MTLCounterSamplingPoint, MTLCounterSet, MTLDevice, MTLStorageMode,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Off,
    Pass,
    Dispatch,
}

pub fn mode() -> Mode {
    static MODE: std::sync::OnceLock<Mode> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| parse(std::env::var("VICTORY_GPU_PASS_TIME").ok().as_deref()))
}

fn parse(v: Option<&str>) -> Mode {
    match v.map(str::trim) {
        Some("1") => Mode::Pass,
        Some("dispatch") => Mode::Dispatch,
        _ => Mode::Off,
    }
}

/// Samples in one counter buffer (8 bytes each; Metal caps a buffer at 32 KiB).
const SAMPLES: usize = 4096;
/// Between two report lines.
const EVERY: std::time::Duration = std::time::Duration::from_secs(30);

type SampleBuffer = Retained<ProtocolObject<dyn MTLCounterSampleBuffer>>;

/// A counter buffer handed to the completion handler's thread.
struct Buf(SampleBuffer);
// SAFETY: a counter sample buffer is only resolved once the GPU is done with it, and only by the
// thread that completes its command buffer; Metal objects are thread-safe to retain and release.
unsafe impl Send for Buf {}

/// Counter buffers no command buffer is using.
static FREE: Mutex<Vec<Buf>> = Mutex::new(Vec::new());

/// Where a pass's samples go: the buffer and the index of its first sample.
pub struct Slot {
    pub buffer: SampleBuffer,
    pub first: usize,
    which: usize,
    count: usize,
}

struct Entry {
    key: String,
    detail: String,
    which: usize,
    first: usize,
    count: usize,
}

/// The samples of the command buffer being encoded, until it commits.
#[derive(Default)]
pub struct Pending {
    bufs: Vec<(Buf, usize)>,
    entries: Vec<Entry>,
    /// The attachments of the render pass encoded last, if no other pass came after it.
    previous: Option<Vec<usize>>,
    shape: Shape,
}

impl Pending {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.shape.render == 0
    }
}

/// How the render passes follow one another: the ones that could have stayed in the pass before
/// (the same attachments, nothing encoded between), and the ones without draws, by target.
#[derive(Default)]
struct Shape {
    render: u64,
    same_targets: u64,
    same_targets_loading: u64,
    drawless: HashMap<String, u64>,
}

impl Shape {
    fn add(&mut self, other: Shape) {
        self.render += other.render;
        self.same_targets += other.same_targets;
        self.same_targets_loading += other.same_targets_loading;
        for (k, n) in other.drawless {
            *self.drawless.entry(k).or_default() += n;
        }
    }
}

/// A render pass on `targets` (its attachments' identities): `loading` when none of them is
/// cleared, `drawless` names its target when it has no draws.
pub fn render_pass(pending: &mut Pending, targets: Vec<usize>, loading: bool, drawless: Option<String>) {
    let shape = &mut pending.shape;
    shape.render += 1;
    if pending.previous.as_ref() == Some(&targets) {
        shape.same_targets += 1;
        shape.same_targets_loading += u64::from(loading);
    }
    if let Some(k) = drawless {
        *shape.drawless.entry(k).or_default() += 1;
    }
    pending.previous = Some(targets);
}

/// A compute or blit pass: the next render pass cannot join the one before it.
pub fn other_pass(pending: &mut Pending) {
    pending.previous = None;
}

/// The device's timestamp counter set, once.
fn counter_set(dev: &ProtocolObject<dyn MTLDevice>) -> Option<Retained<ProtocolObject<dyn MTLCounterSet>>> {
    if !dev.supportsCounterSampling(MTLCounterSamplingPoint::AtStageBoundary) {
        return None;
    }
    // SAFETY: an immutable string constant of Metal.
    let wanted = unsafe { MTLCommonCounterSetTimestamp };
    dev.counterSets()?.iter().find(|s| s.name().isEqualToString(wanted))
}

/// Room for `count` samples in `pending`'s buffers, or `None` without timestamp counters.
pub fn slot(
    dev: &ProtocolObject<dyn MTLDevice>,
    pending: &mut Pending,
    count: usize,
) -> Option<Slot> {
    static SET: std::sync::OnceLock<Option<Buf2>> = std::sync::OnceLock::new();
    struct Buf2(Retained<ProtocolObject<dyn MTLCounterSet>>);
    // SAFETY: the counter set is an immutable description of the device's counters.
    unsafe impl Send for Buf2 {}
    unsafe impl Sync for Buf2 {}
    let set = SET
        .get_or_init(|| {
            let set = counter_set(dev).map(Buf2);
            tracing::warn!(timestamps = set.is_some(), mode = ?mode(), "gpu pass time");
            set
        })
        .as_ref()?;
    calibrate(dev);
    let room = pending.bufs.last().is_some_and(|(_, used)| used + count <= SAMPLES);
    if !room {
        let reused = FREE.lock().unwrap_or_else(|e| e.into_inner()).pop();
        let buf = match reused {
            Some(b) => b,
            None => {
                let desc = MTLCounterSampleBufferDescriptor::new();
                desc.setCounterSet(Some(&set.0));
                desc.setStorageMode(MTLStorageMode::Shared);
                // SAFETY: within Metal's 32 KiB per buffer.
                unsafe { desc.setSampleCount(SAMPLES) };
                Buf(dev.newCounterSampleBufferWithDescriptor_error(&desc).ok()?)
            }
        };
        pending.bufs.push((buf, 0));
    }
    let which = pending.bufs.len() - 1;
    let (buf, used) = pending.bufs.last_mut()?;
    let first = *used;
    *used += count;
    Some(Slot { buffer: buf.0.clone(), first, which, count })
}

/// What `slot`'s samples timed: `key` ranks it, `detail` describes its most expensive instance.
pub fn note(pending: &mut Pending, slot: Slot, key: String, detail: String) {
    pending.entries.push(Entry { key, detail, which: slot.which, first: slot.first, count: slot.count });
}

/// Pairs of (wall clock, GPU timestamp) to turn counter ticks into nanoseconds.
static CLOCK: Mutex<Option<((Instant, u64), (Instant, u64))>> = Mutex::new(None);

fn calibrate(dev: &ProtocolObject<dyn MTLDevice>) {
    let mut clock = CLOCK.lock().unwrap_or_else(|e| e.into_inner());
    if clock.is_some_and(|(_, (at, _))| at.elapsed() < std::time::Duration::from_secs(5)) {
        return;
    }
    let (mut cpu, mut gpu) = (0u64, 0u64);
    // SAFETY: two plain timestamps written by Metal.
    unsafe {
        dev.sampleTimestamps_gpuTimestamp(
            std::ptr::NonNull::from(&mut cpu),
            std::ptr::NonNull::from(&mut gpu),
        )
    };
    let now = (Instant::now(), gpu);
    *clock = Some(match *clock {
        Some((first, _)) => (first, now),
        None => (now, now),
    });
}

/// Nanoseconds per counter tick, once two calibrations are far enough apart.
fn ns_per_tick() -> Option<f64> {
    let ((t0, g0), (t1, g1)) = (*CLOCK.lock().unwrap_or_else(|e| e.into_inner()))?;
    let ns = t1.duration_since(t0).as_nanos() as f64;
    (g1 > g0 && ns > 1e9).then(|| ns / (g1 - g0) as f64)
}

#[derive(Default)]
struct Stat {
    ticks: u64,
    /// A render pass's vertex stage (the rest of `ticks` is its fragment stage).
    vertex: u64,
    n: u64,
    max: u64,
    detail: String,
}

struct Stats {
    by_key: HashMap<String, Stat>,
    since: Instant,
    untimed: u64,
    shape: Shape,
}

static STATS: Mutex<Option<Stats>> = Mutex::new(None);

/// The time one pass's stages took, in ticks: its samples are (start, end) pairs, one per stage
/// (a compute encoder; a render pass's vertex then fragment stage). Metal writes an error value,
/// all ones, for a sample it could not take and zero for a stage that did not run; a pair that
/// says more than a second is not a stage's time either. Stages of other passes may run at the
/// same time (the vertex stage of the next pass during this one's fragments): the sum ranks
/// passes, it is not the GPU's busy time.
pub(crate) fn span(samples: &[u64]) -> Option<u64> {
    let ok = |s: u64| s != 0 && s != u64::MAX;
    let stages: Vec<u64> = samples
        .chunks_exact(2)
        .filter(|p| ok(p[0]) && ok(p[1]) && p[1] >= p[0] && p[1] - p[0] < 1_000_000_000)
        .map(|p| p[1] - p[0])
        .collect();
    (!stages.is_empty()).then(|| stages.iter().sum())
}

struct Finished {
    bufs: Vec<(Buf, usize)>,
    entries: Vec<Entry>,
    shape: Shape,
}

/// On the completion handler's thread, once the command buffer is done: resolves its samples,
/// adds them up, frees the buffers and, every 30 s, logs the ranking.
pub fn finish(pending: Pending) {
    let Pending { bufs, entries, shape, .. } = pending;
    let pending = Finished { bufs, entries, shape };
    let mut resolved: Vec<Option<Vec<u64>>> = Vec::with_capacity(pending.bufs.len());
    for (buf, used) in &pending.bufs {
        // SAFETY: the command buffer that wrote these samples has completed.
        let data = unsafe { buf.0.resolveCounterRange(NSRange::new(0, *used)) };
        resolved.push(data.map(|d| {
            let bytes = d.to_vec();
            bytes.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect()
        }));
    }
    {
        let mut stats = STATS.lock().unwrap_or_else(|e| e.into_inner());
        let stats = stats.get_or_insert_with(|| Stats {
            by_key: HashMap::new(),
            since: Instant::now(),
            untimed: 0,
            shape: Shape::default(),
        });
        stats.shape.add(pending.shape);
        for e in pending.entries {
            let samples = resolved.get(e.which).and_then(Option::as_ref).and_then(|s| s.get(e.first..e.first + e.count));
            let Some(ticks) = samples.and_then(span) else {
                stats.untimed += 1;
                continue;
            };
            let s = stats.by_key.entry(e.key).or_default();
            s.ticks += ticks;
            if let Some(&[a, b, _, _]) = samples {
                s.vertex += span(&[a, b]).unwrap_or(0);
            }
            s.n += 1;
            if ticks >= s.max {
                s.max = ticks;
                s.detail = e.detail;
            }
        }
        if stats.since.elapsed() >= EVERY {
            report(stats);
            stats.by_key.clear();
            stats.untimed = 0;
            stats.shape = Shape::default();
            stats.since = Instant::now();
        }
    }
    FREE.lock().unwrap_or_else(|e| e.into_inner()).extend(pending.bufs.into_iter().map(|(b, _)| b));
}

fn report(stats: &Stats) {
    let Some(ns) = ns_per_tick() else { return };
    let ms = |ticks: u64| ticks as f64 * ns / 1e6;
    let wall = stats.since.elapsed().as_secs_f64() * 1e3;
    let total: u64 = stats.by_key.values().map(|s| s.ticks).sum();
    let (mut compute, mut render) = (0u64, 0u64);
    for (k, s) in &stats.by_key {
        if k.starts_with("render") {
            render += s.ticks;
        } else {
            compute += s.ticks;
        }
    }
    let mut drawless: Vec<(&String, &u64)> = stats.shape.drawless.iter().collect();
    drawless.sort_by(|a, b| b.1.cmp(a.1));
    let drawless: Vec<String> = drawless.iter().take(6).map(|(k, n)| format!("{k} x{n}")).collect();
    let mut top: Vec<(&String, &Stat)> = stats.by_key.iter().collect();
    top.sort_by(|a, b| b.1.ticks.cmp(&a.1.ticks));
    let mut line = format!(
        "gpu pass time: {:.0} ms of passes in {wall:.0} ms ({:.1}%): compute {:.0} ms, render {:.0} ms; {} kinds, {} untimed; ns per tick {ns:.3}; top:",
        ms(total),
        100.0 * ms(total) / wall,
        ms(compute),
        ms(render),
        stats.by_key.len(),
        stats.untimed,
    );
    line += &format!(
        "\n  render passes {}: {} on the same attachments as the pass just before ({} of them clearing nothing); without draws: {}",
        stats.shape.render,
        stats.shape.same_targets,
        stats.shape.same_targets_loading,
        drawless.join(", "),
    );
    for (i, (k, s)) in top.iter().take(20).enumerate() {
        line += &format!(
            "\n  #{:<2} {:>7.1} ms {:>4.1}% n={:<6} avg={:>7.1} us max={:>7.1} us{}  {k}  [max: {}]",
            i + 1,
            ms(s.ticks),
            100.0 * s.ticks as f64 / total.max(1) as f64,
            s.n,
            ms(s.ticks) * 1e3 / s.n.max(1) as f64,
            ms(s.max) * 1e3,
            if k.starts_with("render") { format!(" (vertex {:.0}%)", 100.0 * s.vertex as f64 / s.ticks.max(1) as f64) } else { String::new() },
            s.detail,
        );
    }
    tracing::warn!("{line}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_reads_pass_and_dispatch() {
        assert_eq!(parse(None), Mode::Off);
        assert_eq!(parse(Some("1")), Mode::Pass);
        assert_eq!(parse(Some(" dispatch ")), Mode::Dispatch);
        assert_eq!(parse(Some("0")), Mode::Off);
    }

    #[test]
    fn a_span_skips_samples_metal_could_not_take() {
        assert_eq!(span(&[100, 250]), Some(150));
        // Render passes: vertex start/end, fragment start/end; a stage that did not run is 0.
        assert_eq!(span(&[0, 0, 300, 420]), Some(120));
        assert_eq!(span(&[100, 130, 300, 420]), Some(150));
        assert_eq!(span(&[u64::MAX, 40, 90, u64::MAX]), None);
        assert_eq!(span(&[0, u64::MAX]), None);
        // A pass with no draws: stale samples a few seconds apart are no stage's time.
        assert_eq!(span(&[5, 6_000_000_005]), None);
    }
}
