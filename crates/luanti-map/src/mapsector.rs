//! MapSector (upstream: src/mapsector.{h,cpp}) — an Y-wise stack of MapBlocks.

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 celeron55, Perttu Ahola <celeron55@gmail.com>

use std::collections::HashMap;
use std::rc::Rc;
use std::cell::RefCell;

use crate::irr_math::{V2, V3s16};
use crate::mapblock::{blockpos_over_max_limit, GameDef, MapBlock};
use crate::serialization::SerializationError;

/// Position on parent (in MapBlock widths)
pub type V2s16 = V2<i16>;

/// This is an Y-wise stack of MapBlocks.
pub struct MapSector {
    /// The pile of MapBlocks (upstream: unordered_map<s16, unique_ptr>)
    m_blocks: HashMap<i16, Box<MapBlock>>,
    /// Position on parent (in MapBlock widths)
    m_pos: V2s16,
    gamedef: Rc<RefCell<dyn GameDef>>,
}

impl MapSector {
    pub fn new(pos: V2s16, gamedef: Rc<RefCell<dyn GameDef>>) -> Self {
        MapSector {
            m_blocks: HashMap::new(),
            m_pos: pos,
            gamedef,
        }
    }

    /// `deleteBlocks` — deletes all blocks (regardless of reference count).
    /// Returns the number of blocks which were still ref'd.
    pub fn delete_blocks(&mut self) -> usize {
        let mut used = 0;
        for (_y, block) in self.m_blocks.drain() {
            if block.ref_get() > 0 {
                used += 1;
            }
        }
        used
    }

    pub fn get_pos(&self) -> V2s16 {
        self.m_pos
    }

    /// `getBlockNoCreateNoEx` — None if the block does not exist.
    pub fn get_block_no_create_no_ex(&self, y: i16) -> Option<&MapBlock> {
        // (Upstream caches the last result; a direct lookup is equivalent.)
        self.m_blocks.get(&y).map(|b| b.as_ref())
    }

    pub fn get_block_no_create_no_ex_mut(&mut self, y: i16) -> Option<&mut MapBlock> {
        self.m_blocks.get_mut(&y).map(|b| b.as_mut())
    }

    /// `createBlankBlockNoInsert` — errors if the position is over the
    /// max mapgen limit.
    pub fn create_blank_block_no_insert(
        &self,
        y: i16,
    ) -> Result<Box<MapBlock>, SerializationError> {
        if blockpos_over_max_limit(V3s16::new(0, y, 0)) {
            return Err(SerializationError::Serialization(
                "createBlankBlockNoInsert(): pos over max mapgen limit".into(),
            ));
        }

        let blockpos_map = V3s16::new(self.m_pos.x, y, self.m_pos.y);
        Ok(Box::new(MapBlock::new(
            blockpos_map,
            Rc::clone(&self.gamedef),
        )))
    }

    /// `createBlankBlock`
    pub fn create_blank_block(&mut self, y: i16) -> Result<&mut MapBlock, SerializationError> {
        let block = self.create_blank_block_no_insert(y)?;
        self.m_blocks.insert(y, block);
        Ok(self.m_blocks.get_mut(&y).unwrap_or_else(|| {
            // just inserted; unreachable
            unreachable!()
        }))
    }

    /// `insertBlock` — errors if a block already exists at the same y.
    pub fn insert_block(&mut self, block: Box<MapBlock>) -> Result<(), SerializationError> {
        let block_y = block.get_pos().y;

        if self.get_block_no_create_no_ex(block_y).is_some() {
            return Err(SerializationError::Serialization(
                "Block already exists".into(),
            ));
        }

        let p2d = V2s16::new(block.get_pos().x, block.get_pos().z);
        debug_assert_eq!(p2d.x, self.m_pos.x);
        debug_assert_eq!(p2d.y, self.m_pos.y);

        // Insert into container
        self.m_blocks.insert(block_y, block);
        Ok(())
    }

    /// `deleteBlock` — removes (and drops) the block at the given position.
    /// Upstream takes a block pointer; here the block y is used.
    pub fn delete_block(&mut self, y: i16) {
        self.detach_block(y);
        // returned smart-ptr is dropped
    }

    /// `detachBlock` — remove a block from the map and the sector without
    /// deleting it. Returns the owning pointer; the block is marked orphan.
    pub fn detach_block(&mut self, y: i16) -> Option<Box<MapBlock>> {
        // Remove from container
        let mut block = self.m_blocks.remove(&y)?;

        // Mark as removed
        block.make_orphan();
        Some(block)
    }

    /// `getBlocks` — copies the internal collection (as pointers).
    pub fn get_blocks(&self) -> Vec<&MapBlock> {
        let mut v: Vec<&MapBlock> = self.m_blocks.values().map(|b| b.as_ref()).collect();
        v.sort_by_key(|b| b.get_pos().y);
        v
    }

    /// `getBlocks` (mutable)
    pub fn get_blocks_mut(&mut self) -> Vec<&mut MapBlock> {
        self.m_blocks.values_mut().map(|b| b.as_mut()).collect()
    }

    /// Mutable iteration with keys (for `Map::timerUpdate`).
    pub fn blocks_mut(&mut self) -> impl Iterator<Item = (&i16, &mut MapBlock)> {
        self.m_blocks.iter_mut().map(|(k, v)| (k, v.as_mut()))
    }

    /// Access to the internal collection (const iteration only).
    pub fn blocks(&self) -> impl Iterator<Item = (&i16, &MapBlock)> {
        self.m_blocks.iter().map(|(k, v)| (k, v.as_ref()))
    }

    pub fn empty(&self) -> bool {
        self.m_blocks.is_empty()
    }

    pub fn size(&self) -> usize {
        self.m_blocks.len()
    }
}
