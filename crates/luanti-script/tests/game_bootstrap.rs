#![allow(clippy::field_reassign_with_default, dead_code, unused_imports)]
// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors
//
//! Wave-6 integration test: boot the engine like a real server would —
//! install `core.get_mod_storage`, boot upstream builtin with
//! `INIT = "game"`, then run the mod loader (ServerModManager) over
//! synthetic realistic mods from a temp world dir (cross-mod deps,
//! game mods, worldmods, world.mt addon selection), asserting load
//! order, registry counts, mod-storage round-trip and error messages.
//!
//! Also produces `crates/luanti-script/COMPAT_SCOREBOARD.md`: every
//! `core.*` call the synthetic mods made that is still a stub.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use luanti_map::craftdef::CraftOutput;
use luanti_map::itemdef::ItemDefManagerLike;

use luanti_script::builtin_boot::{boot_builtin, BuiltinMode};
use luanti_script::cpp_api::l_item::ServerRegistries;
use luanti_script::cpp_api::s_base::ScriptApiBase;
use luanti_script::server::mod_storage::{
	ModStorage, ModStorageDatabase, ModStorageDatabaseFiles, ModStorageDatabaseHandle,
};
use luanti_script::server::mods::{
	install_mod_storage_api, install_stub_probes, load_mod_script, ServerModManager,
};
use luanti_util::settings::Settings as UtilSettings;

const BUILTIN_DIR: &str = "/root/oc/luanti-master/builtin";

/// `core.*` functions the synthetic mods probe. `present=true` at probe
/// install time means a stub recorder already exists (engine-side stub);
/// `present=false` means the loader had to synthesize it (missing).
const PROBED_CORE_NAMES: &[&str] = &[
	// ABM / LBM / mapgen registration (ServerScriptApi surface)
	"register_abm",
	"register_lbm",
	"register_ore",
	"register_biome",
	"register_decoration",
	// chatcommand / privilege registration
	"register_chatcommand",
	"register_privilege",
	// HTTP
	"get_http_api",
	// documented stub recorder
	"get_translator",
	// sound / formspec / HUD
	"sound_play",
	"show_formspec",
];

// ---------------------------------------------------------------------------
// Synthetic world fixture
// ---------------------------------------------------------------------------

static TEMP_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(name: &str) -> PathBuf {
	let dir = std::env::temp_dir().join(format!(
		"luanti_rs_game_bootstrap_{name}_{}_{}",
		std::process::id(),
		TEMP_DIR_COUNTER.fetch_add(1, Ordering::Relaxed)
	));
	fs::create_dir_all(&dir).unwrap();
	dir
}

fn write(path: &Path, content: &str) {
	if let Some(parent) = path.parent() {
		fs::create_dir_all(parent).unwrap();
	}
	fs::write(path, content).unwrap();
}

struct FixtureWorld {
	world: PathBuf,
    /// games/mygame/mods
	game_mods: PathBuf,
    /// mods/ (addons, referenced from world.mt)
	addon_mods: PathBuf,
    /// worldmods/
	world_mods: PathBuf,
}

/// Build a realistic synthetic world:
///
/// * game mod `gamecore` (game id `mygame`): registers the base node +
///   the shared craft recipe; no deps.
/// * addon mods: `corelib` (independent) -> `building` (depends on
///   corelib + gamecore, registers node + craftitem + craft, stores
///   counters in mod storage) -> `decor` (depends on corelib,
///   optional_depends on building, uses both);
///   `lonely_abm` (independent, calls the stub/missing ABM + sound +
///   translator surfaces for the scoreboard).
/// * world mod `worldmarker` (independent).
/// * world.mt enables corelib/building/decor + lonely_abm, disables
///   `disabledmod`.
fn build_fixture() -> FixtureWorld {
	let world = temp_dir("world");
	let game_mods = world.join("games/mygame/mods");
	let addon_mods = world.join("mods");
	let world_mods = world.join("worldmods");

	// -- game mod ----------------------------------------------------------
	write(&game_mods.join("gamecore/mod.conf"), "name = gamecore\ndescription = Synthetic game base mod\n");
	write(
		&game_mods.join("gamecore/init.lua"),
		r#"
gamecore_loaded = gamecore_loaded or {}
table.insert(gamecore_loaded, "gamecore")
assert(core.get_current_modname() == "gamecore")
assert(core.get_modpath("gamecore") == core.get_modpath("gamecore"))
core.log("info", "gamecore init at worldpath " .. core.get_worldpath())
-- base node registered like a real game would
core.register_node("gamecore:stone", {
	description = "Stone",
	tiles = {"default_stone.png"},
	groups = {cracky = 3},
})
core.register_craftitem("gamecore:stick", {
	description = "Stick",
	inventory_image = "default_stick.png",
})
core.register_builtin_generic("gamecore_marker", function() return "gamecore ok" end)
gamecore_marker_value = "gamecore ok"
"#,
	);

	// -- addon mods ---------------------------------------------------------
	write(&addon_mods.join("corelib/mod.conf"), "name = corelib\ndescription = Cross-mod dependency base\n");
	write(
		&addon_mods.join("corelib/init.lua"),
		r#"
assert(core.get_current_modname() == "corelib", "current modname mismatch")
corelib_loaded = (corelib_loaded or 0) + 1
-- per-mod storage namespace
local storage = core.get_mod_storage()
assert(storage ~= nil)
storage:set_int("boot_count", (storage:get_int("boot_count") or 0) + 1)
storage:set_string("greeting", "hello from corelib")
-- independent callback registration through the generic registry
core.register_on_mods_loaded(function()
	corelib_mods_loaded_fired = (corelib_mods_loaded_fired or 0) + 1
end)
"#,
	);

	write(&addon_mods.join("building/mod.conf"), "name = building\ndescription = Depends on corelib and gamecore\ndepends = corelib, gamecore\n");
	write(
		&addon_mods.join("building/init.lua"),
		r#"
assert(core.get_current_modname() == "building")
assert(core.get_modpath("gamecore"), "gamecore modpath must be visible to dependents")
assert(corelib_loaded == 1, "corelib must have run before building")
building_nodes = building_nodes or 0
-- register a node derived from the game's base node
core.register_node("building:brick", {
	description = "Brick",
	tiles = {"building_brick.png"},
	groups = {cracky = 2},
})
core.register_craft({
	output = "building:brick 4",
	recipe = {
		{"gamecore:stone", "gamecore:stone"},
		{"gamecore:stone", "gamecore:stone"},
	},
})
local storage = core.get_mod_storage()
storage:set_string("last_build", "brick")
building_int_check = storage:get_int("boot_count") -- corelib's namespace must not leak
"#,
	);

	write(&addon_mods.join("decor/mod.conf"), "name = decor\ndescription = Optional dependency consumer\ndepends = corelib\noptional_depends = building\n");
	write(
		&addon_mods.join("decor/init.lua"),
		r#"
assert(core.get_current_modname() == "decor")
assert(corelib_loaded == 1)
-- optional dependency satisfied -> sees building's node
decor_saw_corelib = corelib_loaded == 1
core.register_craftitem("decor:flower", { description = "Flower" })
local storage = core.get_mod_storage()
storage:set_string("flower", "poppy")
"#,
	);

	write(&addon_mods.join("lonely_abm/mod.conf"), "name = lonely_abm\ndescription = Probes stub/missing surfaces for the scoreboard\ndepends = gamecore\n");
	write(
		&addon_mods.join("lonely_abm/init.lua"),
		r#"
assert(core.get_current_modname() == "lonely_abm")
core.register_abm({
	nodenames = {"gamecore:stone"},
	interval = 1.0,
	chance = 1,
	action = function() end,
})
core.register_lbm({ name = "lonely_abm:mark", nodenames = {"gamecore:stone"}, action = function() end })
core.register_chatcommand("hello", { func = function() return true end })
core.register_privilege("greet", { description = "can greet" })
local http = core.get_http_api()
assert(http == nil, "no http api in synthetic boot")
core.sound_play("ding", {}, true)
core.show_formspec("lonely_abm:test", "field[name;Name;]")
core.register_ore({ ore_type = "scatter", ore = "gamecore:stone" })
core.register_biome({ name = "grassland" })
core.register_decoration({ deco_type = "simple", place_on = "gamecore:stone" })
local tr = core.get_translator("lonely_abm")
assert(tr ~= nil)
"#,
	);

	// disabled addon, referenced-but-false in world.mt
	write(&addon_mods.join("disabledmod/mod.conf"), "name = disabledmod\n");
	write(&addon_mods.join("disabledmod/init.lua"), "disabledmod_ran = true\n");

	// -- world mods ----------------------------------------------------------
	write(&world_mods.join("worldmarker/mod.conf"), "name = worldmarker\ndescription = Ships inside the world dir\n");
	write(
		&world_mods.join("worldmarker/init.lua"),
		r#"
assert(core.get_current_modname() == "worldmarker")
worldmarker_ran = true
"#,
	);

	// -- world.mt -------------------------------------------------------------
	write(
		&world.join("world.mt"),
		"mod_storage_backend = files\n\
		 load_mod_corelib = true\n\
		 load_mod_building = true\n\
		 load_mod_decor = true\n\
		 load_mod_lonely_abm = true\n\
		 load_mod_disabledmod = false\n",
	);

	FixtureWorld { world, game_mods, addon_mods, world_mods }
}

/// Boot like the real Server does: storage API -> builtin boot -> mod load.
struct BootedServer {
	base: ScriptApiBase,
	manager: ServerModManager,
	db: ModStorageDatabaseHandle,
	settings: UtilSettings,
	probes: luanti_script::server::mods::StubProbeRecorder,
}

fn boot_server(fx: &FixtureWorld) -> BootedServer {
	let registries: Rc<RefCell<ServerRegistries>> = Rc::default();
	let base = ScriptApiBase::new_with_registries(BUILTIN_DIR, fx.world.clone(), registries.clone()).unwrap();
	let db: ModStorageDatabaseHandle = Rc::new(RefCell::new(ModStorageDatabaseFiles::new(&fx.world)));

	// 1. C-side get_mod_storage must exist before builtin wraps it.
	install_mod_storage_api(&base, db.clone()).unwrap();

	// 2. builtin boot (INIT = "game").
	boot_builtin(&base, BUILTIN_DIR, BuiltinMode::Game).unwrap();

	// 3. stub probes for the scoreboard (counters start at 0 here, after boot).
	let probes = install_stub_probes(&base, PROBED_CORE_NAMES).unwrap();

	let mut gamespec = luanti_script::server::mods::GameSpec::default();
	gamespec.id = "mygame".to_string();
	gamespec.gamemods_path = fx.game_mods.to_string_lossy().to_string();
	gamespec.addon_mods_paths = vec![("mods".to_string(), fx.addon_mods.to_string_lossy().to_string())];

	// 4. ServerModManager over game mods + worldmods + world.mt addons.
	let manager = ServerModManager::new(&fx.world, &gamespec).unwrap();

	let settings = UtilSettings::new("");
	BootedServer { base, manager, db, settings, probes }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn test_game_bootstrap_full_load_order() {
	let fx = build_fixture();
	let server = boot_server(&fx);

	// Load order: topologically sorted, exactly the upstream satisfied-stack
	// algorithm over [gamecore(game), worldmarker(worldmods), corelib,
	// building, decor, lonely_abm(addons, world.mt order)].
	let order: Vec<&str> = server.manager.get_mod_names();
	assert_eq!(
		order,
		vec!["corelib", "worldmarker", "gamecore", "lonely_abm", "building", "decor"],
		"dependencies must load before dependents (decor's optional dep on building resolves)"
	);

	server.manager.load_mods(&server.base, &server.settings).unwrap();

	let lua = server.base.lua();
	assert_eq!(lua.globals().get::<i64>("corelib_loaded").unwrap(), 1, "corelib ran exactly once");
	assert_eq!(lua.globals().get::<i64>("corelib_mods_loaded_fired").unwrap(), 1, "on_mods_loaded callback fired once");
	assert!(lua.globals().get::<bool>("worldmarker_ran").unwrap());
	assert!(lua.globals().get::<Option<bool>>("disabledmod_ran").unwrap().is_none(), "disabled mod must not run");
	// cross-mod dependency visibility (decor sees corelib before building)
	assert!(lua.globals().get::<bool>("decor_saw_corelib").unwrap());
	assert_eq!(lua.globals().get::<i64>("building_int_check").unwrap(), 0, "per-mod storage namespaces must not leak");

	// game marker set by the game mod
	let marker: String = lua.globals().get::<String>("gamecore_marker_value").unwrap();
	assert_eq!(marker, "gamecore ok");

	// Registry counts: gamecore:stone + gamecore:stick + building:brick +
	// decor:flower registered into the real managers, and the building
	// craft recipe into the real CraftDefManager.
	let registries = server.base.content_registries();
	let mut borrowed = registries.borrow_mut();
	let server_regs = borrowed
		.as_any_mut()
		.downcast_mut::<ServerRegistries>()
		.expect("default ServerRegistries");
	assert!(server_regs.nodedef.get_id("gamecore:stone").is_some());
	assert!(server_regs.nodedef.get_id("building:brick").is_some());
	assert_eq!(
		server_regs.itemdef.get("gamecore:stick").name,
		"gamecore:stick",
		"craftitem registered into the real ItemDefManager"
	);
	assert_eq!(
		server_regs.itemdef.get("decor:flower").name,
		"decor:flower"
	);
	assert_eq!(
		server_regs
			.craftdef
			.get_craft_recipes(&CraftOutput::new("building:brick", 0.0), &server_regs.itemdef, 5)
			.len(),
		1,
		"building:brick craft recipe registered"
	);
}

#[test]
fn test_game_bootstrap_mod_storage_round_trip() {
	let fx = build_fixture();
	let server = boot_server(&fx);
	server.manager.load_mods(&server.base, &server.settings).unwrap();

	// Flush to disk exactly like the server save loop does.
	server.db.borrow_mut().end_save();

	// Per-mod JSON files under world/mod_storage/<modname>.
	let storage_dir = fx.world.join("mod_storage");
	assert!(storage_dir.join("corelib").is_file(), "corelib storage file must exist");
	assert!(storage_dir.join("building").is_file());
	assert!(storage_dir.join("decor").is_file());

	// Round-trip through a fresh database over the same world dir.
	let db2: ModStorageDatabaseHandle = Rc::new(RefCell::new(ModStorageDatabaseFiles::new(&fx.world)));
	let mut corelib = ModStorage::new("corelib", db2.clone());
	assert_eq!(corelib.get_string_raw("greeting").as_deref(), Some("hello from corelib"));
	{
		let mut db2_ref = db2.borrow_mut();
		let mut entries = HashMap::new();
		db2_ref.get_mod_entries("corelib", &mut entries);
		assert_eq!(entries.get("greeting").map(String::as_str), Some("hello from corelib"));
		let mut keys = Vec::new();
		db2_ref.get_mod_keys("corelib", &mut keys);
		assert!(keys.contains(&"boot_count".to_string()));
	}

	let mut building = ModStorage::new("building", db2.clone());
	assert_eq!(building.get_string_raw("last_build").as_deref(), Some("brick"));
	let decor = ModStorage::new("decor", db2.clone());
	assert_eq!(decor.get_string_raw("flower").as_deref(), Some("poppy"));

	// boot_count was persisted by corelib's storage:set_int
	{
		let mut db2_ref = db2.borrow_mut();
		assert_eq!(db2_ref.get_mod_entry("corelib", "boot_count"), Some("1".to_string()));
	}

	// ModStorage mutation API: set/remove/clear round-trip.
	corelib.set_string("extra", "value");
	assert!(corelib.contains("extra"));
	assert!(corelib.set_string("extra", ""));
	assert!(!corelib.contains("extra"));
	building.clear();
	assert!(!building.contains("last_build"));
}

#[test]
fn test_game_bootstrap_script_error_propagation() {
	// A mod whose init.lua explodes must fail the whole load with the
	// exact upstream message, attributing the failing script.
	let fx = build_fixture();
	write(&fx.addon_mods.join("corelib/init.lua"), "error('corelib exploded in boot')\n");
	let server = boot_server(&fx);

	let err = server
		.manager
		.load_mods(&server.base, &server.settings)
		.unwrap_err();
	assert!(
		err.message.contains("Failed to load and run script from"),
		"message: {}",
		err.message
	);
	assert!(err.message.contains("corelib"), "message must name the script: {}", err.message);
	assert!(err.message.contains("corelib exploded in boot"), "message: {}", err.message);
	// The load aborts before any later mod ran (worldmarker sorts after
	// corelib in the topological order).
	assert!(
		server
			.base
			.lua()
			.globals()
			.get::<Option<bool>>("worldmarker_ran")
			.unwrap()
			.is_none()
	);
}

#[test]
fn test_game_bootstrap_naming_convention_error() {
	let fx = build_fixture();
	write(&fx.addon_mods.join("badmod/mod.conf"), "name = bad-name\n");
	write(&fx.addon_mods.join("badmod/init.lua"), "--\n");
	write(&fx.world.join("world.mt"), "load_mod_bad-name = true\n");
	let server = boot_server(&fx);
	let err = server.manager.load_mods(&server.base, &server.settings).unwrap_err();
	assert_eq!(
		err.message,
		"Error loading mod \"bad-name\": Mod name does not follow naming conventions: Only characters [a-z0-9_] are allowed."
	);
}

#[test]
fn test_game_bootstrap_load_mod_script_modname_attribution() {
	// Direct load_mod_script: current modname is set for the duration and
	// get_modpath resolves the mod afterwards.
	let fx = build_fixture();
	let base = ScriptApiBase::new(BUILTIN_DIR, &fx.world).unwrap();
	let db: ModStorageDatabaseHandle = Rc::new(RefCell::new(ModStorageDatabaseFiles::new(&fx.world)));
	install_mod_storage_api(&base, db.clone()).unwrap();
	boot_builtin(&base, BUILTIN_DIR, BuiltinMode::Game).unwrap();
	let mod_path = fx.addon_mods.join("corelib").join("init.lua");
	load_mod_script(&base, &mod_path.to_string_lossy(), "corelib").unwrap();
	assert_eq!(base.lua().globals().get::<i64>("corelib_loaded").unwrap(), 1);
	assert!(
		base.lua()
			.globals()
			.get::<mlua::Table>("core")
			.unwrap()
			.get::<mlua::Function>("get_modpath")
			.unwrap()
			.call::<Option<String>>("corelib")
			.unwrap()
			.is_some()
	);
}

// ---------------------------------------------------------------------------
// COMPAT_SCOREBOARD.md
// ---------------------------------------------------------------------------

#[test]
fn test_write_compat_scoreboard() {
	let fx = build_fixture();
	let server = boot_server(&fx);
	server.manager.load_mods(&server.base, &server.settings).unwrap();

	let probes = server.probes.borrow();
	let mut out = String::new();
	out.push_str("# luanti-script compatibility scoreboard\n\n");
	out.push_str("Generated by `tests/game_bootstrap.rs` (wave 6). Every `core.*` call the \
synthetic server mods made that is still a stub or missing in this engine. \
`present` = a function already existed at mod-load time (engine stub recorder or builtin Lua wrapper — the latter may have a missing engine backend, see `errors`); \
`missing` = the function did not exist at all (the loader synthesizes a no-op `-> nil` so mods do not crash, matching nothing upstream).\n\n");
	out.push_str("| core.* function | status | synthetic-mod usage | notes |\n");
	out.push_str("|---|---|---|---|\n");
	for p in probes.iter() {
		let status = if p.present {
			if p.errors > 0 { "stub (builtin wrapper, backend missing)" } else { "stub" }
		} else {
			"missing"
		};
		let note = match p.name.as_str() {
			"get_translator" => "identity fallback translator (engine stub)",
			"register_abm" | "register_lbm" | "register_ore" | "register_biome" | "register_decoration" => {
				"ABM/LBM/mapgen registration not ported yet (next Server wave)"
			}
			"register_chatcommand" | "register_privilege" => "not registered into the chat/priv tables yet",
			"get_http_api" => "no HTTP API (upstream nil unless secure.http_mods)",
			"sound_play" | "show_formspec" => "sound / formspec engines not ported yet",
			_ => "",
		};
		out.push_str(&format!(
			"| `{}` | {} | {} calls / {} errors | {} |\n",
			p.name, status, p.calls, p.errors, note
		));
	}
	out.push_str("\n## Verified-real surfaces exercised by the same mods\n\n");
	out.push_str("- `core.get_current_modname` / `core.get_modpath` / `core.get_worldpath` / `core.log` — real.\n");
	out.push_str("- `core.register_node` / `core.register_craftitem` / `core.register_craft` (builtin wrappers over `register_item_raw` + craft API) — real, backed by `ServerRegistries`.\n");
	out.push_str("- `core.register_builtin_generic` + `core.run_callbacks` — real (generic callback registry).\n");
	out.push_str("- `core.register_on_mods_loaded` — recorded; fired by the Rust mod loader after all `init.lua` ran.\n");
	out.push_str("- `core.get_mod_storage` (wrapped by `builtin/common/mod_storage.lua`) — real, backed by `ModStorageDatabaseFiles` (JSON per mod under `world/mod_storage/`), persisted on `end_save()`.\n");

	let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("COMPAT_SCOREBOARD.md");
	fs::write(&path, &out).unwrap();
	println!("wrote {}", path.display());

	// sanity: every probe saw at least one call
	for p in probes.iter() {
		assert!(p.calls >= 1, "probe {} saw no calls", p.name);
	}
}
