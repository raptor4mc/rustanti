// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors
//
//! Port of the server inventory-action application path
//! (`src/server/serverinventorymgr.{h,cpp}` +
//! `src/inventorymanager.cpp`):
//! `IMoveAction::apply` (same-inventory moves, cross-inventory moves with
//! full-stack swap, `MoveSomewhere`), `IDropAction::apply` (inventory
//! part) and `ICraftAction::apply` (craft-grid evaluation through the
//! `luanti-map` `CraftDefManager`), plus the
//! `ServerInventoryManager::getInventory` / `setInventoryModified`
//! location resolution over the live server state.
//!
//! Everything mutates the real `luanti-map` `Inventory` objects through a
//! host trait so both the assembled `Server` and tests can drive it. The
//! host hands out inventory access through a scoped callback
//! ([`InventoryHost::with_inventory`]) because detached inventories live
//! behind the script engine's `Rc<RefCell<dyn InventoryMgrs>>` handle and
//! player inventories behind the `Server` player map — no aliased mutable
//! borrows exist anywhere (the upstream pointer dance with `getList` on
//! both endpoints is sequentialized; the observable result, including
//! full-stack swaps, mirrors `InventoryList::moveItem` step by step).
//!
//! After an action the affected player's inventory is marked dirty and
//! re-sent as `TOCLIENT_INVENTORY` (upstream sends it from the packet
//! handler).
//!
//! Documented gaps vs upstream (recorded through the host's `record_gap`):
//! - Lua allow_*/on_* callbacks (`allowMove/allowPut/allowTake/onMove/
//!   onPut/onTake/onDrop/onCraft/CraftPredict`) are not wired yet, so the
//!   `src_can_take_count`/`dst_can_put_count` limits are always -1
//!   (unrestricted) — bit-faithful for mods without those callbacks.
//! - `IDropAction` does not spawn the dropped item entity
//!   (`item_OnDrop` → `__builtin:item` object); the stack is removed from
//!   the inventory as upstream does.
//! - `NodeMeta` inventory locations resolve to nothing (node metadata
//!   inventories are string-backed in the port; moves into/out of chests
//!   are recorded as a gap by the host).

use luanti_map::craftdef::{CraftInput, CraftMethod, CraftOutput};
use luanti_map::inventory::{Inventory, ItemStack};
use luanti_map::itemdef::ItemDefManager;
use luanti_map::serveractiveobject::InventoryLocation;

/// Host abstraction over the live server inventory state
/// (`ServerInventoryManager` + the IGameDef craft/item managers).
pub trait InventoryHost {
    /// `ServerInventoryManager::getInventory` + scoped mutation. `None`
    /// means the location does not resolve (no such player / no node
    /// metadata inventory / no detached inventory).
    fn with_inventory<R>(
        &mut self,
        loc: &InventoryLocation,
        f: impl FnOnce(&mut Inventory) -> R,
    ) -> Option<R>;

    /// `gamedef->idef()` (returned by value: the manager lives behind a
    /// `RefCell` in the assembled server)
    fn itemdef(&self) -> ItemDefManager;

    /// `gamedef->getCraftDefManager()->getCraftResult`
    /// (`decrement_input` writes back into `input`).
    fn craft_result(
        &mut self,
        input: &mut CraftInput,
        output: &mut CraftOutput,
        replacements: &mut Vec<ItemStack>,
        decrement_input: bool,
    ) -> bool;

    /// `ServerInventoryManager::setInventoryModified`
    fn set_inventory_modified(&mut self, loc: &InventoryLocation);

    /// A non-fatal gap to report (upstream infostream/actionstream paths
    /// that need subsystems not ported this wave).
    fn record_gap(&mut self, what: &str);
}

/// `getCraftingResult` (inventorymanager.cpp): mangle the "craft" grid
/// into a `CraftInput`, evaluate it and (on `decrement_input`) write the
/// decremented grid back. Returns false when the inventory has no "craft"
/// list or no recipe hits.
pub fn get_crafting_result<H: InventoryHost + ?Sized>(
    host: &mut H,
    inv_loc: &InventoryLocation,
    result: &mut ItemStack,
    replacements: &mut Vec<ItemStack>,
    decrement_input: bool,
) -> bool {
    result.clear();

    // 1) Read the grid (scoped borrow).
    let grid = host
        .with_inventory(inv_loc, |inv| {
            let clist = inv.get_list("craft")?;
        let width = if clist.get_width() != 0 {
            clist.get_width()
        } else {
            3
        };
            Some((width, clist.get_items().to_vec()))
        })
        .flatten();
    let Some((width, items)) = grid else {
        // no inventory or no craft list: upstream infostreams + false
        host.record_gap("getCraftingResult: inventory/craft list not found");
        return false;
    };

    // 2) Evaluate through the craftdef manager (no inventory borrow held).
    let mut ci = CraftInput::new(CraftMethod::Normal, width, items);
    let mut co = CraftOutput::default();
    let found = host.craft_result(&mut ci, &mut co, replacements, decrement_input);
    if found {
        let itemdef = host.itemdef();
        let mut parsed = ItemStack::default();
        if parsed.de_serialize_str(&co.item, Some(&itemdef)).is_ok() {
            *result = parsed;
        }
    }

    // 3) CraftInput has been changed, apply changes back into the grid.
    if found && decrement_input {
        let changed = ci.items.clone();
        host.with_inventory(inv_loc, |inv| {
            let Some(clist) = inv.get_list_mut("craft") else {
                return;
            };
            let size = clist.get_size();
            for i in 0..size {
                let item = changed.get(i as usize).cloned().unwrap_or_default();
                clist.change_item(i, &item);
            }
        });
    }

    found
}

/// `IMoveAction::apply` (inventorymanager.cpp). Returns the number of
/// items actually moved.
#[allow(clippy::too_many_arguments)]
pub fn apply_move_action<H: InventoryHost + ?Sized>(
    host: &mut H,
    player_name: &str,
    move_somewhere: bool,
    mut count: u16,
    from_inv: &InventoryLocation,
    from_list: &str,
    from_i: i16,
    to_inv: &InventoryLocation,
    to_list: &str,
    to_i: i16,
) -> u16 {
    let _ = player_name;

    if move_somewhere {
        // `MoveSomewhere`: try all non-empty slots first, then the empty
        // ones (upstream re-invokes apply() per slot with
        // caused_by_move_somewhere = true). Slot scanning reads the
        // destination list through scoped access.
        let dest_size = host
            .with_inventory(to_inv, |inv| {
                inv.get_list(to_list).map(|l| l.get_size())
            })
            .flatten()
            .unwrap_or_else(|| {
                host.record_gap("IMoveAction: destination inventory or list not found");
                0
            });
        if dest_size == 0 {
            // distinguish "no dest" from "empty list": check presence again
            let present = host
                .with_inventory(to_inv, |inv| {
                    inv.get_list(to_list).map(|l| l.get_size())
                })
                .flatten()
                .is_some();
            if !present {
                return 0;
            }
        }

        let mut moved_total = 0u16;
        for phase in 0..2u8 {
            for dest_i in 0..dest_size {
                // NOTE: count == 0 means "the whole stack" (upstream); the
                // scan must not stop on it — subsequent slots find the
                // source empty and move nothing.
                let empty = host
                    .with_inventory(to_inv, |inv| {
                        inv.get_list(to_list).and_then(|l| l.get_item(dest_i).ok()).map(|s| s.is_empty())
                    })
                    .flatten()
                    .unwrap_or(true);
                if (phase == 0) == empty {
                    continue;
                }
                let moved = apply_move_action(
                    host,
                    player_name,
                    false,
                    count,
                    from_inv,
                    from_list,
                    from_i,
                    to_inv,
                    to_list,
                    dest_i as i16,
                );
                count = count.saturating_sub(moved);
                moved_total += moved;
            }
        }
        return moved_total;
    }

    if from_i < 0 || to_i < 0 {
        host.record_gap("IMoveAction: negative index");
        return 0;
    }
    let from_i = from_i as u32;
    let to_i = to_i as u32;
    let same_inv = from_inv == to_inv;

    // Endpoint presence + index bounds check (scoped reads).
    let src_ok = host.with_inventory(from_inv, |inv| {
        inv.get_list(from_list)
            .map(|l| from_i < l.get_size())
            .unwrap_or(false)
    });
    if src_ok != Some(true) {
        host.record_gap("IMoveAction: source inventory or list not found / index out of bounds");
        return 0;
    }
    if same_inv && from_list == to_list && from_i == to_i {
        return 0; // Same slot
    }
    let dst_ok = host.with_inventory(to_inv, |inv| {
        inv.get_list(to_list)
            .map(|l| to_i < l.get_size())
            .unwrap_or(false)
    });
    if dst_ok != Some(true) {
        host.record_gap("IMoveAction: destination inventory or list not found / index out of bounds");
        return 0;
    }

    // Collect information of endpoints.
    let itemdef = host.itemdef();
    let mut src_item = host
        .with_inventory(from_inv, |inv| {
            let list_from = inv.get_list(from_list)?;
            let mut it = list_from.get_item(from_i).cloned().unwrap_or_default();
            if count > 0 && count < it.count {
                it.count = count;
            }
            Some(it)
        })
        .flatten()
        .unwrap_or_default();
    if src_item.is_empty() {
        return 0;
    }

    // Upstream allow_*/on_* Lua callbacks: not wired (limits are -1 /
    // unrestricted; bit-faithful for mods without those callbacks).

    // this is needed for swapping items inside one inventory to work
    let (allow_swap, mut move_count) = host
        .with_inventory(to_inv, |inv| {
            let list_to = inv.get_list(to_list)?;
            let mut restitem = ItemStack::default();
            let fits = list_to.item_fits_at(to_i, &src_item, Some(&mut restitem), &itemdef);
            let allow_swap = !fits && restitem.count == src_item.count;
            let move_count = src_item.count - restitem.count;
            Some((allow_swap, move_count))
        })
        .flatten()
        .unwrap_or((false, 0));
    if allow_swap {
        // Swap will affect the entire stack if it can be performed
        src_item = host
            .with_inventory(from_inv, |inv| {
                inv.get_list(from_list)?
                    .get_item(from_i)
                    .cloned()
                    .ok()
            })
            .flatten()
            .unwrap_or_default();
        move_count = src_item.count;
    }
    let src_item_count = move_count; // Temporary movement stack

    // If no items will be moved, undo client prediction by re-marking the
    // player inventories modified (upstream does the same for moves of 0).
    if move_count == 0 {
        if let InventoryLocation::Player(_) = from_inv {
            host.set_inventory_modified(from_inv);
        }
        if let InventoryLocation::Player(_) = to_inv {
            host.set_inventory_modified(to_inv);
        }
        return 0;
    }

    // Perform actual move: mirrors `InventoryList::moveItem` step by step,
    // with each step on one inventory at a time.
    //
    // 1) Take from the source list.
    let mut moved = host
        .with_inventory(from_inv, |inv| {
            let list_from = inv.get_list_mut(from_list)?;
            Some(list_from.take_item_at(from_i, src_item_count as u32))
        })
        .flatten()
        .unwrap_or_default();

    // 2) Try to add to the destination list.
    let leftover = host
        .with_inventory(to_inv, |inv| {
            let list_to = inv.get_list_mut(to_list)?;
            Some(list_to.add_item_at(to_i, &moved, &itemdef))
        })
        .flatten()
        .unwrap_or_default();

    // 3) If something is returned, the item was not fully added.
    if !leftover.is_empty() {
        moved.remove(leftover.count);
        let src_count = host
            .with_inventory(from_inv, |inv| {
                inv.get_list(from_list)?
                    .get_item(from_i)
                    .ok()
                    .map(|s| s.count)
            })
            .flatten()
            .unwrap_or(0);
        let mut restored = leftover;
        restored.add(src_count); // leftover + source count
        host.with_inventory(from_inv, |inv| {
            // do NOT use addItem to allow oversized stacks!
            if let Some(list_from) = inv.get_list_mut(from_list) {
                list_from.change_item(from_i, &restored);
            }
        });

        // Swap if no items could be moved
        if moved.is_empty() && allow_swap {
            // Take item from source list
            moved = host
                .with_inventory(from_inv, |inv| {
                    let list_from = inv.get_list_mut(from_list)?;
                    Some(list_from.change_item(from_i, &ItemStack::default()))
                })
                .flatten()
                .unwrap_or_default();
            // Adding was not possible, swap the items.
            let item2 = host
                .with_inventory(to_inv, |inv| {
                    let list_to = inv.get_list_mut(to_list)?;
                    Some(list_to.change_item(to_i, &moved))
                })
                .flatten()
                .unwrap_or_default();
            // Put item from destination list to the source list
            host.with_inventory(from_inv, |inv| {
                if let Some(list_from) = inv.get_list_mut(from_list) {
                    list_from.change_item(from_i, &item2);
                }
            });
        }
    }

    // Report move to endpoints (on_move/on_take/on_put callbacks not wired).
    if same_inv {
        host.set_inventory_modified(from_inv);
    } else {
        host.set_inventory_modified(to_inv);
        host.set_inventory_modified(from_inv);
    }

    moved.count
}

/// `IDropAction::apply` (inventory part; the dropped item entity spawn is a
/// recorded gap). Returns the number of items actually removed.
pub fn apply_drop_action<H: InventoryHost + ?Sized>(
    host: &mut H,
    count: u16,
    from_inv: &InventoryLocation,
    from_list: &str,
    from_i: i16,
) -> u16 {
    if from_i < 0 {
        return 0;
    }
    let from_i = from_i as u32;
    let removed = host
        .with_inventory(from_inv, |inv| {
            let list = inv.get_list_mut(from_list)?;
            if from_i >= list.get_size() {
                return Some(0u16);
            }
            let src = list.get_item(from_i).cloned().unwrap_or_default();
            if src.is_empty() {
                return Some(0u16);
            }
            let take = if count == 0 { src.count } else { count.min(src.count) };
            let item = list.take_item_at(from_i, take as u32);
            Some(item.count)
        })
        .flatten()
        .unwrap_or_else(|| {
            host.record_gap("IDropAction: source inventory or list not found");
            0
        });
    if removed > 0 {
        host.set_inventory_modified(from_inv);
        host.record_gap("IDropAction: dropped item entity spawn (item_OnDrop)");
    }
    removed
}

/// `ICraftAction::apply` (inventorymanager.cpp) through the craftdef
/// manager. Returns the total crafted output itemstrings (for tests).
pub fn apply_craft_action<H: InventoryHost + ?Sized>(
    host: &mut H,
    player_name: &str,
    count: u16,
    craft_inv: &InventoryLocation,
) -> Vec<String> {
    let _ = player_name;
    let mut crafted_out: Vec<String> = Vec::new();

    // The craft/craftresult lists must exist.
    let lists_ok = host.with_inventory(craft_inv, |inv| {
        if inv.get_list("craft").is_none() {
            return false; // craft list not found
        }
        match inv.get_list("craftresult") {
            Some(cr) if cr.get_size() >= 1 => true,
            _ => false, // craftresult not found / too short
        }
    });
    if lists_ok != Some(true) {
        host.record_gap("ICraftAction: inventory/craft/craftresult lists not found");
        return crafted_out;
    }

    let itemdef = host.itemdef();
    let mut count_remaining = count as i32;
    let mut output_replacements: Vec<ItemStack> = Vec::new();

    // getCraftingResult (predict, no decrement)
    let mut crafted = ItemStack::default();
    let mut repl = Vec::new();
    let found = get_crafting_result(host, craft_inv, &mut crafted, &mut repl, false);

    let mut found = found && !crafted.is_empty();
    while found {
        // list_craftresult->itemFits(0, crafted)
        let fits = host
            .with_inventory(craft_inv, |inv| {
                inv.get_list("craftresult")
                    .map(|cr| cr.item_fits_at(0, &crafted, None, &itemdef))
            })
            .flatten()
            .unwrap_or(false);
        if !fits {
            break;
        }

        // Decrement input and add crafting output
        let mut temp: Vec<ItemStack> = Vec::new();
        {
            let mut crafted2 = ItemStack::default();
            get_crafting_result(host, craft_inv, &mut crafted2, &mut temp, true);
            crafted = crafted2;
        }
        // list_craftresult->addItem(0, crafted)
        host.with_inventory(craft_inv, |inv| {
            if let Some(cr) = inv.get_list_mut("craftresult") {
                cr.add_item_at(0, &crafted, &itemdef);
            }
        });
        host.set_inventory_modified(craft_inv);
        crafted_out.push(crafted.get_item_string(false));

        // Merge replacements (upstream merge loop)
        for itemstack in temp {
            for output_replacement in output_replacements.iter_mut() {
                if itemstack.name == output_replacement.name {
                    let merged = output_replacement.add_item(itemstack.clone(), &itemdef);
                    *output_replacement = merged;
                    if output_replacement.is_empty() {
                        continue;
                    }
                }
            }
            output_replacements.push(itemstack);
        }

        // Decrement counter
        if count_remaining == 1 {
            break;
        }
        if count_remaining > 1 {
            count_remaining -= 1;
        }

        // Get next crafting result
        let mut repl = Vec::new();
        let next = get_crafting_result(host, craft_inv, &mut crafted, &mut repl, false);
        found = next && !crafted.is_empty();
    }

    // Put the replacements into "main" if it exists (no drop fallback:
    // item entity spawning is not ported).
    if !output_replacements.is_empty() {
        let mut leftover: Vec<ItemStack> = Vec::new();
        let had_main = host
            .with_inventory(craft_inv, |inv| {
                match inv.get_list_mut("main") {
                    Some(main) => {
                        for r in &output_replacements {
                            let rest = main.add_item(r, &itemdef);
                            if !rest.is_empty() {
                                leftover.push(rest);
                            }
                        }
                        true
                    }
                    None => false,
                }
            })
            .unwrap_or(false);
        if !had_main || !leftover.is_empty() {
            host.record_gap("ICraftAction: replacement drop fallback (item_OnDrop)");
        }
    }

    crafted_out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// In-memory host: one `Inventory` per location encoding.
    struct TestHost {
        inventories: HashMap<String, Inventory>,
        itemdef: ItemDefManager,
        gaps: Vec<String>,
    }

    impl TestHost {
        fn new() -> Self {
            let mut itemdef = ItemDefManager::default();
            itemdef.register_item(&luanti_map::itemdef::ItemDefinition {
                name: "test:apple".into(),
                stack_max: 99,
                ..Default::default()
            });
            itemdef.register_item(&luanti_map::itemdef::ItemDefinition {
                name: "test:stick".into(),
                stack_max: 99,
                ..Default::default()
            });
            TestHost {
                inventories: HashMap::new(),
                itemdef,
                gaps: Vec::new(),
            }
        }

        fn key(loc: &InventoryLocation) -> String {
            match loc {
                InventoryLocation::Player(n) => format!("player:{n}"),
                InventoryLocation::NodeMeta { p } => {
                    format!("nodemeta:{},{},{}", p.x, p.y, p.z)
                }
                InventoryLocation::Detached(n) => format!("detached:{n}"),
                _ => "invalid".to_string(),
            }
        }

        fn add_player(&mut self, name: &str) {
            let mut inv = Inventory::new();
            inv.add_list("main", 32);
            inv.add_list("craft", 9);
            inv.add_list("craftresult", 1);
            self.inventories.insert(Self::key(&InventoryLocation::Player(name.into())), inv);
        }

        fn put(&mut self, loc: &InventoryLocation, list: &str, i: u32, name: &str, count: u16) {
            let inv = self.inventories.get_mut(&Self::key(loc)).unwrap();
            let l = inv.get_list_mut(list).unwrap();
            let stack = ItemStack {
                name: name.to_string(),
                count,
                ..Default::default()
            };
            l.change_item(i, &stack);
        }
    }

    impl InventoryHost for TestHost {
        fn with_inventory<R>(
            &mut self,
            loc: &InventoryLocation,
            f: impl FnOnce(&mut Inventory) -> R,
        ) -> Option<R> {
            self.inventories.get_mut(&Self::key(loc)).map(f)
        }

        fn itemdef(&self) -> ItemDefManager {
            self.itemdef.clone()
        }

        fn craft_result(
            &mut self,
            _input: &mut CraftInput,
            _output: &mut CraftOutput,
            _replacements: &mut Vec<ItemStack>,
            _decrement_input: bool,
        ) -> bool {
            false
        }

        fn set_inventory_modified(&mut self, _loc: &InventoryLocation) {}

        fn record_gap(&mut self, what: &str) {
            self.gaps.push(what.to_string());
        }
    }

    #[test]
    fn test_move_between_slots() {
        let mut host = TestHost::new();
        host.add_player("p");
        let loc = InventoryLocation::Player("p".into());
        host.put(&loc, "main", 0, "test:apple", 5);
        let n = apply_move_action(&mut host, "p", false, 0, &loc, "main", 0, &loc, "main", 3);
        assert_eq!(n, 5);
        let inv = host.inventories.get(&TestHost::key(&loc)).unwrap();
        assert!(inv.get_list("main").unwrap().get_item(0).unwrap().is_empty());
        let at3 = inv.get_list("main").unwrap().get_item(3).unwrap().clone();
        assert_eq!(at3.name, "test:apple");
        assert_eq!(at3.count, 5);
    }

    #[test]
    fn test_move_partial_count_non_stackable_swaps() {
        let mut host = TestHost::new();
        host.add_player("p");
        let loc = InventoryLocation::Player("p".into());
        host.put(&loc, "main", 0, "test:apple", 5);
        host.put(&loc, "main", 3, "test:stick", 2);
        apply_move_action(&mut host, "p", false, 2, &loc, "main", 0, &loc, "main", 3);
        let inv = host.inventories.get(&TestHost::key(&loc)).unwrap();
        // apple cannot stack onto stick: the whole stacks swap (upstream
        // allow_swap semantics)
        assert_eq!(inv.get_list("main").unwrap().get_item(0).unwrap().name, "test:stick");
        assert_eq!(inv.get_list("main").unwrap().get_item(0).unwrap().count, 2);
        assert_eq!(inv.get_list("main").unwrap().get_item(3).unwrap().name, "test:apple");
        assert_eq!(inv.get_list("main").unwrap().get_item(3).unwrap().count, 5);
    }

    #[test]
    fn test_swap_full_stacks() {
        let mut host = TestHost::new();
        host.add_player("p");
        let loc = InventoryLocation::Player("p".into());
        host.put(&loc, "main", 0, "test:apple", 50);
        host.put(&loc, "main", 1, "test:stick", 50);
        apply_move_action(&mut host, "p", false, 0, &loc, "main", 0, &loc, "main", 1);
        let inv = host.inventories.get(&TestHost::key(&loc)).unwrap();
        assert_eq!(inv.get_list("main").unwrap().get_item(0).unwrap().name, "test:stick");
        assert_eq!(inv.get_list("main").unwrap().get_item(1).unwrap().name, "test:apple");
    }

    #[test]
    fn test_move_somewhere_fills_stacks_first() {
        let mut host = TestHost::new();
        host.add_player("p");
        let loc = InventoryLocation::Player("p".into());
        host.put(&loc, "main", 0, "test:apple", 90);
        host.put(&loc, "main", 1, "test:apple", 90);
        apply_move_action(&mut host, "p", true, 0, &loc, "main", 0, &loc, "main", 1);
        let inv = host.inventories.get(&TestHost::key(&loc)).unwrap();
        // count == 0 means the whole stack: the non-empty stack at slot 1
        // is filled to 99 first (9 moved), then the remainder lands in the
        // next empty slot (upstream re-applies per slot until the source
        // is empty)
        assert!(inv.get_list("main").unwrap().get_item(0).unwrap().is_empty());
        assert_eq!(inv.get_list("main").unwrap().get_item(1).unwrap().count, 99);
        assert_eq!(inv.get_list("main").unwrap().get_item(2).unwrap().count, 81);
    }

    #[test]
    fn test_move_cross_inventory() {
        let mut host = TestHost::new();
        host.add_player("p");
        host.inventories.insert("detached:chest".into(), {
            let mut inv = Inventory::new();
            inv.add_list("storage", 8);
            inv
        });
        let from = InventoryLocation::Player("p".into());
        let to = InventoryLocation::Detached("chest".into());
        host.put(&from, "main", 0, "test:apple", 20);
        let n = apply_move_action(&mut host, "p", false, 7, &from, "main", 0, &to, "storage", 2);
        assert_eq!(n, 7);
        assert_eq!(
            host.inventories.get(&TestHost::key(&from)).unwrap()
                .get_list("main").unwrap().get_item(0).unwrap().count,
            13
        );
        assert_eq!(
            host.inventories.get(&TestHost::key(&to)).unwrap()
                .get_list("storage").unwrap().get_item(2).unwrap().count,
            7
        );
    }

    #[test]
    fn test_drop_action() {
        let mut host = TestHost::new();
        host.add_player("p");
        let loc = InventoryLocation::Player("p".into());
        host.put(&loc, "main", 2, "test:apple", 7);
        let n = apply_drop_action(&mut host, 3, &loc, "main", 2);
        assert_eq!(n, 3);
        let inv = host.inventories.get(&TestHost::key(&loc)).unwrap();
        assert_eq!(inv.get_list("main").unwrap().get_item(2).unwrap().count, 4);
        // drop everything
        let n2 = apply_drop_action(&mut host, 0, &loc, "main", 2);
        assert_eq!(n2, 4);
        assert!(host.inventories.get(&TestHost::key(&loc)).unwrap()
            .get_list("main").unwrap().get_item(2).unwrap().is_empty());
    }

    #[test]
    fn test_same_slot_move_is_noop() {
        let mut host = TestHost::new();
        host.add_player("p");
        let loc = InventoryLocation::Player("p".into());
        host.put(&loc, "main", 0, "test:apple", 5);
        apply_move_action(&mut host, "p", false, 0, &loc, "main", 0, &loc, "main", 0);
        let inv = host.inventories.get(&TestHost::key(&loc)).unwrap();
        assert_eq!(inv.get_list("main").unwrap().get_item(0).unwrap().count, 5);
    }
}
