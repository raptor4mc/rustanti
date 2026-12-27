// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
// 1:1 port of unittest/test_settings.cpp.

use std::rc::Rc;
use std::cell::RefCell;

use luanti_util::noise::{FlagDesc, NoiseParams};
use luanti_util::settings::{Settings, SettingsLayer};
use luanti_util::string::{read_flag_string, str_starts_with, str_ends_with};
use luanti_util::vector::V3f;

const CONFIG_TEXT_BEFORE: &str = concat!(
    "leet = 1337\n",
    "leetleet = 13371337\n",
    "leetleet_neg = -13371337\n",
    "floaty_thing = 1.1\n",
    "stringy_thing = asd /( \u{a4}%&(/\" BL\u{d6}\u{c4}RP\n",
    "coord = (1, 2, 4.5)\n",
    "coord_invalid = (1,2,3\n",
    "coord_invalid_2 = 1, 2, 3 test\n",
    "coord_invalid_3 = (test, something, stupid)\n",
    "coord_invalid_4 = (1, test, 3)\n",
    "coord_invalid_5 = ()\n",
    "coord_invalid_6 = (1, 2)\n",
    "coord_invalid_7 = (1)\n",
    "coord_no_parenthesis = 1,2,3\n",
    "      # this is just a comment\n",
    "this is an invalid line\n",
    "asdf = {\n",
    "\ta   = 5\n",
    "\tbb  = 2.5\n",
    "\tccc = \"\"\"\n",
    "testy\n",
    "   testa   \n",
    "\"\"\"\n",
    "\n",
    "}\n",
    "blarg = \"\"\" \n",
    "some multiline text\n",
    "     with leading whitespace!\n",
    "\"\"\"\n",
    "np_terrain = 5, 40, (250, 250, 250), 12341, 5, 0.700012505, 2.40012503\n",
    "zoop = true\n",
    "[dummy_eof_end_tag]\n",
);

const CONFIG_TEXT_AFTER: &str = concat!(
    "leet = 1337\n",
    "leetleet = 13371337\n",
    "leetleet_neg = -13371337\n",
    "floaty_thing = 1.1\n",
    "stringy_thing = asd /( \u{a4}%&(/\" BL\u{d6}\u{c4}RP\n",
    "coord = (1, 2, 4.5)\n",
    "      # this is just a comment\n",
    "this is an invalid line\n",
    "asdf = {\n",
    "\ta   = 5\n",
    "\tbb  = 2.5\n",
    "\tccc = \"\"\"\n",
    "testy\n",
    "   testa   \n",
    "\"\"\"\n",
    "\n",
    "}\n",
    "blarg = \"\"\" \n",
    "some multiline text\n",
    "     with leading whitespace!\n",
    "\"\"\"\n",
    "np_terrain = {\n",
    "\tflags = defaults\n",
    "\tlacunarity = 2.40012503\n",
    "\toctaves = 6\n",
    "\toffset = 3.5\n",
    "\tpersistence = 0.700012505\n",
    "\tscale = 40\n",
    "\tseed = 12341\n",
    "\tspread = (250,250,250)\n",
    "}\n",
    "zoop = true\n",
    "coord2 = (1,2,3.25)\n",
    "coord_invalid = (1,2,3\n",
    "coord_invalid_2 = 1, 2, 3 test\n",
    "coord_invalid_3 = (test, something, stupid)\n",
    "coord_invalid_4 = (1, test, 3)\n",
    "coord_invalid_5 = ()\n",
    "coord_invalid_6 = (1, 2)\n",
    "coord_invalid_7 = (1)\n",
    "coord_no_parenthesis = 1,2,3\n",
    "floaty_thing_2 = 1.25\n",
    "groupy_thing = {\n",
    "\tanimals = cute\n",
    "\tnum_apples = 4\n",
    "\tnum_oranges = 53\n",
    "}\n",
    "[dummy_eof_end_tag]",
);

fn unwrap_t<T, E: std::fmt::Debug>(r: Result<T, E>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("{e:?}"),
    }
}

fn compare_settings(name: &str, a: &Settings, b: &Settings) {
    let keys = a.get_names();
    for key in keys {
        if let Ok(group1) = a.get_group(&key) {
            let group2 = match b.get_group(&key) {
                Ok(g) => g,
                Err(_) => panic!("missing group {name}->{key}"),
            };
            compare_settings(
                &format!("{name}->{key}"),
                &group1.borrow(),
                &group2.borrow(),
            );
            continue;
        }

        let value1 = b.get_no_ex(&key);
        assert!(value1.is_some(), "missing {name}->{key}");
        // For identification
        let value1 = format!(
            "{name}->{key}={}",
            match value1 {
                Some(v) => v,
                None => panic!("missing value"),
            }
        );
        let value2 = format!("{name}->{key}={}", unwrap_t(a.get(&key)));
        assert_eq!(value2, value1);
    }
}

#[test]
fn test_all_settings() {
    let mut s = Settings::new("[dummy_eof_end_tag]");

    // Test reading of settings
    assert!(s.parse_config_lines(CONFIG_TEXT_BEFORE));

    assert_eq!(unwrap_t(s.get_s32("leet")), 1337);
    assert_eq!(unwrap_t(s.get_s16("leetleet")), 32767);
    assert_eq!(unwrap_t(s.get_s16("leetleet_neg")), -32768);

    // Not sure if 1.1 is an exact value as a float, but doesn't matter
    assert!((unwrap_t(s.get_float("floaty_thing")) - 1.1).abs() < 0.001);
    assert_eq!(
        unwrap_t(s.get("stringy_thing")),
        "asd /( \u{a4}%&(/\" BL\u{d6}\u{c4}RP"
    );
    let coord = match unwrap_t(s.get_v3f("coord")) {
        Some(c) => c,
        None => panic!("coord not parsed"),
    };
    assert_eq!(coord.x, 1.0);
    assert_eq!(coord.y, 2.0);
    assert_eq!(coord.z, 4.5);

    // Test the setting of settings too
    s.set_float("floaty_thing_2", 1.25);
    s.set_v3f("coord2", V3f::new(1.0, 2.0, 3.25));
    assert!(unwrap_t(s.get("floaty_thing_2")).chars().take(4).eq("1.25".chars()));
    assert_eq!(unwrap_t(s.get_float("floaty_thing_2")), 1.25);
    let coord2 = match unwrap_t(s.get_v3f("coord2")) {
        Some(c) => c,
        None => panic!("coord2 not parsed"),
    };
    assert_eq!(coord2.x, 1.0);
    assert_eq!(coord2.y, 2.0);
    assert_eq!(coord2.z, 3.25);

    let test_not_exist = s.get_v3f_no_ex("coord_not_exist");
    assert!(test_not_exist.is_none());
    assert!(s.get_v3f("coord_not_exist").is_err());

    assert!(!unwrap_t(s.get_v3f("coord_invalid")).is_some());
    assert!(!unwrap_t(s.get_v3f("coord_invalid_2")).is_some());
    assert!(!unwrap_t(s.get_v3f("coord_invalid_3")).is_some());
    assert!(!unwrap_t(s.get_v3f("coord_invalid_4")).is_some());
    assert!(!unwrap_t(s.get_v3f("coord_invalid_5")).is_some());
    assert!(!unwrap_t(s.get_v3f("coord_invalid_6")).is_some());
    assert!(!unwrap_t(s.get_v3f("coord_invalid_7")).is_some());

    let test_no_parenthesis = match unwrap_t(s.get_v3f("coord_no_parenthesis")) {
        Some(c) => c,
        None => panic!("coord_no_parenthesis not parsed"),
    };
    assert_eq!(test_no_parenthesis, V3f::new(1.0, 2.0, 3.0));

    // Test settings groups
    let group = unwrap_t(s.get_group("asdf"));
    assert!(s.get_group_no_ex("zoop").is_none());
    assert_eq!(unwrap_t(group.borrow().get_s16("a")), 5);
    assert!((unwrap_t(group.borrow().get_float("bb")) - 2.5).abs() < 0.001);

    let mut group3 = Settings::new("");
    group3.set("cat", "meow");
    group3.set("dog", "woof");

    let mut group2 = Settings::new("");
    group2.set_s16("num_apples", 4);
    group2.set_s16("num_oranges", 53);
    group2.set_group("animals", &group3);
    group2.set("animals", "cute"); // destroys group 3
    s.set_group("groupy_thing", &group2);

    // Test set failure conditions
    assert!(!s.set("Zoop = Poop\nsome_other_setting", "false"));
    assert!(!s.set("sneaky", "\"\"\"\njabberwocky = false"));
    assert!(!s.set("hehe", "asdfasdf\n\"\"\"\nsomething = false"));

    // Test multiline settings
    assert_eq!(group.borrow().get("ccc").as_deref(), Ok("testy\n   testa   "));

    assert_eq!(
        s.get("blarg").as_deref(),
        Ok("some multiline text\n     with leading whitespace!")
    );

    // Test NoiseParams
    assert!(!unwrap_t(s.get_entry("np_terrain")).is_group);

    let mut np = NoiseParams::default();
    assert!(s.get_noise_params("np_terrain", &mut np));
    assert!((np.offset - 5.0).abs() < 0.001f32);
    assert!((np.scale - 40.0).abs() < 0.001f32);
    assert!((np.spread.x - 250.0).abs() < 0.001f32);
    assert!((np.spread.y - 250.0).abs() < 0.001f32);
    assert!((np.spread.z - 250.0).abs() < 0.001f32);
    assert_eq!(np.seed, 12341);
    assert_eq!(np.octaves, 5);
    assert!((np.persist - 0.7).abs() < 0.001f32);

    np.offset = 3.5;
    np.octaves = 6;
    s.set_noise_params("np_terrain", &np);

    assert!(unwrap_t(s.get_entry("np_terrain")).is_group);

    // Test writing
    let (was_modified, _os) = s.update_config_object(CONFIG_TEXT_BEFORE, 0);
    assert!(was_modified);

    {
        // Confirm settings
        let mut s2 = Settings::new("[dummy_eof_end_tag]");
        assert!(s2.parse_config_lines(CONFIG_TEXT_AFTER));

        compare_settings("(main)", &s, &s2);
    }
}

#[test]
fn test_defaults() {
    // Upstream relies on set_default_settings() having created SL_DEFAULTS;
    // create it here (the port has no default settings table).
    let _def = Settings::create_layer(SettingsLayer::Defaults, "");
    let game = Settings::create_layer(SettingsLayer::Game, "");
    let def = match Settings::get_layer(SettingsLayer::Defaults) {
        Some(l) => l,
        None => panic!("defaults layer missing"),
    };

    def.borrow_mut().set("name", "FooBar");
    assert_eq!(def.borrow().get("name").as_deref(), Ok("FooBar"));
    assert_eq!(game.borrow().get("name").as_deref(), Ok("FooBar"));

    game.borrow_mut().set("name", "Baz");
    assert_eq!(game.borrow().get("name").as_deref(), Ok("Baz"));

    drop(game);
    Settings::delete_layer(SettingsLayer::Game);

    // Restore default settings
    Settings::delete_layer(SettingsLayer::Defaults);
    // (set_default_settings() is not ported; no default settings table)
}

#[test]
fn test_flag_desc() {
    // upstream relies on the SL_DEFAULTS layer existing (set_default_settings)
    let _def = Settings::create_layer(SettingsLayer::Defaults, "");
    let s = Settings::create_layer(SettingsLayer::Game, "");
    let flagdesc: &'static [FlagDesc] = &[
        FlagDesc { name: "biomes", flag: 0x01 },
        FlagDesc { name: "trees", flag: 0x02 },
        FlagDesc { name: "jungles", flag: 0x04 },
        FlagDesc { name: "oranges", flag: 0x08 },
        FlagDesc { name: "tables", flag: 0x10 },
        FlagDesc { name: "", flag: 0 },
    ];

    // Enabled: biomes, jungles, oranges (default)
    let flags = read_flag_string(
        "biomes,notrees,jungles,oranges",
        flagdesc,
        None,
    );
    s.borrow_mut().set_default_flags("test_desc", flagdesc, flags);
    assert_eq!(
        s.borrow().get_flag_str("test_desc", flagdesc, None),
        0x01 | 0x04 | 0x08
    );

    // Enabled: jungles, oranges, tables
    s.borrow_mut().set("test_desc", "nobiomes,tables");
    assert_eq!(
        s.borrow().get_flag_str("test_desc", flagdesc, None),
        0x04 | 0x08 | 0x10
    );

    // Enabled: (nothing)
    s.borrow_mut().set("test_desc", "nobiomes,nojungles,nooranges,notables");
    assert_eq!(s.borrow().get_flag_str("test_desc", flagdesc, None), 0x00);

    // Numeric flag tests (override)
    // Enabled: trees, tables
    s.borrow_mut().set_default_flags("test_flags", flagdesc, 0x02 | 0x10);
    assert_eq!(
        s.borrow().get_flag_str("test_flags", flagdesc, None),
        0x02 | 0x10
    );

    // Enabled: tables
    s.borrow_mut().set("test_flags", "16");
    assert_eq!(s.borrow().get_flag_str("test_flags", flagdesc, None), 0x10);

    drop(s);
    Settings::delete_layer(SettingsLayer::Game);
    Settings::delete_layer(SettingsLayer::Defaults);
}

// Silence unused imports if helpers aren't referenced by all cfg paths
#[allow(unused)]
fn _keep(_a: Rc<RefCell<()>>) {}
#[allow(unused)]
fn _keep2(s: &str) -> bool {
    str_starts_with(s, "", false) && str_ends_with(s, "", false)
}
