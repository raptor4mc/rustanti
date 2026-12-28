// Port of the mesh collector (upstream: src/client/meshgen/collector.{h,cpp}).
// Data-level: buffers are keyed by (texture, material flags, layer) instead of
// GPU material handles, so tests can run headless and assert exact vertices.
//
// SPDX-License-Identifier: LGPL-2.1-or-later

use luanti_map::irr_math::SColor;
use luanti_map::irr_math::{V3f, V2f};
use crate::tile::TileLayer;

/// Port of video::S3DVertex (subset used by mapblock mesh generation).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct S3DVertex {
    pub pos: V3f,
    pub normal: V3f,
    pub color: SColor,
    pub tcoords: V2f,
}

impl S3DVertex {
    pub fn new(pos: V3f, normal: V3f, color: SColor, tcoords: V2f) -> Self {
        S3DVertex {
            pos,
            normal,
            color,
            tcoords,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MeshBufferKey {
    pub texture: String,
    pub material_flags: u32,
    pub layernum: u8,
}

#[derive(Debug, Clone, Default)]
pub struct MeshBuffer {
    pub key: MeshBufferKey,
    pub vertices: Vec<S3DVertex>,
    pub indices: Vec<u16>,
}

/// Port of MeshCollector. Buffers are appended in call order; appending with
/// the same key continues the existing buffer (mirrors upstream grouping).
#[derive(Debug, Default)]
pub struct MeshCollector {
    pub buffers: Vec<MeshBuffer>,
}

impl MeshCollector {
    pub fn append(
        &mut self,
        layer: &TileLayer,
        vertices: &[S3DVertex],
        indices: &[u16],
        layernum: usize,
    ) {
        let key = MeshBufferKey {
            texture: layer.texture.clone(),
            material_flags: layer.material_flags,
            layernum: layernum as u8,
        };
        let pos = self.buffers.iter().position(|b| b.key == key);
        if let Some(pos) = pos {
            let base = self.buffers[pos].vertices.len() as u16;
            let buf = &mut self.buffers[pos];
            buf.vertices.extend_from_slice(vertices);
            buf.indices.extend(indices.iter().map(|i| base + *i));
            return;
        }
        let mut buf = MeshBuffer {
            key,
            vertices: Vec::with_capacity(vertices.len()),
            indices: Vec::with_capacity(indices.len()),
        };
        buf.vertices.extend_from_slice(vertices);
        buf.indices.extend(indices.iter().copied());
        self.buffers.push(buf);
    }

    fn push(&self, buf: &mut MeshBuffer, vertices: &[S3DVertex], indices: &[u16]) {
        let base = buf.vertices.len() as u16;
        buf.vertices.extend_from_slice(vertices);
        buf.indices.extend(indices.iter().map(|i| base + *i));
    }

    /// Total number of indices across all buffers (test convenience).
    pub fn total_index_count(&self) -> usize {
        self.buffers.iter().map(|b| b.indices.len()).sum()
    }
}
