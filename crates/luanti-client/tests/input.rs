// Luanti client shell — input/keybind tests.
//
// SPDX-License-Identifier: LGPL-2.1-or-later
#![allow(clippy::unwrap_used, clippy::expect_used)]

use luanti_client::input::{parse_keycode, GameKeyType, InputState, KeyCode, KeybindTable};
use luanti_util::settings::Settings;

fn settings_with(lines: &[(&str, &str)]) -> Settings {
    let mut s = Settings::new("");
    let mut text = String::new();
    for (k, v) in lines {
        text.push_str(&format!("{k} = {v}\n"));
    }
    assert!(s.parse_config_lines(&text));
    s
}

/// The settings dialects both parse: master's SYSTEM_SCANCODE_ names and
/// the classic KEY_KEY_* names, plus bare characters and mouse buttons.
#[test]
fn parse_keycode_dialects() {
    assert_eq!(parse_keycode("SYSTEM_SCANCODE_26").0, KeyCode::W);
    assert_eq!(parse_keycode("KEY_KEY_W").0, KeyCode::W);
    assert_eq!(parse_keycode("key_key_w").0, KeyCode::W);
    assert_eq!(parse_keycode("KEY_SPACE").0, KeyCode::Space);
    assert_eq!(parse_keycode("KEY_LSHIFT").0, KeyCode::LShift);
    assert_eq!(parse_keycode("KEY_F10").0, KeyCode::F10);
    assert_eq!(parse_keycode("KEY_UP").0, KeyCode::Up);
    assert_eq!(parse_keycode("KEY_HOME").0, KeyCode::Home);
    assert_eq!(parse_keycode("KEY_RETURN").0, KeyCode::Enter);
    assert_eq!(parse_keycode("/").0, KeyCode::Slash);
    assert_eq!(parse_keycode("MOUSE_BUTTON_1").0, KeyCode::MouseLeft);
    assert_eq!(parse_keycode("MOUSE_BUTTON_3").0, KeyCode::MouseRight);
}

/// Unknown names resolve to None and are reported for warn-once logging;
/// gamepad-only parts of a `|` composite are ignored but a keyboard part
/// still binds.
#[test]
fn parse_keycode_unknown_and_composite() {
    let (code, unknown) = parse_keycode("SYSTEM_SCANCODE_999");
    assert_eq!(code, KeyCode::None);
    assert_eq!(unknown.as_deref(), Some("SYSTEM_SCANCODE_999"));

    let (code, unknown) = parse_keycode("SYSTEM_SCANCODE_26|GAMEPAD_AXIS_MINUS_1");
    assert_eq!(code, KeyCode::W);
    assert_eq!(unknown, None, "the keyboard part binds; gamepad parts ignored");

    let (code, _) = parse_keycode("GAMEPAD_BUTTON_6");
    assert_eq!(code, KeyCode::None, "gamepad-only binding resolves to None");
}

/// The defaults table produces upstream's 5.12 bindings from an empty
/// settings object: WASD move, space jump, E aux1, LMB dig, RMB place.
#[test]
fn default_keybinds_from_empty_settings() {
    let s = Settings::new("");
    let table = KeybindTable::from_settings(&s);
    assert_eq!(table.lookup(KeyCode::W), Some(GameKeyType::Forward));
    assert_eq!(table.lookup(KeyCode::S), Some(GameKeyType::Backward));
    assert_eq!(table.lookup(KeyCode::A), Some(GameKeyType::Left));
    assert_eq!(table.lookup(KeyCode::D), Some(GameKeyType::Right));
    assert_eq!(table.lookup(KeyCode::Space), Some(GameKeyType::Jump));
    assert_eq!(table.lookup(KeyCode::LShift), Some(GameKeyType::Sneak));
    assert_eq!(table.lookup(KeyCode::E), Some(GameKeyType::Aux1));
    assert_eq!(table.lookup(KeyCode::MouseLeft), Some(GameKeyType::Dig));
    assert_eq!(table.lookup(KeyCode::MouseRight), Some(GameKeyType::Place));
    assert_eq!(table.lookup(KeyCode::Q), Some(GameKeyType::Drop));
    assert_eq!(table.lookup(KeyCode::I), Some(GameKeyType::Inventory));
    assert_eq!(table.lookup(KeyCode::T), Some(GameKeyType::Chat));
    assert_eq!(table.lookup(KeyCode::Slash), Some(GameKeyType::Cmd));
    assert_eq!(table.lookup(KeyCode::Z), Some(GameKeyType::Zoom));
    assert_eq!(table.lookup(KeyCode::K), Some(GameKeyType::Freemove));
    assert_eq!(table.lookup(KeyCode::J), Some(GameKeyType::Fastmove));
    assert_eq!(table.lookup(KeyCode::H), Some(GameKeyType::Noclip));
    assert!(table.unknown_bindings.is_empty(), "defaults all parse");
}

/// Settings overrides win over defaults; unknown settings values land in
/// the warn-once list.
#[test]
fn settings_override_defaults() {
    let s = settings_with(&[("keymap_forward", "KEY_KEY_U"), ("keymap_drop", "KEY_BOGUS")]);
    let table = KeybindTable::from_settings(&s);
    // The override rebinds forward off W; W now maps to nothing, U to it.
    // (keymap_backward still holds S from the defaults.)
    assert_eq!(table.lookup(KeyCode::U), Some(GameKeyType::Forward));
    assert_ne!(table.lookup(KeyCode::W), Some(GameKeyType::Forward));
    assert_eq!(table.lookup(KeyCode::S), Some(GameKeyType::Backward));
    assert!(
        table.unknown_bindings.iter().any(|u| u.contains("keymap_drop")),
        "unknown binding names are reported: {:?}",
        table.unknown_bindings
    );
}

/// Empty-value settings keep their (possibly empty) default, like
/// upstream's `keymap_autoforward` defaulting to "".
#[test]
fn empty_settings_do_not_shadow_defaults() {
    let s = settings_with(&[("keymap_forward", "")]);
    let table = KeybindTable::from_settings(&s);
    assert_eq!(table.lookup(KeyCode::W), Some(GameKeyType::Forward));
}

/// Held-key tracking and the TOSERVER_PLAYERPOS wire bitfield
/// (`PlayerControl::unpackKeysPressed` layout: bit 0 up … bit 9 zoom).
#[test]
fn keys_bitset_wire_layout() {
    let s = Settings::new("");
    let mut input = InputState::new(KeybindTable::from_settings(&s));

    assert_eq!(input.keys_bitset(), 0);

    input.on_key_down(KeyCode::W);
    assert_eq!(input.keys_bitset(), 1 << 0, "forward = bit 0");
    input.on_key_down(KeyCode::Space);
    assert_eq!(input.keys_bitset(), (1 << 0) | (1 << 4), "jump = bit 4");
    input.on_key_down(KeyCode::LShift);
    input.on_key_down(KeyCode::MouseLeft);
    assert_eq!(
        input.keys_bitset(),
        (1 << 0) | (1 << 4) | (1 << 6) | (1 << 7),
        "sneak = bit 6, dig = bit 7"
    );

    // Repeats don't duplicate; key-up clears.
    input.on_key_down(KeyCode::W);
    input.on_key_up(KeyCode::W);
    assert_eq!(
        input.keys_bitset(),
        (1 << 4) | (1 << 6) | (1 << 7),
        "forward released"
    );
    input.on_key_up(KeyCode::Space);
    input.on_key_up(KeyCode::LShift);
    input.on_key_up(KeyCode::MouseLeft);
    assert_eq!(input.keys_bitset(), 0);
}

/// is_down works per function key regardless of the bound physical key.
#[test]
fn is_down_by_function_key() {
    let s = settings_with(&[("keymap_forward", "KEY_KEY_P")]);
    let mut input = InputState::new(KeybindTable::from_settings(&s));
    assert!(!input.is_down(GameKeyType::Forward));
    input.on_key_down(KeyCode::P);
    assert!(input.is_down(GameKeyType::Forward));
    input.on_key_up(KeyCode::P);
    assert!(!input.is_down(GameKeyType::Forward));
    // The old W binding (now unbound by the override) does nothing.
    input.on_key_down(KeyCode::W);
    assert!(!input.is_down(GameKeyType::Forward));
}

/// Mouse deltas accumulate and take_mouse_delta clears them.
#[test]
fn mouse_delta_accumulates() {
    let s = Settings::new("");
    let mut input = InputState::new(KeybindTable::from_settings(&s));
    input.on_mouse_move(2.0, 1.0);
    input.on_mouse_move(3.0, -1.0);
    assert_eq!(input.take_mouse_delta(), (5.0, 0.0));
    assert_eq!(input.take_mouse_delta(), (0.0, 0.0), "cleared after take");
}

/// Unbound keys are ignored entirely.
#[test]
fn unbound_keys_are_ignored() {
    let s = Settings::new("");
    let mut input = InputState::new(KeybindTable::from_settings(&s));
    input.on_key_down(KeyCode::F12);
    input.on_key_down(KeyCode::Digit7);
    assert_eq!(input.keys_bitset(), 0);
}
