// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
// Port of settings.h and settings.cpp.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::noise::{
    FlagDesc, InvalidNoiseParamsException, NoiseParams, NOISE_FLAG_DEFAULTS,
    FLAGDESC_NOISEPARAMS,
};
use crate::strfnd::BasicStrfnd;
use crate::string::{
    is_yes, itos, lowercase, mystof, mystoi, mystoi_clamped, read_flag_string,
    str_starts_with, str_to_v3f, stoi64, trim, write_flag_string, FlagDesc as StringFlagDesc,
};
use crate::vector::V3f;

pub const MULTILINE_MARKER: &str = "\"\"\"";

#[derive(Debug, Clone, PartialEq)]
pub struct SettingNotFoundException(pub String);

impl std::fmt::Display for SettingNotFoundException {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SettingNotFoundException: {}", self.0)
    }
}

impl std::error::Error for SettingNotFoundException {}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SettingsLayer {
    Defaults = 0,
    Game = 1,
    Global = 2,
}

pub type SharedSettings = Rc<RefCell<Settings>>;

#[derive(Default)]
pub struct SettingsHierarchy {
    layers: Vec<Option<SharedSettings>>,
}

impl SettingsHierarchy {
    pub fn new() -> Self {
        SettingsHierarchy { layers: Vec::new() }
    }

    pub fn get_layer(&self, layer: usize) -> Option<SharedSettings> {
        self.layers.get(layer).cloned().flatten()
    }

    fn get_parent(&self, layer: usize) -> Option<SharedSettings> {
        // iterate towards the origin (0) to find the next fallback layer
        (0..layer).rev().find_map(|i| self.layers.get(i).cloned().flatten())
    }

    fn on_layer_created(&mut self, layer: usize, obj: SharedSettings) {
        if self.layers.len() < layer + 1 {
            self.layers.resize(layer + 1, None);
        }
        if self.layers[layer].is_some() {
            panic!("Setting layer {} already exists", layer);
        }
        self.layers[layer] = Some(obj);
    }

    fn on_layer_removed(&mut self, layer: usize) {
        if layer < self.layers.len() {
            self.layers[layer] = None;
        }
    }
}

thread_local! {
    static G_HIERARCHY: RefCell<SettingsHierarchy> = RefCell::new(SettingsHierarchy::new());
    static S_FLAGS: RefCell<HashMap<String, &'static [StringFlagDesc]>> = RefCell::new(HashMap::new());
}

#[derive(Clone, Default)]
pub struct SettingsEntry {
    pub value: String,
    pub group: Option<SharedSettings>,
    pub is_group: bool,
}

pub struct Settings {
    pub(crate) m_settings: HashMap<String, SettingsEntry>,
    m_end_tag: String,
    m_hierarchy: bool,
    m_settingslayer: i32,
}

impl Settings {
    /// These functions operate on the global hierarchy!
    pub fn create_layer(sl: SettingsLayer, end_tag: &str) -> SharedSettings {
        let s = Rc::new(RefCell::new(Settings::with_layer(end_tag, true, sl as i32)));
        G_HIERARCHY.with(|h| h.borrow_mut().on_layer_created(sl as usize, s.clone()));
        s
    }

    pub fn get_layer(sl: SettingsLayer) -> Option<SharedSettings> {
        G_HIERARCHY.with(|h| h.borrow().get_layer(sl as usize))
    }

    /// Remove a layer from the global hierarchy and return it (upstream `delete`).
    pub fn delete_layer(sl: SettingsLayer) {
        let obj = G_HIERARCHY.with(|h| h.borrow_mut().on_layer_removed(sl as usize));
        drop(obj);
    }

    pub fn new(end_tag: &str) -> Self {
        Settings::with_layer(end_tag, false, -1)
    }

    fn with_layer(end_tag: &str, hierarchy: bool, settings_layer: i32) -> Self {
        Settings {
            m_settings: HashMap::new(),
            m_end_tag: end_tag.to_string(),
            m_hierarchy: hierarchy,
            m_settingslayer: settings_layer,
        }
    }

    fn get_parent(&self) -> Option<SharedSettings> {
        if !self.m_hierarchy {
            return None;
        }
        G_HIERARCHY.with(|h| h.borrow().get_parent(self.m_settingslayer as usize))
    }

    /***********************
     * Reading and writing *
     ***********************/

    /// Parse configuraton from text. Returns success.
    pub fn parse_config_lines(&mut self, text: &str) -> bool {
        let mut reader = LineReader::new(text);
        self.parse_config_lines_impl(&mut reader)
    }

    fn parse_config_lines_impl(&mut self, reader: &mut LineReader) -> bool {
        let mut name = String::new();
        let mut value = String::new();

        while let Some(line) = reader.next_line() {
            let event = self.parse_config_object(line, &mut name, &mut value);

            match event {
                SettingsParseEvent::None | SettingsParseEvent::Comment => {}
                SettingsParseEvent::Invalid => {}
                SettingsParseEvent::KvPair => {
                    self.m_settings.insert(
                        name.clone(),
                        SettingsEntry { value: value.clone(), group: None, is_group: false },
                    );
                }
                SettingsParseEvent::End => return true,
                SettingsParseEvent::Group => {
                    let mut group = Settings::new("}");
                    if !group.parse_config_lines_impl(reader) {
                        return false;
                    }
                    self.m_settings.insert(
                        name.clone(),
                        SettingsEntry {
                            value: String::new(),
                            group: Some(Rc::new(RefCell::new(group))),
                            is_group: true,
                        },
                    );
                }
                SettingsParseEvent::Multiline => {
                    let (value, lines) = Settings::get_multiline(reader);
                    self.m_settings.insert(
                        name.clone(),
                        SettingsEntry { value, group: None, is_group: false },
                    );
                    if lines == 0 {
                        return false;
                    }
                }
            }
        }

        // failure if end tag not found
        if self.m_end_tag.is_empty() {
            return true;
        }
        false
    }

    pub fn write_lines(&self, tab_depth: u32) -> String {
        let mut os = String::new();
        // upstream iterates an unordered_map; sort for deterministic output
        let mut keys: Vec<&String> = self.m_settings.keys().collect();
        keys.sort();
        for key in keys {
            let entry = &self.m_settings[key];
            Self::print_entry(&mut os, key, entry, tab_depth);
        }

        // For groups this must be "}" !
        if !self.m_end_tag.is_empty() {
            for _ in 0..tab_depth {
                os.push('\t');
            }
            os.push_str(&self.m_end_tag);
            os.push('\n');
        }
        os
    }

    fn print_entry(os: &mut String, name: &str, entry: &SettingsEntry, tab_depth: u32) {
        for _ in 0..tab_depth {
            os.push('\t');
        }

        if entry.is_group {
            os.push_str(name);
            os.push_str(" = {\n");
            if let Some(group) = &entry.group {
                os.push_str(&group.borrow().write_lines(tab_depth + 1));
            }
            // Closing bracket handled by writeLines
        } else {
            os.push_str(name);
            os.push_str(" = ");
            if entry.value.contains('\n') {
                os.push_str("\"\"\"\n");
                os.push_str(&entry.value);
                os.push_str("\n\"\"\"\n");
            } else {
                os.push_str(&entry.value);
                os.push('\n');
            }
        }
    }

    /// Updates configuration from text. Returns (was_modified, output).
    pub fn update_config_object(&mut self, input: &str, tab_depth: u32) -> (bool, String) {
        let mut reader = LineReader::new(input);
        let mut os = String::new();
        let was_modified = self.update_config_object_impl(&mut reader, &mut os, tab_depth);
        (was_modified, os)
    }

    fn update_config_object_impl(
        &mut self,
        reader: &mut LineReader,
        os: &mut String,
        tab_depth: u32,
    ) -> bool {
        let mut present_entries: std::collections::BTreeSet<String> = Default::default();
        let mut name = String::new();
        let mut value = String::new();
        let mut was_modified = false;
        let mut end_found = false;
        let mut last_line = String::new();

        // Add any settings that exist in the config file with the current value
        // in the object if existing
        while let Some(line) = reader.next_line() {
            last_line = line.to_string();
            let mut event = self.parse_config_object(line, &mut name, &mut value);

            match event {
                SettingsParseEvent::End => {
                    // Skip end tag. Append later.
                    end_found = true;
                }
                SettingsParseEvent::Multiline => {
                    let (ml, _lines) = Settings::get_multiline(reader);
                    value = ml;
                    event = SettingsParseEvent::KvPair;
                    self.handle_kvpair_update(line, &name, &value, true, tab_depth, os, &mut present_entries, &mut was_modified);
                }
                SettingsParseEvent::KvPair => {
                    self.handle_kvpair_update(line, &name, &value, false, tab_depth, os, &mut present_entries, &mut was_modified);
                }
                SettingsParseEvent::Group => {
                    let it = self.m_settings.get(&name).map(|e| (e.is_group, e.value.clone()));
                    match it {
                        Some((true, _)) => {
                            os.push_str(line);
                            os.push('\n');
                            if let Some(SettingsEntry { group: Some(group), .. }) =
                                self.m_settings.get_mut(&name).map(|e| {
                                    let e: &SettingsEntry = e;
                                    e.clone()
                                })
                            {
                                was_modified |= group
                                    .borrow_mut()
                                    .update_config_object_impl(reader, os, tab_depth + 1);
                            }
                            present_entries.insert(name.clone());
                        }
                        None => {
                            // Remove by skipping
                            was_modified = true;
                            let mut removed_group = Settings::new("}"); // Move reader to group end
                            let mut ss = String::new();
                            removed_group.update_config_object_impl(reader, &mut ss, tab_depth + 1);
                        }
                        Some((false, _)) => {
                            if let Some(entry) = self.m_settings.get(&name) {
                                Self::print_entry(os, &name, entry, tab_depth);
                            }
                            was_modified = true;
                            present_entries.insert(name.clone());
                        }
                    }
                }
                _ => {
                    os.push_str(line);
                    if !reader.at_eof() {
                        os.push('\n');
                    }
                }
            }
        }

        if !last_line.is_empty() && reader.at_eof() {
            os.push('\n');
        }

        // Add any settings in the object that don't exist in the config file yet
        let mut keys: Vec<String> = self.m_settings.keys().cloned().collect();
        keys.sort();
        for key in keys {
            if present_entries.contains(&key) {
                continue;
            }
            if let Some(entry) = self.m_settings.get(&key) {
                Self::print_entry(os, &key, entry, tab_depth);
            }
            was_modified = true;
        }

        // Append ending tag
        if !self.m_end_tag.is_empty() {
            os.push_str(&self.m_end_tag);
            os.push('\n');
            was_modified |= !end_found;
        }

        was_modified
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_kvpair_update(
        &self,
        line: &str,
        name: &str,
        value: &str,
        is_multiline: bool,
        tab_depth: u32,
        os: &mut String,
        present_entries: &mut std::collections::BTreeSet<String>,
        was_modified: &mut bool,
    ) {
        match self.m_settings.get(name) {
            None => {
                // Remove by skipping
                *was_modified = true;
            }
            Some(entry) if entry.is_group || entry.value != value => {
                Self::print_entry(os, name, entry, tab_depth);
                *was_modified = true;
                present_entries.insert(name.to_string());
            }
            Some(_) => {
                os.push_str(line);
                os.push('\n');
                if is_multiline {
                    os.push_str(value);
                    os.push('\n');
                    os.push_str(MULTILINE_MARKER);
                    os.push('\n');
                }
                present_entries.insert(name.to_string());
            }
        }
    }

    /***********
     * Getters *
     ***********/

    /// Internal: get a local entry clone, or fall back to parent.
    pub fn get_entry(&self, name: &str) -> Result<SettingsEntry, SettingNotFoundException> {
        if let Some(entry) = self.m_settings.get(name) {
            return Ok(entry.clone());
        }

        if let Some(parent) = self.get_parent() {
            return parent.borrow().get_entry(name);
        }

        Err(SettingNotFoundException(format!("Setting [{}] not found.", name)))
    }

    pub fn get_group(&self, name: &str) -> Result<SharedSettings, SettingNotFoundException> {
        let entry = self.get_entry(name)?;
        if !entry.is_group {
            return Err(SettingNotFoundException(format!(
                "Setting [{}] is not a group.",
                name
            )));
        }
        Ok(entry.group.unwrap_or_else(|| Rc::new(RefCell::new(Settings::new("")))))
    }

    /// getGroupNoEx equivalent: returns Some(group) if found and a group.
    pub fn get_group_no_ex(&self, name: &str) -> Option<SharedSettings> {
        self.get_group(name).ok()
    }

    pub fn get(&self, name: &str) -> Result<String, SettingNotFoundException> {
        let entry = self.get_entry(name)?;
        if entry.is_group {
            return Err(SettingNotFoundException(format!(
                "Setting [{}] is a group.",
                name
            )));
        }
        Ok(entry.value)
    }

    /// getNoEx equivalent
    pub fn get_no_ex(&self, name: &str) -> Option<String> {
        self.get(name).ok()
    }

    pub fn get_bool(&self, name: &str) -> Result<bool, SettingNotFoundException> {
        Ok(is_yes(&self.get(name)?))
    }

    pub fn get_u16(&self, name: &str) -> Result<u16, SettingNotFoundException> {
        Ok(mystoi_clamped(&self.get(name)?, 0, 65535) as u16)
    }

    pub fn get_s16(&self, name: &str) -> Result<i16, SettingNotFoundException> {
        Ok(mystoi_clamped(&self.get(name)?, -32768, 32767) as i16)
    }

    pub fn get_u32(&self, name: &str) -> Result<u32, SettingNotFoundException> {
        Ok(mystoi(&self.get(name)?) as u32)
    }

    pub fn get_s32(&self, name: &str) -> Result<i32, SettingNotFoundException> {
        Ok(mystoi(&self.get(name)?))
    }

    pub fn get_u64(&self, name: &str) -> Result<u64, SettingNotFoundException> {
        Ok(stoi64(&self.get(name)?) as u64)
    }

    pub fn get_float(&self, name: &str) -> Result<f32, SettingNotFoundException> {
        Ok(mystof(&self.get(name)?))
    }

    pub fn get_float_clamped(
        &self,
        name: &str,
        min: f32,
        max: f32,
    ) -> Result<f32, SettingNotFoundException> {
        let val = mystof(&self.get(name)?);
        Ok(crate::numeric::rangelim(val, min, max))
    }

    pub fn get_v2f(&self, name: &str) -> Result<crate::vector::V2f, SettingNotFoundException> {
        let v = self.get(name)?;
        let mut f = BasicStrfnd::new(&v);
        f.next("(");
        let x = mystof(&f.next(","));
        let y = mystof(&f.next(")"));
        Ok(crate::vector::V2f::new(x, y))
    }

    pub fn get_v3f(&self, name: &str) -> Result<Option<V3f>, SettingNotFoundException> {
        Ok(str_to_v3f(&self.get(name)?))
    }

    pub fn get_v3f_no_ex(&self, name: &str) -> Option<Option<V3f>> {
        self.get_v3f(name).ok()
    }

    pub fn get_flag_str(
        &self,
        name: &str,
        flagdesc: &[FlagDesc],
        mut flagmask: Option<&mut u32>,
    ) -> u32 {
        let mut flags: u32 = 0;

        // Read default value (if there is any)
        if let Some(parent) = self.get_parent() {
            flags = parent.borrow().get_flag_str(name, flagdesc, flagmask.as_deref_mut());
        }

        // Apply custom flags "on top"
        if self.m_settings.contains_key(name) {
            let value = self.get(name).unwrap_or_default();
            let mut mask_user = u32::MAX;
            let flags_user = if value.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                mask_user = u32::MAX;
                mystoi(&value) as u32 // Override default
            } else {
                read_flag_string(&value, flagdesc, Some(&mut mask_user))
            };

            flags &= !mask_user;
            flags |= flags_user;
            if let Some(m) = flagmask {
                *m |= mask_user;
            }
        }

        flags
    }

    pub fn get_flag_str_no_ex(&self, name: &str, flagdesc: Option<&[FlagDesc]>) -> Option<u32> {
        let flagdesc = match flagdesc {
            Some(fd) => fd,
            None => self.get_flag_desc_fallback(name)?,
        };

        Some(self.get_flag_str(name, flagdesc, None))
    }

    pub fn get_noise_params(
        &self,
        name: &str,
        np: &mut NoiseParams,
    ) -> bool {
        if self.get_noise_params_from_group(name, np) || self.get_noise_params_from_value(name, np)
        {
            return true;
        }
        if let Some(parent) = self.get_parent() {
            return parent.borrow().get_noise_params(name, np);
        }
        false
    }

    pub fn get_noise_params_from_value(&self, name: &str, np: &mut NoiseParams) -> bool {
        let value = match self.get_no_ex(name) {
            Some(v) => v,
            None => return false,
        };

        // Format: f32,f32,(f32,f32,f32),s32,s32,f32[,f32]
        let mut f = BasicStrfnd::new(&value);

        np.offset = mystof(&f.next(","));
        np.scale = mystof(&f.next(","));
        f.next("(");
        np.spread.x = mystof(&f.next(","));
        np.spread.y = mystof(&f.next(","));
        np.spread.z = mystof(&f.next(")"));
        f.next(",");
        np.seed = mystoi(&f.next(","));
        np.octaves = mystoi(&f.next(",")) as u16;
        np.persist = mystof(&f.next(","));

        let optional_params = f.next("");
        if !optional_params.is_empty() {
            np.lacunarity = mystof(&optional_params);
        }

        true
    }

    pub fn get_noise_params_from_group(&self, name: &str, np: &mut NoiseParams) -> bool {
        let group = match self.get_group_no_ex(name) {
            Some(g) => g,
            None => return false,
        };
        let group = group.borrow();

        np.offset = group.get_float_no_ex("offset").unwrap_or(np.offset);
        np.scale = group.get_float_no_ex("scale").unwrap_or(np.scale);

        if let Some(spread) = group.get_v3f_no_ex("spread").flatten() {
            np.spread = spread;
        }

        np.seed = group.get_s32_no_ex("seed").unwrap_or(np.seed);
        np.octaves = group.get_u16_no_ex("octaves").unwrap_or(np.octaves);
        np.persist = group.get_float_no_ex("persistence").unwrap_or(np.persist);
        np.lacunarity = group.get_float_no_ex("lacunarity").unwrap_or(np.lacunarity);

        np.flags = group
            .get_flag_str_no_ex("flags", Some(FLAGDESC_NOISEPARAMS))
            .unwrap_or(NOISE_FLAG_DEFAULTS);

        true
    }

    /// return all keys used in this object
    pub fn get_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.m_settings.keys().cloned().collect();
        names.sort();
        names
    }

    /// check if setting exists anywhere in the hierarchy
    pub fn exists(&self, name: &str) -> bool {
        if self.exists_local(name) {
            return true;
        }
        if let Some(parent) = self.get_parent() {
            return parent.borrow().exists(name);
        }
        false
    }

    /// check if setting exists in this object ("locally")
    pub fn exists_local(&self, name: &str) -> bool {
        self.m_settings.contains_key(name)
    }

    pub fn get_float_no_ex(&self, name: &str) -> Option<f32> {
        self.get_float(name).ok()
    }

    pub fn get_u16_no_ex(&self, name: &str) -> Option<u16> {
        self.get_u16(name).ok()
    }

    pub fn get_s16_no_ex(&self, name: &str) -> Option<i16> {
        self.get_s16(name).ok()
    }

    pub fn get_u32_no_ex(&self, name: &str) -> Option<u32> {
        self.get_u32(name).ok()
    }

    pub fn get_s32_no_ex(&self, name: &str) -> Option<i32> {
        self.get_s32(name).ok()
    }

    pub fn get_u64_no_ex(&self, name: &str) -> Option<u64> {
        self.get_u64(name).ok()
    }

    /***********
     * Setters *
     ***********/

    fn check_name_valid(name: &str) -> bool {
        if name.contains(['=', '"', '{', '}', '#']) {
            return false;
        }
        !name.chars().any(|c| c.is_whitespace())
    }

    fn check_value_valid(value: &str) -> bool {
        if str_starts_with(value, MULTILINE_MARKER, false)
            || value.contains(&format!("\n{}", MULTILINE_MARKER))
        {
            return false;
        }
        true
    }

    fn set_entry_raw(&mut self, name: &str, entry: SettingsEntry) -> bool {
        if !Self::check_name_valid(name) {
            return false;
        }
        if !entry.is_group && !Self::check_value_valid(&entry.value) {
            return false;
        }
        self.m_settings.insert(name.to_string(), entry);
        true
    }

    /// Copies one entry (string or group) from `src` into this object.
    /// Returns false if `src` has no such entry or the name is invalid.
    pub fn copy_entry_from(&mut self, name: &str, src: &Settings) -> bool {
        match src.m_settings.get(name) {
            Some(entry) => self.set_entry_raw(name, entry.clone()),
            None => false,
        }
    }

    pub fn set(&mut self, name: &str, value: &str) -> bool {
        self.set_entry_raw(
            name,
            SettingsEntry { value: value.to_string(), group: None, is_group: false },
        )
    }

    pub fn set_group(&mut self, name: &str, group: &Settings) -> bool {
        // Settings must own the group pointer; copy the source
        let mut copy = Settings::new("}");
        copy.m_settings = group.m_settings.clone();
        self.set_entry_raw(
            name,
            SettingsEntry {
                value: String::new(),
                group: Some(Rc::new(RefCell::new(copy))),
                is_group: true,
            },
        )
    }

    pub fn set_bool(&mut self, name: &str, value: bool) -> bool {
        self.set(name, if value { "true" } else { "false" })
    }

    pub fn set_s16(&mut self, name: &str, value: i16) -> bool {
        self.set(name, &itos(value as i32))
    }

    pub fn set_u16(&mut self, name: &str, value: u16) -> bool {
        self.set(name, &itos(value as i32))
    }

    pub fn set_s32(&mut self, name: &str, value: i32) -> bool {
        self.set(name, &itos(value))
    }

    pub fn set_u64(&mut self, name: &str, value: u64) -> bool {
        self.set(name, &value.to_string())
    }

    pub fn set_float(&mut self, name: &str, value: f32) -> bool {
        self.set(name, &crate::string::ftos(value))
    }

    pub fn set_v2f(&mut self, name: &str, value: crate::vector::V2f) -> bool {
        self.set(name, &format!("({},{})", value.x, value.y))
    }

    pub fn set_v3f(&mut self, name: &str, value: V3f) -> bool {
        self.set(name, &format!("({},{},{})", value.x, value.y, value.z))
    }

    pub fn set_flag_str(
        &mut self,
        name: &str,
        flags: u32,
        flagdesc: Option<&[FlagDesc]>,
        flagmask: u32,
    ) -> bool {
        let flagdesc = match flagdesc {
            Some(fd) => fd,
            None => match self.get_flag_desc_fallback(name) {
                Some(fd) => fd,
                None => return false, // Not found
            },
        };
        self.set(name, &write_flag_string(flags, flagdesc, flagmask))
    }

    pub fn set_noise_params(&mut self, name: &str, np: &NoiseParams) -> bool {
        let mut group = Settings::new("");

        group.set_float("offset", np.offset);
        group.set_float("scale", np.scale);
        group.set_v3f("spread", np.spread);
        group.set_s32("seed", np.seed);
        group.set_u16("octaves", np.octaves);
        group.set_float("persistence", np.persist);
        group.set_float("lacunarity", np.lacunarity);
        group.set_flag_str("flags", np.flags, Some(FLAGDESC_NOISEPARAMS), np.flags);

        self.set_entry_raw(
            name,
            SettingsEntry {
                value: String::new(),
                group: Some(Rc::new(RefCell::new(group))),
                is_group: true,
            },
        )
    }

    /// remove a setting
    pub fn remove(&mut self, name: &str) -> bool {
        self.m_settings.remove(name).is_some()
    }

    /*****************
     * Miscellaneous *
     *****************/

    pub fn set_default_flags(&mut self, name: &str, flagdesc: &'static [FlagDesc], flags: u32) {
        S_FLAGS.with(|s| {
            s.borrow_mut().insert(name.to_string(), flagdesc);
        });
        // upstream forwards to the SL_DEFAULTS layer
        if let Some(def) = Self::get_layer(SettingsLayer::Defaults) {
            def.borrow_mut()
                .set(name, &write_flag_string(flags, flagdesc, u32::MAX));
        } else {
            self.set(name, &write_flag_string(flags, flagdesc, u32::MAX));
        }
    }

    pub fn set_default(&mut self, name: &str, value: &str) -> bool {
        // upstream: forwards to the SL_DEFAULTS layer
        let def = Self::get_layer(SettingsLayer::Defaults);
        match def {
            Some(layer) => {
                // If this Settings object IS the defaults layer, set locally
                // (avoids double-borrow; upstream would call set on itself).
                if self.m_settingslayer == SettingsLayer::Defaults as i32 {
                    self.set(name, value)
                } else {
                    layer.borrow_mut().set(name, value)
                }
            }
            None => false,
        }
    }

    pub fn get_flag_desc_fallback(&self, name: &str) -> Option<&'static [FlagDesc]> {
        S_FLAGS.with(|s| s.borrow().get(name).copied())
    }

    fn parse_config_object<'l>(
        &self,
        line: &'l str,
        name: &mut String,
        value: &mut String,
    ) -> SettingsParseEvent {
        let trimmed_line = trim(line);

        if trimmed_line.is_empty() {
            return SettingsParseEvent::None;
        }
        if trimmed_line.starts_with('#') {
            return SettingsParseEvent::Comment;
        }
        if trimmed_line == self.m_end_tag {
            return SettingsParseEvent::End;
        }

        let pos = match trimmed_line.find('=') {
            Some(p) => p,
            None => return SettingsParseEvent::Invalid,
        };

        *name = trim(&trimmed_line[..pos]).to_string();
        *value = trim(&trimmed_line[pos + 1..]).to_string();

        if value == "{" {
            return SettingsParseEvent::Group;
        }
        if value == MULTILINE_MARKER {
            return SettingsParseEvent::Multiline;
        }

        SettingsParseEvent::KvPair
    }

    /// consume a multi-line setting from a reader
    /// (returns lines = 0 in case of error)
    fn get_multiline(reader: &mut LineReader) -> (String, usize) {
        let mut lines = 1usize;
        let mut value = String::new();

        while let Some(line) = reader.next_line() {
            lines += 1;
            if line == MULTILINE_MARKER {
                if !value.is_empty() {
                    value.pop(); // remove trailing \n
                }
                return (value, lines);
            }
            value.push_str(line);
            value.push('\n');
        }

        // Stream ended before marker
        (value, 0)
    }
}

/// Leak helper for flag descriptions stored in the static registry. The only
/// descriptions registered by the ported tests are 'static slices, so this
/// mirrors upstream's `const FlagDesc *` semantics.
#[derive(Debug, Clone, Copy, PartialEq)]
enum SettingsParseEvent {
    None,
    Invalid,
    Comment,
    KvPair,
    End,
    Group,
    Multiline,
}

struct LineReader<'a> {
    lines: Vec<&'a str>,
    pos: usize,
}

impl<'a> LineReader<'a> {
    fn new(text: &'a str) -> Self {
        LineReader { lines: text.lines().collect(), pos: 0 }
    }

    fn next_line(&mut self) -> Option<&'a str> {
        let l = self.lines.get(self.pos).copied();
        if l.is_some() {
            self.pos += 1;
        }
        l
    }

    fn at_eof(&self) -> bool {
        self.pos >= self.lines.len()
    }
}

/// Re-export for tests
pub use crate::noise::{NOISE_FLAG_ABSVALUE, NOISE_FLAG_EASED};

#[allow(unused_imports)]
use InvalidNoiseParamsException as _InvalidNoiseParamsExceptionKeep;
