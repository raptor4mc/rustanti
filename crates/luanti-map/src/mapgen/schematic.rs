//! 1:1 port of `mg_schematic.cpp`/`mg_schematic.h` (upstream:
//! luanti-master/src/mapgen/mg_schematic.{h,cpp}).
//!
//! Snapshot notes:
//! - The `param0 > 0xFFF` quirk does **not** exist in this snapshot (verified);
//!   only the `content_width == 1` / `param0 > 0x7F` quirk inside
//!   `MapNode::deSerializeBulk` applies (already ported in `mapnode.rs`).
//! - `DECO_PLACE_CENTER_*` handling lives here (`place_on_vmanip`), matching
//!   upstream `Schematic::placeOnVManip` in mg_schematic.cpp.
//!
//! SPDX-License-Identifier: LGPL-2.1-or-later

use std::collections::HashMap;
use std::sync::Arc;
use std::path::Path;

use crate::irr_math::V3s16;
use crate::mapgen::mg_decoration::{
    DECO_PLACE_CENTER_X, DECO_PLACE_CENTER_Y, DECO_PLACE_CENTER_Z,
};
use crate::mapnode::{ContentT, MapNode, Rotation, CONTENT_AIR, CONTENT_IGNORE};
use crate::nodedef::NodeDefManager;
use crate::serialization::{
    compress, decompress, Reader, SerializationError, Writer,
};
use crate::voxel::{VoxelArea, VoxelManipulator};
use luanti_util::numeric::myrand_range_i;

/*
    Minetest Schematic File Format

    All values are stored in big-endian byte order.
    [u32] signature: 'MTSM'
    [u16] version: 4
    [u16] size X
    [u16] size Y
    [u16] size Z
    For each Y:
        [u8] slice probability value
    [Name-ID table] Name ID Mapping Table
        [u16] name-id count
        For each name-id mapping:
            [u16] name length
            [u8[]] name
    ZLib deflated {
    For each node in schematic:  (for z, y, x)
        [u16] content
    For each node in schematic:
        [u8] param1
          bit 0-6: probability
          bit 7:   specific node force placement
    For each node in schematic:
        [u8] param2
    }

    Version changes:
    1 - Initial version
    2 - Fixed messy never/always place; 0 probability is now never, 0xFF is always
    3 - Added y-slice probabilities; this allows for variable height structures
    4 - Compressed range of node occurrence prob., added per-node force placement bit
*/

/// Schematic constants
pub const MTSCHEM_FILE_SIGNATURE: u32 = 0x4d54534d; // 'MTSM'
pub const MTSCHEM_FILE_VER_HIGHEST_READ: u16 = 4;
pub const MTSCHEM_FILE_VER_HIGHEST_WRITE: u16 = 4;
/// Fixed serialization version for schematics since these still need to use Zlib
pub const MTSCHEM_MAPNODE_SER_FMT_VER: u8 = 28;

pub const MTSCHEM_PROB_MASK: u8 = 0x7F;

pub const MTSCHEM_PROB_NEVER: u8 = 0x00;
pub const MTSCHEM_PROB_ALWAYS: u8 = 0x7F;
pub const MTSCHEM_PROB_ALWAYS_OLD: u8 = 0xFF;

pub const MTSCHEM_FORCE_PLACE: u8 = 0x80;

/// Upstream `Schematic` (`ObjDef`/`NodeResolver` infrastructure is not part of
/// this snapshot; the condensed name list `m_nodenames` and `resolve_done`
/// stand in for the node resolver).
#[derive(Clone, Default)]
pub struct Schematic {
    pub m_nodenames: Vec<String>,
    pub c_nodes: Vec<ContentT>,
    pub flags: u32,
    pub size: V3s16,
    pub schemdata: Vec<MapNode>,
    pub slice_probs: Vec<u8>,
    pub resolve_done: bool,
    /// Upstream `m_ndef`: `Arc` stand-in for the non-owning
    /// `const NodeDefManager *` (the crate forbids `unsafe`).
    pub ndef: Option<Arc<NodeDefManager>>,
}

impl Schematic {
    /// Effective (rotated) size — upstream computes this inline in
    /// `placeOnVManip`/`placeOnMap`.
    pub fn effective_size(&self, rot: Rotation) -> V3s16 {
        if rot == Rotation::Rotate90 || rot == Rotation::Rotate270 {
            V3s16::new(self.size.z, self.size.y, self.size.x)
        } else {
            self.size
        }
    }

    fn nodecount(&self) -> usize {
        self.size.x as usize * self.size.y as usize * self.size.z as usize
    }

    /// Upstream `Schematic::resolveNodeNames` — unfolds the condensed ID layout
    /// using the locally resolved mapping (`c_nodes`).
    pub fn resolve_node_names(&mut self) {
        self.c_nodes.clear();
        self.c_nodes = self
            .m_nodenames
            .iter()
            .map(|_| CONTENT_AIR) // placeholder; real resolution needs a NodeDefManager
            .collect();

        let bufsize = self.nodecount();
        for i in 0..bufsize {
            let c_original = self.schemdata[i].param0;
            if c_original as usize >= self.c_nodes.len() {
                // errorstream << "Corrupt schematic."
                eprintln!(
                    "Corrupt schematic. name=\"unnamed\" at index {}", i
                );
                self.schemdata[i].param0 = 0;
            }
            // Unfold condensed ID layout to content_t
            self.schemdata[i].param0 = self.c_nodes[c_original as usize];
        }
    }

    /// Upstream `Schematic::blitToVManip`.
    pub fn blit_to_vmanip(
        &self,
        vm: &mut VoxelManipulator,
        p: V3s16,
        rot: Rotation,
        force_place: bool,
    ) {
        // sanity_check(m_ndef != NULL)
        let ndef: &NodeDefManager = match &self.ndef {
            Some(arc) => arc.as_ref(),
            None => panic!("Schematic: ndef not set"),
        };
        let xstride: i32 = 1;
        let ystride: i32 = self.size.x as i32;
        let zstride: i32 = self.size.x as i32 * self.size.y as i32;

        let mut sx: i32 = self.size.x as i32;
        let sy: i32 = self.size.y as i32;
        let mut sz: i32 = self.size.z as i32;

        let i_start: i32;
        let i_step_x: i32;
        let i_step_z: i32;
        match rot {
            Rotation::Rotate90 => {
                i_start = sx - 1;
                i_step_x = zstride;
                i_step_z = -xstride;
                std::mem::swap(&mut sx, &mut sz);
            }
            Rotation::Rotate180 => {
                i_start = zstride * (sz - 1) + sx - 1;
                i_step_x = -xstride;
                i_step_z = -zstride;
            }
            Rotation::Rotate270 => {
                i_start = zstride * (sz - 1);
                i_step_x = -zstride;
                i_step_z = xstride;
                std::mem::swap(&mut sx, &mut sz);
            }
            _ => {
                i_start = 0;
                i_step_x = xstride;
                i_step_z = zstride;
            }
        }
        // upstream: `const s16 i_start = i_start;` rebinds the mutable temp
        // to immutable; later code never mutates it, so no rebind is needed.

        let mut y_map = p.y;
        for _y in 0..sy {
            if (self.slice_probs[_y as usize] != MTSCHEM_PROB_ALWAYS)
                && (self.slice_probs[_y as usize]
                    <= myrand_range_i(1, MTSCHEM_PROB_ALWAYS as i32) as u8)
            {
                y_map += 1;
                continue;
            }

            for z in 0..sz {
                let mut i = z * i_step_z + _y * ystride + i_start;
                for _x in 0..sx {
                    let pos = V3s16::new(p.x + _x as i16, y_map, p.z + z as i16);
                    if !vm.m_area.contains(pos) {
                        i += i_step_x;
                        continue;
                    }

                    let node = &self.schemdata[i as usize];
                    if node.param0 == CONTENT_IGNORE {
                        i += i_step_x;
                        continue;
                    }

                    let placement_prob = node.param1 & MTSCHEM_PROB_MASK;
                    let force_place_node = node.param1 & MTSCHEM_FORCE_PLACE != 0;

                    if placement_prob == MTSCHEM_PROB_NEVER {
                        i += i_step_x;
                        continue;
                    }

                    let vi = vm.m_area.index_p(pos);
                    if !force_place && !force_place_node {
                        let c = vm.m_data[vi as usize].param0;
                        if c != CONTENT_AIR && c != CONTENT_IGNORE {
                            i += i_step_x;
                            continue;
                        }
                    }

                    if (placement_prob != MTSCHEM_PROB_ALWAYS)
                        && (placement_prob
                            <= myrand_range_i(1, MTSCHEM_PROB_ALWAYS as i32) as u8)
                    {
                        i += i_step_x;
                        continue;
                    }

                    let mut new_node = self.schemdata[i as usize];
                    new_node.param1 = 0;
                    if rot != Rotation::Rotate0 {
                        new_node.rotate_along_y_axis(ndef, rot);
                    }
                    vm.m_data[vi as usize] = new_node;

                    i += i_step_x;
                }
            }
            y_map += 1;
        }
    }

    /// Upstream `Schematic::placeOnVManip` — includes the `DECO_PLACE_CENTER_*`
    /// handling (which in upstream lives in mg_schematic.cpp).
    pub fn place_on_vmanip(
        &self,
        vm: &mut VoxelManipulator,
        p: V3s16,
        flags: u32,
        rot: Rotation,
        force_place: bool,
    ) -> bool {
        //// Determine effective rotation and effective schematic dimensions
        let mut rot = rot;
        if rot == Rotation::RotateRand {
            rot = match myrand_range_i(0, 3) {
                1 => Rotation::Rotate90,
                2 => Rotation::Rotate180,
                3 => Rotation::Rotate270,
                _ => Rotation::Rotate0,
            };
        }

        let s = self.effective_size(rot);

        //// Adjust placement position if necessary
        let mut p = p;
        if (flags & DECO_PLACE_CENTER_X) != 0 {
            p.x -= (s.x - 1) / 2;
        }
        if (flags & DECO_PLACE_CENTER_Y) != 0 {
            p.y -= (s.y - 1) / 2;
        }
        if (flags & DECO_PLACE_CENTER_Z) != 0 {
            p.z -= (s.z - 1) / 2;
        }

        self.blit_to_vmanip(vm, p, rot, force_place);

        vm.m_area
            .contains_area(VoxelArea::new(
                p,
                V3s16::new(p.x + s.x - 1, p.y + s.y - 1, p.z + s.z - 1),
            ))
    }

    /// Upstream `Schematic::deserializeFromMts` — over a byte buffer instead of
    /// a `std::istream`.
    pub fn deserialize_from_mts(&mut self, data: &[u8]) -> Result<(), SerializationError> {
        let mut is = Reader::new(data);
        let mut cignore = CONTENT_IGNORE;
        let mut have_cignore = false;

        //// Read signature
        let signature = is.read_u32()?;
        if signature != MTSCHEM_FILE_SIGNATURE {
            eprintln!("deserialize_from_mts: invalid schematic file");
            return Err(SerializationError::Serialization(
                "invalid schematic file".into(),
            ));
        }

        //// Read version
        let version = is.read_u16()?;
        if version > MTSCHEM_FILE_VER_HIGHEST_READ {
            eprintln!("deserialize_from_mts: unsupported schematic file version");
            return Err(SerializationError::Serialization(
                "unsupported schematic file version".into(),
            ));
        }

        //// Read size
        let sx = is.read_s16()?;
        let sy = is.read_s16()?;
        let sz = is.read_s16()?;
        self.size = V3s16::new(sx, sy, sz);

        //// Read Y-slice probability values
        self.slice_probs = vec![0u8; self.size.y as usize];
        for y in 0..self.size.y as usize {
            self.slice_probs[y] = if version >= 3 {
                is.read_u8()?
            } else {
                MTSCHEM_PROB_ALWAYS_OLD
            };
        }

        //// Read node names
        let nidmapcount = is.read_u16()?;
        for i in 0..nidmapcount {
            let name = is.read_string16()?;

            // Instances of "ignore" from v1 are converted to air (and instances
            // are fixed to have MTSCHEM_PROB_NEVER later on).
            if name == "ignore" {
                cignore = i;
                have_cignore = true;
                self.m_nodenames.push("air".to_string());
            } else {
                self.m_nodenames.push(name);
            }
        }

        //// Read node data
        let nodecount = self.nodecount();
        self.schemdata = vec![MapNode::default(); nodecount];

        let rest = is.take(is.remaining())?;
        let (bulk, _consumed) = decompress(rest, MTSCHEM_MAPNODE_SER_FMT_VER)?;
        let mut d_ss = Reader::new(&bulk);
        MapNode::de_serialize_bulk(
            &mut d_ss,
            MTSCHEM_MAPNODE_SER_FMT_VER as i32,
            &mut self.schemdata,
            nodecount as u32,
            2,
            2,
        )?;

        // Fix probability values for nodes that were ignore; removed in v2
        if version < 2 {
            for node in self.schemdata.iter_mut().take(nodecount) {
                if node.param1 == 0 {
                    node.param1 = MTSCHEM_PROB_ALWAYS_OLD;
                }
                if have_cignore && node.param0 == cignore {
                    node.param1 = MTSCHEM_PROB_NEVER;
                }
            }
        }

        // Fix probability values for probability range truncation introduced in v4
        if version < 4 {
            for y in 0..self.size.y as usize {
                self.slice_probs[y] >>= 1;
            }
            for node in self.schemdata.iter_mut().take(nodecount) {
                node.param1 >>= 1;
            }
        }

        Ok(())
    }

    /// Upstream `Schematic::serializeToMts` — returns the byte buffer instead
    /// of writing to an `std::ostream`.
    pub fn serialize_to_mts(&self) -> Result<Vec<u8>, SerializationError> {
        // Nodes must not be resolved (-> condensed)
        // checking here is not possible because "schemdata" might be temporary.

        let mut ss = Writer::new();
        ss.write_u32(MTSCHEM_FILE_SIGNATURE); // signature
        ss.write_u16(MTSCHEM_FILE_VER_HIGHEST_WRITE); // version
        ss.write_s16(self.size.x); // schematic size
        ss.write_s16(self.size.y);
        ss.write_s16(self.size.z);

        for y in 0..self.size.y as usize {
            // Y slice probabilities
            ss.write_u8(self.slice_probs[y]);
        }

        ss.write_u16(self.m_nodenames.len() as u16); // name count
        for name in &self.m_nodenames {
            ss.write_string16(name); // node names
        }

        // compressed bulk node data
        let buf = MapNode::serialize_bulk(
            MTSCHEM_MAPNODE_SER_FMT_VER as i32,
            &self.schemdata,
            self.nodecount() as u32,
            2,
            2,
            false,
        )?;
        let compressed = compress(&buf, MTSCHEM_MAPNODE_SER_FMT_VER, -1)?;
        ss.buf.extend_from_slice(&compressed);

        Ok(ss.into_bytes())
    }

    /// Upstream `Schematic::serializeToLua`.
    pub fn serialize_to_lua(
        &self,
        use_comments: bool,
        indent_spaces: u32,
        ndef: Option<&NodeDefManager>,
    ) -> Result<String, SerializationError> {
        let indent = if indent_spaces > 0 {
            " ".repeat(indent_spaces as usize)
        } else {
            String::from("\t")
        };

        let resolve_done = self.resolve_done;
        if resolve_done && ndef.is_none() {
            panic!("serialize_to_lua: NodeDefManager is required");
        }

        let mut ss = String::new();

        //// Write header
        ss.push_str("schematic = {\n");
        ss.push_str(&format!(
            "{}size = {{x={}, y={}, z={}}},\n",
            indent, self.size.x, self.size.y, self.size.z
        ));

        //// Write y-slice probabilities
        ss.push_str(&format!("{}yslice_prob = {{\n", indent));
        for y in 0..self.size.y as usize {
            let probability = self.slice_probs[y] & MTSCHEM_PROB_MASK;
            ss.push_str(&format!(
                "{0}{0}{{ypos={1}, prob={2}}},\n",
                indent,
                y,
                (probability as u16) * 2
            ));
        }
        ss.push_str(&format!("{}}},\n", indent));

        //// Write node data
        ss.push_str(&format!("{}data = {{\n", indent));

        let mut i = 0usize;
        for z in 0..self.size.z as u16 {
            for y in 0..self.size.y as u16 {
                if use_comments {
                    ss.push_str(&format!("\n{0}{0}-- z={1}, y={2}\n", indent, z, y));
                }

                for _x in 0..self.size.x as u16 {
                    let node = &self.schemdata[i];
                    let probability = node.param1 & MTSCHEM_PROB_MASK;
                    let force_place = node.param1 & MTSCHEM_FORCE_PLACE != 0;
                    let c = node.param0;

                    ss.push_str(&format!("{}{}{{name=\"", indent, indent));

                    if !resolve_done {
                        // Prior node resolving (eg. direct schematic load)
                        let name = match self.m_nodenames.get(c as usize) {
                            Some(n) => n,
                            None => panic!("serialize_to_lua: Invalid node list"),
                        };
                        ss.push_str(name);
                    } else {
                        // After node resolving (eg. biome decoration)
                        ss.push_str(&ndef.map(|n| n.get(c).name.clone()).unwrap_or_default());
                    }

                    ss.push_str(&format!(
                        "\", prob={}, param2={}",
                        (probability as u16) * 2,
                        node.param2
                    ));

                    if force_place {
                        ss.push_str(", force_place=true");
                    }

                    ss.push_str("},\n");
                    i += 1;
                }
            }
        }

        ss.push_str(&format!("{}}},\n", indent));
        ss.push_str("}\n");

        Ok(ss)
    }

    /// Upstream `Schematic::loadSchematicFromFile` (without the
    /// NodeDefManager resolve hook, which is not part of this snapshot).
    pub fn load_schematic_from_file(
        &mut self,
        filename: &Path,
        ndef: Option<Arc<NodeDefManager>>,
        replace_names: Option<&HashMap<String, String>>,
    ) -> Result<(), SerializationError> {
        if self.ndef.is_none() {
            self.ndef = ndef;
        }
        let data = std::fs::read(filename).map_err(|e| {
            SerializationError::Serialization(format!("cannot open schematic file: {e}"))
        })?;

        self.deserialize_from_mts(&data)?;

        if let Some(replace_names) = replace_names {
            for node_name in self.m_nodenames.iter_mut() {
                if let Some(replacement) = replace_names.get(node_name) {
                    *node_name = replacement.clone();
                }
            }
        }

        Ok(())
    }

    /// Upstream `Schematic::saveSchematicToFile` (condense step requires a
    /// `NodeDefManager` when the schematic was already resolved).
    pub fn save_schematic_to_file(
        &self,
        filename: &Path,
        ndef: Option<&NodeDefManager>,
    ) -> Result<(), SerializationError> {
        let needs_condense = self.resolve_done;

        let schem: &Schematic;
        let mut condensed;
        if needs_condense {
            let ndef = match ndef {
                Some(n) => n,
                None => {
                    return Err(SerializationError::Serialization(
                        "save_schematic_to_file: NodeDefManager required".into(),
                    ))
                }
            };
            condensed = self.clone();
            condensed.condense_content_ids(ndef);
            schem = &condensed;
        } else {
            schem = self;
        }

        let buf = schem.serialize_to_mts()?;
        std::fs::write(filename, &buf).map_err(|e| {
            SerializationError::Serialization(format!("cannot write schematic file: {e}"))
        })?;

        Ok(())
    }

    /// Upstream `Schematic::applyProbabilities`.
    pub fn apply_probabilities(
        &mut self,
        p0: V3s16,
        plist: &[(V3s16, u8)],
        splist: &[(i16, u8)],
    ) {
        let zstride = self.size.y as usize * self.size.x as usize;
        let volume = zstride * self.size.z as usize;
        for (p, prob) in plist {
            let p = V3s16::new(p.x - p0.x, p.y - p0.y, p.z - p0.z);
            let index = p.z as i64 * zstride as i64 + p.y as i64 * self.size.x as i64 + p.x as i64;
            if index >= 0 && (index as u64) < volume as u64 {
                let index = index as usize;
                self.schemdata[index].param1 = *prob;

                // trim unnecessary node names from schematic
                if *prob == MTSCHEM_PROB_NEVER {
                    self.schemdata[index].param0 = CONTENT_AIR;
                }
            }
        }

        for (slice, prob) in splist {
            if *slice >= 0 && (*slice as usize) < self.size.y as usize {
                self.slice_probs[*slice as usize] = *prob;
            }
        }
    }

    /// Upstream `Schematic::condenseContentIds`.
    pub fn condense_content_ids(&mut self, ndef: &NodeDefManager) {
        let mut nodeidmap: HashMap<ContentT, ContentT> = HashMap::new();
        let mut numids: ContentT = 0;

        // Reset node resolve fields (upstream NodeResolver::reset clears the
        // condensed name list as well).
        self.m_nodenames.clear();
        self.resolve_done = false;

        let nodecount = self.nodecount();
        for i in 0..nodecount {
            let id;
            let c = self.schemdata[i].param0;

            match nodeidmap.get(&c) {
                Some(existing) => {
                    id = *existing;
                }
                None => {
                    id = numids;
                    numids += 1;

                    self.m_nodenames.push(ndef.get(c).name.clone());
                    nodeidmap.insert(c, id);
                }
            }
            self.schemdata[i].param0 = id;
        }
    }
}

/// Upstream `SchematicManager` — snapshot port holds schematics directly; the
/// `clear()` dangling-reference dance for decorations is not applicable.
#[derive(Default)]
pub struct SchematicManager {
    pub schematics: Vec<Schematic>,
}

impl SchematicManager {
    pub fn clear(&mut self) {
        self.schematics.clear();
    }
}
