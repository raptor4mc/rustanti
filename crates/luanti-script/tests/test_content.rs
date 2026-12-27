// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors
//
//! Integration tests for the content-conversion Lua surface
//! (`c_content.cpp` + `l_item.cpp`/`l_craft.cpp` item side): boot upstream
//! builtin, register nodes/items/crafts from Lua, and assert the contents of
//! the real `luanti-map` registries, craft resolution through the real
//! craftdef engine, and upstream error messages.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use luanti_map::craftdef::CraftMethod;
use luanti_map::itemdef::{ItemDefManagerLike, ItemType};
use luanti_map::nodedef::{ContentParamType, LiquidType, NodeBoxType, NodeDrawType};
use luanti_script::builtin_boot::{boot_builtin, BuiltinMode};
use luanti_script::cpp_api::c_content;
use luanti_script::cpp_api::l_craft;
use luanti_script::cpp_api::l_item::{ContentRegistries, ServerRegistries};
use luanti_script::cpp_api::s_base::ScriptApiBase;
use luanti_script::ScriptResult;

const BUILTIN_DIR: &str = "/root/oc/luanti-master/builtin";

fn booted() -> (
	ScriptApiBase,
	std::rc::Rc<std::cell::RefCell<ServerRegistries>>,
) {
	let server: std::rc::Rc<std::cell::RefCell<ServerRegistries>> =
		std::rc::Rc::new(std::cell::RefCell::new(ServerRegistries::default()));
	let base =
		ScriptApiBase::new_with_registries(BUILTIN_DIR, "/tmp/world", server.clone()).unwrap();
	boot_builtin(&base, BUILTIN_DIR, BuiltinMode::Game).unwrap();
	(base, server)
}

fn as_item_definition(
	lua: &mlua::Lua,
	table: &mlua::Table,
) -> luanti_map::itemdef::ItemDefinition {
	let (def, _warnings) =
		luanti_script::cpp_api::l_item::read_item_definition_from_lua(lua, table).unwrap();
	def
}

// ---------------------------------------------------------------------------
// Builtin boot registers the four builtin items through the real managers
// ---------------------------------------------------------------------------

#[test]
fn test_boot_registers_builtin_items_and_nodes() {
	let (base, server) = booted();
	let r = server.borrow_mut();

	// Item definitions: hand "", unknown, air, ignore.
	let hand = r.itemdef.get("");
	assert_eq!(hand.type_, ItemType::None);
	assert!(hand.tool_capabilities.is_some(), "hand must have ToolCapabilities");

	assert!(r.itemdef.is_known("air"));
	assert!(r.itemdef.is_known("ignore"));
	assert!(r.itemdef.is_known("unknown"));
	assert_eq!(r.itemdef.get("air").type_, ItemType::Node);

	// Node definitions: air/ignore/unknown pre-defined, ids preserved
	// (CONTENT_UNKNOWN=125, CONTENT_AIR=126, CONTENT_IGNORE=127).
	assert_eq!(r.nodedef.get_id("air"), Some(126));
	assert_eq!(r.nodedef.get_id("ignore"), Some(127));
	assert_eq!(r.nodedef.get_id("unknown"), Some(125));

	let air = r.nodedef.get_name("air");
	assert_eq!(air.drawtype, NodeDrawType::Airlike);
	assert_eq!(air.param_type, ContentParamType::Light);
	assert!(air.light_propagates);
	assert!(air.sunlight_propagates);
	assert!(!air.walkable);
	assert!(air.buildable_to);
	assert!(air.floodable);

	let ignore = r.nodedef.get_name("ignore");
	assert_eq!(ignore.drawtype, NodeDrawType::Airlike);
	assert!(!ignore.diggable);
}

// ---------------------------------------------------------------------------
// register_node from Lua: full conversion into ContentFeatures
// ---------------------------------------------------------------------------

#[test]
fn test_register_node_from_lua_converts_content_features() {
	let (base, server) = booted();
	base.set_origin_direct("testmod");
	base.lua()
		.load(
			r#"
			core.register_node("testmod:glowstone", {
				description = "Glowing Stone",
				tiles = {"glowstone.png"},
				groups = {cracky = 3, glowing = 1},
				paramtype = "light",
				paramtype2 = "facedir",
				light_source = 20,   -- above LIGHT_MAX, must be clamped
				walkable = false,
				sunlight_propagates = true,
				is_ground_content = true,
				drawtype = "nodebox",
				node_box = {type = "fixed", fixed = {-0.5, -0.5, -0.5, 0.5, 0.5, 0.5}},
				liquidtype = "none",
				sounds = {footstep = "stone", dig = {name = "dig_stone", gain = 0.5}},
			})
			"#,
		)
		.exec()
		.unwrap();

	let r = server.borrow_mut();
	let id = r.nodedef.get_id("testmod:glowstone").expect("node registered");
	assert!(id < 127); // regular ids come from the free range
	let f = r.nodedef.get_name("testmod:glowstone");
	assert_eq!(f.drawtype, NodeDrawType::Nodebox);
	assert_eq!(f.param_type, ContentParamType::Light);
	assert_eq!(f.param_type_2, luanti_map::nodedef::ContentParamType2::Facedir);
	// upstream quirk: light_source > LIGHT_MAX (14) is clamped
	assert_eq!(f.light_source, luanti_map::light::LIGHT_MAX);
	assert!(!f.walkable);
	assert!(f.sunlight_propagates);
	assert!(f.is_ground_content);
	assert_eq!(f.liquid_type, LiquidType::None);
	assert_eq!(f.groups.get("cracky"), Some(&3));
	assert_eq!(f.groups.get("glowing"), Some(&1));
	// tiles: single string fills all six
	assert_eq!(f.tiledef[0].name, "glowstone.png");
	assert_eq!(f.tiledef[5].name, "glowstone.png");
	// sounds
	assert_eq!(f.sound_footstep.name, "stone");
	assert_eq!(f.sound_dig.name, "dig_stone");
	assert!((f.sound_dig.gain - 0.5).abs() < 1e-6);
	// node box: scaled by BS (10)
	assert_eq!(f.node_box.type_, NodeBoxType::Fixed);
	let b = &f.node_box.fixed[0];
	assert_eq!(b.min_edge.x, -5.0);
	assert_eq!(b.max_edge.y, 5.0);

	// The matching item definition was registered too.
	let item = r.itemdef.get("testmod:glowstone");
	assert_eq!(item.type_, ItemType::Node);
	// stack_max quirk: nodes default to the Lua-side `default_stack_max`
	// (99), NOT 1 — only tools get stack_max 1 (builtin preprocess_tool).
	assert_eq!(item.stack_max, 99);
	// node_placement_prediction defaults to the node name for nodes
	assert_eq!(item.node_placement_prediction, "testmod:glowstone");

	// group index in the node manager
	assert!(r.nodedef.get_ids("group:cracky", &mut Vec::new()));
}

#[test]
fn test_register_node_defaults_walkable_and_flags() {
	let (base, server) = booted();
	base.set_origin_direct("testmod");
	base.lua()
		.load(r#"core.register_node("testmod:plain", { description = "Plain" })"#)
		.exec()
		.unwrap();
	let r = server.borrow_mut();
	let f = r.nodedef.get_name("testmod:plain");
	// upstream defaults from builtin nodedef_default (metatable __index)
	assert!(f.walkable);
	assert!(f.diggable);
	assert!(!f.climbable);
	assert!(!f.buildable_to);
	assert!(!f.floodable);
	assert_eq!(f.drawtype, NodeDrawType::Normal);
	assert_eq!(f.param_type, ContentParamType::None);
	assert!(!f.light_propagates);
	assert!(f.is_ground_content);
	assert_eq!(f.visual_scale, 1.0);
}

// ---------------------------------------------------------------------------
// register_item (craftitem / tool) from Lua
// ---------------------------------------------------------------------------

#[test]
fn test_register_craftitem_and_tool_from_lua() {
	let (base, server) = booted();
	base.set_origin_direct("testmod");
	base.lua()
		.load(
			r#"
			core.register_craftitem("testmod:stick", {
				description = "Stick",
				inventory_image = "stick.png",
				wield_image = "stick.png^[transformR90",
				wield_scale = {x = 2, y = 2, z = 1},
				stack_max = 50,
				groups = {flammable = 2},
				range = 3.5,
				liquids_pointable = true,
				sound = {punch_use = {name = "punch", gain = 0.7}},
			})
			core.register_tool("testmod:pick", {
				description = "Test Pick",
				inventory_image = "pick.png",
				tool_capabilities = {
					full_punch_interval = 1.2,
					max_drop_level = 2,
					groupcaps = {
						cracky = {times = {[1] = 2.0, [2] = 1.0, [3] = 0.5}, uses = 30, maxlevel = 2},
					},
					damage_groups = {fleshy = 4},
				},
			})
			"#,
		)
		.exec()
		.unwrap();

	let r = server.borrow_mut();
	let stick = r.itemdef.get("testmod:stick");
	assert_eq!(stick.type_, ItemType::Craft);
	assert_eq!(stick.description, "Stick");
	assert_eq!(stick.inventory_image.name, "stick.png");
	assert_eq!(stick.wield_image.name, "stick.png^[transformR90");
	assert_eq!(stick.wield_scale.x, 2.0);
	assert_eq!(stick.wield_scale.z, 1.0);
	assert_eq!(stick.stack_max, 50);
	assert_eq!(stick.groups.get("flammable"), Some(&2));
	assert_eq!(stick.range, 3.5);
	assert!(stick.liquids_pointable);
	assert_eq!(stick.sound_use.name, "punch");
	assert!((stick.sound_use.gain - 0.7).abs() < 1e-6);
	assert!(stick.node_placement_prediction.is_empty());

	let pick = r.itemdef.get("testmod:pick");
	assert_eq!(pick.type_, ItemType::Tool);
	// stack_max quirk: tools are forced to 1 by builtin preprocess_tool
	assert_eq!(pick.stack_max, 1);
	let tc = pick.tool_capabilities.as_ref().expect("tool_capabilities");
	assert!((tc.full_punch_interval - 1.2).abs() < 1e-6);
	assert_eq!(tc.max_drop_level, 2);
	let cap = tc.groupcaps.get("cracky").expect("cracky groupcap");
	assert_eq!(cap.maxlevel, 2);
	assert_eq!(cap.uses, 30);
	assert_eq!(cap.get_time(2), Some(1.0));
	assert_eq!(tc.damage_groups.get("fleshy"), Some(&4));
}

// ---------------------------------------------------------------------------
// register_craft from Lua + resolution through the real craftdef engine
// ---------------------------------------------------------------------------

#[test]
fn test_register_craft_and_resolution() {
	let (base, server) = booted();
	base.set_origin_direct("testmod");
	base.lua()
		.load(
			r#"
			core.register_craftitem("testmod:wood", { description = "Wood" })
			core.register_craftitem("testmod:stick", { description = "Stick" })
			core.register_craftitem("testmod:ore", { description = "Ore" })
			core.register_craftitem("testmod:ingot", { description = "Ingot" })
			core.register_craft({
				output = "testmod:stick 4",
				recipe = {
					{"testmod:wood"},
					{"testmod:wood"},
				},
			})
			core.register_craft({
				type = "shapeless",
				output = "testmod:wood",
				recipe = {"testmod:stick", "testmod:stick"},
				replacements = {{"testmod:stick", "testmod:wood"}},
			})
			core.register_craft({
				type = "cooking",
				output = "testmod:ingot",
				recipe = "testmod:ore",
			})
			core.register_craft({
				type = "fuel",
				recipe = "testmod:wood",
				burntime = 7.5,
			})
			core.register_craft({
				type = "toolrepair",
				additional_wear = -0.25,
			})
			"#,
		)
		.exec()
		.unwrap();

	let r = server.borrow_mut();

	// Recipes are visible through the output index.
	assert_eq!(r.craftdef.get_craft_recipes(
		&luanti_map::craftdef::CraftOutput::new("testmod:stick", 0.0),
		&r.itemdef,
		0,
	).len(), 1);

	// Shaped resolution through the real engine.
	let (out, time) = l_craft::get_craft_result(
		&r,
		CraftMethod::Normal,
		1,
		&["testmod:wood".to_string(), "testmod:wood".to_string()],
	)
	.expect("shaped craft resolves");
	assert_eq!(out, "testmod:stick 4");
	assert_eq!(time, 0.0);

	// A different-shaped input must NOT resolve to the shaped recipe.
	assert!(l_craft::get_craft_result(
		&r,
		CraftMethod::Normal,
		1,
		&["testmod:wood".to_string(), "".to_string()],
	)
	.is_none());

	// Shapeless resolution.
	let (out, _) = l_craft::get_craft_result(
		&r,
		CraftMethod::Normal,
		0,
		&["testmod:stick".to_string(), "testmod:stick".to_string()],
	)
	.expect("shapeless craft resolves");
	assert_eq!(out, "testmod:wood");

	// Cooking: default cooktime is 3.0.
	let (out, cooktime) = l_craft::get_craft_result(
		&r,
		CraftMethod::Cooking,
		1,
		&["testmod:ore".to_string()],
	)
	.expect("cooking craft resolves");
	assert_eq!(out, "testmod:ingot");
	assert!((cooktime - 3.0).abs() < 1e-6);

	// Fuel: upstream quirk — the result item is empty; only burntime is set.
	let (out, burntime) = l_craft::get_craft_result(
		&r,
		CraftMethod::Fuel,
		1,
		&["testmod:wood".to_string()],
	)
	.expect("fuel craft resolves");
	assert_eq!(out, "");
	assert!((burntime - 7.5).abs() < 1e-6);
}

// ---------------------------------------------------------------------------
// register_alias / force
// ---------------------------------------------------------------------------

#[test]
fn test_register_alias_and_force() {
	let (base, server) = booted();
	base.set_origin_direct("testmod");
	base.lua()
		.load(
			r#"
			core.register_craftitem("testmod:target", { description = "Target" })
			core.register_alias("testmod:old", "testmod:target")
			core.register_alias_force("testmod:target", "testmod:wood")
			"#,
		)
		.exec()
		.unwrap();

	let r = server.borrow_mut();
	assert_eq!(r.itemdef.get_alias("testmod:old"), "testmod:target");
	// force over an existing item removes the item and registers the alias
	assert_eq!(r.itemdef.get_alias("testmod:target"), "testmod:wood");
	assert!(!r.itemdef.is_known("testmod:target"));
}

// ---------------------------------------------------------------------------
// override_item re-registers through register_item_raw
// ---------------------------------------------------------------------------

#[test]
fn test_override_item_reconverts_definition() {
	let (base, server) = booted();
	base.set_origin_direct("testmod");
	base.lua()
		.load(
			r#"
			core.register_craftitem("testmod:stick", {
				description = "Stick",
				stack_max = 50,
			})
			core.override_item("testmod:stick", {
				description = "Better Stick",
				stack_max = 10,
			}, {"inventory_image"})
			"#,
		)
		.exec()
		.unwrap();
	let r = server.borrow_mut();
	let stick = r.itemdef.get("testmod:stick");
	assert_eq!(stick.description, "Better Stick");
	assert_eq!(stick.stack_max, 10);
}

// ---------------------------------------------------------------------------
// Error messages for invalid registrations (exact upstream strings)
// ---------------------------------------------------------------------------

fn lua_error_contains(base: &ScriptApiBase, code: &str, needle: &str) {
	let err = base.lua().load(code).exec().unwrap_err();
	let msg = luanti_script::common::c_internal::lua_error_to_string(err);
	assert!(msg.contains(needle), "expected '{needle}' in: {msg}");
}

#[test]
fn test_craft_error_messages_match_upstream() {
	let (base, server) = booted();
	base.set_origin_direct("testmod");
	base.lua()
		.load(r#"core.register_craftitem("testmod:wood", { description = "Wood" })"#)
		.exec()
		.unwrap();

	lua_error_contains(
		&base,
		r#"core.register_craft({ type = "shaped", recipe = {{"testmod:wood"}} })"#,
		"Crafting definition is missing an output",
	);
	lua_error_contains(
		&base,
		r#"core.register_craft({ type = "shaped", output = "x" })"#,
		"Crafting definition is missing a recipe (output=\"x\")",
	);
	lua_error_contains(
		&base,
		// ragged rows -> invalid
		r#"core.register_craft({ type = "shaped", output = "x",
			recipe = {{"testmod:wood"}, {"testmod:wood", "testmod:wood"}} })"#,
		"Invalid crafting recipe (output=\"x\")",
	);
	lua_error_contains(
		&base,
		r#"core.register_craft({ type = "shapeless", recipe = {"testmod:wood"} })"#,
		"Crafting definition (shapeless) is missing an output",
	);
	lua_error_contains(
		&base,
		r#"core.register_craft({ type = "cooking", output = "x" })"#,
		"Crafting definition (cooking) is missing a recipe (output=\"x\")",
	);
	lua_error_contains(
		&base,
		r#"core.register_craft({ type = "fuel" })"#,
		"Crafting definition (fuel) is missing a recipe",
	);
	lua_error_contains(
		&base,
		r#"core.register_craft({ type = "bogus", output = "x" })"#,
		"Unknown crafting definition type: \"bogus\"",
	);
	lua_error_contains(
		&base,
		// replacements entries must be 2-element string arrays
		r#"core.register_craft({ type = "shaped", output = "x",
			recipe = {{"testmod:wood"}}, replacements = {{"only_one"}} })"#,
		"Invalid replacements (output=\"x\")",
	);
}

#[test]
fn test_clear_craft() {
	let (base, server) = booted();
	base.set_origin_direct("testmod");
	base.lua()
		.load(
			r#"
			core.register_craftitem("testmod:wood", { description = "Wood" })
			core.register_craft({ output = "testmod:stick",
				recipe = {{"testmod:wood", "testmod:wood"}} })
			"#,
		)
		.exec()
		.unwrap();
	// clear by output
	let ok: bool = base
		.lua()
		.load(r#"return core.clear_craft({ output = "testmod:stick" })"#)
		.eval()
		.unwrap();
	assert!(ok);
	// clearing again reports false (upstream warns "No craft recipe known for
	// output '...'")
	let ok: bool = base
		.lua()
		.load(r#"return core.clear_craft({ output = "testmod:stick" })"#)
		.eval()
		.unwrap();
	assert!(!ok);
}

// ---------------------------------------------------------------------------
// get_content_id / get_name_from_content_id roundtrip
// ---------------------------------------------------------------------------

#[test]
fn test_content_id_roundtrip() {
	let (base, server) = booted();
	base.set_origin_direct("testmod");
	base.lua()
		.load(r#"core.register_node("testmod:stone", { description = "Stone" })"#)
		.exec()
		.unwrap();
	let id: i64 = base
		.lua()
		.load(r#"return core.get_content_id("testmod:stone")"#)
		.eval()
		.unwrap();
	let name: String = base
		.lua()
		.load(&format!("return core.get_name_from_content_id({id})"))
		.eval()
		.unwrap();
	assert_eq!(name, "testmod:stone");
	// alias handling at mod-load time
	base.lua()
		.load(r#"core.register_alias("testmod:st", "testmod:stone")"#)
		.exec()
		.unwrap();
	let id2: i64 = base
		.lua()
		.load(r#"return core.get_content_id("testmod:st")"#)
		.eval()
		.unwrap();
	assert_eq!(id2, id);
	let err = base
		.lua()
		.load(r#"return core.get_content_id("testmod:missing")"#)
		.exec()
		.unwrap_err();
	let msg = luanti_script::common::c_internal::lua_error_to_string(err);
	assert!(msg.contains("Unknown node: testmod:missing"), "{msg}");
}

// ---------------------------------------------------------------------------
// unregister_item
// ---------------------------------------------------------------------------

#[test]
fn test_unregister_item() {
	let (base, server) = booted();
	base.set_origin_direct("testmod");
	base.lua()
		.load(
			r#"
			core.register_node("testmod:block", { description = "Block" })
			core.unregister_item("testmod:block")
			"#,
		)
		.exec()
		.unwrap();
	let r = server.borrow_mut();
	assert!(!r.itemdef.is_known("testmod:block"));
	assert!(r.nodedef.get_id("testmod:block").is_none());
}

// ---------------------------------------------------------------------------
// c_content unit-level checks (stack_max quirk + rangelim)
// ---------------------------------------------------------------------------

#[test]
fn test_stack_max_rangelim_and_hand_toolcaps() {
	let (base, server) = booted();
	let lua = base.lua();
	let t: mlua::Table = lua.load(r#"return { stack_max = 0 }"#).eval().unwrap();
	let def = as_item_definition(lua, &t);
	assert_eq!(def.stack_max, 1, "rangelim clamps to 1");

	let t: mlua::Table = lua.load(r#"return { stack_max = 70000 }"#).eval().unwrap();
	let def = as_item_definition(lua, &t);
	assert_eq!(def.stack_max, u16::MAX as u16, "rangelim clamps to 65535");

	// hand ("" name) always gains ToolCapabilities
	let t: mlua::Table = lua.load(r#"return { name = "" }"#).eval().unwrap();
	let def = as_item_definition(lua, &t);
	assert!(def.tool_capabilities.is_some());

	// unknown type string warns but does not error
	let t: mlua::Table = lua.load(r#"return { type = "nonsense" }"#).eval().unwrap();
	let (def, warnings) =
		luanti_script::cpp_api::l_item::read_item_definition_from_lua(lua, &t).unwrap();
	assert_eq!(def.type_, ItemType::None);
	assert!(warnings.iter().any(|w| w.contains("has unknown type")));
}

// ---------------------------------------------------------------------------
// Trait hooks: a recording ContentRegistries sees every boot registration
// ---------------------------------------------------------------------------

#[derive(Default)]
struct RecordingRegistries {
	items: Vec<String>,
	nodes: Vec<String>,
	aliases: Vec<(String, String)>,
	crafts: Vec<String>,
}

impl ContentRegistries for RecordingRegistries {
	fn register_item(&mut self, def: &luanti_map::itemdef::ItemDefinition) {
		self.items.push(def.name.clone());
	}
	fn register_node(
		&mut self,
		features: &luanti_map::nodedef::ContentFeatures,
	) -> ScriptResult<luanti_map::mapnode::ContentT> {
		self.nodes.push(features.name.clone());
		Ok(0)
	}
	fn unregister_item(&mut self, name: &str) {
		self.items.retain(|n| n != name);
	}
	fn register_alias(&mut self, name: &str, convert_to: &str) {
		self.aliases.push((name.to_string(), convert_to.to_string()));
	}
	fn register_craft(&mut self, def: luanti_map::craftdef::CraftDefinition) {
		self.crafts.push(def.get_name().to_string());
	}
	fn as_any(&self) -> &dyn std::any::Any {
		self
	}
	fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
		self
	}
}

#[test]
fn test_trait_hooks_record_boot_registrations() {
	let registries_handle: luanti_script::cpp_api::l_item::ContentRegistriesHandle =
		std::rc::Rc::new(std::cell::RefCell::new(RecordingRegistries::default()));
	let base = ScriptApiBase::new_with_registries(BUILTIN_DIR, "/tmp/world", registries_handle)
		.unwrap();
	boot_builtin(&base, BUILTIN_DIR, BuiltinMode::Game).unwrap();

	let handle = base.content_registries();
	let rec = handle.borrow();
	// Builtin registers ":unknown", ":air", ":ignore" and the hand (":").
	assert!(rec
		.as_any()
		.downcast_ref::<RecordingRegistries>()
		.unwrap()
		.items
		.contains(&"air".to_string()));
}

// Silence unused import when c_content is only used in some tests.
#[test]
fn test_craft_read_helpers_are_public_surface() {
	let (base, server) = booted();
	let lua = base.lua();
	let v: mlua::Value = lua
		.load(r#"return {{{"a", "b"}}, }"#)
		.eval()
		.unwrap();
	// invalid shaped (rows are tables of tables) -> None
	let res = c_content::read_craft_recipe_shaped(lua, &v).unwrap();
	assert!(res.is_none());
}
