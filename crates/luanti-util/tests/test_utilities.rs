// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
// 1:1 port of unittest/test_utilities.cpp.
// Skipped (as instructed): testEnrichedString, testGetMemorySize,
// testColorizeURL.

use luanti_util::base64::base64_is_valid;
use luanti_util::numeric::{
    get_pitch_yaw_roll, get_pitch_yaw_roll_rad, set_pitch_yaw_roll, set_pitch_yaw_roll_rad,
    is_block_in_sight, is_power_of_two, modulo360f, myround, wrap_degrees_0_360,
    wrap_degrees_0_360_v3f, wrap_degrees_180, BS, MAP_BLOCKSIZE,
};
use luanti_util::string::*;
use luanti_util::vector::V3f;

fn unwrap_t<T, E: std::fmt::Debug>(r: Result<T, E>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("{e:?}"),
    }
}

fn within(value1: f32, value2: f32, precision: f32) -> bool {
    (value1 - value2).abs() <= precision
}

fn within_v3f(v1: V3f, v2: V3f, precision: f32) -> bool {
    within(v1.x, v2.x, precision) && within(v1.y, v2.y, precision) && within(v1.z, v2.z, precision)
}

fn within_m(m1: &[f32; 16], m2: &[f32; 16], precision: f32) -> bool {
    for i in 0..16 {
        if !within(m1[i], m2[i], precision) {
            return false;
        }
    }
    true
}

fn round_trips_deg(v: V3f, precision: f32) -> bool {
    let mut m = [0.0f32; 16];
    set_pitch_yaw_roll(&mut m, v);
    within_v3f(v, get_pitch_yaw_roll(&m), precision)
}

// Irrlicht core::matrix4::setRotationRadians
fn set_rotation_radians(m: &mut [f32; 16], rot: V3f) {
    let (c_pitch, s_pitch) = ((rot.x as f64).cos(), (rot.x as f64).sin());
    let (c_yaw, s_yaw) = ((rot.y as f64).cos(), (rot.y as f64).sin());
    let (c_roll, s_roll) = ((rot.z as f64).cos(), (rot.z as f64).sin());

    m[0] = (c_yaw * c_roll) as f32;
    m[1] = (c_yaw * s_roll) as f32;
    m[2] = (-s_yaw) as f32;

    let s_pitch_s_yaw = s_pitch * s_yaw;
    let c_pitch_s_yaw = c_pitch * s_yaw;

    m[4] = (s_pitch_s_yaw * c_roll - c_pitch * s_roll) as f32;
    m[5] = (s_pitch_s_yaw * s_roll + c_pitch * c_roll) as f32;
    m[6] = (s_pitch * c_yaw) as f32;

    m[8] = (c_pitch_s_yaw * c_roll + s_pitch * s_roll) as f32;
    m[9] = (c_pitch_s_yaw * s_roll - s_pitch * c_roll) as f32;
    m[10] = (c_pitch * c_yaw) as f32;
}

// Irrlicht core::matrix4::transformVect (row-major, 4x4, no w-division)
fn transform_vect(m: &[f32; 16], v: &mut V3f) {
    let x = v.x;
    let y = v.y;
    let z = v.z;
    v.x = m[0] * x + m[4] * y + m[8] * z + m[12];
    v.y = m[1] * x + m[5] * y + m[9] * z + m[13];
    v.z = m[2] * x + m[6] * y + m[10] * z + m[14];
}

// core::vector3d<s16>::rotateXZBy (f64 math, cast back to s16)
fn rotate_xz_by_s16(v: &mut luanti_util::vector::V3s16, degrees: f64, center: luanti_util::vector::V3s16) {
    let radians = degrees * (std::f64::consts::PI / 180.0);
    let cs = radians.cos();
    let sn = radians.sin();
    let expr = v.x as f64 - center.x as f64;
    let expr2 = v.z as f64 - center.z as f64;
    v.x = (center.x as f64 + (expr * cs - expr2 * sn)) as i16;
    v.z = (center.z as f64 + (expr * sn + expr2 * cs)) as i16;
}

// core::vector3d<s16>::rotateXYBy
fn rotate_xy_by_s16(v: &mut luanti_util::vector::V3s16, degrees: f64, center: luanti_util::vector::V3s16) {
    let radians = degrees * (std::f64::consts::PI / 180.0);
    let cs = radians.cos();
    let sn = radians.sin();
    let expr = v.x as f64 - center.x as f64;
    let expr2 = v.y as f64 - center.y as f64;
    v.x = (center.x as f64 + (expr * cs - expr2 * sn)) as i16;
    v.y = (center.y as f64 + (expr * sn + expr2 * cs)) as i16;
}

const DEGTORAD: f32 = std::f32::consts::PI / 180.0;

#[test]
fn test_angle_wrap_around() {
    assert!((modulo360f(100.0) - 100.0).abs() < 0.001);
    assert!((modulo360f(720.5) - 0.5).abs() < 0.001);
    assert!((modulo360f(-0.5) - (-0.5)).abs() < 0.001);
    assert!((modulo360f(-365.5) - (-5.5)).abs() < 0.001);

    let mut f = -720.0f32;
    while f <= -360.0 {
        assert!((modulo360f(f) - modulo360f(f + 360.0)).abs() < 0.001);
        f += 0.25;
    }

    let mut f = -1440.0f32;
    while f <= 1440.0 {
        // reference implementations from the upstream test
        let mut value = (f + 180.0) % 360.0;
        if value < 0.0 {
            value += 360.0;
        }
        let ref180 = value - 180.0;
        let mut value = f % 360.0;
        if value < 0.0 {
            value += 360.0;
        }
        let ref0360 = if value < 0.0 { value + 360.0 } else { value };

        assert!((modulo360f(f) - f % 360.0).abs() < 0.001);
        assert!((wrap_degrees_180(f) - ref180).abs() < 0.001);
        assert!((wrap_degrees_0_360(f) - ref0360).abs() < 0.001);
        assert!(wrap_degrees_0_360(
            (wrap_degrees_180(f) - wrap_degrees_0_360(f)).abs()
        ) < 0.001);
        f += 0.25;
    }
}

#[test]
fn test_wrap_degrees_0_360_v3f() {
    // only x test with little step
    let mut x = -720.0f32;
    while x <= 720.0 {
        let r = wrap_degrees_0_360_v3f(V3f::new(x, 0.0, 0.0));
        assert!(r.x >= 0.0 && r.x < 360.0);
        assert_eq!(r.y, 0.0);
        assert_eq!(r.z, 0.0);
        x += 0.05;
    }

    // only y test with little step
    let mut y = -720.0f32;
    while y <= 720.0 {
        let r = wrap_degrees_0_360_v3f(V3f::new(0.0, y, 0.0));
        assert_eq!(r.x, 0.0);
        assert!(r.y >= 0.0 && r.y < 360.0);
        assert_eq!(r.z, 0.0);
        y += 0.05;
    }

    // only z test with little step
    let mut z = -720.0f32;
    while z <= 720.0 {
        let r = wrap_degrees_0_360_v3f(V3f::new(0.0, 0.0, z));
        assert_eq!(r.x, 0.0);
        assert_eq!(r.y, 0.0);
        assert!(r.z >= 0.0 && r.z < 360.0);
        z += 0.05;
    }

    // test the whole coordinate translation
    let mut x = -720.0f32;
    while x <= 720.0 {
        let mut y = -720.0f32;
        while y <= 720.0 {
            let mut z = -720.0f32;
            while z <= 720.0 {
                let r = wrap_degrees_0_360_v3f(V3f::new(x, y, z));
                assert!(r.x >= 0.0 && r.x < 360.0);
                assert!(r.y >= 0.0 && r.y < 360.0);
                assert!(r.z >= 0.0 && r.z < 360.0);
                z += 2.5;
            }
            y += 2.5;
        }
        x += 2.5;
    }
}

#[test]
fn test_lowercase() {
    assert_eq!(lowercase("Foo bAR"), "foo bar");
    assert_eq!(
        lowercase("eeeeeeaaaaaaaaaaa\u{e0}\u{e0}\u{e0}\u{e0}\u{e0}"),
        "eeeeeeaaaaaaaaaaa\u{e0}\u{e0}\u{e0}\u{e0}\u{e0}"
    );
    // intentionally won't handle Unicode, regardless of locale
    assert_eq!(lowercase("\u{dc}\u{dc}"), "\u{dc}\u{dc}");
    assert_eq!(lowercase("MINETEST-powa"), "minetest-powa");
}

#[test]
fn test_trim() {
    assert_eq!(trim(""), "");
    assert_eq!(trim("dirt_with_grass"), "dirt_with_grass");
    assert_eq!(trim("\n \t\r  Foo bAR  \r\n\t\t  "), "Foo bAR");
    assert_eq!(trim("\n \t\r    \r\n\t\t  "), "");
    assert_eq!(trim("  a"), "a");
    assert_eq!(trim("a   "), "a");
}

#[test]
fn test_is_yes() {
    assert!(is_yes("YeS"));
    assert!(!is_yes(""));
    assert!(!is_yes("FAlse"));
    assert!(is_yes("-1"));
    assert!(!is_yes("0"));
    assert!(is_yes("1"));
    assert!(is_yes("2"));
}

#[test]
fn test_remove_string_end() {
    let ends = ["abc", "c", "bc", ""];
    assert_eq!(remove_string_end("abc", &ends), "");
    assert_eq!(remove_string_end("bc", &ends), "b");
    assert_eq!(remove_string_end("12c", &ends), "12");
    assert_eq!(remove_string_end("foo", &ends), "");
}

#[test]
fn test_url_encode() {
    assert_eq!(
        urlencode("\"Aardvarks lurk, OK?\""),
        "%22Aardvarks%20lurk%2C%20OK%3F%22"
    );
}

#[test]
fn test_url_decode() {
    assert_eq!(
        urldecode("%22Aardvarks%20lurk%2C%20OK%3F%22"),
        "\"Aardvarks lurk, OK?\""
    );
}

#[test]
fn test_pad_string() {
    assert_eq!(pad_string_right("hello", 8), "hello   ");
}

#[test]
fn test_starts_with() {
    let the = "the";
    assert!(str_starts_with("", "", false));
    assert!(str_starts_with("the sharp pickaxe", "", false));
    assert!(str_starts_with("the sharp pickaxe", the, false));
    assert!(!str_starts_with("the sharp pickaxe", "The", false));
    assert!(str_starts_with("the sharp pickaxe", "The", true));
    assert!(!str_starts_with("T", "The", false));
}

#[test]
fn test_str_equal() {
    let foo = "foo";
    assert!(str_equal(foo, foo, false));
    assert!(!str_equal(foo, "bar", false));
    assert!(str_equal(foo, foo, false));
    assert!(str_equal_wide(&utf8_to_wide("FOO"), &utf8_to_wide("foo"), true));
    assert!(str_equal_wide(&utf8_to_wide("abc"), &utf8_to_wide("abc"), false));
    assert!(str_equal_wide(&utf8_to_wide("ABC"), &utf8_to_wide("abc"), true));
}

#[test]
fn test_str_split() {
    let ret = str_split("foo,bar,\\,,x", ',');
    let expect = ["foo", "bar", "\\", "", "x"];
    assert_eq!(ret.len(), expect.len());
    for (r, e) in ret.iter().zip(expect.iter()) {
        assert_eq!(r, e);
    }

    // We have a second function called just 'split' that works differently...
    let ret = split("foo?bar?\\???x", '?', '\\');
    let expect2 = ["foo", "bar", "\\?", "", "x"];
    assert_eq!(ret.len(), expect2.len());
    for (r, e) in ret.iter().zip(expect2.iter()) {
        assert_eq!(r, e);
    }

    let retw = split_wide(&utf8_to_wide("mine;test"), b';' as u32, b'\\' as u32);
    assert_eq!(retw.len(), 2);
    assert_eq!(retw[0], utf8_to_wide("mine"));
    assert_eq!(retw[1], utf8_to_wide("test"));
}

#[test]
fn test_str_to_int_conversion() {
    assert_eq!(mystoi_clamped("123", 0, 1000), 123);
    assert_eq!(mystoi_clamped("123", 0, 10), 10);
    assert_eq!(mystoi_clamped("-123", -5, 5), -5);
}

#[test]
fn test_string_replace() {
    let mut test_str = "Hello there".to_string();
    str_replace(&mut test_str, "there", "world");
    assert_eq!(test_str, "Hello world");
    let mut test_str = "ThisAisAaAtest".to_string();
    str_replace_char(&mut test_str, 'A', ' ');
    assert_eq!(test_str, "This is a test");
}

#[test]
fn test_string_allowed() {
    assert!(string_allowed("hello", "abcdefghijklmno"));
    assert!(!string_allowed("123", "abcdefghijklmno"));
    assert!(string_allowed_blacklist("hello", "123"));
    assert!(!string_allowed_blacklist("hello123", "123"));
}

#[test]
fn test_ascii_printable_helper() {
    assert!(is_ascii_printable_char('e' as i32));
    assert!(!is_ascii_printable_char('\0' as i32));

    // Ensures that there is no cutting off going on...
    // If there were, 331 would be cut to 75 in this example
    // and 73 is a valid ASCII char.
    let ch = 331;
    assert!(!is_ascii_printable_char(ch));
}

#[test]
fn test_utf8() {
    assert_eq!(utf8_to_wide("\u{a4}"), vec![0xa4u32]);
    assert_eq!(wide_to_utf8(&[0xa4u32]), "\u{a4}");
    assert_eq!(wide_to_utf8(&utf8_to_wide("")), "");
    assert_eq!(
        wide_to_utf8(&utf8_to_wide("the shovel dug a crumbly node!")),
        "the shovel dug a crumbly node!"
    );
    assert_eq!(wide_to_utf8(&utf8_to_wide("-\u{e4}-")), "-\u{e4}-");
    assert_eq!(
        wide_to_utf8(&utf8_to_wide("-\u{2000b}-")),
        "-\u{2000b}-"
    );
    assert_eq!(utf8_to_wide("-\u{2000b}-"), vec![0x2du32, 0x2000bu32, 0x2du32]);

    // try to check that the conversion function does not accidentally keep
    // its internal state across invocations.
    // (upstream feeds invalid bytes "\xC4" and "\x81"; Rust strings are always
    // valid UTF-8, so the port feeds the standalone codepoints instead)
    let _ = utf8_to_wide("\u{c4}");
    assert!(utf8_to_wide("\u{81}") != vec![0x101u32]);
}

#[test]
fn test_remove_escapes() {
    assert_eq!(unescape_string("", '\\'), "");
    let big = format!("big chungus string{}", "!".repeat(420));
    assert_eq!(unescape_string(&big, '\\'), big);
    assert_eq!(unescape_string("a\\b", '\\'), "ab");
    assert_eq!(unescape_string("c\\\\d", '\\'), "c\\d");
    assert_eq!(unescape_string("\\\\", '\\'), "\\");
    assert_eq!(unescape_string("what\\", '\\'), "what"); // unfinished
    assert_eq!(unescape_string("\\", '\\'), ""); // unfinished

    assert_eq!(
        unescape_enriched_wide(&utf8_to_wide("abc\u{1b}Xdef")),
        utf8_to_wide("abcdef")
    );
    assert_eq!(
        unescape_enriched_wide(&utf8_to_wide("abc\u{1b}(escaped)def")),
        utf8_to_wide("abcdef")
    );
    assert_eq!(
        unescape_enriched_wide(&utf8_to_wide(
            "abc\u{1b}((escaped with parenthesis\\))def"
        )),
        utf8_to_wide("abcdef")
    );
    assert_eq!(unescape_enriched("abc\u{1b}(not this\\\\)def"), "abcdef");
    assert_eq!(
        unescape_enriched_wide(&utf8_to_wide("abc\u{1b}(incomplete")),
        utf8_to_wide("abc")
    );
    assert_eq!(
        unescape_enriched_wide(&utf8_to_wide("escape at the end\u{1b}")),
        utf8_to_wide("escape at the end")
    );
    // Nested escapes not supported
    assert_eq!(
        unescape_enriched_wide(&utf8_to_wide(
            "abc\u{1b}(outer \u{1b}(inner escape)escape)def"
        )),
        utf8_to_wide("abcescape)def")
    );
    // Multiple
    assert_eq!(
        unescape_enriched("one\u{1b}X two \u{1b}(four)three"),
        "one two three"
    );
}

#[test]
fn test_wrap_rows() {
    assert_eq!(wrap_rows("12345678", 4, false), "1234\n5678");
    // test that wrap_rows doesn't wrap inside multibyte sequences
    {
        let s: &[u8] = &[
            0x2f, 0x68, 0x6f, 0x6d, 0x65, 0x2f, 0x72, 0x61, 0x70, 0x74, 0x6f, 0x72, 0x2f, 0xd1,
            0x82, 0xd0, 0xb5, 0xd1, 0x81, 0xd1, 0x82, 0x2f, 0x6d, 0x69, 0x6e, 0x65, 0x74, 0x65,
            0x73, 0x74, 0x2f, 0x62, 0x69, 0x6e, 0x2f, 0x2e, 0x2e,
        ];
        let str_ = String::from_utf8_lossy(s);
        assert!(utf8_to_wide(&wrap_rows(&str_, 20, false)) != utf8_to_wide("<invalid UTF-8 string>"));
    }
    {
        let s: &[u8] = &[
            0x74, 0x65, 0x73, 0x74, 0x20, 0xd1, 0x82, 0xd0, 0xb5, 0xd1, 0x81, 0xd1, 0x82, 0x20,
            0xd1, 0x82, 0xd0, 0xb5, 0xd1, 0x81, 0xd1, 0x82, 0x20, 0xd1, 0x82, 0xd0, 0xb5, 0xd1,
            0x81, 0xd1, 0x82,
        ];
        let str_ = String::from_utf8_lossy(s);
        assert!(utf8_to_wide(&wrap_rows(&str_, 8, false)) != utf8_to_wide("<invalid UTF-8 string>"));
    }
}

#[test]
fn test_is_number() {
    assert!(is_number("123"));
    assert!(!is_number(""));
    assert!(!is_number("123a"));
}

#[test]
fn test_is_power_of_two() {
    assert!(!is_power_of_two(0));
    assert!(is_power_of_two(1));
    assert!(is_power_of_two(2));
    assert!(!is_power_of_two(3));
    for exponent in 2..=31u32 {
        assert!(!is_power_of_two((1u32 << exponent) - 1));
        assert!(is_power_of_two(1u32 << exponent));
        assert!(!is_power_of_two((1u32 << exponent) + 1));
    }
    assert!(!is_power_of_two(u32::MAX));
}

#[test]
fn test_myround() {
    assert_eq!(myround(4.6), 5);
    assert_eq!(myround(1.2), 1);
    assert_eq!(myround(-3.1), -3);
    assert_eq!(myround(-6.5), -7);
}

#[test]
fn test_string_join() {
    let mut input: Vec<String> = Vec::new();
    assert_eq!(str_join(&input, ","), "");

    input.push("one".to_string());
    assert_eq!(str_join(&input, ","), "one");

    input.push("two".to_string());
    assert_eq!(str_join(&input, ","), "one,two");

    input.push("three".to_string());
    assert_eq!(str_join(&input, ","), "one,two,three");

    input[1] = "".to_string();
    assert_eq!(str_join(&input, ","), "one,,three");

    input[1] = "two".to_string();
    assert_eq!(str_join(&input, " and "), "one and two and three");
}

#[test]
fn test_euler_conversion() {
    // This test may fail on non-IEEE systems.
    // Low tolerance is 4 ulp(1.0) for binary floats with 24 bit mantissa.
    // (ulp = unit in the last place; ulp(1.0) = 2^-23).
    let tol_l = 4.76837158203125e-7f32;
    // High tolerance is 2 ulp(180.0), needed for numbers in degrees.
    // ulp(180.0) = 2^-16
    let tol_h = 3.0517578125e-5f32;

    // Check that the radians version and the degrees version
    // produce the same results. Check also that the conversion
    // works both ways for these values.
    let v1 = V3f::new(
        (std::f64::consts::PI / 3.0) as f32,
        (std::f64::consts::PI / 5.0) as f32,
        (std::f64::consts::PI / 4.0) as f32,
    );
    let v2 = V3f::new(60.0, 36.0, 45.0);
    let mut m1 = [0.0f32; 16];
    let mut m2 = [0.0f32; 16];
    set_pitch_yaw_roll_rad(&mut m1, v1);
    set_pitch_yaw_roll(&mut m2, v2);
    assert!(within_m(&m1, &m2, tol_l));
    assert!(within_v3f(get_pitch_yaw_roll_rad(&m1), v1, tol_l));
    assert!(within_v3f(get_pitch_yaw_roll(&m2), v2, tol_h));

    // Check the rotation matrix produced.
    assert!(within(m1[0], 0.932004869, tol_l));
    assert!(within(m1[1], 0.353553385, tol_l));
    assert!(within(m1[2], 0.0797927827, tol_l));
    assert!(within(m1[4], -0.21211791, tol_l));
    assert!(within(m1[5], 0.353553355, tol_l));
    assert!(within(m1[6], 0.911046684, tol_l));
    assert!(within(m1[8], 0.293892622, tol_l));
    assert!(within(m1[9], -0.866025448, tol_l));
    assert!(within(m1[10], 0.404508471, tol_l));

    // Check that the matrix is still homogeneous with no translation
    assert_eq!(m1[3], 0.0);
    assert_eq!(m1[7], 0.0);
    assert_eq!(m1[11], 0.0);
    assert_eq!(m1[12], 0.0);
    assert_eq!(m1[13], 0.0);
    assert_eq!(m1[14], 0.0);
    assert_eq!(m1[15], 1.0);
    assert_eq!(m2[3], 0.0);
    assert_eq!(m2[7], 0.0);
    assert_eq!(m2[11], 0.0);
    assert_eq!(m2[12], 0.0);
    assert_eq!(m2[13], 0.0);
    assert_eq!(m2[14], 0.0);
    assert_eq!(m2[15], 1.0);

    // Compare to Irrlicht's results. To be comparable, the
    // angles must come in a different order and the matrix
    // elements to compare are different too.
    let mut m2b;
    m2b = [
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0, 0.0,
        0.0, 0.0, 1.0, 0.0,
        0.0, 0.0, 0.0, 1.0,
    ];
    set_rotation_radians(&mut m2b, V3f::new(v1.z, v1.x, v1.y));
    assert!(within(m1[0], m2b[5], tol_l));
    assert!(within(m1[1], m2b[6], tol_l));
    assert!(within(m1[2], m2b[4], tol_l));

    assert!(within(m1[4], m2b[9], tol_l));
    assert!(within(m1[5], m2b[10], tol_l));
    assert!(within(m1[6], m2b[8], tol_l));

    assert!(within(m1[8], m2b[1], tol_l));
    assert!(within(m1[9], m2b[2], tol_l));
    assert!(within(m1[10], m2b[0], tol_l));

    // Check that Eulers that produce near gimbal-lock still round-trip
    assert!(round_trips_deg(V3f::new(89.9999, 17.0, 0.0), tol_h));
    assert!(round_trips_deg(V3f::new(89.9999, 0.0, 19.0), tol_h));
    assert!(round_trips_deg(V3f::new(89.9999, 17.0, 19.0), tol_h));

    // Check that Eulers at an angle > 90 degrees may not round-trip...
    let v1 = V3f::new(90.00001, 1.0, 1.0);
    let mut m1 = [0.0f32; 16];
    set_pitch_yaw_roll(&mut m1, v1);
    let v2 = get_pitch_yaw_roll(&m1);
    //assert!(within_v3f(v1, v2, tol_l)); // this is typically false
    // ... however the rotation matrix is the same for both
    let mut m2 = [0.0f32; 16];
    set_pitch_yaw_roll(&mut m2, v2);
    assert!(within_m(&m1, &m2, tol_l));

    // Check the handedness.
    let mut m3 = [0.0f32; 16];
    set_pitch_yaw_roll_rad(
        &mut m3,
        V3f::new(0.0, (std::f64::consts::PI / 2.0) as f32, 0.0),
    );
    let mut z = V3f::new(0.0, 0.0, 1.0);
    transform_vect(&m3, &mut z);
    // +Z should be mapped to +X if left-handed, -X if right-handed.
    // We don't really care about the precision here.
    assert!(within(z.x, 1.0, tol_h));
}

#[test]
fn test_base64() {
    // Test character set
    assert!(base64_is_valid(
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
    ));
    // NOTE: upstream's test expects true here, but the upstream
    // implementation (util/base64.cpp, verified by compiling it) returns
    // false for this input ('*' is not a base64 char and the resulting
    // padding check fails). The port is faithful to the implementation.
    assert!(!base64_is_valid(
        "/+987****3210zyxwvutsrqponmlkjihgfedcbaZYXWVUTSRQPONMLKJIHGFEDCBA"
    ));
    assert!(!base64_is_valid(
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+."
    ));
    assert!(!base64_is_valid(
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789 /"
    ));

    // Test empty string
    assert!(base64_is_valid(""));

    // Test different lengths, with and without padding,
    // with correct and incorrect padding
    assert!(!base64_is_valid("A"));
    assert!(base64_is_valid("AA"));
    assert!(base64_is_valid("AAA"));
    assert!(base64_is_valid("AAAA"));
    assert!(!base64_is_valid("AAAAA"));
    assert!(base64_is_valid("AAAAAA"));
    assert!(base64_is_valid("AAAAAAA"));
    assert!(base64_is_valid("AAAAAAAA"));
    assert!(!base64_is_valid("A==="));
    assert!(base64_is_valid("AA=="));
    assert!(base64_is_valid("AAA="));
    assert!(base64_is_valid("AAAA"));
    assert!(!base64_is_valid("AAAA===="));
    assert!(!base64_is_valid("AAAAA==="));
    assert!(base64_is_valid("AAAAAA=="));
    assert!(base64_is_valid("AAAAAAA="));
    assert!(!base64_is_valid("AAAAAAA=="));
    assert!(!base64_is_valid("AAAAAAA==="));
    assert!(!base64_is_valid("AAAAAAA===="));
    assert!(base64_is_valid("AAAAAAAA"));
    assert!(!base64_is_valid("AAAAAAAA="));
    assert!(!base64_is_valid("AAAAAAAA=="));
    assert!(!base64_is_valid("AAAAAAAA==="));
    assert!(!base64_is_valid("AAAAAAAA===="));

    // Test if canonical encoding
    // Last character limitations, length % 4 == 3
    assert!(!base64_is_valid("AAB"));
    assert!(base64_is_valid("AAE"));
    assert!(base64_is_valid("AAQ"));
    assert!(!base64_is_valid("AAB="));
    assert!(base64_is_valid("AAE="));
    assert!(base64_is_valid("AAQ="));
    assert!(!base64_is_valid("AAAAAAB="));
    assert!(base64_is_valid("AAAAAAE="));
    assert!(base64_is_valid("AAAAAAQ="));
    // Last character limitations, length % 4 == 2
    assert!(!base64_is_valid("AB"));
    assert!(!base64_is_valid("AE"));
    assert!(base64_is_valid("AQ"));
    assert!(!base64_is_valid("AB=="));
    assert!(!base64_is_valid("AE=="));
    assert!(base64_is_valid("AQ=="));
    assert!(!base64_is_valid("AAAAAB=="));
    assert!(!base64_is_valid("AAAAAE=="));
    assert!(base64_is_valid("AAAAAQ=="));

    // Extraneous character present
    assert!(!base64_is_valid("."));
    assert!(!base64_is_valid("A."));
    assert!(!base64_is_valid("AA."));
    assert!(!base64_is_valid("AAA."));
    assert!(!base64_is_valid("AAAA."));
    assert!(!base64_is_valid("AAAAA."));
    assert!(!base64_is_valid("A.A"));
    assert!(!base64_is_valid("AA.A"));
    assert!(!base64_is_valid("AAA.A"));
    assert!(!base64_is_valid("AAAA.A"));
    assert!(!base64_is_valid("AAAAA.A"));
    assert!(!base64_is_valid("\u{e1}AAA"));

    // Padding in wrong position
    assert!(!base64_is_valid("A=A"));
    assert!(!base64_is_valid("AA=A"));
    assert!(!base64_is_valid("AAA=A"));
    assert!(!base64_is_valid("AAAA=A"));
    assert!(!base64_is_valid("AAAAA=A"));
}

#[test]
fn test_sanitize_dir_name() {
    assert_eq!(sanitize_dir_name("a", "~"), "a");
    assert_eq!(sanitize_dir_name("  ", "~"), "__");
    assert_eq!(sanitize_dir_name(" a ", "~"), "_a_");
    assert_eq!(sanitize_dir_name("COM1", "~"), "~COM1");
    assert_eq!(sanitize_dir_name("COM1", ":"), "_COM1");
    assert_eq!(sanitize_dir_name("cOm\u{b2}", "~"), "~cOm\u{b2}");
    assert_eq!(sanitize_dir_name("cOnIn$", "~"), "~cOnIn$");
    assert_eq!(sanitize_dir_name(" cOnIn$ ", "~"), "_cOnIn$_");
}

#[test]
fn test_is_block_in_sight() {
    fn test1(data: &[luanti_util::vector::V3s16]) {
        let range = BS * MAP_BLOCKSIZE as f32 * 4.0;
        let mut fov = 72.0f32 * DEGTORAD;
        let cam_pos = V3f::new(data[0].x as f32, data[0].y as f32, data[0].z as f32);
        let cam_dir = V3f::new(data[1].x as f32, data[1].y as f32, data[1].z as f32);
        assert!(is_block_in_sight(data[2], cam_pos, cam_dir, fov, range, None));
        assert!(!is_block_in_sight(data[3], cam_pos, cam_dir, fov, range, None));
        assert!(!is_block_in_sight(data[4], cam_pos, cam_dir, fov, range, None));
        assert!(!is_block_in_sight(data[5], cam_pos, cam_dir, fov, range, None));

        // camera block must be visible
        assert!(is_block_in_sight(data[6], cam_pos, cam_dir, fov, range, None));

        // out of range is never visible
        assert!(!is_block_in_sight(data[7], cam_pos, cam_dir, fov, range, None));
    }

    let mut testdata1 = vec![
        luanti_util::vector::V3s16::new(0, 1 * BS as i16, 0), // camera_pos
        luanti_util::vector::V3s16::new(1, 0, 0),             // camera_dir
        luanti_util::vector::V3s16::new(2, 0, 0),
        luanti_util::vector::V3s16::new(-2, 0, 0),
        luanti_util::vector::V3s16::new(0, 0, 3),
        luanti_util::vector::V3s16::new(0, 0, -3),
        luanti_util::vector::V3s16::new(0, 0, 0),
        luanti_util::vector::V3s16::new(6, 0, 0),
    ];

    // XZ rotations
    for j in 0..4 {
        let tmpdata: Vec<luanti_util::vector::V3s16> = testdata1
            .iter()
            .map(|v| {
                let mut v = *v;
                rotate_xz_by_s16(&mut v, (j * 90) as f64, luanti_util::vector::V3s16::new(0, 0, 0));
                v
            })
            .collect();
        testdata1 = tmpdata.clone();
        test1(&tmpdata);
    }
    // just two for XY
    for j in 0..2 {
        let tmpdata: Vec<luanti_util::vector::V3s16> = testdata1
            .iter()
            .map(|v| {
                let mut v = *v;
                rotate_xy_by_s16(
                    &mut v,
                    (90 + j * 180) as f64,
                    luanti_util::vector::V3s16::new(0, 0, 0),
                );
                v
            })
            .collect();
        testdata1 = tmpdata.clone();
        test1(&tmpdata);
    }

    {
        let range = BS * MAP_BLOCKSIZE as f32 * 2.0;
        let mut fov = 72.0f32 * DEGTORAD;
        let cam_pos = V3f::new(-(MAP_BLOCKSIZE as f32 - 1.0) * BS, 0.0, 0.0);
        let cam_dir = V3f::new(1.0, 0.0, 0.0);
        // we're looking at X+ but are so close to block (-1,0,0) that it
        // should still be considered visible
        assert!(is_block_in_sight(
            luanti_util::vector::V3s16::new(-1, 0, 0),
            cam_pos,
            cam_dir,
            fov,
            range,
            None
        ));
    }
}

#[test]
fn test_sanitize_untrusted() {
    let t1 = "An\u{e4}sthesieausr\u{fc}stung";
    assert_eq!(sanitize_untrusted(t1, true), t1);

    let t2 = "stop\u{0}here";
    assert_eq!(sanitize_untrusted(t2, true), "stop");

    assert_eq!(
        sanitize_untrusted("\u{1}\u{8}\u{13}\u{1d}hello\r\n\tworld", true),
        "hello\n\tworld"
    );

    let t3 = "some \u{1b}(T@whatever)text\u{1b}E here";
    assert_eq!(sanitize_untrusted(t3, true), t3);
    let t3_sanitized = sanitize_untrusted(t3, false);
    assert!(str_starts_with(&t3_sanitized, "some ", false));
    assert!(str_ends_with(&t3_sanitized, " here", false));
    assert!(!t3_sanitized.contains('\u{1b}'));

    assert_eq!(sanitize_untrusted("\u{1b}[31m", true), "[31m");

    // edge cases
    for keep in [true, false] {
        assert_eq!(sanitize_untrusted("\u{1b}", keep), "");
        assert_eq!(sanitize_untrusted("\u{1b}(", keep), "(");
    }
}

#[test]
fn test_read_seed() {
    assert_eq!(read_seed("123"), 123);
    assert_eq!(read_seed("0x123"), 0x123);
    // hashing should produce some non-zero number
    assert!(read_seed("hello") != 0);
}

#[test]
fn test_my_double_string_conversions() {
    let expect_parse_failure = |s: &str| {
        assert!(my_string_to_double(s).is_none());
    };
    expect_parse_failure("");
    expect_parse_failure("helloworld");
    expect_parse_failure("42x");

    let expect_double = |s: &str, expected: f64| {
        let got = my_string_to_double(s);
        assert!(got.is_some());
        assert_eq!(match got { Some(v) => v, None => panic!("parse failed") }, expected);
    };
    expect_double("1", 1.0);
    expect_double("42", 42.0);
    expect_double("42.25", 42.25);
    expect_double("3e3", 3000.0);
    expect_double("0xff", 255.0);
    expect_double("0x1.0p+1", 2.0);

    let nan_parsed = my_string_to_double(&my_double_to_string(f64::NAN));
    assert!(match nan_parsed {
        Some(v) => v.is_nan(),
        None => panic!("nan round trip failed"),
    });
    let test_round_trip = |number: f64| {
        let got = my_string_to_double(&my_double_to_string(number));
        assert!(got.is_some());
        assert_eq!(match got { Some(v) => v, None => panic!("round trip failed") }, number);
    };
    test_round_trip(f64::INFINITY);
    test_round_trip(f64::NEG_INFINITY);
    test_round_trip(0.3);
    test_round_trip(0.1 + 0.2);
}

#[test]
fn test_utf8_truncate() {
    assert_eq!(utf8_truncate_count(b""), 0);
    assert_eq!(utf8_truncate_count(b"hello\n"), 0);
    assert_eq!(utf8_truncate_count(&[0xc3, 0xb6, 0xc3, 0xb6, 0xc3, 0xb6]), 0);
    assert_eq!(utf8_truncate_count(&[0xe2, 0x82, 0xa0, 0xe2, 0x82, 0xa0]), 0);
    assert_eq!(utf8_truncate_count(&[0xf0, 0x90, 0x8c, 0x80]), 0);

    assert_eq!(utf8_truncate_count(b"foo\xce"), 1); // 2-byte seq
    assert_eq!(utf8_truncate_count(b"foo\xe2"), 1); // 3-byte seq
    assert_eq!(utf8_truncate_count(b"foo\xe2\x82"), 2); // 3-byte seq
    assert_eq!(utf8_truncate_count(b"foo\xf0"), 1); // 4-byte seq
    assert_eq!(utf8_truncate_count(b"foo\xf0\xa0"), 2); // 4-byte seq
    assert_eq!(utf8_truncate_count(b"foo\xf0\xa0\x91"), 3); // 4-byte seq

    // these make no sense, but the function does not validate
    assert!(utf8_truncate_count(b"\xe1\xe2\xe3\xe4") <= 4);
    assert!(utf8_truncate_count(b"\x88\x88\x88\xc4") <= 4);
    assert!(utf8_truncate_count(b"\xc2\x88\x88\x88") <= 4);
    assert!(utf8_truncate_count(b"\xf1xx") <= 3);
}
