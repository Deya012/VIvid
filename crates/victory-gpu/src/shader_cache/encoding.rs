//! The format of a translation cache entry: `encode` and `decode` of a translation, sealed by
//! its blake3 sum. Only this file goes into the cache's key (`ENCODING` in `shader_cache.rs`): a
//! change here changes what an entry is and must start the cache afresh, while the rest of the
//! cache (folders, pruning, logging, which builds are kept) can change without emptying it.

use victory_shader::emit::{BufferBinding, HeapIndexSource, HostShader, ScalarSource, StaticSampler, UserData};
use victory_shader::{HwStage, RootType};

pub(super) const MAGIC: &[u8; 4] = b"VSH3";
/// A container that does not translate: the reason follows.
pub(super) const REFUSED: &[u8; 4] = b"VSHE";
pub(super) const STAGES: [HwStage; 8] = [
    HwStage::Ls,
    HwStage::Hs,
    HwStage::Es,
    HwStage::Gs,
    HwStage::Vs,
    HwStage::Ps,
    HwStage::Ms,
    HwStage::Cs,
];

pub(super) fn root_code(r: RootType) -> u32 {
    match r {
        RootType::Constants => 0,
        RootType::Descriptor => 1,
        RootType::Table => 2,
        RootType::ImmediateSampler => 3,
        RootType::ResourceHeap => 4,
        RootType::SamplerHeap => 5,
        RootType::Other(x) => 6 + x,
    }
}

pub(super) fn root_type(code: u32) -> RootType {
    match code {
        0 => RootType::Constants,
        1 => RootType::Descriptor,
        2 => RootType::Table,
        3 => RootType::ImmediateSampler,
        4 => RootType::ResourceHeap,
        5 => RootType::SamplerHeap,
        x => RootType::Other(x - 6),
    }
}

/// Little-endian words and length-prefixed lists; a refusal is its
/// reason's text.
pub(super) fn encode(translation: &Result<HostShader, String>) -> Vec<u8> {
    let s = match translation {
        Ok(s) => s,
        Err(reason) => return [REFUSED.as_slice(), reason.as_bytes()].concat(),
    };
    // Every field by name: a field added to `HostShader` must be added here
    // (and to `decode`).
    let HostShader {
        stage,
        dxil,
        user_data,
        samplers,
        static_samplers,
        root_cbvs,
        root_srvs,
        root_uavs,
        memory,
        memory_writes,
        view_addresses,
        heap,
        heap_writes,
        view_marks,
        splits,
        table_entries,
        root_srv_bytes,
        heap_index_sources,
        half_views,
        rect_vertex_ids,
        memory_misses,
    } = s;
    let mut out = MAGIC.to_vec();
    let word = |out: &mut Vec<u8>, v: u32| out.extend(v.to_le_bytes());
    let stage = STAGES.iter().position(|x| x == stage).unwrap_or(0) as u32;
    word(&mut out, stage);
    word(&mut out, dxil.len() as u32);
    out.extend(dxil);
    word(&mut out, user_data.len() as u32);
    for u in user_data {
        for v in [u.index, u32::from(u.slot), root_code(u.root), u.dword] {
            word(&mut out, v);
        }
    }
    word(&mut out, samplers.len() as u32);
    for sampler in samplers {
        for &v in sampler {
            word(&mut out, v);
        }
    }
    word(&mut out, static_samplers.len() as u32);
    for t in static_samplers {
        let [u, v, w] = t.address;
        let words = [
            t.filter,
            u,
            v,
            w,
            t.mip_lod_bias.to_bits(),
            t.max_anisotropy,
            t.comparison,
            t.border,
            t.min_lod.to_bits(),
            t.max_lod.to_bits(),
        ];
        for v in words {
            word(&mut out, v);
        }
    }
    for slots in [root_cbvs, root_srvs, root_uavs] {
        word(&mut out, slots.len() as u32);
        out.extend(slots);
    }
    word(
        &mut out,
        u32::from(*memory)
            | u32::from(*memory_writes) << 1
            | u32::from(*view_addresses) << 2
            | u32::from(*heap) << 3
            | u32::from(*heap_writes) << 4
            | u32::from(*view_marks) << 5
            | u32::from(*rect_vertex_ids) << 6
            | u32::from(*memory_misses) << 7,
    );
    word(&mut out, splits.len() as u32);
    for &(a, b) in splits {
        word(&mut out, a);
        word(&mut out, b);
    }
    word(&mut out, table_entries.len() as u32);
    for &(slot, n) in table_entries {
        word(&mut out, u32::from(slot));
        word(&mut out, n);
    }
    word(&mut out, root_srv_bytes.len() as u32);
    for &(slot, end) in root_srv_bytes {
        word(&mut out, u32::from(slot));
        word(&mut out, end);
    }
    let encode_binding = |out: &mut Vec<u8>, b: BufferBinding| match b {
        BufferBinding::Table {
            slot,
            table_offset_dwords,
        } => {
            word(out, 0);
            word(out, u32::from(slot));
            word(out, table_offset_dwords);
        }
        BufferBinding::RootDescriptor { slot } => {
            word(out, 1);
            word(out, u32::from(slot));
        }
    };
    let encode_scalar = |out: &mut Vec<u8>, sc: ScalarSource| match sc {
        ScalarSource::Const(v) => {
            word(out, 0);
            word(out, v);
        }
        ScalarSource::BufferWord {
            binding,
            byte_offset,
        } => {
            word(out, 1);
            encode_binding(out, binding);
            word(out, byte_offset);
        }
        ScalarSource::RootConstant { slot, dword } => {
            word(out, 2);
            word(out, u32::from(slot));
            word(out, dword);
        }
    };
    word(&mut out, heap_index_sources.len() as u32);
    for src in heap_index_sources {
        match *src {
            HeapIndexSource::CbvWord {
                binding,
                byte_offset,
                index_offset,
            } => {
                word(&mut out, 0);
                encode_binding(&mut out, binding);
                word(&mut out, byte_offset);
                word(&mut out, index_offset);
            }
            HeapIndexSource::StructuredLoopField {
                buffer,
                stride,
                field_byte_offset,
                start,
                end,
                end_is_count,
                inclusive_extra,
                index_offset,
            } => {
                word(&mut out, 1);
                encode_binding(&mut out, buffer);
                word(&mut out, stride.unwrap_or(0));
                word(&mut out, field_byte_offset);
                encode_scalar(&mut out, start);
                encode_scalar(&mut out, end);
                word(&mut out, u32::from(end_is_count));
                word(&mut out, inclusive_extra);
                word(&mut out, index_offset);
            }
        }
    }
    word(&mut out, half_views.len() as u32);
    for &(slot, dword) in half_views {
        word(&mut out, u32::from(slot));
        word(&mut out, dword);
    }
    out
}

/// An entry: the blake3 sum of the encoding, then the encoding.
pub(super) fn seal(encoding: Vec<u8>) -> Vec<u8> {
    [blake3::hash(&encoding).as_bytes().as_slice(), &encoding].concat()
}

/// The encoding in an entry; `None` if the sum does not match (a damaged or cut-short file).
pub(super) fn unseal(entry: &[u8]) -> Option<&[u8]> {
    let (sum, encoding) = entry.split_at_checked(32)?;
    (blake3::hash(encoding).as_bytes() == sum).then_some(encoding)
}

pub(super) fn decode(bytes: &[u8]) -> Option<Result<HostShader, String>> {
    struct Reader<'a>(&'a [u8]);
    impl<'a> Reader<'a> {
        fn take(&mut self, n: usize) -> Option<&'a [u8]> {
            let (head, rest) = self.0.split_at_checked(n)?;
            self.0 = rest;
            Some(head)
        }
        fn word(&mut self) -> Option<u32> {
            Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
        }
        fn list(&mut self) -> Option<Vec<u8>> {
            let n = self.word()? as usize;
            Some(self.take(n)?.to_vec())
        }
    }
    if let Some(reason) = bytes.strip_prefix(REFUSED) {
        return Some(Err(String::from_utf8(reason.to_vec()).ok()?));
    }
    let mut r = Reader(bytes);
    if r.take(4)? != MAGIC {
        return None;
    }
    let stage = *STAGES.get(r.word()? as usize)?;
    let dxil = r.list()?;
    let n = r.word()? as usize;
    let mut user_data = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        user_data.push(UserData {
            index: r.word()?,
            slot: u8::try_from(r.word()?).ok()?,
            root: root_type(r.word()?),
            dword: r.word()?,
        });
    }
    let n = r.word()? as usize;
    let mut samplers = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        samplers.push([r.word()?, r.word()?, r.word()?, r.word()?]);
    }
    let n = r.word()? as usize;
    let mut static_samplers = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        static_samplers.push(StaticSampler {
            filter: r.word()?,
            address: [r.word()?, r.word()?, r.word()?],
            mip_lod_bias: f32::from_bits(r.word()?),
            max_anisotropy: r.word()?,
            comparison: r.word()?,
            border: r.word()?,
            min_lod: f32::from_bits(r.word()?),
            max_lod: f32::from_bits(r.word()?),
        });
    }
    let root_cbvs = r.list()?;
    let root_srvs = r.list()?;
    let root_uavs = r.list()?;
    let memory = r.word()?;
    let n = r.word()? as usize;
    let mut splits = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        splits.push((r.word()?, r.word()?));
    }
    let n = r.word()? as usize;
    let mut table_entries = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        table_entries.push((u8::try_from(r.word()?).ok()?, r.word()?));
    }
    let n = r.word()? as usize;
    let mut root_srv_bytes = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        root_srv_bytes.push((u8::try_from(r.word()?).ok()?, r.word()?));
    }
    let decode_binding = |r: &mut Reader<'_>| -> Option<BufferBinding> {
        match r.word()? {
            0 => Some(BufferBinding::Table {
                slot: u8::try_from(r.word()?).ok()?,
                table_offset_dwords: r.word()?,
            }),
            1 => Some(BufferBinding::RootDescriptor {
                slot: u8::try_from(r.word()?).ok()?,
            }),
            _ => None,
        }
    };
    let decode_scalar = |r: &mut Reader<'_>| -> Option<ScalarSource> {
        match r.word()? {
            0 => Some(ScalarSource::Const(r.word()?)),
            1 => Some(ScalarSource::BufferWord {
                binding: decode_binding(r)?,
                byte_offset: r.word()?,
            }),
            2 => Some(ScalarSource::RootConstant {
                slot: u8::try_from(r.word()?).ok()?,
                dword: r.word()?,
            }),
            _ => None,
        }
    };
    let n = r.word()? as usize;
    let mut heap_index_sources = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        let src = match r.word()? {
            0 => HeapIndexSource::CbvWord {
                binding: decode_binding(&mut r)?,
                byte_offset: r.word()?,
                index_offset: r.word()?,
            },
            1 => {
                let buffer = decode_binding(&mut r)?;
                let stride = match r.word()? {
                    0 => None,
                    s => Some(s),
                };
                let field_byte_offset = r.word()?;
                let start = decode_scalar(&mut r)?;
                let end = decode_scalar(&mut r)?;
                let end_is_count = match r.word()? {
                    0 => false,
                    1 => true,
                    _ => return None,
                };
                let inclusive_extra = r.word()?;
                let index_offset = r.word()?;
                HeapIndexSource::StructuredLoopField {
                    buffer,
                    stride,
                    field_byte_offset,
                    start,
                    end,
                    end_is_count,
                    inclusive_extra,
                    index_offset,
                }
            }
            _ => return None,
        };
        heap_index_sources.push(src);
    }
    let n = r.word()? as usize;
    let mut half_views = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        half_views.push((u8::try_from(r.word()?).ok()?, r.word()?));
    }
    r.0.is_empty().then_some(Ok(HostShader {
        splits,
        table_entries,
        root_srv_bytes,
        heap_index_sources,
        half_views,
        stage,
        dxil,
        user_data,
        samplers,
        static_samplers,
        root_cbvs,
        root_srvs,
        root_uavs,
        memory: memory & 1 != 0,
        memory_writes: memory & 2 != 0,
        view_addresses: memory & 4 != 0,
        heap: memory & 8 != 0,
        heap_writes: memory & 16 != 0,
        view_marks: memory & 32 != 0,
        rect_vertex_ids: memory & 64 != 0,
        memory_misses: memory & 128 != 0,
    }))
}
