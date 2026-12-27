//! Lower level lighting basics (upstream: src/light.h + light.cpp).
//!
//! The client-only LUT machinery is ported with the gamma/table passed as
//! explicit parameters instead of reading g_settings.

pub const LIGHT_MAX: u8 = 14;
/// Light is stored as 4 bits, thus 15 is the maximum.
pub const LIGHT_SUN: u8 = 15;

/// 0 <= daylight_factor <= 1000
/// 0 <= lightday, lightnight <= LIGHT_SUN
/// 0 <= return value <= LIGHT_SUN
pub fn blend_light(daylight_factor: u32, lightday: u8, lightnight: u8) -> u8 {
    let c: u32 = 1000;
    let mut l = ((daylight_factor * lightday as u32)
        + ((c - daylight_factor) * lightnight as u32))
        / c;
    if l > LIGHT_SUN as u32 {
        l = LIGHT_SUN as u32;
    }
    l as u8
}

/// In-memory light LUT (upstream `light_LUT` / `light_decode_table`).
#[derive(Debug, Clone)]
pub struct LightLut {
    table: [u8; LIGHT_SUN as usize + 1],
}

impl Default for LightLut {
    fn default() -> Self {
        // Without any curve set, decode light linearly like the gamma curve
        // setup would not have happened; upstream starts from whatever
        // set_light_curve produced, but a static linear table is the closest
        // neutral stand-in for server-side use.
        LightLut {
            table: core::array::from_fn(|i| ((i as f32 / LIGHT_SUN as f32) * 255.0) as u8),
        }
    }
}

impl LightLut {
    /// `decode_light`: 0 <= light <= LIGHT_SUN, 0 <= return value <= 255
    pub fn decode_light(&self, mut light: u8) -> u8 {
        if light > LIGHT_SUN {
            light = LIGHT_SUN;
        }
        self.table[light as usize]
    }

    /// `decode_light_f`: 0.0 <= light <= 1.0, 0.0 <= return value <= 1.0
    pub fn decode_light_f(&self, mut light_f: f32) -> f32 {
        light_f = light_f.max(0.0);
        let scaled = light_f * LIGHT_SUN as f32;
        let in_part = scaled.trunc();
        let fr = scaled.fract();
        let light_i = in_part as u32;
        if light_i >= LIGHT_SUN as u32 {
            return self.table[LIGHT_SUN as usize] as f32 / 255.0;
        }
        let l0 = self.table[light_i as usize];
        let l1 = self.table[light_i as usize + 1];
        (l0 as f32 * (1.0 - fr) + l1 as f32 * fr) / 255.0
    }

    /// `set_light_curve(gamma)` with the lighting_* parameters given
    /// explicitly instead of read from g_settings.
    pub fn set_light_curve(
        &mut self,
        gamma: f32,
        alpha: f32,
        beta: f32,
        boost: f32,
        center: f32,
        sigma: f32,
    ) {
        let rangelim = |v: f32, lo: f32, hi: f32| v.clamp(lo, hi);
        let alpha = rangelim(alpha, 0.0, 3.0);
        let beta = rangelim(beta, 0.0, 3.0);
        let a = alpha + beta - 2.0;
        let b = 3.0 - 2.0 * alpha - beta;
        let c = alpha;
        let boost = rangelim(boost, 0.0, 0.4);
        let center = rangelim(center, 0.0, 1.0);
        let sigma = rangelim(sigma, 0.0, 0.4);
        let gamma = rangelim(gamma, 0.33, 3.0);

        self.table[0] = 0;
        self.table[LIGHT_SUN as usize] = 255;

        for i in 1..LIGHT_SUN as usize {
            let x = i as f32 / LIGHT_SUN as f32;
            let mut brightness = if x >= 1.0 {
                1.0
            } else {
                let x = x.max(0.0);
                let mut b2 = ((a * x + b) * x + c) * x;
                b2 += boost * (-0.5 * ((x - center) / sigma).powi(2)).exp();
                if b2 <= 0.0 {
                    0.0
                } else if b2 >= 1.0 {
                    1.0
                } else {
                    b2.powf(1.0 / gamma)
                }
            };
            let _ = &mut brightness;
            let v = (255.0 * brightness) as i32;
            self.table[i] = v.clamp(0, 255) as u8;
            // Ensure light brightens with each level
            if self.table[i] <= self.table[i - 1] {
                self.table[i] = self.table[i - 1].min(254) + 1;
            }
        }
    }

    /// `set_light_table(data, gamma)`
    pub fn set_light_table(&mut self, data: &[u8; LIGHT_SUN as usize + 1], gamma: f32) {
        let gamma = gamma.clamp(0.33, 3.0);
        for i in 0..=LIGHT_SUN as usize {
            let brightness = (data[i] as f32 / 255.0).powf(1.0 / gamma);
            let v = (255.0 * brightness) as i32;
            self.table[i] = v.clamp(0, 255) as u8;
        }
    }

    pub fn table(&self) -> &[u8; LIGHT_SUN as usize + 1] {
        &self.table
    }
}
