//! A stand-in for the indirect light the title traces rays for (after MetalVI's Lead B,
//! `backend/metal_ambient.rs`, GPL-3.0, and upstream `ambient.rs`).
//!
//! With the ray-tracing structure builder off ([`super::shaders::builder_runs`]) the title's rays
//! find nothing, and its program that resolves the diffuse light of its screen probes
//! (`CS_ScreenProbes_TemporalResolve_*`) leaves no light and, in blocks of tiles, what the probes'
//! memory held: the dark, blotched characters and interiors. Right after such a dispatch the host
//! writes a constant light into the image it wrote: root parameter 1, dword 176 of its table (entry
//! 22), an R32_UINT texture holding R9G9B9E5, which other passes read through an R9G9B9E5 view.
//!
//! The native host's containers carry no program names (MetalVI finds the program by its name, on
//! the Wine path), so the image itself says which dispatches to follow: the unordered access view
//! at that place names a 2D R32_UINT texture the title also views as R9G9B9E5 (the alias
//! [`super::textures`] makes, `Title::shared`). At 1080p those are two 640x360 textures (the
//! resolve's output and its history) and a 2048x512 one.
//!
//! The light is written as a copy, ordered after the dispatch, from memory of the host's own
//! filled with the packed value (one copy per texture size): no kernel of ours.
//!
//! `VICTORY_AMBIENT=constant:<level>` turns it on: the colour is `(1, 0.98, 0.94) * level`
//! (MetalVI's level, 0.3). Off by default: in the game (integ 46e2eadc, 720p, the prison yard) the
//! image test above matched at least ten compute programs, the engine keeping much of its light in
//! R9G9B9E5 (853x480 and 1024x1024 textures among them), and the constant over all of them washed
//! the whole scene out. `VICTORY_AMBIENT_SHADERS=<hash>,...` (16-digit compute shader hashes)
//! limits it to those programs, to find the resolve's. It steps aside while the builder runs
//! (`VICTORY_BVH_BUILDER=1`).

use super::glue::{MetalList, MetalTitle};
use std::sync::{Mutex, OnceLock};

/// Where the resolve writes its light: root parameter and entry of its table (dword 176, eight
/// dwords an entry).
pub(crate) const LIGHT: (usize, usize) = (1, 176 / 8);

/// The tint of the constant (upstream's).
pub(crate) const TINT: [f32; 3] = [1.0, 0.98, 0.94];

/// DXGI formats: the texture's (`R32_UINT`) and the view's that marks it (`R9G9B9E5_SHAREDEXP`).
const R32_UINT: u32 = 42;
const R9G9B9E5: u32 = 67;

/// What `VICTORY_AMBIENT` asks for: the level, or `None` for off (unset, `0`, `off`).
pub(crate) fn parse(set: Option<&str>) -> Option<f32> {
    match set.map(str::trim) {
        None | Some("" | "0" | "off") => None,
        Some(v) => v.strip_prefix("constant:").and_then(|t| t.trim().parse::<f32>().ok()).filter(|l| l.is_finite() && *l > 0.0),
    }
}

/// `VICTORY_AMBIENT_SHADERS`: the compute shader hashes the stand-in follows; empty, any program
/// whose image matches.
fn shaders() -> &'static [String] {
    static LIST: OnceLock<Vec<String>> = OnceLock::new();
    LIST.get_or_init(|| crate::pipeline::parse_skip_hashes(&std::env::var("VICTORY_AMBIENT_SHADERS").unwrap_or_default()).into_iter().collect())
}

/// The constant's level if the stand-in is on: asked for, and the title's rays find nothing.
fn level() -> Option<f32> {
    static LEVEL: OnceLock<Option<f32>> = OnceLock::new();
    *LEVEL.get_or_init(|| {
        let raw = std::env::var("VICTORY_AMBIENT").ok();
        let level = parse(raw.as_deref());
        if level.is_none() && raw.as_deref().is_some_and(|v| !matches!(v.trim(), "" | "0" | "off")) {
            tracing::warn!(value = raw.as_deref().unwrap_or(""), "VICTORY_AMBIENT: expected constant:<level>, 0 or off; left off");
        }
        let level = level.filter(|_| !super::shaders::builder_runs());
        if let Some(level) = level {
            tracing::info!(level, "ambient stand-in for the screen probes' light (VICTORY_AMBIENT=0 turns it off)");
        }
        level
    })
}

/// R9G9B9E5 as the upstream HLSL `pack` makes it.
pub(crate) fn pack_rgb9e5(c: [f32; 3]) -> u32 {
    let c = c.map(|v| v.clamp(0.0, 65408.0));
    let top = c[0].max(c[1]).max(c[2]);
    let mut e = ((top.max(1e-9).log2().floor() as i32) + 16).clamp(0, 31);
    let mut scale = ((24 - e) as f32).exp2();
    if top * scale >= 511.5 {
        e = (e + 1).min(31);
        scale = ((24 - e) as f32).exp2();
    }
    let m = c.map(|v| ((v * scale + 0.5) as u32).min(511));
    m[0] | m[1] << 9 | m[2] << 18 | (e as u32) << 27
}

/// The unpacked colour of [`pack_rgb9e5`]'s words.
#[cfg(test)]
pub(crate) fn unpack_rgb9e5(v: u32) -> [f32; 3] {
    let scale = ((v >> 27) as f32 - 24.0).exp2();
    [(v & 511) as f32 * scale, ((v >> 9) & 511) as f32 * scale, ((v >> 18) & 511) as f32 * scale]
}

/// Memory of the host's own holding `words` copies of `value`, aligned to 16 KiB at both ends (a
/// wrap of host memory covers whole 16 KiB pages), registered with the host as an own buffer the
/// first time: its address. One per size and value, kept for the run.
pub(crate) fn filled(t: &MetalTitle, words: usize, value: u32) -> Option<u64> {
    const PAGE: usize = 1 << 14;
    static MADE: Mutex<Vec<(usize, u32, u64)>> = Mutex::new(Vec::new());
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&(_, _, at)) = made.iter().find(|&&(n, v, _)| n == words && v == value) {
        return Some(at);
    }
    let len = (words * 4).next_multiple_of(PAGE);
    // SAFETY: fresh memory of our own, kept for the run.
    let raw = unsafe { victory_platform::mem::alloc(None, len + PAGE, victory_platform::mem::Protect::READ_WRITE) }.ok()?;
    let at = (raw as usize).next_multiple_of(PAGE);
    // SAFETY: `len` bytes from `at` lie inside the `len + PAGE` just allocated.
    let memory = unsafe { std::slice::from_raw_parts_mut(at as *mut u32, len / 4) };
    memory.fill(value);
    t.host.register_own_buffer(at, at as u64, len as u64);
    made.push((words, value, at as u64));
    Some(at as u64)
}

/// After a compute dispatch recorded in `l`: if the stand-in is on, for a program
/// `VICTORY_AMBIENT_SHADERS` names (or any, without the list), [`write`].
pub(crate) fn after_dispatch(t: &mut MetalTitle, l: &mut MetalList) {
    let Some(level) = level() else { return };
    let list = shaders();
    if !list.is_empty() && !super::glue::stage_hashes(l.pipeline).iter().any(|h| list.iter().any(|s| h.ends_with(s.as_str()))) {
        return;
    }
    write(t, l, level);
}

/// If the unordered access view at [`LIGHT`] of `l`'s compute tables names a 2D R32_UINT texture
/// the title also views as R9G9B9E5, the constant light of `level` is copied into the view's
/// level and slice, ordered after what `l` recorded so far.
pub(crate) fn write(t: &mut MetalTitle, l: &mut MetalList, level: f32) {
    let Some((heap, first)) = l.list.compute_table(LIGHT.0) else { return };
    if heap.kind != victory_backend::resources::HeapKind::Resource || first + LIGHT.1 >= heap.count {
        return;
    }
    let slot = heap.start + ((first + LIGHT.1) * 32) as u64;
    let Some(crate::descriptor::View::Unordered(key, _, desc)) = crate::descriptor::view(slot) else { return };
    if !t.shared.get(&key).is_some_and(|views| views.iter().any(|(_, _, i)| i.format == R9G9B9E5)) {
        return;
    }
    let Some(info) = crate::resource::texture_info(key as crate::object::This) else { return };
    // A 2D view (dimension 4: mip slice in word 2) or 2D array (5: mip, first slice in words 2-3).
    let (mip, slice) = match desc {
        Some(d) if d[1] == 4 => (d[2] as usize, 0),
        Some(d) if d[1] == 5 => (d[2] as usize, d[3] as usize),
        Some(_) => return,
        None => (0, 0),
    };
    if info.format != R32_UINT || mip >= 16 {
        return;
    }
    let (w, h) = (((info.width as usize) >> mip).max(1), ((info.height as usize) >> mip).max(1));
    let Some(texture) = t.texture_of(key) else { return };
    let value = pack_rgb9e5(TINT.map(|c| c * level));
    let Some(src) = filled(t, w * h, value) else { return };
    l.list.copy_buffer_to_texture(src, w * h * 4, w * 4, w * h * 4, [w, h, 1], &texture, mip, slice, [0, 0, 0]);
    // The copy is a GPU write: no sync fills the texture from title memory over it afterwards (the
    // resolve's own write makes it the GPU's too, at the submission; this does not wait for that).
    t.gpu_written(key);
    static SEEN: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.len() < 16 && !seen.contains(&key) {
        seen.push(key);
        tracing::info!(shader = ?super::glue::stage_hashes(l.pipeline), texture = format!("{key:#x}"), w, h, mip, slice, value = format!("{value:#010x}"), "ambient stand-in written after a dispatch (first for this texture)");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_reads_a_level_or_off() {
        assert_eq!(parse(None), None, "off unless asked for");
        assert_eq!(parse(Some("")), None);
        assert_eq!(parse(Some("constant:0.5")), Some(0.5));
        assert_eq!(parse(Some(" constant: 1 ")), Some(1.0));
        assert_eq!(parse(Some("0")), None);
        assert_eq!(parse(Some("off")), None);
        assert_eq!(parse(Some("constant:-1")), None);
        assert_eq!(parse(Some("estimate")), None);
    }

    /// The packed constant comes back as the colour, within R9G9B9E5's precision.
    #[test]
    fn the_constant_packs_as_rgb9e5() {
        for level in [0.3f32, 1.0, 0.05, 4.0] {
            let c = TINT.map(|x| x * level);
            let back = unpack_rgb9e5(pack_rgb9e5(c));
            for k in 0..3 {
                assert!((back[k] - c[k]).abs() <= c[k] / 256.0 + 1e-6, "level {level} channel {k}: {} for {}", back[k], c[k]);
            }
        }
        assert_eq!(pack_rgb9e5([0.0; 3]) & 0x7ff_ffff, 0);
    }
}
