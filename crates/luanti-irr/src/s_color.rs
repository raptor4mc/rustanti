// SPDX-License-Identifier: LGPL-2.1-or-later
// Port of upstream `irr/include/SColor.h` (namespace `video`).
//
// Byte-pointer out-params (`toOpenGLColor`, `setData`, `getData`) become
// array/slice APIs. The bit-twiddling color conversion functions preserve
// every upstream quirk, including the sign-shifting trick in
// `A1R5G5B5toA8R8G8B8`.

use crate::irr_math::{clamp, max3_, min3_, round32};

/// An enum for the color format of textures used by the Irrlicht Engine.
/// NOTE: Byte order in memory is usually flipped (it's probably correct in
/// bitmap files, but flipped on reading). So for example ECF_A8R8G8B8 is BGRA
/// in memory same as in DX9's D3DFMT_A8R8G8B8 format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
#[allow(non_camel_case_types)]
pub enum ECOLOR_FORMAT {
    /// 16 bit color format used by the software driver.
    /// There are 5 bits for every color component, and a single bit is left
    /// for alpha information.
    ECF_A1R5G5B5 = 0,
    /// Standard 16 bit color format.
    ECF_R5G6B5,
    /// 24 bit color, no alpha channel, but 8 bit for red, green and blue.
    ECF_R8G8B8,
    /// Default 32 bit color format. 8 bits are used for every component:
    /// red, green, blue and alpha.
    ECF_A8R8G8B8,
    /// 16 bit format using 16 bits for the red channel.
    ECF_R16F,
    /// 32 bit format using 16 bits for the red and green channels.
    ECF_G16R16F,
    /// 64 bit format using 16 bits for the red, green, blue and alpha channels.
    ECF_A16B16G16R16F,
    /// 32 bit format using 32 bits for the red channel.
    ECF_R32F,
    /// 64 bit format using 32 bits for the red and green channels.
    ECF_G32R32F,
    /// 128 bit format using 32 bits for the red, green, blue and alpha channels.
    ECF_A32B32G32R32F,
    /// 8 bit format using 8 bits for the red channel.
    ECF_R8,
    /// 16 bit format using 8 bits for the red and green channels.
    ECF_R8G8,
    /// 16 bit format using 16 bits for the red channel.
    ECF_R16,
    /// 32 bit format using 16 bits for the red and green channels.
    ECF_R16G16,
    /// 32 bit format using 10 bits for R, G, B and 2 for alpha.
    ECF_A2R10G10B10,
    /// 16 bit format using 16 bits for depth.
    ECF_D16,
    /// 32 bit(?) format using 24 bits for depth.
    ECF_D24,
    /// 32 bit format using 32 bits for depth.
    ECF_D32,
    /// 32 bit format using 24 bits for depth and 8 bits for stencil.
    ECF_D24S8,
    /// Unknown color format:
    ECF_UNKNOWN,
}

/// Names for ECOLOR_FORMAT types
pub fn color_format_name(format: ECOLOR_FORMAT) -> &'static str {
    const NAMES: [&str; 21] = [
        "A1R5G5B5",
        "R5G6B5",
        "R8G8B8",
        "A8R8G8B8",
        "R16F",
        "G16R16F",
        "A16B16G16R16F",
        "R32F",
        "G32R32F",
        "A32B32G32R32F",
        "R8",
        "R8G8",
        "R16",
        "R16G16",
        "A2R10G10B10",
        "D16",
        "D24",
        "D32",
        "D24S8",
        "UNKNOWN",
        "",
    ];
    let idx = if (format as u32) < ECOLOR_FORMAT::ECF_UNKNOWN as u32 {
        format as usize
    } else {
        ECOLOR_FORMAT::ECF_UNKNOWN as usize
    };
    NAMES[idx]
}

/// Creates a 16 bit A1R5G5B5 color
pub fn rgba16(r: u32, g: u32, b: u32, a: u32) -> u16 {
    (((a & 0x80) << 8)
        | ((r & 0xF8) << 7)
        | ((g & 0xF8) << 2)
        | ((b & 0xF8) >> 3)) as u16
}

/// Creates a 16 bit A1R5G5B5 color
pub fn rgb16(r: u32, g: u32, b: u32) -> u16 {
    rgba16(r, g, b, 0xFF)
}

/// Creates a 16bit A1R5G5B5 color, based on 16bit input values
pub fn rgb16_from_16(r: u16, g: u16, b: u16) -> u16 {
    0x8000 | ((r & 0x1F) << 10) | ((g & 0x1F) << 5) | (b & 0x1F)
}

/// Converts a 32bit (X8R8G8B8) color to a 16bit A1R5G5B5 color
pub fn x8r8g8b8_to_a1r5g5b5(color: u32) -> u16 {
    (0x8000u32
        | ((color & 0x00F8_0000) >> 9)
        | ((color & 0x0000_F800) >> 6)
        | ((color & 0x0000_00F8) >> 3)) as u16
}

/// Converts a 32bit (A8R8G8B8) color to a 16bit A1R5G5B5 color
pub fn a8r8g8b8_to_a1r5g5b5(color: u32) -> u16 {
    (((color & 0x8000_0000) >> 16)
        | ((color & 0x00F8_0000) >> 9)
        | ((color & 0x0000_F800) >> 6)
        | ((color & 0x0000_00F8) >> 3)) as u16
}

/// Converts a 32bit (A8R8G8B8) color to a 16bit R5G6B5 color
pub fn a8r8g8b8_to_r5g6b5(color: u32) -> u16 {
    (((color & 0x00F8_0000) >> 8)
        | ((color & 0x0000_FC00) >> 5)
        | ((color & 0x0000_00F8) >> 3)) as u16
}

/// Convert A8R8G8B8 Color from A1R5G5B5 color
/// build a nicer 32bit Color by extending dest lower bits with source high bits.
pub fn a1r5g5b5_to_a8r8g8b8(color: u16) -> u32 {
    // upstream: (((-((s32)color & 0x00008000) >> (s32)31) & 0xFF000000) | ...)
    let neg = ((color as i32) & 0x0000_8000).wrapping_neg() >> 31;
    ((neg as u32) & 0xFF00_0000)
        | (((color as u32) & 0x0000_7C00) << 9)
        | (((color as u32) & 0x0000_7000) << 4)
        | (((color as u32) & 0x0000_03E0) << 6)
        | (((color as u32) & 0x0000_0380) << 1)
        | (((color as u32) & 0x0000_001F) << 3)
        | (((color as u32) & 0x0000_001C) >> 2)
}

/// Returns A8R8G8B8 Color from R5G6B5 color
pub fn r5g6b5_to_a8r8g8b8(color: u16) -> u32 {
    0xFF00_0000 | (((color & 0xF800) as u32) << 8) | (((color & 0x07E0) as u32) << 5)
        | (((color & 0x001F) as u32) << 3)
}

/// Returns A1R5G5B5 Color from R5G6B5 color
pub fn r5g6b5_to_a1r5g5b5(color: u16) -> u16 {
    0x8000 | ((((color & 0xFFC0) as u32) >> 1) as u16 | (color & 0x1F))
}

/// Returns R5G6B5 Color from A1R5G5B5 color
pub fn a1r5g5b5_to_r5g6b5(color: u16) -> u16 {
    (((color & 0x7FE0) as u32) << 1) as u16 | (color & 0x1F)
}

/// Class representing a 32 bit ARGB color.
/// The color values for alpha, red, green, and blue are stored in a single
/// u32. So all four values may be between 0 and 255.
/// Alpha in Irrlicht is non-premultiplied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, PartialOrd, Ord)]
pub struct SColor {
    /// color in A8R8G8B8 Format
    pub color: u32,
}

impl SColor {
    /// Default constructor
    pub const fn new() -> Self {
        SColor { color: 0 }
    }

    /// Constructs the color from 4 values representing the alpha, red, green
    /// and blue component. Must be values between 0 and 255.
    pub const fn argb(a: u32, r: u32, g: u32, b: u32) -> Self {
        SColor {
            color: ((a & 0xff) << 24) | ((r & 0xff) << 16) | ((g & 0xff) << 8) | (b & 0xff),
        }
    }

    /// Constructs the color from a 32 bit value. Could be another color.
    pub const fn from_u32(clr: u32) -> Self {
        SColor { color: clr }
    }

    /// Returns the alpha component of the color.
    /// 0 is fully transparent, 255 is fully opaque.
    pub const fn get_alpha(&self) -> u32 {
        self.color >> 24
    }

    /// Returns the red component of the color.
    pub const fn get_red(&self) -> u32 {
        (self.color >> 16) & 0xff
    }

    /// Returns the green component of the color.
    pub const fn get_green(&self) -> u32 {
        (self.color >> 8) & 0xff
    }

    /// Returns the blue component of the color.
    pub const fn get_blue(&self) -> u32 {
        self.color & 0xff
    }

    /// Get an approximate brightness value of the color in the range [0,255]
    pub fn get_brightness(&self) -> f32 {
        0.3 * self.get_red() as f32 + 0.59 * self.get_green() as f32
            + 0.11 * self.get_blue() as f32
    }

    /// Sets the alpha component of the Color.
    pub fn set_alpha(&mut self, a: u32) {
        self.color = ((a & 0xff) << 24) | (self.color & 0x00ff_ffff);
    }

    /// Sets the red component of the Color.
    pub fn set_red(&mut self, r: u32) {
        self.color = ((r & 0xff) << 16) | (self.color & 0xff00_ffff);
    }

    /// Sets the green component of the Color.
    pub fn set_green(&mut self, g: u32) {
        self.color = ((g & 0xff) << 8) | (self.color & 0xffff_00ff);
    }

    /// Sets the blue component of the Color.
    pub fn set_blue(&mut self, b: u32) {
        self.color = (b & 0xff) | (self.color & 0xffff_ff00);
    }

    /// Calculates a 16 bit A1R5G5B5 value of this color.
    pub fn to_a1r5g5b5(&self) -> u16 {
        a8r8g8b8_to_a1r5g5b5(self.color)
    }

    /// Converts color to OpenGL color format (RGBA in 4 byte components).
    /// Returns [r, g, b, a].
    pub fn to_opengl_color(&self) -> [u8; 4] {
        [
            self.get_red() as u8,
            self.get_green() as u8,
            self.get_blue() as u8,
            self.get_alpha() as u8,
        ]
    }

    /// Sets all four components of the color at once.
    pub fn set_argb(&mut self, a: u32, r: u32, g: u32, b: u32) {
        self.color = ((a & 0xff) << 24) | ((r & 0xff) << 16) | ((g & 0xff) << 8) | (b & 0xff);
    }

    /// `set(u32 col)`
    pub fn set_u32(&mut self, col: u32) {
        self.color = col;
    }

    /// comparison operator: true if this color is smaller than the other one
    pub fn lt(&self, other: &Self) -> bool {
        self.color < other.color
    }

    /// Adds two colors in a gamma-incorrect way, clamped to 0..255 values
    pub fn add(&self, other: &Self) -> SColor {
        SColor::argb(
            crate::irr_math::min_(self.get_alpha() + other.get_alpha(), 255),
            crate::irr_math::min_(self.get_red() + other.get_red(), 255),
            crate::irr_math::min_(self.get_green() + other.get_green(), 255),
            crate::irr_math::min_(self.get_blue() + other.get_blue(), 255),
        )
    }

    /// Interpolates the color with a f32 value to another color.
    /// Note that the interpolation is neither physically nor perceptually
    /// linear since it happens directly in the sRGB color space.
    /// d=0 returns other, d=1 returns this, values between interpolate.
    pub fn get_interpolated(&self, other: &Self, d: f32) -> SColor {
        let d = clamp(d, 0.0, 1.0);
        let inv = 1.0f32 - d;
        SColor::argb(
            round32(other.get_alpha() as f32 * inv + self.get_alpha() as f32 * d) as u32,
            round32(other.get_red() as f32 * inv + self.get_red() as f32 * d) as u32,
            round32(other.get_green() as f32 * inv + self.get_green() as f32 * d) as u32,
            round32(other.get_blue() as f32 * inv + self.get_blue() as f32 * d) as u32,
        )
    }

    /// set the color by expecting data in the given format
    pub fn set_data(&mut self, data: &[u8], format: ECOLOR_FORMAT) {
        match format {
            ECOLOR_FORMAT::ECF_A1R5G5B5 => {
                let v = u16::from_le_bytes([data[0], data[1]]);
                self.color = a1r5g5b5_to_a8r8g8b8(v);
            }
            ECOLOR_FORMAT::ECF_R5G6B5 => {
                let v = u16::from_le_bytes([data[0], data[1]]);
                self.color = r5g6b5_to_a8r8g8b8(v);
            }
            ECOLOR_FORMAT::ECF_A8R8G8B8 => {
                self.color = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
            }
            ECOLOR_FORMAT::ECF_R8G8B8 => {
                self.set_argb(255, data[0] as u32, data[1] as u32, data[2] as u32);
            }
            _ => {
                self.color = 0xffff_ffff;
            }
        }
    }

    /// Write the color to data in the defined format
    pub fn get_data(&self, data: &mut [u8], format: ECOLOR_FORMAT) {
        match format {
            ECOLOR_FORMAT::ECF_A1R5G5B5 => {
                let v = a8r8g8b8_to_a1r5g5b5(self.color).to_le_bytes();
                data[0] = v[0];
                data[1] = v[1];
            }
            ECOLOR_FORMAT::ECF_R5G6B5 => {
                let v = a8r8g8b8_to_r5g6b5(self.color).to_le_bytes();
                data[0] = v[0];
                data[1] = v[1];
            }
            ECOLOR_FORMAT::ECF_R8G8B8 => {
                data[0] = self.get_red() as u8;
                data[1] = self.get_green() as u8;
                data[2] = self.get_blue() as u8;
            }
            ECOLOR_FORMAT::ECF_A8R8G8B8 => {
                let v = self.color.to_le_bytes();
                data[0] = v[0];
                data[1] = v[1];
                data[2] = v[2];
                data[3] = v[3];
            }
            _ => {}
        }
    }
}

/// Class representing a color with four floats.
/// The color values for red, green, blue and alpha are each stored in a 32
/// bit floating point variable. So all four values may be between 0.0f and
/// 1.0f.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SColorf {
    /// red color component
    pub r: f32,
    /// green color component
    pub g: f32,
    /// blue component
    pub b: f32,
    /// alpha color component
    pub a: f32,
}

impl Default for SColorf {
    /// Default constructor: red, green and blue to 0.0f and alpha to 1.0f.
    fn default() -> Self {
        SColorf::new(0.0, 0.0, 0.0, 1.0)
    }
}

impl SColorf {
    /// Constructs a color from up to four color values
    pub fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        SColorf { r, g, b, a }
    }

    /// Constructs a color from 32 bit Color without gamma correction
    pub fn from_scolor(c: SColor) -> Self {
        let inv = 1.0f32 / 255.0;
        SColorf::new(
            c.get_red() as f32 * inv,
            c.get_green() as f32 * inv,
            c.get_blue() as f32 * inv,
            c.get_alpha() as f32 * inv,
        )
    }

    /// Converts this color to a SColor without gamma correction
    pub fn to_scolor(&self) -> SColor {
        SColor::argb(
            round32(self.a * 255.0) as u32,
            round32(self.r * 255.0) as u32,
            round32(self.g * 255.0) as u32,
            round32(self.b * 255.0) as u32,
        )
    }

    /// Sets three color components to new values at once.
    pub fn set_rgb(&mut self, rr: f32, gg: f32, bb: f32) {
        self.r = rr;
        self.g = gg;
        self.b = bb;
    }

    /// Sets all four color components to new values at once.
    pub fn set_rgba(&mut self, aa: f32, rr: f32, gg: f32, bb: f32) {
        self.a = aa;
        self.r = rr;
        self.g = gg;
        self.b = bb;
    }

    /// Interpolates the color with a f32 value to another color
    pub fn get_interpolated(&self, other: &Self, d: f32) -> SColorf {
        let d = clamp(d, 0.0, 1.0);
        let inv = 1.0f32 - d;
        SColorf::new(
            other.r * inv + self.r * d,
            other.g * inv + self.g * d,
            other.b * inv + self.b * d,
            other.a * inv + self.a * d,
        )
    }

    /// Returns the alpha component of the color in the range 0.0
    /// (transparent) to 1.0 (opaque)
    pub fn get_alpha(&self) -> f32 {
        self.a
    }
    /// Returns the red component of the color in the range 0.0 to 1.0
    pub fn get_red(&self) -> f32 {
        self.r
    }
    /// Returns the green component of the color in the range 0.0 to 1.0
    pub fn get_green(&self) -> f32 {
        self.g
    }
    /// Returns the blue component of the color in the range 0.0 to 1.0
    pub fn get_blue(&self) -> f32 {
        self.b
    }
}

/// Class representing a color in HSL format.
/// The color values for hue, saturation, luminance are stored in 32bit
/// floating point variables. Hue is in range [0,360], Luminance and
/// Saturation are in percent [0,100].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SColorHSL {
    pub hue: f32,
    pub saturation: f32,
    pub luminance: f32,
}

impl Default for SColorHSL {
    fn default() -> Self {
        SColorHSL::new(0.0, 0.0, 0.0)
    }
}

impl SColorHSL {
    pub fn new(h: f32, s: f32, l: f32) -> Self {
        SColorHSL {
            hue: h,
            saturation: s,
            luminance: l,
        }
    }

    pub fn from_rgb(&mut self, color: &SColorf) {
        let max_val = max3_(color.get_red(), color.get_green(), color.get_blue());
        let min_val = min3_(color.get_red(), color.get_green(), color.get_blue());
        self.luminance = (max_val + min_val) * 50.0;
        if (max_val - min_val).abs() <= crate::irr_math::ROUNDING_ERROR_F32 {
            self.hue = 0.0;
            self.saturation = 0.0;
            return;
        }

        let delta = max_val - min_val;
        if self.luminance <= 50.0 {
            self.saturation = delta / (max_val + min_val);
        } else {
            self.saturation = delta / (2.0 - max_val - min_val);
        }
        self.saturation *= 100.0;

        if (max_val - color.get_red()).abs() <= crate::irr_math::ROUNDING_ERROR_F32 {
            self.hue = (color.get_green() - color.get_blue()) / delta;
        } else if (max_val - color.get_green()).abs() <= crate::irr_math::ROUNDING_ERROR_F32 {
            self.hue = 2.0 + ((color.get_blue() - color.get_red()) / delta);
        } else {
            // blue is max
            self.hue = 4.0 + ((color.get_red() - color.get_green()) / delta);
        }

        self.hue *= 60.0;
        while self.hue < 0.0 {
            self.hue += 360.0;
        }
    }

    #[allow(clippy::needless_late_init, clippy::wrong_self_convention)] // upstream HSL->RGB port keeps the late-bound temporaries
    pub fn to_rgb(&self, color: &mut SColorf) {
        let l = self.luminance / 100.0;
        if self.saturation.abs() <= crate::irr_math::ROUNDING_ERROR_F32 {
            // grey
            color.set_rgba(l, l, l, color.get_alpha());
            return;
        }

        let rm2;
        if self.luminance <= 50.0 {
            rm2 = l + l * (self.saturation / 100.0);
        } else {
            rm2 = l + (1.0 - l) * (self.saturation / 100.0);
        }

        let rm1 = 2.0 * l - rm2;

        let h = self.hue / 360.0;
        color.set_rgb(
            self.to_rgb1(rm1, rm2, h + 1.0 / 3.0),
            self.to_rgb1(rm1, rm2, h),
            self.to_rgb1(rm1, rm2, h - 1.0 / 3.0),
        );
    }

    // algorithm from Foley/Van-Dam
    #[allow(clippy::wrong_self_convention)] // internal HSL helper kept like upstream naming
    fn to_rgb1(&self, mut rm1: f32, rm2: f32, mut rh: f32) -> f32 {
        if rh < 0.0 {
            rh += 1.0;
        }
        if rh > 1.0 {
            rh -= 1.0;
        }

        if rh < 1.0 / 6.0 {
            rm1 = rm1 + (rm2 - rm1) * rh * 6.0;
        } else if rh < 0.5 {
            rm1 = rm2;
        } else if rh < 2.0 / 3.0 {
            rm1 = rm1 + (rm2 - rm1) * ((2.0 / 3.0) - rh) * 6.0;
        }

        rm1
    }
}
