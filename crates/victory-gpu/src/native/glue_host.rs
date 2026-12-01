//! `VICTORY_NATIVE_HOST_THREAD=1`: submissions, queue signals and queue waits run on one host
//! thread ("victory native submit"), in the order the title made them. `ExecuteCommandLists`
//! copies its lists' segments under `TITLE` and returns; the host thread then runs the rest of the
//! submission (texture probes and sync, encoding, commit) while the title's thread goes on.
//! Whatever the title does that the submissions before it must not see waits until every posted
//! job ran ([`drain`]): a present, a CPU signal (it may rewind a fence), a resource, descriptor heap,
//! pipeline, queue or fence made or released, a page remap.
//!
//! A thread that would post more than [`LIMIT`] jobs ahead waits for room, without `TITLE`. The title's
//! deferred memory is never freed on the host thread: that runs a hook of the title's.
//!
//! Off by default: then nothing here runs and nothing is posted.
//!
//! Ported from BareMetalVI 602650a23 (Demir Bülbüloğlu), which drains at presents, queue releases
//! and page remaps only, reads a fence's first value on the host thread and goes on after a job
//! that panicked.

use super::*;
use std::sync::mpsc::{Receiver, Sender};

/// Whether submissions are posted to the host thread (read once).
pub(super) fn on() -> bool {
    #[cfg(test)]
    if tests::FORCED.get() {
        return true;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("VICTORY_NATIVE_HOST_THREAD").as_deref() == Ok("1");
        if on {
            tracing::info!("VICTORY_NATIVE_HOST_THREAD=1: submissions run on the host thread");
        }
        on
    })
}

/// What a submission takes from the title's state when the title makes it: its lists' segments,
/// and the textures recorded work drew into by then ([`DREW`]). Touched only under `TITLE`.
pub(super) struct Copied {
    pub(super) segments: Vec<(super::super::list::NativeList<Metal>, Vec<Wait>)>,
    pub(super) drew: std::collections::BTreeSet<usize>,
}

/// A value that only `TITLE`'s holder touches (the `Rc`s of copied segments), sent along with a
/// job that uses and drops it only under `TITLE`.
pub(super) struct UnderTitle<T>(pub(super) T);
// SAFETY: see above; the job is the only user, and it uses and drops the value under `TITLE`.
unsafe impl<T> Send for UnderTitle<T> {}

type Job = Box<dyn FnOnce() + Send>;

/// Jobs that may wait to run before a thread that posts waits for room: about two frames of
/// submissions with their signals (the bound BareMetalVI 09ee364f0, lakshan, gives its queue). Threads
/// that find room at once may each go one past it.
const LIMIT: usize = 96;

/// One thread that runs jobs in the order they were posted.
struct Worker {
    jobs: Mutex<Sender<Job>>,
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    /// Jobs posted and not yet finished.
    pending: Mutex<usize>,
    /// Told at each job that ends.
    ended: std::sync::Condvar,
}

impl Worker {
    fn new(ended: fn()) -> Self {
        let (jobs, posted) = std::sync::mpsc::channel();
        let shared = Arc::new(Shared::default());
        let on_thread = shared.clone();
        std::thread::Builder::new()
            .name("victory native submit".into())
            .spawn(move || run(posted, &on_thread, ended))
            .expect("the submission thread");
        Self { jobs: Mutex::new(jobs), shared }
    }

    /// Waits while [`LIMIT`] jobs wait to run. Never called with `TITLE` held, which they take.
    fn room(&self) {
        self.wait_until(LIMIT - 1);
    }

    /// Runs `job` after every job posted before it. The count and the queue change together, so a
    /// drain that begins after this returns waits for the job. Never waits: it may be called under
    /// `TITLE`.
    fn post(&self, job: Job) {
        #[cfg(test)]
        tests::POSTED_HELD.set(HELD_HERE.get());
        let jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        *self.shared.pending.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        jobs.send(job).expect("the submission thread runs");
    }

    /// Waits until every posted job ran; returns at once on the host thread itself.
    fn drain(&self) {
        if !on_host_thread() {
            self.wait_until(0);
        }
    }

    /// Waits until at most `left` posted jobs have not finished.
    fn wait_until(&self, left: usize) {
        #[cfg(test)]
        assert!(!HELD_HERE.get(), "waits for jobs that take TITLE, with TITLE held");
        let mut pending = self.shared.pending.lock().unwrap_or_else(|e| e.into_inner());
        while *pending > left {
            pending = self.shared.ended.wait(pending).unwrap_or_else(|e| e.into_inner());
        }
    }
}

fn run(posted: Receiver<Job>, shared: &Shared, ended: fn()) {
    ON_HOST_THREAD.set(true);
    for job in posted {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).is_err() {
            // The submission is lost, and what waits for its signals would wait for good.
            ended();
        }
        let mut pending = shared.pending.lock().unwrap_or_else(|e| e.into_inner());
        *pending -= 1;
        drop(pending);
        shared.ended.notify_all();
    }
}

thread_local! {
    static ON_HOST_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the calling thread is the host thread (its jobs call the same entry points).
pub(super) fn on_host_thread() -> bool {
    ON_HOST_THREAD.get()
}

fn worker() -> &'static Worker {
    static WORKER: OnceLock<Worker> = OnceLock::new();
    WORKER.get_or_init(|| {
        Worker::new(|| {
            tracing::error!("a posted submission panicked");
            std::process::abort();
        })
    })
}

/// Waits until every posted job has run. Never called with `TITLE` held, which the jobs take: only
/// before a caller takes it itself.
pub(crate) fn drain() {
    if on() {
        worker().drain();
    }
}

/// `ExecuteCommandLists`: the lists' segments are copied now (the title may reset and record the
/// lists again at once) and the rest of the submission is posted. False when the caller must submit
/// itself (the switch off, or no host GPU).
pub(super) fn post_submit(queue: This, lists: &[This]) -> bool {
    if !on() || on_host_thread() {
        return false;
    }
    worker().room();
    let queue = queue as usize;
    // Posted under the lock the copy is made under: another thread's submission that took no
    // textures drawn because this one had must not run before it.
    with_title_kind(Metric::HoldSubmit, |t| {
        let copied = UnderTitle(copy(t, lists));
        worker().post(Box::new(move || submit_from(queue as This, &[], Some(copied))));
    })
    .is_some()
}

/// What a submission of `lists` takes from the title's state, under `TITLE`.
fn copy(t: &MetalTitle, lists: &[This]) -> Copied {
    let mut segments = Vec::new();
    for &l in lists.iter().filter(|l| !l.is_null()) {
        segments.extend(crate::list::native(l).lock().unwrap_or_else(|e| e.into_inner()).segments(t));
    }
    Copied { segments, drew: take_drew() }
}

/// A queue signal or wait: posted in order with the submissions, or run now (the switch off, or on
/// the host thread already).
pub(super) fn post_queue_op(op: impl FnOnce() + Send + 'static) {
    if !on() || on_host_thread() {
        op();
    } else {
        worker().room();
        worker().post(Box::new(op));
    }
}

#[cfg(test)]
pub(super) mod tests {
    use crate::object::slot;
    use super::*;

    thread_local! {
        /// Whether `TITLE` was held at this thread's last post.
        pub(super) static POSTED_HELD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// Turns the switch on for the calling test's thread.
        pub(super) static FORCED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    #[test]
    fn jobs_run_in_the_order_they_were_posted_and_a_drain_waits_for_them() {
        let w = Worker::new(|| ());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (open, gate) = std::sync::mpsc::channel::<()>();
        w.post(Box::new(move || gate.recv().unwrap()));
        for i in 0..64 {
            let seen = seen.clone();
            w.post(Box::new(move || {
                assert!(on_host_thread());
                seen.lock().unwrap().push(i);
            }));
        }
        assert!(seen.lock().unwrap().is_empty(), "nothing runs past the first job");
        open.send(()).unwrap();
        w.drain();
        assert_eq!(*seen.lock().unwrap(), (0..64).collect::<Vec<_>>());
        assert!(!on_host_thread());
    }

    /// Threads that post at once: each one's jobs keep their order, and a thread's drain waits for
    /// what it posted whatever the others do.
    #[test]
    fn each_threads_jobs_keep_their_order_and_its_drain_waits_for_them() {
        let w = Worker::new(|| ());
        let seen = Mutex::new(Vec::new());
        let seen: &'static Mutex<Vec<(u32, u32)>> = Box::leak(Box::new(seen));
        std::thread::scope(|s| {
            for thread in 0..8u32 {
                let w = &w;
                s.spawn(move || {
                    for round in 0..50u32 {
                        for i in 0..4 {
                            w.post(Box::new(move || seen.lock().unwrap().push((thread, round * 4 + i))));
                        }
                        w.drain();
                        let mine: Vec<u32> = seen.lock().unwrap().iter().filter(|s| s.0 == thread).map(|s| s.1).collect();
                        assert_eq!(mine, (0..round * 4 + 4).collect::<Vec<_>>(), "thread {thread}");
                    }
                });
            }
        });
        assert_eq!(seen.lock().unwrap().len(), 8 * 50 * 4);
    }

    #[test]
    fn a_job_may_drain_and_one_that_panics_is_told() {
        static ENDED: AtomicBool = AtomicBool::new(false);
        let w: &'static Worker = Box::leak(Box::new(Worker::new(|| ENDED.store(true, Ordering::SeqCst))));
        w.post(Box::new(|| w.drain()));
        w.drain();
        assert!(!ENDED.load(Ordering::SeqCst));
        w.post(Box::new(|| panic!("a lost submission")));
        w.drain();
        assert!(ENDED.load(Ordering::SeqCst));
    }

    /// A host texture of 16 by 16 in title memory, a list that clears it, and what it holds now.
    struct Target {
        texture: This,
        heap: This,
        _pool: crate::native::tests::Pool,
    }

    impl Target {
        fn new(id: usize) -> Option<Self> {
            let pool = crate::native::tests::texture_tests::pool(id, 8)?;
            let texture = crate::resource::test_texture_at(pool.va(0), (16, 16), 1, 28, victory_formats::texture::Swizzle::SW_64KB_S.0, 1);
            let heap = crate::descriptor::test_heap(false, 4);
            crate::descriptor::create_rtv(std::ptr::null(), texture, std::ptr::null(), Self::view(heap));
            Some(Self { texture, heap, _pool: pool })
        }
        fn view(heap: This) -> u64 {
            slot::<extern "system" fn(This) -> u64>(heap, 0x48)(heap)
        }
        fn clear(&self, list: This, color: [f32; 4]) {
            let handle = Self::view(self.heap);
            slot::<extern "system" fn(This, u32, *const u64, i32, *const u64)>(list, 0x190)(list, 1, &handle, 0, std::ptr::null());
            slot::<extern "system" fn(This, u64, *const [f32; 4], u32, *const u8)>(list, 0x1a0)(list, handle, &color, 0, std::ptr::null());
            assert_eq!(slot::<extern "system" fn(This) -> i32>(list, 0x48)(list), 0);
        }
        fn texel(&self) -> [u8; 4] {
            crate::native::tests::texture_tests::read_mip(self.texture as usize, 0, 16, 16)[..4].try_into().unwrap()
        }
    }

    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
    const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

    fn fence() -> This {
        let mut f = std::ptr::null();
        crate::fence::create(std::ptr::null(), 0, 0, &crate::fence::FENCE_IIDS[0], &mut f);
        f
    }
    fn reached(f: This) -> u64 {
        slot::<extern "system" fn(This) -> u64>(f, 0x40)(f)
    }
    fn wait(f: This, value: u64) {
        assert_eq!(slot::<extern "system" fn(This, u64, *mut std::ffi::c_void) -> i32>(f, 0x48)(f, value, std::ptr::null_mut()), 0);
    }

    fn post(w: &Worker, queue: This, list: This) {
        let copied = with_title(|t| UnderTitle(copy(t, &[list]))).unwrap();
        let queue = queue as usize;
        w.post(Box::new(move || submit_from(queue as This, &[], Some(copied))));
    }

    fn post_signal(w: &Worker, queue: This, f: This, value: u64) {
        let (queue, f) = (queue as usize, f as usize);
        w.post(Box::new(move || queue_signal(queue as This, f as This, value)));
    }

    /// The title resets a submitted list and records it again while the submission waits on the
    /// host thread: what it submitted runs, then its signal, and not what it recorded since.
    #[test]
    fn a_posted_submission_runs_what_the_list_held_and_its_signal_stays_behind_it() {
        let Some(target) = Target::new(9701) else { return };
        let w = Worker::new(|| ());
        let (q, f) = (crate::queue::test_queue(false), fence());
        let list = crate::list::test_list(false, std::ptr::null());
        target.clear(list, RED);
        let (open, gate) = std::sync::mpsc::channel::<()>();
        w.post(Box::new(move || gate.recv().unwrap()));
        post(&w, q, list);
        reset_list(list);
        target.clear(list, BLUE);
        post_signal(&w, q, f, 1);
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(reached(f), 0, "signalled before the work it stands behind");
        open.send(()).unwrap();
        w.drain();
        wait(f, 1);
        assert_eq!(target.texel(), [255, 0, 0, 255], "what the list held when it was submitted");
        post(&w, q, list);
        post_signal(&w, q, f, 2);
        w.drain();
        wait(f, 2);
        assert_eq!(target.texel(), [0, 0, 255, 255], "what it was recorded with since");
    }

    /// Two title threads record, post, signal and record again without waiting for the host thread,
    /// each on a queue, list and target of its own: each round's texels are its own last clear.
    #[test]
    fn threads_that_record_while_their_submissions_run_see_their_own_work() {
        let (Some(a), Some(b)) = (Target::new(9702), Target::new(9703)) else { return };
        let w = Worker::new(|| ());
        struct Job(Target);
        // SAFETY: addresses of title objects, which any title thread may use.
        unsafe impl Send for Job {}
        std::thread::scope(|s| {
            for target in [Job(a), Job(b)] {
                let w = &w;
                s.spawn(move || {
                    let Job(target) = { target };
                    let (q, f) = (crate::queue::test_queue(false), fence());
                    let list = crate::list::test_list(false, std::ptr::null());
                    for round in 0..30u64 {
                        for (n, color) in [RED, BLUE, if round % 2 == 0 { RED } else { BLUE }].into_iter().enumerate() {
                            reset_list(list);
                            target.clear(list, color);
                            post(w, q, list);
                            post_signal(w, q, f, round * 3 + n as u64 + 1);
                        }
                        reset_list(list);
                        wait(f, round * 3 + 3);
                        let want = if round % 2 == 0 { [255, 0, 0, 255] } else { [0, 0, 255, 255] };
                        assert_eq!(target.texel(), want, "round {round}");
                    }
                    w.drain();
                });
            }
        });
    }

    /// Holds the host thread of the process until it is dropped or opened.
    fn hold() -> std::sync::mpsc::Sender<()> {
        let (open, gate) = std::sync::mpsc::channel::<()>();
        worker().post(Box::new(move || drop(gate.recv())));
        open
    }

    /// Tests that hold the process's host thread run one at a time.
    static HELD: Mutex<()> = Mutex::new(());

    struct Forced;
    impl Forced {
        fn new() -> Self {
            FORCED.set(true);
            Self
        }
    }
    impl Drop for Forced {
        fn drop(&mut self) {
            FORCED.set(false);
        }
    }

    /// The same as above through the title's own calls: `ExecuteCommandLists` and the queue's
    /// `Signal` return with the host thread held, and run in order when it goes on.
    #[test]
    fn the_titles_calls_return_before_the_work_and_keep_its_order() {
        let Some(target) = Target::new(9704) else { return };
        let _held = HELD.lock().unwrap_or_else(|e| e.into_inner());
        let (q, f) = (crate::queue::test_queue(false), fence());
        let list = crate::list::test_list(false, std::ptr::null());
        target.clear(list, RED);
        let _on = Forced::new();
        let open = hold();
        slot::<extern "system" fn(This, u32, *const This)>(q, 0x50)(q, 1, &list);
        reset_list(list);
        target.clear(list, BLUE);
        slot::<extern "system" fn(This, This, u64) -> i32>(q, 0x70)(q, f, 1);
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(reached(f), 0, "signalled before the work it stands behind");
        open.send(()).unwrap();
        drain();
        wait(f, 1);
        assert_eq!(target.texel(), [255, 0, 0, 255], "what the list held when it was submitted");
    }

    /// Every call the submissions before it must not see waits for them.
    #[test]
    fn what_posted_work_must_not_see_waits_for_it() {
        let Some(target) = Target::new(9705) else { return };
        let _held = HELD.lock().unwrap_or_else(|e| e.into_inner());
        let _on = Forced::new();
        let f = fence();
        // Keys no object has: nothing is found to forget.
        let none = 0x10 as This;
        let memory = || release_memory(crate::resource::RawMemory::zeroed_with_drop(65536, 65536, || ()));
        let calls: [(&str, &dyn Fn()); 11] = [
            ("release_memory", &memory),
            ("present", &|| present(none, &[])),
            ("fence_signal", &|| drop(fence_signal(f, 1))),
            ("fence_released", &|| fence_released(none)),
            ("queue_released", &|| queue_released(none)),
            ("pipeline_released", &|| pipeline_released(none)),
            ("resource_released", &|| resource_released(none)),
            ("heap_released", &|| heap_released(0x10)),
            ("texture_created", &|| texture_created(target.texture)),
            ("buffer_created", &|| buffer_created(none, 0, 0, false)),
            ("page remap", &|| drop(crate::queue::test_copy_page_mappings())),
        ];
        for (name, call) in calls {
            let ran = Arc::new(AtomicBool::new(false));
            let open = hold();
            let told = ran.clone();
            worker().post(Box::new(move || told.store(true, Ordering::SeqCst)));
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(20));
                let _ = open.send(());
            });
            call();
            assert!(ran.load(Ordering::SeqCst), "{name} did not wait");
        }
    }

    /// A submission takes what was drawn into before it, not what is recorded while it waits.
    #[test]
    #[ignore = "any other test's submission takes what this one drew: run it alone"]
    fn a_waiting_submission_leaves_what_is_drawn_after_it() {
        let (Some(first), Some(second)) = (Target::new(9706), Target::new(9707)) else { return };
        let _held = HELD.lock().unwrap_or_else(|e| e.into_inner());
        let q = crate::queue::test_queue(false);
        let (a, b) = (crate::list::test_list(false, std::ptr::null()), crate::list::test_list(false, std::ptr::null()));
        let _on = Forced::new();
        first.clear(a, RED);
        let open = hold();
        slot::<extern "system" fn(This, u32, *const This)>(q, 0x50)(q, 1, &a);
        second.clear(b, BLUE);
        open.send(()).unwrap();
        drain();
        let left = DREW.lock().unwrap().clone();
        assert!(left.contains(&(second.texture as usize)), "taken by the submission before it");
        assert!(!left.contains(&(first.texture as usize)), "its own was not taken");
    }

    /// A submission is posted under the lock its copy was made under, so two threads' submissions
    /// run in the order they took what was drawn.
    #[test]
    fn a_submission_is_posted_under_the_lock_it_was_copied_under() {
        let Some(target) = Target::new(9708) else { return };
        let _held = HELD.lock().unwrap_or_else(|e| e.into_inner());
        let q = crate::queue::test_queue(false);
        let list = crate::list::test_list(false, std::ptr::null());
        target.clear(list, RED);
        let _on = Forced::new();
        POSTED_HELD.set(false);
        slot::<extern "system" fn(This, u32, *const This)>(q, 0x50)(q, 1, &list);
        assert!(POSTED_HELD.get(), "another thread may post between the copy and this");
        drain();
    }

    /// A thread that posts past the limit waits, with `TITLE` free, until a job ends.
    #[test]
    fn a_full_queue_makes_its_poster_wait_without_the_lock() {
        if with_title(|_| ()).is_none() {
            return;
        }
        let _held = HELD.lock().unwrap_or_else(|e| e.into_inner());
        let open = hold();
        let posted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let ran = Arc::new(Mutex::new(Vec::new()));
        let (count, log) = (posted.clone(), ran.clone());
        let poster = std::thread::spawn(move || {
            FORCED.set(true);
            for n in 0..LIMIT + 20 {
                let log = log.clone();
                post_queue_op(move || log.lock().unwrap().push(n));
                count.fetch_add(1, Ordering::SeqCst);
            }
        });
        let start = std::time::Instant::now();
        // The job that holds the thread is one of them.
        while posted.load(Ordering::SeqCst) < LIMIT - 1 && start.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        let at_limit = posted.load(Ordering::SeqCst);
        with_title(|_| ());
        open.send(()).unwrap();
        poster.join().unwrap();
        worker().drain();
        assert_eq!(at_limit, LIMIT - 1, "jobs posted ahead");
        assert_eq!(*ran.lock().unwrap(), (0..LIMIT + 20).collect::<Vec<_>>());
    }

    /// From session 6's review: no lock a posted job takes frees the title's deferred memory there,
    /// and a lock the title's thread takes does.
    #[test]
    fn a_posted_job_never_frees_title_memory() {
        use victory_backend::backend::ComputeBackend;
        for kind in [Metric::HoldSubmit, Metric::HoldSync, Metric::HoldFence] {
            let Some((queue, gate, done)) = with_title(|t| {
                (t.host.backend.create_queue().unwrap(), t.host.backend.create_fence(0).unwrap(), t.host.backend.create_fence(0).unwrap())
            }) else {
                return;
            };
            let by = Arc::new(Mutex::new(None));
            let freed = by.clone();
            let raw = crate::resource::RawMemory::zeroed_with_drop(65536, 65536, move || *freed.lock().unwrap() = Some(on_host_thread()));
            let at = raw.address();
            const KEY: usize = 0x7200_BEEF;
            with_title_kind(Metric::HoldResource, |t| {
                t.host.register_own_buffer(KEY, at, 65536);
                let mut list = crate::native::list::NativeList::default();
                list.copy_buffer_region(at + 64, at, 16);
                t.host.execute(&queue, &[&list], &[(&gate, 1)], &[(&done, 1)]).unwrap();
                t.host.release_resource(KEY);
            });
            release_memory(raw);
            assert!(by.lock().unwrap().is_none(), "the GPU still reads it");
            with_title(|t| {
                t.host.backend.signal(&gate, 1);
                assert!(t.host.backend.wait(&done, 1, 10_000));
            });
            let w = Worker::new(|| ());
            // Until it is ready to go (or another test's lock took it).
            let start = std::time::Instant::now();
            loop {
                w.post(Box::new(move || drop(with_title_kind(kind, |_| ()))));
                w.drain();
                let ready = with_title(|t| t.host.has_ready_memory_for_test()).unwrap();
                if ready || by.lock().unwrap().is_some() || start.elapsed().as_secs() > 5 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            w.post(Box::new(move || drop(with_title_kind(kind, |_| ()))));
            w.drain();
            assert_ne!(*by.lock().unwrap(), Some(true), "freed on the host thread");
            let start = std::time::Instant::now();
            while by.lock().unwrap().is_none() && start.elapsed().as_secs() < 5 {
                with_title_kind(kind, |_| ());
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert_eq!(*by.lock().unwrap(), Some(false), "freed by a title thread's lock");
        }
    }
}
