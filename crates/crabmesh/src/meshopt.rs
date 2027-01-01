//! Safe wrappers around the meshopt codecs, for the byte layouts glTF uses.

use meshopt_rs::index::{IndexEncodingVersion, buffer as index, sequence};
use meshopt_rs::vertex::{VertexEncodingVersion, buffer as vertex, filter};

use crate::{Result, err};

pub fn encode_vertices<const N: usize>(vertices: &[[u8; N]]) -> Vec<u8> {
    let mut out = vec![0; vertex::encode_vertex_buffer_bound(vertices.len(), N)];
    let len = vertex::encode_vertex_buffer(&mut out, vertices, VertexEncodingVersion::V0).expect("sized to the bound");
    out.truncate(len);

    out
}

pub fn encode_indices(indices: &[u32], vertex_count: usize) -> Vec<u8> {
    let mut out = vec![0; index::encode_index_buffer_bound(indices.len(), vertex_count)];
    let len = index::encode_index_buffer(&mut out, indices, IndexEncodingVersion::V1).expect("sized to the bound");
    out.truncate(len);

    out
}

/// Decode one EXT_meshopt_compression buffer view to the bytes it stands for.
pub fn decode(data: &[u8], count: usize, stride: usize, mode: &str, filter_name: &str) -> Result<Vec<u8>> {
    // The codec can't shrink data by more than ~1000×. Checked before allocating: count comes from the file.
    let size = count.checked_mul(stride).filter(|s| *s <= data.len().saturating_mul(1100) + 4096);

    if size.is_none() {
        return err("the GLB has an invalid compressed buffer");
    }

    match mode {
        "ATTRIBUTES" => {
            let mut out = decode_vertices(data, count, stride)?;
            apply_filter(&mut out, stride, filter_name)?;

            Ok(out)
        }

        "TRIANGLES" | "INDICES" if matches!(stride, 2 | 4) => {
            let mut out = vec![0u32; count];

            let ok = if mode == "INDICES" {
                sequence::decode_index_sequence(&mut out, data).is_ok()
            } else {
                count % 3 == 0 && index::decode_index_buffer(&mut out, data).is_ok()
            };

            if !ok {
                return err("the GLB has a corrupt index buffer");
            }

            Ok(out.iter().flat_map(|i| i.to_le_bytes().into_iter().take(stride)).collect())
        }

        _ => err("the GLB uses an unknown meshopt mode"),
    }
}

fn decode_vertices(data: &[u8], count: usize, stride: usize) -> Result<Vec<u8>> {
    // The decoder takes the stride as a type, so each possible size needs its own instance.
    macro_rules! by_stride {
        ($($n:literal)*) => {
            match stride {
                $($n => {
                    let mut out = vec![[0u8; $n]; count];

                    vertex::decode_vertex_buffer(&mut out, data).map(|_| out.into_flattened()).ok()
                })*
                _ => return err(format!("the GLB uses an unsupported vertex stride ({stride})")),
            }
        };
    }

    match by_stride!(4 8 12 16 20 24 28 32 36 40 44 48 52 56 60 64) {
        Some(out) => Ok(out),
        None => err("the GLB has a corrupt vertex buffer"),
    }
}

fn apply_filter(bytes: &mut [u8], stride: usize, name: &str) -> Result<()> {
    match (name, stride) {
        ("NONE", _) => {}
        ("OCTAHEDRAL", 4) => filter::decode_filter_oct_8(bytes.as_chunks_mut::<4>().0.iter_mut()),
        ("OCTAHEDRAL", 8) => {
            let mut v: Vec<[u16; 4]> = bytes
                .as_chunks::<8>()
                .0
                .iter()
                .map(|c| std::array::from_fn(|i| u16::from_le_bytes([c[i * 2], c[i * 2 + 1]])))
                .collect();

            filter::decode_filter_oct_16(v.iter_mut());

            for (dst, src) in bytes.as_chunks_mut::<2>().0.iter_mut().zip(v.as_flattened()) {
                *dst = src.to_le_bytes();
            }
        }

        ("EXPONENTIAL", _) => {
            let mut v: Vec<u32> = bytes.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)).collect();
            filter::decode_filter_exp(v.iter_mut());

            for (dst, src) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(v) {
                *dst = src.to_le_bytes();
            }
        }

        _ => return err(format!("the GLB uses an unsupported meshopt filter ({name})")),
    }

    Ok(())
}
