// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors
//
//! Mirrors `src/script/lua_api/l_craft.cpp` (ModApiCraft): `core.register_craft`
//! and `core.clear_craft`, converting Lua tables into the real
//! `CraftDefinition` variants with the exact upstream error messages.

use luanti_map::craftdef::{CraftDefinition, CraftInput, CraftMethod, CraftOutput};

use crate::cpp_api::c_content::{craft_input_for, read_clear_craft, read_craft, ClearCraftSpec};
use crate::cpp_api::l_item::{ContentRegistriesHandle, ServerRegistries};
use crate::ScriptResult;

/// Install the `ModApiCraft` surface into `core`.
pub fn install(
	lua: &mlua::Lua,
	core: &mlua::Table,
	registries: &ContentRegistriesHandle,
) -> ScriptResult<()> {
	// register_craft({output=item, recipe=...})
	{
		let registries = registries.clone();
		core.set(
			"register_craft",
			lua.create_function(move |lua, def_table: mlua::Table| {
				let def = read_craft(lua, &def_table)?;
				registries.borrow_mut().register_craft(def);
				Ok(())
			})?,
		)?;
	}

	// clear_craft({[output=item], [recipe=...]})
	{
		let registries = registries.clone();
		core.set(
			"clear_craft",
			lua.create_function(move |lua, spec_table: mlua::Table| -> mlua::Result<bool> {
				let spec = read_clear_craft(lua, &spec_table)?;
				let mut registries = registries.borrow_mut();
				let Some(server) = registries.as_any_mut().downcast_mut::<ServerRegistries>() else {
					return Err(mlua::Error::external(crate::ScriptError::new(
						"clear_craft requires the ServerRegistries implementation",
					)));
				};
				match spec {
					ClearCraftSpec::ByOutput(output) => {
						let c_output = CraftOutput::new(&output, 0.0);
						// upstream: warningstream "No craft recipe known for
						// output '...'" when nothing matched
						Ok(server.craftdef.clear_crafts_by_output(&c_output))
					}
					ClearCraftSpec::ByInput { method, width, items } => {
						let input = craft_input_for(method, width, &items, &server.itemdef);
						Ok(server.craftdef.clear_crafts_by_input(&input, &server.itemdef))
					}
				}
			})?,
		)?;
	}

	Ok(())
}

/// Craft resolution helper over the real craftdef engine: mirrors
/// `CCraftDefManager::getCraftResult` at the script layer. `items` are
/// itemstrings in grid order. Returns `(output itemstring, time)` where time
/// is the cooktime/burntime for cooking/fuel recipes and 0 for normal ones.
pub fn get_craft_result(
	registries: &ServerRegistries,
	method: CraftMethod,
	width: u32,
	items: &[String],
) -> Option<(String, f32)> {
	let input: CraftInput = craft_input_for(method, width, items, &registries.itemdef);
	let mut output = CraftOutput::default();
	let mut replacements = Vec::new();
	if !registries.craftdef.get_craft_result(
		&mut input.clone(),
		&mut output,
		&mut replacements,
		false,
		&registries.itemdef,
	) {
		return None;
	}
	let time = registries
		.craftdef
		.get_craft_recipes(&output, &registries.itemdef, 0)
		.into_iter()
		.find_map(|def| match def {
			CraftDefinition::Cooking(c) if method == CraftMethod::Cooking => Some(c.cooktime),
			CraftDefinition::Fuel(f) if method == CraftMethod::Fuel => Some(f.burntime),
			_ => None,
		})
		.unwrap_or(0.0);
	Some((output.item.clone(), time))
}
