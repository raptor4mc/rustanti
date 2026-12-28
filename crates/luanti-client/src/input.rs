// Luanti client input slice (upstream: src/client/keys.h, the
// `keymap_*` settings of defaultsettings.cpp, and the PlayerControl
// wire bitfield of player.h `unpackKeysPressed`).
//
// SPDX-License-Identifier: LGPL-2.1-or-later
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used)]
#![allow(dead_code)]

//! [`InputState`] is the client shell's input layer:
//!
//! * [`KeyCode`] — the key identifiers settings can name. Settings values
//!   come in two dialects: the classic `KEY_KEY_W` / `KEY_SPACE` / `KEY_F1`
//!   Irrlicht names, and master's `SYSTEM_SCANCODE_<n>` USB-scancode names
//!   (plus `MOUSE_BUTTON_<n>`). [`parse_keycode`] understands both for the
//!   common keys; unknown bindings resolve to [`KeyCode::None`] and are
//!   reported so the caller can warn once (upstream warns the same way).
//! * [`GameKeyType`] — upstream `KeyType::T` (function keys, not keys).
//! * [`KeybindTable`] — the `keymap_*` settings → function-key mapping,
//!   with upstream's 5.12 defaults baked in as fallback.
//! * [`InputState`] — held-key state + mouse delta accumulation, and
//!   [`InputState::keys_bitset`] producing the exact u32
//!   `TOSERVER_PLAYERPOS` `keyPressed` bitfield (`PlayerControl::
//!   unpackKeysPressed`): bit 0 up, 1 down, 2 left, 3 right, 4 jump,
//!   5 aux1, 6 sneak, 7 dig, 8 place, 9 zoom.

use luanti_util::settings::Settings;

/* ---------------- KeyCode ---------------- */

/// A physical key identity (subset of Irrlicht's KeyCode for the keys the
/// default bindings and common configs use).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyCode {
    None,
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,
    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    Escape,
    Space,
    Enter,
    Tab,
    Backspace,
    Delete,
    Left,
    Up,
    Right,
    Down,
    Home,
    End,
    Prior,
    Next,
    LShift,
    RShift,
    LControl,
    RControl,
    LAlt,
    Slash,
    Period,
    Comma,
    Minus,
    Plus,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    /// Mouse buttons, named like master's settings dialect.
    MouseLeft,
    MouseRight,
    MouseMiddle,
}

/// Upstream USB usage IDs (HID scancodes) master's settings use. This is
/// the mapping the 5.12 defaults rely on (`SYSTEM_SCANCODE_26` → W etc.).
fn keycode_from_system_scancode(n: u32) -> Option<KeyCode> {
    let k = match n {
        4 => KeyCode::A,
        5 => KeyCode::B,
        6 => KeyCode::C,
        7 => KeyCode::D,
        8 => KeyCode::E,
        9 => KeyCode::F,
        10 => KeyCode::G,
        11 => KeyCode::H,
        12 => KeyCode::I,
        13 => KeyCode::J,
        14 => KeyCode::K,
        15 => KeyCode::L,
        16 => KeyCode::M,
        17 => KeyCode::N,
        18 => KeyCode::O,
        19 => KeyCode::P,
        20 => KeyCode::Q,
        21 => KeyCode::R,
        22 => KeyCode::S,
        23 => KeyCode::T,
        24 => KeyCode::U,
        25 => KeyCode::V,
        26 => KeyCode::W,
        27 => KeyCode::X,
        28 => KeyCode::Y,
        29 => KeyCode::Z,
        30 => KeyCode::Digit1,
        31 => KeyCode::Digit2,
        32 => KeyCode::Digit3,
        33 => KeyCode::Digit4,
        34 => KeyCode::Digit5,
        35 => KeyCode::Digit6,
        36 => KeyCode::Digit7,
        37 => KeyCode::Digit8,
        38 => KeyCode::Digit9,
        39 => KeyCode::Digit0,
        40 => KeyCode::Enter,
        42 => KeyCode::Backspace,
        43 => KeyCode::Tab,
        44 => KeyCode::Space,
        45 => KeyCode::Minus,
        46 => KeyCode::Plus,
        47 => KeyCode::Comma,
        48 => KeyCode::Period,
        55 => KeyCode::Period,
        56 => KeyCode::Slash,
        58 => KeyCode::F1,
        59 => KeyCode::F2,
        60 => KeyCode::F3,
        61 => KeyCode::F4,
        62 => KeyCode::F5,
        63 => KeyCode::F6,
        64 => KeyCode::F7,
        65 => KeyCode::F8,
        66 => KeyCode::F9,
        67 => KeyCode::F10,
        68 => KeyCode::F11,
        69 => KeyCode::F12,
        74 => KeyCode::Home,
        75 => KeyCode::Prior,
        77 => KeyCode::End,
        78 => KeyCode::Next,
        79 => KeyCode::Right,
        80 => KeyCode::Left,
        81 => KeyCode::Down,
        82 => KeyCode::Up,
        224 => KeyCode::LControl,
        225 => KeyCode::LShift,
        226 => KeyCode::LAlt,
        228 => KeyCode::RControl,
        229 => KeyCode::RShift,
        _ => return None,
    };
    Some(k)
}

/// Parse a settings keybind value into a [`KeyCode`]. Understands:
/// * `SYSTEM_SCANCODE_<n>` (master dialect, USB usage IDs),
/// * `MOUSE_BUTTON_<1|2|3>` (1 = left, 2 = middle, 3 = right),
/// * the classic Irrlicht names: `KEY_KEY_W`, `KEY_SPACE`, `KEY_F1`,
///   `KEY_LSHIFT`, `KEY_UP`, `KEY_HOME`, `KEY_PRIOR` … plus a bare single
///   character like `?` (Irrlicht's fallback for text keys).
///
/// Multi-part bindings (`A|B`) use the first keyboard part (gamepad parts
/// are ignored for this shell — the gamepad backend is a later slice; a
/// binding that is only gamepad parts resolves to [`KeyCode::None`]).
/// Returns `(code, unknown_name)` where `unknown_name` is `Some` when the
/// named part was not understood (so callers can warn once like upstream).
pub fn parse_keycode(value: &str) -> (KeyCode, Option<String>) {
    let mut code = KeyCode::None;
    let mut unknown = None;
    for part in value.split('|') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some(rest) = part.strip_prefix("SYSTEM_SCANCODE_") {
            match rest.trim().parse::<u32>() {
                Ok(n) if keycode_from_system_scancode(n).is_some() => {
                    code = keycode_from_system_scancode(n).unwrap_or(KeyCode::None);
                }
                _ => unknown = Some(part.to_string()),
            }
            continue;
        }
        if let Some(rest) = part.strip_prefix("MOUSE_BUTTON_") {
            let k = match rest.trim() {
                "1" => Some(KeyCode::MouseLeft),
                "2" => Some(KeyCode::MouseMiddle),
                "3" => Some(KeyCode::MouseRight),
                _ => None,
            };
            match k {
                Some(k) => code = k,
                None => unknown = Some(part.to_string()),
            }
            continue;
        }
        if part.starts_with("GAMEPAD_") {
            // Gamepad bindings are a later backend slice; the keyboard
            // shell ignores them without warning.
            continue;
        }
        if !part.starts_with("KEY_") && !part.starts_with("key_") {
            // bare single character (Irrlicht fallback)
            let mut chars = part.chars();
            if let (Some(c), None) = (chars.next(), chars.next()) {
                if let Some(k) = keycode_from_char(c) {
                    code = k;
                    continue;
                }
            }
            unknown = Some(part.to_string());
            continue;
        }
        // Classic names double-prefix ("KEY_KEY_W"); strip both.
        let mut name = &part[4..];
        if name.starts_with("KEY_") {
            name = &name[4..];
        }
        let k = match name.to_ascii_uppercase().as_str() {
            "LSHIFT" => Some(KeyCode::LShift),
            "RSHIFT" => Some(KeyCode::RShift),
            "LCONTROL" | "LCTRL" => Some(KeyCode::LControl),
            "RCONTROL" | "RCTRL" => Some(KeyCode::RControl),
            "LMENU" | "LALT" => Some(KeyCode::LAlt),
            "RMENU" | "RALT" => Some(KeyCode::LAlt),
            "KEY_W" => Some(KeyCode::W),
            "RETURN" => Some(KeyCode::Enter),
            "BACK" => Some(KeyCode::Backspace),
            "DELETE" => Some(KeyCode::Delete),
            "PRIOR" => Some(KeyCode::Prior),
            "NEXT" => Some(KeyCode::Next),
            "LEFT" => Some(KeyCode::Left),
            "UP" => Some(KeyCode::Up),
            "RIGHT" => Some(KeyCode::Right),
            "DOWN" => Some(KeyCode::Down),
            "HOME" => Some(KeyCode::Home),
            "END" => Some(KeyCode::End),
            "TAB" => Some(KeyCode::Tab),
            "SPACE" => Some(KeyCode::Space),
            "ESCAPE" => Some(KeyCode::Escape),
            "PLUS" => Some(KeyCode::Plus),
            "COMMA" => Some(KeyCode::Comma),
            "MINUS" => Some(KeyCode::Minus),
            "PERIOD" => Some(KeyCode::Period),
            _ => {
                if let Some(digits) = name.strip_prefix('F') {
                    let n: u8 = match digits.parse::<u8>() {
                        Ok(n) if (1..=12).contains(&n) => n,
                        _ => 0,
                    };
                    match n {
                        1 => Some(KeyCode::F1),
                        2 => Some(KeyCode::F2),
                        3 => Some(KeyCode::F3),
                        4 => Some(KeyCode::F4),
                        5 => Some(KeyCode::F5),
                        6 => Some(KeyCode::F6),
                        7 => Some(KeyCode::F7),
                        8 => Some(KeyCode::F8),
                        9 => Some(KeyCode::F9),
                        10 => Some(KeyCode::F10),
                        11 => Some(KeyCode::F11),
                        12 => Some(KeyCode::F12),
                        _ => None,
                    }
                } else if name.len() == 1 && name.chars().all(|c| c.is_ascii_alphabetic()) {
                    keycode_from_char(name.chars().next().unwrap_or('\0').to_ascii_lowercase())
                } else if name.len() == 1 && name.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                    let d = name.chars().next().unwrap_or('0');
                    Some(match d {
                        '0' => KeyCode::Digit0,
                        '1' => KeyCode::Digit1,
                        '2' => KeyCode::Digit2,
                        '3' => KeyCode::Digit3,
                        '4' => KeyCode::Digit4,
                        '5' => KeyCode::Digit5,
                        '6' => KeyCode::Digit6,
                        '7' => KeyCode::Digit7,
                        '8' => KeyCode::Digit8,
                        _ => KeyCode::Digit9,
                    })
                } else if name.len() == 1 {
                    keycode_from_char(name.chars().next().unwrap_or('\0'))
                } else {
                    None
                }
            }
        };
        match k {
            Some(k) => code = k,
            None => unknown = Some(part.to_string()),
        }
    }
    (code, unknown)
}

fn keycode_from_char(c: char) -> Option<KeyCode> {
    match c {
        'a'..='z' => Some(match c {
            'a' => KeyCode::A,
            'b' => KeyCode::B,
            'c' => KeyCode::C,
            'd' => KeyCode::D,
            'e' => KeyCode::E,
            'f' => KeyCode::F,
            'g' => KeyCode::G,
            'h' => KeyCode::H,
            'i' => KeyCode::I,
            'j' => KeyCode::J,
            'k' => KeyCode::K,
            'l' => KeyCode::L,
            'm' => KeyCode::M,
            'n' => KeyCode::N,
            'o' => KeyCode::O,
            'p' => KeyCode::P,
            'q' => KeyCode::Q,
            'r' => KeyCode::R,
            's' => KeyCode::S,
            't' => KeyCode::T,
            'u' => KeyCode::U,
            'v' => KeyCode::V,
            'w' => KeyCode::W,
            'x' => KeyCode::X,
            'y' => KeyCode::Y,
            _ => KeyCode::Z,
        }),
        'A'..='Z' => keycode_from_char(c.to_ascii_lowercase()),
        '0' => Some(KeyCode::Digit0),
        '1' => Some(KeyCode::Digit1),
        '2' => Some(KeyCode::Digit2),
        '3' => Some(KeyCode::Digit3),
        '4' => Some(KeyCode::Digit4),
        '5' => Some(KeyCode::Digit5),
        '6' => Some(KeyCode::Digit6),
        '7' => Some(KeyCode::Digit7),
        '8' => Some(KeyCode::Digit8),
        '9' => Some(KeyCode::Digit9),
        '/' => Some(KeyCode::Slash),
        '.' => Some(KeyCode::Period),
        ',' => Some(KeyCode::Comma),
        '-' => Some(KeyCode::Minus),
        '+' => Some(KeyCode::Plus),
        _ => None,
    }
}

/* ---------------- GameKeyType ---------------- */

/// Upstream `KeyType::T` (function keys). The movement subset is ordered
/// identically to upstream; only keys the shell consumes so far are
/// enumerated (documented: the settings/loader UI surface and hotbar
/// slots land with their consumers).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameKeyType {
    Forward,
    Backward,
    Left,
    Right,
    Jump,
    Aux1,
    Sneak,
    Autoforward,
    Dig,
    Place,
    Esc,
    Chat,
    Cmd,
    Inventory,
    Drop,
    Zoom,
    Freemove,
    Fastmove,
    Noclip,
    Minimap,
    Mute,
}

/* ---------------- KeybindTable ---------------- */

/// The `keymap_*` binding table, from settings with upstream's 5.12
/// defaults as fallback (settings that are empty keep their default
/// empty, e.g. `keymap_autoforward`).
pub struct KeybindTable {
    bindings: Vec<(KeyCode, GameKeyType)>,
    /// Setting names that did not parse into a known key (warn-once list).
    pub unknown_bindings: Vec<String>,
}

/// Upstream `defaultsettings.cpp` defaults, encoded as
/// (setting name, scancode default) pairs — the comment values upstream
/// itself notes, i.e. `keymap_forward = KEY_KEY_W` is scancode 26 etc.
const DEFAULT_BINDINGS: &[(&str, &str)] = &[
    ("keymap_forward", "SYSTEM_SCANCODE_26"),   // W
    ("keymap_backward", "SYSTEM_SCANCODE_22"),  // S
    ("keymap_left", "SYSTEM_SCANCODE_4"),       // A
    ("keymap_right", "SYSTEM_SCANCODE_7"),      // D
    ("keymap_jump", "SYSTEM_SCANCODE_44"),      // Space
    ("keymap_sneak", "SYSTEM_SCANCODE_225"),    // LShift
    ("keymap_dig", "MOUSE_BUTTON_1"),           // LMB
    ("keymap_place", "MOUSE_BUTTON_3"),         // RMB
    ("keymap_drop", "SYSTEM_SCANCODE_20"),      // Q
    ("keymap_zoom", "SYSTEM_SCANCODE_29"),      // Z
    ("keymap_inventory", "SYSTEM_SCANCODE_12"), // I
    ("keymap_aux1", "SYSTEM_SCANCODE_8"),       // E
    ("keymap_chat", "SYSTEM_SCANCODE_23"),      // T
    ("keymap_cmd", "SYSTEM_SCANCODE_56"),       // /
    ("keymap_cmd_local", "SYSTEM_SCANCODE_55"), // .
    ("keymap_minimap", "SYSTEM_SCANCODE_25"),   // V
    ("keymap_console", "SYSTEM_SCANCODE_67"),   // F10
    ("keymap_freemove", "SYSTEM_SCANCODE_14"),  // K
    ("keymap_fastmove", "SYSTEM_SCANCODE_13"),  // J
    ("keymap_noclip", "SYSTEM_SCANCODE_11"),    // H
    ("keymap_mute", "SYSTEM_SCANCODE_16"),      // M
    ("keymap_pause", ""),                       // ESC (upstream: gamepad only default)
];

const SETTING_TO_KEY: &[(&str, GameKeyType)] = &[
    ("keymap_forward", GameKeyType::Forward),
    ("keymap_backward", GameKeyType::Backward),
    ("keymap_left", GameKeyType::Left),
    ("keymap_right", GameKeyType::Right),
    ("keymap_jump", GameKeyType::Jump),
    ("keymap_aux1", GameKeyType::Aux1),
    ("keymap_sneak", GameKeyType::Sneak),
    ("keymap_autoforward", GameKeyType::Autoforward),
    ("keymap_dig", GameKeyType::Dig),
    ("keymap_place", GameKeyType::Place),
    ("keymap_pause", GameKeyType::Esc),
    ("keymap_chat", GameKeyType::Chat),
    ("keymap_cmd", GameKeyType::Cmd),
    ("keymap_inventory", GameKeyType::Inventory),
    ("keymap_drop", GameKeyType::Drop),
    ("keymap_zoom", GameKeyType::Zoom),
    ("keymap_freemove", GameKeyType::Freemove),
    ("keymap_fastmove", GameKeyType::Fastmove),
    ("keymap_noclip", GameKeyType::Noclip),
    ("keymap_minimap", GameKeyType::Minimap),
    ("keymap_mute", GameKeyType::Mute),
];

impl KeybindTable {
    /// Load from a settings object (`minetest.conf`). Missing or empty
    /// settings fall back to the upstream defaults.
    pub fn from_settings(settings: &Settings) -> KeybindTable {
        let mut bindings = Vec::new();
        let mut unknown_bindings = Vec::new();
        for (name, key) in SETTING_TO_KEY {
            let value = settings.get_no_ex(name).unwrap_or_default();
            let value = value.trim().to_string();
            let fallback = DEFAULT_BINDINGS
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| *v)
                .unwrap_or("");
            let effective = if value.is_empty() { fallback } else { &value };
            if effective.is_empty() {
                continue;
            }
            let (code, unknown) = parse_keycode(effective);
            if let Some(u) = unknown {
                unknown_bindings.push(format!("{name}: {u}"));
            }
            if code != KeyCode::None {
                bindings.push((code, *key));
            }
        }
        KeybindTable {
            bindings,
            unknown_bindings,
        }
    }

    /// The function key a code is bound to, if any.
    pub fn lookup(&self, code: KeyCode) -> Option<GameKeyType> {
        self.bindings
            .iter()
            .find(|(c, _)| *c == code)
            .map(|(_, k)| *k)
    }

    pub fn bindings(&self) -> &[(KeyCode, GameKeyType)] {
        &self.bindings
    }
}

/* ---------------- InputState ---------------- */

/// Held-key state + accumulated mouse movement. The window layer calls
/// `on_key_down`/`on_key_up`/`on_mouse_move` per event; the frame loop
/// reads [`InputState::keys_bitset`] (PlayerPos wire bits) and
/// [`InputState::mouse_delta`] (look input) then clears it.
pub struct InputState {
    keybinds: KeybindTable,
    held: Vec<GameKeyType>,
    mouse_dx: f32,
    mouse_dy: f32,
}

impl InputState {
    pub fn new(keybinds: KeybindTable) -> InputState {
        InputState {
            keybinds,
            held: Vec::new(),
            mouse_dx: 0.0,
            mouse_dy: 0.0,
        }
    }

    pub fn keybinds(&self) -> &KeybindTable {
        &self.keybinds
    }

    pub fn on_key_down(&mut self, code: KeyCode) {
        if let Some(k) = self.keybinds.lookup(code) {
            if !self.held.contains(&k) {
                self.held.push(k);
            }
        }
    }

    pub fn on_key_up(&mut self, code: KeyCode) {
        if let Some(k) = self.keybinds.lookup(code) {
            self.held.retain(|h| *h != k);
        }
    }

    pub fn is_down(&self, k: GameKeyType) -> bool {
        self.held.contains(&k)
    }

    pub fn on_mouse_move(&mut self, dx: f32, dy: f32) {
        self.mouse_dx += dx;
        self.mouse_dy += dy;
    }

    /// Take the accumulated mouse movement (for camera look) and clear it.
    pub fn take_mouse_delta(&mut self) -> (f32, f32) {
        let d = (self.mouse_dx, self.mouse_dy);
        self.mouse_dx = 0.0;
        self.mouse_dy = 0.0;
        d
    }

    /// The `TOSERVER_PLAYERPOS` `keyPressed` u32 bitfield
    /// (`PlayerControl::unpackKeysPressed`): bit 0 up, 1 down, 2 left,
    /// 3 right, 4 jump, 5 aux1, 6 sneak, 7 dig, 8 place, 9 zoom.
    pub fn keys_bitset(&self) -> u32 {
        let mut bits = 0u32;
        let mut set = |k: GameKeyType, bit: u32| {
            if self.is_down(k) {
                bits |= 1 << bit;
            }
        };
        set(GameKeyType::Forward, 0);
        set(GameKeyType::Backward, 1);
        set(GameKeyType::Left, 2);
        set(GameKeyType::Right, 3);
        set(GameKeyType::Jump, 4);
        set(GameKeyType::Aux1, 5);
        set(GameKeyType::Sneak, 6);
        set(GameKeyType::Dig, 7);
        set(GameKeyType::Place, 8);
        set(GameKeyType::Zoom, 9);
        bits
    }
}
