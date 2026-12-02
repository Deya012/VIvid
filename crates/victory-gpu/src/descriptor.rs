//! Descriptor heaps: zeroed memory, with handles that are plain addresses
//! (CPU and GPU alike, as on the console).
//!
//! Descriptor sizes: views 32 bytes and samplers 16, the size of RDNA 2's
//! image and sampler descriptors, so a title that copies descriptors itself
//! moves whole ones. Render target and depth views are ours alone; 128 bytes
//! leaves room for whatever stride a title assumes.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use crate::object::{self, DESCRIPTOR_HEAP, E_INVALIDARG, HRESULT, Iid, Object, Table, This, guid};
use crate::resource::{Memory, PAGEABLE_IIDS};

#[cfg(windows)]
pub(crate) mod host;
// Also built for tests, which run where `host` cannot.
pub(crate) mod paged;

const HEAP_IIDS: [Iid; 4] = [
    guid(
        0x8efb471d,
        0x616c,
        0x4f49,
        [0x90, 0xf7, 0x12, 0x7b, 0xb7, 0x63, 0xfa, 0x51],
    ),
    PAGEABLE_IIDS[0],
    PAGEABLE_IIDS[1],
    PAGEABLE_IIDS[2],
];

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct HeapDesc {
    kind: u32,
    count: u32,
    flags: u32,
    nodes: u32,
}

/// Newer titles (Grand Theft Auto VI) pass the description followed by
/// memory of their own for the descriptors: an address and its size in
/// bytes, or a null address to have the heap allocate (inferred from the
/// title's call sites; older titles pass the plain description).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Placement {
    address: u64,
    size: u64,
}

#[repr(C)]
pub(crate) struct Heap {
    object: Object,
    desc: HeapDesc,
    /// The first descriptor: in `memory`, or in the title's own memory.
    pub(crate) start: u64,
    memory: Option<Memory>,
    /// Shader-visible view and sampler heaps get a host heap with the same
    /// descriptor order when a draw first uses them (decision 0007, step
    /// 3); slots written before wait in `pending`.
    #[cfg(windows)]
    host: std::sync::OnceLock<Option<host::HostHeap>>,
    #[cfg(windows)]
    pending: std::sync::Mutex<Vec<u32>>,
    /// A shader-visible heap in the title's memory, tracked: the title also
    /// copies descriptors into it itself, as bytes (`sync_heaps`).
    #[cfg(windows)]
    written: Option<crate::watch::Tracked>,
}

pub(crate) fn heap<'a>(this: This) -> &'a Heap {
    // SAFETY: called from descriptor heap methods only.
    unsafe { &*this.cast::<Heap>() }
}

impl Heap {
    /// Whether this is a sampler heap.
    pub(crate) fn samplers(&self) -> bool {
        self.desc.kind == SAMPLERS
    }

    /// The host heap, made on first use from what the title wrote so far.
    /// Made late because a host view heap the size of Grand Theft Auto VI's
    /// costs over 100 MB of commit, which its boot needs for its page pool.
    #[cfg(windows)]
    pub(crate) fn host(&self) -> Option<&host::HostHeap> {
        if let Some(h) = self.host.get() {
            return h.as_ref();
        }
        if self.desc.flags & SHADER_VISIBLE == 0 || !matches!(self.desc.kind, VIEWS_KIND | SAMPLERS)
        {
            return None;
        }
        // Submissions held off while a view heap is made and filled
        // (`Host::quiet`), from before `pending` is taken: `mirror` waits
        // for that with `SHADER_HEAPS` read-held.
        let _quiet = (self.desc.kind == VIEWS_KIND)
            .then(|| crate::host::host()?.quiet())
            .flatten();
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        // A recorder can take the fast path as soon as the OnceLock is
        // initialized. Publish only after replaying the queued writes.
        self.host
            .get_or_init(|| {
                let step = u64::from(increment(self.desc.kind)?);
                let h = host::HostHeap::new(self.samplers(), self.desc.count)?;
                for i in pending.drain(..) {
                    h.mirror(i, self.start + u64::from(i) * step, false);
                }
                Some(h)
            })
            .as_ref()
    }

    /// The descriptor index of `handle` in this heap, if it lies in it.
    pub(crate) fn index(&self, handle: u64) -> Option<u32> {
        let step = u64::from(increment(self.desc.kind)?);
        let at = handle.checked_sub(self.start)?;
        let index = at / step;
        (index < u64::from(self.desc.count)).then_some(index as u32)
    }
}

const VIEWS_KIND: u32 = 0;
const SAMPLERS: u32 = 1;
const SHADER_VISIBLE: u32 = 1;

/// Shader-visible heaps by address range, for mirroring descriptor writes:
/// start, end, heap. Read-locked by everything but making and dropping a
/// heap: title threads writing views (`mirror`) no longer wait for a
/// submission's heap sync or the views it makes (45-140 ms a frame in the
/// world); the host heaps serialize their slots themselves.
#[cfg(windows)]
static SHADER_HEAPS: std::sync::RwLock<Vec<(u64, u64, usize)>> = std::sync::RwLock::new(Vec::new());

/// Makes the host descriptor for what the title wrote at `handle`, if it
/// is in a shader-visible heap. Keeps `SHADER_HEAPS` locked for the duration
/// so `Heap::drop` cannot free the heap concurrently.
#[cfg(windows)]
fn mirror(handle: u64) {
    #[cfg(feature = "diagnostics")]
    let waited = crate::watch::Timed(std::time::Instant::now(), crate::copystat::C::MirrorWaitUs);
    let heaps = SHADER_HEAPS.read().unwrap_or_else(|e| e.into_inner());
    #[cfg(feature = "diagnostics")]
    drop(waited);
    let Some(&(_, _, at)) = heaps
        .iter()
        .find(|&&(start, end, _)| (start..end).contains(&handle))
    else {
        return;
    };
    // SAFETY: registered heaps stay alive until `Heap::drop`, which takes
    // the `SHADER_HEAPS` lock we hold here.
    let heap = unsafe { &*(at as *const Heap) };
    let Some(index) = heap.index(handle) else {
        return;
    };
    let mut pending = heap.pending.lock().unwrap_or_else(|e| e.into_inner());
    match heap.host.get() {
        None => pending.push(index),
        Some(host) => {
            drop(pending);
            if let Some(host) = host {
                host.mirror(index, handle, false);
            }
        }
    }
}

/// Mirrors what the title wrote into its shader-visible heaps without a
/// call: Grand Theft Auto VI copies descriptors (our records) into its heap
/// as bytes, so only a change of its memory shows them. Each slot of a page
/// written since the last sync is made again if its record changed (in the
/// world 1,300-14,400 slots a frame, against a few hundred views made by
/// calls). Called before each submission: shaders take descriptors from the
/// heap at indices in their data, where a slot never mirrored reads nothing.
#[cfg(windows)]
pub(crate) fn sync_heaps() {
    // Held throughout: a heap is not dropped while its slots are made.
    let heaps = SHADER_HEAPS.read().unwrap_or_else(|e| e.into_inner());
    for &(start, _, at) in heaps.iter() {
        // SAFETY: registered heaps are live (removed when dropped).
        let heap = unsafe { &*(at as *const Heap) };
        let (Some(Some(host)), Some(written), Some(step)) =
            (heap.host.get(), &heap.written, increment(heap.desc.kind))
        else {
            continue;
        };
        let step = u64::from(step);
        for (from, to) in written.take(start as usize, usize::MAX) {
            // By page: one with nothing mapped (the title unmaps heap pages
            // too) holds no records.
            let page_size = crate::watch::PAGE;
            for page in (from & !(page_size - 1)..to).step_by(page_size) {
                let (page, end) = (page.max(from), (page + page_size).min(to));
                if !crate::host::read_into(page as *const u8, &mut [0u8; 4]) {
                    continue;
                }
                let (first, last) = ((page as u64 - start) / step, (end as u64 - start).div_ceil(step));
                #[cfg(feature = "diagnostics")]
                crate::copystat::add(
                    crate::copystat::C::SyncSlots,
                    last.min(u64::from(heap.desc.count)).saturating_sub(first),
                );
                host.sync_slots(first as u32, last.min(u64::from(heap.desc.count)) as u32, start, step);
            }
        }
    }
}

/// Makes the views of slots `slots` that were left null (textures the title
/// placed itself, textures given up) in every shader-visible view heap, now
/// that shaders read them (`crate::shadow::take_reads`), and stamps what
/// they view as used (`crate::resource::evict`).
#[cfg(windows)]
pub(crate) fn make_read(slots: &[u32]) {
    // The placed textures those slots view are made first, without the
    // heaps' lock, which every title thread writing a view waits on (making
    // a texture takes up to milliseconds; title threads waited 1-6 s a frame,
    // runs evict2, noevict1). They are never released, so they outlive it;
    // the lock is held only to look the slots up and to make the views.
    let placed: Vec<View> = {
        let heaps = SHADER_HEAPS.read().unwrap_or_else(|e| e.into_inner());
        heaps
            .iter()
            // SAFETY: registered heaps are live (removed when dropped).
            .map(|&(_, _, at)| unsafe { &*(at as *const Heap) })
            .filter(|heap| heap.desc.kind == VIEWS_KIND)
            .filter_map(|heap| heap.host.get()?.as_ref().map(|host| (heap, host)))
            .flat_map(|(heap, host)| slots.iter().filter(|&&i| i < heap.desc.count).filter_map(|&i| host.unmade_placed(i)))
            .collect()
    };
    #[cfg(test)]
    tests::while_making(slots);
    // Several at a time (each a committed texture; hundreds in a new shot,
    // 7 % of the submitting thread when made one by one, run evict5).
    crate::texture::in_parallel(placed.len(), |i| {
        let _ = host::placed_texture(&placed[i]);
    });
    let heaps = SHADER_HEAPS.read().unwrap_or_else(|e| e.into_inner());
    for &(start, _, at) in heaps.iter() {
        // SAFETY: registered heaps are live (removed when dropped).
        let heap = unsafe { &*(at as *const Heap) };
        let (Some(Some(host)), Some(step)) = (heap.host.get(), increment(heap.desc.kind)) else {
            continue;
        };
        if heap.desc.kind != VIEWS_KIND {
            continue;
        }
        for &i in slots.iter().filter(|&&i| i < heap.desc.count) {
            host.mirror(i, start + u64::from(i) * u64::from(step), true);
            host.stamp_read(i);
        }
    }
}

/// The host textures (raw pointers) that slots `slots` of the
/// shader-visible view heaps view.
#[cfg(windows)]
pub(crate) fn read_textures(slots: &[u32]) -> std::collections::HashSet<usize> {
    let heaps = SHADER_HEAPS.read().unwrap_or_else(|e| e.into_inner());
    let mut textures = std::collections::HashSet::new();
    for &(_, _, at) in heaps.iter() {
        // SAFETY: registered heaps are live (removed when dropped).
        let heap = unsafe { &*(at as *const Heap) };
        if let (Some(Some(host)), VIEWS_KIND) = (heap.host.get(), heap.desc.kind) {
            textures.extend(host.textures_at(slots));
        }
    }
    textures
}

/// Every shader-visible view heap's slots viewing one of the host textures
/// `textures` (raw pointers) are left null, made again when read
/// (`crate::resource::evict` gives those textures up).
#[cfg(windows)]
pub(crate) fn evict(textures: &std::collections::HashSet<usize>) {
    let heaps = SHADER_HEAPS.read().unwrap_or_else(|e| e.into_inner());
    for &(_, _, at) in heaps.iter() {
        // SAFETY: registered heaps are live (removed when dropped).
        let heap = unsafe { &*(at as *const Heap) };
        if let (Some(Some(host)), VIEWS_KIND) = (heap.host.get(), heap.desc.kind) {
            host.evict(textures);
        }
    }
}

/// Gives back dynamic slots of the host heap behind the title heap at
/// `heap`, if that heap still exists.
#[cfg(windows)]
pub(crate) fn release_dynamic(heap: usize, first: u32, n: u32) {
    let heaps = SHADER_HEAPS.read().unwrap_or_else(|e| e.into_inner());
    if heaps.iter().any(|&(_, _, h)| h == heap)
        // SAFETY: registered heaps are live (removed when dropped).
        && let Some(Some(host)) = unsafe { &*(heap as *const Heap) }.host.get()
    {
        host.release(first, n);
    }
}

/// Runs `f` on the host heap behind the title heap at `heap` while that
/// heap cannot be released; None if it is gone or has no host heap.
#[cfg(windows)]
pub(crate) fn with_host<R>(heap: usize, f: impl FnOnce(&host::HostHeap) -> R) -> Option<R> {
    let heaps = SHADER_HEAPS.read().unwrap_or_else(|e| e.into_inner());
    if !heaps.iter().any(|&(_, _, h)| h == heap) {
        return None;
    }
    // SAFETY: registered heaps are live (removed when dropped, which waits
    // for the lock we hold).
    let host = unsafe { &*(heap as *const Heap) }.host.get()?.as_ref()?;
    Some(f(host))
}

#[cfg(windows)]
impl Drop for Heap {
    fn drop(&mut self) {
        let at = std::ptr::from_ref::<Heap>(self) as usize;
        let mut heaps = SHADER_HEAPS.write().unwrap_or_else(|e| e.into_inner());
        heaps.retain(|&(_, _, h)| h != at);
    }
}

/// Bytes per descriptor, by heap type (views, samplers, render targets,
/// depth).
pub(crate) fn increment(kind: u32) -> Option<u32> {
    [32, 16, 128, 128].get(kind as usize).copied()
}

/// Device method.
pub(crate) extern "system" fn increment_size(_: This, kind: u32) -> u32 {
    increment(kind).unwrap_or(0)
}

/// What our render target views hold: the resource and the view
/// description, turned into a host view when a command uses them.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct RtvRecord {
    tag: u32,
    described: u32,
    pub(crate) resource: This,
    desc: [u32; 6],
}
const RTV_TAG: u32 = u32::from_le_bytes(*b"vRTV");
const _: () = assert!(size_of::<RtvRecord>() <= 112);

impl RtvRecord {
    /// The mip, and the first slice and slice count, a single-sampled depth view of a 1D or 2D
    /// texture of `layers` layers and `mips` levels names.
    #[cfg(target_os = "macos")]
    pub(crate) fn native_dsv_subresource(
        &self,
        dimension: victory_formats::texture::Dimension,
        layers: u32,
        mips: usize,
        samples: u32,
    ) -> Option<(usize, usize, usize)> {
        use victory_formats::texture::Dimension::{Tex1d, Tex2d};
        if samples != 1 || !matches!(dimension, Tex1d | Tex2d) {
            return None;
        }
        // D3D12_DEPTH_STENCIL_VIEW_DESC: format, dimension, flags, then mip, first slice, slices.
        let (mip, first, count) = match (dimension, self.desc) {
            // A null description: mip 0 of every slice.
            _ if self.described == 0 => (0, 0, layers),
            (Tex1d, [_, 1, _, mip, ..]) | (Tex2d, [_, 3, _, mip, ..]) => (mip, 0, 1),
            (Tex1d, [_, 2, _, mip, first, count]) | (Tex2d, [_, 4, _, mip, first, count]) => (mip, first, count),
            _ => return None,
        };
        let available = layers.checked_sub(first)?;
        let count = if count == u32::MAX { available } else { count };
        (count > 0 && count <= available && (mip as usize) < mips)
            .then_some((mip as usize, first as usize, count as usize))
    }

    /// The format the view names (0: the resource's own).
    #[cfg(target_os = "macos")]
    pub(crate) fn format(&self) -> u32 {
        if self.described == 0 { 0 } else { self.desc[0] }
    }

    /// The mip and slice a native color attachment can represent. A null description keeps
    /// the existing base attachment. Explicit views must select a single supported subresource.
    #[cfg(target_os = "macos")]
    pub(crate) fn native_rtv_subresource(
        &self,
        dimension: victory_formats::texture::Dimension,
        layers: u32,
        mips: usize,
        samples: u32,
    ) -> Option<(usize, usize)> {
        use victory_formats::texture::Dimension::{Tex1d, Tex2d, Tex3d};

        if self.described == 0 {
            return Some((0, 0));
        }
        if samples != 1 {
            return None;
        }
        let (mip, slice) = match self.desc {
            // D3D12_RTV_DIMENSION_TEXTURE1D / TEXTURE1DARRAY.
            [_, 2, mip, ..] if dimension == Tex1d => (mip, 0),
            [_, 3, mip, slice, 1, _] if dimension == Tex1d => (mip, slice),
            // TEXTURE2D / TEXTURE2DARRAY. The native attachment uses plane zero.
            [_, 4, mip, 0, ..] if dimension == Tex2d => (mip, 0),
            [_, 5, mip, slice, 1, 0] if dimension == Tex2d => (mip, slice),
            // A 3D RTV based at mip 0 and W slice 0 keeps the existing base-plane attachment.
            [_, 8, 0, 0, size, _]
                if dimension == Tex3d && (size == u32::MAX || (1..=layers).contains(&size)) =>
            {
                (0, 0)
            }
            _ => return None,
        };
        (slice < layers && (mip as usize) < mips).then_some((mip as usize, slice as usize))
    }

    /// The view description in the host's type (the same layout).
    #[cfg(windows)]
    pub(crate) fn desc(
        &self,
    ) -> Option<windows::Win32::Graphics::Direct3D12::D3D12_RENDER_TARGET_VIEW_DESC> {
        const TEXTURE_2D: u32 = 4;
        self.host_desc(TEXTURE_2D)
    }

    /// The depth view description in the host's type (the same layout).
    #[cfg(windows)]
    pub(crate) fn depth_desc(
        &self,
    ) -> Option<windows::Win32::Graphics::Direct3D12::D3D12_DEPTH_STENCIL_VIEW_DESC> {
        const TEXTURE_2D: u32 = 3;
        self.host_desc(TEXTURE_2D)
    }

    /// The description words as a host type, the format as the host has it.
    /// Without one, a typeless host copy gets a 2D view (`dimension`) in
    /// the title's format, which the host needs spelled out.
    #[cfg(windows)]
    fn host_desc<T>(&self, dimension: u32) -> Option<T> {
        assert!(size_of::<T>() <= size_of::<[u32; 6]>());
        let mut words = if self.described != 0 {
            self.desc
        } else {
            [
                crate::resource::view_format(self.resource)?,
                dimension,
                0,
                0,
                0,
                0,
            ]
        };
        words[0] = crate::resource::pc_format(words[0]);
        // SAFETY: both host view descriptions are 24 bytes in this layout.
        Some(unsafe { (&raw const words).cast::<T>().read_unaligned() })
    }
}

/// Device method: records the view at `handle` (descriptor memory).
pub(crate) extern "system" fn create_rtv(
    _: This,
    resource: This,
    desc: *const [u32; 6],
    handle: u64,
) {
    if handle == 0 {
        return;
    }
    // SAFETY: the title passes a description or null.
    let described = unsafe { desc.as_ref() };
    let record = RtvRecord {
        tag: RTV_TAG,
        described: u32::from(described.is_some()),
        resource,
        desc: described.copied().unwrap_or_default(),
    };
    // SAFETY: the handle is a descriptor slot, at least 112 bytes.
    unsafe { (handle as *mut RtvRecord).write_unaligned(record) };
}

/// Device method: a depth view, recorded as render target views are.
pub(crate) extern "system" fn create_dsv(
    this: This,
    resource: This,
    desc: *const [u32; 6],
    handle: u64,
) {
    create_rtv(this, resource, desc, handle);
    if handle != 0 {
        // SAFETY: just written by `create_rtv`.
        unsafe { (handle as *mut u32).write_unaligned(DSV_TAG) };
    }
}
const DSV_TAG: u32 = u32::from_le_bytes(*b"vDSV");

/// A shader view or sampler as the title described it (descriptions in the
/// host's layout, kept as words), for the host to build its own from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum View {
    /// Constant buffer: GPU address and size.
    Constant(u64, u32),
    /// Shader resource: resource, description (none: the resource's own).
    Shader(usize, Option<[u32; 10]>),
    /// Unordered access: resource, counter resource, description.
    Unordered(usize, usize, Option<[u32; 10]>),
    Sampler([u32; 13]),
    /// The console's own sampler description: flags, filters per axis,
    /// addressing, LOD and anisotropy settings, border color, then
    /// console-only tuning words.
    ConsoleSampler([u32; 27]),
    /// A view of memory without a resource object: whether it is unordered
    /// access, the resource description, then the view's (the plain one
    /// followed by the memory address and console fields).
    Placed(bool, [u32; 14], [u32; 16]),
}

/// Every distinct view in use; a descriptor holds a tag, an index into it
/// and the entry's generation, which survive titles copying descriptors as
/// bytes. A view of a resource lives as long as the resource: when the
/// title releases it, its entries are freed for reuse under a new
/// generation, so descriptors (and host slots made from them) naming the
/// old one go stale instead of naming whatever is made at the same address
/// next.
/// Views without a resource object (constant buffers, placed views) have no
/// release to end them: the title makes them at new addresses all the time
/// (380,000 a minute in a 1080p world run, about 145 MB of malloc a minute),
/// so on macOS a sweep frees those no descriptor heap names ([`sweep_views`]).
/// Samplers are kept for the run: they are bounded by the title's sampler
/// states.
struct Views {
    /// Each entry's view and generation.
    list: Vec<(View, u32)>,
    index: ViewIndex,
    /// Entries naming each resource.
    by_resource: std::collections::BTreeMap<usize, Vec<u32>>,
    free: Vec<u32>,
    /// When each entry was last recorded, in seconds since the first ([`seconds`]).
    touched: Vec<u32>,
    /// The generation each entry had when the sweep freed it (0: never freed by it), to tell a
    /// descriptor naming a swept view ([`note_swept`]).
    swept: Vec<u32>,
}

static VIEWS: std::sync::Mutex<Views> = std::sync::Mutex::new(Views {
    list: Vec::new(),
    index: ViewIndex::new(),
    by_resource: std::collections::BTreeMap::new(),
    free: Vec::new(),
    touched: Vec::new(),
    swept: Vec::new(),
});

type Hashed<V> = std::collections::HashMap<u64, V, std::hash::BuildHasherDefault<std::hash::DefaultHasher>>;

/// The entry of each view in use, by the view's hash: the view itself is in [`Views::list`] only. A
/// map keyed by the view kept a second copy of each (128 bytes and the tree's slack, ~1.4 million
/// in a world run). In shards, so that no growth holds the table's lock for the whole map.
#[derive(Debug, PartialEq)]
struct ViewIndex {
    shards: [Hashed<u32>; VIEW_SHARDS],
    /// Views whose hash another view in use already has.
    clash: Vec<u32>,
}

const VIEW_SHARDS: usize = 64;

impl Default for ViewIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl ViewIndex {
    const fn new() -> Self {
        ViewIndex { shards: [const { Hashed::with_hasher(std::hash::BuildHasherDefault::new()) }; VIEW_SHARDS], clash: Vec::new() }
    }

    fn hash(view: &View) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        view.hash(&mut h);
        h.finish()
    }

    fn len(&self) -> usize {
        self.shards.iter().map(|s| s.len()).sum::<usize>() + self.clash.len()
    }

    /// `hash`: of `view`.
    fn find(&self, list: &[(View, u32)], hash: u64, view: &View) -> Option<u32> {
        let same = |i: &u32| list[*i as usize].0 == *view;
        self.shards[hash as usize % VIEW_SHARDS]
            .get(&hash)
            .filter(|i| same(i))
            .or_else(|| self.clash.iter().find(|i| same(i)))
            .copied()
    }

    #[cfg(test)]
    fn get(&self, list: &[(View, u32)], view: &View) -> Option<u32> {
        self.find(list, Self::hash(view), view)
    }

    /// Entry `i`, whose view no entry of the index has.
    fn insert(&mut self, hash: u64, i: u32) {
        match self.shards[hash as usize % VIEW_SHARDS].entry(hash) {
            std::collections::hash_map::Entry::Vacant(e) => _ = e.insert(i),
            std::collections::hash_map::Entry::Occupied(_) => self.clash.push(i),
        }
    }

    /// Entry `i`, whose view hashes to `hash`.
    fn remove(&mut self, hash: u64, i: u32) {
        let shard = &mut self.shards[hash as usize % VIEW_SHARDS];
        if shard.get(&hash) == Some(&i) {
            shard.remove(&hash);
        } else {
            self.clash.retain(|&c| c != i);
        }
    }
}

/// Seconds since the first view was recorded.
fn seconds() -> u32 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_secs() as u32
}

/// Descriptor heaps of views, shader-visible or not, in the host's memory or the title's: start
/// and slots. A heap leaves the list before it is freed, which waits for a sweep reading it.
#[cfg(target_os = "macos")]
static VIEW_HEAPS: std::sync::RwLock<Vec<(u64, usize)>> = std::sync::RwLock::new(Vec::new());

#[cfg(target_os = "macos")]
/// The sweep runs once the table holds this many live entries: a run that never gets there
/// keeps every view, as before.
const SWEEP_FROM: usize = 1 << 19;
#[cfg(any(target_os = "macos", test))]
/// A view recorded this recently is kept even if no heap names it: it may be on its way from
/// the title's own memory into a heap.
const SWEEP_AFTER: u32 = 60;
/// Views the sweep freed so far.
static SWEPT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Descriptors read since that named a view the sweep had freed: a view named from outside
/// every heap (the sweep's shortcut). Warned about the first time.
static STALE_SWEPT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A descriptor naming entry `i` at `generation` was found stale: if the sweep freed that view,
/// count it, and warn the first time.
fn note_swept(views: &Views, i: u32, generation: u32) {
    if generation != 0 && views.swept.get(i as usize) == Some(&generation) {
        let n = STALE_SWEPT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if n == 0 {
            tracing::warn!(entry = i, generation, "a descriptor names a view the sweep freed: the title kept it outside every descriptor heap (VICTORY_VIEWS_SWEEP=0 keeps them all)");
        }
    }
}

#[cfg(any(target_os = "macos", test))]
/// Frees the entries of views with no resource object (constant buffers, placed views) that no
/// heap names (`named`, by entry: entries past its end were made since, and count as named)
/// and that were last recorded before `before`: their generation moves on, so a descriptor
/// still naming one reads as stale (a null view, as for a released resource), and the entry is
/// used again. Returns how many.
fn sweep(views: &mut Views, named: &[bool], before: u32) -> usize {
    sweep_range(views, named, before, 0..views.list.len())
}

/// Entries [`sweep_views`] looks at under one hold of the view table's lock. The title's threads
/// record views under it and the host reads them under it (`views_of`, table scans), and one
/// sweep of the world's ~800,000 entries held it for 74-397 ms every 10 s: the thread holding
/// the title's lock (encoding, a submission) waited for it, and every title thread behind that.
#[cfg(target_os = "macos")]
const SWEEP_CHUNK: usize = 4096;

/// [`sweep`] over the entries `range` only.
#[cfg(any(target_os = "macos", test))]
fn sweep_range(views: &mut Views, named: &[bool], before: u32, range: std::ops::Range<usize>) -> usize {
    let mut freed = 0;
    for i in range.start..range.end.min(views.list.len()) {
        if named.get(i).copied().unwrap_or(true) || views.touched.get(i).is_none_or(|&t| t >= before) {
            continue;
        }
        let (view, generation) = &views.list[i];
        if !matches!(view, View::Constant(..) | View::Placed(..)) {
            continue;
        }
        let (hash, generation) = (ViewIndex::hash(view), *generation);
        if views.index.find(&views.list, hash, view) != Some(i as u32) {
            continue;
        }
        views.index.remove(hash, i as u32);
        views.list[i].1 = generation.wrapping_add(1).max(1);
        if views.swept.len() <= i {
            views.swept.resize(i + 1, 0);
        }
        views.swept[i] = generation;
        views.free.push(i as u32);
        freed += 1;
    }
    freed
}

/// `VICTORY_VIEWS_AGE` (seconds, off unless set): views are freed this long after they were last
/// recorded or seen named by a heap, instead of [`SWEEP_AFTER`] after they were last recorded.
/// Not below two sweeps, not above [`SWEEP_AFTER`].
#[cfg(any(target_os = "macos", test))]
fn sweep_age(value: Option<&str>) -> Option<u32> {
    Some(value?.trim().parse::<u32>().ok().filter(|&n| n > 0)?.clamp(20, SWEEP_AFTER))
}

/// Frames a view stays after it was last recorded or seen named, however long they took: a
/// record on its way into a heap through a slow stretch (5 s a frame seen) is not freed.
#[cfg(any(target_os = "macos", test))]
const SWEEP_FRAMES: u64 = 8;

/// The scans of the heaps before this one, under [`sweep_age`]: second and frame each began at.
#[cfg(any(target_os = "macos", test))]
#[derive(Default)]
struct Scans(std::collections::VecDeque<(u32, u64)>);

#[cfg(any(target_os = "macos", test))]
impl Scans {
    /// The scan beginning at `now` in frame `frame`: views last recorded or seen named before the
    /// second returned may be freed. That second is at least `age` seconds ago and no later than a
    /// scan [`SWEEP_FRAMES`] frames ago, so no later than the scan before this one: a record moved
    /// between two heaps while this scan read them may be missed by it. 0 (none) without such a scan.
    fn begin(&mut self, now: u32, frame: u64, age: u32) -> u32 {
        let old = self.0.iter().rposition(|s| s.1 + SWEEP_FRAMES <= frame);
        // Older scans are not needed again: frames only go on.
        self.0.drain(..old.unwrap_or(0));
        let frames = old.map_or(0, |_| self.0[0].0);
        self.0.push_back((now, frame));
        now.saturating_sub(age).min(frames)
    }
}

/// The entries of `range` a heap names (`named`) were in use at `now`.
#[cfg(any(target_os = "macos", test))]
fn stamp_named(views: &mut Views, named: &[bool], now: u32, range: std::ops::Range<usize>) {
    for (touched, _) in views.touched.iter_mut().zip(named).take(range.end).skip(range.start).filter(|(_, n)| **n) {
        *touched = (*touched).max(now);
    }
}

/// The entries the view heaps' descriptors name now (by tag and index; the generation is left
/// to the descriptor's reader), for `len` entries. `checked`: `None` if a heap's memory cannot be
/// read now, for a sweep to free nothing.
#[cfg(target_os = "macos")]
fn named_entries(len: usize, checked: bool) -> Option<Vec<bool>> {
    let mut named = vec![false; len];
    let step = increment(VIEWS_KIND).unwrap_or(32) as u64;
    let heaps = VIEW_HEAPS.read().unwrap_or_else(|e| e.into_inner());
    for &(start, slots) in heaps.iter() {
        if checked && !crate::native::readable(start, slots as u64 * step) {
            return None;
        }
        for k in 0..slots as u64 {
            // SAFETY: a slot of a live heap (it leaves `VIEW_HEAPS`, whose lock we hold, before
            // it is freed). The title may be writing it: a torn record names some entry or none.
            let [tag, i, _] = unsafe { ((start + k * step) as *const [u32; 3]).read_unaligned() };
            if tag == VIEW_TAG && let Some(n) = named.get_mut(i as usize) {
                *n = true;
            }
        }
    }
    Some(named)
}

/// Frees the views no heap names ([`sweep`]) once the table is large
/// (`VICTORY_VIEWS_SWEEP=0` keeps them all). Runs on a thread of its own every 10 s.
#[cfg(target_os = "macos")]
pub(crate) fn sweep_views() -> usize {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *OFF.get_or_init(|| std::env::var("VICTORY_VIEWS_SWEEP").is_ok_and(|v| v.trim() == "0")) {
        return 0;
    }
    let len = {
        let views = VIEWS.lock().unwrap_or_else(|e| e.into_inner());
        if views.list.len() - views.free.len() < SWEEP_FROM {
            return 0;
        }
        views.list.len()
    };
    static AGE: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    static SCANS: std::sync::Mutex<Scans> = std::sync::Mutex::new(Scans(std::collections::VecDeque::new()));
    let age = *AGE.get_or_init(|| sweep_age(std::env::var("VICTORY_VIEWS_AGE").ok().as_deref()));
    let started = std::time::Instant::now();
    let now = seconds();
    let (before, named) = match age {
        Some(age) => {
            let frame = crate::frame::current();
            let Some(named) = named_entries(len, true) else {
                return 0;
            };
            (SCANS.lock().unwrap_or_else(|e| e.into_inner()).begin(now, frame, age), named)
        }
        None => {
            let named = named_entries(len, false).unwrap_or_default();
            (seconds().saturating_sub(SWEEP_AFTER), named)
        }
    };
    // A chunk at a time ([`SWEEP_CHUNK`]), letting the lock go between chunks. Entries made in
    // between are past `named` (kept); one recorded again is touched lately (kept).
    let (mut freed, mut live) = (0, 0);
    for from in (0..len).step_by(SWEEP_CHUNK) {
        let mut views = VIEWS.lock().unwrap_or_else(|e| e.into_inner());
        let range = from..(from + SWEEP_CHUNK).min(len);
        if age.is_some() {
            stamp_named(&mut views, &named, now, range.clone());
        }
        freed += sweep_range(&mut views, &named, before, range);
        live = views.list.len() - views.free.len();
        drop(views);
        std::thread::yield_now();
    }
    let total = SWEPT.fetch_add(freed as u64, std::sync::atomic::Ordering::Relaxed) + freed as u64;
    let marked = named.iter().filter(|&&n| n).count();
    tracing::info!(marked, freed, live, total, ms = started.elapsed().as_millis() as u64, "views no descriptor heap names freed");
    freed
}

/// Starts the thread of [`sweep_views`], once.
#[cfg(target_os = "macos")]
fn start_sweeping() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("victory views sweep".into()).spawn(|| loop {
            std::thread::sleep(std::time::Duration::from_secs(10));
            sweep_views();
        });
    });
}
const VIEW_TAG: u32 = u32::from_le_bytes(*b"vVIE");

impl View {
    /// The resource objects the view names.
    fn resources(&self) -> [usize; 2] {
        match *self {
            View::Shader(r, _) => [r, 0],
            View::Unordered(r, counter, _) => [r, counter],
            _ => [0, 0],
        }
    }
}

pub(crate) fn record(handle: u64, view: View) {
    if handle == 0 {
        return;
    }
    let mut views = VIEWS.lock().unwrap_or_else(|e| e.into_inner());
    let hash = ViewIndex::hash(&view);
    let i = match views.index.find(&views.list, hash, &view) {
        Some(i) => i,
        None => {
            let i = match views.free.pop() {
                Some(i) => {
                    views.list[i as usize].0 = view;
                    i
                }
                None => {
                    views.list.push((view, 1));
                    views.list.len() as u32 - 1
                }
            };
            let resources = views.list[i as usize].0.resources();
            for r in resources.into_iter().filter(|&r| r != 0) {
                views.by_resource.entry(r).or_default().push(i);
            }
            views.index.insert(hash, i);
            i
        }
    };
    let generation = views.list[i as usize].1;
    let now = seconds();
    if views.touched.len() <= i as usize {
        views.touched.resize(i as usize + 1, now);
    }
    views.touched[i as usize] = now;
    // SAFETY: the handle is a descriptor slot, at least 16 bytes.
    unsafe { (handle as *mut [u32; 3]).write_unaligned([VIEW_TAG, i, generation]) };
    drop(views);
    #[cfg(windows)]
    mirror(handle);
    #[cfg(target_os = "macos")]
    {
        start_sweeping();
        crate::native::glue::mirror(handle, true);
    }
}

/// A shader-visible heap's descriptor memory: its start, whether it holds samplers, and its
/// descriptor count (`None` for other heap types).
#[cfg(target_os = "macos")]
pub(crate) fn span(this: This) -> Option<(u64, bool, usize)> {
    let h = heap(this);
    matches!(h.desc.kind, VIEWS_KIND | SAMPLERS).then(|| (h.start, h.samplers(), h.desc.count as usize))
}

/// The views table's entries, distinct live views and free entries: for the memory trace (views
/// with no resource object stay for the run).
pub(crate) fn view_counts() -> (usize, usize, usize, u64, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    let views = VIEWS.lock().unwrap_or_else(|e| e.into_inner());
    (views.list.len(), views.index.len(), views.free.len(), SWEPT.load(Relaxed), STALE_SWEPT.load(Relaxed))
}

/// The title released `resource`: the views naming it go stale. On macOS a view's counter is not
/// among what it shows (no shader reads it): its release leaves the view of a resource still alive.
pub(crate) fn forget(resource: usize) {
    let mut views = VIEWS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(entries) = views.by_resource.remove(&resource) else {
        return;
    };
    for i in entries {
        let (view, generation) = views.list[i as usize].clone();
        // Entries freed through a view's other resource may hold another
        // view by now.
        let hash = ViewIndex::hash(&view);
        let [shown, counter] = view.resources();
        let ends = shown == resource || (cfg!(windows) && counter == resource);
        if views.index.find(&views.list, hash, &view) != Some(i) || !ends {
            continue;
        }
        views.index.remove(hash, i);
        views.list[i as usize].1 = generation.wrapping_add(1).max(1);
        // The view's other resource (a counter) keeps a stale entry, which
        // `forget` of that resource skips.
        views.free.push(i);
    }
}

/// The view of entry `i` if `generation` is still its own.
#[cfg(windows)]
fn view_at(i: u32, generation: u32) -> Option<View> {
    let views = VIEWS.lock().unwrap_or_else(|e| e.into_inner());
    let (view, current) = views.list.get(i as usize)?;
    (*current == generation).then(|| view.clone())
}

/// For each record (tag, index, generation): whether it names a view that
/// is current, as [`view_at`] would find it (one lock for them all).
fn views_current(records: &[[u32; 3]]) -> Vec<bool> {
    let views = VIEWS.lock().unwrap_or_else(|e| e.into_inner());
    records
        .iter()
        .map(|&[tag, i, generation]| {
            tag == VIEW_TAG && views.list.get(i as usize).is_some_and(|(_, current)| *current == generation)
        })
        .collect()
}

/// For each record (tag, index, generation): the view it names if that is current, as [`view`]
/// would find it at the record's slot (one lock for them all).
pub(crate) fn views_of(records: &[[u32; 3]]) -> Vec<Option<View>> {
    let views = VIEWS.lock().unwrap_or_else(|e| e.into_inner());
    records
        .iter()
        .map(|&[tag, i, generation]| {
            let (view, current) = views.list.get(i as usize)?;
            if tag == VIEW_TAG && *current != generation {
                note_swept(&views, i, generation);
            }
            (tag == VIEW_TAG && *current == generation).then(|| view.clone())
        })
        .collect()
}

/// The view recorded at `handle`, if one is (and its resource is alive).
pub(crate) fn view(handle: u64) -> Option<View> {
    if handle == 0 {
        return None;
    }
    // SAFETY: the handle is a descriptor slot the title passes back.
    let record = unsafe { (handle as *const [u8; 12]).read_unaligned() };
    view_record(record)
}

/// [`view`] without a copy of the view: `f` reads it in place, under the view table's lock, so
/// it must not record, forget or look up views itself.
#[cfg(target_os = "macos")]
pub(crate) fn with_view<R>(handle: u64, f: impl FnOnce(Option<&View>) -> R) -> R {
    if handle == 0 {
        return f(None);
    }
    // SAFETY: the handle is a descriptor slot the title passes back.
    let record = unsafe { (handle as *const [u8; 12]).read_unaligned() };
    f(view_records().get(record).ok())
}

/// The view table, locked: the views of many records (a bound table's) are read in place under
/// one lock. Held only to decode: dropped before anything that can record or forget a view.
pub(crate) struct ViewRecords(std::sync::MutexGuard<'static, Views>);

/// Why a record names no view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RecordError {
    /// Twelve zero bytes.
    Empty,
    /// Not a view record.
    Foreign,
    /// A record of a view whose resource was released since.
    Stale,
}

pub(crate) fn view_records() -> ViewRecords {
    ViewRecords(VIEWS.lock().unwrap_or_else(|e| e.into_inner()))
}

impl ViewRecords {
    /// The view `record` (tag, index, generation) names, if it is current.
    pub(crate) fn get(&self, record: [u8; 12]) -> Result<&View, RecordError> {
        let [tag, i, generation] = std::array::from_fn(|n| {
            u32::from_le_bytes(record[n * 4..][..4].try_into().expect("record word"))
        });
        if tag != VIEW_TAG {
            return Err(if record == [0; 12] { RecordError::Empty } else { RecordError::Foreign });
        }
        let (view, current) = self.0.list.get(i as usize).ok_or(RecordError::Stale)?;
        if *current != generation {
            note_swept(&self.0, i, generation);
            return Err(RecordError::Stale);
        }
        Ok(view)
    }
}

/// Decode the exact record already read by a native table scan. Re-reading the title's slot
/// here could pair a newer view with the older bytes saved in its mirror stamp.
pub(crate) fn view_record(record: [u8; 12]) -> Option<View> {
    view_records().get(record).ok().cloned()
}

/// A description of `N` words, if the title passes one.
fn words<const N: usize>(desc: *const [u32; N]) -> Option<[u32; N]> {
    // SAFETY: the title passes a description or null.
    (!desc.is_null()).then(|| unsafe { desc.read_unaligned() })
}

/// Device method.
pub(crate) extern "system" fn create_cbv(_: This, desc: *const [u32; 4], handle: u64) {
    if let Some([lo, hi, size, _]) = words(desc) {
        let address = u64::from(lo) | u64::from(hi) << 32;
        record(handle, View::Constant(address, size));
    }
}

/// Device method.
pub(crate) extern "system" fn create_srv(
    _: This,
    resource: This,
    desc: *const [u32; 10],
    handle: u64,
) {
    record(handle, View::Shader(resource as usize, words(desc)));
}

/// Device method.
pub(crate) extern "system" fn create_uav(
    _: This,
    resource: This,
    counter: This,
    desc: *const [u32; 10],
    handle: u64,
) {
    let view = View::Unordered(resource as usize, counter as usize, words(desc));
    record(handle, view);
}

/// Device methods 0x230 and 0x238: shader resource and unordered access
/// views of memory the title placed itself, `(resource desc, view desc,
/// handle)`.
pub(crate) extern "system" fn create_placed_srv(
    _: This,
    resource: *const [u32; 14],
    desc: *const [u32; 16],
    handle: u64,
) {
    if let (Some(resource), Some(desc)) = (words(resource), words(desc)) {
        record(handle, View::Placed(false, resource, desc));
    }
}

pub(crate) extern "system" fn create_placed_uav(
    _: This,
    resource: *const [u32; 14],
    desc: *const [u32; 16],
    handle: u64,
) {
    if let (Some(resource), Some(desc)) = (words(resource), words(desc)) {
        record(handle, View::Placed(true, resource, desc));
    }
}

/// Device method.
pub(crate) extern "system" fn create_sampler(_: This, desc: *const [u32; 13], handle: u64) {
    if let Some(desc) = words(desc) {
        record(handle, View::Sampler(desc));
    }
}

/// Device method 0x1e8.
pub(crate) extern "system" fn create_sampler_x(_: This, desc: *const [u32; 27], handle: u64) {
    if let Some(desc) = words(desc) {
        record(handle, View::ConsoleSampler(desc));
    }
}

/// Device method: `count` descriptors of `kind` from `src` to `dst`.
pub(crate) extern "system" fn copy_simple(_: This, count: u32, dst: u64, src: u64, kind: u32) {
    if let Some(range) = copy_range(count, dst, src, kind) {
        #[cfg(target_os = "macos")]
        crate::native::glue::mirror_ranges(&[range]);
        #[cfg(not(target_os = "macos"))]
        let _ = range;
    }
}

/// Copy title bytes immediately; callers batch native mirrors after all their ranges are copied.
fn copy_range(count: u32, dst: u64, src: u64, kind: u32) -> Option<(u64, u32, u64)> {
    let step = increment(kind).map(u64::from)?;
    let len = u64::from(count) * step;
    if dst != 0 && src != 0 {
        // SAFETY: both ranges are descriptor slots the title owns.
        unsafe { std::ptr::copy(src as *const u8, dst as *mut u8, len as usize) };
        #[cfg(windows)]
        for i in 0..u64::from(count) {
            mirror(dst + i * step);
        }
        return Some((dst, count, step));
    }
    None
}

/// Device method: ranges of descriptors (start and count each) gathered
/// from the sources and scattered to the destinations, in order.
#[allow(clippy::too_many_arguments)] // the method's own arguments
pub(crate) extern "system" fn copy(
    _: This,
    dst_ranges: u32,
    dst_starts: *const u64,
    dst_sizes: *const u32,
    src_ranges: u32,
    src_starts: *const u64,
    src_sizes: *const u32,
    kind: u32,
) {
    let Some(step) = increment(kind) else {
        return;
    };
    // Each range as (start, count); a null size array means one descriptor
    // per range.
    let ranges = |n: u32, starts: *const u64, sizes: *const u32| -> Vec<(u64, u32)> {
        (0..n as usize)
            .map(|i| {
                // SAFETY: the title passes `n` starts and sizes (or null sizes).
                unsafe {
                    (
                        *starts.add(i),
                        if sizes.is_null() { 1 } else { *sizes.add(i) },
                    )
                }
            })
            .collect()
    };
    if dst_starts.is_null() || src_starts.is_null() {
        return;
    }
    let src = ranges(src_ranges, src_starts, src_sizes);
    let mut dst = ranges(dst_ranges, dst_starts, dst_sizes).into_iter();
    let (mut to, mut room) = dst.next().unwrap_or((0, 0));
    let mut mirrored = Vec::new();
    'ranges: for (mut from, mut left) in src {
        while left > 0 {
            while room == 0 {
                let Some(next) = dst.next() else { break 'ranges };
                (to, room) = next;
            }
            let n = left.min(room);
            if let Some(range) = copy_range(n, to, from, kind) { mirrored.push(range); }
            let bytes = u64::from(n) * u64::from(step);
            (to, from, room, left) = (to + bytes, from + bytes, room - n, left - n);
        }
    }
    #[cfg(target_os = "macos")]
    crate::native::glue::mirror_ranges(&mirrored);
}

/// The view recorded at `handle`, if one is.
pub(crate) fn rtv_record(handle: u64) -> Option<RtvRecord> {
    tagged_record(handle, RTV_TAG)
}

/// The depth view recorded at `handle`, if one is.
pub(crate) fn dsv_record(handle: u64) -> Option<RtvRecord> {
    tagged_record(handle, DSV_TAG)
}

fn tagged_record(handle: u64, tag: u32) -> Option<RtvRecord> {
    if handle == 0 {
        return None;
    }
    // SAFETY: the handle is a descriptor slot the title passes back.
    let record = unsafe { (handle as *const RtvRecord).read_unaligned() };
    (record.tag == tag).then_some(record)
}

/// Device method.
pub(crate) extern "system" fn create_heap(
    _: This,
    desc_ptr: *const HeapDesc,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(&desc) = (unsafe { desc_ptr.as_ref() }) else {
        return E_INVALIDARG;
    };
    let Some(size) = increment(desc.kind).map(|i| u64::from(i) * u64::from(desc.count.max(1)))
    else {
        return E_INVALIDARG;
    };
    // SAFETY: read only as a hint: a title that passes the plain
    // description has its own stack or data after it.
    let placement = unsafe { desc_ptr.add(1).cast::<Placement>().read_unaligned() };
    // shortcut: a placement is recognised by its size matching the count,
    // since the plain and extended descriptions share the slot and the
    // interface version; find the flag that tells them apart if a title
    // trips over this.
    let placed = placement.address != 0 && placement.size == size;
    tracing::debug!(?desc, placed, "descriptor heap");
    let (start, memory) = if placed {
        if placement.address.checked_add(size).is_none() {
            return E_INVALIDARG;
        }
        (placement.address, None)
    } else {
        match Memory::zeroed(size, 64) {
            Ok(memory) => (memory.address(), Some(memory)),
            Err(hr) => return hr,
        }
    };
    let visible = desc.flags & SHADER_VISIBLE != 0 && matches!(desc.kind, VIEWS_KIND | SAMPLERS);
    let heap = Box::new(Heap {
        object: Object::new(&FUNCTIONS),
        desc,
        start,
        memory,
        #[cfg(windows)]
        host: std::sync::OnceLock::new(),
        #[cfg(windows)]
        pending: Default::default(),
        #[cfg(windows)]
        written: (placed && visible)
            .then(|| crate::watch::track(start as usize, size as usize, true))
            .flatten(),
    });
    #[cfg(windows)]
    if visible {
        let at = std::ptr::from_ref::<Heap>(&heap) as usize;
        let mut heaps = SHADER_HEAPS.write().unwrap_or_else(|e| e.into_inner());
        heaps.push((start, start + size, at));
    }
    #[cfg(target_os = "macos")]
    if visible {
        crate::native::glue::heap_created(start, desc.kind == SAMPLERS, desc.count as usize, !placed);
    }
    // Only a heap handed out (as `object::hand_out` will): one it drops frees its memory.
    #[cfg(target_os = "macos")]
    if desc.kind == VIEWS_KIND && object::is(iid, &HEAP_IIDS) && !out.is_null() {
        VIEW_HEAPS.write().unwrap_or_else(|e| e.into_inner()).push((start, desc.count as usize));
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = visible;
    object::hand_out(DESCRIPTOR_HEAP, heap, iid, &HEAP_IIDS, out)
}

/// A shader-visible view (or sampler) heap of `count` descriptors the heap allocates.
#[cfg(all(test, target_os = "macos"))]
pub(crate) fn test_heap(samplers: bool, count: u32) -> This {
    /// What newer titles pass: the description, then (no) memory of their own.
    #[repr(C)]
    struct Extended(HeapDesc, Placement);
    let extended = Extended(
        HeapDesc {
            kind: u32::from(samplers),
            count,
            flags: SHADER_VISIBLE,
            nodes: 0,
        },
        Placement {
            address: 0,
            size: 0,
        },
    );
    let mut out = std::ptr::null();
    assert_eq!(
        create_heap(std::ptr::null(), &extended.0, &HEAP_IIDS[0], &mut out),
        crate::object::S_OK
    );
    out
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    let found = object::is(iid, &HEAP_IIDS).then_some(this);
    object::answer(DESCRIPTOR_HEAP, iid, found, out)
}
extern "system" fn release(this: This) -> u32 {
    object::release_boxed_with::<Heap>(this, |_heap| {
        #[cfg(target_os = "macos")]
        {
            if let Some((start, ..)) = span(this) {
                crate::native::glue::heap_released(start);
            }
            if _heap.desc.kind == VIEWS_KIND {
                // Waits for a sweep reading it.
                let start = _heap.start;
                VIEW_HEAPS.write().unwrap_or_else(|e| e.into_inner()).retain(|&(s, _)| s != start);
            }
        }
    })
}
extern "system" fn desc(this: This, out: *mut HeapDesc) {
    if !out.is_null() {
        // SAFETY: checked non-null; the title passes room for a description.
        unsafe { out.write(heap(this).desc) };
    }
}
/// The same address for the CPU and the GPU start.
extern "system" fn start(this: This) -> u64 {
    heap(this).start
}

/// IUnknown 3, object 4, device child 1, heap 3.
static FUNCTIONS: Table<24> = {
    let mut f = object::d3d12_object(object::missing_table::<DESCRIPTOR_HEAP, 24>());
    f[0] = query as *const ();
    f[2] = release as *const ();
    f[7] = object::parent_device as *const (); // 0x38
    f[8] = desc as *const (); // 0x40
    f[9] = start as *const (); // 0x48 CPU
    f[10] = start as *const (); // 0x50 GPU
    Table::new(f)
};

/// A texture view's console image descriptor dwords 0-3 as far as its size
/// goes: width - 1 and height - 1 of the resource's level 0 (dword 1 bits
/// 30-31, dword 2 bits 0-13 and 14-29), dword 3 an identity swizzle, the
/// view's first and last level (bits 12-15, 16-19) and the image type (bits
/// 28-31). `None` for buffers and samplers.
// shortcut: the format and tiling fields read 0 (no translated shader
// reads them: the shader refuses such reads where it can tell), the address
// is the view's in title memory, and the swizzle is the identity whatever
// the view's component mapping.
pub(crate) fn texture_words(view: &View) -> Option<[u32; 8]> {
    let (resource, desc, unordered, at) = match view {
        View::Shader(r, desc) => (
            crate::resource::texture_desc(*r as crate::object::This)?,
            *desc,
            false,
            texture_memory(*r as crate::object::This)?,
        ),
        View::Unordered(r, _, desc) => (
            crate::resource::texture_desc(*r as crate::object::This)?,
            *desc,
            true,
            texture_memory(*r as crate::object::This)?,
        ),
        View::Placed(unordered, resource, desc) if resource[0] != 1 => (
            *resource,
            desc[..10].try_into().ok(),
            *unordered,
            u64::from(desc[10]) | u64::from(desc[11]) << 32,
        ),
        _ => return None,
    };
    Some(image_words(&resource, desc.as_ref(), unordered, at))
}

/// A texture's title address: where the view's bytes are.
pub(crate) fn texture_memory(at: crate::object::This) -> Option<u64> {
    Some(crate::resource::texture_memory(at)?.0 as u64)
}

/// [`texture_words`] of a texture of resource description `resource` (as
/// words) at title address `at` through a view of description `desc` (none:
/// the resource's own).
pub(crate) fn image_words(
    resource: &[u32; 14],
    desc: Option<&[u32; 10]>,
    unordered: bool,
    at: u64,
) -> [u32; 8] {
    let width = u64::from(resource[4]) | u64::from(resource[5]) << 32;
    let height = resource[6];
    let (depth, mips) = (resource[7] & 0xFFFF, resource[7] >> 16);
    let (samples, dimension) = (resource[9], resource[0]);
    // Mip count 0: the whole chain.
    let deepest = if dimension == 4 { depth } else { 1 };
    let chain = 64 - (width.max(u64::from(height)).max(u64::from(deepest)) | 1).leading_zeros();
    let mips = if mips == 0 { chain } else { mips };
    // Image types: 8 1D, 9 2D, 10 3D, 11 cube, 12 1D array, 13 2D array,
    // 14 2D MSAA, 15 2D MSAA array.
    let (ty, first, count) = match desc {
        // Shader and unordered view dimensions number alike up to 3D (8).
        Some(d) => {
            let ty = [0, 0, 8, 12, 9, 13, 14, 15, 10, 11, 11].get(d[1] as usize).copied().unwrap_or(0);
            match (unordered, d[1]) {
                (_, 6 | 7) => (ty, 0, 1),
                // In `D3D12_UNORDERED_ACCESS_VIEW_DESC`, `MipSlice` is at word 2 (`d[4]` holds
                // `ArraySize` / `WSize` / 0).
                (true, _) => (ty, d[2], 1),
                (false, _) => (ty, d[4], if d[5] == u32::MAX { mips.saturating_sub(d[4]) } else { d[5] }),
            }
        }
        None => {
            let array = depth > 1;
            let ty = match dimension {
                2 if array => 12,
                2 => 8,
                3 if samples > 1 => 14 + u32::from(array),
                3 => 9 + 4 * u32::from(array),
                _ => 10,
            };
            (ty, 0, if unordered { 1 } else { mips })
        }
    };
    let (w, h) = (width.saturating_sub(1) as u32, height.saturating_sub(1));
    let last = first + count.max(1) - 1;
    [
        at as u32,
        // A host encoding, not the console's word (see the translator's "View addresses"): bit 0
        // says the entry holds a texture, the address high starts one bit up, and bits 30-31 keep
        // the low two bits of the width less one, which the size queries read out of dword 1.
        ((at >> 32) as u32 & 0x7FFF) << 1 | 1 | (w & 3) << 30,
        (w >> 2 & 0x3FFF) | (h & 0xFFFF) << 14,
        0xFAC | (first & 0xF) << 12 | (last & 0xF) << 16 | ty << 28,
        // The array's fields (the translator's "View addresses"): a writable view's array
        // pitch, the last level relative to the first (MAX_MIP) and the tuning value 4.
        0,
        u32::from(unordered) | (count.max(1) - 1) << 4 | 4 << 20,
        0,
        0,
    ]
}

#[cfg(test)]
pub(crate) mod tests {
    /// Two threads releasing a heap's last two references at once: it always leaves
    /// [`VIEW_HEAPS`], or the sweep would read freed memory. The last release once looked at the
    /// count before taking its reference away, and two such looks could both see two.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_heap_two_threads_release_last_leaves_the_sweeps_list() {
        use super::VIEW_HEAPS;
        use std::sync::Barrier;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (start, done, target) = (Barrier::new(2), Barrier::new(2), AtomicUsize::new(0));
        let release = |heap: This| slot::<extern "system" fn(This) -> u32>(heap, 0x10)(heap);
        let mut left = 0;
        std::thread::scope(|s| {
            s.spawn(|| loop {
                start.wait();
                let heap = target.load(Ordering::Acquire);
                if heap == 0 {
                    break;
                }
                release(heap as This);
                done.wait();
            });
            for _ in 0..4000 {
                let mut heap = std::ptr::null();
                let desc = HeapDesc { kind: super::VIEWS_KIND, count: 23, flags: 0, nodes: 0 };
                let none = Placement { address: 0, size: 0 };
                assert_eq!(create(desc, none, &mut heap), S_OK);
                let at = super::heap(heap).start;
                crate::object::add_ref(heap);
                target.store(heap as usize, Ordering::Release);
                start.wait();
                release(heap);
                done.wait();
                let mut heaps = VIEW_HEAPS.write().unwrap_or_else(|e| e.into_inner());
                // Other tests may have made a heap where this one was: its size tells.
                if heaps.contains(&(at, 23)) {
                    left += 1;
                    heaps.retain(|&h| h != (at, 23));
                }
            }
            target.store(0, Ordering::Release);
            start.wait();
        });
        assert_eq!(left, 0, "heaps left listed after their memory went");
    }

    /// The sweep frees views with no resource that no heap names and that were not recorded
    /// lately, moves their generation on and hands their entries out again; it keeps views a
    /// heap names, views recorded lately, views of resources and samplers, and entries made
    /// after the heaps were read.
    #[test]
    fn the_sweep_frees_unnamed_constant_and_placed_views_only() {
        use super::{View, Views, sweep};
        let mut views = Views {
            list: Vec::new(),
            index: Default::default(),
            by_resource: Default::default(),
            free: Vec::new(),
            touched: Vec::new(),
            swept: Vec::new(),
        };
        let add = |views: &mut Views, view: View, touched: u32| {
            let i = views.list.len() as u32;
            views.index.insert(super::ViewIndex::hash(&view), i);
            views.list.push((view, 1));
            views.touched.push(touched);
        };
        add(&mut views, View::Constant(0x1000, 256), 0); // 0: old, unnamed: freed
        add(&mut views, View::Constant(0x2000, 256), 0); // 1: named by a heap: kept
        add(&mut views, View::Constant(0x3000, 256), 100); // 2: recorded lately: kept
        add(&mut views, View::Placed(false, [7; 14], [9; 16]), 0); // 3: old, unnamed: freed
        add(&mut views, View::Shader(0x5000, None), 0); // 4: a resource's: kept
        add(&mut views, View::Sampler([1; 13]), 0); // 5: a sampler: kept
        add(&mut views, View::Constant(0x6000, 256), 0); // 6: made after the heaps were read: kept
        let named = [false, true, false, false, false, false];
        assert_eq!(sweep(&mut views, &named, 50), 2);
        assert_eq!(views.free, [0, 3]);
        assert_eq!((views.list[0].1, views.list[3].1), (2, 2), "descriptors naming them go stale");
        assert_eq!(views.index.get(&views.list, &View::Constant(0x1000, 256)), None);
        assert_eq!(views.index.get(&views.list, &View::Placed(false, [7; 14], [9; 16])), None);
        for (i, view) in [(1, View::Constant(0x2000, 256)), (2, View::Constant(0x3000, 256)), (6, View::Constant(0x6000, 256))] {
            assert_eq!(views.index.get(&views.list, &view), Some(i));
            assert_eq!(views.list[i as usize].1, 1);
        }
        // Freed entries are not freed twice.
        assert_eq!(sweep(&mut views, &named, 50), 0);
        assert_eq!((views.swept[0], views.swept[3]), (1, 1), "the generation they were freed at");
    }

    /// Two views with one hash (forced here) are each found, and each found after the other is
    /// removed, in either order.
    #[test]
    fn views_with_the_same_hash_are_told_apart() {
        use super::{View, ViewIndex};
        let (a, b, c) = (View::Constant(0x1000, 256), View::Sampler([3; 13]), View::Shader(0x5000, None));
        let list = vec![(a.clone(), 1), (b.clone(), 1), (c.clone(), 1)];
        for gone in [0u32, 1, 2] {
            let mut index = ViewIndex::new();
            for i in 0..3 {
                assert_eq!(index.find(&list, 7, &list[i as usize].0), None);
                index.insert(7, i);
            }
            assert_eq!(index.len(), 3);
            for (i, v) in [&a, &b, &c].into_iter().enumerate() {
                assert_eq!(index.find(&list, 7, v), Some(i as u32));
            }
            index.remove(7, gone);
            for (i, v) in [&a, &b, &c].into_iter().enumerate() {
                assert_eq!(index.find(&list, 7, v), (i as u32 != gone).then_some(i as u32));
            }
            index.insert(7, gone);
            assert_eq!(index.len(), 3);
            for (i, v) in [&a, &b, &c].into_iter().enumerate() {
                assert_eq!(index.find(&list, 7, v), Some(i as u32));
            }
        }
    }

    /// A ring of 10,000 constant buffer views no heap names any more is freed; a view a heap
    /// names and a sampler are kept.
    #[test]
    fn a_ring_of_constant_views_no_heap_names_is_freed() {
        use super::{View, Views, sweep};
        let mut views = Views {
            list: Vec::new(),
            index: Default::default(),
            by_resource: Default::default(),
            free: Vec::new(),
            touched: Vec::new(),
            swept: Vec::new(),
        };
        let mut push = |view: View| {
            let i = views.list.len() as u32;
            views.index.insert(super::ViewIndex::hash(&view), i);
            views.list.push((view, 1));
            views.touched.push(0);
        };
        for k in 0..10_000u64 {
            push(View::Constant(0x1_0000_0000 + k * 256, 256));
        }
        push(View::Constant(0x2_0000_0000, 256)); // 10,000: named
        push(View::Sampler([3; 13])); // 10,001: a sampler
        let mut named = vec![false; 10_002];
        named[10_000] = true;
        assert_eq!(sweep(&mut views, &named, 60), 10_000);
        assert_eq!(views.index.len(), 2);
        assert_eq!(views.index.get(&views.list, &View::Constant(0x2_0000_0000, 256)), Some(10_000));
        assert_eq!(views.index.get(&views.list, &View::Sampler([3; 13])), Some(10_001));
        assert_eq!(views.free.len(), 10_000);
    }

    #[test]
    fn the_views_age_is_read_within_bounds() {
        use super::sweep_age;
        for (value, age) in [(None, None), (Some(""), None), (Some("x"), None), (Some("0"), None), (Some("-5"), None),
            (Some("1"), Some(20)), (Some(" 30 "), Some(30)), (Some("60"), Some(60)), (Some("600"), Some(60))]
        {
            assert_eq!(sweep_age(value), age, "{value:?}");
        }
    }

    /// What a scan may free: nothing before an older scan, nothing the last scan saw named, and
    /// nothing named or recorded in the last `SWEEP_FRAMES` frames or the age's seconds.
    #[test]
    fn a_scan_frees_what_is_old_in_seconds_frames_and_scans() {
        use super::Scans;
        // 10 frames a second: the age decides.
        let mut scans = Scans::default();
        assert_eq!(scans.begin(100, 1000, 20), 0, "first scan");
        assert_eq!(scans.begin(110, 1100, 20), 90);
        assert_eq!(scans.begin(120, 1200, 20), 100);
        assert!(scans.0.len() <= 3, "old scans go: {}", scans.0.len());
        // Scans 40 s apart (a loaded machine): what the last one saw named is kept.
        assert_eq!(scans.begin(160, 1600, 20), 120);
        // Frames stop: views last seen 8 frames ago by the second, not the clock.
        assert_eq!(scans.begin(170, 1603, 20), 120, "the scan at 120 is the newest 8 frames old");
        assert_eq!(scans.begin(200, 1604, 20), 120);
        assert_eq!(scans.begin(300, 1604, 20), 120);
        assert_eq!(scans.begin(310, 1608, 20), 160, "8 frames after the scan at 160");
        assert_eq!(scans.begin(320, 1700, 20), 300);
    }

    /// Views recorded at a steady rate, each named by a heap slot for `held` seconds, swept every
    /// 10 s at `age`: the most live at once, and whether a named one was ever freed.
    fn churned(age: u32, held: u32, stamp: bool) -> (usize, bool) {
        use super::{Scans, View, Views, stamp_named, sweep};
        let mut views = Views {
            list: Vec::new(),
            index: Default::default(),
            by_resource: Default::default(),
            free: Vec::new(),
            touched: Vec::new(),
            swept: Vec::new(),
        };
        let (mut scans, mut most, mut lost) = (Scans::default(), 0, false);
        // Each record's second, entry and generation.
        let mut records: std::collections::VecDeque<(u32, usize, u32)> = Default::default();
        for now in 0..300u32 {
            for k in 0..100u64 {
                let view = View::Constant((u64::from(now) * 100 + k) * 256, 256);
                let i = match views.free.pop() {
                    Some(i) => {
                        views.list[i as usize].0 = view.clone();
                        views.touched[i as usize] = now;
                        i as usize
                    }
                    None => {
                        views.list.push((view.clone(), 1));
                        views.touched.push(now);
                        views.list.len() - 1
                    }
                };
                views.index.insert(super::ViewIndex::hash(&view), i as u32);
                records.push_back((now, i, views.list[i].1));
            }
            while records.front().is_some_and(|r| r.0 + held <= now) {
                records.pop_front();
            }
            most = most.max(views.list.len() - views.free.len());
            if now % 10 == 9 {
                let mut named = vec![false; views.list.len()];
                // The records that moved between heaps while this scan ran: it misses them.
                let missed = now % 20 == 19;
                for &(at, i, _) in &records {
                    named[i] = !(missed && at + 30 < now);
                }
                let before = scans.begin(now, u64::from(now) * 10, age);
                if stamp {
                    let len = views.list.len();
                    stamp_named(&mut views, &named, now, 0..len);
                }
                sweep(&mut views, &named, before);
                lost |= records.iter().any(|&(_, i, generation)| views.list[i].1 != generation);
            }
        }
        (most, lost)
    }

    /// A shorter age bounds the table lower, and keeps every view a heap holds, even one a scan
    /// missed (its record moved between two heaps meanwhile). Without the stamp that one is lost:
    /// it was recorded long ago.
    #[test]
    fn a_shorter_age_bounds_the_table_and_loses_no_named_view() {
        let (short, lost) = churned(20, 0, true);
        assert!(!lost);
        let (long, _) = churned(60, 0, true);
        assert!(short <= 31 * 100 && long >= 60 * 100, "{short} {long}");
        assert!(!churned(20, 50, true).1, "a named view was freed");
        assert!(churned(20, 50, false).1, "the case this test is for");
    }

    /// A heap whose memory cannot be read: the checked scan says so.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_scan_of_an_unreadable_heap_names_nothing() {
        use super::{VIEW_HEAPS, named_entries};
        // The zero page is never mapped.
        let at = 0x100;
        VIEW_HEAPS.write().unwrap_or_else(|e| e.into_inner()).push((at, 8));
        let named = named_entries(16, true);
        VIEW_HEAPS.write().unwrap_or_else(|e| e.into_inner()).retain(|&(s, _)| s != at);
        assert_eq!(named, None);
    }

    /// A sweep a chunk at a time (as `sweep_views` holds the lock) frees what one sweep does.
    #[test]
    fn a_sweep_in_chunks_frees_what_one_sweep_does() {
        use super::{View, Views, sweep, sweep_range};
        let make = || {
            let mut views = Views {
                list: Vec::new(),
                index: Default::default(),
                by_resource: Default::default(),
                free: Vec::new(),
                touched: Vec::new(),
                swept: Vec::new(),
            };
            for k in 0..10_000u64 {
                let view = View::Constant(0x1_0000_0000 + k * 256, 256);
                views.index.insert(super::ViewIndex::hash(&view), k as u32);
                views.list.push((view, 1));
                views.touched.push(if k % 7 == 0 { 100 } else { 0 });
            }
            views
        };
        let named: Vec<bool> = (0..10_000).map(|k| k % 5 == 0).collect();
        let mut whole = make();
        let all = sweep(&mut whole, &named, 60);
        let mut chunked = make();
        let parts: usize = (0..10_000).step_by(1234).map(|from| sweep_range(&mut chunked, &named, 60, from..(from + 1234).min(10_000))).sum();
        assert_eq!(parts, all);
        assert_eq!(chunked.free, whole.free);
        assert_eq!(chunked.index, whole.index);
        assert_eq!(chunked.list.iter().map(|e| e.1).collect::<Vec<_>>(), whole.list.iter().map(|e| e.1).collect::<Vec<_>>());
        assert!(all > 0 && all < 10_000, "some freed, some kept: {all}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn native_rtv_preserves_base_3d_views_and_checks_explicit_shapes() {
        use super::{RTV_TAG, RtvRecord};
        use victory_formats::texture::Dimension::{Tex1d, Tex2d, Tex3d};

        let explicit = |desc| RtvRecord {
            tag: RTV_TAG,
            described: 1,
            resource: std::ptr::null(),
            desc,
        };
        let whole_volume = explicit([28, 8, 0, 0, u32::MAX, 0]);
        assert_eq!(whole_volume.native_rtv_subresource(Tex3d, 4, 2, 1), Some((0, 0)));
        let base_volume = explicit([28, 8, 0, 0, 4, 0]);
        assert_eq!(base_volume.native_rtv_subresource(Tex3d, 4, 2, 1), Some((0, 0)));
        assert_eq!(base_volume.native_rtv_subresource(Tex3d, 3, 2, 1), None);
        let nonbase_volume = explicit([28, 8, 0, 1, 1, 0]);
        assert_eq!(nonbase_volume.native_rtv_subresource(Tex3d, 4, 2, 1), None);
        let array_1d = explicit([28, 3, 1, 1, 1, 0]);
        assert_eq!(array_1d.native_rtv_subresource(Tex1d, 2, 2, 1), Some((1, 1)));
        assert_eq!(array_1d.native_rtv_subresource(Tex2d, 2, 2, 1), None);
        let texture_2d = explicit([28, 4, 1, 0, 0, 0]);
        assert_eq!(texture_2d.native_rtv_subresource(Tex2d, 1, 2, 4), None);
        assert_eq!(texture_2d.native_rtv_subresource(Tex2d, 2, 2, 1), Some((1, 0)));
    }

    /// Work to run while `make_read` makes the textures of a read slot (the
    /// slot), outside the heaps' lock.
    pub(crate) static WHILE_MAKING: std::sync::Mutex<Option<(u32, Work)>> = std::sync::Mutex::new(None);

    /// The work [`WHILE_MAKING`] runs.
    pub(crate) type Work = Box<dyn FnOnce() + Send>;

    pub(crate) fn while_making(slots: &[u32]) {
        let mut hook = WHILE_MAKING.lock().unwrap_or_else(|e| e.into_inner());
        if hook.as_ref().is_some_and(|(slot, _)| slots.contains(slot))
            && let Some((_, work)) = hook.take()
        {
            drop(hook);
            work();
        }
    }

    use super::*;
    use crate::object::{S_OK, slot};

    /// What newer titles pass; tests use it throughout, so that reading the
    /// placement stays inside the value.
    #[repr(C)]
    struct Extended(HeapDesc, Placement);

    fn create(desc: HeapDesc, placement: Placement, out: &mut This) -> HRESULT {
        let extended = Extended(desc, placement);
        create_heap(std::ptr::null(), &extended.0, &HEAP_IIDS[0], out)
    }

    #[test]
    fn heaps_hold_count_descriptors_from_their_start() {
        let null = std::ptr::null();
        let desc = HeapDesc {
            kind: 0,
            count: 1000,
            flags: 1,
            nodes: 0,
        };
        let none = Placement {
            address: 0,
            size: 0,
        };
        let mut h = null;
        assert_eq!(create(desc, none, &mut h), S_OK);
        let cpu = slot::<extern "system" fn(This) -> u64>(h, 0x48)(h);
        assert_eq!(cpu % 64, 0);
        assert_eq!(slot::<extern "system" fn(This) -> u64>(h, 0x50)(h), cpu);
        assert_eq!(increment_size(null, 0), 32);
        // SAFETY: the heap holds 1000 descriptors of 32 bytes.
        unsafe { (cpu as *mut u8).add(999 * 32 + 31).write(1) };
        assert_eq!(increment_size(null, 9), 0);
        let bad = HeapDesc { kind: 9, ..desc };
        assert_eq!(create(bad, none, &mut h), E_INVALIDARG);
    }

    #[test]
    fn views_survive_copies() {
        let null = std::ptr::null();
        let mut heap = vec![0u64; 4 * 8]; // four 32-byte slots
        let at = |i: usize| heap.as_ptr() as u64 + 32 * i as u64;
        let (s0, s1, s2, s3) = (at(0), at(1), at(2), at(3));
        create_cbv(null, &[0x1000, 1, 256, 0], s0);
        assert_eq!(view(s0), Some(View::Constant(0x1_0000_1000, 256)));
        create_srv(null, null, std::ptr::null(), s1);
        assert_eq!(view(s1), Some(View::Shader(0, None)));
        // The same view twice is one entry.
        create_srv(null, null, std::ptr::null(), s2);
        // SAFETY: both slots are in `heap`.
        assert_eq!(unsafe { *(s1 as *const [u32; 3]) }, unsafe {
            *(s2 as *const [u32; 3])
        });
        // Two ranges of one into one range of two.
        let (dst, dst_n, src, src_n) = ([s2], [2u32], [s0, s1], [1u32, 1]);
        copy(
            null,
            1,
            dst.as_ptr(),
            dst_n.as_ptr(),
            2,
            src.as_ptr(),
            src_n.as_ptr(),
            0,
        );
        assert_eq!(view(s2), view(s0));
        assert_eq!(view(s3), view(s1));
        assert_eq!(view(at(0) + 8), None);
        heap[0] = 0;
    }

    /// A released resource's views go stale; the same view of a new
    /// resource at the same address is a new record.
    #[test]
    fn views_die_with_their_resource() {
        let null = std::ptr::null();
        let slots = [0u64; 2 * 4];
        let (a, b) = (slots.as_ptr() as u64, slots.as_ptr() as u64 + 32);
        let resource = 0x7777_0000usize as This;
        create_srv(null, resource, std::ptr::null(), a);
        assert_eq!(view(a), Some(View::Shader(0x7777_0000, None)));
        forget(0x7777_0000);
        assert_eq!(view(a), None, "stale after release");
        create_srv(null, resource, std::ptr::null(), b);
        assert_eq!(view(b), Some(View::Shader(0x7777_0000, None)));
        // SAFETY: both slots are in `slots`.
        let (old, new) = unsafe { (*(a as *const [u32; 3]), *(b as *const [u32; 3])) };
        assert_ne!(old, new, "a new generation");
    }

    /// A record the title copies into its shader-visible heap as bytes (no
    /// call) is made on the host at the next sync, and only then.
    #[cfg(windows)]
    #[test]
    fn records_copied_as_bytes_are_made_at_the_next_sync() {
        let memory = crate::watch::tests::pool(1);
        let desc = HeapDesc {
            kind: SAMPLERS,
            count: 64,
            flags: SHADER_VISIBLE,
            nodes: 1,
        };
        let mut h = std::ptr::null();
        let placement = Placement {
            address: memory as u64,
            size: 64 * 16,
        };
        assert_eq!(create(desc, placement, &mut h), S_OK);
        if let Some(host) = heap(h).host() {
            // Our record, written where no heap sees it, then copied in.
            let mut elsewhere = [0u64; 2];
            let at = elsewhere.as_mut_ptr() as u64;
            create_sampler(std::ptr::null(), &[21, 3, 3, 3, 0, 1, 0, 0, 0, 0, 0, 0x7f7f_ffff, 0], at);
            let slot = memory as u64 + 5 * 16;
            // SAFETY: 16 bytes of each, ours; the heap's page is guarded
            // (our handler opens it).
            unsafe { std::ptr::copy_nonoverlapping(at as *const u8, slot as *mut u8, 16) };
            assert!(!host.made(5));
            sync_heaps();
            assert!(host.made(5), "made at the sync");
        }
        slot::<extern "system" fn(This) -> u32>(h, 0x10)(h);
        crate::watch::tests::free(memory);
    }

    /// Grand Theft Auto VI places its shader-visible heap in its own memory
    /// and checks that the heap starts there.
    #[test]
    fn placed_heaps_start_at_the_title_memory() {
        let mut memory = vec![0u8; 64 * 32];
        let address = memory.as_mut_ptr() as u64;
        let desc = HeapDesc {
            kind: 0,
            count: 64,
            flags: 1,
            nodes: 1,
        };
        let mut h = std::ptr::null();
        assert_eq!(
            create(
                desc,
                Placement {
                    address,
                    size: 64 * 32
                },
                &mut h
            ),
            S_OK
        );
        assert_eq!(slot::<extern "system" fn(This) -> u64>(h, 0x48)(h), address);
        assert_eq!(slot::<extern "system" fn(This) -> u64>(h, 0x50)(h), address);
        // Unregister the placed heap while its backing memory is still live.
        assert_eq!(slot::<extern "system" fn(This) -> u32>(h, 0x10)(h), 0);

        // A size that does not match the count is not a placement.
        assert_eq!(create(desc, Placement { address, size: 7 }, &mut h), S_OK);
        assert_ne!(slot::<extern "system" fn(This) -> u64>(h, 0x48)(h), address);
        assert_eq!(slot::<extern "system" fn(This) -> u32>(h, 0x10)(h), 0);
    }

    /// A texture view's size words are the console image descriptor's
    /// fields: level 0's size of the resource, the view's levels, its type; dword 1 is the host's
    /// own (the address high, the texture bit, the width's low two bits) and dword 5 the array's.
    /// A regression test of the host's current state, not a proof: MAX_MIP and ARRAY_PITCH (dword
    /// 5) and RESOURCE_LEVEL (dword 2 bit 31) are not verified against the hardware, and Mesa's
    /// differ. No program of the corpus was found to read them.
    #[test]
    fn a_texture_view_gives_its_image_descriptor_size_fields() {
        // A 1000x600 2D texture of 10 levels, then an array of 6 with the
        // whole chain (mip count 0, 1024 wide: 11 levels).
        use super::image_words;
        let mut texture = [0u32; 14];
        (texture[0], texture[4], texture[6], texture[7], texture[9]) = (3, 1000, 600, 1 | 10 << 16, 1);
        let mut array = texture;
        (array[4], array[7]) = (1024, 6);
        let mut view = [0u32; 10];
        // Levels 2-4 of the texture: width - 1 = 999 (0b11_1110_0111).
        (view[1], view[4], view[5]) = (4, 2, 3);
        let words = image_words(&texture, Some(&view), false, 0x1234_5678_9ABC);
        assert_eq!(
            words,
            [
                0x5678_9ABC,
                (0x1234 & 0x7FFF) << 1 | 1 | 3 << 30,
                249 | 599 << 14,
                0xFAC | 2 << 12 | 4 << 16 | 9 << 28,
                0,
                2 << 4 | 4 << 20, // three levels: MAX_MIP 2, the level count less one
                0,
                0,
            ]
        );
        // Its whole chain from level 1.
        (view[4], view[5]) = (1, u32::MAX);
        assert_eq!(image_words(&texture, Some(&view), false, 0)[3], 0xFAC | 1 << 12 | 9 << 16 | 9 << 28);
        // An unordered view of level 3: that level alone (`MipSlice` is word 2 of
        // `D3D12_UNORDERED_ACCESS_VIEW_DESC`), writable: array pitch 1.
        let uav = [0, 4, 3, 0, 0, 0, 0, 0, 0, 0];
        let words = image_words(&texture, Some(&uav), true, 0);
        assert_eq!(words[3], 0xFAC | 3 << 12 | 3 << 16 | 9 << 28);
        assert_eq!(words[5], 1 | 4 << 20);
        // The array's own view: a 2D array, levels 0-10.
        let words = image_words(&array, None, false, 0);
        assert_eq!(words[1..3], [1 | 3 << 30, 255 | 599 << 14]);
        assert_eq!(words[3..], [0xFAC | 10 << 16 | 13 << 28, 0, 10 << 4 | 4 << 20, 0, 0]);
    }

    #[test]
    fn image_words_encode_uav_mip_slice_from_word_two() {
        let mut res2d = [0u32; 14];
        res2d[0] = 3; // TEXTURE2D
        res2d[4] = 64;
        res2d[6] = 64;
        res2d[7] = 6 | (7 << 16);

        // RWTexture2D: d[2] = MipSlice (3), d[3] = PlaneSlice (0), d[4] = 0.
        let mut uav2d = [0u32; 10];
        (uav2d[0], uav2d[1], uav2d[2]) = (28, 4, 3);
        let w2d = super::image_words(&res2d, Some(&uav2d), true, 0);
        assert_eq!(((w2d[3] >> 12) & 0xF, (w2d[3] >> 16) & 0xF), (3, 3));

        // RWTexture2DArray: d[2] = MipSlice (2), d[3] = FirstArraySlice (0), d[4] = ArraySize (6).
        let mut uav2d_arr = [0u32; 10];
        (uav2d_arr[0], uav2d_arr[1], uav2d_arr[2], uav2d_arr[4]) = (28, 5, 2, 6);
        let w_arr = super::image_words(&res2d, Some(&uav2d_arr), true, 0);
        assert_eq!(((w_arr[3] >> 12) & 0xF, (w_arr[3] >> 16) & 0xF), (2, 2));

        // RWTexture3D: d[2] = MipSlice (1), d[3] = FirstWSlice (0), d[4] = WSize (u32::MAX).
        let mut res3d = res2d;
        res3d[0] = 4; // TEXTURE3D
        let mut uav3d = [0u32; 10];
        (uav3d[0], uav3d[1], uav3d[2], uav3d[4]) = (28, 8, 1, u32::MAX);
        let w3d = super::image_words(&res3d, Some(&uav3d), true, 0);
        assert_eq!(((w3d[3] >> 12) & 0xF, (w3d[3] >> 16) & 0xF), (1, 1));
    }
}
