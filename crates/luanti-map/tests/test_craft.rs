#![allow(clippy::field_reassign_with_default)]
// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
//
// Tests may unwrap/expect; the workspace lint deny applies to lib code only.
#![allow(clippy::unwrap_used, clippy::expect_used)]

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2023 DS
//
//! Port of upstream unittest/test_craft.cpp.

use luanti_map::craftdef::{
	CraftDefManager, CraftDefinition, CraftDefinitionShapeless, CraftInput, CraftMethod,
	CraftOutput, CraftReplacements,
};
use luanti_map::inventory::ItemStack;
use luanti_map::itemdef::{ItemDefManager, ItemDefinition, ItemDefManagerLike, ItemType};

fn get_dumped_craft_result(
	mut input: CraftInput,
	cdef: &CraftDefManager,
	idef: &ItemDefManager,
) -> String {
	let mut output = CraftOutput::default();
	let mut output_replacements = Vec::new();

	cdef.get_craft_result(&mut input, &mut output, &mut output_replacements, false, idef);

	output.dump()
}

fn register_item_with_groups(
	itemname: &str,
	groups: &[&str],
	idef: &mut ItemDefManager,
) {
	if idef.is_known(itemname) {
		// already registered. check that the groups match
		let itemdef = idef.get(itemname);

		assert_eq!(itemdef.groups.len(), groups.len());
		for g in groups {
			let it = itemdef.groups.get(*g).expect("group missing");
			assert_eq!(*it, 1);
		}
	} else {
		// register it
		let mut itemdef = ItemDefinition::default();

		itemdef.type_ = ItemType::Craft;
		itemdef.name = itemname.to_string();
		itemdef.description = itemname.to_string();
		for g in groups {
			itemdef.groups.insert(g.to_string(), 1);
		}
		idef.register_item(&itemdef);
	}
}

fn to_item(itemstring: &str, idef: &ItemDefManager) -> ItemStack {
	let mut item = ItemStack::default();
	item.de_serialize_str(itemstring, Some(idef)).expect("bad itemstring");
	item
}

/// TestCraft::testShapeless
#[test]
fn test_shapeless() {
	let mut idef = ItemDefManager::new();
	let mut cdef = CraftDefManager::new();

	let rep_i1_i2 = ("crafttest:i1", "crafttest:i2");

	idef.register_alias("crafttest:a1", "crafttest:i1");
	register_item_with_groups("crafttest:i1", &[], &mut idef);
	register_item_with_groups("crafttest:i2", &[], &mut idef);
	register_item_with_groups("crafttest:i3", &[], &mut idef);
	register_item_with_groups("crafttest:i4", &[], &mut idef);
	register_item_with_groups(
		"crafttest:g1g2",
		&["crafttest_g1", "crafttest_g2"],
		&mut idef,
	);
	let mut replacements = CraftReplacements::default();
	replacements.pairs.push((rep_i1_i2.0.to_string(), rep_i1_i2.1.to_string()));

	cdef.register_craft(
		CraftDefinition::Shapeless(CraftDefinitionShapeless::new(
			"crafttest:i1",
			vec![
				"crafttest:i1".to_string(),
				"crafttest:a1".to_string(),
			],
			replacements,
		)),
		&idef,
	);

	cdef.register_craft(
		CraftDefinition::Shapeless(CraftDefinitionShapeless::new(
			"crafttest:i2",
			vec![
				"crafttest:i2".to_string(),
				"crafttest:i1".to_string(),
				"crafttest:i2".to_string(),
				"crafttest:i1".to_string(),
				"crafttest:i2".to_string(),
				"crafttest:i1".to_string(),
				"crafttest:i2".to_string(),
				"crafttest:i1".to_string(),
				"crafttest:i2".to_string(),
				"crafttest:i1".to_string(),
				"crafttest:i2".to_string(),
				"crafttest:i1".to_string(),
			],
			CraftReplacements::default(),
		)),
		&idef,
	);

	cdef.register_craft(
		CraftDefinition::Shapeless(CraftDefinitionShapeless::new(
			"crafttest:i3",
			vec![
				"crafttest:i2".to_string(),
				"crafttest:i1".to_string(),
				"crafttest:i2".to_string(),
				"group:crafttest_g1".to_string(),
			],
			CraftReplacements::default(),
		)),
		&idef,
	);

	cdef.register_craft(
		CraftDefinition::Shapeless(CraftDefinitionShapeless::new(
			"crafttest:i4",
			vec![
				"group:crafttest_g1".to_string(),
				"group:crafttest_g1".to_string(),
				"group:crafttest_g1".to_string(),
				"group:crafttest_g1".to_string(),
				"group:crafttest_g1".to_string(),
				"group:crafttest_g1".to_string(),
				"group:crafttest_g1".to_string(),
				"group:crafttest_g1".to_string(),
				"group:crafttest_g2".to_string(),
				"group:crafttest_g1".to_string(),
				"group:crafttest_g1".to_string(),
				"group:crafttest_g1".to_string(),
				"group:crafttest_g1".to_string(),
				"group:crafttest_g1".to_string(),
				"group:crafttest_g1".to_string(),
				"group:crafttest_g1".to_string(),
			],
			CraftReplacements::default(),
		)),
		&idef,
	);

	assert_eq!(
		get_dumped_craft_result(
			CraftInput::new(
				CraftMethod::Normal,
				3,
				vec![
					to_item("crafttest:i1", &idef),
					to_item("crafttest:i1", &idef),
				],
			),
			&cdef,
			&idef
		),
		"(item=\"crafttest:i1\", time=0, replacements={\"crafttest:i1\"=>\"crafttest:i2\"})"
	);

	cdef.init_hashes(&idef);

	assert_eq!(
		get_dumped_craft_result(
			CraftInput::new(
				CraftMethod::Normal,
				3,
				vec![
					to_item("crafttest:i1", &idef),
					to_item("crafttest:i1", &idef),
				],
			),
			&cdef,
			&idef
		),
		"(item=\"crafttest:i1\", time=0, replacements={\"crafttest:i1\"=>\"crafttest:i2\"})"
	);

	assert_eq!(
		get_dumped_craft_result(
			CraftInput::new(
				CraftMethod::Normal,
				3,
				vec![
					to_item("crafttest:i1", &idef),
					to_item("", &idef),
					to_item("crafttest:i1", &idef),
				],
			),
			&cdef,
			&idef
		),
		"(item=\"crafttest:i1\", time=0, replacements={\"crafttest:i1\"=>\"crafttest:i2\"})"
	);

	assert_eq!(
		get_dumped_craft_result(
			CraftInput::new(
				CraftMethod::Normal,
				4,
				vec![
					to_item("crafttest:i1", &idef),
					to_item("crafttest:i1", &idef),
				],
			),
			&cdef,
			&idef
		),
		"(item=\"crafttest:i1\", time=0, replacements={\"crafttest:i1\"=>\"crafttest:i2\"})"
	);

	assert_eq!(
		get_dumped_craft_result(
			CraftInput::new(
				CraftMethod::Normal,
				3,
				vec![
					to_item("crafttest:i2", &idef),
					to_item("crafttest:i1", &idef),
					to_item("crafttest:i2", &idef),
					to_item("crafttest:i1", &idef),
					to_item("crafttest:i2", &idef),
					to_item("crafttest:i1", &idef),
					to_item("crafttest:i2", &idef),
					to_item("crafttest:i1", &idef),
					to_item("crafttest:i2", &idef),
					to_item("crafttest:i1", &idef),
					to_item("crafttest:i2", &idef),
					to_item("crafttest:i1", &idef),
				],
			),
			&cdef,
			&idef
		),
		"(item=\"crafttest:i2\", time=0, replacements={})"
	);

	assert_eq!(
		get_dumped_craft_result(
			CraftInput::new(
				CraftMethod::Normal,
				4,
				vec![
					to_item("crafttest:i2", &idef),
					to_item("crafttest:i1", &idef),
					to_item("crafttest:i2", &idef),
					to_item("crafttest:i1", &idef),
					to_item("crafttest:i2", &idef),
					to_item("crafttest:i1", &idef),
					to_item("crafttest:i2", &idef),
					to_item("crafttest:i1", &idef),
					to_item("crafttest:i2", &idef),
					to_item("crafttest:i1", &idef),
					to_item("crafttest:i2", &idef),
					to_item("crafttest:i1", &idef),
				],
			),
			&cdef,
			&idef
		),
		"(item=\"crafttest:i2\", time=0, replacements={})"
	);

	assert_eq!(
		get_dumped_craft_result(
			CraftInput::new(
				CraftMethod::Normal,
				3,
				vec![
					to_item("crafttest:i2", &idef),
					to_item("crafttest:i1", &idef),
					to_item("crafttest:i2", &idef),
					to_item("crafttest:g1g2", &idef),
				],
			),
			&cdef,
			&idef
		),
		"(item=\"crafttest:i3\", time=0, replacements={})"
	);

	assert_eq!(
		get_dumped_craft_result(
			CraftInput::new(
				CraftMethod::Normal,
				3,
				vec![
					to_item("crafttest:g1g2", &idef),
					to_item("crafttest:i1", &idef),
					to_item("crafttest:i2", &idef),
					to_item("crafttest:i2", &idef),
				],
			),
			&cdef,
			&idef
		),
		"(item=\"crafttest:i3\", time=0, replacements={})"
	);

	assert_eq!(
		get_dumped_craft_result(
			CraftInput::new(
				CraftMethod::Normal,
				3,
				vec![
					to_item("crafttest:g1g2", &idef),
					to_item("crafttest:g1g2", &idef),
					to_item("crafttest:g1g2", &idef),
					to_item("crafttest:g1g2", &idef),
					to_item("crafttest:g1g2", &idef),
					to_item("crafttest:g1g2", &idef),
					to_item("crafttest:g1g2", &idef),
					to_item("crafttest:g1g2", &idef),
					to_item("crafttest:g1g2", &idef),
					to_item("crafttest:g1g2", &idef),
					to_item("crafttest:g1g2", &idef),
					to_item("crafttest:g1g2", &idef),
					to_item("crafttest:g1g2", &idef),
					to_item("crafttest:g1g2", &idef),
					to_item("crafttest:g1g2", &idef),
					to_item("crafttest:g1g2", &idef),
				],
			),
			&cdef,
			&idef
		),
		"(item=\"crafttest:i4\", time=0, replacements={})"
	);
}
