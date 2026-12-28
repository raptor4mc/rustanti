#![allow(clippy::field_reassign_with_default)]
// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
//
// Tests may unwrap/expect; the workspace lint deny applies to lib code only.
#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Tests for the tool.cpp math port (calculateResultWear, getDigParams,
//! getHitParams, getToolRange, WearBarParams::getWearBarColor).

use luanti_irr::SColor;
use luanti_map::inventory::ItemStack;
use luanti_map::itemdef::{ItemDefManager, ItemDefinition, ItemType};
use luanti_map::tool::{
	calculate_result_wear, get_dig_params, get_hit_params, get_hit_params_full, get_tool_range,
	DigParams, ToolCapabilities, ToolGroupCap, WearBarParams, BlendMode,
};
use luanti_map::itemgroup::{itemgroup_get, ItemGroupList};

fn groups(pairs: &[(&str, i32)]) -> ItemGroupList {
	pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
}

#[test]
fn test_calculate_result_wear() {
	// Trivial case: infinite uses
	assert_eq!(calculate_result_wear(0, 0), 0);

	// Evenly divisible: 65536 / 128 = 512
	assert_eq!(calculate_result_wear(128, 0), 512);
	assert_eq!(calculate_result_wear(128, 512 * 127), 512);

	// 130 uses: normal 504, oversize 505, boundary at 114*504 = 57456
	assert_eq!(calculate_result_wear(130, 0), 504);
	assert_eq!(calculate_result_wear(130, 57455), 504);
	assert_eq!(calculate_result_wear(130, 57456), 505);
	// single use
	assert_eq!(calculate_result_wear(1, 0), 65536);
}

#[test]
fn test_get_dig_params() {
	let mut tp = ToolCapabilities::default();
	let mut cap = ToolGroupCap::default();
	cap.uses = 20;
	cap.maxlevel = 1;
	cap.times = vec![(1, 2.0), (3, 0.5)];
	tp.groupcaps.insert("crumbly".into(), cap);

	// plain match. leveldiff = maxlevel(1) - level(0) = 1 -> real_uses = 20 * 3^1
	let p = get_dig_params(&groups(&[("crumbly", 1)]), &tp, 0);
	assert_eq!(
		p,
		DigParams::new(true, 2.0, calculate_result_wear(60, 0), "crumbly")
	);

	// level too high
	let p = get_dig_params(&groups(&[("crumbly", 1), ("level", 2)]), &tp, 0);
	assert!(!p.diggable);

	// leveldiff > 1 speeds up digging and multiplies uses (3^leveldiff)
	let p = get_dig_params(&groups(&[("crumbly", 3), ("level", -1)]), &tp, 0);
	assert_eq!(p.time, 0.25);
	assert_eq!(p.wear, calculate_result_wear(180, 0));

	// dig_immediate defaults
	let tp_empty = ToolCapabilities::default();
	let p = get_dig_params(&groups(&[("dig_immediate", 2)]), &tp_empty, 0);
	assert_eq!(p, DigParams::new(true, 0.5, 0, "dig_immediate"));
	let p = get_dig_params(&groups(&[("dig_immediate", 3)]), &tp_empty, 0);
	assert_eq!(p, DigParams::new(true, 0.0, 0, "dig_immediate"));
}

#[test]
fn test_get_hit_params() {
	let mut tp = ToolCapabilities::default();
	tp.full_punch_interval = 1.4;
	tp.damage_groups.insert("fleshy".into(), 10);
	tp.punch_attack_uses = 0;

	// full charge: 10 * 1.0 * armor(0) / 100 = 0
	let p = get_hit_params_full(&groups(&[]), &tp);
	assert_eq!(p.hp, 0);
	assert_eq!(p.wear, 0);

	// armor 50 -> 5 damage
	let p = get_hit_params_full(&groups(&[("fleshy", 50)]), &tp);
	assert_eq!(p.hp, 5);

	// half charge -> 2 (truncation toward zero)
	let p = get_hit_params(&groups(&[("fleshy", 50)]), &tp, 0.7, 0);
	assert_eq!(p.hp, 2);

	// immortal handled by getPunchDamage, not here
}

#[test]
fn test_get_tool_range() {
	let mut idef = ItemDefManager::new();
	let hand = ItemStack::new("", 0, 0, &idef);

	// default def range is -1 -> falls back to 4.0
	let wielded = ItemStack::new("default:sword", 1, 0, &idef);
	assert_eq!(get_tool_range(&wielded, &hand, &idef), 4.0);

	// item def range overrides
	let mut def = ItemDefinition::default();
	def.name = "default:longsword".into();
	def.type_ = ItemType::Tool;
	def.range = 8.0;
	idef.register_item(&def);
	let wielded = ItemStack::new("default:longsword", 1, 0, &idef);
	assert_eq!(get_tool_range(&wielded, &hand, &idef), 8.0);

	// metadata "range" overrides the def
	let mut wielded = ItemStack::new("default:longsword", 1, 0, &idef);
	wielded.metadata.set_string("range", "12.5");
	assert_eq!(get_tool_range(&wielded, &hand, &idef), 12.5);
}

#[test]
fn test_wear_bar_color() {
	let mut wbp = WearBarParams::new(
		vec![
			(0.0, SColor::argb(255, 255, 0, 0)),
			(1.0, SColor::argb(255, 0, 0, 255)),
		],
		BlendMode::Linear,
	);
	// Quirk: 0.0 falls in the upper_bound bucket and interpolates with
	// progress 0, so the *upper* stop color is returned (upstream behavior).
	assert_eq!(wbp.get_wear_bar_color(0.0), SColor::argb(255, 0, 0, 255));
	assert_eq!(wbp.get_wear_bar_color(1.0), SColor::argb(255, 0, 0, 255));
	assert_eq!(wbp.get_wear_bar_color(-1.0), SColor::argb(255, 255, 0, 0));
	// halfway -> interpolated red/green+blue
	let mid = wbp.get_wear_bar_color(0.5);
	assert_eq!(mid.get_red(), 127);
	assert_eq!(mid.get_green(), 0); // both stops have green = 0
	assert_eq!(mid.get_blue(), 127);
	// constant blend
	let mut wbp = WearBarParams::new(
		vec![(0.0, SColor::argb(255, 255, 0, 0)), (1.0, SColor::argb(255, 0, 0, 255))],
		BlendMode::Constant,
	);
	assert_eq!(wbp.get_wear_bar_color(0.5), SColor::argb(255, 255, 0, 0));
	assert_eq!(wbp.get_wear_bar_color(-0.5), SColor::argb(255, 255, 0, 0));
}

#[test]
fn test_punch_damage_immortal_and_operable() {
	use luanti_map::tool::{get_punch_damage, PunchDamageResult};

	let tp = ToolCapabilities::default();
	let punchitem = ItemStack::new("default:sword", 1, 0, &ItemDefManager::new());

	// immortal: no damage
	let r = get_punch_damage(&groups(&[("immortal", 1)]), &tp, Some(&punchitem), 1.0, 0);
	assert_eq!(r, PunchDamageResult::default());

	// punch_operable with an empty (hand) item: no damage
	let hand = ItemStack::default();
	let r = get_punch_damage(&groups(&[("punch_operable", 1)]), &tp, Some(&hand), 1.0, 0);
	assert_eq!(r, PunchDamageResult::default());
}

// keep helper import used
#[allow(dead_code)]
fn _marker() {
	let _ = itemgroup_get(&ItemGroupList::new(), "x");
}
