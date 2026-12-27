//! Port of upstream mapgen/dungeongen.{h,cpp}.

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2018 celeron55, Perttu Ahola <celeron55@gmail.com>
// Copyright (C) 2015-2018 paramat

use luanti_util::noise::PseudoRandom;
use luanti_util::numeric::MAP_BLOCKSIZE;
use luanti_util::vector::V3f;

use crate::mapgen::{GenNotifyType, GenerateNotifier};
use crate::mapnode::{ContentT, MapNode, CONTENT_AIR, CONTENT_IGNORE};
use crate::nodedef::{NodeDefManager, NodeDrawType};
use crate::voxel::{VoxelArea, VoxelManipulator};

/// `VMANIP_FLAG_DUNGEON_INSIDE` (upstream dungeongen.h; VOXELFLAG_CHECKED1)
pub const VMANIP_FLAG_DUNGEON_INSIDE: u8 = crate::voxel::VOXELFLAG_CHECKED1;
/// `VMANIP_FLAG_DUNGEON_PRESERVE` (VOXELFLAG_CHECKED2)
pub const VMANIP_FLAG_DUNGEON_PRESERVE: u8 = crate::voxel::VOXELFLAG_CHECKED2;
/// `VMANIP_FLAG_DUNGEON_UNTOUCHABLE` (INSIDE | PRESERVE)
pub const VMANIP_FLAG_DUNGEON_UNTOUCHABLE: u8 =
    VMANIP_FLAG_DUNGEON_INSIDE | VMANIP_FLAG_DUNGEON_PRESERVE;

/// `DungeonParams` (upstream dungeongen.h)
#[derive(Debug, Clone)]
pub struct DungeonParams {
    pub seed: i32,

    pub c_wall: ContentT,
    /// Randomly scattered alternative wall nodes
    pub c_alt_wall: ContentT,
    pub c_stair: ContentT,

    /// 3D noise that determines which c_wall nodes are converted to c_alt_wall
    pub np_alt_wall: luanti_util::noise::NoiseParams,

    /// Number of dungeons generated in mapchunk. All will use the same set of
    /// dungeonparams.
    pub num_dungeons: u16,
    /// Dungeons only generate in ground
    pub only_in_ground: bool,
    /// Number of rooms
    pub num_rooms: u16,
    /// Room size random range. Includes walls / floor / ceiling
    pub room_size_min: V3s16Alias,
    pub room_size_max: V3s16Alias,
    /// Large room size random range. Includes walls / floor / ceiling
    pub room_size_large_min: V3s16Alias,
    pub room_size_large_max: V3s16Alias,
    /// Value 0 disables large rooms.
    /// Value 1 results in 1 large room, the first generated room.
    /// Value > 1 makes the first generated room large, all other rooms have a
    /// '1 in value' chance of being large.
    pub large_room_chance: u16,
    /// Dimensions of 3D 'brush' that creates corridors.
    /// Dimensions are of the empty space, not including walls / floor / ceiling.
    /// Diagonal corridors must have hole width >=2 to be passable.
    /// Currently, hole width >= 3 causes stair corridor bugs.
    pub holesize: V3s16Alias,
    /// Corridor length random range
    pub corridor_len_min: u16,
    pub corridor_len_max: u16,
    /// Diagonal corridors are possible, 1 in 4 corridors will be diagonal
    pub diagonal_dirs: bool,
    /// Usually `Dungeon`, but mapgen v6 uses `Temple` for desert dungeons.
    pub notifytype: GenNotifyType,
}

// keep the doc-comment above accurate: V3s16 alias
type V3s16Alias = crate::irr_math::V3s16;

impl Default for DungeonParams {
    fn default() -> Self {
        DungeonParams {
            seed: 0,
            c_wall: CONTENT_IGNORE,
            c_alt_wall: CONTENT_IGNORE,
            c_stair: CONTENT_IGNORE,
            np_alt_wall: luanti_util::noise::NoiseParams::default(),
            num_dungeons: 0,
            only_in_ground: false,
            num_rooms: 0,
            room_size_min: crate::irr_math::V3s16::new(0, 0, 0),
            room_size_max: crate::irr_math::V3s16::new(0, 0, 0),
            room_size_large_min: crate::irr_math::V3s16::new(0, 0, 0),
            room_size_large_max: crate::irr_math::V3s16::new(0, 0, 0),
            large_room_chance: 0,
            holesize: crate::irr_math::V3s16::new(0, 0, 0),
            corridor_len_min: 0,
            corridor_len_max: 0,
            diagonal_dirs: false,
            notifytype: GenNotifyType::Dungeon,
        }
    }
}

/// `DungeonGen` (upstream dungeongen.cpp). Upstream holds `MMVManip *vm`; this
/// port operates directly on a `&mut VoxelManipulator` passed per call (the
/// mapgen layer owns the MMVManip and passes `&mut mmvmanip.vm`).
pub struct DungeonGen<'a> {
    pub ndef: &'a NodeDefManager,
    pub gennotify: Option<&'a mut GenerateNotifier>,

    pub blockseed: u32,
    pub random: PseudoRandom,

    pub dp: DungeonParams,

    // RoomWalker
    pub m_pos: crate::irr_math::V3s16,
    pub m_dir: crate::irr_math::V3s16,
}

impl<'a> DungeonGen<'a> {
    /// `DungeonGen::DungeonGen(ndef, gennotify, dparams)`
    pub fn new(
        ndef: &'a NodeDefManager,
        gennotify: Option<&'a mut GenerateNotifier>,
        dparams: Option<&DungeonParams>,
    ) -> Self {
        let dp = match dparams {
            Some(d) => d.clone(),
            None => {
                // Default dungeon parameters
                let mut dp = DungeonParams::default();
                dp.seed = 0;

                dp.c_wall = ndef.get_id_or_ignore("mapgen_cobble");
                dp.c_alt_wall = ndef.get_id_or_ignore("mapgen_mossycobble");
                dp.c_stair = ndef.get_id_or_ignore("mapgen_stair_cobble");

                dp.diagonal_dirs = false;
                dp.only_in_ground = true;
                dp.holesize = crate::irr_math::V3s16::new(1, 2, 1);
                dp.corridor_len_min = 1;
                dp.corridor_len_max = 13;
                dp.room_size_min = crate::irr_math::V3s16::new(4, 4, 4);
                dp.room_size_max = crate::irr_math::V3s16::new(8, 6, 8);
                dp.room_size_large_min = crate::irr_math::V3s16::new(8, 8, 8);
                dp.room_size_large_max = crate::irr_math::V3s16::new(16, 16, 16);
                dp.large_room_chance = 1;
                dp.num_rooms = 8;
                dp.num_dungeons = 1;
                dp.notifytype = GenNotifyType::Dungeon;

                dp.np_alt_wall = luanti_util::noise::NoiseParams::new(
                    -0.4,
                    1.0,
                    V3f::new(40.0, 40.0, 40.0),
                    32474,
                    6,
                    1.1,
                    2.0,
                    luanti_util::noise::NOISE_FLAG_DEFAULTS,
                );
                dp
            }
        };

        DungeonGen {
            ndef,
            gennotify,
            blockseed: 0,
            random: PseudoRandom::new(0),
            dp,
            m_pos: crate::irr_math::V3s16::new(0, 0, 0),
            m_dir: crate::irr_math::V3s16::new(0, 0, 0),
        }
    }

    /// `DungeonGen::generate`
    pub fn generate(
        &mut self,
        vm: &mut VoxelManipulator,
        bseed: u32,
        nmin: crate::irr_math::V3s16,
        nmax: crate::irr_math::V3s16,
    ) {
        if self.dp.num_dungeons == 0 {
            return;
        }

        self.blockseed = bseed;
        self.random.seed((bseed as i32).wrapping_add(2));

        // Dungeon generator doesn't modify places which have this set
        let area = vm.m_area;
        vm.clear_flags(area, VMANIP_FLAG_DUNGEON_INSIDE | VMANIP_FLAG_DUNGEON_PRESERVE);

        if self.dp.only_in_ground {
            // Set all air and liquid drawtypes to be untouchable to make dungeons generate
            // in ground only.
            // Set 'ignore' to be untouchable to prevent generation in ungenerated neighbor
            // mapchunks, to avoid dungeon rooms generating outside ground.
            // Like randomwalk caves, preserve nodes that have 'is_ground_content = false',
            // to avoid dungeons that generate out beyond the edge of a mapchunk destroying
            // nodes added by mods in 'register_on_generated()'.
            for z in nmin.z..=nmax.z {
                for y in nmin.y..=nmax.y {
                    let mut i = vm.m_area.index(nmin.x, y, z);
                    for _x in nmin.x..=nmax.x {
                        let c = vm.m_data[i as usize].get_content();
                        let dtype = self.ndef.get(c).drawtype;
                        if dtype == NodeDrawType::Airlike
                            || dtype == NodeDrawType::Liquid
                            || dtype == NodeDrawType::FlowingLiquid
                            || c == CONTENT_IGNORE
                            || !self.ndef.get(c).is_ground_content
                        {
                            vm.m_flags[i as usize] |= VMANIP_FLAG_DUNGEON_PRESERVE;
                        }
                        i += 1;
                    }
                }
            }
        }

        // Add them
        for _i in 0..self.dp.num_dungeons {
            self.make_dungeon(vm, crate::irr_math::V3s16::new(MAP_BLOCKSIZE, MAP_BLOCKSIZE, MAP_BLOCKSIZE));
        }

        // Optionally convert some structure to alternative structure
        if self.dp.c_alt_wall == CONTENT_IGNORE {
            return;
        }

        for z in nmin.z..=nmax.z {
            for y in nmin.y..=nmax.y {
                let mut i = vm.m_area.index(nmin.x, y, z);
                for x in nmin.x..=nmax.x {
                    if vm.m_data[i as usize].get_content() == self.dp.c_wall {
                        if luanti_util::noise::noise_fractal_3d(
                            &self.dp.np_alt_wall,
                            x as f32,
                            y as f32,
                            z as f32,
                            self.blockseed as i32,
                        ) > 0.0
                        {
                            vm.m_data[i as usize].set_content(self.dp.c_alt_wall);
                        }
                    }
                    i += 1;
                }
            }
        }
    }

    /// `DungeonGen::makeDungeon`
    fn make_dungeon(&mut self, vm: &mut VoxelManipulator, start_padding: crate::irr_math::V3s16) {
        let areasize = vm.m_area.get_extent();
        let mut roomsize = crate::irr_math::V3s16::new(0, 0, 0);
        let mut roomplace = crate::irr_math::V3s16::new(0, 0, 0);

        /*
            Find place for first room.
        */
        let mut fits = false;
        for _i in 0..100 {
            if fits {
                break;
            }
            if self.dp.large_room_chance >= 1 {
                roomsize.z = prange(&mut self.random, self.dp.room_size_large_min.z as i32, self.dp.room_size_large_max.z as i32) as i16;
                roomsize.y = prange(&mut self.random, self.dp.room_size_large_min.y as i32, self.dp.room_size_large_max.y as i32) as i16;
                roomsize.x = prange(&mut self.random, self.dp.room_size_large_min.x as i32, self.dp.room_size_large_max.x as i32) as i16;
            } else {
                roomsize.z = prange(&mut self.random, self.dp.room_size_min.z as i32, self.dp.room_size_max.z as i32) as i16;
                roomsize.y = prange(&mut self.random, self.dp.room_size_min.y as i32, self.dp.room_size_max.y as i32) as i16;
                roomsize.x = prange(&mut self.random, self.dp.room_size_min.x as i32, self.dp.room_size_max.x as i32) as i16;
            }

            // start_padding is used to disallow starting the generation of
            // a dungeon in a neighboring generation chunk
            roomplace = vm.m_area.min_edge + start_padding;
            roomplace.z += prange(&mut self.random, 0, areasize.z as i32 - roomsize.z as i32 - start_padding.z as i32) as i16;
            roomplace.y += prange(&mut self.random, 0, areasize.y as i32 - roomsize.y as i32 - start_padding.y as i32) as i16;
            roomplace.x += prange(&mut self.random, 0, areasize.x as i32 - roomsize.x as i32 - start_padding.x as i32) as i16;

            /*
                Check that we're not putting the room to an unknown place,
                otherwise it might end up floating in the air
            */
            fits = true;
            'outer: for z in 0..roomsize.z {
                for y in 0..roomsize.y {
                    for x in 0..roomsize.x {
                        let p = roomplace + crate::irr_math::V3s16::new(x, y, z);
                        let vi = vm.m_area.index_p(p) as usize;
                        if (vm.m_flags[vi] & VMANIP_FLAG_DUNGEON_UNTOUCHABLE) != 0
                            || vm.m_data[vi].get_content() == CONTENT_IGNORE
                        {
                            fits = false;
                            break 'outer;
                        }
                    }
                }
            }
        }
        // No place found
        if !fits {
            return;
        }

        /*
            Stores the center position of the last room made, so that
            a new corridor can be started from the last room instead of
            the new room, if chosen so.
        */
        let mut last_room_center = roomplace + crate::irr_math::V3s16::new(roomsize.x / 2, 1, roomsize.z / 2);

        for i in 0..self.dp.num_rooms {
            // Make a room to the determined place
            self.make_room(vm, roomsize, roomplace);

            let room_center = roomplace + crate::irr_math::V3s16::new(roomsize.x / 2, 1, roomsize.z / 2);
            if let Some(notify) = &mut self.gennotify {
                notify.add_event(self.dp.notifytype, room_center);
            }

            // Quit if last room
            if i + 1 == self.dp.num_rooms {
                break;
            }

            // Determine walker start position

            let start_in_last_room = prange(&mut self.random, 0, 2) != 0;

            let walker_start_place = if start_in_last_room {
                last_room_center
            } else {
                let c = room_center;
                // Store center of current room as the last one
                last_room_center = c;
                c
            };

            // Create walker and find a place for a door
            let mut doorplace = crate::irr_math::V3s16::new(0, 0, 0);
            let mut doordir = crate::irr_math::V3s16::new(0, 0, 0);

            self.m_pos = walker_start_place;
            if !self.find_place_for_door(vm, &mut doorplace, &mut doordir) {
                return;
            }

            if prange(&mut self.random, 0, 1) == 0 {
                // Make the door
                self.make_door(vm, doorplace, doordir);
            } else {
                // Don't actually make a door
                doorplace = doorplace - doordir;
            }

            // Make a random corridor starting from the door
            let mut corridor_end = crate::irr_math::V3s16::new(0, 0, 0);
            let mut corridor_end_dir = crate::irr_math::V3s16::new(0, 0, 0);
            self.make_corridor(vm, doorplace, doordir, &mut corridor_end, &mut corridor_end_dir);

            // Find a place for a random sized room
            if self.dp.large_room_chance > 1
                && prange(&mut self.random, 1, self.dp.large_room_chance as i32) == 1
            {
                // Large room
                roomsize.z = prange(&mut self.random, self.dp.room_size_large_min.z as i32, self.dp.room_size_large_max.z as i32) as i16;
                roomsize.y = prange(&mut self.random, self.dp.room_size_large_min.y as i32, self.dp.room_size_large_max.y as i32) as i16;
                roomsize.x = prange(&mut self.random, self.dp.room_size_large_min.x as i32, self.dp.room_size_large_max.x as i32) as i16;
            } else {
                roomsize.z = prange(&mut self.random, self.dp.room_size_min.z as i32, self.dp.room_size_max.z as i32) as i16;
                roomsize.y = prange(&mut self.random, self.dp.room_size_min.y as i32, self.dp.room_size_max.y as i32) as i16;
                roomsize.x = prange(&mut self.random, self.dp.room_size_min.x as i32, self.dp.room_size_max.x as i32) as i16;
            }

            self.m_pos = corridor_end;
            self.m_dir = corridor_end_dir;
            let mut room_doorplace = crate::irr_math::V3s16::new(0, 0, 0);
            let mut room_doordir = crate::irr_math::V3s16::new(0, 0, 0);
            if !self.find_place_for_room_door(vm, roomsize, &mut room_doorplace, &mut room_doordir, &mut roomplace) {
                return;
            }

            if prange(&mut self.random, 0, 1) == 0 {
                // Make the door
                self.make_door(vm, room_doorplace, room_doordir);
            } else {
                // Don't actually make a door
                roomplace = roomplace - room_doordir;
            }
        }
    }

    /// `DungeonGen::makeRoom`
    fn make_room(
        &self,
        vm: &mut VoxelManipulator,
        roomsize: crate::irr_math::V3s16,
        roomplace: crate::irr_math::V3s16,
    ) {
        let n_wall = MapNode::from_content(self.dp.c_wall);
        let n_air = MapNode::from_content(CONTENT_AIR);

        // Make +-X walls
        for z in 0..roomsize.z {
            for y in 0..roomsize.y {
                {
                    let p = roomplace + crate::irr_math::V3s16::new(0, y, z);
                    if !vm.m_area.contains(p) {
                        continue;
                    }
                    let vi = vm.m_area.index_p(p) as usize;
                    if (vm.m_flags[vi] & VMANIP_FLAG_DUNGEON_UNTOUCHABLE) != 0 {
                        continue;
                    }
                    vm.m_data[vi] = n_wall;
                }
                {
                    let p = roomplace + crate::irr_math::V3s16::new(roomsize.x - 1, y, z);
                    if !vm.m_area.contains(p) {
                        continue;
                    }
                    let vi = vm.m_area.index_p(p) as usize;
                    if (vm.m_flags[vi] & VMANIP_FLAG_DUNGEON_UNTOUCHABLE) != 0 {
                        continue;
                    }
                    vm.m_data[vi] = n_wall;
                }
            }
        }

        // Make +-Z walls
        for x in 0..roomsize.x {
            for y in 0..roomsize.y {
                {
                    let p = roomplace + crate::irr_math::V3s16::new(x, y, 0);
                    if !vm.m_area.contains(p) {
                        continue;
                    }
                    let vi = vm.m_area.index_p(p) as usize;
                    if (vm.m_flags[vi] & VMANIP_FLAG_DUNGEON_UNTOUCHABLE) != 0 {
                        continue;
                    }
                    vm.m_data[vi] = n_wall;
                }
                {
                    let p = roomplace + crate::irr_math::V3s16::new(x, y, roomsize.z - 1);
                    if !vm.m_area.contains(p) {
                        continue;
                    }
                    let vi = vm.m_area.index_p(p) as usize;
                    if (vm.m_flags[vi] & VMANIP_FLAG_DUNGEON_UNTOUCHABLE) != 0 {
                        continue;
                    }
                    vm.m_data[vi] = n_wall;
                }
            }
        }

        // Make +-Y walls (floor and ceiling)
        for z in 0..roomsize.z {
            for x in 0..roomsize.x {
                {
                    let p = roomplace + crate::irr_math::V3s16::new(x, 0, z);
                    if !vm.m_area.contains(p) {
                        continue;
                    }
                    let vi = vm.m_area.index_p(p) as usize;
                    if (vm.m_flags[vi] & VMANIP_FLAG_DUNGEON_UNTOUCHABLE) != 0 {
                        continue;
                    }
                    vm.m_data[vi] = n_wall;
                }
                {
                    let p = roomplace + crate::irr_math::V3s16::new(x, roomsize.y - 1, z);
                    if !vm.m_area.contains(p) {
                        continue;
                    }
                    let vi = vm.m_area.index_p(p) as usize;
                    if (vm.m_flags[vi] & VMANIP_FLAG_DUNGEON_UNTOUCHABLE) != 0 {
                        continue;
                    }
                    vm.m_data[vi] = n_wall;
                }
            }
        }

        // Fill with air
        for z in 1..roomsize.z - 1 {
            for y in 1..roomsize.y - 1 {
                for x in 1..roomsize.x - 1 {
                    let p = roomplace + crate::irr_math::V3s16::new(x, y, z);
                    if !vm.m_area.contains(p) {
                        continue;
                    }
                    let vi = vm.m_area.index_p(p) as usize;
                    vm.m_flags[vi] |= VMANIP_FLAG_DUNGEON_UNTOUCHABLE;
                    vm.m_data[vi] = n_air;
                }
            }
        }
    }

    /// `DungeonGen::makeFill`
    fn make_fill(
        &self,
        vm: &mut VoxelManipulator,
        place: crate::irr_math::V3s16,
        size: crate::irr_math::V3s16,
        avoid_flags: u8,
        n: MapNode,
        or_flags: u8,
    ) {
        for z in 0..size.z {
            for y in 0..size.y {
                for x in 0..size.x {
                    let p = place + crate::irr_math::V3s16::new(x, y, z);
                    if !vm.m_area.contains(p) {
                        continue;
                    }
                    let vi = vm.m_area.index_p(p) as usize;
                    if (vm.m_flags[vi] & avoid_flags) != 0 {
                        continue;
                    }
                    vm.m_flags[vi] |= or_flags;
                    vm.m_data[vi] = n;
                }
            }
        }
    }

    /// `DungeonGen::makeHole`
    fn make_hole(&self, vm: &mut VoxelManipulator, place: crate::irr_math::V3s16) {
        self.make_fill(
            vm,
            place,
            self.dp.holesize,
            0,
            MapNode::from_content(CONTENT_AIR),
            VMANIP_FLAG_DUNGEON_INSIDE,
        );
    }

    /// `DungeonGen::makeDoor`
    fn make_door(&self, vm: &mut VoxelManipulator, doorplace: crate::irr_math::V3s16, _doordir: crate::irr_math::V3s16) {
        self.make_hole(vm, doorplace);
    }

    /// `DungeonGen::makeCorridor`
    fn make_corridor(
        &mut self,
        vm: &mut VoxelManipulator,
        doorplace: crate::irr_math::V3s16,
        doordir: crate::irr_math::V3s16,
        result_place: &mut crate::irr_math::V3s16,
        result_dir: &mut crate::irr_math::V3s16,
    ) {
        self.make_hole(vm, doorplace);
        let mut p0 = doorplace;
        let mut dir = doordir;
        let length = prange(&mut self.random, self.dp.corridor_len_min as i32, self.dp.corridor_len_max as i32) as u32;
        let mut partlength = prange(&mut self.random, self.dp.corridor_len_min as i32, self.dp.corridor_len_max as i32) as u32;
        let mut partcount: u32 = 0;
        let mut make_stairs: i16 = 0;

        if self.random.next() % 2 == 0 && partlength >= 3 {
            make_stairs = if self.random.next() % 2 != 0 { 1 } else { -1 };
        }

        for i in 0..length {
            let mut p = p0 + dir;
            if partcount != 0 {
                p.y += make_stairs as i16;
            }

            // Check segment of minimum size corridor is in voxelmanip
            if vm.m_area.contains(p) && vm.m_area.contains(p + crate::irr_math::V3s16::new(0, 1, 0)) {
                if make_stairs != 0 {
                    self.make_fill(
                        vm,
                        p + crate::irr_math::V3s16::new(-1, -1, -1),
                        self.dp.holesize + crate::irr_math::V3s16::new(2, 3, 2),
                        VMANIP_FLAG_DUNGEON_UNTOUCHABLE,
                        MapNode::from_content(self.dp.c_wall),
                        0,
                    );
                    self.make_fill(
                        vm,
                        p,
                        self.dp.holesize,
                        VMANIP_FLAG_DUNGEON_UNTOUCHABLE,
                        MapNode::from_content(CONTENT_AIR),
                        VMANIP_FLAG_DUNGEON_INSIDE,
                    );
                    self.make_fill(
                        vm,
                        p - dir,
                        self.dp.holesize,
                        VMANIP_FLAG_DUNGEON_UNTOUCHABLE,
                        MapNode::from_content(CONTENT_AIR),
                        VMANIP_FLAG_DUNGEON_INSIDE,
                    );

                    // TODO: fix stairs code so it works 100%
                    // (quite difficult)

                    // exclude stairs from the bottom step
                    // exclude stairs from the diagonal steps
                    if ((dir.x ^ dir.z) & 1) != 0
                        && ((make_stairs == 1 && i != 0)
                            || (make_stairs == -1 && i != length - 1))
                    {
                        // rotate face 180 deg if
                        // making stairs backwards
                        let facedir = dir_to_facedir(v3mul_i16(dir, make_stairs));
                        let mut ps = p;
                        let stair_width: u16 = if dir.z != 0 { self.dp.holesize.x as u16 } else { self.dp.holesize.z as u16 };
                        // Stair width direction vector
                        let swv = if dir.z != 0 {
                            crate::irr_math::V3s16::new(1, 0, 0)
                        } else {
                            crate::irr_math::V3s16::new(0, 0, 1)
                        };

                        for _st in 0..stair_width {
                            if make_stairs == -1 {
                                let q = ps + crate::irr_math::V3s16::new(-dir.x, -1, -dir.z);
                                if vm.m_area.contains(q) {
                                    let vi = vm.m_area.index(q.x, q.y, q.z) as usize;
                                    if vm.m_data[vi].get_content() == self.dp.c_wall {
                                        vm.m_flags[vi] |= VMANIP_FLAG_DUNGEON_UNTOUCHABLE;
                                        vm.m_data[vi] = MapNode::new(self.dp.c_stair, 0, facedir as u8);
                                    }
                                }
                            } else if make_stairs == 1 {
                                let q = ps + crate::irr_math::V3s16::new(0, -1, 0);
                                if vm.m_area.contains(q) {
                                    let vi = vm.m_area.index(q.x, q.y, q.z) as usize;
                                    if vm.m_data[vi].get_content() == self.dp.c_wall {
                                        vm.m_flags[vi] |= VMANIP_FLAG_DUNGEON_UNTOUCHABLE;
                                        vm.m_data[vi] = MapNode::new(self.dp.c_stair, 0, facedir as u8);
                                    }
                                }
                            }
                            ps += swv;
                        }
                    }
                } else {
                    self.make_fill(
                        vm,
                        p + crate::irr_math::V3s16::new(-1, -1, -1),
                        self.dp.holesize + crate::irr_math::V3s16::new(2, 2, 2),
                        VMANIP_FLAG_DUNGEON_UNTOUCHABLE,
                        MapNode::from_content(self.dp.c_wall),
                        0,
                    );
                    self.make_hole(vm, p);
                }

                p0 = p;
            } else {
                // Can't go here, turn away
                dir = turn_xz(dir, prange(&mut self.random, 0, 1));
                make_stairs = -make_stairs;
                partcount = 0;
                partlength = prange(&mut self.random, 1, length as i32) as u32;
                continue;
            }

            partcount += 1;
            if partcount >= partlength {
                partcount = 0;

                random_turn(&mut self.random, &mut dir);

                partlength = prange(&mut self.random, 1, length as i32) as u32;

                make_stairs = 0;
                if self.random.next() % 2 == 0 && partlength >= 3 {
                    make_stairs = if self.random.next() % 2 != 0 { 1 } else { -1 };
                }
            }
        }
        *result_place = p0;
        *result_dir = dir;
    }

    /// `DungeonGen::findPlaceForDoor`
    fn find_place_for_door(
        &mut self,
        vm: &mut VoxelManipulator,
        result_place: &mut crate::irr_math::V3s16,
        result_dir: &mut crate::irr_math::V3s16,
    ) -> bool {
        for i in 0..100u32 {
            let mut p = self.m_pos + self.m_dir;
            let p1 = p + crate::irr_math::V3s16::new(0, 1, 0);
            if !vm.m_area.contains(p) || !vm.m_area.contains(p1) || i % 4 == 0 {
                self.randomize_dir();
                continue;
            }
            if vm.get_node_no_ex_no_emerge(p).get_content() == self.dp.c_wall
                && vm.get_node_no_ex_no_emerge(p1).get_content() == self.dp.c_wall
            {
                // Found wall, this is a good place!
                *result_place = p;
                *result_dir = self.m_dir;
                // Randomize next direction
                self.randomize_dir();
                return true;
            }
            /*
                Determine where to move next
            */
            // Jump one up if the actual space is there
            if vm.get_node_no_ex_no_emerge(p).get_content() == self.dp.c_wall
                && vm.get_node_no_ex_no_emerge(p + crate::irr_math::V3s16::new(0, 1, 0)).get_content()
                    == CONTENT_AIR
                && vm.get_node_no_ex_no_emerge(p + crate::irr_math::V3s16::new(0, 2, 0)).get_content()
                    == CONTENT_AIR
            {
                p += crate::irr_math::V3s16::new(0, 1, 0);
            }
            // Jump one down if the actual space is there
            if vm.get_node_no_ex_no_emerge(p + crate::irr_math::V3s16::new(0, 1, 0)).get_content()
                == self.dp.c_wall
                && vm.get_node_no_ex_no_emerge(p).get_content() == CONTENT_AIR
                && vm.get_node_no_ex_no_emerge(p + crate::irr_math::V3s16::new(0, -1, 0)).get_content()
                    == CONTENT_AIR
            {
                p += crate::irr_math::V3s16::new(0, -1, 0);
            }
            // Check if walking is now possible
            if vm.get_node_no_ex_no_emerge(p).get_content() != CONTENT_AIR
                || vm.get_node_no_ex_no_emerge(p + crate::irr_math::V3s16::new(0, 1, 0)).get_content()
                    != CONTENT_AIR
            {
                // Cannot continue walking here
                self.randomize_dir();
                continue;
            }
            // Move there
            self.m_pos = p;
        }
        false
    }

    /// `DungeonGen::findPlaceForRoomDoor`
    fn find_place_for_room_door(
        &mut self,
        vm: &mut VoxelManipulator,
        roomsize: crate::irr_math::V3s16,
        result_doorplace: &mut crate::irr_math::V3s16,
        result_doordir: &mut crate::irr_math::V3s16,
        result_roomplace: &mut crate::irr_math::V3s16,
    ) -> bool {
        for _trycount in 0..30i16 {
            let mut doorplace = crate::irr_math::V3s16::new(0, 0, 0);
            let mut doordir = crate::irr_math::V3s16::new(0, 0, 0);
            let r = self.find_place_for_door(vm, &mut doorplace, &mut doordir);
            if !r {
                continue;
            }
            // Upstream reads an uninitialized v3s16 when doordir is
            // diagonal/zero (possible with the rand_ortho_dir trycount<10
            // quirk); we deterministically use the door place instead of C++
            // UB. No upstream behavior is being 'fixed' for matched dirs.
            let mut roomplace = doorplace;
            // X east, Z north, Y up
            if doordir == crate::irr_math::V3s16::new(1, 0, 0) {
                // X+
                roomplace = doorplace
                    + crate::irr_math::V3s16::new(0, -1, prange(&mut self.random, -(roomsize.z as i32 - 2), -2) as i16);
            }
            if doordir == crate::irr_math::V3s16::new(-1, 0, 0) {
                // X-
                roomplace = doorplace
                    + crate::irr_math::V3s16::new(
                        -(roomsize.x as i32 - 1) as i16,
                        -1,
                        prange(&mut self.random, -(roomsize.z as i32 - 2), -2) as i16,
                    );
            }
            if doordir == crate::irr_math::V3s16::new(0, 0, 1) {
                // Z+
                roomplace = doorplace
                    + crate::irr_math::V3s16::new(
                        prange(&mut self.random, -(roomsize.x as i32 - 2), -2) as i16,
                        -1,
                        0,
                    );
            }
            if doordir == crate::irr_math::V3s16::new(0, 0, -1) {
                // Z-
                roomplace = doorplace
                    + crate::irr_math::V3s16::new(
                        prange(&mut self.random, -(roomsize.x as i32 - 2), -2) as i16,
                        -1,
                        -(roomsize.z as i32 - 1) as i16,
                    );
            }

            // Check fit
            let mut fits = true;
            'outer: for z in 1..roomsize.z - 1 {
                for y in 1..roomsize.y - 1 {
                    for x in 1..roomsize.x - 1 {
                        let p = roomplace + crate::irr_math::V3s16::new(x, y, z);
                        if !vm.m_area.contains(p) {
                            fits = false;
                            break 'outer;
                        }
                        if (vm.m_flags[vm.m_area.index_p(p) as usize] & VMANIP_FLAG_DUNGEON_INSIDE)
                            != 0
                        {
                            fits = false;
                            break 'outer;
                        }
                    }
                }
            }
            if !fits {
                // Find new place
                continue;
            }
            *result_doorplace = doorplace;
            *result_doordir = doordir;
            *result_roomplace = roomplace;
            return true;
        }
        false
    }

    /// `DungeonGen::randomizeDir` (inline)
    #[inline]
    pub fn randomize_dir(&mut self) {
        self.m_dir = rand_ortho_dir(&mut self.random, self.dp.diagonal_dirs);
    }
}

/// `rand_ortho_dir` (upstream dungeongen.cpp). Note the quirk: when
/// `diagonal_dirs` is set, a zero component after 10 tries is accepted
/// (`trycount < 10` bound is inside the loop condition), so the direction may
/// be (0,0,0).
pub fn rand_ortho_dir(random: &mut PseudoRandom, diagonal_dirs: bool) -> crate::irr_math::V3s16 {
    // Make diagonal directions somewhat rare
    if diagonal_dirs && (random.next() % 4 == 0) {
        let mut dir = crate::irr_math::V3s16::new(0, 0, 0);
        let mut trycount = 0;

        loop {
            trycount += 1;

            dir.z = (random.next() % 3) as i16 - 1;
            dir.y = 0;
            dir.x = (random.next() % 3) as i16 - 1;

            if !((dir.x == 0 || dir.z == 0) && trycount < 10) {
                break;
            }
        }

        return dir;
    }

    if random.next() % 2 == 0 {
        return if random.next() % 2 != 0 {
            crate::irr_math::V3s16::new(-1, 0, 0)
        } else {
            crate::irr_math::V3s16::new(1, 0, 0)
        };
    }

    if random.next() % 2 != 0 {
        crate::irr_math::V3s16::new(0, 0, -1)
    } else {
        crate::irr_math::V3s16::new(0, 0, 1)
    }
}

/// `turn_xz`
pub fn turn_xz(olddir: crate::irr_math::V3s16, t: i32) -> crate::irr_math::V3s16 {
    let dir;
    if t == 0 {
        // Turn right
        dir = crate::irr_math::V3s16::new(olddir.z, olddir.y, -olddir.x);
    } else {
        // Turn left
        dir = crate::irr_math::V3s16::new(-olddir.z, olddir.y, olddir.x);
    }
    dir
}

/// `random_turn`
pub fn random_turn(random: &mut PseudoRandom, dir: &mut crate::irr_math::V3s16) {
    let turn = prange(random, 0, 2);
    if turn == 0 {
        // Go straight: nothing to do
        return;
    } else if turn == 1 {
        // Turn right
        *dir = turn_xz(*dir, 0);
    } else {
        // Turn left
        *dir = turn_xz(*dir, 1);
    }
}

/// `dir_to_facedir`
pub fn dir_to_facedir(d: crate::irr_math::V3s16) -> i32 {
    if d.x.abs() > d.z.abs() {
        return if d.x < 0 { 3 } else { 1 };
    }

    if d.z < 0 {
        2
    } else {
        0
    }
}

/// Upstream calls `PseudoRandom::range` with provably-valid ranges in the
/// dungeon paths (all spans are well below RANDOM_RANGE/5); an Err here means
/// the caller supplied out-of-convention DungeonParams, so we panic with the
/// upstream exception message rather than silently continuing.
fn prange(random: &mut PseudoRandom, min: i32, max: i32) -> i32 {
    match random.range(min, max) {
        Ok(v) => v,
        Err(e) => panic!("PrngException: {e}"),
    }
}

// Used implicitly via operators; keep imports honest.
#[allow(unused)]
fn _unused_marker(_a: VoxelArea) {}

/// `dir * make_stairs` (upstream v3s16 * s16); `V3<i16>` has no scalar Mul,
/// so this mirrors it component-wise (wrapping matches upstream's unchecked
/// s16 arithmetic on sane directions).
fn v3mul_i16(a: crate::irr_math::V3s16, o: i16) -> crate::irr_math::V3s16 {
    crate::irr_math::V3s16::new(
        a.x.wrapping_mul(o),
        a.y.wrapping_mul(o),
        a.z.wrapping_mul(o),
    )
}

// ---------------------------------------------------------------------------
// Dungeon entry points from upstream mapgen.cpp (`MapgenBasic::
// generateDungeons`) and mapgen_v6.cpp (desert temples). They live here rather
// than in the Mapgen base modules because they are pure functions of
// (vm, seed, blockseed, params) and the Mapgen structs are still evolving in
// this port; the parameter-shaping logic is a 1:1 translation of the upstream
// functions.
// ---------------------------------------------------------------------------

/// MGV6 spflags (upstream mapgen_v6.h); only the temple bit is modeled here.
pub const MGV6_TEMPLES: u32 = 0x40;

/// Context the dungeon generators need from the surrounding mapgen/biome
/// layer (upstream reads these off MapgenBasic / Biome directly). Callers
/// resolve the biome at the mapchunk midpoint and pass the resolved nodes.
#[derive(Debug, Clone, Copy)]
pub struct DungeonNodeSources {
    /// `biome->c_dungeon` / `c_dungeon_alt` / `c_dungeon_stair`
    pub c_dungeon: ContentT,
    pub c_dungeon_alt: ContentT,
    pub c_dungeon_stair: ContentT,
    /// `c_cobble` mapgen alias resolved by the emerge layer
    pub c_cobble: ContentT,
    /// `biome->c_stone`
    pub c_stone: ContentT,
}

/// `MapgenBasic::generateDungeons` dungeon-count noise clamp:
/// `u16 num_dungeons = std::fmax(std::floor(NoiseFractal3D(...)), 0.0f)`.
/// Negative noise values clamp to 0 (no dungeons); positive values truncate
/// toward zero (f32 floor then u16 truncation).
pub fn dungeon_count_from_noise(
    np: &luanti_util::noise::NoiseParams,
    x: f32,
    y: f32,
    z: f32,
    seed: i32,
) -> u16 {
    let n = luanti_util::noise::noise_fractal_3d(np, x, y, z, seed);
    let floored = n.floor().max(0.0);
    floored as u16
}

/// `MapgenBasic::generateDungeons` — the y-range and biome-resolution parts
/// depend on the surrounding MapgenBasic state; the caller resolves the biome
/// into `sources` and applies the y guards, mirroring upstream's three-branch
/// fallback (biome dungeon nodes / cobble alias / biome stone).
#[allow(clippy::too_many_arguments)]
pub fn generate_dungeons(
    vm: &mut VoxelManipulator,
    ndef: &NodeDefManager,
    gennotify: &mut GenerateNotifier,
    seed: i32,
    blockseed: u32,
    np_dungeons: &luanti_util::noise::NoiseParams,
    node_min: crate::irr_math::V3s16,
    sources: &DungeonNodeSources,
) {
    let num_dungeons = dungeon_count_from_noise(
        np_dungeons,
        node_min.x as f32,
        node_min.y as f32,
        node_min.z as f32,
        seed,
    );
    if num_dungeons == 0 {
        return;
    }

    let mut ps = PseudoRandom::new((blockseed as i32).wrapping_add(70033));

    let mut dp = DungeonParams::default();
    dp.np_alt_wall = luanti_util::noise::NoiseParams::new(
        -0.4,
        1.0,
        V3f::new(40.0, 40.0, 40.0),
        32474,
        6,
        1.1,
        2.0,
        luanti_util::noise::NOISE_FLAG_DEFAULTS,
    );

    dp.seed = seed;
    dp.only_in_ground = true;
    dp.num_dungeons = num_dungeons;
    dp.notifytype = GenNotifyType::Dungeon;
    dp.num_rooms = prange(&mut ps, 2, 16) as u16;
    dp.room_size_min = crate::irr_math::V3s16::new(5, 5, 5);
    dp.room_size_max = crate::irr_math::V3s16::new(12, 6, 12);
    dp.room_size_large_min = crate::irr_math::V3s16::new(12, 6, 12);
    dp.room_size_large_max = crate::irr_math::V3s16::new(16, 16, 16);
    dp.large_room_chance = if prange(&mut ps, 1, 4) == 1 { 8 } else { 0 };
    dp.diagonal_dirs = prange(&mut ps, 1, 8) == 1;
    // Diagonal corridors must have 'hole' width >=2 to be passable
    let holewidth: i16 = if dp.diagonal_dirs { 2 } else { prange(&mut ps, 1, 2) as i16 };
    dp.holesize = crate::irr_math::V3s16::new(holewidth, 3, holewidth);
    dp.corridor_len_min = 1;
    dp.corridor_len_max = 13;

    // Use biome-defined dungeon nodes if defined
    if sources.c_dungeon != CONTENT_IGNORE {
        dp.c_wall = sources.c_dungeon;
        // If 'node_dungeon_alt' is not defined by biome, it and dp.c_alt_wall
        // become CONTENT_IGNORE which skips the alt wall node placement loop.
        dp.c_alt_wall = sources.c_dungeon_alt;
        // Stairs fall back to 'c_dungeon' if not defined by biome
        dp.c_stair = if sources.c_dungeon_stair != CONTENT_IGNORE {
            sources.c_dungeon_stair
        } else {
            sources.c_dungeon
        };
    // Fallback to using cobble mapgen alias if defined
    } else if sources.c_cobble != CONTENT_IGNORE {
        dp.c_wall = sources.c_cobble;
        dp.c_alt_wall = CONTENT_IGNORE;
        dp.c_stair = sources.c_cobble;
    // Fallback to using biome-defined stone
    } else {
        dp.c_wall = sources.c_stone;
        dp.c_alt_wall = CONTENT_IGNORE;
        dp.c_stair = sources.c_stone;
    }

    let mut dgen = DungeonGen::new(ndef, Some(gennotify), Some(&dp));
    dgen.generate(vm, blockseed, node_min, node_min);
}

/// Dungeon generation for mapgen v6 (upstream mapgen_v6.cpp, inside
/// `MapgenV6::generate` under `MG_DUNGEONS`). The `MG_DUNGEONS` flag and
/// y-range guards are applied by the caller; the desert check
/// (`getBiome(0, v2s16(node_min.X, node_min.Z)) == BT_DESERT`) is resolved by
/// the caller into `is_desert` because the v6 biome manager is not ported yet.
/// `np_dungeons` is `MapgenV6::np_dungeons` (mapgen_v6.cpp ctor:
/// `NoiseParams(0.9, 0.5, v3f(500, 500, 500), 0, 2, 0.8, 2.0)`); callers pass
/// the resolved NoiseParams to stay faithful.
#[allow(clippy::too_many_arguments)]
pub fn generate_v6_dungeons(
    vm: &mut VoxelManipulator,
    ndef: &NodeDefManager,
    gennotify: &mut GenerateNotifier,
    seed: i32,
    blockseed: u32,
    np_dungeons: &luanti_util::noise::NoiseParams,
    node_min: crate::irr_math::V3s16,
    spflags: u32,
    is_desert: bool,
    // resolved content aliases (mapgen_v6 ctor: c_cobble, c_mossycobble,
    // c_stair_cobble, c_desert_stone, c_stair_desert_stone)
    c_cobble: ContentT,
    c_mossycobble: ContentT,
    c_stair_cobble: ContentT,
    c_desert_stone: ContentT,
    c_stair_desert_stone: ContentT,
) {
    let num_dungeons = dungeon_count_from_noise(
        np_dungeons,
        node_min.x as f32,
        node_min.y as f32,
        node_min.z as f32,
        seed,
    );
    if num_dungeons == 0 {
        return;
    }

    let mut ps = PseudoRandom::new((blockseed as i32).wrapping_add(4713));

    let mut dp = DungeonParams::default();

    dp.seed = seed;
    dp.num_dungeons = num_dungeons;
    dp.only_in_ground = true;
    dp.corridor_len_min = 1;
    dp.corridor_len_max = 13;
    dp.num_rooms = prange(&mut ps, 2, 16) as u16;
    dp.large_room_chance = if prange(&mut ps, 1, 4) == 1 { 1 } else { 0 };

    dp.np_alt_wall = luanti_util::noise::NoiseParams::new(
        -0.4,
        1.0,
        V3f::new(40.0, 40.0, 40.0),
        32474,
        6,
        1.1,
        2.0,
        luanti_util::noise::NOISE_FLAG_DEFAULTS,
    );

    if (spflags & MGV6_TEMPLES) != 0 && is_desert {
        dp.c_wall = c_desert_stone;
        dp.c_alt_wall = CONTENT_IGNORE;
        dp.c_stair = c_stair_desert_stone;

        dp.diagonal_dirs = true;
        dp.holesize = crate::irr_math::V3s16::new(2, 3, 2);
        dp.room_size_min = crate::irr_math::V3s16::new(6, 9, 6);
        dp.room_size_max = crate::irr_math::V3s16::new(10, 11, 10);
        dp.room_size_large_min = crate::irr_math::V3s16::new(10, 13, 10);
        dp.room_size_large_max = crate::irr_math::V3s16::new(18, 21, 18);
        dp.notifytype = GenNotifyType::Temple;
    } else {
        dp.c_wall = c_cobble;
        dp.c_alt_wall = c_mossycobble;
        dp.c_stair = c_stair_cobble;

        dp.diagonal_dirs = false;
        dp.holesize = crate::irr_math::V3s16::new(1, 2, 1);
        dp.room_size_min = crate::irr_math::V3s16::new(4, 4, 4);
        dp.room_size_max = crate::irr_math::V3s16::new(8, 6, 8);
        dp.room_size_large_min = crate::irr_math::V3s16::new(8, 8, 8);
        dp.room_size_large_max = crate::irr_math::V3s16::new(16, 16, 16);
        dp.notifytype = GenNotifyType::Dungeon;
    }

    let mut dgen = DungeonGen::new(ndef, Some(gennotify), Some(&dp));
    dgen.generate(vm, blockseed, node_min, node_min);
}

/// `MapgenV6::np_dungeons` (upstream mapgen_v6.cpp ctor).
pub fn np_dungeons_v6() -> luanti_util::noise::NoiseParams {
    luanti_util::noise::NoiseParams::new(
        0.9,
        0.5,
        V3f::new(500.0, 500.0, 500.0),
        0,
        2,
        0.8,
        2.0,
        luanti_util::noise::NOISE_FLAG_DEFAULTS,
    )
}
