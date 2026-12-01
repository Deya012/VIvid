//! What the title-facing objects (`queue.rs`, `fence.rs`, `list.rs`) need from the native host,
//! generic over the backend: queues and fences by the title's object address, title lists cut at
//! memory-value waits, and `hold.rs`'s per-queue FIFO of held work in front of
//! [`NativeHost::execute`]. The macOS glue (`glue.rs`) instantiates it once with Metal.
//!
//! Ordering. Work on one title queue is one backend queue, so submissions run in the order they
//! were made. A list segment that waits for a memory value another queue's list writes stays on
//! the CPU side until the value is there (`hold.rs`; the GPU's own writes into title memory are
//! visible to the CPU as they land, there is no copy); everything else goes to the GPU at once and
//! is never waited for. Fence signals that need no CPU decision are encoded on the GPU
//! (`MTLSharedEvent`); behind held work they are held too, so that they stay in order. Fence
//! waits stay on the CPU until the backend reports completion. A committed producer can be
//! delayed or fail asynchronously; submission is not proof that an event will be signalled.

use super::host::NativeHost;
use super::list::{Binding, ComputePso, NativeList};
use super::memory::PoolTable;
use crate::hold::{Held, Item, ValueWait, World};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use victory_backend::resources::{Format, GraphicsBackend, PresentBackend};
#[cfg(target_os = "macos")]
use victory_metal::frame_time::{Metric, Timer};

/// A wait for a memory value (`Wait32BitValueX`, `Wait64BitValueX`): the value at `address`
/// (`bytes` 4 or 8, masked) compared with `reference` by a D3D12 comparison function.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wait {
    pub address: u64,
    pub bytes: u8,
    pub comparison: u32,
    pub reference: u64,
    pub mask: u64,
}

impl From<Wait> for ValueWait {
    fn from(w: Wait) -> ValueWait {
        ValueWait {
            address: w.address,
            bytes: w.bytes,
            comparison: w.comparison,
            reference: w.reference,
            mask: w.mask,
        }
    }
}

/// A title list: the recording [`NativeList`] plus the segments cut off it at waits recorded after
/// commands, each with the waits at its start.
pub struct TitleList<B: GraphicsBackend> {
    done: Vec<(NativeList<B>, Vec<Wait>)>,
    /// The list the calls record into, and the waits at its start.
    pub list: NativeList<B>,
    waits: Vec<Wait>,
    /// Waits recorded: the ones that cut a segment.
    pub cuts: u32,
    /// The title pipeline object `SetPipelineState` named last (0: none), and the primitive
    /// topology set (the console's `D3D_PRIMITIVE_TOPOLOGY`).
    pub pipeline: usize,
    pub topology: u32,
    /// The formats of the targets `OMSetRenderTargets` bound last.
    pub targets: TargetFormats,
    /// Whether every target `OMSetRenderTargets` bound last has a host texture. When one has
    /// none the binding is refused (a partial one would renumber the slots) and draws are
    /// dropped until the title binds a set the host can make.
    pub targets_ready: bool,
    /// The strides of the bound vertex buffers by slot, which a guessed pipeline is made from at
    /// its draw, and the title resources bound as targets (for the target trace).
    pub strides: Vec<u32>,
    pub target_keys: Vec<usize>,
}

/// The formats of a draw's bound colour and depth targets.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct TargetFormats {
    pub color: Vec<Format>,
    pub depth: Option<Format>,
}

impl<B: GraphicsBackend> Default for TitleList<B> {
    fn default() -> Self {
        TitleList {
            done: Vec::new(),
            list: NativeList::default(),
            waits: Vec::new(),
            cuts: 0,
            pipeline: 0,
            topology: 0,
            targets: TargetFormats::default(),
            targets_ready: true,
            strides: Vec::new(),
            target_keys: Vec::new(),
        }
    }
}

impl<B: GraphicsBackend> TitleList<B> {
    /// `Reset`.
    pub fn reset(&mut self) {
        *self = TitleList::default();
    }

    /// A wait recorded at the current position: at the start of the segment if it has no commands
    /// yet, else the segment ends here and the wait starts the next one (state carries over).
    pub fn wait(&mut self, w: Wait) {
        if !self.list.is_empty() {
            let segment = self.list.cut();
            self.done
                .push((segment, std::mem::replace(&mut self.waits, vec![w])));
            self.cuts += 1;
        } else {
            self.waits.push(w);
        }
    }

    /// The segments a submission runs, in order (copies: the title may reset and re-record).
    /// The copies clone `Rc`s that the title's recording threads clone and drop under the title's
    /// lock, and `Rc` counts are not atomic: `_locked` is there so that only a holder of the title
    /// (inside `glue::with_title`) can take them.
    pub fn segments<P: PresentBackend + super::host::DescriptorBackend>(&self, _locked: &Title<P>) -> Vec<(NativeList<B>, Vec<Wait>)> {
        self.done
            .iter()
            .map(|(l, w)| (l.snapshot(), w.clone()))
            .chain([(self.list.snapshot(), self.waits.clone())])
            .collect()
    }
}

/// Counters for the frame line and the tests.
#[derive(Default, Debug, Clone)]
pub struct Stats {
    /// Segments queued by `ExecuteCommandLists`.
    pub segments: u64,
    /// Groups of segments handed to the GPU (a piece is what `hold` runs together).
    pub pieces: u64,
    /// Pieces the host refused (an address outside the mapped pools, ...): logged, their fences
    /// are signalled all the same.
    pub refused: u64,
    /// Segments that waited for a memory value before they ran.
    pub waited: u64,
    /// Title textures detiled (again) because their memory changed.
    pub detiles: u64,
    /// Textures whose layout the host cannot detile (counted once per content).
    pub undetilable: u64,
}

/// Why a mesh dispatch could not be recorded. Retained in the pipeline cache so every
/// attempted dispatch is counted, while shader diagnostics are emitted only once.
#[derive(Clone, Copy, Debug)]
pub enum MeshRefusal { OverLimit, ConversionFailed, NoPipeline }

/// What a title pipeline object became on the host.
pub enum Pipe<B: GraphicsBackend> {
    Compute(Rc<ComputePso<B>>),
    /// With the argument layout of its translated shaders (none: the title's root as it is).
    /// A mesh pipeline is one too (its backend pipeline has a mesh thread-group size).
    Render(Rc<B::RenderPipeline>, Option<Rc<Binding>>),
    MeshRefused(MeshRefusal),
    /// A guessed graphics pipeline (`VICTORY_GUESS_GRAPHICS`): made, per target formats and
    /// vertex strides, at its draws.
    Guess(Rc<Guessed<B>>),
    /// A guessed graphics slot without a vertex producer.
    #[cfg(target_os = "macos")]
    Skipped,
    /// The host refused it (the reason is logged and counted once); work using it is dropped.
    Refused,
}

impl<B: GraphicsBackend> Clone for Pipe<B> {
    fn clone(&self) -> Self {
        match self {
            Pipe::Compute(p) => Pipe::Compute(p.clone()),
            Pipe::Render(p, b) => Pipe::Render(p.clone(), b.clone()),
            Pipe::MeshRefused(r) => Pipe::MeshRefused(*r),
            Pipe::Guess(g) => Pipe::Guess(g.clone()),
            #[cfg(target_os = "macos")]
            Pipe::Skipped => Pipe::Skipped,
            Pipe::Refused => Pipe::Refused,
        }
    }
}

/// The shaders of a guessed pipeline and the host pipelines made from them so far.
pub struct Guessed<B: GraphicsBackend> {
    pub vs: Arc<victory_shader::emit::HostShader>,
    pub ps: Option<Arc<victory_shader::emit::HostShader>>,
    pub name: String,
    /// The pipeline's state with the targets of its draw ([`Graphics::for_draw`] completes it).
    pub state: super::state::Graphics,
    /// The vertex shader's container, translated again for rectangle lists at the first such draw.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) vs_source: Arc<crate::pipeline::Shader>,
    /// By the formats and strides they were made for.
    pub made: std::cell::RefCell<HashMap<String, Pipe<B>>>,
}

/// An operation that must keep its place between list submissions in the held FIFO.
enum QueuedAction<B: PresentBackend + super::host::DescriptorBackend> {
    Signal(Rc<B::Queue>, Rc<B::Fence>, u64),
    /// A Signal whose queue or fence the backend could not make yet: its queue, fence key
    /// ([`GHOST`] once released), the fence's initial value, the value. Held until
    /// [`Title::make_unmade`] makes both.
    Unmade(UnmadeQueue<B::Queue>, usize, u64, u64),
    Present(Rc<B::Queue>, Rc<B::Surface>, Vec<Rc<B::Texture>>),
}

/// The queue of a [`QueuedAction::Unmade`] Signal.
enum UnmadeQueue<Q> {
    /// Made: kept, as the Signal follows its work, whatever becomes of the title's queue.
    Made(Rc<Q>),
    /// Title queue not made yet.
    Key(usize),
    /// Released before it was made: nothing ran on it, so any queue serves, its own alone.
    Gone,
}

/// Queue Signals and Waits, and CPU Signals, whose queue or fence the backend could not make when
/// the title asked: dropped, the title waited for good, or a queue ran ahead. Made at a later pump
/// ([`Title::make_unmade`]). After BareMetalVI b354f3b76 (#585, opelly27, GPL-3.0) and, for Signals,
/// b48da097a (#532, buddybot89).
#[derive(Default)]
struct Unmade {
    /// Tokens of [`QueuedAction::Unmade`] Signals.
    signals: Vec<usize>,
    /// Waits by token: their fence key and its initial value.
    waits: HashMap<usize, (usize, u64)>,
    /// The value a CPU Signal set, by fence key: the fence is made at it.
    cpu: HashMap<usize, u64>,
    /// When the backend may be asked again (not at every poll the title spins on).
    retry_at: Option<std::time::Instant>,
    /// Ghost keys handed out so far ([`GHOST`]).
    ghosts: usize,
}

/// How long after the backend could not make a queue or fence it is asked again.
const UNMADE_RETRY: std::time::Duration = std::time::Duration::from_millis(4);

/// The bit of a ghost key: a fence the title released while Signals or Waits for it were held and
/// not bound to it yet. They stay paired with each other and with nothing else. A title fence key
/// is a user-space address, so it never has this bit.
const GHOST: usize = 1 << 63;

impl Unmade {
    fn value(&self, key: usize, initial: u64) -> u64 {
        self.cpu.get(&key).copied().unwrap_or(initial)
    }

    fn refers_to<B: PresentBackend + super::host::DescriptorBackend>(&self, key: usize, actions: &HashMap<usize, QueuedAction<B>>) -> bool {
        self.waits.values().any(|&(k, _)| k == key)
            || self.signals.iter().any(|n| matches!(actions.get(n), Some(QueuedAction::Unmade(_, f, ..)) if *f == key))
    }

    /// The backend failed: a new failure does not put off the retry of an older one.
    fn failed(&mut self, what: &str, error: &str) {
        static FAILURES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let failures = FAILURES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        if failures.is_power_of_two() {
            tracing::warn!(error, failures, "{what} could not be made; held until it can be");
        }
        self.retry_at.get_or_insert(std::time::Instant::now() + UNMADE_RETRY);
    }
}

type FlowSnap<T> = (u32, String, Rc<T>, u32, [usize; 3]);

pub struct Title<B: PresentBackend + super::host::DescriptorBackend> {
    pub host: NativeHost<B>,
    /// Host pipelines by title pipeline object, made at first use.
    pub pipelines: HashMap<usize, Pipe<B>>,
    /// Rectangle-output variants, separate from ordinary and guessed-strip pipelines.
    pub rect_pipes: HashMap<(usize, TargetFormats), Pipe<B>>,
    /// Host pipelines of the console's pipelines (whose state names no target formats) by title
    /// pipeline object and the targets of the draw ([`super::console_state`]).
    pub console_pipes: HashMap<(usize, TargetFormats), Pipe<B>>,
    /// Host pipelines of compute pipelines dispatched with thread counts (`DispatchX`), whose
    /// shader is translated for that, by title pipeline object.
    pub thread_pipes: HashMap<usize, Pipe<B>>,
    /// `VICTORY_TRACE_FLOW_SNAP`: copies of a colour target made on the GPU in the middle of a
    /// captured frame (sequence number, what the copy follows, the copy, format, [width, height, depth]).
    pub flow_snaps: Vec<FlowSnap<B::Texture>>,
    /// What the shader path did, and refused.
    pub shaders: super::shaders::ShaderStats,
    /// How long a new pipeline may hold the frame while Metal compiles it (`glue::compile_wait`);
    /// past it the pipeline is put off (`ShaderStats::put_off`).
    pub compile_wait: std::time::Duration,
    pub(super) libraries: super::shaders::Libraries<B>,
    pub(super) textures: super::textures::Textures<B>,
    /// The byte budget of host texture copies ([`Self::keep_to_budget`]).
    pub(super) budget: super::textures::Budget,
    /// GPU-written textures waiting to be copied back into title memory.
    pub(super) back: super::textures::Back<B>,
    /// Sampled textures realized but not yet uploaded once.
    pub(super) unloaded: std::collections::HashSet<usize>,
    /// Submission sync serial advanced by `Title::sync_jobs_within`, used to expire `hot_keys`
    /// after `HOT` submissions even when a round-robin probe budget cannot visit all of them.
    pub(super) sync_serial: u64,
    /// Keys of textures currently in the fast per-submission probe set (`hot_until > 0`).
    pub(super) hot_keys: Vec<usize>,
    /// Round-robin cursor into `hot_keys` when the time budget ends before all are probed.
    pub(super) hot_cursor: usize,
    /// Keys of textures whose last upload was blank, probed after `hot_keys` until written.
    pub(super) blank_keys: Vec<usize>,
    pub(super) blank_cursor: usize,
    /// Reusable scratch buffer for hot-texture probes (avoids per-submission allocations).
    pub(super) probe_buf: Vec<u8>,
    /// The frame whose probes were timed last, and what they took (`VICTORY_PROBE_PER_FRAME`).
    #[cfg(target_os = "macos")]
    pub(super) probe_frame: (u64, std::time::Duration),
    /// Where `Present` shows frames, if the app gave a layer.
    pub(super) surface: Option<Rc<B::Surface>>,
    /// Title textures no view has named yet.
    pub(super) pending: HashMap<usize, super::textures::TextureInfo>,
    /// Textures placed in title memory (no resource object), by address: their key and pool.
    pub(super) placed: std::collections::BTreeMap<u64, (usize, usize)>,
    /// The largest placed texture's size: how far before an address a placed texture over it can
    /// start ([`Self::texture_placed`]).
    pub(super) placed_reach: u64,
    /// Title textures whose host texture is another's, laid out identically over the same memory
    /// ([`Self::realize`]): that other key (in `textures`), and their own description.
    pub(super) copies_of: HashMap<usize, (usize, super::textures::TextureInfo)>,
    /// Keys in `textures` by the title memory they start at.
    pub(super) at_memory: HashMap<usize, Vec<usize>>,
    /// Keys whose host texture keeps every level whatever `VICTORY_TEXTURE_DROP_TOP_MIP` says: a
    /// GPU copy named a level it would have been made without ([`Self::full_levels`]).
    pub(super) full: std::collections::HashSet<usize>,
    /// Textures a draw that takes views from the heap at indices in its constants named, with the
    /// submission (`sync_serial`) it was recorded before (`textures/bake.rs`): kept meanwhile.
    pub(super) heap_read: HashMap<usize, u64>,
    /// Resource objects the GPU writes whose texture placed views over the same memory cannot
    /// show (block-compressed views of plain texels of the block's size): the views' keys, and
    /// how many more submissions copy the object's texture into theirs
    /// ([`Self::alias_copies`]).
    pub(super) alias_copies: HashMap<usize, (Vec<usize>, u64)>,
    /// Placed copies another placement covered, mapped to the displacing key; given up once safe
    /// ([`Self::give_up_covered`]).
    pub(super) covered: HashMap<usize, usize>,
    /// The covered copies [`Self::give_up_covered`] has still to check in its current sweep.
    pub(super) covered_queue: Vec<usize>,
    /// Give up covered copies by clearing the entries that show them, unless
    /// `VICTORY_COVERED_CLEAR=0` (upstream's wait: a covered copy goes once no entry shows it).
    /// Neither is right: clearing nulls textures the title samples, and the wait's extra copies
    /// came with GPU hangs as the opening cutscene starts (docs/native-host.md, "The opening
    /// cutscene's outfit"; "Interior lighting after the merge", cause 2).
    pub(super) covered_clear: bool,
    pub(super) covered_history: super::textures::CoveredHistory,
    /// When `VICTORY_TRACE_MEMORY` last logged ([`Self::trace_memory`]).
    pub(super) memory_logged: Option<std::time::Instant>,
    /// `VICTORY_PLACED_AGAIN=1`: a description placed again over other bytes than its copy holds
    /// is read again at once ([`Self::placed_again`]). Off by default: not shown to help in a
    /// run, and it writes into host textures work in flight may use (docs/native-host.md, "The
    /// opening cutscene's outfit").
    pub(super) reread_placed: bool,
    /// What `VICTORY_TRACE_STALE` remembers between its checks.
    pub(super) stale: super::textures::StaleAudit,
    /// Resource objects whose host texture placed views name too: each view's address, key and
    /// description.
    pub(super) shared: HashMap<usize, Vec<(u64, usize, super::textures::TextureInfo)>>,
    queues: HashMap<usize, Rc<B::Queue>>,
    fences: HashMap<usize, Rc<B::Fence>>,
    pub(super) held: Held<Rc<NativeList<B>>>,
    /// Operations held behind work, indexed by the token in a FIFO Signal item.
    actions: HashMap<usize, QueuedAction<B>>,
    next_action: usize,
    /// The highest value each fence was told to reach, and when that changed (diagnostics).
    requested: HashMap<usize, (u64, std::time::Instant)>,
    /// Unique wait tokens retain fence instances independently of title address reuse.
    waiting: HashMap<usize, Rc<B::Fence>>,
    /// What the backend could not make yet.
    unmade: Unmade,
    /// Backend fences of ghost keys ([`GHOST`]): not title fences, so not in `fences`.
    ghosts: HashMap<usize, Rc<B::Fence>>,
    pub stats: Stats,
}

impl<B: PresentBackend + super::host::DescriptorBackend> Title<B> {
    pub fn new(backend: B, memory: Arc<PoolTable>) -> Self {
        let host = NativeHost::with_memory(backend, memory);
        host.collect_written(std::env::var("VICTORY_TEXTURE_BACK").as_deref() == Ok("1"));
        Title {
            host,
            pipelines: HashMap::new(),
            rect_pipes: HashMap::new(),
            console_pipes: HashMap::new(),
            thread_pipes: HashMap::new(),
            flow_snaps: Vec::new(),
            shaders: Default::default(),
            compile_wait: std::time::Duration::MAX,
            libraries: Default::default(),
            textures: Default::default(),
            budget: Default::default(),
            back: Default::default(),
            unloaded: std::collections::HashSet::new(),
            sync_serial: 0,
            hot_keys: Vec::new(),
            hot_cursor: 0,
            blank_keys: Vec::new(),
            blank_cursor: 0,
            probe_buf: Vec::new(),
            #[cfg(target_os = "macos")]
            probe_frame: Default::default(),
            surface: None,
            pending: HashMap::new(),
            placed: Default::default(),
            shared: HashMap::new(),
            placed_reach: 0,
            copies_of: HashMap::new(),
            at_memory: HashMap::new(),
            full: Default::default(),
            heap_read: HashMap::new(),
            alias_copies: HashMap::new(),
            covered: Default::default(),
            covered_queue: Default::default(),
            covered_clear: std::env::var("VICTORY_COVERED_CLEAR").as_deref() != Ok("0"),
            covered_history: Default::default(),
            memory_logged: None,
            reread_placed: std::env::var("VICTORY_PLACED_AGAIN").as_deref() == Ok("1"),
            stale: Default::default(),
            queues: HashMap::new(),
            fences: HashMap::new(),
            requested: HashMap::new(),
            waiting: HashMap::new(),
            unmade: Unmade::default(),
            ghosts: HashMap::new(),
            held: Held::new(),
            actions: HashMap::new(),
            next_action: 0,
            stats: Stats::default(),
        }
    }

    fn queue(&mut self, key: usize) -> Result<Rc<B::Queue>, String> {
        if let Some(q) = self.queues.get(&key) {
            return Ok(q.clone());
        }
        let q = Rc::new(self.host.backend.create_queue()?);
        self.queues.insert(key, q.clone());
        Ok(q)
    }

    /// The backend fence of title fence `key`, made with `initial` the first time.
    pub fn fence(&mut self, key: usize, initial: u64) -> Result<Rc<B::Fence>, String> {
        if let Some(f) = self.fences.get(&key) {
            return Ok(f.clone());
        }
        // At the value a CPU Signal gave it while it could not be made.
        let f = Rc::new(self.host.backend.create_fence(self.unmade.value(key, initial))?);
        self.unmade.cpu.remove(&key);
        self.fences.insert(key, f.clone());
        Ok(f)
    }

    /// The title released fence `key`.
    pub fn forget_fence(&mut self, key: usize) {
        self.ghost(key);
        self.fences.remove(&key);
        self.requested.remove(&key);
        self.unmade.cpu.remove(&key);
    }

    /// Moves what is held for title fence `key`, which the title released, to a new ghost key, with
    /// the backend fence if it was made: a new fence at the address must not take it.
    fn ghost(&mut self, key: usize) {
        if !self.unmade.refers_to(key, &self.actions) {
            return;
        }
        let ghost = GHOST | self.unmade.ghosts;
        self.unmade.ghosts += 1;
        for n in &self.unmade.signals {
            if let Some(QueuedAction::Unmade(_, f, ..)) = self.actions.get_mut(n)
                && *f == key
            {
                *f = ghost;
            }
        }
        for (k, _) in self.unmade.waits.values_mut().filter(|(k, _)| *k == key) {
            *k = ghost;
        }
        if let Some(v) = self.unmade.cpu.remove(&key) {
            self.unmade.cpu.insert(ghost, v);
        }
        if let Some(f) = self.fences.get(&key) {
            self.ghosts.insert(ghost, f.clone());
        }
    }

    /// The backend fence of held item key `key` (a title fence or a ghost), made when `create`,
    /// else only one that exists.
    fn unmade_fence(&mut self, key: usize, initial: u64, create: bool) -> Option<Rc<B::Fence>> {
        if key & GHOST == 0 {
            return if create { self.fence(key, initial).ok() } else { self.fences.get(&key).cloned() };
        }
        if let Some(f) = self.ghosts.get(&key) {
            return Some(f.clone());
        }
        if !create {
            return None;
        }
        let f = Rc::new(self.host.backend.create_fence(self.unmade.value(key, initial)).ok()?);
        self.unmade.cpu.remove(&key);
        self.ghosts.insert(key, f.clone());
        Some(f)
    }

    /// Binds held Signals and Waits the backend could not serve ([`Unmade`]) to their queue and
    /// fence once those exist; with `create` the backend is asked to make them. The rest stay held.
    fn make_unmade(&mut self, create: bool) {
        for n in std::mem::take(&mut self.unmade.signals) {
            let Some(QueuedAction::Unmade(queue, fence, initial, value)) = self.actions.get(&n) else { continue };
            let (fence, initial, value) = (*fence, *initial, *value);
            let queue = match queue {
                UnmadeQueue::Made(q) => Some(q.clone()),
                UnmadeQueue::Gone if create => self.host.backend.create_queue().ok().map(Rc::new),
                UnmadeQueue::Gone => None,
                &UnmadeQueue::Key(key) if create => self.queue(key).ok(),
                UnmadeQueue::Key(key) => self.queues.get(key).cloned(),
            };
            match (queue, self.unmade_fence(fence, initial, create)) {
                (Some(q), Some(f)) => {
                    self.actions.insert(n, QueuedAction::Signal(q, f, value));
                }
                (made, _) => {
                    // A queue made now is kept, as its fence may still be refused for long.
                    if let (Some(made), Some(QueuedAction::Unmade(q, ..))) = (made, self.actions.get_mut(&n)) {
                        *q = UnmadeQueue::Made(made);
                    }
                    self.unmade.signals.push(n);
                }
            }
        }
        let waits: Vec<(usize, (usize, u64))> = self.unmade.waits.iter().map(|(&t, &w)| (t, w)).collect();
        for (token, (key, initial)) in waits {
            if let Some(f) = self.unmade_fence(key, initial, create) {
                self.unmade.waits.remove(&token);
                self.waiting.insert(token, f);
            }
        }
        // A ghost goes with the last held item that refers to it (bound ones hold its `Rc`).
        let Title { ghosts, unmade, actions, .. } = self;
        ghosts.retain(|&g, _| unmade.refers_to(g, actions));
        let dead: Vec<usize> = unmade.cpu.keys().copied().filter(|&k| k & GHOST != 0 && !unmade.refers_to(k, actions)).collect();
        for k in dead {
            unmade.cpu.remove(&k);
        }
        if create {
            let left = !unmade.signals.is_empty() || !unmade.waits.is_empty();
            unmade.retry_at = left.then(|| std::time::Instant::now() + UNMADE_RETRY);
        }
    }

    /// The title released queue `key`; held work stays held (the title does not do it).
    pub fn forget_queue(&mut self, key: usize) {
        // Held Signals keep the queue if it was made since; the rest must not make one for its key,
        // which the title's next queue may take.
        for n in &self.unmade.signals {
            if let Some(QueuedAction::Unmade(q, ..)) = self.actions.get_mut(n)
                && matches!(q, UnmadeQueue::Key(k) if *k == key)
            {
                *q = self.queues.get(&key).map_or(UnmadeQueue::Gone, |made| UnmadeQueue::Made(made.clone()));
            }
        }
        self.queues.remove(&key);
    }

    /// Every title fence with a backend fence and the value it has completed: what the title's own
    /// copy of the value (read from memory) is raised to.
    pub fn completed(&mut self) -> Vec<(usize, u64)> {
        let values: Vec<(usize, u64)> = self
            .fences
            .iter()
            .map(|(k, f)| (*k, self.host.backend.completed(f)))
            .collect();
        for &(key, done) in &values {
            if self.requested.get(&key).is_some_and(|&(want, _)| done >= want) {
                self.requested.remove(&key);
            }
        }
        // After the values are read: the work they cover is done, so what it wrote is in title
        // memory before the title sees them.
        self.copy_back();
        values
    }

    /// Fence `key`'s completed value (made with `initial` if it has no backend fence yet).
    pub fn fence_value(&mut self, key: usize, initial: u64) -> u64 {
        let value = match self.fence(key, initial) {
            Ok(f) => self.host.backend.completed(&f),
            Err(_) => self.unmade.value(key, initial),
        };
        // As in `completed`: read first, then copy back.
        self.copy_back();
        value
    }

    /// `ID3D12Fence::Signal`: the value is reached now; queues waiting for it go on.
    pub fn signal_cpu(&mut self, key: usize, initial: u64, value: u64) {
        match self.fence(key, initial) {
            Ok(f) => self.host.backend.signal(&f, value),
            // Kept: the title reads it back, Waits for it go on, the fence is made at it.
            Err(e) => {
                self.unmade.failed("a CPU Signal's fence", &e);
                self.unmade.cpu.insert(key, value);
            }
        }
        self.pump();
    }

    /// Whether fence `key` reached `value`; pumps held work first, so that a wait for a fence
    /// signalled behind a memory-value wait can make progress when the caller polls.
    pub fn try_wait(&mut self, key: usize, initial: u64, value: u64) -> bool {
        self.pump();
        self.fence_value(key, initial) >= value
    }

    /// What blocks a thread until work already submitted signals `value` of fence `key`
    /// (`ComputeBackend::blocker`), when nothing is held that a pump could let go.
    pub fn blocker(&mut self, key: usize, initial: u64, value: u64) -> Option<Box<dyn FnOnce(u64) -> bool>> {
        if !self.held.is_empty() {
            return None;
        }
        let f = self.fence(key, initial).ok()?;
        self.host.backend.blocker(&f, value)
    }

    /// `ExecuteCommandLists` on title queue `queue`: the lists' segments join what the queue holds
    /// and whatever may run goes to the GPU.
    pub fn submit(&mut self, queue: usize, segments: Vec<(NativeList<B>, Vec<Wait>)>) {
        let named = self.keep_named(segments.iter().map(|(l, _)| l));
        #[cfg(target_os = "macos")]
        self.keep_table_textures(segments.iter().map(|(l, _)| l));
        self.sync_dirty();
        self.submit_synced(queue, segments);
        self.let_named_go(named);
    }

    /// [`Self::submit`] once the textures are in step with title memory ([`Self::sync_dirty`]).
    pub fn submit_synced(&mut self, queue: usize, segments: Vec<(NativeList<B>, Vec<Wait>)>) {
        for (list, waits) in segments {
            self.stats.segments += 1;
            let waits: Vec<ValueWait> = waits.into_iter().map(Into::into).collect();
            self.held.push(queue, Item::Segment(Rc::new(list), waits));
        }
        // After the lists: what they wrote into objects that placed views of other formats read.
        if let Some(copies) = self.alias_copy_list() {
            self.stats.segments += 1;
            self.held.push(queue, Item::Segment(Rc::new(copies), Vec::new()));
        }
        self.pump();
    }

    /// `ID3D12CommandQueue::Signal`: retain the action at its queue's head
    /// until submission succeeds, including when no earlier work is held.
    pub fn signal_queue(&mut self, queue: usize, fence: usize, initial: u64, value: u64) {
        let r = self.requested.entry(fence).or_insert((0, std::time::Instant::now()));
        if value > r.0 {
            *r = (value, std::time::Instant::now());
        }
        let n = self.next_action;
        self.next_action += 1;
        let action = match (self.queue(queue), self.fence(fence, initial)) {
            (Ok(q), Ok(f)) => QueuedAction::Signal(q, f, value),
            (made, f) => {
                let q = match made {
                    Ok(q) => {
                        self.unmade.failed("a queue Signal's fence", &f.err().unwrap_or_default());
                        UnmadeQueue::Made(q)
                    }
                    Err(e) => {
                        self.unmade.failed("a queue Signal's queue", &e);
                        UnmadeQueue::Key(queue)
                    }
                };
                self.unmade.signals.push(n);
                QueuedAction::Unmade(q, fence, initial, value)
            }
        };
        self.actions.insert(n, action);
        self.held.push(queue, Item::Signal(n, 0));
        self.pump();
    }

    /// Queue waits remain on the CPU until completion, including committed producers.
    pub fn wait_queue(&mut self, queue: usize, fence: usize, initial: u64, value: u64) {
        // A fence that cannot be made now is at its initial value, or a CPU Signal's.
        let made = self.fence(fence, initial);
        let done = match &made {
            Ok(f) => self.host.backend.completed(f),
            Err(_) => self.unmade.value(fence, initial),
        };
        if self.held.holds_work(queue) || done < value {
            let token = self.next_action;
            self.next_action += 1;
            match made {
                Ok(f) => {
                    self.waiting.insert(token, f);
                }
                Err(e) => {
                    self.unmade.failed("a queue Wait's fence", &e);
                    self.unmade.waits.insert(token, (fence, initial));
                }
            }
            self.held.push(queue, Item::FenceWait(token, value));
        }
        self.pump();
    }

    /// A conservative O(1) summary published before releasing TITLE. GPU completion can
    /// discharge these obligations but cannot create one; every producer holds TITLE.
    #[cfg(target_os = "macos")]
    pub(super) fn timer_needed(&self) -> bool {
        !self.held.is_empty() || !self.requested.is_empty() || self.back.has_pending()
    }

    /// Runs the heads of held queues that may run, until none can.
    pub fn pump(&mut self) {
        #[cfg(target_os = "macos")]
        let _pump = Timer::counted(Metric::Pump, Metric::Pumps);
        if self.held.is_empty() {
            return;
        }
        if !self.unmade.signals.is_empty() || !self.unmade.waits.is_empty() || !self.ghosts.is_empty() || !self.unmade.cpu.is_empty() {
            let create = self.unmade.retry_at.is_none_or(|at| std::time::Instant::now() >= at);
            self.make_unmade(create);
        }
        let Title {
            host,
            queues,
            waiting,
            unmade,
            held,
            actions,
            stats,
            back,
            ..
        } = self;
        let memory = host.memory();
        let read = |address: u64, bytes: u8| read_title(&memory, address, bytes);
        let fence = |f: usize| match waiting.get(&f) {
            Some(fence) => host.backend.completed(fence),
            // Not made yet: at its initial value, or a CPU Signal's.
            None => unmade.waits.get(&f).map_or(0, |&(key, initial)| unmade.value(key, initial)),
        };
        let mut run = |queue: usize, lists: Vec<Rc<NativeList<B>>>| {
            stats.pieces += 1;
            let Some(q) = queues.get(&queue).cloned() else {
                return;
            };
            let refs: Vec<&NativeList<B>> = lists.iter().map(|l| &**l).collect();
            let ours = back.next(host, queue);
            let signals: Vec<(&B::Fence, u64)> = ours.iter().map(|(f, v)| (&**f, *v)).collect();
            if let Err(e) = host.execute(&q, &refs, &[], &signals) {
                stats.refused += 1;
                tracing::warn!(error = %e, "a piece of title work was refused");
            }
            back.submitted(host, ours);
        };
        let mut signal = |n: usize, _: u64| {
            match actions.get(&n) {
                Some(QueuedAction::Signal(q, f, value)) => {
                    if let Err(e) = host.execute(q, &[], &[], &[(&**f, *value)]) {
                        tracing::warn!(error = %e, "a held fence signal was not queued; retaining it for retry");
                        return false;
                    }
                }
                Some(QueuedAction::Present(queue, surface, planes)) => {
                    let planes: Vec<&B::Texture> = planes.iter().map(|t| &**t).collect();
                    match host.backend.try_present(queue, surface, &planes) {
                        Ok(false) => return false,
                        Ok(true) => {}
                        Err(e) => tracing::warn!(error = %e, "a held present was not queued"),
                    }
                }
                Some(QueuedAction::Unmade(..)) => return false,
                None => {}
            }
            actions.remove(&n);
            true
        };
        let done = held.pump(&mut World {
            read: &read,
            fence: &fence,
            run: &mut run,
            signal: &mut signal,
        });
        stats.waited += done.waited.len() as u64;
        for token in done.retired_waits {
            waiting.remove(&token);
            unmade.waits.remove(&token);
        }
    }

    /// The backend queue of each title queue made so far.
    pub fn backend_queues(&self) -> impl Iterator<Item = (usize, &B::Queue)> {
        self.queues.iter().map(|(k, q)| (*k, &**q))
    }

    /// Queues whose head has been held longer than `limit`: a line each, with the waits that do
    /// not hold (address, comparison, reference, mask, current value).
    pub fn stuck(&self, limit: std::time::Duration) -> Vec<String> {
        let mut out: Vec<String> = self
            .requested
            .iter()
            .filter_map(|(k, &(want, since))| {
                let f = self.fences.get(k)?;
                let done = self.host.backend.completed(f);
                (done < want && since.elapsed() >= limit)
                    .then(|| format!("fence {k:#x}: signal of {want} requested {:.1?} ago, GPU at {done}", since.elapsed()))
            })
            .collect();
        let memory = self.host.memory();
        let read = |address: u64, bytes: u8| read_title(&memory, address, bytes);
        out.extend(self
            .held
            .blocked(&read)
            .into_iter()
            .filter(|(.., since, _)| *since >= limit)
            .map(|(q, items, since, unmet)| {
                let waits: Vec<String> = unmet
                    .iter()
                    .map(|w| {
                        format!(
                            "{:#x} cmp {} ref {:#x} mask {:#x} now {:?}",
                            w.address,
                            w.comparison,
                            w.reference,
                            w.mask,
                            read(w.address, w.bytes)
                        )
                    })
                    .collect();
                format!("queue {q:#x}: {items} held, head for {since:.1?}, waits {waits:?}")
            }));
        out
    }

    /// Gives the host the app's drawable layer (`CAMetalLayer` on Metal, by address): frames the
    /// title presents are shown there from now on.
    pub fn set_surface(&mut self, layer: *mut std::ffi::c_void) -> Result<(), String> {
        self.surface = Some(Rc::new(self.host.backend.create_surface(layer)?));
        Ok(())
    }

    /// `PresentX`: show title textures `keys` after all earlier work on `queue`, including held
    /// work: the first under the others, each later one blended over by its alpha.
    /// `Ok(true)` means accepted (possibly deferred); deferred errors are logged by pump.
    /// `Ok(false)` when there is no surface or the title has none of these textures.
    pub fn present(&mut self, queue: usize, keys: &[usize]) -> Result<bool, String> {
        self.pump();
        if self.surface.is_none() {
            return Ok(false);
        }
        let tex: Vec<_> = keys.iter().filter_map(|&k| self.texture_of(k)).collect();
        if tex.is_empty() {
            return Ok(false);
        }
        let q = self.queue(queue)?;
        if let Some(surface) = &self.surface {
            let n = self.next_action;
            self.next_action += 1;
            self.actions.insert(n, QueuedAction::Present(q, surface.clone(), tex));
            self.held.push(queue, Item::Signal(n, 0));
        }
        self.pump();
        Ok(true)
    }

    /// The surface presented to (to read the frame counter, say).
    pub fn surface(&self) -> Option<&B::Surface> {
        self.surface.as_deref()
    }

    /// Whether any queue holds work (a timer should test it again soon).
    pub fn holds(&self) -> bool {
        !self.held.is_empty()
    }

    /// Makes sure title queue `key` has a backend queue before work is held for it.
    pub fn ensure_queue(&mut self, key: usize) -> Result<(), String> {
        self.queue(key).map(|_| ())
    }
}

/// The value a wait tests: from the pool when the address lies in one, else read from the
/// process's own memory (which may fault-free fail: the read is checked by the kernel).
fn read_title(memory: &PoolTable, address: u64, bytes: u8) -> Option<u64> {
    let n = usize::from(bytes.min(8));
    let at = match memory.resolve(address, n as u64) {
        Some((_, p)) => p,
        None => address as *const u8,
    };
    let mut v = [0u8; 8];
    crate::native::safe_read(at, &mut v[..n]).then(|| u64::from_le_bytes(v))
}

#[cfg(all(test, target_os = "macos"))]
mod scheduling_tests {
    use super::*;
    use victory_backend::backend::ComputeBackend;
    use victory_metal::metal::Metal;

    #[test]
    fn signalling_a_fence_releases_all_its_queued_wait_tokens() {
        let Ok(metal) = Metal::new() else {
            eprintln!("skipping fence test: no Metal device");
            return;
        };
        let mut title = Title::new(metal, Arc::new(PoolTable::default()));
        for _ in 0..1024 {
            title.wait_queue(1, 10, 0, 1);
        }
        title.wait_queue(2, 20, 0, 1);
        title.pump();
        title.pump();
        assert_eq!(title.waiting.len(), 1025);

        title.signal_cpu(10, 0, 1);
        assert!(!title.held.holds_work(1));
        assert!(title.held.holds_work(2));
        assert_eq!(title.waiting.len(), 1);
        title.signal_cpu(20, 0, 1);
        assert!(title.waiting.is_empty());
    }

    #[test]
    fn a_wait_retains_its_fence_across_release_and_address_reuse() {
        let Ok(metal) = Metal::new() else { return };
        let mut title = Title::new(metal, Arc::new(PoolTable::default()));
        title.ensure_queue(1).unwrap();
        let old = title.fence(10, 0).unwrap();
        let weak = Rc::downgrade(&old);
        title.wait_queue(1, 10, 0, 5);
        title.forget_fence(10);
        drop(old);
        assert!(weak.upgrade().is_some(), "queued wait owns the backend fence");
        title.signal_cpu(10, 0, 5); // A new fence at the same title address.
        assert!(title.held.holds_work(1), "the replacement must not satisfy the old wait");
        title.host.backend.signal(&weak.upgrade().unwrap(), 5);
        title.pump();
        assert!(!title.held.holds_work(1));
        assert!(weak.upgrade().is_none(), "completed waits release their retained fences");
    }

    #[test]
    fn a_committed_producer_does_not_put_an_unsatisfied_wait_on_metal() {
        let Ok(metal) = Metal::new() else { return };
        let mut title = Title::new(metal, Arc::new(PoolTable::default()));
        let producer = title.queue(1).unwrap();
        title.ensure_queue(2).unwrap();
        let gate = title.fence(10, 0).unwrap();
        // Deliberately stall a backend producer. A title wait must stay CPU-side even after
        // its signal commits; the same rule applies if this producer subsequently fails.
        title.host.execute(&producer, &[], &[(&*gate, 1)], &[]).unwrap();
        title.signal_queue(1, 20, 0, 7);
        title.wait_queue(2, 20, 0, 7);
        assert!(title.held.holds_work(2));
        title.host.backend.signal(&gate, 1);
        let start = std::time::Instant::now();
        while title.held.holds_work(2) {
            assert!(start.elapsed() < std::time::Duration::from_secs(3));
            title.pump();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod timer_cpu_tests {
    use super::*;
    use crate::native::host::mirror_tests::Recording;
    use victory_backend::backend::ComputeBackend;

    #[test]
    fn timer_obligations_survive_holds_and_unsignalled_fences() {
        let mut t = Title::new(Recording::default(), Arc::new(PoolTable::default()));
        assert!(!t.timer_needed());
        t.signal_queue(1, 2, 0, 3);
        assert!(t.timer_needed(), "submission is not completion");
        t.completed();
        assert!(t.timer_needed());
        let f = t.fence(2, 0).unwrap();
        t.host.backend.signal(&f, 3);
        assert_eq!(t.completed(), vec![(2, 3)]);
        assert!(!t.timer_needed());
        t.wait_queue(1, 2, 0, 4);
        assert!(t.timer_needed(), "memory/fence waits must keep polling");
        t.signal_cpu(2, 0, 4);
        t.completed();
        assert!(!t.timer_needed());
        t.signal_queue(1, 3, 0, 1);
        assert!(t.timer_needed());
        t.forget_fence(3);
        assert!(!t.timer_needed());
    }

    fn recording() -> Title<Recording> {
        let t = Title::new(Recording::default(), Arc::new(PoolTable::default()));
        t.host.backend.complete_on_submit.set(true);
        t
    }
    fn refuse(t: &Title<Recording>, queues: bool, fences: bool) {
        t.host.backend.refuse_queues.set(queues);
        t.host.backend.refuse_fences.set(fences);
    }
    /// Past the time a pump waits before it asks the backend again, which makes it by then.
    fn later(t: &mut Title<Recording>) {
        refuse(t, false, false);
        std::thread::sleep(std::time::Duration::from_millis(10));
        t.pump();
    }

    /// A queue Signal whose fence or queue the backend could not make is held, work behind it
    /// waits, and it is made and signalled at a later pump.
    #[test]
    fn a_signal_whose_fence_or_queue_was_not_made_is_kept_until_it_can_be() {
        for (queues, fences) in [(false, true), (true, false), (true, true)] {
            let mut t = recording();
            refuse(&t, queues, fences);
            t.signal_queue(1, 2, 0, 3);
            t.held.push(1, Item::Segment(Rc::new(NativeList::default()), Vec::new()));
            t.pump();
            assert!(t.holds(), "held, not dropped");
            assert_eq!(t.stats.pieces, 0, "the work behind it waits");
            assert!(t.host.backend.signalled.borrow().is_empty());
            later(&mut t);
            assert!(!t.holds());
            assert_eq!(t.stats.pieces, 1);
            assert_eq!(*t.host.backend.signalled.borrow(), [3]);
            assert_eq!(t.fence_value(2, 0), 3);
        }
    }

    /// A Signal held for its fence keeps the queue it was asked on, whose work it follows, and no queue
    /// is made for a title queue that is gone (both found in session 7's review).
    #[test]
    fn a_signal_held_for_its_fence_keeps_its_released_queue() {
        let mut t = recording();
        t.ensure_queue(1).unwrap();
        let asked = Rc::downgrade(&t.queues[&1]);
        refuse(&t, false, true);
        t.signal_queue(1, 10, 0, 7);
        t.forget_queue(1);
        assert!(asked.upgrade().is_some(), "the queue whose work the Signal follows is gone");
        later(&mut t);
        assert_eq!(*t.host.backend.signalled.borrow(), [7]);
        assert!(asked.upgrade().is_none() && t.actions.is_empty(), "let go with the Signal");
        assert!(!t.queues.contains_key(&1), "a queue made for a title queue that is gone");
    }

    /// A Signal held for its queue keeps the queue once it is made, whatever its fence does.
    #[test]
    fn a_queue_made_for_a_held_signal_stays_its_own() {
        let mut t = recording();
        refuse(&t, true, true);
        t.signal_queue(1, 10, 0, 7);
        refuse(&t, false, true);
        std::thread::sleep(std::time::Duration::from_millis(10));
        t.pump();
        let made = Rc::downgrade(&t.queues[&1]);
        t.forget_queue(1);
        assert!(made.upgrade().is_some());
        later(&mut t);
        assert_eq!(*t.host.backend.signalled.borrow(), [7]);
        assert!(!t.queues.contains_key(&1));
    }

    /// A title queue released before it was made leaves no queue behind at its address, where the
    /// title's next one would take it, and its Signal still comes.
    #[test]
    fn a_queue_released_before_it_was_made_leaves_none_at_its_address() {
        let mut t = recording();
        refuse(&t, true, false);
        t.signal_queue(1, 10, 0, 7);
        t.forget_queue(1);
        later(&mut t);
        assert_eq!(*t.host.backend.signalled.borrow(), [7]);
        assert!(!t.holds() && !t.queues.contains_key(&1));
    }

    /// A queue Wait whose fence was not made holds its queue until it is made and reached.
    #[test]
    fn a_wait_whose_fence_was_not_made_holds_its_queue_until_signalled() {
        let mut t = recording();
        refuse(&t, false, true);
        t.wait_queue(1, 2, 0, 5);
        assert!(t.holds(), "held, not dropped");
        later(&mut t);
        assert!(t.holds(), "made, at 0");
        t.signal_cpu(2, 0, 5);
        assert!(!t.holds() && t.waiting.is_empty());
    }

    /// A CPU Signal of a fence not made yet is kept: it is read back, a Wait held for it goes on,
    /// and the fence is made at its value.
    #[test]
    fn a_cpu_signal_of_an_unmade_fence_is_kept() {
        let mut t = recording();
        refuse(&t, false, true);
        t.signal_cpu(10, 0, 5);
        assert_eq!(t.fence_value(10, 0), 5, "the title's own Signal is not undone");
        t.wait_queue(1, 11, 0, 3);
        assert!(t.held.holds_work(1));
        t.signal_cpu(11, 0, 3);
        assert!(!t.held.holds_work(1), "released by the CPU Signal");
        refuse(&t, false, false);
        assert_eq!(t.fence_value(10, 0), 5, "made at the value signalled");
        assert_eq!(t.fence_value(11, 0), 3);
    }

    /// A CPU Signal kept for a fence goes with it: a new fence at the address starts afresh.
    #[test]
    fn a_kept_cpu_signal_does_not_outlive_its_fence() {
        let mut t = recording();
        refuse(&t, false, true);
        t.signal_cpu(10, 0, 5);
        t.forget_fence(10);
        refuse(&t, false, false);
        assert_eq!(t.fence_value(10, 0), 0);
    }

    /// A Signal and a Wait of a fence released before it was made stay paired, and a new fence at
    /// its address releases neither.
    #[test]
    fn an_unmade_signal_and_wait_stay_paired_when_their_fence_is_released() {
        let mut t = recording();
        t.ensure_queue(2).unwrap();
        refuse(&t, false, true);
        t.wait_queue(1, 10, 0, 5);
        t.signal_queue(2, 10, 0, 7);
        t.forget_fence(10);
        t.signal_cpu(10, 0, 5); // A new fence at the same address, not made either.
        assert!(t.held.holds_work(1), "the new fence must not release the old wait");
        assert!(t.host.backend.signalled.borrow().is_empty());
        later(&mut t);
        assert!(!t.held.holds_work(1) && !t.held.holds_work(2), "the old Signal releases the old Wait");
        assert_eq!(*t.host.backend.signalled.borrow(), [7]);
        assert_eq!(t.fence_value(10, 0), 5, "the new fence is not signalled");
    }

    /// A Signal held only for its queue still signals the fence the title released meanwhile.
    #[test]
    fn a_signal_held_for_its_queue_still_signals_its_released_fence() {
        let mut t = recording();
        t.ensure_queue(2).unwrap();
        refuse(&t, true, false);
        t.signal_queue(1, 10, 0, 7);
        t.wait_queue(2, 10, 0, 7);
        t.forget_fence(10);
        assert!(t.held.holds_work(2));
        later(&mut t);
        assert_eq!(*t.host.backend.signalled.borrow(), [7]);
        assert!(!t.held.holds_work(1) && !t.held.holds_work(2));
    }

    /// A fence made after a Wait was held for it, then released, keeps its Wait.
    #[test]
    fn a_fence_made_before_its_release_keeps_its_waits() {
        let mut t = recording();
        refuse(&t, false, true);
        t.wait_queue(1, 10, 0, 5);
        t.signal_cpu(10, 0, 3);
        refuse(&t, false, false);
        let f = t.fence(10, 0).unwrap();
        assert_eq!(f.get(), 3, "made at the CPU Signal's value");
        t.forget_fence(10);
        t.pump();
        assert!(t.held.holds_work(1));
        f.set(5);
        t.pump();
        assert!(!t.held.holds_work(1), "bound to the fence it was asked for");
    }

    /// The backend is not asked again at every pump, and a new failure does not put off a retry
    /// that is due.
    #[test]
    fn the_backend_is_asked_again_once_its_time_comes() {
        let mut t = recording();
        refuse(&t, false, true);
        t.signal_queue(1, 10, 0, 3);
        t.unmade.retry_at = Some(std::time::Instant::now() + std::time::Duration::from_secs(3600));
        refuse(&t, false, false);
        t.pump();
        assert!(t.holds(), "not before its time");
        t.unmade.retry_at = Some(std::time::Instant::now());
        refuse(&t, true, false);
        t.signal_queue(2, 11, 0, 5);
        assert_eq!(*t.host.backend.signalled.borrow(), [3], "the due retry was put off");
        assert!(t.held.holds_work(2));
    }

    /// So does one whose Wait went on without its fence ever made: it was held behind another and
    /// the kept value was enough.
    #[test]
    fn a_ghosts_kept_value_goes_with_a_wait_that_needed_no_fence() {
        let mut t = recording();
        t.wait_queue(1, 9, 0, 1);
        refuse(&t, false, true);
        t.wait_queue(1, 10, 0, 3);
        t.signal_cpu(10, 0, 3);
        t.forget_fence(10);
        assert_eq!(t.unmade.cpu.len(), 1);
        t.signal_cpu(9, 0, 1);
        assert!(!t.held.holds_work(1), "at the value its fence was given");
        t.wait_queue(2, 9, 0, 2);
        t.pump();
        assert!(t.unmade.cpu.is_empty(), "{:?}", t.unmade.cpu);
    }

    /// A ghost's kept value goes with its last Wait.
    #[test]
    fn a_ghosts_kept_value_is_let_go_with_its_waits() {
        let mut t = recording();
        refuse(&t, false, true);
        t.wait_queue(1, 10, 0, 5);
        t.signal_cpu(10, 0, 3);
        t.forget_fence(10);
        assert_eq!(t.unmade.cpu.len(), 1);
        later(&mut t);
        t.wait_queue(2, 11, 0, 1);
        t.pump();
        assert!(t.unmade.cpu.is_empty() && t.ghosts.is_empty(), "{:?}", t.unmade.cpu);
        assert!(t.held.holds_work(1), "its fence was made, at 3");
    }
}
