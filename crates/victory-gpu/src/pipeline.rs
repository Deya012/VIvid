//! Pipeline states. Both descriptions start as on PC: the root signature,
//! then the shader stages (five for graphics, one for compute); streams
//! carry the rest of the graphics state as subobjects of the standard
//! types.
//!
//! Host pipelines are made on a pipeline's first draw, not at creation:
//! Grand Theft Auto VI creates some 60,000 pipelines in its first 20
//! seconds and draws with a few dozen (decision 0007, step 3). Shader
//! containers are shared by content hash and translated once, on first
//! use (decision 0003).
//!
//! Native pipelines support vertex or mesh plus pixel streams and compute. The
//! inferred console graphics path still needs its raw mesh-stage registers decoded.
//! Tessellation, geometry and plain graphics descriptions keep their containers only. The 32-byte
//! packet after the header stays zero: titles only copy it inline, which
//! our null command-list limits keep from running.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::HashMap;
use std::mem::offset_of;
use std::sync::{Arc, Mutex, OnceLock};

use crate::object::{self, E_INVALIDARG, HRESULT, Iid, Object, PIPELINE, Table, This, guid};
use crate::resource::PAGEABLE_IIDS;

const PIPELINE_IIDS: [Iid; 4] = [
    guid(
        0x765a30f3,
        0xf624,
        0x4c6f,
        [0xa8, 0x28, 0xac, 0xe9, 0x48, 0x62, 0x24, 0x45],
    ),
    PAGEABLE_IIDS[0],
    PAGEABLE_IIDS[1],
    PAGEABLE_IIDS[2],
];

#[repr(C)]
pub(crate) struct Bytecode {
    code: *const u8,
    size: usize,
}

#[repr(C)]
pub(crate) struct GraphicsHead {
    root: This,
    /// Vertex, pixel, domain, hull, geometry.
    stages: [Bytecode; 5],
}

#[repr(C)]
pub(crate) struct ComputeHead {
    root: This,
    stage: Bytecode,
}

/// A shader container a title passed, shared by every pipeline with the
/// same bytes.
pub(crate) struct Shader {
    pub(crate) stage: &'static str,
    /// The first 8 bytes of its BLAKE3, as logged.
    pub(crate) hash: String,
    /// The container's length, as logged once its bytes are gone.
    size: usize,
    /// Classified before prewarming can release the container.
    #[cfg(target_os = "macos")]
    builder: bool,
    /// A compute program that writes buffers ([`writes_buffers_container`]): work the title's
    /// CPU may read back (counters, lists, indirect arguments), which a put-off pass leaves undone.
    #[cfg(target_os = "macos")]
    buffer_writes: bool,
    /// Shared source container. Native graphics retains it for rectangle-list translation
    /// and mesh/pixel linking; other stages release it after translation.
    #[cfg(any(windows, test, target_os = "macos"))]
    container: Mutex<Vec<u8>>,
    #[cfg(windows)]
    translated: OnceLock<Option<Translated>>,
    /// Its standalone translation for the native host.
    #[cfg(target_os = "macos")]
    native: std::sync::OnceLock<Result<Arc<victory_shader::emit::HostShader>, String>>,
    /// Its translation for rectangle lists (guessed vertex shaders; made at the first such draw).
    #[cfg(target_os = "macos")]
    rect: std::sync::OnceLock<Result<Arc<victory_shader::emit::HostShader>, String>>,
    /// Its translation for dispatches of thread counts (compute shaders; made at the first one).
    #[cfg(target_os = "macos")]
    threads: std::sync::OnceLock<Result<Arc<victory_shader::emit::HostShader>, String>>,
    /// Where the title last held the container when it made a pipeline of it (0: nowhere, the
    /// host put it together), to read it again for [`native_threads`].
    #[cfg(target_os = "macos")]
    at: std::sync::atomic::AtomicUsize,
    /// A frame already waited for this shader's translation ([`Shader::waited_once`]).
    #[cfg(target_os = "macos")]
    waited: std::sync::atomic::AtomicBool,
    /// Where the prewarm left its translation in the disk cache instead of holding it
    /// (`VICTORY_PREWARM_TO_DISK`, [`Shader::prewarm_to_disk`]): [`Shader::native`] reads it back.
    #[cfg(target_os = "macos")]
    disk: std::sync::OnceLock<std::path::PathBuf>,
}

impl std::fmt::Debug for Shader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.stage, self.hash)
    }
}

/// A native container may contain multiple hardware programs. Keep the stream's selected
/// stage in the identity, so sharing a container cannot turn its mesh consumer into a pixel stage.
type ShaderKey = (&'static str, [u8; 32]);
static SHADERS: Mutex<Option<HashMap<ShaderKey, Arc<Shader>>>> = Mutex::new(None);

/// Shader containers registered so far (none is ever let go): for the memory trace.
pub(crate) fn shaders_registered() -> usize {
    SHADERS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, HashMap::len)
}

/// Debugging (`VICTORY_TIME_PIECES=1`): where compute pipeline creation spends its time.
#[cfg(target_os = "macos")]
pub(crate) mod piece_timing {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    pub static CALLS: AtomicU64 = AtomicU64::new(0);
    pub static BUILD_NS: AtomicU64 = AtomicU64::new(0);
    pub static LOCK_NS: AtomicU64 = AtomicU64::new(0);
    pub static NEW_NS: AtomicU64 = AtomicU64::new(0);
    pub static TOTAL_NS: AtomicU64 = AtomicU64::new(0);
    pub static BYTES: AtomicU64 = AtomicU64::new(0);
    pub static NEW_SHADERS: AtomicU64 = AtomicU64::new(0);
    pub fn on() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::var_os("VICTORY_TIME_PIECES").is_some())
    }
    pub static GFX_CALLS: AtomicU64 = AtomicU64::new(0);
    pub static GFX_GUESSES: AtomicU64 = AtomicU64::new(0);
    pub static GFX_NS: AtomicU64 = AtomicU64::new(0);
    pub fn report_gfx() {
        let n = GFX_CALLS.load(Relaxed);
        if n.is_power_of_two() || n % 4096 == 0 {
            tracing::warn!(n, guessed = GFX_GUESSES.load(Relaxed), ms = GFX_NS.load(Relaxed) as f64 / 1e6, "graphics pieces timing");
        }
    }
    pub fn report() {
        let n = CALLS.load(Relaxed);
        if n.is_power_of_two() || n % 256 == 0 {
            let ms = |a: &AtomicU64| a.load(Relaxed) as f64 / 1e6;
            tracing::warn!(n, new_shaders = NEW_SHADERS.load(Relaxed), total_ms = ms(&TOTAL_NS), build_ms = ms(&BUILD_NS), lock_wait_ms = ms(&LOCK_NS), shader_new_ms = ms(&NEW_NS), mb = BYTES.load(Relaxed) >> 20, "compute pieces timing");
        }
    }
}

/// The shared container for `bytes`.
///
/// The container is parsed (`Shader::new`: its hash, whether it is the ray-structure builder,
/// about 10 ms under Rosetta) outside the map's lock: made under it, the title's pipeline
/// creation ran one shader at a time across its threads. At boot that is ~2,600 compute
/// pipelines from ~14 threads: 264 s of lock waits in all, most of the ~40 s of black screen
/// before the boot movie (`VICTORY_TIME_PIECES=1` measures it). Two threads making the same
/// shader at once both parse it; the first one in the map is kept and prewarmed.
fn shader(stage: &'static str, bytes: &[u8]) -> Arc<Shader> {
    use std::collections::hash_map::Entry;
    let full = blake3::hash(bytes);
    let key = (stage, *full.as_bytes());
    let lock = || {
        #[cfg(target_os = "macos")]
        let t_lock = std::time::Instant::now();
        let shaders = SHADERS.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(target_os = "macos")]
        if piece_timing::on() {
            piece_timing::LOCK_NS.fetch_add(t_lock.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed);
        }
        shaders
    };
    if let Some(s) = lock().as_ref().and_then(|m| m.get(&key)) {
        return s.clone();
    }
    #[cfg(target_os = "macos")]
    let t_new = std::time::Instant::now();
    let made = Arc::new(Shader::with_hash(stage, bytes, &full));
    #[cfg(target_os = "macos")]
    if piece_timing::on() {
        piece_timing::NEW_NS.fetch_add(t_new.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed);
        piece_timing::NEW_SHADERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    let (s, fresh) = match lock().get_or_insert_with(HashMap::new).entry(key) {
        Entry::Occupied(e) => (e.get().clone(), false),
        Entry::Vacant(e) => (e.insert(made).clone(), true),
    };
    // Tests that read containers back would race the translation, which lets them go.
    #[cfg(target_os = "macos")]
    if fresh && (!cfg!(test) || stage == "prewarm-test") {
        prewarm(&s);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = fresh;
    s
}

/// Translate `shader` ahead on a host worker, so the title's thread finds it done when it first
/// binds it: ~1,300 first binds at the first world frame would otherwise translate inline, tens
/// of seconds in all, past the title's own watchdog. `native()` is a `OnceLock`, so whoever gets
/// there first does the work. Shaders earlier runs bound go first ([`crate::prewarm`]); the
/// workers are all cores but two, below the title's threads. `VICTORY_NO_SHADER_PREWARM=1` turns
/// this off.
#[cfg(target_os = "macos")]
static QUEUE: crate::prewarm::Queue<Arc<Shader>> = crate::prewarm::Queue::new();

/// Puts `shader` at the front of the prewarm pool's work (a pipeline that was put off waits for it).
#[cfg(target_os = "macos")]
pub(crate) fn prewarm_next(shader: &Arc<Shader>) {
    QUEUE.push(shader.clone(), true);
}

#[cfg(target_os = "macos")]
/// Whether the prewarm pool translates shaders in the background (it started, and
/// `VICTORY_NO_SHADER_PREWARM` is not set): only then may a frame wait for it instead of
/// translating a shader itself.
#[cfg(target_os = "macos")]
pub(crate) fn prewarm_running() -> bool {
    PREWARM_POOL.get().copied().unwrap_or(false)
}

#[cfg(target_os = "macos")]
static PREWARM_POOL: OnceLock<bool> = OnceLock::new();

/// `VICTORY_PREWARM_TO_DISK=1` (off by default): the prewarm leaves translations in the disk cache
/// instead of holding them ([`Shader::prewarm_to_disk`]); said once.
#[cfg(target_os = "macos")]
fn prewarm_to_disk_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("VICTORY_PREWARM_TO_DISK").as_deref() == Ok("1");
        if on {
            tracing::info!("VICTORY_PREWARM_TO_DISK: the prewarm leaves translations in the disk cache, read back at the first bind");
        }
        on
    })
}

#[cfg(target_os = "macos")]
fn prewarm(shader: &Arc<Shader>) {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    static POOL: &OnceLock<bool> = &PREWARM_POOL;
    static QUEUED: AtomicUsize = AtomicUsize::new(0);
    static DONE: AtomicUsize = AtomicUsize::new(0);
    static DXIL: AtomicUsize = AtomicUsize::new(0);
    static ON_DISK: AtomicUsize = AtomicUsize::new(0);
    let on = *POOL.get_or_init(|| {
        if std::env::var_os("VICTORY_NO_SHADER_PREWARM").is_some_and(|v| !v.is_empty() && v != "0") {
            return false;
        }
        let cores = std::thread::available_parallelism().map_or(8, usize::from);
        // `VICTORY_PREWARM_WORKERS=<n>`: the pool's size instead of all cores but two.
        let n = std::env::var("VICTORY_PREWARM_WORKERS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&n| n > 0)
            .unwrap_or_else(|| crate::prewarm::pool_size(cores));
        // When each worker started its current shader (None: idle), for the bypass workers.
        static STARTED: Mutex<Vec<Option<std::time::Instant>>> = Mutex::new(Vec::new());
        fn translate_one(s: &Arc<Shader>) {
            let held = if prewarm_to_disk_on() && s.prewarm_to_disk() {
                ON_DISK.fetch_add(1, Relaxed);
                0
            } else {
                s.native().map_or(0, |h| h.dxil.len())
            };
            let dxil_mb = (DXIL.fetch_add(held, Relaxed) + held) >> 20;
            let n = DONE.fetch_add(1, Relaxed) + 1;
            if n.is_power_of_two() {
                tracing::info!(
                    "shaders prewarmed n={n} pending={} dxil_mb={dxil_mb} on_disk={}",
                    QUEUED.load(Relaxed).saturating_sub(n),
                    ON_DISK.load(Relaxed)
                );
            }
        }
        *STARTED.lock().unwrap_or_else(|e| e.into_inner()) = vec![None; n];
        let set = |i: usize, at: Option<std::time::Instant>| {
            if let Some(slot) = STARTED.lock().unwrap_or_else(|e| e.into_inner()).get_mut(i) {
                *slot = at;
            }
        };
        for i in 0..n {
            let _ = std::thread::Builder::new().name(format!("shader-prewarm-{i}")).spawn(move || {
                crate::prewarm::lower_priority();
                loop {
                    let s = QUEUE.pop();
                    set(i, Some(std::time::Instant::now()));
                    translate_one(&s);
                    set(i, None);
                }
            });
        }
        // Bypass workers, as many as the pool: the k-th takes the queue only while more than k
        // workers have been on one shader past `STUCK_AFTER`, so the shaders behind a few that
        // take minutes still get the pool's worth of workers. They are not counted as stuck
        // themselves.
        for k in 0..n {
            let _ = std::thread::Builder::new().name(format!("shader-prewarm-bypass-{k}")).spawn(move || {
                crate::prewarm::lower_priority();
                static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    let stuck = crate::prewarm::stuck(
                        &STARTED.lock().unwrap_or_else(|e| e.into_inner()),
                        std::time::Instant::now(),
                        crate::prewarm::STUCK_AFTER,
                    );
                    if stuck <= k {
                        continue;
                    }
                    while let Some(s) = QUEUE.try_pop() {
                        if !SAID.swap(true, Relaxed) {
                            tracing::info!(stuck, "prewarm workers held by one shader each: bypass workers take the queue");
                        }
                        translate_one(&s);
                        let still = crate::prewarm::stuck(
                            &STARTED.lock().unwrap_or_else(|e| e.into_inner()),
                            std::time::Instant::now(),
                            crate::prewarm::STUCK_AFTER,
                        );
                        if still <= k {
                            break;
                        }
                    }
                }
            });
        }
        let first = with_first_binds(|l| l.len());
        tracing::info!(threads = n, first_binds = first, "shader prewarm pool started");
        true
    });
    if on {
        QUEUED.fetch_add(1, Relaxed);
        QUEUE.push(shader.clone(), with_first_binds(|l| l.contains(&shader.hash)));
    }
}

/// Inspect both archive DXIL/XDAT and the native host's ACCC/FSPX pieces, through
/// the same parser as translation. Malformed/unknown containers still get the usual refusal.
#[cfg(target_os = "macos")]
fn is_builder_container(bytes: &[u8]) -> bool {
    use victory_shader::{Container, FourCC, NativeProgram};
    let Ok(c) = Container::parse(bytes) else { return false };
    c.part(FourCC::DXIL).or(c.part(FourCC::ACCC))
        .and_then(|part| {
            // A compute pipeline's pieces: the declared layout is all `is_spilled` reads, so the
            // program is not decoded and traced for its heaps here (at pipeline creation, ~2,600
            // of them at boot).
            if part.data.starts_with(b"FSPX") {
                victory_shader::native::fspx_program_declared(part.data).ok().map(|p| vec![p])
            } else {
                victory_shader::native_programs(part.data).ok()
            }
        })
        .is_some_and(|programs| programs.iter().any(NativeProgram::is_spilled))
}

/// Whether a compute container's program writes buffers: an unordered-access view of a buffer (a
/// four-dword descriptor) or a root UAV among the resources it declares, read from the container
/// as [`is_builder_container`] reads it (no decoding, no translation). Images (eight-dword
/// descriptors) do not count: the title's CPU reads what compute passes leave in buffers
/// (counters, visibility lists, indirect arguments), not in textures. A program that stores to
/// title memory by address alone declares nothing and is not seen.
#[cfg(target_os = "macos")]
fn writes_buffers_container(bytes: &[u8]) -> bool {
    use victory_shader::native::{ResourceType, RootType};
    use victory_shader::{Container, FourCC};
    let Ok(c) = Container::parse(bytes) else { return false };
    c.part(FourCC::DXIL).or(c.part(FourCC::ACCC))
        .and_then(|part| {
            if part.data.starts_with(b"FSPX") {
                victory_shader::native::fspx_program_declared(part.data).ok().map(|p| vec![p])
            } else {
                victory_shader::native_programs(part.data).ok()
            }
        })
        .is_some_and(|programs| {
            programs.iter().flat_map(|p| &p.used).any(|u| {
                u.kind == ResourceType::Uav && (u.dwords == 4 || u.root == RootType::Descriptor)
            })
        })
}

/// The list of first binds ([`crate::prewarm::FirstBinds`]), read from the cache folder on first use.
#[cfg(target_os = "macos")]
fn with_first_binds<R>(f: impl FnOnce(&mut crate::prewarm::FirstBinds) -> R) -> R {
    static LIST: Mutex<Option<crate::prewarm::FirstBinds>> = Mutex::new(None);
    let mut list = LIST.lock().unwrap_or_else(|e| e.into_inner());
    f(list.get_or_insert_with(|| {
        let text = crate::shader_cache::first_binds_file().and_then(|p| std::fs::read_to_string(p).ok());
        crate::prewarm::FirstBinds::parse(text.as_deref().unwrap_or(""))
    }))
}

impl Shader {
    fn new(stage: &'static str, bytes: &[u8]) -> Shader {
        Shader::with_hash(stage, bytes, &blake3::hash(bytes))
    }

    /// [`Shader::new`] with the container's hash already made (`blake3::hash(bytes)`).
    fn with_hash(stage: &'static str, bytes: &[u8], full: &blake3::Hash) -> Shader {
        Shader {
            stage,
            hash: full.to_hex()[..16].to_owned(),
            size: bytes.len(),
            #[cfg(target_os = "macos")]
            builder: stage == "compute" && is_builder_container(bytes),
            #[cfg(target_os = "macos")]
            buffer_writes: stage == "compute" && writes_buffers_container(bytes),
            #[cfg(any(windows, test, target_os = "macos"))]
            container: Mutex::new(bytes.to_vec()),
            #[cfg(windows)]
            translated: OnceLock::new(),
            #[cfg(target_os = "macos")]
            native: std::sync::OnceLock::new(),
            #[cfg(target_os = "macos")]
            rect: std::sync::OnceLock::new(),
            #[cfg(target_os = "macos")]
            threads: std::sync::OnceLock::new(),
            #[cfg(target_os = "macos")]
            at: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(target_os = "macos")]
            waited: std::sync::atomic::AtomicBool::new(false),
            #[cfg(target_os = "macos")]
            disk: std::sync::OnceLock::new(),
        }
    }

    /// Whether this is a compute program that writes buffers ([`writes_buffers_container`]).
    #[cfg(target_os = "macos")]
    pub(crate) fn writes_buffers(&self) -> bool {
        self.buffer_writes
    }

    /// Whether a frame waited for this shader's translation before; marks it waited for.
    #[cfg(target_os = "macos")]
    pub(crate) fn waited_once(&self) -> bool {
        self.waited.swap(true, std::sync::atomic::Ordering::Relaxed)
    }

    /// The translation for the native host, made on first use; the reason if there is none.
    #[cfg(target_os = "macos")]
    pub(crate) fn native(&self) -> Result<&Arc<victory_shader::emit::HostShader>, &str> {
        self.native
            .get_or_init(|| {
                let mut container = self.container.lock().unwrap_or_else(|e| e.into_inner());
                // Prewarmed to disk with its container let go ([`Self::prewarm_to_disk`]): read
                // back; made again from title memory if the entry went.
                if container.is_empty()
                    && let Some(path) = self.disk.get()
                {
                    drop(container);
                    return match crate::native::shaders::read_entry(path) {
                        Some(made) => made.map(Arc::new),
                        None => self.container_again().and_then(|c| crate::native::shaders::translate(&c)).map(Arc::new),
                    };
                }
                // For `victory translate --cache`, once the translator has changed.
                crate::native::shaders::keep(&container);
                let made = crate::native::shaders::translate(&container).map(Arc::new);
                if (made.is_err() || std::env::var_os("VICTORY_DUMP_ALL_SHADERS").is_some())
                    && let Some(dir) = std::env::var_os("VICTORY_DUMP_REFUSED")
                {
                    let _ = std::fs::write(std::path::Path::new(&dir).join(format!("{}_{}.bin", self.stage, self.hash)), &*container);
                }
                // A vertex shader keeps its container: a rectangle-list draw translates it again
                // (from the kept file under `VICTORY_PREWARM_TO_DISK`).
                if !matches!(self.stage, "vertex" | "mesh" | "pixel") {
                    *container = Vec::new();
                } else if prewarm_to_disk_on() {
                    self.let_go_if_kept(&mut container, crate::prewarm::kept_dir().as_deref());
                }
                made
            })
            .as_ref()
            .map_err(String::as_str)
    }
}

/// A mesh program linked to its pixel program for the native host ([`Shader::native_linked`]).
#[cfg(target_os = "macos")]
#[derive(Clone)]
pub(crate) struct Linked {
    /// The mesh program: one translation, or the passes it is drawn in to fit Metal's limit.
    pub passes: Vec<Arc<victory_shader::emit::HostShader>>,
    pub pixel: Option<Arc<victory_shader::emit::HostShader>>,
    pub fit: victory_shader::emit::Fitted,
}

/// What a linked translation is kept by: the content of the mesh and of the pixel container.
#[cfg(target_os = "macos")]
type LinkKey = ([u8; 32], Option<[u8; 32]>);

#[cfg(target_os = "macos")]
pub(crate) fn link_key(mesh: &[u8], pixel: Option<&[u8]>) -> LinkKey {
    (*blake3::hash(mesh).as_bytes(), pixel.map(|p| *blake3::hash(p).as_bytes()))
}

/// The mesh and pixel containers linked, the mesh program made to fit Metal's limit if `fit`.
#[cfg(target_os = "macos")]
pub(crate) fn link(mesh: &[u8], pixel: Option<&[u8]>, fit: bool) -> Result<Linked, String> {
    use victory_shader::emit;
    let options = crate::native::shaders::options();
    let made = if fit {
        emit::translate_fitted(mesh, pixel, options)
    } else {
        emit::translate_linked(mesh, pixel, options)
            .map(|(mesh, pixel)| emit::FittedMesh { passes: vec![mesh], pixel, fit: emit::Fitted::AsLinked })
    };
    made.map(|m| Linked {
        passes: m.passes.into_iter().map(Arc::new).collect(),
        pixel: m.pixel.map(Arc::new),
        fit: m.fit,
    })
    .map_err(|e| e.to_string())
}

#[cfg(target_os = "macos")]
impl Shader {
    /// Link before conversion, with the native page-table layout and wave32 host options, and
    /// make the mesh program fit Metal's mesh output limit (`translate_fitted`; with
    /// `VICTORY_MESH_FIT=0` it is left as linked). Kept by the content of both containers: the
    /// outputs a mesh program keeps, their order and its passes depend on the pixel program it
    /// is linked to, so one mesh program has a translation per pixel partner.
    pub(crate) fn native_linked(&self, pixel: Option<&Shader>) -> Result<Linked, String> {
        static CACHE: std::sync::OnceLock<Mutex<HashMap<LinkKey, Result<Linked, String>>>> = std::sync::OnceLock::new();
        let mesh = self.container_again()?;
        let ps = pixel.map(Shader::container_again).transpose()?;
        let key = link_key(&mesh, ps.as_deref());
        let mut cache = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
        cache.entry(key).or_insert_with(|| {
            let linked = link(&mesh, ps.as_deref(), crate::native::shaders::mesh_fit())?;
            use victory_shader::emit::Fitted;
            match linked.fit {
                Fitted::AsLinked => {}
                Fitted::Reordered { from, bytes } => tracing::info!(
                    mesh = %self.hash, pixel = pixel.map_or("-", |p| &p.hash), from, bytes,
                    "mesh outputs over Metal's limit: declared in a tighter order"
                ),
                Fitted::Split { from, excluded, bytes } => tracing::info!(
                    mesh = %self.hash, pixel = pixel.map_or("-", |p| &p.hash), from, bytes, excluded, passes = linked.passes.len(),
                    "mesh outputs over Metal's limit: reordered and drawn in passes"
                ),
                Fitted::TooLarge { from, bytes } => tracing::warn!(
                    mesh = %self.hash, pixel = pixel.map_or("-", |p| &p.hash), from, bytes,
                    "mesh outputs over Metal's limit: too large even for passes"
                ),
            }
            Ok(linked)
        }).clone()
    }

    /// Whether the translation for the native host is made (or refused) already, held or left in
    /// the disk cache by the prewarm ([`Self::prewarm_to_disk`]).
    pub(crate) fn native_ready(&self) -> bool {
        self.native.get().is_some() || self.disk.get().is_some()
    }

    /// `VICTORY_PREWARM_TO_DISK=1`: the prewarm's work on this shader without holding its
    /// translation: found in the disk cache, or made, written there and let go. Most prewarmed
    /// shaders are never bound (about 3,900 of 16,000 in 15 min of the world, whose DXIL the
    /// prewarm held for good: 570-730 MB); [`Self::native`] reads one back at its first bind
    /// (~1 ms) and [`Self::native_ready`] counts it ready meanwhile, so no frame waits for it. A
    /// compute shader lets its container go as [`Self::native`] does. False when there is nothing
    /// to write to (no disk cache, the entry not written, the container gone already): the caller
    /// translates as before.
    pub(crate) fn prewarm_to_disk(&self) -> bool {
        if self.native_ready() {
            return true;
        }
        let mut container = self.container.lock().unwrap_or_else(|e| e.into_inner());
        if self.native_ready() {
            return true;
        }
        if container.is_empty() {
            return false;
        }
        let Some(path) = crate::native::shaders::entry_path(&container) else {
            return false;
        };
        // For `victory translate --cache`, as `native` does.
        crate::native::shaders::keep(&container);
        if !path.is_file() {
            let _ = crate::native::shaders::translate(&container);
        }
        if !path.is_file() {
            return false;
        }
        let _ = self.disk.set(path);
        if !matches!(self.stage, "vertex" | "mesh" | "pixel") {
            *container = Vec::new();
        } else {
            self.let_go_if_kept(&mut container, crate::prewarm::kept_dir().as_deref());
        }
        true
    }

    /// Lets go of `container` (this shader's, a graphics one) if the folder of kept containers
    /// `kept` gives it back, read and hashed, as [`Self::container_from`] will: a file of the right
    /// size may be damaged or unreadable, and [`crate::prewarm::keep`] leaves a file there as it is.
    #[cfg(target_os = "macos")]
    fn let_go_if_kept(&self, container: &mut Vec<u8>, kept: Option<&std::path::Path>) {
        if kept.is_some_and(|d| crate::prewarm::read_kept(&d.join(&self.hash)).is_some_and(|b| b == *container)) {
            *container = Vec::new();
        }
    }

    /// Whether the rectangle-list translation is made (or refused) already.
    pub(crate) fn rect_ready(&self) -> bool {
        self.rect.get().is_some()
    }

    /// Whether the thread-count dispatch translation is made (or refused) already.
    pub(crate) fn threads_ready(&self) -> bool {
        self.threads.get().is_some()
    }

    /// The translation for dispatches of thread counts (`Options::thread_counts`), made on first use.
    pub(crate) fn native_threads_shader(&self) -> Result<Arc<victory_shader::emit::HostShader>, String> {
        self.threads
            .get_or_init(|| {
                self.native()?;
                crate::native::shaders::translate_threads(&self.container_again()?).map(Arc::new)
            })
            .clone()
    }

    /// The container: held (vertex and pixel shaders), else read again from the folder of kept
    /// ones or from where the title held it (a compute shader's is let go once translated, a
    /// graphics one's under `VICTORY_PREWARM_TO_DISK`).
    fn container_again(&self) -> Result<Vec<u8>, String> {
        self.container_from(crate::prewarm::kept_dir().as_deref())
    }

    /// [`Self::container_again`], with the folder of kept containers `kept`.
    fn container_from(&self, kept: Option<&std::path::Path>) -> Result<Vec<u8>, String> {
        let held = self.container.lock().unwrap_or_else(|e| e.into_inner());
        if !held.is_empty() {
            return Ok(held.clone());
        }
        drop(held);
        if let Some(container) = kept.and_then(|d| crate::prewarm::read_kept(&d.join(&self.hash))) {
            return Ok(container);
        }
        let mut container = vec![0; self.size];
        let at = self.at.load(std::sync::atomic::Ordering::Relaxed);
        if at == 0 || !crate::queue::read_bytes(at, &mut container) {
            return Err("its container is no longer in title memory".into());
        }
        if blake3::hash(&container).to_hex()[..16] != *self.hash {
            return Err("its container changed since the pipeline was made".into());
        }
        Ok(container)
    }

    /// A pixel shader's translation for integer colour targets (`Options::integer_targets`);
    /// not kept here (the disk cache and the pipeline caches keep it). Made from the kept
    /// container, so it does not need the title to hold the container still (pixel containers
    /// cost ~110 MB of host memory).
    pub(crate) fn translate_targets(&self, integer: u8) -> Result<Arc<victory_shader::emit::HostShader>, String> {
        crate::native::shaders::translate_targets(&self.container_again()?, integer).map(Arc::new)
    }

    /// Whether [`Self::translate_targets`] would find its translation on disk.
    pub(crate) fn targets_cached(&self, integer: u8) -> bool {
        self.container_again().is_ok_and(|c| crate::native::shaders::targets_cached(&c, integer))
    }

    /// Whether [`Self::translate_extra`] would find its translation on disk.
    pub(crate) fn extra_cached(&self, rect: bool, extra: u32, copy: [u8; 32], reads: Option<(u32, u64)>) -> bool {
        // Without a container there is no translation to wait for: [`Self::translate_extra`] says so,
        // instead of a thread put off at every draw.
        self.container_again().map_or(true, |c| crate::native::shaders::extra_cached(&c, rect, extra, copy, reads))
    }

    /// A translation that also writes the `TEXCOORD` parameters in `extra` (not cached).
    pub(crate) fn translate_extra(&self, rect: bool, extra: u32, copy: [u8; 32], reads: Option<(u32, u64)>) -> Result<Arc<victory_shader::emit::HostShader>, String> {
        crate::native::shaders::translate_extra(&self.container_again()?, rect, extra, copy, reads).map(Arc::new)
    }

    /// The translation for rectangle-list draws, made on first use.
    pub(crate) fn native_rect(&self) -> Result<&Arc<victory_shader::emit::HostShader>, &str> {
        self.rect
            .get_or_init(|| {
                crate::native::shaders::translate_rect(&self.container_again()?).map(Arc::new)
            })
            .as_ref()
            .map_err(String::as_str)
    }
}

/// A translated shader and the console resources its code reads.
#[cfg(windows)]
pub(crate) struct Translated {
    pub(crate) host: victory_shader::emit::HostShader,
    pub(crate) used: Vec<victory_shader::UsedResource>,
}

#[cfg(windows)]
impl Shader {
    /// The translation, made on first use (or taken from the cache); a
    /// shader that does not translate is logged once.
    pub(crate) fn translated(&self) -> Option<&Translated> {
        self.translated
            .get_or_init(|| {
                let (started, cpu) = (std::time::Instant::now(), thread_cpu());
                let (done, cached) = {
                    let mut container = self.container.lock().unwrap_or_else(|e| e.into_inner());
                    let done = translate(&container);
                    // After the translation, not before: if it panics, the
                    // bytes are still there for the next try.
                    *container = Vec::new();
                    done
                };
                let ms = started.elapsed().as_millis() as u64;
                let (user_ms, kernel_ms) = thread_cpu_since(cpu);
                match &done {
                    Ok(t) => tracing::info!(
                        stage = self.stage,
                        hash = %self.hash,
                        user_data = t.host.user_data.len(),
                        samplers = t.host.samplers.len(),
                        cached,
                        ms,
                        user_ms,
                        kernel_ms,
                        "shader translated"
                    ),
                    Err(e) => tracing::warn!(
                        stage = self.stage,
                        hash = %self.hash,
                        error = %e,
                        cached,
                        ms,
                        user_ms,
                        kernel_ms,
                        "shader does not translate; its pipelines' draws are dropped"
                    ),
                }
                done.ok()
            })
            .as_ref()
    }
}

/// This thread's processor time so far, user and kernel, in 100 ns units.
#[cfg(windows)]
fn thread_cpu() -> (u64, u64) {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let mut t = [FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; 4];
    let [created, exited, kernel, user] = &mut t;
    // SAFETY: four times of our own thread into our own variables.
    unsafe { GetThreadTimes(GetCurrentThread(), created, exited, kernel, user) };
    let v = |f: &FILETIME| u64::from(f.dwHighDateTime) << 32 | u64::from(f.dwLowDateTime);
    (v(user), v(kernel))
}

/// This thread's processor time since `then` ([`thread_cpu`]): user and
/// kernel milliseconds. Against the wall time, it tells work from waiting
/// (for a processor, a lock, the disk).
#[cfg(windows)]
fn thread_cpu_since(then: (u64, u64)) -> (u64, u64) {
    let now = thread_cpu();
    ((now.0 - then.0) / 10_000, (now.1 - then.1) / 10_000)
}

/// The translation, and whether it came from the cache.
#[cfg(windows)]
fn translate(container: &[u8]) -> (Result<Translated, String>, bool) {
    let (host, cached) = crate::shader_cache::host_shader(container);
    (host.and_then(|host| with_resources(container, host)), cached)
}

#[cfg(windows)]
fn with_resources(
    container: &[u8],
    host: victory_shader::emit::HostShader,
) -> Result<Translated, String> {
    use victory_shader::{Container, FourCC, HwStage};
    let c = Container::parse(container).map_err(|e| e.to_string())?;
    let used = match c.part(FourCC::DXIL).or(c.part(FourCC::ACCC)) {
        Some(part) => victory_shader::native_programs(part.data)
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|p| {
                matches!(
                    p.stage,
                    HwStage::Vs | HwStage::Ps | HwStage::Ms | HwStage::Cs
                )
            })
            .map(|p| p.used)
            .unwrap_or_default(),
        None => Vec::new(),
    };
    Ok(Translated { host, used })
}

#[repr(C)]
struct Pipeline {
    object: Object,
    packet: [u32; 8],
    /// Each used stage's container.
    shaders: Vec<Arc<Shader>>,
    #[cfg(target_os = "macos")]
    builder: bool,
    /// Whether a list has bound it yet (its shaders are logged then).
    bound: std::sync::atomic::AtomicBool,
    /// What its host pipeline is made from, and the host pipeline once made
    /// (by a worker: the title may release the pipeline meanwhile).
    #[cfg(windows)]
    host: Arc<make::Pending>,
    /// Its graphics state, for the native host (streams only).
    #[cfg(target_os = "macos")]
    graphics: Option<Box<crate::native::state::Graphics>>,
}
const _: () = assert!(offset_of!(Pipeline, packet) == 0x10);

/// Whether this pipeline is one of the title's ray-tracing structure builder stages.
#[cfg(target_os = "macos")]
pub(crate) fn is_builder(this: This) -> bool {
    !this.is_null() && pipeline(this).builder
}

/// A title pipeline's stages (name, shader) and graphics state, for the native host.
#[cfg(target_os = "macos")]
pub(crate) fn native_stages(
    this: This,
) -> Option<(Vec<(&'static str, Arc<Shader>)>, Option<crate::native::state::Graphics>)> {
    if this.is_null() {
        return None;
    }
    let p = pipeline(this);
    let stages = p.shaders.iter().map(|s| (s.stage, s.clone())).collect();
    Some((stages, p.graphics.as_deref().cloned()))
}

/// Stage names, in description order.
const GRAPHICS_STAGES: [&str; 5] = ["vertex", "pixel", "domain", "hull", "geometry"];

fn pipeline<'a>(this: This) -> &'a Pipeline {
    // SAFETY: the title passes one of our pipelines.
    unsafe { &*this.cast::<Pipeline>() }
}

/// List method: logs each pipeline's shaders the first time a list binds
/// it, so a run lists the shaders its frames need first.
pub(crate) fn bound(this: This) {
    if this.is_null() {
        return;
    }
    let p = pipeline(this);
    #[cfg(target_os = "macos")]
    if std::env::var_os("VICTORY_TRACE_BIND").is_some() {
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
        static BINDS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
        let n = BINDS[usize::from(p.graphics.is_some())].fetch_add(1, Relaxed) + 1;
        if n.is_power_of_two() {
            tracing::info!(with_state = p.graphics.is_some(), binds = n, "pipeline binds so far");
        }
    }
    if p.bound.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let frame = crate::frame::current();
    #[cfg(target_os = "macos")]
    if std::env::var_os("VICTORY_TRACE_BIND").is_some() {
        tracing::info!(pipeline = ?this, frame, with_state = p.graphics.is_some(), shaders = p.shaders.len(), "bound for the first time");
    }
    for shader in &p.shaders {
        tracing::info!(pipeline = ?this, frame, stage = shader.stage, size = shader.size, hash = %shader.hash, "first bind");
    }
    // For the next run's prewarm: these first.
    #[cfg(target_os = "macos")]
    if let Some(path) = crate::shader_cache::first_binds_file() {
        let due = with_first_binds(|l| {
            for shader in &p.shaders {
                l.add(&shader.hash);
            }
            l.due()
        });
        if let Some(text) = due {
            crate::prewarm::write(path, &text);
        }
    }
}

/// The host pipeline of a title pipeline; `None` if one of its shaders does
/// not translate, the host refuses it, or it is still being made (its first
/// use starts that, see [`make`]).
#[cfg(windows)]
pub(crate) fn host_pipeline<'a>(this: This) -> Option<&'a host::HostPipeline> {
    if this.is_null() {
        return None;
    }
    make::ready(&pipeline(this).host)
}

/// Host pipelines queued and not made yet.
#[cfg(windows)]
pub(crate) fn making() -> u64 {
    make::waiting()
}

/// Draws and dispatches dropped since the last [`take_drops`], by reason
/// (diagnostics).
#[cfg(all(windows, feature = "diagnostics"))]
static DROPS: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);

/// Shader hashes as printed in the pipeline diagnostics.
/// The `VICTORY_SKIP_PIPELINES` list: lower-case 16-digit shader hashes, others warned about and
/// left out (the D3D12 path and the native host read it alike).
#[cfg(any(target_os = "macos", all(windows, feature = "diagnostics")))]
pub(crate) fn parse_skip_hashes(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|hash| !hash.is_empty())
        .filter_map(|hash| {
            if hash.len() == 16 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                Some(hash.to_ascii_lowercase())
            } else {
                tracing::warn!(
                    hash,
                    "VICTORY_SKIP_PIPELINES expects 16-digit shader hashes"
                );
                None
            }
        })
        .collect()
}

#[cfg(all(windows, feature = "diagnostics"))]
fn skipped_shader(p: &Pipeline) -> Option<&str> {
    static HASHES: OnceLock<Vec<String>> = OnceLock::new();
    let hashes = HASHES.get_or_init(|| {
        let value = std::env::var("VICTORY_SKIP_PIPELINES").unwrap_or_default();
        parse_skip_hashes(&value)
    });
    if hashes.is_empty() {
        return None;
    }
    p.shaders
        .iter()
        .find(|shader| hashes.contains(&shader.hash))
        .map(|shader| shader.hash.as_str())
}

#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn is_skipped(this: This) -> bool {
    !this.is_null() && skipped_shader(pipeline(this)).is_some()
}

/// The shaders of `this`, as host pipelines are named (diagnostics).
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn shaders_of(this: This) -> String {
    if this.is_null() {
        return "no pipeline".into();
    }
    format!("{:?}", pipeline(this).shaders)
}

/// Counts a draw or dispatch of `this` intentionally skipped or dropped
/// for want of a host pipeline (diagnostics).
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn note_drop(this: This) {
    let why = if this.is_null() {
        Some("no pipeline set".to_owned())
    } else {
        let p = pipeline(this);
        skipped_shader(p)
            .map(|hash| format!("skipped shader {hash}"))
            .or_else(|| make::missing(&p.host))
    };
    if let Some(why) = why {
        note_why(why);
    }
}

/// Counts a draw or dispatch dropped for `why` (diagnostics).
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn note_why(why: String) {
    let mut drops = DROPS.lock().unwrap_or_else(|e| e.into_inner());
    *drops
        .get_or_insert_with(HashMap::new)
        .entry(why)
        .or_default() += 1;
}

/// The drops counted since the last call, most first (diagnostics).
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn take_drops() -> Vec<(String, u64)> {
    let drops = DROPS.lock().unwrap_or_else(|e| e.into_inner()).take();
    let mut drops: Vec<(String, u64)> = drops.into_iter().flatten().collect();
    // Frame reports only show the first 40 reasons. Keep ties ordered so
    // a HashMap iteration order change cannot change which reasons appear.
    drops.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    drops
}

/// The stage's container, if it has one.
fn copy(stage: &'static str, code: &Bytecode) -> Option<Arc<Shader>> {
    // SAFETY: the title passes `size` bytes of shader code.
    let shader = code_of(code).map(|bytes| shader(stage, unsafe { &*bytes }))?;
    #[cfg(target_os = "macos")]
    shader.at.store(code.code as usize, std::sync::atomic::Ordering::Relaxed);
    Some(shader)
}

/// The compute stage's shared [`Shader`] on title compute pipeline `this`, if any.
#[cfg(target_os = "macos")]
pub(crate) fn compute_shader(this: This) -> Option<Arc<Shader>> {
    if this.is_null() {
        return None;
    }
    let [shader] = &pipeline(this).shaders[..] else {
        return None;
    };
    Some(shader.clone())
}

/// Compute pipeline `this`'s shader hash (as logged) and its translation for dispatches of thread
/// counts (`Options::thread_counts`), made at the first one. The first translation let the
/// container go, so it is read again where the title held it, and used only if it still hashes
/// to the shader; if it is gone or changed, there is no translation.
// shortcut: a container the host put together (a compute pipeline of pieces, 0x218) has none;
// keep the pieces' addresses if one is ever dispatched with thread counts.
#[cfg(target_os = "macos")]
pub(crate) fn native_threads(this: This) -> (String, Result<Arc<victory_shader::emit::HostShader>, String>) {
    if this.is_null() {
        return (String::new(), Err("no pipeline".into()));
    }
    let Some(shader) = compute_shader(this) else {
        return (String::new(), Err("not a compute pipeline".into()));
    };
    let made = shader.native_threads_shader();
    (shader.hash.clone(), made)
}

/// The bytes a stage's bytecode names, if any.
fn code_of(code: &Bytecode) -> Option<*const [u8]> {
    (!code.code.is_null() && code.size != 0)
        .then(|| std::ptr::slice_from_raw_parts(code.code, code.size))
}

fn hand_out(
    shaders: Vec<Arc<Shader>>,
    #[cfg(windows)] graphics: Option<Box<host::GraphicsState>>,
    #[cfg(target_os = "macos")] graphics: Option<Box<crate::native::state::Graphics>>,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    tracing::trace!(?shaders, "pipeline state");
    #[cfg(windows)]
    let host = Arc::new(make::Pending::new(shaders.clone(), graphics));
    #[cfg(windows)]
    make::early(&host);
    let pipeline = Box::new(Pipeline {
        object: Object::new(&FUNCTIONS),
        packet: [0; 8],
        #[cfg(windows)]
        host,
        #[cfg(target_os = "macos")]
        graphics,
        #[cfg(target_os = "macos")]
        builder: matches!(shaders.as_slice(), [shader] if shader.builder),
        shaders,
        bound: std::sync::atomic::AtomicBool::new(false),
    });
    object::hand_out(PIPELINE, pipeline, iid, &PIPELINE_IIDS, out)
}

/// A new pipeline with `base`'s shaders and `graphics` (device method 0x1b8, see
/// `native::console_state`).
#[cfg(target_os = "macos")]
pub(crate) fn derive(
    base: This,
    graphics: impl FnOnce(Option<&crate::native::state::Graphics>) -> crate::native::state::Graphics,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    if base.is_null() {
        return E_INVALIDARG;
    }
    let from = pipeline(base);
    let shaders = from.shaders.clone();
    let graphics = graphics(from.graphics.as_deref());
    hand_out(shaders, Some(Box::new(graphics)), iid, out)
}

/// Device method.
pub(crate) extern "system" fn create_graphics(
    _: This,
    desc: *const GraphicsHead,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    let stages = GRAPHICS_STAGES.iter().zip(&desc.stages);
    let shaders = stages.filter_map(|(s, c)| copy(s, c)).collect();
    hand_out(
        shaders,
        #[cfg(windows)]
        None,
        #[cfg(target_os = "macos")]
        None,
        iid,
        out,
    )
}

/// Device method.
pub(crate) extern "system" fn create_compute(
    _: This,
    desc: *const ComputeHead,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    hand_out(
        copy("compute", &desc.stage).into_iter().collect(),
        #[cfg(windows)]
        None,
        #[cfg(target_os = "macos")]
        None,
        iid,
        out,
    )
}

/// Whether the console pipeline methods (0x1b8, 0x1c8, 0x218) are answered. They take hardware
/// code without stage descriptions, so the native host has to guess graphics stages (a mesh
/// producer is read as a vertex shader and refused). `VICTORY_CONSOLE_PIPELINES=0` answers
/// `E_NOTIMPL` instead, as the D3D12 host does: the title then falls back to stream pipelines
/// (0x2b0), whose containers describe every stage.
pub(crate) fn console_pipelines() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_CONSOLE_PIPELINES").is_none_or(|v| v != "0"))
}

/// Device methods 0x1c8 and 0x218: a pipeline state from a console description whose layout is
/// not known yet (`(desc, iid, out)`, the pipeline state's IID; title+0x2477578 and +0x24800d5).
/// With graphics inference enabled on macOS, read the shader pieces of the first slot.
/// shortcut: outside the inferred path, the pipeline has no shaders until the description is decoded.
pub(crate) extern "system" fn create_unread_1c8(
    _: This,
    desc: *const u8,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    if !console_pipelines() {
        return object::E_NOTIMPL;
    }
    // `VICTORY_GUESS_GRAPHICS=1`: a pipeline from the pieces of the first slot, with the
    // inferred state of `victory_shader::emit::graphics` and `native::state::Graphics::guessed`.
    #[cfg(target_os = "macos")]
    if !desc.is_null() && std::env::var_os("VICTORY_GUESS_GRAPHICS").is_some() {
        // SAFETY: the title passes a description of this layout.
        match unsafe { graphics_containers(desc.add(8)) } {
            Ok(stages) => {
                // Pair 0 of the slot is its register image (pointer, size).
                // SAFETY: the title passes a description of this layout, and the image's bytes.
                let image: Vec<u32> = unsafe {
                    let (ptr, size) = (desc.add(8).cast::<usize>().read_unaligned(), desc.add(16).cast::<usize>().read_unaligned());
                    if ptr == 0 || size > 0x1000 {
                        Vec::new()
                    } else {
                        let bytes = std::slice::from_raw_parts(ptr as *const u8, size);
                        if let Some(dir) = std::env::var_os("VICTORY_DUMP_DESC_DIR") {
                            let names: Vec<&str> = stages.iter().map(|s| &s.hash[..8]).collect();
                            let _ = std::fs::write(std::path::Path::new(&dir).join(format!("regs_{}_{ptr:x}.bin", names.join("_"))), bytes);
                        }
                        bytes.as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes(*w)).collect()
                    }
                };
                return hand_out(
                    stages,
                    Some(Box::new(crate::native::state::Graphics::guess_from(&image))),
                    iid,
                    out,
                );
            }
            Err(reason) => {
                static SHOWN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
                if SHOWN.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 12 {
                    // SAFETY: a debugging read of the title's description.
                    let words: Vec<String> = (1..17).map(|i| format!("{:x}", unsafe { desc.cast::<u64>().add(i).read_unaligned() })).collect();
                    tracing::info!(?words, reason, "a graphics description whose shader pieces could not be inferred");
                }
            }
        }
    }
    create_unread_at(0x1c8, desc, iid, out)
}

/// A guessed graphics piece: stage (1 for pixel), hashes of its code and metadata, and the pixel
/// input enables and user SGPR count it was guessed with (pixel only).
#[cfg(target_os = "macos")]
type GuessKey = (u8, [u8; 32], [u8; 32], Option<u32>, Option<u8>);

/// Guessed graphics pieces already made into shaders, `None` for a piece that is no program.
/// The title makes ~25,000 graphics pipelines at boot (device method 0x1c8) from far fewer
/// programs, and guessing a piece's container (`emit::graphics::container_with_inputs`: decoding
/// it and inferring its signatures) cost ~6 ms under Rosetta each time, twice a pipeline: ~150 s
/// across the title's threads, most of the boot's black screen once compute creation was fixed.
/// The guess depends on those inputs alone.
#[cfg(target_os = "macos")]
static GUESSED: Mutex<Option<HashMap<GuessKey, Option<Arc<Shader>>>>> = Mutex::new(None);

/// A guessed piece's file in the shader cache's build folder (`shader_cache::guessed_dir`):
/// `guessed/<2 hex>/<hash of the key>`, the container, or empty for a piece that is no program.
#[cfg(target_os = "macos")]
struct GuessFile(std::path::PathBuf);

/// Where guessed graphics containers are kept: `guessed/` in the shader cache's build folder
/// (`use_guessed_dir`), so a changed translator starts afresh. Unset: no disk copies.
#[cfg(target_os = "macos")]
static GUESSED_DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// Keeps guessed graphics containers in `dir` across runs (the native host sets it to the
/// shader cache's build folder; set here, not in `shader_cache`, whose source is part of the
/// cache's key).
#[cfg(target_os = "macos")]
pub fn use_guessed_dir(dir: std::path::PathBuf) {
    let _ = GUESSED_DIR.set(dir);
}

/// The name of a guessed piece's files: its guess (`guessed/`) and its raw pieces (`pieces/`).
#[cfg(target_os = "macos")]
fn guess_hex(key: &GuessKey) -> String {
    let mut h = blake3::Hasher::new();
    h.update(b"guessed graphics piece v1");
    h.update(&[key.0]).update(&key.1).update(&key.2);
    h.update(&key.3.map_or([0xff; 5], |v| { let mut b = [1u8; 5]; b[1..].copy_from_slice(&v.to_le_bytes()); b }));
    h.update(&key.4.map_or([0xff, 0], |v| [1, v]));
    h.finalize().to_hex()[..32].to_owned()
}

#[cfg(target_os = "macos")]
fn guessed_on_disk(key: &GuessKey) -> Option<GuessFile> {
    let dir = GUESSED_DIR.get()?;
    let hex = guess_hex(key);
    Some(GuessFile(dir.join(&hex[..2]).join(&hex)))
}

/// Writes `bytes` to `path` through a temporary name (creating its folder); failures are left.
#[cfg(target_os = "macos")]
fn write_through_tmp(path: &std::path::Path, bytes: &[u8]) {
    let Some(dir) = path.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    if std::fs::write(&tmp, bytes).is_ok() && std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// The raw graphics pieces the title handed over, kept for the warm-up (`victory translate
/// --cache`, which can run natively on arm64) to guess them again once the translator changed:
/// `pieces/<2 hex>/<hash>` beside the kept containers. Title data, so not per build.
#[cfg(target_os = "macos")]
fn pieces_dir() -> Option<std::path::PathBuf> {
    Some(crate::shader_cache::first_binds_file()?.parent()?.join("pieces"))
}

#[cfg(target_os = "macos")]
const PIECE_MAGIC: &[u8; 4] = b"VGP1";

/// Keeps a raw graphics piece for the warm-up, as a run does at its first guess: `ps` for a
/// pixel piece, `ps_input` and `user_sgprs` (pixel only) as the guess takes them.
#[cfg(target_os = "macos")]
pub fn keep_graphics_piece(ps: bool, code: &[u8], meta: &[u8], ps_input: Option<u32>, user_sgprs: Option<u8>) {
    let (ps_input, user_sgprs) = (ps_input.filter(|_| ps), user_sgprs.filter(|_| ps));
    let key: GuessKey = (u8::from(ps), *blake3::hash(code).as_bytes(), *blake3::hash(meta).as_bytes(), ps_input, user_sgprs);
    keep_piece(&guess_hex(&key), ps, code, meta, ps_input, user_sgprs);
}

/// Keeps a piece (`pieces_dir`) once; `ps_input` and `user_sgprs` as the key has them.
#[cfg(target_os = "macos")]
fn keep_piece(hex: &str, ps: bool, code: &[u8], meta: &[u8], ps_input: Option<u32>, user_sgprs: Option<u8>) {
    let Some(dir) = pieces_dir() else { return };
    let path = dir.join(&hex[..2]).join(hex);
    if path.exists() {
        return;
    }
    let mut b = PIECE_MAGIC.to_vec();
    b.push(u8::from(ps));
    b.push(u8::from(ps_input.is_some()));
    b.extend(ps_input.unwrap_or(0).to_le_bytes());
    b.push(u8::from(user_sgprs.is_some()));
    b.push(user_sgprs.unwrap_or(0));
    b.extend((code.len() as u32).to_le_bytes());
    b.extend(code);
    b.extend((meta.len() as u32).to_le_bytes());
    b.extend(meta);
    write_through_tmp(&path, &b);
}

/// The pieces runs kept (`keep_piece`), for the warm-up.
#[cfg(target_os = "macos")]
pub fn kept_pieces() -> Vec<std::path::PathBuf> {
    let Some(dir) = pieces_dir() else { return Vec::new() };
    let mut out = Vec::new();
    for shard in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        for f in std::fs::read_dir(shard.path()).into_iter().flatten().flatten() {
            let p = f.path();
            if p.extension().is_none() {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Guesses a kept piece into the guessed-container cache, as a run would (`graphics_containers`):
/// `Ok(Some(container))` for the warm-up to translate, `Ok(None)` for a piece that is no program,
/// `Err(())` for a file that does not read back.
#[cfg(target_os = "macos")]
pub fn warm_piece(file: &std::path::Path) -> Result<Option<Vec<u8>>, ()> {
    use victory_shader::HwStage;
    let b = std::fs::read(file).map_err(drop)?;
    let take = |at: &mut usize, n: usize| -> Result<&[u8], ()> {
        let r = b.get(*at..*at + n).ok_or(())?;
        *at += n;
        Ok(r)
    };
    let u32_at = |at: &mut usize| -> Result<u32, ()> { Ok(u32::from_le_bytes(take(at, 4)?.try_into().map_err(drop)?)) };
    let mut at = 0;
    if take(&mut at, 4)? != PIECE_MAGIC {
        return Err(());
    }
    let ps = take(&mut at, 1)?[0] != 0;
    let has_input = take(&mut at, 1)?[0] != 0;
    let input = u32_at(&mut at)?;
    let has_sgprs = take(&mut at, 1)?[0] != 0;
    let sgprs = take(&mut at, 1)?[0];
    let n = u32_at(&mut at)? as usize;
    let code = take(&mut at, n)?;
    let n = u32_at(&mut at)? as usize;
    let meta = take(&mut at, n)?;
    if at != b.len() {
        return Err(());
    }
    let (ps_input, user_sgprs) = (has_input.then_some(input), has_sgprs.then_some(sgprs));
    let key: GuessKey = (u8::from(ps), *blake3::hash(code).as_bytes(), *blake3::hash(meta).as_bytes(), ps_input, user_sgprs);
    let disk = guessed_on_disk(&key);
    if let Some(known) = disk.as_ref().and_then(GuessFile::read) {
        return Ok(known);
    }
    let stage = if ps { HwStage::Ps } else { HwStage::Vs };
    let guessed = victory_shader::emit::graphics::container_with_inputs(stage, code, meta, ps_input, user_sgprs);
    if let Some(d) = &disk {
        d.write(guessed.as_deref().ok());
    }
    Ok(guessed.ok())
}

#[cfg(target_os = "macos")]
impl GuessFile {
    /// What an earlier run kept: `Some(Some(container))`, `Some(None)` for no program.
    fn read(&self) -> Option<Option<Vec<u8>>> {
        let bytes = std::fs::read(&self.0).ok()?;
        Some((!bytes.is_empty()).then_some(bytes))
    }

    /// Keeps `container` (None: no program) through a temporary name; failures only cost the
    /// next run its guess.
    fn write(&self, container: Option<&[u8]>) {
        write_through_tmp(&self.0, container.unwrap_or_default());
    }
}

/// The vertex and pixel shader containers of the slot at `slot` of a graphics description (pairs
/// 4/5 and 2/3: code and metadata) as guessed pipelines have them. An empty stage list is a
/// slot without a vertex piece.
///
/// # Safety
/// `slot` points at a slot of eight (pointer, size) pairs.
#[cfg(target_os = "macos")]
unsafe fn graphics_containers(slot: *const u8) -> Result<Vec<Arc<Shader>>, &'static str> {
    use victory_shader::HwStage;
    let entry = |pair: usize| {
        // SAFETY: the caller supplies all eight pairs.
        unsafe {
            let ptr = slot.add(16 * pair).cast::<usize>().read_unaligned();
            let size = slot.add(16 * pair + 8).cast::<usize>().read_unaligned();
            (ptr, size)
        }
    };
    let piece = |pair: usize| -> Option<&[u8]> {
        let (ptr, size) = entry(pair);
        // SAFETY: as the caller says; the pieces are the title's, of the size it gives.
        unsafe {
            (ptr != 0 && size != 0 && size <= 1 << 22)
                .then(|| std::slice::from_raw_parts(ptr as *const u8, size))
        }
    };
    // The pixel program's input enables and user SGPR count, from the register image (pair 0).
    let ps_input = piece(0).and_then(victory_shader::emit::graphics::ps_input_ena);
    let ps_user_sgprs = piece(0).and_then(victory_shader::emit::graphics::ps_user_sgprs);
    let make = |stage: HwStage, name: &'static str, code: &[u8], meta: &[u8]| -> Result<Arc<Shader>, &'static str> {
        const NO_PROGRAM: &str = "a graphics piece whose shader could not be inferred";
        let t0 = std::time::Instant::now();
        let ps = stage == HwStage::Ps;
        let key: GuessKey = (
            u8::from(ps),
            *blake3::hash(code).as_bytes(),
            *blake3::hash(meta).as_bytes(),
            ps_input.filter(|_| ps),
            ps_user_sgprs.filter(|_| ps),
        );
        let timed = |r: Result<Arc<Shader>, &'static str>, guessed: bool| {
            if piece_timing::on() {
                use std::sync::atomic::Ordering::Relaxed;
                piece_timing::GFX_NS.fetch_add(t0.elapsed().as_nanos() as u64, Relaxed);
                piece_timing::GFX_GUESSES.fetch_add(u64::from(guessed), Relaxed);
                piece_timing::GFX_CALLS.fetch_add(1, Relaxed);
                piece_timing::report_gfx();
            }
            r
        };
        let known = GUESSED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&key).cloned());
        if let Some(known) = known {
            return timed(known.ok_or(NO_PROGRAM), false);
        }
        // Guessed outside the lock; two threads guessing the same piece keep the first. Earlier
        // runs' guesses are on disk (`guessed_on_disk`): ~14,000 distinct pieces at boot. The raw
        // piece is kept too, for a warm-up to guess it again after the translator changed.
        keep_piece(&guess_hex(&key), ps, code, meta, key.3, key.4);
        let on_disk = guessed_on_disk(&key);
        let container = match on_disk.as_ref().and_then(|d| d.read()) {
            Some(known) => known,
            None => {
                let guessed = victory_shader::emit::graphics::container_with_inputs(stage, code, meta, ps_input, ps_user_sgprs);
                if let Some(d) = &on_disk {
                    d.write(guessed.as_deref().ok());
                }
                guessed.map_err(|e| tracing::warn!(stage = name, error = %e, "a guessed graphics piece is no program")).ok()
            }
        };
        let made = container.map(|c| shader(name, &c));
        let kept = GUESSED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert_with(HashMap::new)
            .entry(key)
            .or_insert(made)
            .clone();
        timed(kept.ok_or(NO_PROGRAM), true)
    };
    // The vertex shader is pair 4/5, or pair 6/7 when that is empty (observed; the pairs vary).
    let (code, meta) = match (piece(4), piece(5)) {
        (Some(code), Some(meta)) => (code, meta),
        _ => match (piece(6), piece(7)) {
            (Some(code), Some(meta)) => (code, meta),
            // shortcut: no vertex producer means the slot is skipped, decode stage registers
            // before attempting a mesh pipeline here.
            _ if (4..8).all(|pair| entry(pair) == (0, 0)) => return Ok(Vec::new()),
            _ => return Err("missing or invalid vertex code or metadata"),
        },
    };
    let vs = make(HwStage::Vs, "vertex", code, meta)?;
    let mut shaders = vec![vs];
    match (piece(2), piece(3)) {
        (Some(code), Some(meta)) => shaders.push(make(HwStage::Ps, "pixel", code, meta)?),
        _ if entry(2) == (0, 0) && entry(3) == (0, 0) => {}
        _ => return Err("missing or invalid pixel code or metadata"),
    }
    Ok(shaders)
}

/// Device method 0x218: a compute pipeline. The description is a root signature pointer and one
/// 0x60-byte record, the pieces an `FSPX` part is made of (observed at run time, as the console
/// runtime takes them): pointer and size of the pipeline registers (kind 0, 0x1c bytes), of the
/// hash (kind 1, 0x14), of the GFX10 code (kind 6) and of the metadata (kind 7); more fields
/// follow that are not read. The root signature's blob goes into the part too
/// ([`victory_shader::native::FSPX_ROOT_SIGNATURE`]): it sizes the program's root constants.
pub(crate) extern "system" fn create_compute_pieces(
    _: This,
    desc: *const u8,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    if !console_pipelines() {
        return object::E_NOTIMPL;
    }
    if desc.is_null() {
        return E_INVALIDARG;
    }
    #[cfg(target_os = "macos")]
    {
        let t0 = std::time::Instant::now();
        // SAFETY: the title passes a description of this layout.
        let root = crate::root::blob_of(unsafe { desc.cast::<This>().read_unaligned() });
        // SAFETY: as above.
        let built = unsafe { compute_container(root.as_deref(), desc.add(8)) };
        if piece_timing::on() {
            use std::sync::atomic::Ordering::Relaxed;
            piece_timing::BUILD_NS.fetch_add(t0.elapsed().as_nanos() as u64, Relaxed);
            piece_timing::BYTES.fetch_add(built.as_ref().map_or(0, |c| c.len() as u64), Relaxed);
        }
        if let Some(container) = built {
            let s = shader("compute", &container);
            if piece_timing::on() {
                use std::sync::atomic::Ordering::Relaxed;
                piece_timing::TOTAL_NS.fetch_add(t0.elapsed().as_nanos() as u64, Relaxed);
                piece_timing::CALLS.fetch_add(1, Relaxed);
                piece_timing::report();
            }
            return hand_out(
                vec![s],
                #[cfg(windows)]
                None,
                None,
                iid,
                out,
            );
        }
    }
    create_unread_at(0x218, desc, iid, out)
}

/// A container with the `ACCC` part of the pieces at `record` (see [`create_compute_pieces`]),
/// and of the root signature blob `root` if there is one.
///
/// # Safety
/// `record` points at four (pointer, size) pairs.
#[cfg(target_os = "macos")]
unsafe fn compute_container(root: Option<&[u8]>, record: *const u8) -> Option<Vec<u8>> {
    const KINDS: [u32; 4] = [0, 1, 6, 7];
    let mut pieces: Vec<(u32, &[u8])> = Vec::with_capacity(KINDS.len() + 1);
    for (i, kind) in KINDS.into_iter().enumerate() {
        // SAFETY: as the caller says.
        let (ptr, size) = unsafe {
            (
                record.add(16 * i).cast::<usize>().read_unaligned(),
                record.add(16 * i + 8).cast::<usize>().read_unaligned(),
            )
        };
        if ptr == 0 || size == 0 || size > 1 << 22 {
            return None;
        }
        // SAFETY: the title's piece of `size` bytes.
        pieces.push((kind, unsafe {
            std::slice::from_raw_parts(ptr as *const u8, size)
        }));
    }
    pieces.extend(root.map(|r| (victory_shader::native::FSPX_ROOT_SIGNATURE, r)));
    let mut part = vec![0u8; 0x10 + 16 * pieces.len()];
    for (i, (kind, bytes)) in pieces.iter().enumerate() {
        let at = part.len().next_multiple_of(16);
        part.resize(at, 0);
        let entry: Vec<u8> = [*kind, at as u32, bytes.len() as u32, 0]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect();
        part[0x10 + 16 * i..0x20 + 16 * i].copy_from_slice(&entry);
        part.extend_from_slice(bytes);
    }
    let header: Vec<u8> = [u32::from_le_bytes(*b"FSPX"), 1, pieces.len() as u32, part.len() as u32]
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    part[..16].copy_from_slice(&header);
    Some(victory_shader::dxbc::build(&[(victory_shader::FourCC::ACCC, &part)]))
}

/// Debugging (`VICTORY_DUMP_DESC=1`): the first descriptions of each slot, with the bytes behind
/// every (pointer, length) pair in them, to stderr.
fn dump_description(slot: usize, desc: *const u8) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static COUNTS: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one_at_a_time = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let n = COUNTS[usize::from(slot == 0x218)].fetch_add(1, Ordering::Relaxed);
    if n >= 50 {
        return;
    }
    // SAFETY: a debugging read of the title's description and of what it points at.
    unsafe {
        let words: Vec<u64> = (0..192).map(|i| desc.cast::<u64>().add(i).read_unaligned()).collect();
        eprintln!("DESC {slot:#x} #{n}");
        for (i, w) in words.chunks(4).enumerate() {
            eprintln!("  +{:#05x} {:016x} {:016x} {:016x} {:016x}", i * 32, w[0], w[1], w[2], w[3]);
        }
        if std::env::var_os("VICTORY_DUMP_STATE").is_some() && n < 6 {
            // The block of host pointers at the end of each stage slot: what each points at.
            for w in [0x110usize, 0x118, 0x128, 0x130] {
                let p = words[(8 + w) / 8];
                let q = p & 0xffff_ffff;
                for (tag, p) in [("full", p), ("low32", q)] {
                    if (0x1_0000_0000..0x7fff_ffff_ffff).contains(&p) || (tag == "low32" && p > 0x10000) {
                        let bytes = std::slice::from_raw_parts(p as *const u8, 0x100);
                        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
                        eprintln!("  STATEPTR slot0+{w:#x} {tag} {p:#x} {hex}");
                    }
                }
            }
        }
        for i in 0..191 {
            let (p, len) = (words[i], words[i + 1]);
            if (0x1_0000_0000..0x7fff_ffff_ffff).contains(&p) && len > 0 && len <= 0x4000 {
                let bytes = std::slice::from_raw_parts(p as *const u8, (len as usize).min(if n < 3 { 0x1000 } else { 48 }));
                if let Some(dir) = std::env::var_os("VICTORY_DUMP_DESC_DIR")
                    && n < 12
                {
                    let all = std::slice::from_raw_parts(p as *const u8, len as usize);
                    let _ = std::fs::write(
                        std::path::Path::new(&dir).join(format!("{slot:x}_{n}_{:03x}.bin", i * 8)),
                        all,
                    );
                }
                let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
                eprintln!("  BLOB +{:#x} ptr={p:#x} len={len:#x} {hex}", i * 8);
            }
        }
    }
}

fn create_unread_at(
    slot: usize,
    _desc: *const u8,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    if std::env::var_os("VICTORY_GUESS_GRAPHICS").is_some() {
        tracing::info!(slot, "a pipeline created without shaders");
    }
    if std::env::var_os("VICTORY_DUMP_DESC").is_some() && !_desc.is_null() {
        dump_description(slot, _desc);
    }
    hand_out(
        Vec::new(),
        #[cfg(windows)]
        None,
        #[cfg(target_os = "macos")]
        None,
        iid,
        out,
    )
}

/// Device method 0x1f0: the plain compute description plus console
/// extensions `(desc, extension count, extensions, iid, out)`.
/// shortcut: the extensions (console shader settings) are ignored, as is
/// the rest of the description.
pub(crate) extern "system" fn create_compute_x(
    this: This,
    desc: *const ComputeHead,
    _extensions: u32,
    _extended: *const u8,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    create_compute(this, desc, iid, out)
}

/// A pipeline described as a stream: its size and the subobjects, each a
/// type then its data, padded to 8 bytes.
#[repr(C)]
pub(crate) struct StreamDesc {
    size: usize,
    stream: *const u8,
}

/// A subobject type's size (type included), and the stage it is if it is a
/// shader. The console numbers amplification and mesh shaders 23 and 24
/// (PC: 24 and 25); its own types from 25 on are not sized yet.
fn subobject(kind: u32) -> Option<(usize, Option<&'static str>)> {
    let stage = |name| Some((24, Some(name)));
    match kind {
        1 => stage("vertex"),
        2 => stage("pixel"),
        3 => stage("domain"),
        4 => stage("hull"),
        5 => stage("geometry"),
        6 => stage("compute"),
        23 => stage("amplification"),
        24 => stage("mesh"),
        0 => Some((16, None)),
        12 | 19 => Some((24, None)),
        7 | 15 => Some((40, None)),
        8 => Some((336, None)),
        10 => Some((48, None)),
        11 => Some((56, None)),
        17 => Some((16, None)),
        21 => Some((64, None)),
        22 => Some((32, None)),
        9 | 13 | 14 | 16 | 18 | 20 => Some((8, None)),
        _ => None,
    }
}

/// Device method: a pipeline from a stream; the shaders are kept, and the
/// graphics state for the host pipeline.
pub(crate) extern "system" fn create_stream(
    _: This,
    desc: *const StreamDesc,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    if desc.stream.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: the title passes a whole stream.
    let stream = unsafe { std::slice::from_raw_parts(desc.stream, desc.size) };
    if std::env::var_os("VICTORY_TRACE_STREAM").is_some() {
        trace_stream(stream);
    }
    #[allow(unused_variables)]
    let (shaders, graphics) = read_stream(stream, copy);
    hand_out(
        shaders,
        #[cfg(windows)]
        Some(Box::new(graphics)),
        #[cfg(target_os = "macos")]
        Some(Box::new(graphics)),
        iid,
        out,
    )
}

/// Debugging (`VICTORY_TRACE_STREAM=1`): each distinct sequence of subobject types, with the
/// first stream that had it in full.
fn trace_stream(stream: &[u8]) {
    static SEEN: std::sync::Mutex<Vec<Vec<u32>>> = std::sync::Mutex::new(Vec::new());
    let mut kinds = Vec::new();
    let mut at = 0;
    while at + 8 <= stream.len() {
        let kind = u32::from_le_bytes(stream[at..at + 4].try_into().expect("4 bytes"));
        kinds.push(kind);
        match subobject(kind) {
            Some((size, _)) => at += size,
            None => break,
        }
    }
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.len() < 40 && !seen.contains(&kinds) {
        let hex: String = stream.iter().take(0x300).map(|b| format!("{b:02x}")).collect();
        eprintln!("STREAM kinds={kinds:?} size={:#x} {hex}", stream.len());
        seen.push(kinds);
    }
}

#[cfg(windows)]
type Graphics = host::GraphicsState;
#[cfg(target_os = "macos")]
type Graphics = crate::native::state::Graphics;
#[cfg(not(any(windows, target_os = "macos")))]
type Graphics = ();

/// A stream's shaders (each made by `shader` from its stage and bytecode)
/// and graphics state. Its pointers (shader code, input elements) must be
/// valid: the title's own, or the pre-build's.
fn read_stream(
    stream: &[u8],
    shader: impl Fn(&'static str, &Bytecode) -> Option<Arc<Shader>>,
) -> (Vec<Arc<Shader>>, Graphics) {
    let mut shaders = Vec::new();
    #[allow(unused_mut, clippy::let_unit_value)]
    let mut graphics = Graphics::default();
    let mut at = 0;
    while at + 8 <= stream.len() {
        let kind = u32::from_le_bytes(stream[at..at + 4].try_into().expect("4 bytes"));
        let Some((size, stage)) = subobject(kind) else {
            tracing::warn!(
                kind,
                at,
                "pipeline subobject of unknown size; the rest is ignored"
            );
            break;
        };
        if at + size > stream.len() {
            break;
        }
        if let Some(stage) = stage {
            // SAFETY: a shader subobject has its bytecode at +8.
            let code = unsafe { &*stream.as_ptr().add(at + 8).cast::<Bytecode>() };
            shaders.extend(shader(stage, code));
        }
        #[cfg(any(windows, target_os = "macos"))]
        // SAFETY: a whole subobject of this kind lies at `at`.
        unsafe {
            graphics.read(kind, stream.as_ptr().add(at))
        };
        at += size;
    }
    (shaders, graphics)
}

/// A described stream for native draw-path tests, with the same creation and shader ownership
/// as a title stream. `stream` includes its subobject headers and live bytecode pointers.
#[cfg(all(test, target_os = "macos"))]
pub(crate) fn test_stream(stream: &[u8]) -> This {
    let desc = StreamDesc { size: stream.len(), stream: stream.as_ptr() };
    let mut out = std::ptr::null();
    assert_eq!(create_stream(std::ptr::null(), &desc, &PIPELINE_IIDS[0], &mut out), crate::object::S_OK);
    out
}

/// A compute pipeline whose shader is `code` (a container, or any bytes).
#[cfg(all(test, target_os = "macos"))]
pub(crate) fn test_compute(code: &[u8]) -> This {
    let head = ComputeHead {
        root: std::ptr::null(),
        stage: Bytecode {
            code: code.as_ptr(),
            size: code.len(),
        },
    };
    let mut out = std::ptr::null();
    assert_eq!(
        create_compute(std::ptr::null(), &head, &PIPELINE_IIDS[0], &mut out),
        crate::object::S_OK
    );
    out
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    let found = object::is(iid, &PIPELINE_IIDS).then_some(this);
    object::answer(PIPELINE, iid, found, out)
}
extern "system" fn release(this: This) -> u32 {
    object::release_boxed_with::<Pipeline>(this, |_| {
        #[cfg(target_os = "macos")]
        crate::native::glue::pipeline_released(this);
    })
}

/// IUnknown 3, object 4, device child 1, pipeline 3.
static FUNCTIONS: Table<24> = {
    let mut f = object::d3d12_object(object::missing_table::<PIPELINE, 24>());
    f[0] = query as *const ();
    f[2] = release as *const ();
    f[7] = object::parent_device as *const (); // 0x38
    Table::new(f)
};

#[cfg(windows)]
pub(crate) mod host;
#[cfg(windows)]
mod library;
#[cfg(windows)]
mod make;

/// Keeps compiled host pipelines, and the list of title pipelines to start
/// early, in `dir` (a folder of the cache) across runs.
#[cfg(windows)]
pub fn use_pipeline_cache(dir: std::path::PathBuf) {
    library::use_pipeline_cache(dir);
}

/// Saves the pipeline cache now if anything was added (at the end of a run).
#[cfg(windows)]
pub fn save_pipeline_cache() {
    library::save(true);
}

/// The pre-build: a title pipeline made ahead of a run into the pipeline
/// library (`use_pipeline_cache`), by the code a run makes it with, so the
/// run finds it there under the same name.
#[cfg(windows)]
pub struct Prebuild {
    shaders: Vec<Arc<Shader>>,
    graphics: Option<Box<host::GraphicsState>>,
}

// SAFETY: as `make::Pending`: the graphics state's input elements point
// into its own names, and it is only read.
#[cfg(windows)]
unsafe impl Send for Prebuild {}

#[cfg(windows)]
impl Prebuild {
    /// The pipeline a creation stream describes, as the title passes it to
    /// the device.
    ///
    /// # Safety
    /// The stream's pointers point at live shader code and input elements.
    pub unsafe fn graphics(stream: &[u8]) -> Prebuild {
        // Shaders of their own: a pre-build must not keep every container.
        let own = |stage, code: &Bytecode| {
            // SAFETY: the caller's pointers.
            code_of(code).map(|b| Arc::new(Shader::new(stage, unsafe { &*b })))
        };
        let (shaders, graphics) = read_stream(stream, own);
        Prebuild {
            shaders,
            graphics: Some(Box::new(graphics)),
        }
    }

    /// The compute pipeline of a container.
    pub fn compute(container: &[u8]) -> Prebuild {
        Prebuild {
            shaders: vec![Arc::new(Shader::new("compute", container))],
            graphics: None,
        }
    }

    /// What a run lists the pipeline by (its early list).
    pub fn key(&self) -> String {
        make::key(&self.shaders, self.graphics.as_deref())
    }

    /// Its shaders and state as a diagnostics build logs them.
    pub fn describe(&self) -> String {
        let state = self.graphics.as_ref().map(|g| g.describe()).unwrap_or_default();
        format!("{:?}\t{state}", self.shaders)
    }

    /// Makes the host pipeline, or finds it in the library; why not if it
    /// gets none.
    pub fn make(&self) -> Result<(), String> {
        let key = self.key();
        library::keep_early_list();
        // Without the run's log lines per shader and pipeline: tens of
        // thousands of them would bury the pre-build's own report.
        let quiet = tracing::Dispatch::none();
        let made = tracing::dispatcher::with_default(&quiet, || {
            host::HostPipeline::new(&self.shaders, self.graphics.as_deref())
        });
        #[cfg(feature = "diagnostics")]
        make::log_built(&key);
        if made.is_some() {
            // shortcut: a pipeline the library refused to store is listed
            // too; a run then makes it at first use.
            library::note_prebuilt(key);
        }
        library::save(false);
        match made {
            Some(_) => Ok(()),
            None => Err(match self.shaders.iter().find(|s| s.translated().is_none()) {
                Some(s) => format!("{} shader does not translate", s.stage),
                None => "the host refuses it".into(),
            }),
        }
    }
}

/// Host pipelines made, and loaded from the library, since the start.
#[cfg(windows)]
pub fn pipeline_counts() -> (u64, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    (library::MADE.load(Relaxed), library::LOADED.load(Relaxed))
}

/// Whether a pre-build has put the title pipeline `key` in the library
/// (a second pre-build skips it without translating or loading anything).
#[cfg(windows)]
pub fn prebuilt(key: &str) -> bool {
    library::prebuilt(key)
}

/// Whether an earlier run drew or dispatched with the title pipeline `key`.
#[cfg(windows)]
pub fn wanted_early(key: &str) -> bool {
    library::wanted_early(key)
}

/// A descriptor changed after loading, on the native host's own path.
#[cfg(all(test, target_os = "macos"))]
mod changed_descriptor_tests {
    use super::*;

    /// The container made from a compute description's pieces (wave32, 32 threads, 5 user SGPRs,
    /// a raw UAV of the table at user data 4), translated with the host's options, is refused
    /// naming the dword the code changed after loading it and how: the text the refusal log line
    /// shows.
    #[test]
    fn the_host_refuses_a_descriptor_changed_after_loading_naming_the_dword() {
        let words = |w: &[u32]| w.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let program = |change: &[u32]| {
            let mut code = vec![
                0xBE85_0380, // s_mov_b32 s5, 0
                0xF408_0202,
                0xFA00_0000, // s_load_dwordx4 s[8:11], s[4:5], 0
                0xBF8C_C07F, // s_waitcnt lgkmcnt(0)
            ];
            code.extend_from_slice(change);
            code.extend([
                0x7E02_0280, // v_mov_b32 v1, 0
                0xE070_0000,
                0x8002_0100, // buffer_store_dword v1, off, s[8:11], 0
                0xBF81_0000, // s_endpgm
            ]);
            let code = words(&code);
            // Thread-group size 32, 1, 1; wave32; 16 VGPRs; 5 user SGPRs.
            let registers = words(&[0, 0, 0, 32 | 1 << 16, 1 | 1 << 4 << 16, 1, 5 << 1]);
            let mut uav = [0u8; 32];
            uav[0] = 0x41;
            uav[4..6].copy_from_slice(&[3, 3]);
            uav[16] = 1;
            uav[20..23].copy_from_slice(&[4, 4, 0]);
            let mut metadata = words(&[0x403, 0, code.len() as u32 / 4, 0, 0]);
            metadata.extend([0x40, 4, 1, 0]);
            metadata.extend(uav);
            metadata.extend([0x43].into_iter().chain([0; 31]));
            let size = metadata.len() as u32 - 0x14;
            metadata[4..8].copy_from_slice(&size.to_le_bytes());
            let pieces = [registers, vec![0; 0x14], code, metadata];
            let mut record = Vec::new();
            for p in &pieces {
                record.extend((p.as_ptr() as u64).to_le_bytes());
                record.extend((p.len() as u64).to_le_bytes());
            }
            // SAFETY: four pairs over live vectors.
            unsafe { compute_container(None, record.as_ptr()) }.expect("a container")
        };
        let prefix = "a descriptor changed after loading: ";
        for (change, why) in [
            (&[0xBE8A_03C0][..], "dword 2 is a constant"), // s_mov_b32 s10, 64
            // s_add_u32 s8, s8, 16; s_addc_u32 s9, s9, 0
            (&[0x8008_9008, 0x8209_8009], "dword 0 added to (s_add, s_sub...)"),
        ] {
            let err = crate::native::shaders::translate(&program(change)).err().expect("refused");
            assert!(err.ends_with(&format!("{prefix}{why} is not supported")), "{err}");
        }
    }
}

#[cfg(test)]
mod tests {
    /// A compute program writes buffers when it declares a buffer UAV (a four-dword descriptor)
    /// or a root UAV; image UAVs and buffer SRVs do not count.
    #[cfg(target_os = "macos")]
    #[test]
    fn compute_programs_that_write_buffers_are_told_from_their_declarations() {
        // An FSPX resource record: kind (0 SRV, 3 UAV), root (1 root view, 3 table), view
        // dimension (0 root view, 1 buffer, 4 2D), descriptor dwords.
        let record = |kind: u8, root: u8, view: u8, dwords: u8| {
            let mut r = [0u8; 32];
            r[0] = 0x41;
            r[4..6].copy_from_slice(&[kind, root]);
            r[16] = view;
            r[20..23].copy_from_slice(&[dwords, 0, 0]);
            r[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
            r
        };
        let end = [0xBF81_0000]; // s_endpgm
        let writes = |records: &[[u8; 32]]| writes_buffers_container(&test_compute_container(&end, records, 2));
        assert!(writes(&[record(3, 3, 1, 4)]), "a buffer UAV in a table");
        assert!(writes(&[record(3, 1, 0, 0)]), "a root UAV");
        assert!(!writes(&[record(3, 3, 4, 8)]), "an image UAV");
        assert!(!writes(&[record(0, 3, 1, 4)]), "a buffer SRV");
        assert!(!writes(&[]), "nothing declared");
        assert!(writes(&[record(0, 3, 1, 4), record(3, 3, 4, 8), record(3, 3, 1, 4)]));
    }

    #[cfg(any(target_os = "macos", all(windows, feature = "diagnostics")))]
    #[test]
    fn skip_hashes_accepts_full_hashes_only() {
        assert!(super::parse_skip_hashes(" , ").is_empty());
        assert_eq!(
            super::parse_skip_hashes(" 0123456789ABCDEF, 0123456789abcde, xyz, 0011223344556677,"),
            ["0123456789abcdef", "0011223344556677"]
        );
    }

    use super::*;
    use crate::object::{S_OK, slot};

    #[test]
    fn shared_container_preserves_the_selected_mesh_and_pixel_stages() {
        let bytes = b"synthetic multi-program container identity";
        let mesh = shader("mesh", bytes);
        let pixel = shader("pixel", bytes);
        assert_eq!((mesh.stage, pixel.stage), ("mesh", "pixel"));
        assert!(!Arc::ptr_eq(&mesh, &pixel));
        assert!(Arc::ptr_eq(&mesh, &shader("mesh", bytes)));
        assert!(Arc::ptr_eq(&pixel, &shader("pixel", bytes)));
    }

    /// A registered shader is translated without anyone calling `native()`.
    #[cfg(target_os = "macos")]
    #[test]
    fn registered_shaders_translate_ahead() {
        let s = shader("prewarm-test", b"not a container, prewarm test");
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while s.native.get().is_none() && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(s.native.get().is_some_and(|r| r.is_err()));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn guessed_graphics_skips_vertexless_slots_and_lowers_depth_only() {
        let code = |words: &[u32]| -> Vec<u8> {
            words.iter().flat_map(|w| w.to_le_bytes()).collect()
        };
        let pixel = code(&[
            0x7E00_02F2, // v_mov_b32 v0, 1.0
            0xF800_180F,
            0, // exp mrt0 v0, v0, v0, v0 done vm
            0xBF81_0000, // s_endpgm
        ]);
        let vertex = code(&[
            0x7E00_02F2, // v_mov_b32 v0, 1.0
            0xF800_08CF,
            0, // exp pos0 v0, v0, v0, v0 done
            0xBF81_0000, // s_endpgm
        ]);
        let meta = [0u8; 0x10];
        let piece = |bytes: &[u8]| [bytes.as_ptr() as usize, bytes.len()];
        let read = |pairs: &[[usize; 2]; 8]| {
            // SAFETY: pairs covers the slot's eight entries and the live slices above back them.
            unsafe { graphics_containers(pairs.as_ptr().cast()) }
        };
        let mut pairs = [[0; 2]; 8];
        pairs[2] = piece(&pixel);
        pairs[3] = piece(&meta);
        assert!(read(&pairs).unwrap().is_empty());
        pairs[4] = piece(&vertex);
        assert_eq!(read(&pairs).err(), Some("missing or invalid vertex code or metadata"));
        pairs[2] = [0; 2];
        pairs[3] = [0; 2];
        pairs[5] = piece(&meta);
        let depth_only = read(&pairs).unwrap();
        assert_eq!(depth_only.len(), 1);
        assert_eq!(depth_only[0].native().unwrap().stage, victory_shader::HwStage::Vs);
    }

    fn shaders(p: This) -> Vec<(&'static str, Vec<u8>)> {
        pipeline(p)
            .shaders
            .iter()
            .map(|s| (s.stage, s.container.lock().unwrap().clone()))
            .collect()
    }

    #[test]
    fn pipelines_keep_their_shaders() {
        let (vs, ps) = ([1u8, 2, 3], [4u8; 5]);
        let none = || Bytecode {
            code: std::ptr::null(),
            size: 0,
        };
        let desc = GraphicsHead {
            root: std::ptr::null(),
            stages: [
                Bytecode {
                    code: vs.as_ptr(),
                    size: vs.len(),
                },
                Bytecode {
                    code: ps.as_ptr(),
                    size: ps.len(),
                },
                none(),
                none(),
                none(),
            ],
        };
        let mut p = std::ptr::null();
        assert_eq!(
            create_graphics(std::ptr::null(), &desc, &PIPELINE_IIDS[0], &mut p),
            S_OK
        );
        assert_eq!(
            shaders(p),
            [("vertex", vs.to_vec()), ("pixel", ps.to_vec())]
        );
        // A second pipeline with the same pixel shader shares its container.
        let mut q = std::ptr::null();
        create_graphics(std::ptr::null(), &desc, &PIPELINE_IIDS[0], &mut q);
        assert!(Arc::ptr_eq(
            &pipeline(p).shaders[1],
            &pipeline(q).shaders[1]
        ));
        assert_eq!(slot::<extern "system" fn(This) -> u32>(p, 0x10)(p), 0);
    }

    #[cfg(windows)]
    #[test]
    fn translation_lets_the_container_go() {
        // Not a container: it does not translate, and goes all the same.
        let s = Shader::new("compute", &[1, 2, 3]);
        assert!(s.translated().is_none());
        assert!(s.container.lock().unwrap().is_empty());
        assert_eq!(s.size, 3);
    }

    /// The stream layout Grand Theft Auto VI builds (title+0x86f090): root
    /// signature, five shader slots (the first a mesh shader), blend, sample
    /// mask, rasterizer, depth-stencil 1, sample description, input layout,
    /// topology, render target and depth formats: 0x2b0 bytes.
    #[test]
    fn streams_yield_their_shaders() {
        let (ms, ps) = ([9u8; 7], [4u8; 5]);
        let mut stream = vec![0u8; 0x2b0];
        let mut put = |at: usize, v: u64| stream[at..at + 8].copy_from_slice(&v.to_le_bytes());
        for (at, kind) in [
            (0x10, 24),
            (0x28, 2),
            (0x40, 3),
            (0x58, 4),
            (0x70, 5),
            (0x88, 8),
            (0x1d8, 9),
            (0x1e0, 10),
            (0x210, 21),
            (0x250, 17),
            (0x260, 12),
            (0x278, 14),
            (0x280, 15),
            (0x2a8, 16),
        ] {
            put(at, kind);
        }
        put(0x18, ms.as_ptr() as u64);
        put(0x20, ms.len() as u64);
        put(0x30, ps.as_ptr() as u64);
        put(0x38, ps.len() as u64);
        // Topology type 3 (triangles), one render target of format 28.
        put(0x278, 14 | 3 << 32);
        put(0x280, 15 | 28 << 32);
        put(0x2a0, 1 << 32);
        let desc = StreamDesc {
            size: stream.len(),
            stream: stream.as_ptr(),
        };
        let mut p = std::ptr::null();
        let hr = create_stream(std::ptr::null(), &desc, &PIPELINE_IIDS[0], &mut p);
        assert_eq!(hr, S_OK);
        assert_eq!(shaders(p), [("mesh", ms.to_vec()), ("pixel", ps.to_vec())]);
        #[cfg(windows)]
        {
            let g = pipeline(p).host.graphics.as_deref().unwrap();
            assert_eq!(g.topology.0, 3);
            assert_eq!(
                (g.targets.NumRenderTargets, g.targets.RTFormats[0].0),
                (1, 28)
            );
        }
    }

    /// The pre-build reads a stream as the title's creation does: the same
    /// shaders and state, so the same key and the same host pipeline name.
    #[cfg(windows)]
    #[test]
    fn a_prebuild_is_the_pipeline_the_title_creates() {
        let (vs, ps) = ([7u8; 9], [5u8; 6]);
        let name = c"TEXCOORD";
        // One input element: name, index 2, format 16, slot 1, offset 8.
        let mut element = [0u8; 32];
        element[..8].copy_from_slice(&(name.as_ptr() as u64).to_le_bytes());
        for (i, w) in [2u32, 16, 1, 8, 0, 0].iter().enumerate() {
            element[8 + 4 * i..12 + 4 * i].copy_from_slice(&w.to_le_bytes());
        }
        let mut stream = vec![0u8; 0x2b0];
        let put = |s: &mut Vec<u8>, at: usize, v: u64| {
            s[at..at + 8].copy_from_slice(&v.to_le_bytes())
        };
        let kinds = [(0x10, 1), (0x28, 2), (0x40, 3), (0x58, 4), (0x70, 5), (0x88, 8)];
        for (at, kind) in kinds.into_iter().chain([(0x210, 21), (0x250, 17)]) {
            put(&mut stream, at, kind);
        }
        put(&mut stream, 0x18, vs.as_ptr() as u64);
        put(&mut stream, 0x20, vs.len() as u64);
        put(&mut stream, 0x30, ps.as_ptr() as u64);
        put(&mut stream, 0x38, ps.len() as u64);
        put(&mut stream, 0x8c, 1 << 32); // independent blend
        put(&mut stream, 0x1d8, 9 | 0xffff_ffff << 32);
        put(&mut stream, 0x1e0, 10 | 3 << 32); // solid fill
        put(&mut stream, 0x254, 1);
        put(&mut stream, 0x260, 12);
        put(&mut stream, 0x268, element.as_ptr() as u64);
        put(&mut stream, 0x270, 1);
        put(&mut stream, 0x278, 14 | 4 << 32);
        put(&mut stream, 0x280, 15 | 87 << 32);
        put(&mut stream, 0x2a0, 1 << 32);
        put(&mut stream, 0x2a8, 16 | 40 << 32);
        let desc = StreamDesc {
            size: stream.len(),
            stream: stream.as_ptr(),
        };
        let mut p = std::ptr::null();
        assert_eq!(create_stream(std::ptr::null(), &desc, &PIPELINE_IIDS[0], &mut p), S_OK);
        // SAFETY: the stream points at live code and elements.
        let pre = unsafe { Prebuild::graphics(&stream) };
        let title = pipeline(p);
        assert_eq!(pre.key(), title.host.key);
        let state = title.host.graphics.as_deref().unwrap().describe();
        assert!(state.contains(r#"\"TEXCOORD\" 2 16 1 8 0 0"#), "{state}");
        assert_eq!(pre.describe(), format!("{:?}\t{state}", title.shaders));
        // Another state is another pipeline.
        put(&mut stream, 0x1e0, 10 | 2 << 32);
        // SAFETY: as above.
        assert_ne!(unsafe { Prebuild::graphics(&stream) }.key(), title.host.key);
    }
}

/// The container the host makes from a compute description's pieces: wave32 code of 32 threads
/// with `user_sgprs` user SGPRs and `records` (32-byte `0x41` records), as the title passes them.
#[cfg(all(test, target_os = "macos"))]
pub(crate) fn test_compute_container(code: &[u32], records: &[[u8; 32]], user_sgprs: u32) -> Vec<u8> {
    test_compute_container_of(code, records, user_sgprs, 32, false)
}

/// [`test_compute_container`] of `threads` x 1 x 1 in a group, in 64-lane waves if `wave64`.
#[cfg(all(test, target_os = "macos"))]
pub(crate) fn test_compute_container_of(code: &[u32], records: &[[u8; 32]], user_sgprs: u32, threads: u32, wave64: bool) -> Vec<u8> {
    let words = |w: &[u32]| w.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
    // Thread-group size `threads`, 1, 1; the wave size; 16 VGPRs (granules of 8, or 4 in wave64).
    let (flags, granules) = if wave64 { (0, 3) } else { (1 << 4 << 16, 1) };
    let registers = words(&[0, 0, 0, threads | 1 << 16, 1 | flags, granules, user_sgprs << 1]);
    let code = words(code);
    let mut metadata = words(&[0x403, 0, code.len() as u32 / 4, 0, 0]);
    metadata.extend([0x40, 4, records.len() as u8, 0]);
    records.iter().for_each(|r| metadata.extend(r));
    metadata.extend([0x43].into_iter().chain([0; 31]));
    let size = metadata.len() as u32 - 0x14;
    metadata[4..8].copy_from_slice(&size.to_le_bytes());
    let pieces = [registers, vec![0; 0x14], code, metadata];
    let mut record = Vec::new();
    for p in &pieces {
        record.extend((p.as_ptr() as u64).to_le_bytes());
        record.extend((p.len() as u64).to_le_bytes());
    }
    // SAFETY: four pairs over live vectors.
    unsafe { compute_container(None, record.as_ptr()) }.expect("a container")
}

#[cfg(all(test, target_os = "macos"))]
mod pieces_tests {
    use super::*;

    fn container_of(code: &[u32], records: &[[u8; 32]]) -> Vec<u8> {
        test_compute_container(code, records, 5)
    }

    #[test]
    fn builder_pipeline_is_tagged_before_prewarming_releases_its_container() {
        let mut root = [0u8; 32];
        root[0] = 0x41;
        root[4..6].copy_from_slice(&[2, 0]); // CBV, root constants
        root[16] = 2;
        root[20..23].copy_from_slice(&[2, 16, 0]);
        let bytes = container_of(&[0xBF81_0000], &[root]);
        assert!(is_builder_container(&bytes));
        let c = victory_shader::Container::parse(&bytes).unwrap();
        let part = c.part(victory_shader::FourCC::ACCC).unwrap().data;
        let dxil = victory_shader::dxbc::build(&[(victory_shader::FourCC::DXIL, part)]);
        assert!(is_builder_container(&dxil));
        assert!(!is_builder_container(b"malformed"));
        assert!(!is_builder_container(&container_of(&[0xBF81_0000], &[])));
        assert!(!Shader::new("pixel", &bytes).builder);
        let shader = shader("compute", &bytes);
        assert!(shader.builder);
        let _ = shader.native();
        assert!(shader.container.lock().unwrap().is_empty());
        // Two pipeline creations sharing a shader still inherit its tag after prewarm.
        for _ in 0..2 {
            let mut out = std::ptr::null();
            assert_eq!(hand_out(vec![shader.clone()], None, &PIPELINE_IIDS[0], &mut out), object::S_OK);
            assert!(is_builder(out));
            assert_eq!(release(out), 0);
        }
        assert!(!is_builder(std::ptr::null()));
    }

    /// On the native host's path (the container made from the title's pieces, translated with
    /// the host's options: two host waves of 32 lanes, title memory zero-copy), a whole-wave
    /// section value without a shape is refused naming the first step the simulation does not
    /// model; that text is what the refusal log line shows.
    #[test]
    fn the_host_refuses_a_whole_wave_section_naming_its_step() {
        // A raw UAV of the table at user data 4 (`s4`).
        let mut uav = [0u8; 32];
        uav[0] = 0x41;
        uav[4..6].copy_from_slice(&[3, 3]);
        uav[16] = 1;
        uav[20..23].copy_from_slice(&[4, 4, 0]);
        let program = |step: &[u32]| {
            let mut code = vec![
                0xBE85_0380, // s_mov_b32 s5, 0
                0xF408_0202,
                0xFA00_0000, // s_load_dwordx4 s[8:11], s[4:5], 0
                0x7E02_0280, // v_mov_b32 v1, 0
                0xBE82_3DC1, // s_or_saveexec_b32 s2, -1
            ];
            code.extend_from_slice(step);
            code.extend([
                0xBEFE_0302, // s_mov_b32 exec_lo, s2
                0xE070_0000,
                0x8002_0100, // buffer_store_dword v1, off, s[8:11], 0
                0xBF81_0000, // s_endpgm
            ]);
            container_of(&code, &[uav])
        };
        let prefix = "a whole-wave section step the simulation does not follow: ";
        for (step, why) in [
            (&[0x0802_0100][..], "a VALU operation it does not model"), // v_sub_f32 v1, v0, v0
            // v_mov_b32_dpp v1, v0 row_shr:1: each lane its neighbour's value.
            (&[0x7E02_02FA, 0xFF01_1100], "a value that is no reduction or prefix"),
        ] {
            let err = crate::native::shaders::translate(&program(step)).err().expect("refused");
            assert!(err.ends_with(&format!("{prefix}{why} is not supported")), "{err}");
        }
    }

    /// Four (pointer, size) pairs of a console compute description's record, as the title lays
    /// them out: registers, hash, code, metadata.
    #[test]
    fn a_record_becomes_an_fspx_part_in_a_container() {
        let pieces: [Vec<u8>; 4] = [vec![1; 0x1c], vec![2; 0x14], vec![3; 0x40], vec![4; 0x60]];
        let mut record = Vec::new();
        for p in &pieces {
            record.extend((p.as_ptr() as u64).to_le_bytes());
            record.extend((p.len() as u64).to_le_bytes());
        }
        let root = [5u8; 0x24];
        // SAFETY: four pairs over live vectors.
        let container =
            unsafe { compute_container(Some(&root), record.as_ptr()) }.expect("a container");
        let parsed = victory_shader::Container::parse(&container).unwrap();
        let part = parsed.part(victory_shader::FourCC::ACCC).expect("an ACCC part").data;
        let word = |at: usize| u32::from_le_bytes(part[at..at + 4].try_into().unwrap()) as usize;
        assert_eq!(&part[..4], b"FSPX");
        assert_eq!((word(4), word(8), word(12)), (1, 5, part.len()));
        let rts0 = victory_shader::native::FSPX_ROOT_SIGNATURE;
        let all = pieces.iter().map(Vec::as_slice).chain([&root[..]]);
        for (i, (kind, piece)) in [0u32, 1, 6, 7, rts0].into_iter().zip(all).enumerate() {
            let at = 0x10 + 16 * i;
            assert_eq!(word(at), kind as usize);
            let (offset, size) = (word(at + 4), word(at + 8));
            assert_eq!(&part[offset..offset + size], piece);
        }
        // Without a root signature, the four pieces alone.
        // SAFETY: as above.
        let bare = unsafe { compute_container(None, record.as_ptr()) }.expect("a container");
        let parsed = victory_shader::Container::parse(&bare).unwrap();
        let part = parsed.part(victory_shader::FourCC::ACCC).expect("an ACCC part").data;
        assert_eq!(u32::from_le_bytes(part[8..12].try_into().unwrap()), 4);
        // A missing piece is no container.
        record[16..24].copy_from_slice(&0u64.to_le_bytes());
        // SAFETY: as above.
        assert!(unsafe { compute_container(Some(&root), record.as_ptr()) }.is_none());
    }

    /// On the native host's path (the container made from the title's pieces, translated with
    /// the host's options), a buffer descriptor's dword that is no size, read as data, is refused
    /// naming the dword; that text is what the refusal log line shows.
    #[test]
    fn the_host_refuses_a_descriptor_dword_read_as_data_naming_it() {
        // A table at user data 4 (`s4`): a raw UAV at dword 0, the buffer read at dword 8.
        let table = |kind: u8, offset: u8| {
            let mut r = [0u8; 32];
            r[0] = 0x41;
            r[4..6].copy_from_slice(&[kind, 3]);
            r[8] = offset;
            r[16] = 1;
            r[20..23].copy_from_slice(&[4, 4, 0]);
            r
        };
        let program = |read: u32| {
            let code = [
                0xBE85_0380, // s_mov_b32 s5, 0
                0xF408_0202,
                0xFA00_0000, // s_load_dwordx4 s[8:11], s[4:5], 0
                0xF408_0302,
                0xFA00_0020, // s_load_dwordx4 s[12:15], s[4:5], 0x20
                0xBF8C_C07F, // s_waitcnt lgkmcnt(0)
                0xE030_1000,
                0x8003_0100, // buffer_load_dword v1, v0, s[12:15], 0 offen
                read,        // v_mov_b32 v2, s<12 + n>
                0xBF8C_3F70, // s_waitcnt vmcnt(0)
                0x4A02_0501, // v_add_nc_u32 v1, v1, v2
                0xE070_0000,
                0x8002_0100, // buffer_store_dword v1, off, s[8:11], 0
                0xBF81_0000, // s_endpgm
            ];
            container_of(&code, &[table(3, 0), table(0, 8)])
        };
        let prefix = "a descriptor's address or format read as data: ";
        // Translated directly (`translate_with`, the native options): through the disk cache a
        // translation another test kept could answer instead.
        let translate = |read: u32| {
            victory_shader::emit::translate_with(&program(read), crate::native::shaders::options())
                .map_err(|e| e.to_string())
        };
        // Since #545 a buffer's dword 0 (its address) and dword 1 (address high, the binding's
        // stride) come from the view addresses.
        for read in [0x7E04_020C, 0x7E04_020D] {
            let shader = translate(read).unwrap_or_else(|e| panic!("{read:#x}: {e}"));
            assert!(shader.view_addresses, "{read:#x}");
        }
        for (read, why) in [(0x7E04_020F, "a buffer's dword 3 (format and type)")] {
            let err = translate(read).err().expect("refused");
            assert!(err.ends_with(&format!("{prefix}{why} is not supported")), "{err}");
        }
    }

    /// A dispatch of thread counts needs a second translation, after the first let the container go:
    /// it is read again where the title held it, and only if it still is the shader.
    #[test]
    fn a_compute_shader_is_translated_again_for_thread_counts() {
        let counts = |h: &victory_shader::emit::HostShader| {
            h.user_data.iter().filter(|u| u.slot == victory_shader::emit::DISPATCH_THREADS).count()
        };
        let release = |p| crate::object::slot::<extern "system" fn(This) -> u32>(p, 0x10)(p);
        // `v_mov_b32 v1, <n>; s_endpgm`, a shader of its own each time.
        let container = |n: u32| container_of(&[0x7E02_0280 + n, 0xBF81_0000], &[]);

        let mut held = container(1);
        let p = test_compute(&held);
        let shader = pipeline(p).shaders[0].clone();
        let plain = shader.native().expect("translates").clone();
        assert!(shader.container.lock().unwrap().is_empty());
        let (hash, again) = native_threads(p);
        assert_eq!(hash, shader.hash);
        assert_eq!((counts(&plain), counts(&again.expect("translated again"))), (0, 1), "the count in x");
        release(p);

        // The title wrote over it since: not the shader any more.
        held = container(2);
        let p = test_compute(&held);
        *held.last_mut().unwrap() ^= 1;
        assert_eq!(native_threads(p).1.err().as_deref(), Some("its container changed since the pipeline was made"));
        release(p);

        // The title let it go (an address nothing is mapped at).
        held = container(3);
        let p = test_compute(&held);
        pipeline(p).shaders[0].at.store(0x10, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(native_threads(p).1.err().as_deref(), Some("its container is no longer in title memory"));
        release(p);
    }

    /// A pixel shader keeps its container once translated: its integer-target translation is
    /// made when the title holds the container nowhere any more (`at` 0).
    #[test]
    fn a_pixel_shader_translates_for_integer_targets_after_the_title_freed_its_container() {
        // `exp mrt0 v0, v1, v1, v0 vm; exp mrt1 v2, off, off, off done vm; s_endpgm`.
        let code: Vec<u8> = [0xF800_100Fu32, 0x0001_0100, 0xF800_1811, 0x0000_0002, 0xBF81_0000]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect();
        let mut meta = [0; 0x10];
        meta[12] = 0x40;
        let c = victory_shader::emit::graphics::container(victory_shader::native::HwStage::Ps, &code, &meta).unwrap();
        let s = shader("pixel", &c);
        assert_eq!(s.at.load(std::sync::atomic::Ordering::Relaxed), 0, "not in title memory");
        s.native().expect("translates");
        s.translate_targets(0b10).expect("translated for an integer mrt1");
    }
}

/// `VICTORY_PREWARM_TO_DISK`: translations the prewarm leaves in the disk cache.
#[cfg(all(test, target_os = "macos"))]
mod prewarm_to_disk_tests {
    use super::*;

    /// A shader the prewarm left on disk counts as ready (no frame waits for it) while holding
    /// nothing, and its first `native()` reads the entry back without its container; with the
    /// entry gone and no title memory to read the container from again, it is refused.
    #[test]
    fn a_shader_prewarmed_to_disk_is_ready_and_read_back_at_its_first_bind() {
        let dir = std::env::temp_dir().join(format!("victory-to-disk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("entry");
        let made = crate::shader_cache::sample_translation();
        crate::shader_cache::write_entry(&path, &Ok(made.clone()));
        let s = Shader::new("compute", b"not a real container");
        assert!(!s.native_ready());
        // What `prewarm_to_disk` leaves: the entry's path, and a compute container let go.
        s.disk.set(path.clone()).unwrap();
        *s.container.lock().unwrap() = Vec::new();
        assert!(s.native_ready(), "ready while on disk");
        assert!(s.native.get().is_none(), "nothing held");
        assert_eq!(**s.native().unwrap(), made);
        let gone = Shader::new("compute", b"another");
        gone.disk.set(dir.join("missing")).unwrap();
        *gone.container.lock().unwrap() = Vec::new();
        assert!(gone.native().is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A graphics container goes once the folder of kept ones holds it whole, and is read back from
    /// there; one not there, or cut, stays. A kept file damaged since is not taken for it: with no
    /// title memory to read either, there is none.
    #[test]
    fn a_graphics_container_is_let_go_once_kept_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        for stage in ["vertex", "mesh", "pixel"] {
            let bytes = format!("a {stage} container");
            let s = Shader::new(stage, bytes.as_bytes());
            let let_go = |kept| s.let_go_if_kept(&mut s.container.lock().unwrap(), kept);
            let held = || !s.container.lock().unwrap().is_empty();
            let file = dir.join(&s.hash);
            let_go(None);
            let_go(Some(dir));
            assert!(held(), "not kept anywhere");
            let mut flipped = bytes.clone().into_bytes();
            flipped[3] ^= 1;
            for (what, junk) in [("cut short", b"cut".to_vec()), ("zeros", vec![0; bytes.len()]), ("a byte", flipped)] {
                std::fs::write(&file, junk).unwrap();
                // A file already there is not repaired.
                crate::prewarm::keep(dir, &s.hash, bytes.as_bytes());
                let_go(Some(dir));
                assert!(held(), "kept damaged: {what}");
            }
            std::fs::remove_file(&file).unwrap();
            crate::prewarm::keep(dir, &s.hash, bytes.as_bytes());
            let_go(Some(dir));
            assert!(!held(), "let go");
            assert_eq!(s.container_from(Some(dir)).unwrap(), bytes.as_bytes());
            std::fs::write(&file, "x".repeat(bytes.len())).unwrap();
            assert!(s.container_from(Some(dir)).is_err(), "damaged");
            assert!(s.container_from(None).is_err());
            assert!(s.extra_cached(false, 0, [0; 32], None), "nothing to wait for");
            assert!(s.translate_extra(false, 0, [0; 32], None).is_err());
        }
    }

    /// Without a disk cache (unit tests open none) the prewarm to disk declines, keeping the
    /// container: the pool translates and holds the shader as before.
    #[test]
    fn without_a_disk_cache_the_prewarm_to_disk_declines() {
        let s = Shader::new("compute", b"container");
        assert!(!s.prewarm_to_disk());
        assert!(s.disk.get().is_none());
        assert!(!s.native_ready());
        assert!(!s.container.lock().unwrap().is_empty(), "kept for native()");
    }
}
