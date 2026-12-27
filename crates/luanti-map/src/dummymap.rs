//! DummyMap (upstream: src/dummymap.h) — a minimal Map with pre-created
//! sectors/blocks, used by unit tests and modding utilities.

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2022 TurkeyMcMac, Jude Melton-Houghton <jwmhjwmh@gmail.com>

use std::cell::RefCell;
use std::rc::Rc;

use crate::irr_math::V3s16;
use crate::map::Map;
use crate::mapblock::GameDef;
use crate::mapnode::MapNode;
use crate::mapsector::V2s16;
use crate::serialization::SerializationError;

pub struct DummyMap {
    map: Map,
}

impl DummyMap {
    pub fn new(
        gamedef: Rc<RefCell<dyn GameDef>>,
        bpmin: V3s16,
        bpmax: V3s16,
    ) -> Result<Self, SerializationError> {
        let mut map = Map::new(gamedef);
        for z in bpmin.z..=bpmax.z {
            for x in bpmin.x..=bpmax.x {
                let p2d = V2s16::new(x, z);
                let mut sector =
                    crate::mapsector::MapSector::new(p2d, Rc::clone(map.gamedef()));
                for y in bpmin.y..=bpmax.y {
                    sector.create_blank_block(y)?;
                }
                map.sectors().insert(p2d, sector);
            }
        }
        map.may_save_blocks_flag = false;
        Ok(DummyMap { map })
    }

    /// `fill`
    pub fn fill(&mut self, bpmin: V3s16, bpmax: V3s16, n: MapNode) {
        for z in bpmin.z..=bpmax.z {
            for x in bpmin.x..=bpmax.x {
                for y in bpmin.y..=bpmax.y {
                    if let Some(block) = self
                        .map
                        .get_block_no_create_no_ex(V3s16::new(x, y, z))
                    {
                        for zn in 0..16i16 {
                            for yn in 0..16i16 {
                                for xn in 0..16i16 {
                                    block.set_node_no_check_xyz(xn, yn, zn, n);
                                }
                            }
                        }
                        block.expire_is_air_cache();
                    }
                }
            }
        }
    }

    /// `maySaveBlocks` override: always false.
    pub fn may_save_blocks(&self) -> bool {
        false
    }

    pub fn map(&mut self) -> &mut Map {
        &mut self.map
    }
}

impl std::ops::Deref for DummyMap {
    type Target = Map;
    fn deref(&self) -> &Map {
        &self.map
    }
}

impl std::ops::DerefMut for DummyMap {
    fn deref_mut(&mut self) -> &mut Map {
        &mut self.map
    }
}
