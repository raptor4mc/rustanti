//! Voxel area and manipulator (upstream: src/voxel.{h,cpp}).

use crate::irr_math::{V3s16, V3s32};
use crate::mapnode::{MapNode, CONTENT_AIR, CONTENT_IGNORE};
use crate::nodedef::NodeDefManager;

/// `emerge_time` debug counter (upstream extern u64 emerge_time)
pub static EMERGE_TIME: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub const VOXELFLAG_NO_DATA: u8 = 1 << 0; // no data about that node
pub const VOXELFLAG_CHECKED1: u8 = 1 << 1; // Algorithm-dependent
pub const VOXELFLAG_CHECKED2: u8 = 1 << 2; // Algorithm-dependent
pub const VOXELFLAG_CHECKED3: u8 = 1 << 3; // Algorithm-dependent
pub const VOXELFLAG_CHECKED4: u8 = 1 << 4; // Algorithm-dependent

/// This class resembles aabbox3d<s16> a lot, but has inclusive
/// edges for saner handling of integer sizes
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoxelArea {
    /// Minimum edge of the area (inclusive)
    pub min_edge: V3s16,
    /// Maximum edge of the area (inclusive)
    pub max_edge: V3s16,
    m_cache_extent: V3s32,
}

const MAX_EXTENT: i32 = i16::MAX as i32 - i16::MIN as i32 + 1;

impl Default for VoxelArea {
    fn default() -> Self {
        // Starts as zero sized. Note upstream quirk: MinEdge defaults to
        // (1,1,1), MaxEdge to (0,0,0), giving an empty extent.
        VoxelArea {
            min_edge: V3s16::new(1, 1, 1),
            max_edge: V3s16::new(0, 0, 0),
            m_cache_extent: V3s32::new(0, 0, 0),
        }
    }
}

impl VoxelArea {
    pub fn new(min_edge: V3s16, max_edge: V3s16) -> Self {
        let mut a = VoxelArea {
            min_edge,
            max_edge,
            m_cache_extent: V3s32::default(),
        };
        a.cache_extent();
        a
    }

    pub fn from_point(p: V3s16) -> Self {
        VoxelArea::new(p, p)
    }

    /*
        Modifying methods
    */

    pub fn add_area(&mut self, a: VoxelArea) {
        if self.has_empty_extent() {
            *self = a;
            return;
        }
        if a.min_edge.x < self.min_edge.x {
            self.min_edge.x = a.min_edge.x;
        }
        if a.min_edge.y < self.min_edge.y {
            self.min_edge.y = a.min_edge.y;
        }
        if a.min_edge.z < self.min_edge.z {
            self.min_edge.z = a.min_edge.z;
        }
        if a.max_edge.x > self.max_edge.x {
            self.max_edge.x = a.max_edge.x;
        }
        if a.max_edge.y > self.max_edge.y {
            self.max_edge.y = a.max_edge.y;
        }
        if a.max_edge.z > self.max_edge.z {
            self.max_edge.z = a.max_edge.z;
        }
        self.cache_extent();
    }

    pub fn add_point(&mut self, p: V3s16) {
        if self.has_empty_extent() {
            self.min_edge = p;
            self.max_edge = p;
            self.cache_extent();
            return;
        }
        if p.x < self.min_edge.x {
            self.min_edge.x = p.x;
        }
        if p.y < self.min_edge.y {
            self.min_edge.y = p.y;
        }
        if p.z < self.min_edge.z {
            self.min_edge.z = p.z;
        }
        if p.x > self.max_edge.x {
            self.max_edge.x = p.x;
        }
        if p.y > self.max_edge.y {
            self.max_edge.y = p.y;
        }
        if p.z > self.max_edge.z {
            self.max_edge.z = p.z;
        }
        self.cache_extent();
    }

    /// Pad with d nodes
    pub fn pad(&mut self, d: V3s16) {
        self.min_edge = V3s16::wrapping_sub(self.min_edge, d);
        self.max_edge = V3s16::wrapping_add(self.max_edge, d);
        self.cache_extent();
    }

    /*
        const methods
    */

    pub fn get_extent(&self) -> V3s32 {
        self.m_cache_extent
    }

    pub fn has_empty_extent(&self) -> bool {
        self.m_cache_extent.x == 0 || self.m_cache_extent.y == 0 || self.m_cache_extent.z == 0
    }

    pub fn get_volume(&self) -> u32 {
        // FIXME: possible integer overflow here (upstream quirk, wrapping in
        // release C++ builds; mirrored with wrapping_mul)
        (self.m_cache_extent.x as u32)
            .wrapping_mul(self.m_cache_extent.y as u32)
            .wrapping_mul(self.m_cache_extent.z as u32)
    }

    pub fn contains_area(&self, a: VoxelArea) -> bool {
        // No area contains an empty area
        // NOTE: Algorithms depend on this, so do not change.
        if a.has_empty_extent() {
            return false;
        }
        a.min_edge.x >= self.min_edge.x
            && a.max_edge.x <= self.max_edge.x
            && a.min_edge.y >= self.min_edge.y
            && a.max_edge.y <= self.max_edge.y
            && a.min_edge.z >= self.min_edge.z
            && a.max_edge.z <= self.max_edge.z
    }

    pub fn contains(&self, p: V3s16) -> bool {
        p.x >= self.min_edge.x
            && p.x <= self.max_edge.x
            && p.y >= self.min_edge.y
            && p.y <= self.max_edge.y
            && p.z >= self.min_edge.z
            && p.z <= self.max_edge.z
    }

    pub fn contains_i(&self, i: i32) -> bool {
        i >= 0 && (i as u32) < self.get_volume()
    }

    /// Returns the intersection of this area and `a`.
    pub fn intersect(&self, a: VoxelArea) -> VoxelArea {
        // This is an example of an operation that would be simpler with
        // non-inclusive edges, but oh well.
        if a.max_edge.x < self.min_edge.x || a.min_edge.x > self.max_edge.x {
            return VoxelArea::default();
        }
        if a.max_edge.y < self.min_edge.y || a.min_edge.y > self.max_edge.y {
            return VoxelArea::default();
        }
        if a.max_edge.z < self.min_edge.z || a.min_edge.z > self.max_edge.z {
            return VoxelArea::default();
        }
        let mut ret = VoxelArea {
            min_edge: V3s16::new(
                a.min_edge.x.max(self.min_edge.x),
                a.min_edge.y.max(self.min_edge.y),
                a.min_edge.z.max(self.min_edge.z),
            ),
            max_edge: V3s16::new(
                a.max_edge.x.min(self.max_edge.x),
                a.max_edge.y.min(self.max_edge.y),
                a.max_edge.z.min(self.max_edge.z),
            ),
            m_cache_extent: V3s32::default(),
        };
        ret.cache_extent();
        ret
    }

    /// Returns 0-6 non-overlapping areas that can be added to `a` to make up
    /// this area.
    pub fn diff(&self, a: VoxelArea, result: &mut Vec<VoxelArea>) {
        // If a is an empty area, return the current area as a whole
        if a.has_empty_extent() {
            let b = *self;
            if !b.has_empty_extent() {
                result.push(b);
            }
            return;
        }

        debug_assert!(self.contains_area(a)); // pre-condition

        let take = |min: V3s16, max: V3s16, result: &mut Vec<VoxelArea>| {
            let b = VoxelArea::new(min, max);
            if !b.has_empty_extent() {
                result.push(b);
            }
        };

        // Take back area, XY inclusive
        {
            let min = V3s16::new(self.min_edge.x, self.min_edge.y, a.max_edge.z + 1);
            let max = V3s16::new(self.max_edge.x, self.max_edge.y, self.max_edge.z);
            take(min, max, result);
        }

        // Take front area, XY inclusive
        {
            let min = V3s16::new(self.min_edge.x, self.min_edge.y, self.min_edge.z);
            let max = V3s16::new(self.max_edge.x, self.max_edge.y, a.min_edge.z - 1);
            take(min, max, result);
        }

        // Take top area, X inclusive
        {
            let min = V3s16::new(self.min_edge.x, a.max_edge.y + 1, a.min_edge.z);
            let max = V3s16::new(self.max_edge.x, self.max_edge.y, a.max_edge.z);
            take(min, max, result);
        }

        // Take bottom area, X inclusive
        {
            let min = V3s16::new(self.min_edge.x, self.min_edge.y, a.min_edge.z);
            let max = V3s16::new(self.max_edge.x, a.min_edge.y - 1, a.max_edge.z);
            take(min, max, result);
        }

        // Take left area, non-inclusive
        {
            let min = V3s16::new(self.min_edge.x, a.min_edge.y, a.min_edge.z);
            let max = V3s16::new(a.min_edge.x - 1, a.max_edge.y, a.max_edge.z);
            take(min, max, result);
        }

        // Take right area, non-inclusive
        {
            let min = V3s16::new(a.max_edge.x + 1, a.min_edge.y, a.min_edge.z);
            let max = V3s16::new(self.max_edge.x, self.max_edge.y, self.max_edge.z);
            take(min, max, result);
        }
    }

    /*
        Translates position from virtual coordinates to array index
    */
    pub fn index(&self, x: i16, y: i16, z: i16) -> i32 {
        ((z - self.min_edge.z) as i32)
            .wrapping_mul(self.m_cache_extent.y)
            .wrapping_mul(self.m_cache_extent.x)
            .wrapping_add(((y - self.min_edge.y) as i32).wrapping_mul(self.m_cache_extent.x))
            .wrapping_add((x - self.min_edge.x) as i32)
    }

    pub fn index_p(&self, p: V3s16) -> i32 {
        self.index(p.x, p.y, p.z)
    }

    /// Translate index in the X coordinate
    pub fn add_x(_extent: V3s32, i: &mut u32, a: i16) {
        *i = i.wrapping_add(a as i32 as u32);
    }

    /// Translate index in the Y coordinate
    pub fn add_y(extent: V3s32, i: &mut u32, a: i16) {
        *i = i.wrapping_add((a as i32).wrapping_mul(extent.x) as u32);
    }

    /// Translate index in the Z coordinate
    pub fn add_z(extent: V3s32, i: &mut u32, a: i16) {
        *i = i.wrapping_add(
            ((a as i32).wrapping_mul(extent.x).wrapping_mul(extent.y)) as u32,
        );
    }

    /// Translate index in space
    pub fn add_p(extent: V3s32, i: &mut u32, a: V3s16) {
        *i = i.wrapping_add(
            ((a.z as i32)
                .wrapping_mul(extent.x)
                .wrapping_mul(extent.y)
                .wrapping_add((a.y as i32).wrapping_mul(extent.x))
                .wrapping_add(a.x as i32)) as u32,
        );
    }

    /// Print method for debugging
    pub fn print(&self, o: &mut String) {
        let e = self.m_cache_extent;
        o.push_str(&format!(
            "({},{},{}) ({},{},{})={}x{}x{}={}",
            self.min_edge.x,
            self.min_edge.y,
            self.min_edge.z,
            self.max_edge.x,
            self.max_edge.y,
            self.max_edge.z,
            e.x,
            e.y,
            e.z,
            self.get_volume()
        ));
    }

    fn cache_extent(&mut self) {
        self.m_cache_extent = V3s32::new(
            self.max_edge.x as i32 - self.min_edge.x as i32 + 1,
            self.max_edge.y as i32 - self.min_edge.y as i32 + 1,
            self.max_edge.z as i32 - self.min_edge.z as i32 + 1,
        );
        // If positions were sorted correctly this must always hold.
        // Note that this still permits empty areas (where MinEdge = MaxEdge + 1).
        debug_assert!(self.m_cache_extent.x >= 0 && self.m_cache_extent.x <= MAX_EXTENT);
        debug_assert!(self.m_cache_extent.y >= 0 && self.m_cache_extent.y <= MAX_EXTENT);
        debug_assert!(self.m_cache_extent.z >= 0 && self.m_cache_extent.z <= MAX_EXTENT);
    }
}

impl std::ops::Add<V3s16> for VoxelArea {
    type Output = VoxelArea;
    fn add(self, off: V3s16) -> VoxelArea {
        VoxelArea::new(self.min_edge + off, self.max_edge + off)
    }
}

impl std::ops::Sub<V3s16> for VoxelArea {
    type Output = VoxelArea;
    fn sub(self, off: V3s16) -> VoxelArea {
        VoxelArea::new(V3s16::wrapping_sub(self.min_edge, off), V3s16::wrapping_sub(self.max_edge, off))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoxelPrintMode {
    Nothing,
    Material,
    WaterPressure,
    LightDay,
}

/// A fast voxel manipulator class.
/// Not thread-safe.
#[derive(Debug, Default)]
pub struct VoxelManipulator {
    /*
        The area that is stored in m_data.
        MaxEdge is 1 higher than maximum allowed position.
    */
    pub m_area: VoxelArea,

    /*
        Empty if data size is 0 (empty extent)
        Data is stored as [z*h*w + y*w + x]
    */
    pub m_data: Vec<MapNode>,

    /*
        Flags of all nodes
    */
    pub m_flags: Vec<u8>,
}

const MAX_WORKING_VOLUME: u64 = 150_000_000;

pub const CONTENT_IGNORE_NODE: MapNode = MapNode::from_content(CONTENT_IGNORE);

impl VoxelManipulator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get_node(&mut self, p: V3s16) -> Result<MapNode, crate::serialization::SerializationError> {
        let voxel_area = VoxelArea::from_point(p);
        self.add_area(voxel_area);

        let index = self.m_area.index_p(p);

        if self.m_flags[index as usize] & VOXELFLAG_NO_DATA != 0 {
            return Err(crate::serialization::SerializationError::Serialization(
                "VoxelManipulator: getNode: inexistent".into(),
            ));
        }
        Ok(self.m_data[index as usize])
    }

    pub fn get_node_no_ex(&mut self, p: V3s16) -> MapNode {
        let voxel_area = VoxelArea::from_point(p);
        self.add_area(voxel_area);

        let index = self.m_area.index_p(p);
        if self.m_flags[index as usize] & VOXELFLAG_NO_DATA != 0 {
            return MapNode::from_content(CONTENT_IGNORE);
        }
        self.m_data[index as usize]
    }

    pub fn get_node_no_ex_no_emerge(&self, p: V3s16) -> MapNode {
        if !self.m_area.contains(p) {
            return MapNode::from_content(CONTENT_IGNORE);
        }
        let index = self.m_area.index_p(p);
        if self.m_flags[index as usize] & VOXELFLAG_NO_DATA != 0 {
            return MapNode::from_content(CONTENT_IGNORE);
        }
        self.m_data[index as usize]
    }

    /// Stuff explodes if non-emerged area is touched with this.
    /// Emerge first, and check VOXELFLAG_NO_DATA if appropriate.
    pub fn get_node_ref_unsafe(&mut self, p: V3s16) -> &mut MapNode {
        let index = self.m_area.index_p(p);
        &mut self.m_data[index as usize]
    }

    pub fn get_node_ref_unsafe_check_flags(&self, p: V3s16) -> &MapNode {
        let index = self.m_area.index_p(p);
        if self.m_flags[index as usize] & VOXELFLAG_NO_DATA != 0 {
            &CONTENT_IGNORE_NODE
        } else {
            &self.m_data[index as usize]
        }
    }

    pub fn get_flags_ref_unsafe(&mut self, p: V3s16) -> &mut u8 {
        let index = self.m_area.index_p(p);
        &mut self.m_flags[index as usize]
    }

    pub fn exists(&self, p: V3s16) -> bool {
        self.m_area.contains(p)
            && self.m_flags[self.m_area.index_p(p) as usize] & VOXELFLAG_NO_DATA == 0
    }

    pub fn set_node(&mut self, p: V3s16, n: MapNode) {
        let voxel_area = VoxelArea::from_point(p);
        self.add_area(voxel_area);

        let index = self.m_area.index_p(p);
        self.m_data[index as usize] = n;
        self.m_flags[index as usize] &= !VOXELFLAG_NO_DATA;
    }

    /// Set stuff if available without an emerge. Return false if failed.
    /// This is convenient but slower than playing around directly with the
    /// m_data table with indices.
    pub fn set_node_no_emerge(&mut self, p: V3s16, n: MapNode) -> bool {
        if !self.m_area.contains(p) {
            return false;
        }
        let index = self.m_area.index_p(p);
        self.m_data[index as usize] = n;
        self.m_flags[index as usize] &= !VOXELFLAG_NO_DATA;
        true
    }

    /*
        Control
    */

    pub fn clear(&mut self) {
        // Reset area to empty volume
        self.m_area = VoxelArea::default();
        self.m_data = Vec::new();
        self.m_flags = Vec::new();
    }

    pub fn print(&self, o: &mut String, nodemgr: &NodeDefManager, mode: VoxelPrintMode) {
        let em = self.m_area.get_extent();
        let of = self.m_area.min_edge;
        o.push_str(&format!(
            "size: {}x{}x{} offset: ({},{},{})\n",
            em.x, em.y, em.z, of.x, of.y, of.z
        ));

        let mut y = self.m_area.max_edge.y;
        while y >= self.m_area.min_edge.y {
            if em.x >= 3 && em.y >= 3 {
                if y == self.m_area.min_edge.y + 2 {
                    o.push_str("^     ");
                } else if y == self.m_area.min_edge.y + 1 {
                    o.push_str("|     ");
                } else if y == self.m_area.min_edge.y + 0 {
                    o.push_str("y x-> ");
                } else {
                    o.push_str("      ");
                }
            }

            for z in self.m_area.min_edge.z..=self.m_area.max_edge.z {
                for x in self.m_area.min_edge.x..=self.m_area.max_edge.x {
                    let f = self.m_flags[self.m_area.index(x, y, z) as usize];
                    let c: char;
                    if f & VOXELFLAG_NO_DATA != 0 {
                        c = 'N';
                    } else {
                        let n = self.m_data[self.m_area.index(x, y, z) as usize];
                        let m = n.get_content();
                        let pr = n.param2;
                        if mode == VoxelPrintMode::Material {
                            if m <= 9 {
                                c = char::from_digit(m as u32, 10).unwrap_or('X');
                            } else {
                                c = 'X';
                            }
                        } else if mode == VoxelPrintMode::WaterPressure {
                            if nodemgr.get(m).is_liquid() {
                                if pr <= 9 {
                                    c = char::from_digit(pr as u32, 10).unwrap_or('w');
                                } else {
                                    c = 'w';
                                }
                            } else if m == CONTENT_AIR {
                                c = ' ';
                            } else {
                                c = '#';
                            }
                        } else if mode == VoxelPrintMode::LightDay {
                            let f = nodemgr.get(m);
                            if f.light_source != 0 {
                                c = 'S';
                            } else if !f.light_propagates {
                                c = 'X';
                            } else {
                                let light =
                                    n.get_light(crate::mapnode::LightBank::Day, f.get_lighting_flags());
                                if light < 10 {
                                    c = char::from(b'0' + light);
                                } else {
                                    c = char::from(b'a' + (light - 10));
                                }
                            }
                        } else {
                            c = 'X';
                        }
                    }
                    o.push(c);
                }
                o.push(' ');
            }
            o.push('\n');
            y -= 1;
        }
    }

    pub fn add_area(&mut self, area: VoxelArea) {
        // Cancel if requested area has zero volume
        if area.has_empty_extent() {
            return;
        }

        // Cancel if m_area already contains the requested area
        if self.m_area.contains_area(area) {
            return;
        }

        // Calculate new area
        let mut new_area = self.m_area;
        new_area.add_area(area);

        check_area(new_area);

        let new_size = new_area.get_volume() as usize;

        // Allocate new data and clear flags
        let mut new_data = vec![MapNode::default(); new_size];
        let mut new_flags = vec![VOXELFLAG_NO_DATA; new_size];

        // Copy old data
        if !self.m_data.is_empty() {
            let old_x_width = self.m_area.get_extent().x;
            for z in self.m_area.min_edge.z..=self.m_area.max_edge.z {
                for y in self.m_area.min_edge.y..=self.m_area.max_edge.y {
                    let old_index = self.m_area.index(self.m_area.min_edge.x, y, z) as usize;
                    let new_index = new_area.index(self.m_area.min_edge.x, y, z) as usize;
                    let len = old_x_width as usize;
                    new_data[new_index..new_index + len]
                        .copy_from_slice(&self.m_data[old_index..old_index + len]);
                    new_flags[new_index..new_index + len]
                        .copy_from_slice(&self.m_flags[old_index..old_index + len]);
                }
            }
        }

        // Replace area, data and flags
        self.m_area = new_area;
        self.m_data = new_data;
        self.m_flags = new_flags;
    }

    pub fn set_flags(&mut self, a: VoxelArea, flags: u8) {
        if a.has_empty_extent() {
            return;
        }
        assert!(self.m_area.contains_area(a));

        let stride = a.get_extent().x;
        for z in a.min_edge.z..=a.max_edge.z {
            for y in a.min_edge.y..=a.max_edge.y {
                let start = self.m_area.index(a.min_edge.x, y, z);
                for i in start..start + stride {
                    self.m_flags[i as usize] |= flags;
                }
            }
        }
    }

    pub fn clear_flags(&mut self, a: VoxelArea, flags: u8) {
        if a.has_empty_extent() {
            return;
        }
        assert!(self.m_area.contains_area(a));

        let stride = a.get_extent().x;
        for z in a.min_edge.z..=a.max_edge.z {
            for y in a.min_edge.y..=a.max_edge.y {
                let start = self.m_area.index(a.min_edge.x, y, z);
                for i in start..start + stride {
                    self.m_flags[i as usize] &= !flags;
                }
            }
        }
    }

    /// Copy data and set flags to 0. dst_area.getExtent() <= src_area.getExtent()
    pub fn copy_from(
        &mut self,
        src: &[MapNode],
        is_mono_block: bool,
        src_area: VoxelArea,
        from_pos: V3s16,
        to_pos: V3s16,
        size: V3s16,
    ) {
        let src_step = src_area.get_extent().x;
        let dest_step = self.m_area.get_extent().x;
        let dest_mod = self.m_area.index(to_pos.x, to_pos.y, to_pos.z + 1)
            - self.m_area.index(to_pos.x, to_pos.y, to_pos.z)
            - dest_step * size.y as i32;

        let mut i_src = src_area.index(from_pos.x, from_pos.y, from_pos.z);
        let mut i_local = self.m_area.index(to_pos.x, to_pos.y, to_pos.z);

        for _z in 0..size.z {
            for _y in 0..size.y {
                if is_mono_block {
                    let n = src[0];
                    for i in i_local..i_local + size.x as i32 {
                        self.m_data[i as usize] = n;
                    }
                } else {
                    for x in 0..size.x as i32 {
                        self.m_data[(i_local + x) as usize] = src[(i_src + x) as usize];
                    }
                }
                for i in i_local..i_local + size.x as i32 {
                    self.m_flags[i as usize] = 0;
                }
                i_src += src_step;
                i_local += dest_step;
            }
            i_local += dest_mod;
        }
    }

    /// Copy data
    pub fn copy_to(
        &self,
        dst: &mut [MapNode],
        dst_area: VoxelArea,
        dst_pos: V3s16,
        from_pos: V3s16,
        size: V3s16,
    ) {
        for z in 0..size.z {
            for y in 0..size.y {
                let mut i_dst =
                    dst_area.index(dst_pos.x, dst_pos.y + y, dst_pos.z + z);
                let mut i_local =
                    self.m_area.index(from_pos.x, from_pos.y + y, from_pos.z + z);
                for _x in 0..size.x {
                    if self.m_data[i_local as usize].get_content() != CONTENT_IGNORE {
                        dst[i_dst as usize] = self.m_data[i_local as usize];
                    }
                    i_dst += 1;
                    i_local += 1;
                }
            }
        }
    }
}

fn check_area(a: VoxelArea) {
    // won't overflow since cbrt(2^64) > 2^16
    let e = a.get_extent();
    let real_volume = (e.x as u64)
        .wrapping_mul(e.y as u64)
        .wrapping_mul(e.z as u64);

    if real_volume > MAX_WORKING_VOLUME {
        panic!(
            "VoxelManipulator: Area volume exceeds allowed value of {}",
            MAX_WORKING_VOLUME
        );
    }
}
