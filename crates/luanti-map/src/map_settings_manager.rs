// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2013 kwolekr, Ryan Kwolek <kwolekr@minetest.net>
//
// Port of src/map_settings_manager.{h,cpp}.
// `bparams` (BiomeParams) are omitted; the biome system is not part of this
// wave. Mapgen params creation goes through the pluggable
// `MapgenParamsFactory` trait (upstream: virtual createMapgenParams dispatch).

use std::rc::Rc;
use std::sync::{Arc, Mutex};

use luanti_util::noise::NoiseParams;
use luanti_util::settings::{Settings, SettingsHierarchy, SettingsLayer};
use luanti_util::vector::V3f;

use crate::mapgen_base::{
    MapgenParams, MapgenType, MAPGEN_DEFAULT, MAPGEN_DEFAULT_NAME,
};

/// Object-safe params creation: upstream's `Mapgen::createMapgenParams`.
/// Implementations must return fully-defaulted params for the given type and
/// `None` for types without params support.
pub type ParamsCreatorFn = fn() -> Option<MapgenParams>;

/// Params that also know how to (de)serialize their own settings — the
/// virtual `readParams`/`writeParams` overrides. Upstream reaches this via
/// the vtable; here via a trait object factory registry.
pub trait MapgenParamsHooks {
    /// Virtual `readParams` override (called after the base readParams).
    fn read_params(&self, params: &mut MapgenParams, settings: &Settings);
    /// Virtual `writeParams` override (called after the base writeParams).
    fn write_params(&self, params: &MapgenParams, settings: &mut Settings);
    /// Virtual `setDefaultSettings` override.
    fn set_default_settings(&self, _settings: &mut Settings) {}
}

/// Registry mapping MapgenType -> (creator, hooks), standing in for the
/// upstream static `createMapgenParams` switch. V6 is registered by this
/// crate's `mapgen_v6` module; other waves register their own.
pub struct MapgenParamsFactory {
    entries: Vec<Option<(ParamsCreatorFn, &'static dyn MapgenParamsHooks)>>,
}

impl Default for MapgenParamsFactory {
    fn default() -> Self {
        Self::new()
    }
}

impl MapgenParamsFactory {
    pub fn new() -> Self {
        MapgenParamsFactory {
            entries: (0..MapgenType::Invalid as usize).map(|_| None).collect(),
        }
    }

    pub fn register(&mut self, mgtype: MapgenType, creator: ParamsCreatorFn, hooks: &'static dyn MapgenParamsHooks) {
        self.entries[mgtype as usize] = Some((creator, hooks));
    }

    /// `Mapgen::createMapgenParams`
    pub fn create_mapgen_params(&self, mgtype: MapgenType) -> Option<MapgenParams> {
        let entry = self.entries.get(mgtype as usize)?;
        let (creator, _hooks) = entry.as_ref()?;
        let mut params = creator()?;
        params.mgtype = mgtype;
        Some(params)
    }

    pub fn hooks(&self, mgtype: MapgenType) -> Option<&'static dyn MapgenParamsHooks> {
        let entry = self.entries.get(mgtype as usize)?;
        let (_creator, hooks) = entry.as_ref()?;
        Some(*hooks)
    }
}

/// Shared global factory, standing in for upstream's static dispatch.
/// Tests and other waves register their mapgens here.
std::thread_local! {
    static GLOBAL_FACTORY: std::cell::RefCell<MapgenParamsFactory> =
        std::cell::RefCell::new(MapgenParamsFactory::new());
}

pub fn with_global_factory<R>(f: impl FnOnce(&mut MapgenParamsFactory) -> R) -> R {
    GLOBAL_FACTORY.with(|g| f(&mut g.borrow_mut()))
}

pub fn create_mapgen_params(mgtype: MapgenType) -> Option<MapgenParams> {
    GLOBAL_FACTORY.with(|g| g.borrow().create_mapgen_params(mgtype))
}

pub fn read_mapgen_params(params: &mut MapgenParams, settings: &Settings) {
    // base class first, then the virtual override
    MapgenParams::read_params(params, settings);
    GLOBAL_FACTORY.with(|g| {
        if let Some(hooks) = g.borrow().hooks(params.mgtype) {
            hooks.read_params(params, settings);
        }
    });
}

pub fn write_mapgen_params(params: &MapgenParams, settings: &mut Settings) {
    // base class first, then the virtual override
    MapgenParams::write_params(params, settings);
    GLOBAL_FACTORY.with(|g| {
        if let Some(hooks) = g.borrow().hooks(params.mgtype) {
            hooks.write_params(params, settings);
        }
    });
}

pub fn set_default_settings(settings: &mut Settings) {
    crate::mapgen_base::Mapgen::set_default_settings(settings);
    GLOBAL_FACTORY.with(|g| {
        let g = g.borrow();
        for i in 0..MapgenType::Invalid as usize {
            if let Some((_creator, hooks)) = &g.entries[i] {
                hooks.set_default_settings(settings);
            }
        }
    });
}

/*
    MapSettingsManager is a centralized object for management (creating,
    loading, storing, saving, etc.) of config settings related to the Map.

    It has two phases: the initial r/w "gather and modify settings" state, and
    the final r/o "read and save settings" state.

    The typical use case is, in order, as follows:
    - Create a MapSettingsManager object
    - Try to load map metadata into it from the metadata file
    - Manually view and modify the current configuration as desired through a
      Settings-like interface
    - When all modifications are finished, create a 'Parameters' object
      containing the finalized, active parameters. This could be passed along
      to whichever Map-related objects that may require it.
    - Save these active settings to the metadata file when requested
*/
pub struct MapSettingsManager {
    /// Finalized map generation parameters
    pub mapgen_params: Option<Box<MapgenParams>>,

    map_meta_path: String,

    // The hierarchy below the global settings (which we fall back to).
    // It looks as follows: (lowest prio first)
    // 0: whatever is picked up from g_settings (incl. engine defaults)
    // 1: defaults set by scripts (override_meta = false)
    // 2: settings present in map_meta.txt or overridden by scripts
    defaults: Settings,
    map_settings: Settings,
    /// Upstream hooks the layers into the real `g_settings` hierarchy; here
    /// the fallback layer values are snapshotted at load time.
    global_fallback: Settings,
}

impl MapSettingsManager {
    pub fn new(map_meta_path: &str, global_settings: Option<&Settings>) -> Self {
        let mut global_fallback = Settings::new("");
        if let Some(g) = global_settings {
            // copy entries (strings and groups) from the global config as the
            // level-0 fallback
            for name in g.get_names() {
                let _ = global_fallback.copy_entry_from(&name, g);
            }
        }

        MapSettingsManager {
            mapgen_params: None,
            map_meta_path: map_meta_path.to_string(),
            defaults: Settings::new(""),
            map_settings: Settings::new("[end_of_params]"),
            global_fallback,
        }
    }

    pub fn get_map_setting(&self, name: &str) -> Option<String> {
        self.lookup(name).map(|(_, v)| v)
    }

    /// Resolve across layers: map_settings (2) > defaults (1) > global (0)
    fn lookup(&self, name: &str) -> Option<(u8, String)> {
        if let Some(v) = self.map_settings.get_no_ex(name) {
            return Some((2, v));
        }
        if let Some(v) = self.defaults.get_no_ex(name) {
            return Some((1, v));
        }
        self.global_fallback.get_no_ex(name).map(|v| (0, v))
    }

    pub fn get_noise_params(&self, name: &str, value_out: &mut NoiseParams) -> bool {
        // resolve across layers: map_settings (2) > defaults (1) > global (0)
        for layer in [&self.map_settings, &self.defaults, &self.global_fallback] {
            if layer.get_noise_params(name, value_out) {
                return true;
            }
        }
        false
    }

    /// Note: Map config becomes read-only after make_mapgen_params() gets
    /// called (i.e. mapgen_params is non-None). Attempts to set map config
    /// after params have been finalized will result in failure.
    pub fn set_map_setting(&mut self, name: &str, value: &str, override_meta: bool) -> bool {
        if self.mapgen_params.is_some() {
            return false;
        }

        if override_meta {
            self.map_settings.set(name, value);
        } else {
            self.defaults.set(name, value);
        }

        true
    }

    pub fn set_map_setting_noise_params(
        &mut self,
        name: &str,
        value: &NoiseParams,
        override_meta: bool,
    ) -> bool {
        if self.mapgen_params.is_some() {
            return false;
        }

        if override_meta {
            self.map_settings.set_noise_params(name, value);
        } else {
            self.defaults.set_noise_params(name, value);
        }

        true
    }

    pub fn load_map_meta(&mut self) -> bool {
        match std::fs::read_to_string(&self.map_meta_path) {
            Err(_) => false,
            Ok(content) => {
                if !self.map_settings.parse_config_lines(&content) {
                    eprintln!(
                        "loadMapMeta: Format error. '[end_of_params]' missing?"
                    );
                    return false;
                }
                true
            }
        }
    }

    pub fn save_map_meta(&mut self) -> bool {
        // If mapgen params haven't been created yet; abort
        let Some(params) = &self.mapgen_params else {
            eprintln!(
                "saveMapMeta: mapgen_params not present! Server startup was probably interrupted."
            );
            return false;
        };

        // Paths set up by subgames.cpp, but not in unittests
        let parent = std::path::Path::new(&self.map_meta_path)
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."));
        if let Err(e) = std::fs::create_dir_all(parent) {
            eprintln!("saveMapMeta: could not create dirs to {}: {}", self.map_meta_path, e);
            return false;
        }

        write_mapgen_params(params, &mut self.map_settings);

        match self.map_settings.update_config_object(&self.map_meta_path, 0) {
            (true, content) => {
                if std::fs::write(&self.map_meta_path, content).is_err() {
                    eprintln!("saveMapMeta: could not write {}", self.map_meta_path);
                    return false;
                }
                true
            }
            (false, _) => {
                eprintln!("saveMapMeta: could not write {}", self.map_meta_path);
                false
            }
        }
    }

    /// Finalizes and creates the mapgen params
    pub fn make_mapgen_params(&mut self) -> Option<&MapgenParams> {
        if self.mapgen_params.is_none() {
            let params = self.make_mapgen_params_copy()?;
            self.mapgen_params = Some(Box::new(params));
        }
        self.mapgen_params.as_deref()
    }

    /// Creates a copy of the mapgen params without making the manager immutable
    pub fn make_mapgen_params_copy(&self) -> Option<MapgenParams> {
        let (_, mg_name) = self.lookup("mg_name")?;
        let mut mgtype = MapgenType::from_name(&mg_name);
        if mgtype == MapgenType::Invalid {
            eprintln!(
                "EmergeManager: mapgen '{}' not valid; falling back to {}",
                mg_name, MAPGEN_DEFAULT_NAME
            );
            mgtype = MAPGEN_DEFAULT;
        }

        // Create our MapgenParams
        let mut params = create_mapgen_params(mgtype)?;

        params.mgtype = mgtype;

        // Load the rest of the mapgen params from our active settings
        // (base + virtual override). Because the settings manager layers must
        // behave like one flat settings object for readParams, build a merged
        // view honoring layer precedence.
        let merged = self.merged_settings();
        read_mapgen_params(&mut params, &merged);

        Some(params)
    }

    /// Flatten the layered settings into one view, honoring layer precedence
    /// (map_settings > defaults > global).
    fn merged_settings(&self) -> Settings {
        let mut merged = Settings::new("");
        for src in [&self.global_fallback, &self.defaults, &self.map_settings] {
            for name in src.get_names() {
                let _ = merged.copy_entry_from(&name, src);
            }
        }
        merged
    }
}

/// Test helper: expose whether a settings manager can be constructed from an
/// Arc (some waves prefer shared ownership).
pub type SharedMapSettingsManager = Arc<Mutex<MapSettingsManager>>;

pub fn share(mgr: MapSettingsManager) -> SharedMapSettingsManager {
    Arc::new(Mutex::new(mgr))
}

/// Unused-import guards (kept API-surface parity with upstream includes).
pub type _HierarchyAlias = SettingsHierarchy;
pub type _LayerAlias = SettingsLayer;
pub fn _v3f_guard(v: V3f) -> V3f {
    v
}
pub fn _rc_guard<T>(v: Rc<T>) -> Rc<T> {
    v
}
