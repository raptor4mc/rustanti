#![allow(clippy::field_reassign_with_default, unused_imports)]
// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
//
// Tests may unwrap/expect; the workspace lint deny applies to lib code only.
#![allow(clippy::unwrap_used, clippy::expect_used)]

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
//! Port of upstream unittest/test_inventory.cpp plus byte-exact
//! itemstring round-trip tests.

use luanti_map::inventory::{Inventory, ItemStack};
use luanti_map::itemdef::{ItemDefManager, ItemDefinition, ItemDefManagerLike, ItemType};

fn make_idef() -> ItemDefManager {
	ItemDefManager::new()
}

fn deser(s: &str, idef: &ItemDefManager) -> ItemStack {
	let mut stack = ItemStack::default();
	stack.de_serialize_str(s, Some(idef)).expect("deSerialize failed");
	stack
}

/// TestInventory::testItemStack
#[test]
fn test_item_stack() {
	let mut widef = make_idef();

	// Craftitem / Node
	{
		let idef = &widef;
		let stack = deser("foo:bar_baz", idef);

		assert_eq!(stack.name, "foo:bar_baz");
		assert_eq!(stack.count, 1);
		assert_eq!(stack.wear, 0);

		// Surplus spaces are NOT ignored. Count defaults to 1. "10" goes
		// nowhere.
		let stack = deser("foo:bar_baz   10", idef);

		assert_eq!(stack.name, "foo:bar_baz");
		assert_eq!(stack.count, 1);
		assert_eq!(stack.wear, 0);
	}

	// Tool
	{
		let mut def = ItemDefinition::default();
		def.name = "foo:bar_tool".to_string();
		def.type_ = ItemType::Tool;
		widef.register_item(&def);

		let idef = &widef;
		let stack = deser("foo:bar_tool 10 4321", idef);

		assert_eq!(stack.name, "foo:bar_tool");
		assert_eq!(stack.count, 1); // tools cannot stack
		assert_eq!(stack.wear, 4321);

		widef.unregister_item(&def.name);
	}

	// Obscurities
	{
		let idef = &widef;
		// Unsigned underflow
		let stack = deser("foo:negative -6 -4321", idef);

		assert_eq!(stack.count as u32, u16::MAX as u32 - 6 + 1);
		assert_eq!(stack.wear as u32, u16::MAX as u32 - 4321 + 1);

		// Unsigned overflow
		let stack = deser("foo:overflow 65537 65538", idef);

		assert_eq!(stack.count, 1);
		assert_eq!(stack.wear, 2);
	}
}

const SERIALIZED_INVENTORY_IN: &str = concat!(
	"List 0 10\n",
	"Width 3\n",
	"Empty\n",
	"Empty\n",
	"Item default:cobble 61\n",
	"Empty\n",
	"Empty\n",
	"Item default:dirt 71\n",
	"Empty\n",
	"Item default:dirt 99\n",
	"Item default:cobble 38\n",
	"Empty\n",
	"EndInventoryList\n",
	"List abc 1\n",
	"Item default:stick 3\n",
	"Width 0\n",
	"EndInventoryList\n",
	"EndInventory\n",
);

const SERIALIZED_INVENTORY_OUT: &str = concat!(
	"List main 10\n",
	"Width 5\n",
	"Empty\n",
	"Empty\n",
	"Item default:cobble 61\n",
	"Empty\n",
	"Empty\n",
	"Item default:dirt 71\n",
	"Empty\n",
	"Item default:dirt 99\n",
	"Item default:cobble 38\n",
	"Empty\n",
	"EndInventoryList\n",
	"List abc 1\n",
	"Width 0\n",
	"Item default:stick 3\n",
	"EndInventoryList\n",
	"EndInventory\n",
);

const SERIALIZED_INVENTORY_INC: &str =
	concat!("KeepList main\n", "KeepList abc\n", "EndInventory\n");

/// TestInventory::testSerializeDeserialize
#[test]
fn test_serialize_deserialize() {
	let idef = make_idef();
	let mut inv = Inventory::new();
	let mut is = luanti_map::wire::TextCursor::new(SERIALIZED_INVENTORY_IN.as_bytes());

	inv.de_serialize(&mut is, Some(&idef)).expect("deSerialize failed");
	assert!(inv.get_list("0").is_some());
	assert!(inv.get_list("main").is_none());

	inv.get_list_mut("0").expect("list 0").set_name("main");
	assert!(inv.get_list("0").is_none());
	assert!(inv.get_list("main").is_some());
	assert_eq!(
		inv.get_list("main").expect("list main").get_width(),
		3
	);

	inv.get_list_mut("main").expect("list main").set_width(5);
	let mut inv_os = luanti_map::wire::Writer::new();
	inv.serialize(&mut inv_os, false);
	assert_eq!(
		String::from_utf8_lossy(inv_os.as_slice()),
		SERIALIZED_INVENTORY_OUT
	);

	inv.set_modified(false);
	let mut inv_os = luanti_map::wire::Writer::new();
	inv.serialize(&mut inv_os, true);
	assert_eq!(
		String::from_utf8_lossy(inv_os.as_slice()),
		SERIALIZED_INVENTORY_INC
	);

	let leftover = inv
		.get_list_mut("main")
		.expect("list main")
		.take_item_at(7, 99 - 12);
	let wanted = ItemStack::new("default:dirt", 99 - 12, 0, &idef);
	assert_eq!(leftover, wanted);
	let leftover = inv.get_list("main").expect("list main").get_item(7).expect("item 7");
	let mut wanted = ItemStack::new("default:dirt", 99 - 12, 0, &idef);
	wanted.count = 12;
	assert_eq!(*leftover, wanted);
}

// ---------------------------------------------------------------------------
// Byte-exact ItemStack itemstring round-trips (hand-computed buffers)
// ---------------------------------------------------------------------------

#[test]
fn test_itemstring_bytes() {
	let idef = make_idef();

	// Name only -> "default:stone" (13 bytes, no count part)
	assert_eq!("default:stone", ItemStack::new("default:stone", 1, 0, &idef).get_item_string(true));
	let s = ItemStack::default();
	assert_eq!("", s.get_item_string(true));

	// count part: "default:stone 57"
	assert_eq!(
		"default:stone 57",
		ItemStack::new("default:stone", 57, 0, &idef).get_item_string(true)
	);

	// wear part: "default:sword 1 234"
	assert_eq!(
		"default:sword 1 234",
		ItemStack::new("default:sword", 1, 234, &idef).get_item_string(true)
	);

	// metadata part: name + count + wear + "\x01key\x02value\x03" json-escaped
	// '\x01' is a control char, so the whole thing is JSON-quoted:
	// "default:x 2 42 \"\u0001key\u0002value\u0003\""
	let mut stack = ItemStack::new("default:x", 2, 42, &idef);
	stack.metadata.set_string("key", "value");
	let s = stack.get_item_string(true);
	assert_eq!("default:x 2 42 \"\\u0001key\\u0002value\\u0003\"", s);

	// round-trip
	let back = deser(&s, &idef);
	assert_eq!(stack, back);

	// simple metadata without special chars stays raw:
	// inner "\x01k\x02v\x03" starts with \x01 => still JSON escaped
	// (always, because of the \x01 prefix)
	let mut stack2 = ItemStack::new("default:y", 1, 0, &idef);
	stack2.metadata.set_string("a b", "c"); // space forces json escaping of value
	let s2 = stack2.get_item_string(true);
	// parts=4: count and wear are written even when default
	assert!(s2.starts_with("default:y 1 0 \"\\u0001a b\\u0002c\\u0003\""), "{}", s2);
	let back2 = deser(&s2, &idef);
	assert_eq!(stack2, back2);

	// json-escaped name with spaces round-trips
	let s3 = "\"default:item with spaces\" 5";
	let st3 = deser(s3, &idef);
	assert_eq!(st3.name, "default:item with spaces");
	assert_eq!(st3.count, 5);
	assert_eq!(st3.get_item_string(false), "\"default:item with spaces\" 5");
}

#[test]
fn test_itemstring_legacy() {
	let idef = make_idef();

	// NodeItem legacy with quoted name
	let st = deser("NodeItem \"default:stone\" 5", &idef);
	assert_eq!(st.name, "default:stone");
	assert_eq!(st.count, 5);
	assert_eq!(st.wear, 0);

	// tool legacy
	let st = deser("ToolItem \"default:sword\" 123", &idef);
	assert_eq!(st.name, "default:sword");
	assert_eq!(st.count, 1);
	assert_eq!(st.wear, 123);

	// MaterialItem2: legacy id 0x80a = default:cobble, count 13
	let st = deser("MaterialItem2 2058 13", &idef);
	assert_eq!(st.name, "default:cobble");
	assert_eq!(st.count, 13);

	// MaterialItem: old v19 id 18 -> translated (0x80a) -> default:cobble
	let st = deser("MaterialItem 18 7", &idef);
	assert_eq!(st.name, "default:cobble");
	assert_eq!(st.count, 7);

	// MaterialItem: old v19 id 1 -> CONTENT_GRASS (0x800) -> dirt_with_grass
	let st = deser("MaterialItem 1 2", &idef);
	assert_eq!(st.name, "default:dirt_with_grass");
	assert_eq!(st.count, 2);

	// out of range
	let r = ItemStack::default()
		.de_serialize_str("MaterialItem2 0x1000 1".replace("0x1000", "4097").as_str(), None);
	assert!(r.is_err());
}

// ---------------------------------------------------------------------------
// Byte-exact ItemStack::serialize buffer test
// ---------------------------------------------------------------------------

#[test]
fn test_itemstack_serialize_buffer() {
	let idef = make_idef();
	let stack = ItemStack::new("ab", 2, 0, &idef);
	let mut os = luanti_map::wire::Writer::new();
	stack.serialize(&mut os, true);
	// "ab" + " " + "2"
	assert_eq!(os.as_slice(), b"ab 2");

	let stack = ItemStack::new("ab", 1, 5, &idef);
	let mut os = luanti_map::wire::Writer::new();
	stack.serialize(&mut os, true);
	// "ab" + " " + "1" + " " + "5"
	assert_eq!(os.as_slice(), b"ab 1 5");

	// empty stack serializes to nothing
	let mut os = luanti_map::wire::Writer::new();
	ItemStack::default().serialize(&mut os, true);
	assert!(os.as_slice().is_empty());
}
