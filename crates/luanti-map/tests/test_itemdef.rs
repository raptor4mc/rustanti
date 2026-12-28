#![allow(clippy::field_reassign_with_default)]
// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
//
// Tests may unwrap/expect; the workspace lint deny applies to lib code only.
#![allow(clippy::unwrap_used, clippy::expect_used)]

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
//
//! Byte-exact tests for ItemDefinition wire v6 serialization, including the
//! pv<=43 place_param2 quirk and the pv<51 ItemImageDef animation quirk.

use luanti_irr::SColor;
use luanti_map::itemdef::V3f;
use luanti_map::tileanimation::{TileAnimationParams, TileAnimationType};
use luanti_map::itemdef::{ItemDefManagerLike, ItemImageDef, ItemDefinition, TouchInteractionMode};
use luanti_map::tool::{BlendMode, ToolCapabilities, WearBarParams};
use luanti_map::wire::{Reader, Writer};

fn serialize(def: &ItemDefinition, pv: u16) -> Vec<u8> {
	let mut os = Writer::new();
	def.serialize(&mut os, pv);
	os.into_inner()
}

fn deserialize(data: &[u8], pv: u16) -> ItemDefinition {
	let mut is = Reader::new(data);
	let mut def = ItemDefinition::default();
	def.de_serialize(&mut is, pv).expect("deSerialize failed");
	def
}

/// A default ItemDefinition serialized with protocol_version = 44.
/// Buffer computed byte by byte against ItemDefinition::serialize (v6).
#[test]
fn test_itemdef_wire_v6_default_pv44() {
	let def = ItemDefinition::default();
	let data = serialize(&def, 44);

	let f1 = |x: f32| x.to_be_bytes();
	let expected: Vec<u8> = [
		&[0x06u8][..],           // version 6
		&[0x00],                 // type = ITEM_NONE
		&[0x00, 0x00],           // name ""
		&[0x00, 0x00],           // description ""
		&[0x00, 0x00],           // inventory_image ""
		&[0x00, 0x00],           // wield_image ""
		&f1(1.0), &f1(1.0), &f1(1.0), // wield_scale v3f32
		&[0x00, 0x63],           // stack_max = 99 (s16 BE)
		&[0x00],                 // usable = false
		&[0x00],                 // liquids_pointable = false
		&[0x00, 0x00],           // tool_capabilities (empty string16)
		&[0x00, 0x00],           // groups count = 0
		&[0x00, 0x00],           // node_placement_prediction ""
		&[0x00, 0x00],           // sound_place name ""
		&f1(1.0), &f1(1.0), &f1(0.0), // gain, pitch, fade
		&[0x00, 0x00],           // sound_place_failed name ""
		&f1(1.0), &f1(1.0), &f1(0.0),
		&f1(-1.0),               // range = -1
		&[0x00, 0x00],           // palette_image ""
		&[0xff, 0xff, 0xff, 0xff], // color ARGB8 (writeU32 BE)
		&[0x00, 0x00],           // inventory_overlay ""
		&[0x00, 0x00],           // wield_overlay ""
		&[0x00, 0x00],           // short_description ""
		// (protocol_version <= 43 block skipped at pv=44)
		&[0x00, 0x00],           // sound_use name ""
		&f1(1.0), &f1(1.0), &f1(0.0),
		&[0x00, 0x00],           // sound_use_air name ""
		&f1(1.0), &f1(1.0), &f1(0.0),
		&[0x00],                 // "have param2" = false
		&[0x00],                 // wallmounted_rotate_vertical = false
		&[0x02, 0x02, 0x02],     // touch_interaction: all USER (2)
		&[0x00, 0x00],           // pointabilities (empty string16)
		&[0x00],                 // "have wear bar params" = false
	]
	.concat();

	assert_eq!(data.len(), expected.len(), "len mismatch: got {} bytes", data.len());
	assert_eq!(data, expected);

	// round-trip
	let back = deserialize(&data, 44);
	assert_eq!(back, def);
}

/// A fully populated definition round-trips at pv=51 (with animation data,
/// tool capabilities, pointabilities and wear bar params).
#[test]
fn test_itemdef_wire_v6_full_pv51_roundtrip() {
	let mut def = ItemDefinition::default();
	def.type_ = luanti_map::itemdef::ItemType::Tool;
	def.name = "default:sword_steel".to_string();
	def.description = "Steel Sword".to_string();
	def.short_description = "Steel Sword".to_string();
	def.inventory_image = ItemImageDef {
		name: "default_tool_steelsword.png".to_string(),
		animation: TileAnimationParams::default(),
	};
	def.wield_image = ItemImageDef {
		name: "w.png".to_string(),
		animation: TileAnimationParams {
			type_: TileAnimationType::Sheet2D,
			sheet_2d: Some((2, 2, 0.5)),
			..Default::default()
		},
	};
	def.wield_scale = V3f::new(1.5, 1.5, 1.0);
	def.stack_max = 1;
	def.usable = true;
	def.liquids_pointable = false;

	let mut tc = ToolCapabilities::default();
	tc.full_punch_interval = 0.9;
	tc.max_drop_level = 2;
	tc.punch_attack_uses = 17;
	let mut cap = luanti_map::tool::ToolGroupCap::default();
	cap.uses = 30;
	cap.maxlevel = 2;
	cap.times = vec![(1, 1.5), (3, 0.7)];
	tc.groupcaps.insert("cracky".to_string(), cap);
	tc.damage_groups.insert("fleshy".to_string(), 4);
	def.tool_capabilities = Some(tc);

	def.groups.insert("sword".to_string(), 1);

	def.node_placement_prediction = String::new();
	def.sound_place = luanti_map::sound_spec::SoundSpec {
        name: "default_place_node".to_string(),
        gain: 0.5,
        ..Default::default()
    };
	def.range = 4.5;
	def.palette_image = String::new();
	def.color = SColor::argb(0xff, 0xff, 0xff, 0xff);
	def.place_param2 = Some(7);
	def.wallmounted_rotate_vertical = true;
	def.touch_interaction = luanti_map::itemdef::TouchInteraction {
		pointed_nothing: TouchInteractionMode::LongDigShortPlace,
		pointed_node: TouchInteractionMode::ShortDigLongPlace,
		pointed_object: TouchInteractionMode::User,
	};

	let mut wbp = WearBarParams::new(
		vec![(0.0, SColor::argb(255, 0, 0, 0)), (1.0, SColor::argb(255, 0, 255, 0))],
		BlendMode::Linear,
	);
	let _ = &mut wbp;
	def.wear_bar_params = Some(wbp);

	let data = serialize(&def, 51);
	let back = deserialize(&data, 51);
	assert_eq!(back, def);
}

/// pv <= 43 quirk: place_param2 is written as a plain byte after
/// short_description, where 0 means "no prediction".
#[test]
fn test_itemdef_wire_v6_pv43_place_param2_quirk() {
	// With a param2 value: written both in the legacy slot and the >=43 slot
	let mut def = ItemDefinition::default();
	def.place_param2 = Some(9);
	let data = serialize(&def, 43);

	// The legacy slot byte must be 9
	// (short_description "" == 2 bytes 00 00, then 0x09)
	let mut is = Reader::new(&data);
	let mut back = ItemDefinition::default();
	back.de_serialize(&mut is, 43).expect("deSerialize failed");
	assert_eq!(back.place_param2, Some(9));

	// With no param2: legacy slot writes 0, and deserialization maps 0 back
	// to None ("assume disabled prediction")
	let def = ItemDefinition::default();
	let data = serialize(&def, 43);
	let mut is = Reader::new(&data);
	let mut back = ItemDefinition::default();
	back.de_serialize(&mut is, 43).expect("deSerialize failed");
	assert_eq!(back.place_param2, None);
	assert_eq!(back, def);

	// At pv = 44 the legacy slot is absent; Some(9) still round-trips via
	// the "have param2" byte.
	let mut def = ItemDefinition::default();
	def.place_param2 = Some(9);
	let data = serialize(&def, 44);
	let mut is = Reader::new(&data);
	let mut back = ItemDefinition::default();
	back.de_serialize(&mut is, 44).expect("deSerialize failed");
	assert_eq!(back.place_param2, Some(9));
}

/// pv < 51 quirk: ItemImageDef sends only the first frame of an animated
/// texture instead of name + animation bytes.
#[test]
fn test_itemdef_wire_v6_image_animation_pv51_quirk() {
	let mut def = ItemDefinition::default();
	def.inventory_image = ItemImageDef {
		name: "tex.png".to_string(),
		animation: TileAnimationParams {
			type_: TileAnimationType::VerticalFrames,
			vertical_frames: Some((1, 2, 3.0)),
			..Default::default()
		},
	};

	// pv=50: "[combine:1x2:0,0=tex.png", no animation bytes
	let data = serialize(&def, 50);
	let expected_name = "[combine:1x2:0,0=tex.png";
	let expected: Vec<u8> = [
		&[0x06u8][..],
		&[0x00],                       // type
		&[0x00, 0x00],                 // name
		&[0x00, 0x00],                 // description
		&[(expected_name.len() as u16).to_be_bytes().as_slice(), expected_name.as_bytes()]
			.concat()[..],
		&[0x00, 0x00],                 // wield_image ""
	]
	.concat();
	assert_eq!(&data[..expected.len()], &expected[..]);

	let mut is = Reader::new(&data);
	let mut back = ItemDefinition::default();
	back.de_serialize(&mut is, 50).expect("deSerialize failed");
	assert_eq!(back.inventory_image.name, expected_name);
	assert_eq!(back.inventory_image.animation.type_, TileAnimationType::None);

	// pv=51: name + animation bytes (type=1, w=1, h=2, length=3.0)
	let data = serialize(&def, 51);
	let mut is = Reader::new(&data);
	let mut back = ItemDefinition::default();
	back.de_serialize(&mut is, 51).expect("deSerialize failed");
	assert_eq!(back.inventory_image.name, "tex.png");
	assert_eq!(back.inventory_image.animation.type_, TileAnimationType::VerticalFrames);
	assert_eq!(
		back.inventory_image.animation.vertical_frames,
		Some((1, 2, 3.0))
	);

	// exact animation bytes after the name string16
	let anim = [
		&[0x01u8][..],             // TAT_VERTICAL_FRAMES
		&[0x00, 0x01],             // aspect_w = 1 (u16 BE)
		&[0x00, 0x02],             // aspect_h = 2 (u16 BE)
		&3.0f32.to_be_bytes()[..], // length (f32 BE)
	]
	.concat();
	assert!(data.windows(anim.len()).any(|w| w == anim));
}

/// unsupported versions are rejected
#[test]
fn test_itemdef_wire_v6_version_check() {
	// version < 6 -> SerializationError
	let mut is = Reader::new(&[5u8, 0, 0, 0]);
	let mut def = ItemDefinition::default();
	let res = def.de_serialize(&mut is, 44);
	assert!(res.is_err());
}

/// ToolCapabilities wire round-trip (version 5, pv >= 38), byte-exact.
#[test]
fn test_toolcapabilities_wire_v5() {
	let mut tc = ToolCapabilities::default();
	tc.full_punch_interval = 1.4;
	tc.max_drop_level = 1;
	tc.punch_attack_uses = 0;
	let mut cap = luanti_map::tool::ToolGroupCap::default();
	cap.uses = 20;
	cap.maxlevel = 1;
	cap.times = vec![(1, 2.0)];
	tc.groupcaps.insert("crumbly".to_string(), cap);
	tc.damage_groups.insert("fleshy".to_string(), 2);

	let mut os = Writer::new();
	tc.serialize(&mut os, 38);
	let data = os.into_inner();

	let expected: Vec<u8> = [
		&[0x05u8],                     // version 5 (pv >= 38)
		&1.4f32.to_be_bytes()[..],     // full_punch_interval (f32 BE)
		&[0x00, 0x01],                 // max_drop_level = 1 (s16 BE)
		&[0x00, 0x00, 0x00, 0x01],     // groupcaps count = 1 (u32 BE)
		&[0x00, 0x07],                 // len("crumbly") (string16 BE)
		b"crumbly".as_slice(),
		&[0x00, 0x14],                 // uses = 20 (s16 BE)
		&[0x00, 0x01],                 // maxlevel = 1 (s16 BE)
		&[0x00, 0x00, 0x00, 0x01],     // times count = 1 (u32 BE)
		&[0x00, 0x01],                 // level = 1 (s16 BE)
		&2.0f32.to_be_bytes()[..],     // time (f32 BE)
		&[0x00, 0x00, 0x00, 0x01],     // damage_groups count = 1 (u32 BE)
		&[0x00, 0x06],                 // len("fleshy") (string16 BE)
		b"fleshy".as_slice(),
		&[0x00, 0x02],                 // rating = 2 (s16 BE)
		&[0x00, 0x00],                 // punch_attack_uses = 0 (u16 BE, pv>=38)
	]
	.concat();

	assert_eq!(data, expected);

	let mut is = Reader::new(&data);
	let mut back = ToolCapabilities::default();
	back.de_serialize(&mut is).expect("deSerialize failed");
	assert_eq!(back, tc);

	// pv = 37 -> version byte 4 and no punch_attack_uses
	let mut os = Writer::new();
	tc.serialize(&mut os, 37);
	let data = os.into_inner();
	assert_eq!(data[0], 4);
	assert_eq!(data.len(), expected.len() - 2);
}

/// WearBarParams wire round-trip, byte-exact.
#[test]
fn test_wear_bar_params_wire() {
	let wbp = WearBarParams::new(
		vec![(0.0, SColor::argb(255, 255, 0, 0)), (0.5, SColor::argb(255, 0, 255, 0))],
		BlendMode::Linear,
	);

	let mut os = Writer::new();
	wbp.serialize(&mut os);
	let data = os.into_inner();

	let expected: Vec<u8> = [
		&[0x01u8][..],                 // version
		&[0x01],                       // blend = linear
		&[0x00, 0x02],                 // 2 stops (u16 BE)
		&0.0f32.to_be_bytes()[..],
		&[0xff, 0xff, 0x00, 0x00],     // color 0xFFFF0000 as u32 BE
		&0.5f32.to_be_bytes()[..],     // 0.5 = 0x3F000000
		&[0xff, 0x00, 0xff, 0x00],     // color 0xFF00FF00 as u32 BE
	]
	.concat();
	assert_eq!(data, expected);

	let mut is = Reader::new(&data);
	let back = WearBarParams::de_serialize(&mut is).expect("deSerialize failed");
	assert_eq!(back, wbp);

	// invalid: version 2
	let mut is = Reader::new(&[2u8]);
	assert!(WearBarParams::de_serialize(&mut is).is_err());
	// invalid: zero stops
	let mut is = Reader::new(&[1u8, 0, 0, 0]);
	assert!(WearBarParams::de_serialize(&mut is).is_err());
	// invalid: key out of range
	let mut bad = Vec::new();
	bad.extend_from_slice(&[1u8, 0, 1, 0]);
	bad.extend_from_slice(&1.5f32.to_be_bytes());
	bad.extend_from_slice(&[0xff, 0, 0, 0]);
	let mut is = Reader::new(&bad);
	assert!(WearBarParams::de_serialize(&mut is).is_err());
}

/// ItemDefManager wire round-trip (version 0): defs wrapped in string16s.
#[test]
fn test_itemdef_manager_wire_roundtrip() {
	use luanti_map::itemdef::ItemDefManager;

	let mut mgr = ItemDefManager::new();
	let mut def = ItemDefinition::default();
	def.type_ = luanti_map::itemdef::ItemType::Node;
	def.name = "default:stone".to_string();
	mgr.register_item(&def);
	mgr.register_alias("StonesRUs", "default:stone");

	let mut os = Writer::new();
	luanti_map::itemdef::ItemDefManagerLike::serialize(&mgr, &mut os, 44);
	let data = os.into_inner();

	// header: version 0, count 4 builtins + 1 = 5 (u16 BE)
	assert_eq!(&data[..3], &[0x00, 0x00, 0x05][..]);

	let mut is = Reader::new(&data);
	let mut back = ItemDefManager::new();
	back.de_serialize(&mut is, 44).expect("deSerialize failed");

	assert!(back.is_known("default:stone"));
	assert_eq!(back.get_alias("StonesRUs"), "default:stone");
	// alias resolution through get()
	assert_eq!(back.get("StonesRUs").name, "default:stone");
	// unknown falls back to the "unknown" builtin
	assert_eq!(back.get("nonexistent").name, "unknown");
	assert!(!back.is_known("nonexistent"));

	// all builtins present
	for name in ["", "unknown", "air", "ignore"] {
		assert!(back.is_known(name), "missing builtin {}", name);
	}
	// hand has tool capabilities
	assert!(back.get("").tool_capabilities.is_some());

	let mut all = back.get_all();
	all.sort();
	assert!(all.contains(&"default:stone".to_string()));
	assert!(all.contains(&"StonesRUs".to_string()));
}
