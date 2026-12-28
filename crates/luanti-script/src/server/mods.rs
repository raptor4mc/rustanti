// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors
//
//! 1:1 port of the upstream server mod-loading path:
//!
//! * `src/content/mods.{h,cpp}` — `ModSpec`, `getModsInPath`,
//!   `parseModContents`, `flattenMods` (modpack recursion, mod.conf /
//!   depends.txt / description.txt parsing, deprecation messages).
//! * `src/content/mod_configuration.{h,cpp}` — `ModConfiguration`
//!   (world.mt `load_mod_*` handling, name-conflict bookkeeping and the
//!   dependency resolution topological sort with upstream's exact
//!   `ModError` messages).
//! * `src/server/mods.{h,cpp}` — `ServerModManager` (game mods + worldmods
//!   + world.mt addons, then executing `init.lua` per mod through the booted
//!     Lua state, `on_mods_loaded` callback afterwards). These bullets keep
//!     upstream's message text verbatim.
//! * `src/script/lua_api/l_storage.cpp` — the C-side
//!   `core.get_mod_storage(modname)` that `builtin/common/mod_storage.lua`
//!   wraps into the no-argument per-mod form.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

use luanti_util::settings::Settings as UtilSettings;
use luanti_util::string::{is_yes, str_split, string_allowed, trim};
use mlua::{Lua, MultiValue, Value};

use crate::ScriptResult;
use crate::common::c_internal::lua_error_to_string;
use crate::cpp_api::s_base::ScriptApiBase;
use crate::server::mod_storage::{ModStorage, ModStorageDatabaseHandle};

/// `MODNAME_ALLOWED_CHARS`
pub const MODNAME_ALLOWED_CHARS: &str = "abcdefghijklmnopqrstuvwxyz0123456789_";

// ---------------------------------------------------------------------------
// ModSpec (src/content/mods.h)
// ---------------------------------------------------------------------------

/// Port of `ModSpec`.
#[derive(Debug, Clone, Default)]
pub struct ModSpec {
    /// `is_name_explicit`: 'Specified in a .conf file?'
	pub is_name_explicit: bool,
	pub name: String,
	pub author: String,
    /// Absolute path on disk (`path`).
	pub path: String,
	pub desc: String,
	pub release: i32,

	// if normal mod:
	pub depends: BTreeSet<String>,
	pub optdepends: BTreeSet<String>,
	pub unsatisfied_depends: BTreeSet<String>,

    /// Modpack depth, 0 = no parent modpack.
	pub modpack_depth: i32,
	pub is_modpack: bool,

    /// Canonical virtual path identifier, e.g. `worldmods/mymod` or
    /// `games/mygame/mods/mymod` (`virtual_path`).
	pub virtual_path: String,

    /// Deprecation messages, logged (or raised) by [`ModSpec::check_and_log`].
	pub deprecation_msgs: Vec<String>,

	// if modpack:
	pub modpack_content: Vec<ModSpec>,
}

impl ModSpec {
	pub fn new(name: impl Into<String>, path: impl Into<String>, modpack_depth: i32, virtual_path: impl Into<String>) -> Self {
		Self {
			name: name.into(),
			path: path.into(),
			modpack_depth,
			virtual_path: virtual_path.into(),
			..Default::default()
		}
	}

    /// `ModSpec::checkAndLog()`. Returns `Err` on naming-convention
    /// violations; deprecation messages follow the
    /// `deprecated_lua_api_handling` setting (`ignore`/`log`/`error`).
	pub fn check_and_log(&self, settings: &UtilSettings) -> Result<(), ModError> {
		if !string_allowed(&self.name, MODNAME_ALLOWED_CHARS) {
			return Err(ModError(format!(
				"Error loading mod \"{}\": Mod name does not follow naming conventions: Only characters [a-z0-9_] are allowed.",
				self.name
			)));
		}

		let handling_mode = settings
			.get_no_ex("deprecated_lua_api_handling")
			.unwrap_or_else(|| "log".to_string());
		if !self.deprecation_msgs.is_empty() && handling_mode != "ignore" {
			let mut os = format!("Mod {} at {}:\n", self.name, self.path);
			for msg in &self.deprecation_msgs {
				os.push_str(&format!("\t{msg}\n"));
			}
			if handling_mode == "error" {
				return Err(ModError(os));
			} else {
				eprintln!("WARNING: {os}");
			}
		}
		Ok(())
	}
}

/// Port of `ModError` (`src/exceptions.h`).
#[derive(Debug, Clone)]
pub struct ModError(pub String);

impl std::fmt::Display for ModError {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str(&self.0)
	}
}

impl std::error::Error for ModError {}

impl From<ModError> for crate::ScriptError {
	fn from(e: ModError) -> Self {
		crate::ScriptError::new(e.0)
	}
}

/// Port of `parseDependsString`: trims the dependency string and peels
/// trailing symbols (`?` for optional) off it.
pub fn parse_depends_string(dep: &str) -> (String, HashSet<char>) {
	let dep = trim(dep);
	let mut symbols = HashSet::new();
	let mut pos = dep.len();
	let bytes = dep.as_bytes();
	while pos > 0 && !string_allowed(&dep[pos - 1..pos], MODNAME_ALLOWED_CHARS) {
		// last character is a symbol, not part of the modname
		symbols.insert(bytes[pos - 1] as char);
		pos -= 1;
	}
	let dep = trim(&dep[..pos]).to_string();
	(dep, symbols)
}

fn read_file_if_exists(path: &Path) -> Option<String> {
	std::fs::read_to_string(path).ok()
}

/// Port of `parseModContents`. Mutual recursion with
/// [`get_mods_in_path`]; returns `false` if the directory is not a mod.
pub fn parse_mod_contents(spec: &mut ModSpec) -> bool {
	spec.depends.clear();
	spec.optdepends.clear();
	spec.is_modpack = false;
	spec.modpack_content.clear();

	let path = Path::new(&spec.path);
	let conf_filename: Option<&str>;

	// Handle modpacks (defined by containing modpack.conf / modpack.txt)
	if path.join("modpack.conf").is_file() {
		spec.is_modpack = true;
		conf_filename = Some("modpack.conf");
	} else if path.join("modpack.txt").is_file() {
		spec.is_modpack = true;
		conf_filename = None;
	} else if !path.join("init.lua").is_file() {
		return false;
	} else {
		// Is a mod
		conf_filename = Some("mod.conf");
	}

	if spec.is_modpack {
		spec.modpack_content = get_mods_in_path(path, &spec.virtual_path, spec.modpack_depth + 1);
	}

	let mut info = UtilSettings::new("");
	if let Some(conf) = conf_filename {
		if let Some(text) = read_file_if_exists(path.join(conf).as_path()) {
			info.parse_config_lines(&text);
		}
	}

	if info.exists("name") {
		spec.name = info.get("name").unwrap_or_default();
		spec.is_name_explicit = true;
	} else if !spec.is_modpack {
		spec.deprecation_msgs
			.push("Mods not having a mod.conf file with the name is deprecated.".to_string());
	}

	if info.exists("description") {
		spec.desc = info.get("description").unwrap_or_default();
	} else if path.join("description.txt").is_file() {
		if let Some(text) = read_file_if_exists(&path.join("description.txt")) {
			spec.desc = text;
		}
		spec.deprecation_msgs
			.push("description.txt is deprecated, please use mod[pack].conf instead.".to_string());
	}

	if info.exists("author") {
		spec.author = info.get("author").unwrap_or_default();
	}

	if info.exists("release") {
		spec.release = info
			.get("release")
			.ok()
			.and_then(|v| v.parse::<i32>().ok())
			.unwrap_or(0);
	}

	// The subsequent fields are not available for modpacks
	if spec.is_modpack {
		return true;
	}

	// Attempt to load dependencies from mod.conf
	let mut mod_conf_has_depends = false;
	if info.exists("depends") {
		mod_conf_has_depends = true;
		let dep: String = info.get("depends").unwrap_or_default().chars().filter(|c| !c.is_whitespace()).collect();
		for dependency in str_split(&dep, ',') {
			spec.depends.insert(dependency);
		}
	}

	if info.exists("optional_depends") {
		mod_conf_has_depends = true;
		let dep: String = info
			.get("optional_depends")
			.unwrap_or_default()
			.chars()
			.filter(|c| !c.is_whitespace())
			.collect();
		for dependency in str_split(&dep, ',') {
			spec.optdepends.insert(dependency);
		}
	}

	// Fallback to depends.txt
	if !mod_conf_has_depends {
		if path.join("depends.txt").is_file() {
			spec.deprecation_msgs
				.push("depends.txt is deprecated, please use mod.conf instead.".to_string());
		}

		let deps = read_file_if_exists(&path.join("depends.txt")).unwrap_or_default();
		for line in deps.lines() {
			let mut dependency = line.to_string();
			let (dependency_name, symbols) = parse_depends_string(&dependency);
			dependency = dependency_name;
			if !dependency.is_empty() {
				if symbols.contains(&'?') {
					spec.optdepends.insert(dependency);
				} else {
					spec.depends.insert(dependency);
				}
			}
		}
	}

	true
}

/// Case-insensitive `ModSpecCompare` ordering used by `ModSpecList` and
/// `flattenMods(discard_modpacks=true)`.
fn mod_spec_cmp(a: &ModSpec, b: &ModSpec) -> std::cmp::Ordering {
	let an = a.name.to_lowercase();
	let bn = b.name.to_lowercase();
	if an == bn {
		a.path.cmp(&b.path)
	} else {
		an.cmp(&bn)
	}
}

/// Port of `getModsInPath`: all mod / modpack directories under `path`
/// (skipping dot-directories), sorted by name.
pub fn get_mods_in_path(path: impl AsRef<Path>, virtual_path: &str, modpack_depth: i32) -> Vec<ModSpec> {
	let mut result: Vec<ModSpec> = Vec::new();
	let entries = match std::fs::read_dir(path.as_ref()) {
		Ok(entries) => entries,
		Err(_) => return result,
	};
	let mut dirnames: Vec<String> = entries
		.flatten()
		.filter(|e| e.path().is_dir())
		.map(|e| e.file_name().to_string_lossy().to_string())
		.collect();
	dirnames.sort();

	for modname in dirnames {
		// Ignore all directories beginning with a ".", especially
		// VCS directories like ".git" or ".svn"
		if modname.starts_with('.') {
			continue;
		}

		let mod_path = match path.as_ref().join(&modname).canonicalize() {
			Ok(p) => p,
			Err(_) => continue,
		};
		// Intentionally uses / to keep paths same on different platforms
		let mod_virtual_path = format!("{virtual_path}/{modname}");

		let mut spec = ModSpec::new(modname, mod_path.to_string_lossy(), modpack_depth, mod_virtual_path);
		if parse_mod_contents(&mut spec) {
			result.push(spec);
		}
	}
	result.sort_by(mod_spec_cmp);
	result
}

/// Port of `flattenMods`: replaces modpack ModSpecs with their content.
pub fn flatten_mods(mods: &[ModSpec], discard_modpacks: bool) -> Vec<ModSpec> {
	let mut result = Vec::new();
	flatten_recursive(&mut result, mods, discard_modpacks);
	if discard_modpacks {
		result.sort_by(mod_spec_cmp);
	}
	result
}

fn flatten_recursive(result: &mut Vec<ModSpec>, mods: &[ModSpec], discard_modpacks: bool) {
	for m in mods {
		if !m.is_modpack || !discard_modpacks {
			result.push(m.clone());
		}
		if m.is_modpack {
			flatten_recursive(result, &m.modpack_content, discard_modpacks);
		}
	}
}

// ---------------------------------------------------------------------------
// ModConfiguration (src/content/mod_configuration.{h,cpp})
// ---------------------------------------------------------------------------

/// Minimal port of `SubgameSpec` (only what mod loading consumes).
#[derive(Debug, Clone, Default)]
pub struct GameSpec {
	pub id: String,
    /// `gamemods_path`
	pub gamemods_path: String,
    /// `addon_mods_paths`: virtual path -> filesystem path (insertion
    /// ordered like upstream's `std::unordered_map` iteration is not
    /// observable in load results; we keep an ordered map for determinism).
	pub addon_mods_paths: Vec<(String, String)>,
	pub first_mod: String,
	pub last_mod: String,
}

/// Port of `ModConfiguration`.
#[derive(Debug, Default)]
pub struct ModConfiguration {
    /// `m_unsatisfied_mods`
	pub unsatisfied_mods: Vec<ModSpec>,
    /// `m_sorted_mods`
	pub sorted_mods: Vec<ModSpec>,
    /// `m_name_conflicts`
	pub name_conflicts: BTreeSet<String>,
    /// `m_first_mod`
	pub first_mod: String,
    /// `m_last_mod`
	pub last_mod: String,
}

impl ModConfiguration {
    /// `ModConfiguration::getUnsatisfiedModsError()`
	pub fn get_unsatisfied_mods_error(&self) -> String {
		let mut error = String::from("Some mods have unsatisfied dependencies:\n");
		for m in &self.unsatisfied_mods {
			error.push_str(&format!(" - {} is missing:", m.name));
			for unsatisfied_depend in &m.unsatisfied_depends {
				error.push(' ');
				error.push_str(unsatisfied_depend);
			}
			error.push('\n');
		}
		error.push_str(
			"\nInstall and enable the required mods, or disable the mods causing errors.\n\
			 Note: this may be caused by a dependency cycle, in which case try updating the mods.",
		);
		error
	}

    /// `ModConfiguration::addModsInPath()`
	pub fn add_mods_in_path(&mut self, path: impl AsRef<Path>, virtual_path: &str) {
		let mods = get_mods_in_path(path, virtual_path, 0);
		self.add_mods(&flatten_mods(&mods, true));
	}

    /// `ModConfiguration::addMods()`
	pub fn add_mods(&mut self, new_mods: &[ModSpec]) {
		// Maintain a map of all existing unsatisfied mods.
		// Keys are mod names and values are indices into unsatisfied_mods.
		let mut existing_mods: HashMap<String, usize> = HashMap::new();
		for (i, m) in self.unsatisfied_mods.iter().enumerate() {
			existing_mods.insert(m.name.clone(), i);
		}

		// Add new mods
		for want_from_modpack in [true, false] {
			// First iteration:
			// Add all the mods that come from modpacks
			// Second iteration:
			// Add all the mods that didn't come from modpacks

			let mut seen_this_iteration: HashSet<String> = HashSet::new();

			for m in new_mods {
				if (m.modpack_depth > 0) != want_from_modpack {
					continue;
				}

				if !existing_mods.contains_key(&m.name) {
					// GOOD CASE: completely new mod.
					self.unsatisfied_mods.push(m.clone());
					let idx = self.unsatisfied_mods.len() - 1;
					existing_mods.insert(m.name.clone(), idx);
				} else if !seen_this_iteration.contains(&m.name) {
					// BAD CASE: name conflict in different levels.
					let oldindex = existing_mods[&m.name];
					let oldmod = &self.unsatisfied_mods[oldindex];
					eprintln!(
						"WARNING: Mod name conflict detected: \"{}\"\nWill not load: {}\nOverridden by: {}",
						m.name, oldmod.path, m.path
					);
					self.unsatisfied_mods[oldindex] = m.clone();

					// If there was a "VERY BAD CASE" name conflict
					// in an earlier level, ignore it.
					self.name_conflicts.remove(&m.name);
				} else {
					// VERY BAD CASE: name conflict in the same level.
					let oldindex = existing_mods[&m.name];
					let oldmod = &self.unsatisfied_mods[oldindex];
					eprintln!(
						"WARNING: Mod name conflict detected: \"{}\"\nWill not load: {}\nWill not load: {}",
						m.name, oldmod.path, m.path
					);
					self.unsatisfied_mods[oldindex] = m.clone();
					self.name_conflicts.insert(m.name.clone());
				}

				seen_this_iteration.insert(m.name.clone());
			}
		}
	}

    /// `ModConfiguration::addGameMods()`
	pub fn add_game_mods(&mut self, gamespec: &GameSpec) {
		let game_virtual_path = format!("games/{}/mods", gamespec.id);
		self.add_mods_in_path(&gamespec.gamemods_path, &game_virtual_path);

		self.first_mod = gamespec.first_mod.clone();
		self.last_mod = gamespec.last_mod.clone();
	}

    /// `ModConfiguration::addModsFromConfig()`
	pub fn add_mods_from_config(&mut self, settings_path: impl AsRef<Path>, mod_paths: &[(String, String)]) {
		let settings_path = settings_path.as_ref();
		let mut conf = UtilSettings::new("");
		let mut load_mod_names: HashMap<String, String> = HashMap::new();

		if let Some(text) = read_file_if_exists(settings_path) {
			conf.parse_config_lines(&text);
		}
		for name in conf.get_names() {
			let value = conf.get(&name).unwrap_or_default();
			if name.starts_with("load_mod_") && value != "false" && value != "nil" {
				load_mod_names.insert(name[9..].to_string(), value);
			}
		}

		// List of enabled non-game non-world mods
		let mut addon_mods: Vec<ModSpec> = Vec::new();

		// Map of modname to a list of candidate mod paths. Used to list
		// alternatives if a particular mod cannot be found.
		let mut candidates: HashMap<String, Vec<String>> = HashMap::new();

		// Iterate through all installed mods except game mods and world mods.
		// If the mod is enabled, add it to `addon_mods`.
		for (virtual_path, mod_path) in mod_paths {
			let addon_mods_in_path =
				flatten_mods(&get_mods_in_path(mod_path, virtual_path, 0), true);

			for m in addon_mods_in_path {
				match load_mod_names.get(&m.name) {
					Some(value) => {
						if is_yes(value) || value == &m.virtual_path {
							addon_mods.push(m);
						} else {
							candidates
								.entry(m.name.clone())
								.or_default()
								.push(m.virtual_path.clone());
						}
					}
					None => {
						conf.remove(&format!("load_mod_{}", m.name));
					}
				}
			}
		}

		// `conf.updateConfigFile(settings_path)` — write back only if the
		// content changed (remove of stale load_mod_ entries).
		if let Some(original) = read_file_if_exists(settings_path) {
			let (changed, updated) = conf.update_config_object(&original, 0);
			if changed && !updated.is_empty() {
				let _ = std::fs::write(settings_path, &updated);
			}
		}

		self.add_mods(&addon_mods);

		// Remove all loaded mods from `load_mod_names`
		// NB: as deps have not yet been resolved, `unsatisfied_mods` will
		// contain all mods.
		for m in &self.unsatisfied_mods {
			load_mod_names.remove(&m.name);
		}

		// Complain about mods declared to be loaded, but not found
		if !load_mod_names.is_empty() {
			let mut err = String::from("The following mods could not be found:");
			for name in load_mod_names.keys() {
				err.push_str(&format!(" \"{name}\""));
			}
			err.push('\n');

			for name in load_mod_names.keys() {
				if let Some(paths) = candidates.get(name) {
					err.push_str(&format!(
						"Unable to load {name} as the specified path could not be found. However, it is available in the following locations:\n"
					));
					for path in paths {
						err.push_str(&format!(" - {path}\n"));
					}
				}
			}
			eprintln!("ERROR: {err}");
		}
	}

    /// `ModConfiguration::checkConflictsAndDeps()`
	pub fn check_conflicts_and_deps(&mut self) -> Result<(), ModError> {
		// report on name conflicts
		if !self.name_conflicts.is_empty() {
			let mut s = String::from("Unresolved name conflicts for mods ");
			let mut add_comma = false;
			for it in &self.name_conflicts {
				if add_comma {
					s.push_str(", ");
				}
				s.push('"');
				s.push_str(it);
				s.push('"');
				add_comma = true;
			}
			s.push('.');
			return Err(ModError(s));
		}

		// get the mods in order
		self.resolve_dependencies()
	}

    /// `ModConfiguration::resolveDependencies()` — the exact upstream
    /// topological sort (satisfied stack + unsatisfied list, first/last
    /// mod handling). The upstream `random_mod_load_order` shuffle is a
    /// debugging setting and deliberately not supported (determinism).
	fn resolve_dependencies(&mut self) -> Result<(), ModError> {
		// Compile a list of the mod names we're working with
		let mut modnames: BTreeSet<String> = BTreeSet::new();
		let mut first_mod_spec: Option<ModSpec> = None;
		let mut last_mod_spec: Option<ModSpec> = None;
		for m in &self.unsatisfied_mods {
			if m.name == self.first_mod {
				first_mod_spec = Some(m.clone());
			} else if m.name == self.last_mod {
				last_mod_spec = Some(m.clone());
			} else {
				modnames.insert(m.name.clone());
			}
		}

		// Check for presence of first and last mod
		if !self.first_mod.is_empty() && first_mod_spec.is_none() {
			return Err(ModError("The mod specified as first by the game was not found.".to_string()));
		}
		if !self.last_mod.is_empty() && last_mod_spec.is_none() {
			return Err(ModError("The mod specified as last by the game was not found.".to_string()));
		}

		// Check and add first mod
		if let Some(first) = first_mod_spec {
			// Dependencies are not allowed for first mod
			if !first.depends.is_empty() || !first.optdepends.is_empty() {
				return Err(ModError("Mod specified by first_mod cannot have dependencies".to_string()));
			}
			self.sorted_mods.push(first);
		}

		// Get dependencies (including optional dependencies)
		// of each mod, split mods into satisfied and unsatisfied
		let mut satisfied: Vec<ModSpec> = Vec::new();
		let mut unsatisfied: Vec<ModSpec> = Vec::new();
		for mut m in self.unsatisfied_mods.clone() {
			if m.name == self.first_mod || m.name == self.last_mod {
				continue; // skip, handled separately
			}

			m.unsatisfied_depends = m.depends.clone();
			// check which optional dependencies actually exist
			for optdep in &m.optdepends {
				if modnames.contains(optdep) {
					m.unsatisfied_depends.insert(optdep.clone());
				}
			}
			m.unsatisfied_depends.remove(&self.first_mod); // first is already satisfied

			if let Some(last) = &last_mod_spec {
				if m.unsatisfied_depends.contains(&last.name) {
					return Err(ModError(
						"Impossible to depend on the mod specified by last_mod".to_string(),
					));
				}
			}
			// if a mod has no depends it is initially satisfied
			if m.unsatisfied_depends.is_empty() {
				satisfied.push(m);
			} else {
				unsatisfied.push(m);
			}
		}

		// All dependencies of the last mod are initially unsatisfied
		if let Some(last) = &mut last_mod_spec {
			last.unsatisfied_depends = last.depends.clone();
			last.unsatisfied_depends.remove(&self.first_mod);
		}

		// Mods without unmet dependencies can be appended to the sorted list.
		while let Some(m) = satisfied.pop() {
			self.sorted_mods.push(m.clone());
			let mut i = 0;
			while i < unsatisfied.len() {
				unsatisfied[i].unsatisfied_depends.remove(&m.name);
				if unsatisfied[i].unsatisfied_depends.is_empty() {
					let ready = unsatisfied.remove(i);
					satisfied.push(ready);
				} else {
					i += 1;
				}
			}
			if let Some(last) = &mut last_mod_spec {
				last.unsatisfied_depends.remove(&m.name);
			}
		}

		// Write back list of unsatisfied mods
		self.unsatisfied_mods = unsatisfied;

		// Check and add last mod
		if let Some(last) = last_mod_spec {
			if last.unsatisfied_depends.is_empty() {
				self.sorted_mods.push(last);
			} else {
				self.unsatisfied_mods.push(last);
			}
		}
		Ok(())
	}
}

// ---------------------------------------------------------------------------
// ServerModManager (src/server/mods.{h,cpp})
// ---------------------------------------------------------------------------

/// Port of `ServerModManager`.
pub struct ServerModManager {
    /// `configuration`
	pub configuration: ModConfiguration,
}

impl ServerModManager {
    /// `ServerModManager(worldpath, gamespec)`
	pub fn new(worldpath: impl AsRef<Path>, gamespec: &GameSpec) -> Result<Self, ModError> {
		let worldpath = worldpath.as_ref();
		let mut configuration = ModConfiguration::default();

		// Add all game mods and all world mods
		configuration.add_game_mods(gamespec);
		configuration.add_mods_in_path(worldpath.join("worldmods"), "worldmods");

		// Load normal mods
		let worldmt = worldpath.join("world.mt");
		configuration.add_mods_from_config(&worldmt, &gamespec.addon_mods_paths);
		configuration.check_conflicts_and_deps()?;

		Ok(Self { configuration })
	}

    /// `configuration.getMods()` — the load order.
	pub fn get_mods(&self) -> &[ModSpec] {
		&self.configuration.sorted_mods
	}

    /// `ServerModManager::getModSpec()`
	pub fn get_mod_spec(&self, modname: &str) -> Option<&ModSpec> {
		self.configuration.sorted_mods.iter().find(|m| m.name == modname)
	}

    /// `ServerModManager::getModNames()`
	pub fn get_mod_names(&self) -> Vec<&str> {
		self.configuration.sorted_mods.iter().map(|m| m.name.as_str()).collect()
	}

    /// Port of `ServerModManager::loadMods(ServerScripting&)`: run
    /// `init.lua` of every mod, in load order, through the booted Lua
    /// state, then fire the `on_mods_loaded` callbacks.
    ///
    /// Before this, [`install_mod_storage_api`] must have been called (and
    /// builtin boot completed) so `core.get_mod_storage` is wrapped by
    /// `builtin/common/mod_storage.lua`.
	pub fn load_mods(
		&self,
		base: &ScriptApiBase,
		settings: &UtilSettings,
	) -> ScriptResult<()> {
		let lua = base.lua();
		// Print mods
		let names: Vec<&str> = self.get_mod_names();
		base.log("info", &format!("Server: Loading mods: {}", names.join(" ")));

		// Load and run "mod" scripts
		for m in self.get_mods() {
			m.check_and_log(settings)?;

			let script_path = Path::new(&m.path).join("init.lua");
			load_mod_script(base, &script_path.to_string_lossy(), &m.name)?;
		}

		// Run a callback when mods are loaded. Upstream
		// `ScriptApiServer::on_mods_loaded` fires the Lua-side
		// `core.run_callbacks(core.registered_on_mods_loaded, 0)`
		// (RUN_CALLBACKS_MODE_FIRST); errors propagate with mod
		// attribution via `core.callback_origins`.
		lua.load(
			"if core.registered_on_mods_loaded then\n\
			 	core.run_callbacks(core.registered_on_mods_loaded, 0)\n\
			 end",
		)
		.set_name("=on_mods_loaded")
		.exec()?;
		Ok(())
	}
}

/// Port of `ScriptApiBase::loadMod` + `loadScript`:
/// store the current mod name (upstream `ModNameStorer` /
/// `CUSTOM_RIDX_CURRENT_MOD_NAME`; in this engine
/// `core.get_current_modname` reads the origin slot), register the mod
/// path for `core.get_modpath`, then execute the script with a traceback
/// error handler. Errors carry the exact upstream message:
/// `Failed to load and run script from <path>:\n<traceback>`.
pub fn load_mod_script(base: &ScriptApiBase, script_path: &str, mod_name: &str) -> ScriptResult<()> {
	let source = std::fs::read_to_string(script_path).map_err(|e| {
		ModError(format!(
			"Failed to load and run script from {script_path}:\nCannot open file: {e}"
		))
	})?;

	let previous_mod = base.get_current_modname();
	base.set_origin_direct(mod_name);
	// `core.get_modpath` must return the mod directory (upstream
	// ScriptApiBase::loadMod stores the mod's path), not the init.lua path.
	let mod_dir = std::path::Path::new(script_path)
		.parent()
		.map(|p| p.to_path_buf())
		.unwrap_or_else(|| std::path::PathBuf::from(script_path));
	base.add_mod(mod_name, mod_dir);

	let lua = base.lua();
	let result = run_chunk_with_traceback(lua, &source, script_path);

	if let Err(err) = result {
		base.set_origin_direct(&previous_mod);
		return Err(ModError(format!(
			"Failed to load and run script from {script_path}:\n{err}"
		))
		.into());
	}
	// ModNameStorer's destructor clears the current mod name slot.
	base.set_origin_direct(&previous_mod);
	Ok(())
}

fn run_chunk_with_traceback(lua: &Lua, source: &str, chunk_name: &str) -> ScriptResult<()> {
	let chunk = lua
		.load(source.to_string())
		.set_name(format!("@{chunk_name}"))
		.into_function()
		.map_err(|e| crate::ScriptError::new(lua_error_to_string(e)))?;
	lua.globals().set("__luanti_mod_chunk", chunk)?;
	let res = lua.load(
		"local ok, err = xpcall(__luanti_mod_chunk, debug.traceback)\n\
		 __luanti_mod_chunk = nil\n\
		 if not ok then error(err, 0) end",
	)
	.set_name("=load_mod")
	.exec();
	lua.globals().set("__luanti_mod_chunk", Value::Nil)?;
	res.map_err(|e| crate::ScriptError::new(lua_error_to_string(e)))
}

// ---------------------------------------------------------------------------
// core.get_mod_storage (src/script/lua_api/l_storage.cpp + l_metadata.cpp)
// ---------------------------------------------------------------------------

/// Install the C-side `core.get_mod_storage(modname)` — upstream
/// `ModApiStorage::l_get_mod_storage` + `StorageRef`. Note that
/// `builtin/common/mod_storage.lua` wraps this into the no-argument
/// per-mod form during builtin boot, so this MUST be installed before
/// [`crate::builtin_boot::boot_builtin`].
pub fn install_mod_storage_api(base: &ScriptApiBase, database: ModStorageDatabaseHandle) -> ScriptResult<()> {
	let lua = base.lua();
	let core: mlua::Table = lua.globals().get("core")?;
	let l_get_mod_storage = lua.create_function(move |lua, mod_name: String| {
		storage_ref_create(lua, &mod_name, database.clone())
			.map_err(|e| mlua::Error::external(e.message))
	})?;
	core.set("get_mod_storage", l_get_mod_storage)?;
	Ok(())
}

/// `StorageRef::create` — a userdata exposing the `MetaDataRef` method
/// surface (`contains`, `get`, `get_string`, `set_string`, `get_int`,
/// `set_int`, `get_float`, `set_float`, `get_keys`, `to_table`,
/// `from_table`) bound to the per-mod [`ModStorage`].
fn storage_ref_create(lua: &Lua, mod_name: &str, database: ModStorageDatabaseHandle) -> ScriptResult<Value> {
	let storage = Rc::new(RefCell::new(ModStorage::new(mod_name, database)));
	let table = lua.create_table()?;

	let s_contains = storage.clone();
	table.set(
		"contains",
		lua.create_function(move |_, (_self, name): (Value, String)| Ok(s_contains.borrow().contains(&name)))?,
	)?;

	let s_get = storage.clone();
	table.set(
		"get",
		lua.create_function(move |lua, (_self, name): (Value, String)| {
			let value = s_get.borrow().get_string_raw(&name);
			match value {
				Some(s) => Ok(Value::String(lua.create_string(s)?)),
				None => Ok(Value::Nil),
			}
		})?,
	)?;

	let s_get_string = storage.clone();
	table.set(
		"get_string",
		lua.create_function(move |_, (_self, name): (Value, String)| {
			Ok(s_get_string
				.borrow()
				.get_string_raw(&name)
				.unwrap_or_default())
		})?,
	)?;

	let s_set_string = storage.clone();
	table.set(
		"set_string",
		lua.create_function(move |_, (_self, name, value): (Value, String, mlua::String)| {
			let value = value.to_str()?.to_string();
			s_set_string.borrow_mut().set_string(&name, &value);
			Ok(())
		})?,
	)?;

	// `l_metadata.cpp` get_int / set_int: atoi/itos through the string form.
	let s_get_int = storage.clone();
	table.set(
		"get_int",
		lua.create_function(move |_, (_self, name): (Value, String)| {
			let raw = s_get_int.borrow().get_string_raw(&name).unwrap_or_default();
			Ok(luanti_util::string::c_atoi(&raw))
		})?,
	)?;

	let s_set_int = storage.clone();
	table.set(
		"set_int",
		lua.create_function(move |_, (_self, name, value): (Value, String, i64)| {
			s_set_int
				.borrow_mut()
				.set_string(&name, &luanti_util::string::i64tos(value));
			Ok(())
		})?,
	)?;

	// `l_metadata.cpp` get_float / set_float: strtof/ftos through the
	// string form.
	let s_get_float = storage.clone();
	table.set(
		"get_float",
		lua.create_function(move |_, (_self, name): (Value, String)| {
			let raw = s_get_float.borrow().get_string_raw(&name).unwrap_or_default();
			Ok(luanti_util::string::mystof(&raw))
		})?,
	)?;

	let s_set_float = storage.clone();
	table.set(
		"set_float",
		lua.create_function(move |_, (_self, name, value): (Value, String, f64)| {
			s_set_float
				.borrow_mut()
				.set_string(&name, &luanti_util::string::ftos(value as f32));
			Ok(())
		})?,
	)?;

	let s_get_keys = storage.clone();
	table.set(
		"get_keys",
		lua.create_function(move |lua, _args: Value| {
			let mut keys = Vec::new();
			s_get_keys.borrow().get_keys(&mut keys);
			lua.create_table_from(keys.into_iter().enumerate().map(|(i, k)| (i + 1, k)))
		})?,
	)?;

	let s_to_table = storage.clone();
	table.set(
		"to_table",
		lua.create_function(move |lua, _args: Value| {
			let mut entries = HashMap::new();
			s_to_table.borrow().get_strings(&mut entries);
			let fields = lua.create_table_from(entries)?;
			let result = lua.create_table()?;
			result.set("fields", fields)?;
			Ok(result)
		})?,
	)?;

	let s_from_table = storage.clone();
	table.set(
		"from_table",
		lua.create_function(move |_, (_self, table): (Value, Option<mlua::Table>)| {
			let mut storage = s_from_table.borrow_mut();
			storage.clear();
			if let Some(table) = table {
				let fields: mlua::Table = table.get("fields")?;
				for pair in fields.pairs::<String, Value>() {
					let (key, value) = pair?;
					if let Value::String(s) = value {
						let value = s.to_str()?;
						storage.set_string(&key, &value);
					}
				}
			}
			Ok(true)
		})?,
	)?;

	// Present the userdata as a plain table (like MetaDataRef userdatas,
	// which carry their methods directly on the object from Lua's view).
	Ok(Value::Table(table))
}

// ---------------------------------------------------------------------------
// Compatibility probes (COMPAT_SCOREBOARD.md)
// ---------------------------------------------------------------------------

/// A recorded call into a known-stub (or missing) `core.*` function.
#[derive(Debug, Clone)]
pub struct StubProbe {
	pub name: String,
    /// `true` when `core.<name>` already existed at install time
    /// (stub recorder or builtin wrapper), `false` when the loader had to
    /// synthesize it.
	pub present: bool,
	pub calls: u64,
    /// Call-through attempts that errored inside the existing function
    /// (engine backend missing behind a builtin wrapper).
	pub errors: u64,
}

/// Shared recorder for stub probes.
pub type StubProbeRecorder = Rc<RefCell<Vec<StubProbe>>>;

/// Wrap every listed `core.<name>` with a counting shim (call-through for
/// existing functions, synthesised `-> nil` for missing ones) so the
/// integration test can produce the compatibility scoreboard of every
/// `core.*` call the synthetic mods make that is still a stub.
pub fn install_stub_probes(base: &ScriptApiBase, names: &[&str]) -> ScriptResult<StubProbeRecorder> {
	let lua = base.lua();
	let core: mlua::Table = lua.globals().get("core")?;
	let recorder: StubProbeRecorder = Rc::new(RefCell::new(
		names.iter().map(|n| StubProbe { name: n.to_string(), present: false, calls: 0, errors: 0 }).collect(),
	));

	for (i, name) in names.iter().enumerate() {
		let existing: Option<mlua::Function> = core.get(*name)?;
		let idx = i;
		let rec = recorder.clone();
		let shim = match existing {
			Some(func) => {
				recorder.borrow_mut()[idx].present = true;
				lua.create_function(move |_, args: MultiValue| {
					rec.borrow_mut()[idx].calls += 1;
					// The wrapper may exist but its engine backend is
					// missing (e.g. builtin's register_ore wrap over an
					// unported C function). Record and degrade to nil
					// instead of aborting the mod load.
					match func.call::<MultiValue>(args) {
						Ok(values) => Ok(values),
						Err(_) => {
							rec.borrow_mut()[idx].errors += 1;
							Ok(MultiValue::new())
						}
					}
				})?
			}
			None => lua.create_function(move |_, _args: MultiValue| {
				rec.borrow_mut()[idx].calls += 1;
				Ok(Value::Nil)
			})?,
		};
		core.set(*name, shim)?;
	}
	Ok(recorder)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
	use super::*;
	use std::fs;
	use std::path::PathBuf;

	fn temp_dir(name: &str) -> PathBuf {
		let dir = std::env::temp_dir().join(format!(
			"luanti_rs_mods_test_{name}_{}_{}",
			std::process::id(),
			std::time::Instant::now().elapsed().as_nanos()
		));
		fs::create_dir_all(&dir).unwrap();
		dir
	}

	fn write(path: &Path, content: &str) {
		fs::create_dir_all(path.parent().unwrap()).unwrap();
		fs::write(path, content).unwrap();
	}

	fn make_mod(dir: &Path, dirname: &str, name: Option<&str>, depends: &[&str], optdepends: &[&str]) {
		let mod_dir = dir.join(dirname);
		let mut conf = String::new();
		if let Some(name) = name {
			conf.push_str(&format!("name = {name}\n"));
		}
		if !depends.is_empty() {
			conf.push_str(&format!("depends = {}\n", depends.join(", ")));
		}
		if !optdepends.is_empty() {
			conf.push_str(&format!("optional_depends = {}\n", optdepends.join(", ")));
		}
		if !conf.is_empty() {
			write(&mod_dir.join("mod.conf"), &conf);
		}
		write(&mod_dir.join("init.lua"), "-- no-op\n");
	}

	#[test]
	fn test_parse_mod_contents_and_depends() {
		let dir = temp_dir("parse");
		make_mod(&dir, "mymod", Some("mymod"), &["base"], &["opt1"]);

		let mods = get_mods_in_path(&dir, "testpath", 0);
		assert_eq!(mods.len(), 1);
		let m = &mods[0];
		assert_eq!(m.name, "mymod");
		assert!(m.is_name_explicit);
		assert!(m.depends.contains("base"));
		assert!(m.optdepends.contains("opt1"));
		assert_eq!(m.virtual_path, "testpath/mymod");

		// legacy depends.txt fallback with optional marker
		let dir2 = temp_dir("parse2");
		let mod_dir = dir2.join("legacy");
		write(&mod_dir.join("init.lua"), "--\n");
		write(&mod_dir.join("depends.txt"), "base\nopt1?\n");
		let mods2 = get_mods_in_path(&dir2, "vp", 0);
		assert_eq!(mods2.len(), 1);
		assert!(mods2[0].depends.contains("base"));
		assert!(mods2[0].optdepends.contains("opt1"));
		assert_eq!(
			mods2[0].deprecation_msgs,
			vec![
				"Mods not having a mod.conf file with the name is deprecated.",
				"depends.txt is deprecated, please use mod.conf instead."
			]
		);
	}

	#[test]
	fn test_modpack_flatten() {
		let dir = temp_dir("modpack");
		let pack = dir.join("pack1");
		write(&pack.join("modpack.txt"), "");
		make_mod(&pack, "inner1", Some("inner1"), &[], &[]);
		make_mod(&pack, "inner2", Some("inner2"), &[], &[]);
		make_mod(&dir, "standalone", Some("standalone"), &[], &[]);

		let mods = get_mods_in_path(&dir, "vp", 0);
		assert_eq!(mods.len(), 2); // pack1 + standalone
		let pack_spec = mods.iter().find(|m| m.name == "pack1").unwrap();
		assert!(pack_spec.is_modpack);
		assert_eq!(pack_spec.modpack_content.len(), 2);

		let flat = flatten_mods(&mods, true);
		assert_eq!(flat.len(), 3);
		assert_eq!(flat[0].name, "inner1"); // sorted by name
	}

	#[test]
	fn test_load_order_topological_sort() {
		let dir = temp_dir("topo");
		make_mod(&dir, "a", Some("a"), &["b"], &[]);
		make_mod(&dir, "b", Some("b"), &[], &[]);
		make_mod(&dir, "c", Some("c"), &["a", "b"], &[]);
		make_mod(&dir, "indep", Some("indep"), &[], &[]);

		let mut conf = ModConfiguration::default();
		conf.add_mods_in_path(&dir, "vp");
		conf.check_conflicts_and_deps().unwrap();
		let order: Vec<&str> = conf.sorted_mods.iter().map(|m| m.name.as_str()).collect();
		assert_eq!(order, vec!["indep", "b", "a", "c"]);
	}

	#[test]
	fn test_unsatisfied_dependencies_message() {
		let dir = temp_dir("unsatisfied");
		make_mod(&dir, "lonely", Some("lonely"), &["missing"], &[]);
		make_mod(&dir, "cyc_a", Some("cyc_a"), &["cyc_b"], &[]);
		make_mod(&dir, "cyc_b", Some("cyc_b"), &["cyc_a"], &[]);

		let mut conf = ModConfiguration::default();
		conf.add_mods_in_path(&dir, "vp");
		conf.check_conflicts_and_deps().unwrap();
		assert_eq!(conf.sorted_mods.len(), 0);
		assert_eq!(
			conf.unsatisfied_mods.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
			vec!["cyc_a", "cyc_b", "lonely"]
		);
		let err = conf.get_unsatisfied_mods_error();
		assert!(err.starts_with("Some mods have unsatisfied dependencies:"));
		assert!(err.contains(" - lonely is missing: missing"));
		assert!(err.contains("Note: this may be caused by a dependency cycle, in which case try updating the mods."));
	}

	#[test]
	fn test_name_conflict_message() {
		let mut conf = ModConfiguration::default();
		let mut a = ModSpec::new("same", "/a/same", 0, "vp1/same");
		a.depends.insert("x".into());
		let mut b = ModSpec::new("same", "/b/same", 0, "vp2/same");
		b.depends.insert("x".into());
		conf.add_mods(&[a, b]);
		let err = conf.check_conflicts_and_deps().unwrap_err();
		assert_eq!(err.0, "Unresolved name conflicts for mods \"same\".");
	}

	#[test]
	fn test_first_last_mod_errors() {
		let dir = temp_dir("firstlast");
		make_mod(&dir, "plain", Some("plain"), &[], &[]);

		let mut gamespec = GameSpec::default();
		gamespec.first_mod = "ghost".into();
		let mut conf = ModConfiguration::default();
		conf.add_game_mods(&gamespec);
		conf.add_mods_in_path(&dir, "vp");
		let err = conf.check_conflicts_and_deps().unwrap_err();
		assert_eq!(err.0, "The mod specified as first by the game was not found.");

		let gamespec = GameSpec { last_mod: "ghost".into(), ..Default::default() };
		let mut conf = ModConfiguration::default();
		conf.add_game_mods(&gamespec);
		conf.add_mods_in_path(&dir, "vp");
		let err = conf.check_conflicts_and_deps().unwrap_err();
		assert_eq!(err.0, "The mod specified as last by the game was not found.");

		// first_mod with dependencies is rejected
		let dir2 = temp_dir("firstdeps");
		make_mod(&dir2, "f", Some("f"), &["x"], &[]);
		let mut gamespec = GameSpec::default();
		gamespec.first_mod = "f".into();
		let mut conf = ModConfiguration::default();
		conf.add_game_mods(&gamespec);
		conf.add_mods_in_path(&dir2, "vp");
		let err = conf.check_conflicts_and_deps().unwrap_err();
		assert_eq!(err.0, "Mod specified by first_mod cannot have dependencies");

		// depending on last_mod is rejected
		let dir3 = temp_dir("lastdep");
		make_mod(&dir3, "last", Some("last"), &[], &[]);
		make_mod(&dir3, "dep", Some("dep"), &["last"], &[]);
		let gamespec = GameSpec { last_mod: "last".into(), ..Default::default() };
		let mut conf = ModConfiguration::default();
		conf.add_game_mods(&gamespec);
		conf.add_mods_in_path(&dir3, "vp");
		let err = conf.check_conflicts_and_deps().unwrap_err();
		assert_eq!(err.0, "Impossible to depend on the mod specified by last_mod");
	}

	#[test]
	fn test_check_and_log_naming_convention() {
		let settings = UtilSettings::new("");
		let spec = ModSpec::new("Bad-Name", "/bad", 0, "vp");
		let err = spec.check_and_log(&settings).unwrap_err();
		assert_eq!(
			err.0,
			"Error loading mod \"Bad-Name\": Mod name does not follow naming conventions: Only characters [a-z0-9_] are allowed."
		);
		let ok = ModSpec::new("good_name1", "/g", 0, "vp");
		ok.check_and_log(&settings).unwrap();
	}

	#[test]
	fn test_world_mt_load_mod_selection() {
		let world = temp_dir("worldmt");
		let mods_root = world.join("mods");
		make_mod(&mods_root, "enabled", Some("enabled"), &[], &[]);
		make_mod(&mods_root, "disabled", Some("disabled"), &[], &[]);
		make_mod(&mods_root, "unmentioned", Some("unmentioned"), &[], &[]);
		write(
			&world.join("world.mt"),
			"load_mod_enabled = true\nload_mod_disabled = false\nbackend = sqlite3\n",
		);

		let mut conf = ModConfiguration::default();
		conf.add_mods_from_config(world.join("world.mt"), &[("mods".to_string(), mods_root.to_string_lossy().to_string())]);
		let names: Vec<&str> = conf.unsatisfied_mods.iter().map(|m| m.name.as_str()).collect();
		// "unmentioned" gets its stale load_mod_ entry removed from the
		// config (upstream rewrites world.mt); only "enabled" is added.
		assert_eq!(names, vec!["enabled"]);

		let updated = fs::read_to_string(world.join("world.mt")).unwrap();
		assert!(!updated.contains("load_mod_unmentioned"), "rewritten world.mt: {updated}");
	}
}
