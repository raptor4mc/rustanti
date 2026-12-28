// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2014 kwolekr, Ryan Kwolek <kwolekr@minetest.net>
//
// Port of upstream noise.h / noise.cpp (PseudoRandom, PcgRandom and the noise
// implementation).

use crate::numeric::myround;
use crate::vector::V3f;

const NOISE_MAGIC_X: u32 = 1619;
const NOISE_MAGIC_Y: u32 = 31337;
const NOISE_MAGIC_Z: u32 = 52591;
// Unsigned magic seed prevents undefined behavior.
const NOISE_MAGIC_SEED: u32 = 1013;

pub const NOISE_FLAG_DEFAULTS: u32 = 0x01;
pub const NOISE_FLAG_EASED: u32 = 0x02;
pub const NOISE_FLAG_ABSVALUE: u32 = 0x04;
/// TODO(hmmmm): implement these!
pub const NOISE_FLAG_POINTBUFFER: u32 = 0x08;
pub const NOISE_FLAG_SIMPLEX: u32 = 0x10;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlagDesc {
    pub name: &'static str,
    pub flag: u32,
}

pub const FLAGDESC_NOISEPARAMS: &[FlagDesc] = &[
    FlagDesc { name: "defaults", flag: NOISE_FLAG_DEFAULTS },
    FlagDesc { name: "eased", flag: NOISE_FLAG_EASED },
    FlagDesc { name: "absvalue", flag: NOISE_FLAG_ABSVALUE },
    FlagDesc { name: "pointbuffer", flag: NOISE_FLAG_POINTBUFFER },
    FlagDesc { name: "simplex", flag: NOISE_FLAG_SIMPLEX },
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NoiseParams {
    pub offset: f32,
    pub scale: f32,
    pub spread: V3f,
    pub seed: i32,
    pub octaves: u16,
    pub persist: f32,
    pub lacunarity: f32,
    pub flags: u32,
}

impl Default for NoiseParams {
    fn default() -> Self {
        NoiseParams {
            offset: 0.0,
            scale: 1.0,
            spread: V3f::new(250.0, 250.0, 250.0),
            seed: 12345,
            octaves: 3,
            persist: 0.6,
            lacunarity: 2.0,
            flags: NOISE_FLAG_DEFAULTS,
        }
    }
}

impl NoiseParams {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        offset: f32,
        scale: f32,
        spread: V3f,
        seed: i32,
        octaves: u16,
        persist: f32,
        lacunarity: f32,
        flags: u32,
    ) -> Self {
        NoiseParams {
            offset,
            scale,
            spread,
            seed,
            octaves,
            persist,
            lacunarity,
            flags,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PrngException(pub String);

impl std::fmt::Display for PrngException {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for PrngException {}

#[derive(Debug, Clone, PartialEq)]
pub struct InvalidNoiseParamsException(pub String);

impl std::fmt::Display for InvalidNoiseParamsException {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for InvalidNoiseParamsException {}

///////////////////////////////////////////////////////////////////////////////

pub struct PseudoRandom {
    m_next: i32,
}

impl PseudoRandom {
    pub const RANDOM_RANGE: u32 = 32767;

    pub fn new(seed: i32) -> Self {
        let mut r = PseudoRandom { m_next: 0 };
        r.seed(seed);
        r
    }

    pub fn seed(&mut self, seed: i32) {
        self.m_next = seed;
    }

    #[allow(clippy::should_implement_trait)] // upstream MTRandom::randStep-like next()
    pub fn next(&mut self) -> u32 {
        // m_next * 1103515245U + 12345U in wrapping u32 arithmetic, then stored
        // back as s32 (upstream relies on implementation-defined wrap).
        self.m_next = (self.m_next as u32)
            .wrapping_mul(1103515245)
            .wrapping_add(12345) as i32;
        // Signed division is required due to backwards compatibility
        ((self.m_next / 65536) as u32) % (Self::RANDOM_RANGE + 1)
    }

    pub fn range(&mut self, min: i32, max: i32) -> Result<i32, PrngException> {
        if max < min {
            return Err(PrngException("Invalid range (max < min)".to_string()));
        }
        /*
        Here, we ensure the range is not too large relative to RANDOM_MAX,
        as otherwise the effects of bias would become noticeable.  Unlike
        PcgRandom, we cannot modify this RNG's range as it would change the
        output of this RNG for reverse compatibility.
        */
        if (max as u32).wrapping_sub(min as u32) > (Self::RANDOM_RANGE + 1) / 5 {
            return Err(PrngException("Range too large".to_string()));
        }

        Ok((self.next() % ((max - min + 1) as u32)) as i32 + min)
    }

    // Allow save and restore of state
    pub fn get_state(&self) -> i32 {
        self.m_next
    }
}

pub struct PcgRandom {
    m_state: u64,
    m_inc: u64,
}

impl PcgRandom {
    pub const RANDOM_MIN: i32 = -0x7fffffff - 1;
    pub const RANDOM_MAX: i32 = 0x7fffffff;
    pub const RANDOM_RANGE: u32 = 0xffffffff;

    pub fn new(state: u64) -> Self {
        Self::with_seq(state, 0xda3e39cb94b95bdb)
    }

    pub fn with_seq(state: u64, seq: u64) -> Self {
        let mut r = PcgRandom { m_state: 0, m_inc: 0 };
        r.seed(state, seq);
        r
    }

    pub fn seed(&mut self, state: u64, seq: u64) {
        self.m_state = 0;
        self.m_inc = (seq << 1) | 1;
        self.next();
        self.m_state = self.m_state.wrapping_add(state);
        self.next();
    }

    #[allow(clippy::should_implement_trait)] // upstream MTRandom::randStep-like next()
    pub fn next(&mut self) -> u32 {
        let oldstate = self.m_state;
        self.m_state = oldstate.wrapping_mul(6364136223846793005).wrapping_add(self.m_inc);

        let xorshifted = (((oldstate >> 18) ^ oldstate) >> 27) as u32;
        let rot = (oldstate >> 59) as u32;
        (xorshifted >> rot) | (xorshifted << (rot.wrapping_neg() & 31))
    }

    pub fn range_u32(&mut self, bound: u32) -> u32 {
        // If the bound is 0, we cover the whole RNG's range
        if bound == 0 {
            return self.next();
        }

        if bound == 1 {
            return 0;
        }

        /*
            This is an optimization of the expression:
              0x100000000ull % bound
            since 64-bit modulo operations typically much slower than 32.
        */
        let threshold = bound.wrapping_neg() % bound;
        let mut r;

        /*
            If the bound is not a multiple of the RNG's range, it may cause bias.
            This can be solved by modifying the range of the RNG to become a
            multiple of bound by dropping values above the threshold.

            This loop may look dangerous, but will always terminate due to the
            RNG's property of uniformity.
        */
        loop {
            r = self.next();
            if r >= threshold {
                break;
            }
        }

        r % bound
    }

    pub fn range(&mut self, min: i32, max: i32) -> Result<i32, PrngException> {
        if max < min {
            return Err(PrngException("Invalid range (max < min)".to_string()));
        }

        // We have to use i64 arithmetic because otherwise this could overflow
        let bound = (max as i64 - min as i64 + 1) as u32;
        Ok(self.range_u32(bound) as i32 + min)
    }

    pub fn bytes(&mut self, out: &mut [u8]) {
        let mut bytes_left: i32 = 0;
        let mut r: u32 = 0;

        for outb in out.iter_mut() {
            if bytes_left == 0 {
                bytes_left = std::mem::size_of::<u32>() as i32;
                r = self.next();
            }

            *outb = (r & 0xFF) as u8;
            bytes_left -= 1;
            r >>= 8;
        }
    }

    pub fn rand_normal_dist(&mut self, min: i32, max: i32, num_trials: i32) -> Result<i32, PrngException> {
        let mut accum: i32 = 0;
        for _ in 0..num_trials {
            accum += self.range(min, max)?;
        }
        Ok(myround(accum as f32 / num_trials as f32))
    }

    // Allow save and restore of state
    pub fn get_state(&self) -> [u64; 2] {
        [self.m_state, self.m_inc]
    }

    pub fn set_state(&mut self, state: [u64; 2]) {
        self.m_state = state[0];
        self.m_inc = state[1];
    }
}

///////////////////////////////////////////////////////////////////////////////

#[inline]
pub fn noise2d(x: i32, y: i32, seed: i32) -> f32 {
    // Upstream relies on signed overflow wrapping; computed in wrapping u32.
    let n = (x as u32)
        .wrapping_mul(NOISE_MAGIC_X)
        .wrapping_add((y as u32).wrapping_mul(NOISE_MAGIC_Y))
        .wrapping_add((seed as u32).wrapping_mul(NOISE_MAGIC_SEED))
        & 0x7fffffff;
    let n = (n >> 13) ^ n;
    let n = n
        .wrapping_mul(n.wrapping_mul(n).wrapping_mul(60493).wrapping_add(19990303))
        .wrapping_add(1376312589)
        & 0x7fffffff;
    1.0_f32 - (n as i32) as f32 / 0x40000000 as f32
}

#[inline]
pub fn noise3d(x: i32, y: i32, z: i32, seed: i32) -> f32 {
    let n = (x as u32)
        .wrapping_mul(NOISE_MAGIC_X)
        .wrapping_add((y as u32).wrapping_mul(NOISE_MAGIC_Y))
        .wrapping_add((z as u32).wrapping_mul(NOISE_MAGIC_Z))
        .wrapping_add((seed as u32).wrapping_mul(NOISE_MAGIC_SEED))
        & 0x7fffffff;
    let n = (n >> 13) ^ n;
    let n = n
        .wrapping_mul(n.wrapping_mul(n).wrapping_mul(60493).wrapping_add(19990303))
        .wrapping_add(1376312589)
        & 0x7fffffff;
    1.0_f32 - (n as i32) as f32 / 0x40000000 as f32
}

#[inline]
fn dot_product(vx: f32, vy: f32, wx: f32, wy: f32) -> f32 {
    vx * wx + vy * wy
}

#[inline]
fn linear_interpolation(v0: f32, v1: f32, t: f32) -> f32 {
    v0 + (v1 - v0) * t
}

#[inline]
fn bi_linear_interpolation(v00: f32, v10: f32, v01: f32, v11: f32, x: f32, y: f32, eased: bool) -> f32 {
    let (x, y) = if eased { (ease_curve(x), ease_curve(y)) } else { (x, y) };
    let u = linear_interpolation(v00, v10, x);
    let v = linear_interpolation(v01, v11, x);
    linear_interpolation(u, v, y)
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn tri_linear_interpolation(
    v000: f32, v100: f32, v010: f32, v110: f32,
    v001: f32, v101: f32, v011: f32, v111: f32,
    x: f32, y: f32, z: f32,
    eased: bool,
) -> f32 {
    let (x, y, z) = if eased {
        (ease_curve(x), ease_curve(y), ease_curve(z))
    } else {
        (x, y, z)
    };
    let u = bi_linear_interpolation(v000, v100, v010, v110, x, y, false);
    let v = bi_linear_interpolation(v001, v101, v011, v111, x, y, false);
    linear_interpolation(u, v, z)
}

pub fn noise2d_value(x: f32, y: f32, seed: i32, eased: bool) -> f32 {
    // Calculate the integer coordinates
    let x0 = myfloor(x);
    let y0 = myfloor(y);
    // Calculate the remaining part of the coordinates
    let xl = x - x0 as f32;
    let yl = y - y0 as f32;
    // Get values for corners of square
    let v00 = noise2d(x0, y0, seed);
    let v10 = noise2d(x0 + 1, y0, seed);
    let v01 = noise2d(x0, y0 + 1, seed);
    let v11 = noise2d(x0 + 1, y0 + 1, seed);
    // Interpolate
    bi_linear_interpolation(v00, v10, v01, v11, xl, yl, eased)
}

pub fn noise3d_value(x: f32, y: f32, z: f32, seed: i32, eased: bool) -> f32 {
    // Calculate the integer coordinates
    let x0 = myfloor(x);
    let y0 = myfloor(y);
    let z0 = myfloor(z);
    // Calculate the remaining part of the coordinates
    let xl = x - x0 as f32;
    let yl = y - y0 as f32;
    let zl = z - z0 as f32;
    // Get values for corners of cube
    let v000 = noise3d(x0, y0, z0, seed);
    let v100 = noise3d(x0 + 1, y0, z0, seed);
    let v010 = noise3d(x0, y0 + 1, z0, seed);
    let v110 = noise3d(x0 + 1, y0 + 1, z0, seed);
    let v001 = noise3d(x0, y0, z0 + 1, seed);
    let v101 = noise3d(x0 + 1, y0, z0 + 1, seed);
    let v011 = noise3d(x0, y0 + 1, z0 + 1, seed);
    let v111 = noise3d(x0 + 1, y0 + 1, z0 + 1, seed);
    // Interpolate
    tri_linear_interpolation(v000, v100, v010, v110, v001, v101, v011, v111, xl, yl, zl, eased)
}

pub fn noise2d_fractal(x: f32, y: f32, seed: i32, octaves: i32, persistence: f32, eased: bool) -> f32 {
    let mut a: f32 = 0.0;
    let mut f: f32 = 1.0;
    let mut g: f32 = 1.0;
    for i in 0..octaves {
        a += g * noise2d_value(x * f, y * f, seed + i, eased);
        f *= 2.0;
        g *= persistence;
    }
    a
}

pub fn contour(v: f32) -> f32 {
    let v = v.abs();
    if v >= 1.0 {
        return 0.0;
    }
    1.0 - v
}

///////////////////////// [ Fractal value noise ] ////////////////////////////

pub fn noise_fractal_2d(np: &NoiseParams, x: f32, y: f32, seed: i32) -> f32 {
    let mut a: f32 = 0.0;
    let mut f: f32 = 1.0;
    let mut g: f32 = 1.0;

    let x = x / np.spread.x;
    let y = y / np.spread.y;
    let seed = seed + np.seed;

    for i in 0..np.octaves as usize {
        let mut noiseval = noise2d_value(
            x * f,
            y * f,
            seed + i as i32,
            np.flags & (NOISE_FLAG_DEFAULTS | NOISE_FLAG_EASED) != 0,
        );

        if np.flags & NOISE_FLAG_ABSVALUE != 0 {
            noiseval = noiseval.abs();
        }

        a += g * noiseval;
        f *= np.lacunarity;
        g *= np.persist;
    }

    np.offset + a * np.scale
}

pub fn noise_fractal_3d(np: &NoiseParams, x: f32, y: f32, z: f32, seed: i32) -> f32 {
    let mut a: f32 = 0.0;
    let mut f: f32 = 1.0;
    let mut g: f32 = 1.0;

    let x = x / np.spread.x;
    let y = y / np.spread.y;
    let z = z / np.spread.z;
    let seed = seed + np.seed;

    for i in 0..np.octaves as usize {
        let mut noiseval = noise3d_value(
            x * f,
            y * f,
            z * f,
            seed + i as i32,
            np.flags & NOISE_FLAG_EASED != 0,
        );

        if np.flags & NOISE_FLAG_ABSVALUE != 0 {
            noiseval = noiseval.abs();
        }

        a += g * noiseval;
        f *= np.lacunarity;
        g *= np.persist;
    }

    np.offset + a * np.scale
}

pub fn noise_fractal_2d_po(
    np: &NoiseParams, x: f32, xoff: f32, y: f32, yoff: f32, seed: i32,
) -> f32 {
    noise_fractal_2d(np, x + xoff * np.spread.x, y + yoff * np.spread.y, seed)
}

#[allow(clippy::too_many_arguments)] // mirrors upstream noise.h signatures
pub fn noise_fractal_3d_po(
    np: &NoiseParams, x: f32, xoff: f32, y: f32, yoff: f32, z: f32, zoff: f32, seed: i32,
) -> f32 {
    noise_fractal_3d(np, x + xoff * np.spread.x, y + yoff * np.spread.y, z + zoff * np.spread.z, seed)
}

/// Upstream `myfloor` quirk preserved: for exact negative integers the result
/// is one less than the mathematical floor (e.g. myfloor(-3.0) == -4).
#[inline]
pub fn myfloor(x: f32) -> i32 {
    if x < 0.0 {
        (x as i32) - 1
    } else {
        x as i32
    }
}

#[inline]
pub fn ease_curve(t: f32) -> f32 {
    t * t * t * (t * (6.0_f32 * t - 15.0_f32) + 10.0_f32)
}

/// Upstream Noise class. The buffers are owned by the struct.
#[derive(Debug, Clone)]
pub struct Noise {
    pub np: NoiseParams,
    pub seed: i32,
    pub sx: u32,
    pub sy: u32,
    pub sz: u32,
    pub noise_buf: Vec<f32>,
    pub value_buf: Vec<f32>,
    pub persist_buf: Option<Vec<f32>>,
    pub result: Vec<f32>,
}

impl Noise {
    pub fn new(np: &NoiseParams, seed: i32, sx: u32, sy: u32, sz: u32) -> Result<Self, InvalidNoiseParamsException> {
        let mut n = Noise {
            np: *np,
            seed,
            sx,
            sy,
            sz,
            noise_buf: Vec::new(),
            value_buf: Vec::new(),
            persist_buf: None,
            result: Vec::new(),
        };
        n.alloc_buffers()?;
        Ok(n)
    }

    fn alloc_buffers(&mut self) -> Result<(), InvalidNoiseParamsException> {
        if self.sx < 1 {
            self.sx = 1;
        }
        if self.sy < 1 {
            self.sy = 1;
        }
        if self.sz < 1 {
            self.sz = 1;
        }

        self.noise_buf = Vec::new();
        self.resize_noise_buf(self.sz > 1)?;

        let bufsize = (self.sx * self.sy * self.sz) as usize;
        self.persist_buf = None;
        self.value_buf = vec![0.0; bufsize];
        self.result = vec![0.0; bufsize];
        Ok(())
    }

    pub fn set_size(&mut self, sx: u32, sy: u32, sz: u32) -> Result<(), InvalidNoiseParamsException> {
        self.sx = sx;
        self.sy = sy;
        self.sz = sz;
        self.alloc_buffers()
    }

    pub fn set_spread_factor(&mut self, spread: V3f) -> Result<(), InvalidNoiseParamsException> {
        self.np.spread = spread;
        self.resize_noise_buf(self.sz > 1)
    }

    pub fn set_octaves(&mut self, octaves: i32) -> Result<(), InvalidNoiseParamsException> {
        self.np.octaves = octaves as u16;
        self.resize_noise_buf(self.sz > 1)
    }

    fn resize_noise_buf(&mut self, is3d: bool) -> Result<(), InvalidNoiseParamsException> {
        // Maximum possible spread value factor
        let ofactor = if self.np.lacunarity > 1.0 {
            (self.np.lacunarity as f64).powi(self.np.octaves as i32 - 1) as f32
        } else {
            self.np.lacunarity
        };

        // Noise lattice point count
        let num_noise_points_x = self.sx as f32 * ofactor / self.np.spread.x;
        let num_noise_points_y = self.sy as f32 * ofactor / self.np.spread.y;
        let num_noise_points_z = self.sz as f32 * ofactor / self.np.spread.z;

        // Protect against obviously invalid parameters
        if num_noise_points_x > 1000000000.0_f32
            || num_noise_points_y > 1000000000.0_f32
            || num_noise_points_z > 1000000000.0_f32
        {
            return Err(InvalidNoiseParamsException(String::new()));
        }

        // Protect against an octave having a spread < 1, causing broken noise values
        if self.np.spread.x / ofactor < 1.0
            || self.np.spread.y / ofactor < 1.0
            || self.np.spread.z / ofactor < 1.0
        {
            return Err(InvalidNoiseParamsException("A noise parameter has too many octaves".to_string()));
        }

        // + 2 for the two initial endpoints
        // + 1 for potentially crossing a boundary due to offset
        let nlx = num_noise_points_x.ceil() as usize + 3;
        let nly = num_noise_points_y.ceil() as usize + 3;
        let nlz = if is3d { num_noise_points_z.ceil() as usize + 3 } else { 1 };

        self.noise_buf = vec![0.0; nlx * nly * nlz];
        Ok(())
    }

    pub fn value_map_2d(&mut self, x: f32, y: f32, step_x: f32, step_y: f32, seed: i32) {
        let eased = self.np.flags & (NOISE_FLAG_DEFAULTS | NOISE_FLAG_EASED) != 0;
        let x0 = x.floor() as i32;
        let y0 = y.floor() as i32;
        let mut u = x - x0 as f32;
        let mut v = y - y0 as f32;
        let orig_u = u;

        // calculate noise point lattice
        let nlx = (u + self.sx as f32 * step_x) as u32 as usize + 2;
        let nly = (v + self.sy as f32 * step_y) as u32 as usize + 2;
        let mut index = 0usize;
        for j in 0..nly {
            for i in 0..nlx {
                self.noise_buf[index] = noise2d(x0 + i as i32, y0 + j as i32, seed);
                index += 1;
            }
        }

        let idx = |x: usize, y: usize| y * nlx + x;

        // calculate interpolations
        let mut index = 0usize;
        let mut noisey = 0usize;
        for _j in 0..self.sy {
            let mut v00 = self.noise_buf[idx(0, noisey)];
            let mut v10 = self.noise_buf[idx(1, noisey)];
            let mut v01 = self.noise_buf[idx(0, noisey + 1)];
            let mut v11 = self.noise_buf[idx(1, noisey + 1)];

            u = orig_u;
            let mut noisex = 0usize;
            for _i in 0..self.sx {
                self.value_buf[index] =
                    bi_linear_interpolation(v00, v10, v01, v11, u, v, eased);
                index += 1;

                u += step_x;
                if u >= 1.0 {
                    u -= 1.0;
                    noisex += 1;
                    v00 = v10;
                    v01 = v11;
                    v10 = self.noise_buf[idx(noisex + 1, noisey)];
                    v11 = self.noise_buf[idx(noisex + 1, noisey + 1)];
                }
            }

            v += step_y;
            if v >= 1.0 {
                v -= 1.0;
                noisey += 1;
            }
        }
    }

    #[allow(clippy::too_many_arguments)] // mirrors upstream Noise::value_map_3d
    pub fn value_map_3d(&mut self, x: f32, y: f32, z: f32, step_x: f32, step_y: f32, step_z: f32, seed: i32) {
        let eased = self.np.flags & NOISE_FLAG_EASED != 0;

        let x0 = x.floor() as i32;
        let y0 = y.floor() as i32;
        let z0 = z.floor() as i32;
        let mut u = x - x0 as f32;
        let mut v = y - y0 as f32;
        let mut w = z - z0 as f32;
        let orig_u = u;
        let orig_v = v;

        // calculate noise point lattice
        let nlx = (u + self.sx as f32 * step_x) as u32 as usize + 2;
        let nly = (v + self.sy as f32 * step_y) as u32 as usize + 2;
        let nlz = (w + self.sz as f32 * step_z) as u32 as usize + 2;
        let mut index = 0usize;
        for k in 0..nlz {
            for j in 0..nly {
                for i in 0..nlx {
                    self.noise_buf[index] = noise3d(x0 + i as i32, y0 + j as i32, z0 + k as i32, seed);
                    index += 1;
                }
            }
        }

        let idx = |x: usize, y: usize, z: usize| z * nly * nlx + y * nlx + x;

        // calculate interpolations
        let mut index = 0usize;
        let mut noisez = 0usize;
        for _k in 0..self.sz {
            let mut noisey = 0usize;
            v = orig_v;
            for _j in 0..self.sy {
                let mut v000 = self.noise_buf[idx(0, noisey, noisez)];
                let mut v100 = self.noise_buf[idx(1, noisey, noisez)];
                let mut v010 = self.noise_buf[idx(0, noisey + 1, noisez)];
                let mut v110 = self.noise_buf[idx(1, noisey + 1, noisez)];
                let mut v001 = self.noise_buf[idx(0, noisey, noisez + 1)];
                let mut v101 = self.noise_buf[idx(1, noisey, noisez + 1)];
                let mut v011 = self.noise_buf[idx(0, noisey + 1, noisez + 1)];
                let mut v111 = self.noise_buf[idx(1, noisey + 1, noisez + 1)];

                u = orig_u;
                let mut noisex = 0usize;
                for _i in 0..self.sx {
                    self.value_buf[index] = tri_linear_interpolation(
                        v000, v100, v010, v110,
                        v001, v101, v011, v111,
                        u, v, w,
                        eased,
                    );
                    index += 1;

                    u += step_x;
                    if u >= 1.0 {
                        u -= 1.0;
                        noisex += 1;
                        v000 = v100;
                        v010 = v110;
                        v100 = self.noise_buf[idx(noisex + 1, noisey, noisez)];
                        v110 = self.noise_buf[idx(noisex + 1, noisey + 1, noisez)];
                        v001 = v101;
                        v011 = v111;
                        v101 = self.noise_buf[idx(noisex + 1, noisey, noisez + 1)];
                        v111 = self.noise_buf[idx(noisex + 1, noisey + 1, noisez + 1)];
                    }
                }

                v += step_y;
                if v >= 1.0 {
                    v -= 1.0;
                    noisey += 1;
                }
            }

            w += step_z;
            if w >= 1.0 {
                w -= 1.0;
                noisez += 1;
            }
        }
    }

    pub fn noise_map_2d(&mut self, x: f32, y: f32, persistence_map: Option<&[f32]>) -> &[f32] {
        self.noise_map_2d_mut(x, y, persistence_map);
        &self.result
    }

    pub fn noise_map_2d_mut(&mut self, x: f32, y: f32, persistence_map: Option<&[f32]>) {
        let mut f: f32 = 1.0;
        let mut g: f32 = 1.0;
        let bufsize = (self.sx * self.sy) as usize;

        let x = x / self.np.spread.x;
        let y = y / self.np.spread.y;

        for r in self.result.iter_mut().take(bufsize) {
            *r = 0.0;
        }

        if persistence_map.is_some() {
            self.persist_buf = Some(vec![1.0; bufsize]);
        }

        for oct in 0..self.np.octaves as usize {
            self.value_map_2d(x * f, y * f, f / self.np.spread.x, f / self.np.spread.y, self.seed + self.np.seed + oct as i32);

            self.update_results(g, persistence_map, bufsize);

            f *= self.np.lacunarity;
            g *= self.np.persist;
        }

        if (self.np.offset - 0.0).abs() > 0.00001 || (self.np.scale - 1.0).abs() > 0.00001 {
            for r in self.result.iter_mut().take(bufsize) {
                *r = *r * self.np.scale + self.np.offset;
            }
        }
    }

    pub fn noise_map_3d(&mut self, x: f32, y: f32, z: f32, persistence_map: Option<&[f32]>) -> &[f32] {
        self.noise_map_3d_mut(x, y, z, persistence_map);
        &self.result
    }

    pub fn noise_map_3d_mut(&mut self, x: f32, y: f32, z: f32, persistence_map: Option<&[f32]>) {
        let mut f: f32 = 1.0;
        let mut g: f32 = 1.0;
        let bufsize = (self.sx * self.sy * self.sz) as usize;

        let x = x / self.np.spread.x;
        let y = y / self.np.spread.y;
        let z = z / self.np.spread.z;

        for r in self.result.iter_mut().take(bufsize) {
            *r = 0.0;
        }

        if persistence_map.is_some() {
            self.persist_buf = Some(vec![1.0; bufsize]);
        }

        for oct in 0..self.np.octaves as usize {
            self.value_map_3d(x * f, y * f, z * f, f / self.np.spread.x, f / self.np.spread.y, f / self.np.spread.z, self.seed + self.np.seed + oct as i32);

            self.update_results(g, persistence_map, bufsize);

            f *= self.np.lacunarity;
            g *= self.np.persist;
        }

        if (self.np.offset - 0.0).abs() > 0.00001 || (self.np.scale - 1.0).abs() > 0.00001 {
            for r in self.result.iter_mut().take(bufsize) {
                *r = *r * self.np.scale + self.np.offset;
            }
        }
    }

    pub fn noise_map_2d_po(
        &mut self, x: f32, xoff: f32, y: f32, yoff: f32, persistence_map: Option<&[f32]>,
    ) {
        self.noise_map_2d_mut(x + xoff * self.np.spread.x, y + yoff * self.np.spread.y, persistence_map);
    }

    #[allow(clippy::too_many_arguments)] // mirrors upstream Noise::noise_map_3d_po
    pub fn noise_map_3d_po(
        &mut self, x: f32, xoff: f32, y: f32, yoff: f32, z: f32, zoff: f32, persistence_map: Option<&[f32]>,
    ) {
        self.noise_map_3d_mut(
            x + xoff * self.np.spread.x,
            y + yoff * self.np.spread.y,
            z + zoff * self.np.spread.z,
            persistence_map,
        );
    }

    fn update_results(&mut self, g: f32, persistence_map: Option<&[f32]>, bufsize: usize) {
        if self.np.flags & NOISE_FLAG_ABSVALUE != 0 {
            if let Some(pmap) = persistence_map {
                if let Some(gmap) = self.persist_buf.as_mut() {
                    for i in 0..bufsize {
                        self.result[i] += gmap[i] * self.value_buf[i].abs();
                        gmap[i] *= pmap[i];
                    }
                }
            } else {
                for i in 0..bufsize {
                    self.result[i] += g * self.value_buf[i].abs();
                }
            }
        } else if let Some(pmap) = persistence_map {
            if let Some(gmap) = self.persist_buf.as_mut() {
                for i in 0..bufsize {
                    self.result[i] += gmap[i] * self.value_buf[i];
                    gmap[i] *= pmap[i];
                }
            }
        } else {
            for i in 0..bufsize {
                self.result[i] += g * self.value_buf[i];
            }
        }
    }
}

// Re-export dot_product to avoid dead-code warnings (used implicitly above)
#[allow(dead_code)]
fn _keep(vx: f32, vy: f32, wx: f32, wy: f32) -> f32 {
    dot_product(vx, vy, wx, wy)
}
