// Port of the lighting helpers used by mapblock mesh generation
// (upstream: src/client/mapblock_mesh.cpp getInteriorLight/getFaceLight,
// src/light.cpp decode_light, src/client/mesh.cpp applyFacesShading,
// src/lighting.h encode_light / LightPair, src/client/content_mapblock.h
// LightInfo / LightFrame).
//
// NOTE: smooth lighting is NOT ported yet (later slice). These are the
// plain-lighting primitives; the smooth-lighting functions
// (getSmoothLightCorner, blendLight, ...) will be added with that slice.
//
// SPDX-License-Identifier: LGPL-2.1-or-later

use luanti_map::irr_math::{SColor, V3f};
use luanti_map::light::{LightLut, LIGHT_SUN};
use luanti_map::mapnode::{LightBank, MapNode};
use luanti_map::nodedef::NodeDefManager;

/// Port of LightPair (upstream src/client/content_mapblock.h).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LightPair {
    pub light_day: u8,
    pub light_night: u8,
}

impl LightPair {
    pub fn new_u16(value: u16) -> Self {
        LightPair {
            light_day: (value & 0xff) as u8,
            light_night: (value >> 8) as u8,
        }
    }
    pub fn new(day: u8, night: u8) -> Self {
        LightPair {
            light_day: day,
            light_night: night,
        }
    }
    pub fn new_float(a: f32, b: f32) -> Self {
        LightPair {
            light_day: clamp_round32(a) as u8,
            light_night: clamp_round32(b) as u8,
        }
    }
    pub fn to_u16(self) -> u16 {
        self.light_day as u16 | (self.light_night as u16) << 8
    }
}

fn round32(x: f32) -> i32 {
    if x >= 0.0 {
        (x + 0.5) as i32
    } else {
        (x - 0.5) as i32
    }
}

fn clamp_round32(x: f32) -> u32 {
    round32(x).clamp(0, 255) as u32
}

/// Port of LightInfo.
#[derive(Debug, Clone, Copy, Default)]
pub struct LightInfo {
    pub light_day: f32,
    pub light_night: f32,
    pub light_boosted: f32,
}

impl LightInfo {
    pub fn get_pair(self, sunlight_boost: f32) -> LightPair {
        LightPair::new_float(
            (1.0 - sunlight_boost) * self.light_day + sunlight_boost * self.light_boosted,
            self.light_night,
        )
    }
}

/// Port of LightFrame (smooth lighting corner data). Kept here so the later
/// smooth-lighting slice does not move public types around.
#[derive(Debug, Clone, Copy)]
pub struct LightFrame {
    pub lights_day: [f32; 8],
    pub lights_night: [f32; 8],
    pub sunlight: [bool; 8],
}

impl Default for LightFrame {
    fn default() -> Self {
        LightFrame {
            lights_day: [0.0; 8],
            lights_night: [0.0; 8],
            sunlight: [false; 8],
        }
    }
}

/// Port of getInteriorLight (both banks packed in a LightPair).
/// `increment` matches upstream (0 in mesh generation).
pub fn get_interior_light(n: &MapNode, increment: i32, ndef: &NodeDefManager) -> LightPair {
    let lut = LightLut::default();
    let day = interior_light_bank(LightBank::Day, n, increment, ndef, &lut);
    let night = interior_light_bank(LightBank::Night, n, increment, ndef, &lut);
    LightPair::new(day, night)
}

fn interior_light_bank(
    bank: LightBank,
    n: &MapNode,
    increment: i32,
    ndef: &NodeDefManager,
    lut: &LightLut,
) -> u8 {
    let f = ndef.get_lighting_flags(n.get_content());
    let light = n.get_light(bank, f);
    let light = (light as i32 + increment).clamp(0, LIGHT_SUN as i32) as u8;
    lut.decode_light(light)
}

/// Port of the single-bank getFaceLight (plain lighting).
fn get_face_light_bank(
    bank: LightBank,
    n: &MapNode,
    n2: &MapNode,
    ndef: &NodeDefManager,
    lut: &LightLut,
) -> u8 {
    let f1 = ndef.get_lighting_flags(n.get_content());
    let f2 = ndef.get_lighting_flags(n2.get_content());

    let l1 = n.get_light(bank, f1);
    let l2 = n2.get_light(bank, f2);
    let mut light = l1.max(l2);

    // Boost light level for light sources
    let light_source = f1.light_source.max(f2.light_source);
    light = light.max(light_source);

    lut.decode_light(light)
}

/// Port of the two-bank getFaceLight (plain lighting).
pub fn get_face_light(n: &MapNode, n2: &MapNode, ndef: &NodeDefManager) -> LightPair {
    let lut = LightLut::default();
    let day = get_face_light_bank(LightBank::Day, n, n2, ndef, &lut);
    let night = get_face_light_bank(LightBank::Night, n, n2, ndef, &lut);
    LightPair::new(day, night)
}

fn apply_shade_factor(color: &mut SColor, factor: f32) {
    let r = ((color.get_red() as f32 * factor).round() as i32).clamp(0, 255) as u32;
    let g = ((color.get_green() as f32 * factor).round() as i32).clamp(0, 255) as u32;
    let b = ((color.get_blue() as f32 * factor).round() as i32).clamp(0, 255) as u32;
    color.set_red(r);
    color.set_green(g);
    color.set_blue(b);
}

/// Port of applyFacesShading (upstream src/client/mesh.cpp).
pub fn apply_faces_shading(color: &mut SColor, normal: V3f) {
    // Some drawtypes have normals set to (0, 0, 0), this must result in
    // maximum brightness: shade factor 1.0.
    // Shade factors for aligned cube faces are:
    // +Y 1.000000 sqrt(1.0), -Y 0.447213 sqrt(0.2),
    // +-X 0.670820 sqrt(0.45), +-Z 0.836660 sqrt(0.7)
    let x2 = normal.x * normal.x;
    let y2 = normal.y * normal.y;
    let z2 = normal.z * normal.z;
    if normal.y < 0.0 {
        apply_shade_factor(color, 0.670_820 * x2 + 0.447_213 * y2 + 0.836_660 * z2);
    } else if x2 > 1e-3 || z2 > 1e-3 {
        apply_shade_factor(color, 0.670_820 * x2 + 1.000_000 * y2 + 0.836_660 * z2);
    }
}

/// Port of encode_light (upstream src/client/mapblock_mesh.cpp).
pub fn encode_light(light: LightPair, emissive_light: u8) -> SColor {
    // Get components
    let day = light.light_day as u32;
    let mut night = light.light_night as u32;
    // Add emissive light, multiplied by the magical number 2.5
    night += (emissive_light as u32 * 5) / 2;
    night = night.min(255);

    // Since we don't know if the day light is sunlight or artificial light,
    // assume it is artificial when the night light bank is also lit.
    let r: u32; // Ratio of sunlight
    let b: u32; // Average light?
    if day < night {
        r = 0;
        b = night / 2;
    } else if day == 0 {
        // can't divide by 0
        return SColor::argb(0, 0, 0, 0);
    } else {
        r = 255 - 255 * night / day;
        b = day / 2;
    }
    SColor::argb(r, b, b, b)
}
