// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2017-8 rubenwardy <rw@rubenwardy.com>
//
//! Rust port of src/itemstackmetadata.{h,cpp} on top of a local port of
//! SimpleMetadata (metadata.{h,cpp}); when the map-core metadata.rs lands,
//! this can be re-based onto it.

use std::collections::BTreeMap;

use crate::tool::{ToolCapabilities, WearBarParams};
use crate::wire::{Result, Writer};

const DESERIALIZE_START: u8 = 0x01;
const DESERIALIZE_KV_DELIM: u8 = 0x02;
const DESERIALIZE_PAIR_DELIM: u8 = 0x03;

const DESERIALIZE_START_STR: &str = "\x01";
const DESERIALIZE_KV_DELIM_STR: &str = "\x02";
const DESERIALIZE_PAIR_DELIM_STR: &str = "\x03";

const TOOLCAP_KEY: &str = "tool_capabilities";
const WEAR_BAR_KEY: &str = "wear_color";

/// Port of the SimpleMetadata parts used by ItemStackMetadata.
/// BTreeMap keeps a deterministic iteration order (the C++ StringMap is an
/// unordered_map whose order is unspecified).
#[derive(Debug, Clone, Default)]
pub struct ItemStackMetadata {
	pub(crate) stringvars: BTreeMap<String, String>,
	toolcaps_override: Option<ToolCapabilities>,
	wear_bar_override: Option<WearBarParams>,
	modified: bool,
}

fn sanitize_string(s: &mut String) {
	s.retain(|c| {
		c as u32 != DESERIALIZE_START as u32
			&& c as u32 != DESERIALIZE_KV_DELIM as u32
			&& c as u32 != DESERIALIZE_PAIR_DELIM as u32
	});
}

impl PartialEq for ItemStackMetadata {
	// C++ ItemStackMetadata equality compares the string map only (the
	// derived-override caches and the modified flag are not compared).
	fn eq(&self, other: &Self) -> bool {
		self.stringvars == other.stringvars
	}
}

impl ItemStackMetadata {
	pub fn new() -> Self {
		Self::default()
	}

	// --- SimpleMetadata interface ---

	pub fn clear(&mut self) {
		self.stringvars.clear();
		self.modified = true;
		self.update_tool_capabilities();
		self.update_wear_bar_params();
	}

	pub fn is_empty(&self) -> bool {
		self.stringvars.is_empty()
	}

	pub fn size(&self) -> usize {
		self.stringvars.len()
	}

	pub fn contains(&self, name: &str) -> bool {
		self.stringvars.contains_key(name)
	}

	pub fn get_string(&self, name: &str) -> String {
		self.stringvars.get(name).cloned().unwrap_or_default()
	}

	/// `getStrings()`: full copy of the string map (including the "" key).
	pub fn get_strings(&self) -> BTreeMap<String, String> {
		self.stringvars.clone()
	}

	/// SimpleMetadata::setString
	pub fn set_string(&mut self, name: &str, var: &str) -> bool {
		let mut clean_name = name.to_string();
		let mut clean_var = var.to_string();
		sanitize_string(&mut clean_name);
		sanitize_string(&mut clean_var);

		let result = if clean_var.is_empty() {
			let erased = self.stringvars.remove(&clean_name).is_some();
			if !erased {
				return false;
			}
			true
		} else {
			match self.stringvars.get(&clean_name) {
				Some(existing) if *existing == clean_var => false,
				_ => {
					self.stringvars.insert(clean_name.clone(), clean_var.clone());
					true
				}
			}
		};
		self.modified = true;

		if clean_name == TOOLCAP_KEY {
			self.update_tool_capabilities();
		} else if clean_name == WEAR_BAR_KEY {
			self.update_wear_bar_params();
		}
		result
	}

	pub fn is_modified(&self) -> bool {
		self.modified
	}

	pub fn set_modified(&mut self, v: bool) {
		self.modified = v;
	}

	// --- ItemStackMetadata extensions ---

	/// ItemStackMetadata::serialize
	pub fn serialize(&self, os: &mut Writer) {
		let mut os2 = String::new();
		os2.push_str(DESERIALIZE_START_STR);
		for (name, value) in &self.stringvars {
			if !name.is_empty() || !value.is_empty() {
				os2.push_str(name);
				os2.push_str(DESERIALIZE_KV_DELIM_STR);
				os2.push_str(value);
				os2.push_str(DESERIALIZE_PAIR_DELIM_STR);
			}
		}
		let encoded = crate::wire::serialize_json_string_if_needed(&os2);
		os.raw(encoded.as_bytes());
	}

	/// ItemStackMetadata::deSerialize
	pub fn de_serialize(&mut self, is: &mut crate::wire::TextCursor<'_>) -> Result<()> {
		let input = is.json_string_if_needed()?;

		self.stringvars.clear();

		if !input.is_empty() {
			let bytes = input.as_bytes();
			if bytes[0] == DESERIALIZE_START {
				// Strfnd fnd(in); fnd.to(1); pairs separated by \x02 / \x03
				// Each pair is terminated by \x03; drop the trailing one.
				let rest = if bytes[bytes.len() - 1] == DESERIALIZE_PAIR_DELIM as u8 {
					&bytes[1..bytes.len() - 1]
				} else {
					&bytes[1..]
				};
				for pair in rest.split(|b| *b == DESERIALIZE_PAIR_DELIM as u8) {
					let mut it = pair.splitn(2, |b| *b == DESERIALIZE_KV_DELIM as u8);
					let name = it.next().unwrap_or(&[]);
					let var = it.next().unwrap_or(&[]);
					self.stringvars.insert(
						String::from_utf8_lossy(name).into_owned(),
						String::from_utf8_lossy(var).into_owned(),
					);
				}
			} else {
				// BACKWARDS COMPATIBILITY
				self.stringvars.insert(String::new(), input);
			}
		}
		self.modified = true;
		self.update_tool_capabilities();
		self.update_wear_bar_params();
		Ok(())
	}

	fn update_tool_capabilities(&mut self) {
		if self.contains(TOOLCAP_KEY) {
			let mut caps = ToolCapabilities::default();
			caps.deserialize_json(&self.get_string(TOOLCAP_KEY));
			self.toolcaps_override = Some(caps);
		} else {
			self.toolcaps_override = None;
		}
	}

	pub fn set_tool_capabilities(&mut self, caps: &ToolCapabilities) {
		let mut os = Writer::new();
		caps.serialize_json(&mut os);
		self.set_string(TOOLCAP_KEY, &String::from_utf8_lossy(os.as_slice()));
	}

	pub fn clear_tool_capabilities(&mut self) {
		self.set_string(TOOLCAP_KEY, "");
	}

	pub fn get_tool_capabilities_override(&self) -> Option<&ToolCapabilities> {
		self.toolcaps_override.as_ref()
	}

	fn update_wear_bar_params(&mut self) {
		if self.contains(WEAR_BAR_KEY) {
			self.wear_bar_override = WearBarParams::deserialize_json(&self.get_string(WEAR_BAR_KEY));
		} else {
			self.wear_bar_override = None;
		}
	}

	pub fn set_wear_bar_params(&mut self, params: &WearBarParams) {
		let mut os = Writer::new();
		params.serialize_json(&mut os);
		self.set_string(WEAR_BAR_KEY, &String::from_utf8_lossy(os.as_slice()));
	}

	pub fn clear_wear_bar_params(&mut self) {
		self.set_string(WEAR_BAR_KEY, "");
	}

	pub fn get_wear_bar_param_override(&self) -> Option<&WearBarParams> {
		self.wear_bar_override.as_ref()
	}
}
