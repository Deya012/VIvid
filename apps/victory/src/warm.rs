//! The native host's warm-up (`victory translate --cache` on a Mac): the
//! containers earlier runs kept (`victory_gpu::native::shaders::keep`) are
//! translated into the cache a run reads (`<cache>/native-shaders`), by the
//! run's own code, with no title running. It is for the first run after the
//! translator changed, whose cache is empty.
//!
//! It goes from what runs saw, not from the game's files: the title hands the
//! native host pieces and the container is put together there, so a container
//! found in a file has another cache key. Only the plain translation is made
//! (`native::shaders::translate`, what a run's prewarm asks for): the
//! translations a run asks for by how a shader is drawn (rectangle lists,
//! extra parameters, thread counts) and the Metal libraries and pipelines are
//! still the run's.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use victory_gpu::native::shaders;

pub fn native(jobs: Option<usize>) -> anyhow::Result<()> {
    let dir = victory_core::Config::load()?.cache_subdir("native-shaders")?;
    let Some(cache) = victory_gpu::shader_cache::use_native_cache(dir.clone()) else {
        anyhow::bail!("no native shader cache in {}", dir.display());
    };
    victory_gpu::pipeline::use_guessed_dir(cache.join("guessed"));
    let threads =
        jobs.unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()));
    // The graphics pieces runs kept, guessed again as a run would (`pipeline::warm_piece`) and
    // their containers translated: a run's ~14,000 guesses at boot otherwise come back after
    // every translator change. First, as their containers may be new ones.
    let pieces = victory_gpu::pipeline::kept_pieces();
    if !pieces.is_empty() {
        let started = Instant::now();
        let [known, translated, none, damaged] = warm_pieces(&pieces, threads);
        println!(
            "pieces       {} in {:.1} s: {known} already translated, {translated} translated now, {none} no program, {damaged} damaged",
            pieces.len(),
            started.elapsed().as_secs_f64()
        );
    }
    let files = shaders::kept();
    anyhow::ensure!(
        !files.is_empty(),
        "no containers kept in {} yet: run the title once, then warm up after the translator changes",
        dir.join("containers").display()
    );
    let started = Instant::now();
    let [cached, translated, refused, damaged] = translate(&files, threads, true);
    println!("cache        {}", cache.display());
    println!(
        "containers   {} in {:.1} s: {cached} already cached, {translated} translated, {refused} refused, {damaged} damaged",
        files.len(),
        started.elapsed().as_secs_f64()
    );
    for (took, name) in slowest(10) {
        println!("slowest      {:7.1} s  {name}", took.as_secs_f64());
    }
    Ok(())
}

/// How long each translation made by this warm-up took, by container (short hash, and whether
/// it was refused): the few that take minutes are what a translator change should look at.
static TOOK: Mutex<Vec<(Duration, String)>> = Mutex::new(Vec::new());

/// Translates `container` as the run would, noting how long it took. Whether it was refused.
fn translate_timed(container: &[u8]) -> bool {
    let started = Instant::now();
    let refused = shaders::translate(container).is_err();
    let name = format!(
        "{}{}",
        &blake3::hash(container).to_hex()[..16],
        if refused { " (refused)" } else { "" }
    );
    TOOK.lock().unwrap_or_else(|e| e.into_inner()).push((started.elapsed(), name));
    refused
}

/// The `n` slowest translations made so far, slowest first.
fn slowest(n: usize) -> Vec<(Duration, String)> {
    let mut took = TOOK.lock().unwrap_or_else(|e| e.into_inner()).clone();
    took.sort_by(|a, b| b.0.cmp(&a.0));
    took.truncate(n);
    took
}

/// Guesses the kept graphics pieces in `files` on `threads` workers (from the guess cache when
/// there) and translates what they guess to. Returns how many guessed to a container already
/// translated, to one translated now, to no program, and did not read back.
fn warm_pieces(files: &[PathBuf], threads: usize) -> [usize; 4] {
    let counts = [const { AtomicUsize::new(0) }; 4];
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..threads.clamp(1, files.len().max(1)) {
            s.spawn(|| {
                while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let k = match victory_gpu::pipeline::warm_piece(file) {
                        Err(()) => 3,
                        Ok(None) => 2,
                        Ok(Some(container)) if shaders::cached(&container) => 0,
                        Ok(Some(container)) => {
                            translate_timed(&container);
                            1
                        }
                    };
                    counts[k].fetch_add(1, Ordering::Relaxed);
                }
            });
        }
    });
    counts.map(AtomicUsize::into_inner)
}

/// Translates the kept containers in `files` on `threads` workers. Returns
/// how many the cache held already, were translated now, were refused now, and
/// did not read back.
fn translate(files: &[PathBuf], threads: usize, progress: bool) -> [usize; 4] {
    let counts = [const { AtomicUsize::new(0) }; 4];
    let next = AtomicUsize::new(0);
    let started = Instant::now();
    std::thread::scope(|s| {
        let workers: Vec<_> = (0..threads.clamp(1, files.len().max(1)))
            .map(|_| {
                s.spawn(|| {
                    while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let k = match shaders::read_kept(file) {
                            None => 3,
                            Some(container) if shaders::cached(&container) => 0,
                            Some(container) => 1 + usize::from(translate_timed(&container)),
                        };
                        counts[k].fetch_add(1, Ordering::Relaxed);
                    }
                })
            })
            .collect();
        // A line every 10 s: a cold cache takes minutes.
        let mut shown = Instant::now();
        while progress && !workers.iter().all(|w| w.is_finished()) {
            std::thread::sleep(Duration::from_millis(100));
            if shown.elapsed() >= Duration::from_secs(10) {
                shown = Instant::now();
                let done: usize = counts.iter().map(|c| c.load(Ordering::Relaxed)).sum();
                eprintln!("{done} of {} containers, {:.0} s", files.len(), started.elapsed().as_secs_f64());
            }
        }
    });
    counts.map(AtomicUsize::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A container a run kept is, after the warm-up, where the run looks for
    /// its translation; a second warm-up finds it there, and a damaged file
    /// is counted, not translated.
    #[test]
    fn the_warm_up_translates_what_a_run_kept() {
        let dir = std::env::temp_dir().join(format!("victory-warm-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        victory_gpu::shader_cache::use_native_cache(dir.clone()).expect("a cache folder");

        // A synthetic pixel program: v_mov_b32 v0, 1; an export; s_endpgm.
        let code: Vec<u8> = [0x7E00_0281u32, 0xF800_180F, 0x0000_0000, 0xBF81_0000]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect();
        let container =
            victory_shader::emit::graphics::container(victory_shader::HwStage::Ps, &code, &[0; 0x10])
                .unwrap();
        assert!(shaders::kept().is_empty());
        shaders::keep(&container);
        std::fs::write(dir.join("containers").join("00000000000000aa"), b"cut short").unwrap();
        let files = shaders::kept();
        assert_eq!(files.len(), 2);

        assert!(!shaders::cached(&container));
        let [cached, translated, refused, damaged] = translate(&files, 2, false);
        assert_eq!((cached, translated + refused, damaged), (0, 1, 1));
        assert!(shaders::cached(&container), "where a run's `translate` looks");
        assert_eq!(translate(&files, 2, false), [1, 0, 0, 1]);
        // The one translated now is in the slowest list, under its short hash.
        let short = blake3::hash(&container).to_hex()[..16].to_string();
        assert!(slowest(usize::MAX).iter().any(|(_, name)| name.starts_with(&short)), "{:?}", slowest(usize::MAX));

        // A raw graphics piece a run kept is guessed again and its container translated; the
        // second warm-up finds both in the cache, and a damaged piece is counted.
        victory_gpu::pipeline::use_guessed_dir(dir.join("guessed"));
        let other: Vec<u8> = [0x7E00_0282u32, 0xF800_180F, 0x0000_0000, 0xBF81_0000]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect();
        victory_gpu::pipeline::keep_graphics_piece(true, &other, &[0; 0x10], None, None);
        victory_gpu::pipeline::keep_graphics_piece(true, &other, &[0; 0x10], None, None);
        let pieces = victory_gpu::pipeline::kept_pieces();
        assert_eq!(pieces.len(), 1, "a piece is kept once");
        let damaged = pieces[0].with_file_name("0000000000000000000000000000dead");
        std::fs::write(&damaged, b"VGP1 cut short").unwrap();
        let pieces = victory_gpu::pipeline::kept_pieces();
        assert_eq!(warm_pieces(&pieces, 2), [0, 1, 0, 1]);
        assert_eq!(warm_pieces(&pieces, 2), [1, 0, 0, 1]);
        let guessed = std::fs::read_dir(dir.join("guessed")).unwrap().count();
        assert_eq!(guessed, 1, "the guess is kept in the cache folder");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
