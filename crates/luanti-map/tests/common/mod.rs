//! Shared test scaffolding: the port of upstream's TestGameDef
//! (unittest/test.cpp `defineSomeNodes`).

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later

use luanti_map::inventory::Inventory;
use luanti_map::mapblock::GameDef;
use luanti_map::mapnode::ContentT;
use luanti_map::metadata::InventoryHandle;
use luanti_map::nodedef::{ContentFeatures, NodeDefManager};

pub struct TestGameDef {
    pub ndef: NodeDefManager,
}

impl TestGameDef {
    pub fn new() -> Self {
        let mut g = TestGameDef {
            ndef: NodeDefManager::new(),
        };
        g.define_some_nodes();
        g
    }

    /// `TestGameDef::defineSomeNodes`
    pub fn define_some_nodes(&mut self) {
        let mut f;

        //// Stone
        f = ContentFeatures::new();
        f.name = "default:stone".to_string();
        f.is_ground_content = true;
        self.ndef.set("default:stone", f);

        //// Grass
        f = ContentFeatures::new();
        f.name = "default:dirt_with_grass".to_string();
        f.is_ground_content = true;
        self.ndef.set("default:dirt_with_grass", f);

        //// Torch (minimal definition for lighting tests)
        f = ContentFeatures::new();
        f.name = "default:torch".to_string();
        f.light_source = 13;
        self.ndef.set("default:torch", f);

        //// Water
        f = ContentFeatures::new();
        f.name = "default:water".to_string();
        f.light_propagates = true;
        f.liquid_viscosity = 4;
        f.is_ground_content = true;
        self.ndef.set("default:water", f);

        //// Lava
        f = ContentFeatures::new();
        f.name = "default:lava".to_string();
        f.liquid_viscosity = 7;
        f.light_source = 13;
        f.is_ground_content = true;
        self.ndef.set("default:lava", f);

        //// Brick
        f = ContentFeatures::new();
        f.name = "default:brick".to_string();
        f.is_ground_content = true;
        self.ndef.set("default:brick", f);
    }
}

impl Default for TestGameDef {
    fn default() -> Self {
        Self::new()
    }
}

impl GameDef for TestGameDef {
    fn ndef(&self) -> &NodeDefManager {
        &self.ndef
    }

    fn ndef_mut(&mut self) -> &mut NodeDefManager {
        &mut self.ndef
    }

    fn new_inventory(&self) -> Box<dyn InventoryHandle> {
        Box::new(Inventory::new())
    }

    fn is_client(&self) -> bool {
        false
    }
}

/// Convenience: build an `Rc<RefCell<dyn GameDef>>` from a TestGameDef.
pub fn make_gamedef() -> std::rc::Rc<std::cell::RefCell<dyn GameDef>> {
    std::rc::Rc::new(std::cell::RefCell::new(TestGameDef::new()))
}
