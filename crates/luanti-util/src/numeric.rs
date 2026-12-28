// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
// Port of util/numeric.h and util/numeric.cpp.

use crate::noise::PcgRandom;
use crate::vector::{V3f, V3s16};

pub const MAP_BLOCKSIZE: i16 = 16;
pub const BS: f32 = 10.0;
// Maximum radius of a block. The magic number is sqrt(3.0) / 2.0 in literal form.
pub const BLOCK_MAX_RADIUS: f32 = 0.866_025_4_f32 * MAP_BLOCKSIZE as f32 * BS;

/// Like std::clamp but allows mismatched types.
pub fn rangelim<T: PartialOrd>(d: T, min: T, max: T) -> T {
    if d < min {
        return min;
    }
    if d > max {
        return max;
    }
    d
}

pub fn get_container_pos_s16(p: i16, d: i16) -> i16 {
    // Note: C++ signed division truncates toward zero; Rust's `/` for i16 does too.
    if p >= 0 {
        p / d
    } else {
        (p - d + 1) / d
    }
}

pub fn get_container_pos_v2(p: crate::vector::V2s16, d: i16) -> crate::vector::V2s16 {
    crate::vector::V2s16::new(
        get_container_pos_s16(p.x, d),
        get_container_pos_s16(p.y, d),
    )
}

pub fn get_container_pos_v3(p: V3s16, d: i16) -> V3s16 {
    V3s16::new(
        get_container_pos_s16(p.x, d),
        get_container_pos_s16(p.y, d),
        get_container_pos_s16(p.z, d),
    )
}

pub fn is_in_area_v3(p: V3s16, d: i16) -> bool {
    p.x >= 0 && p.x < d && p.y >= 0 && p.y < d && p.z >= 0 && p.z < d
}

pub fn sort_box_vertices(p1: &mut V3s16, p2: &mut V3s16) {
    if p1.x > p2.x {
        std::mem::swap(&mut p1.x, &mut p2.x);
    }
    if p1.y > p2.y {
        std::mem::swap(&mut p1.y, &mut p2.y);
    }
    if p1.z > p2.z {
        std::mem::swap(&mut p1.z, &mut p2.z);
    }
}

pub fn componentwise_min_v3(a: V3s16, b: V3s16) -> V3s16 {
    V3s16::new(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z))
}

pub fn componentwise_max_v3(a: V3s16, b: V3s16) -> V3s16 {
    V3s16::new(a.x.max(b.x), a.y.max(b.y), a.z.max(b.z))
}

/// Returns f wrapped to the range [-360, 360]
#[inline]
pub fn modulo360f(f: f32) -> f32 {
    f % 360.0_f32
}

/// Returns f wrapped to the range [0, 360]
#[inline]
pub fn wrap_degrees_0_360(f: f32) -> f32 {
    let value = modulo360f(f);
    if value < 0.0 {
        value + 360.0
    } else {
        value
    }
}

/// Returns v3f wrapped to the range [0, 360]
#[inline]
pub fn wrap_degrees_0_360_v3f(v: V3f) -> V3f {
    let mut value_v3f = V3f::new(modulo360f(v.x), modulo360f(v.y), modulo360f(v.z));
    // Now that values are wrapped, use to get values for certain ranges
    if value_v3f.x < 0.0 {
        value_v3f.x += 360.0;
    }
    if value_v3f.y < 0.0 {
        value_v3f.y += 360.0;
    }
    if value_v3f.z < 0.0 {
        value_v3f.z += 360.0;
    }
    value_v3f
}

/// Returns f wrapped to the range [-180, 180]
#[inline]
pub fn wrap_degrees_180(f: f32) -> f32 {
    let mut value = modulo360f(f + 180.0);
    if value < 0.0 {
        value += 360.0;
    }
    value - 180.0
}

/// Upstream myrand global state. Seeded deterministically (fixed seed) so that
/// tests are reproducible; mysrand reseeds it.
pub fn mysrand(seed: u64) {
    GLOBAL_PCGRAND.with(|g| g.borrow_mut().seed(seed, 0xda3e39cb94b95bdb));
}

pub fn myrand() -> u32 {
    GLOBAL_PCGRAND.with(|g| g.borrow_mut().next())
}

pub fn myrand_bytes(out: &mut [u8]) {
    GLOBAL_PCGRAND.with(|g| g.borrow_mut().bytes(out));
}

pub fn myrand_float() -> f32 {
    let uv = myrand();
    (uv as f32) / (u32::MAX as f32)
}

pub fn myrand_range_i(min: i32, max: i32) -> i32 {
    GLOBAL_PCGRAND.with(|g| match g.borrow_mut().range(min, max) {
        Ok(v) => v,
        Err(e) => panic!("{}", e),
    })
}

pub fn myrand_range_f(min: f32, max: f32) -> f32 {
    (max - min) * myrand_float() + min
}

thread_local! {
    static GLOBAL_PCGRAND: std::cell::RefCell<PcgRandom> =
        std::cell::RefCell::new(PcgRandom::with_seq(0x853c49e6748fea9b, 0xda3e39cb94b95bdb));
}

pub fn get_bits(x: u32, pos: u32, len: u32) -> u32 {
    let mask = (1u32 << len) - 1;
    (x >> pos) & mask
}

pub fn set_bits(x: &mut u32, pos: u32, len: u32, val: u32) {
    let mask = (1u32 << len) - 1;
    *x &= !(mask << pos);
    *x |= (val & mask) << pos;
}

pub fn calc_parity(mut v: u32) -> u32 {
    v ^= v >> 16;
    v ^= v >> 8;
    v ^= v >> 4;
    v &= 0xf;
    (0x6996 >> v) & 1
}

/// Calculate MurmurHash64A hash for an arbitrary block of data.
pub fn murmur_hash_64_ua(key: &[u8], seed: u32) -> u64 {
    let m: u64 = 0xc6a4a7935bd1e995;
    let r: u32 = 47;
    let mut h: u64 = seed as u64 ^ ((key.len() as u64).wrapping_mul(m));

    let n_chunks = key.len() / 8;
    for i in 0..n_chunks {
        let mut k = u64::from_le_bytes(key[i * 8..i * 8 + 8].try_into().unwrap_or([0; 8]));
        k = k.wrapping_mul(m);
        k ^= k >> r;
        k = k.wrapping_mul(m);
        h ^= k;
        h = h.wrapping_mul(m);
    }

    let data = &key[n_chunks * 8..];
    // Remaining bytes, little-endian order like the memcpy-based upstream code
    if !data.is_empty() {
        let mut tail: u64 = 0;
        for (i, b) in data.iter().enumerate() {
            tail |= (*b as u64) << (8 * i);
        }
        h ^= tail;
        h = h.wrapping_mul(m);
    }

    h ^= h >> r;
    h = h.wrapping_mul(m);
    h ^= h >> r;

    h
}

pub fn int_to_float(p: V3s16, d: f32) -> V3f {
    V3f::from_v3s16(p) * d
}

/// Returns box of a node as in-world box. Usually d=BS
pub fn get_node_box(p: V3s16, d: f32) -> crate::aabb::Aabb3f {
    crate::aabb::Aabb3f::new(
        V3f::from_v3s16(p) * d - 0.5_f32 * d,
        V3f::from_v3s16(p) * d + 0.5_f32 * d,
    )
}

/// Returns nearest 32-bit integer for given floating point number.
#[must_use]
pub fn myround(f: f32) -> i32 {
    (if f < 0.0_f32 { f - 0.5_f32 } else { f + 0.5_f32 }) as i32
}

pub fn sqr<T: Copy + std::ops::Mul<Output = T>>(f: T) -> T {
    f * f
}

/// Returns integer position of node in given floating point position
pub fn float_to_int(p: V3f, d: f32) -> V3s16 {
    V3s16::new(
        ((p.x + if p.x > 0.0 { d / 2.0 } else { -d / 2.0 }) / d) as i16,
        ((p.y + if p.y > 0.0 { d / 2.0 } else { -d / 2.0 }) / d) as i16,
        ((p.z + if p.z > 0.0 { d / 2.0 } else { -d / 2.0 }) / d) as i16,
    )
}

/// Returns integer position of node in given double precision position
pub fn double_to_int(p: crate::vector::Vector3<f64>, d: f64) -> V3s16 {
    V3s16::new(
        ((p.x + if p.x > 0.0 { d / 2.0 } else { -d / 2.0 }) / d) as i16,
        ((p.y + if p.y > 0.0 { d / 2.0 } else { -d / 2.0 }) / d) as i16,
        ((p.z + if p.z > 0.0 { d / 2.0 } else { -d / 2.0 }) / d) as i16,
    )
}

#[derive(Debug, Clone, Copy, Default)]
pub struct IntervalLimiter {
    m_accumulator: f32,
}

impl IntervalLimiter {
    pub fn step(&mut self, dtime: f32, wanted_interval: f32) -> bool {
        self.m_accumulator += dtime;
        if self.m_accumulator < wanted_interval {
            return false;
        }
        self.m_accumulator -= wanted_interval;
        true
    }
}

pub fn damp(a: f32, b: f32, lambda: f32) -> f32 {
    let t = 1.0_f32 - (-lambda).exp();
    a + (b - a) * t
}

pub const fn is_power_of_two(n: u32) -> bool {
    n != 0 && (n & (n - 1)) == 0
}

/// Compute next-higher power of 2 efficiently, e.g. for power-of-2 texture sizes.
/// Public Domain: https://graphics.stanford.edu/~seander/bithacks.html#RoundUpPowerOf2
pub const fn npot2(mut orig: u32) -> u32 {
    orig = orig.wrapping_sub(1);
    orig |= orig >> 1;
    orig |= orig >> 2;
    orig |= orig >> 4;
    orig |= orig >> 8;
    orig |= orig >> 16;
    orig + 1
}

/// Distance between two values in a wrapped (circular) system
pub fn wrapped_difference(a: i32, b: i32, maximum: i32) -> u32 {
    let (a, b) = if a > b { (b, a) } else { (a, b) };
    // now b >= a
    let s = (b - a) as u32;
    let l = (maximum - b) as u32 + a as u32 + 1;
    s.min(l)
}

pub fn numeric_absolute<T: PartialOrd + NegLike>(v: T) -> T {
    if v.lt_zero() {
        v.neg_value()
    } else {
        v
    }
}

#[allow(private_bounds)] // ZeroLike is an internal bound of the upstream port
pub fn numeric_sign<T: PartialOrd + PartialEq + NegLike + ZeroLike>(v: T) -> T {
    if v.lt_zero() {
        v.neg_value()
    } else if v.eq_zero() {
        v.zero_value()
    } else {
        v.one_value()
    }
}

pub trait NegLike: Copy {
    fn neg_value(&self) -> Self;
    fn lt_zero(&self) -> bool;
}
impl NegLike for i32 {
    fn neg_value(&self) -> Self {
        -*self
    }
    fn lt_zero(&self) -> bool {
        *self < 0
    }
}
trait ZeroLike: Sized {
    fn eq_zero(&self) -> bool;
    fn zero_value(&self) -> Self;
    fn one_value(&self) -> Self;
}
impl ZeroLike for i32 {
    fn eq_zero(&self) -> bool {
        *self == 0
    }
    fn zero_value(&self) -> Self {
        0
    }
    fn one_value(&self) -> Self {
        1
    }
}

pub fn is_block_in_sight(
    blockpos_b: V3s16,
    camera_pos: V3f,
    camera_dir: V3f,
    camera_fov: f32,
    range: f32,
    distance_ptr: Option<&mut f32>,
) -> bool {
    is_block_in_sight_ex(
        blockpos_b,
        camera_pos,
        camera_dir,
        get_fov_cos_sq(camera_fov),
        get_fov_adj(camera_fov),
        range,
        distance_ptr,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn is_block_in_sight_ex(
    blockpos_b: V3s16,
    camera_pos: V3f,
    camera_dir: V3f,
    target_cos_sq: f32,
    adjdist: f32,
    range: f32,
    mut distance_ptr: Option<&mut f32>,
) -> bool {
    // Block center position relative to camera
    let blockpos_relative =
        int_to_float(blockpos_b * MAP_BLOCKSIZE + V3s16::new(MAP_BLOCKSIZE / 2, MAP_BLOCKSIZE / 2, MAP_BLOCKSIZE / 2), BS)
            - camera_pos;

    if let Some(d) = distance_ptr.as_deref_mut() {
        *d = 0.0;
    }

    // Square distance
    let len_sq = blockpos_relative.get_length_sq();

    // If block is far away, it's not in sight
    let max_reach = range + BLOCK_MAX_RADIUS;
    if len_sq > max_reach * max_reach {
        return false;
    }

    // If block is (nearly) touching the camera, don't bother validating further
    if len_sq <= BLOCK_MAX_RADIUS * BLOCK_MAX_RADIUS {
        return true;
    }

    let dot = blockpos_relative.dot_product(&camera_dir);
    // Distance in camera direction (+=front, -=back)
    let dforward = dot + adjdist;

    // If the block is behind the adjusted camera position, cull it instantly
    if dforward <= 0.0 {
        return false;
    }

    // |A+B|^2 = |A|^2 + 2(A dot B) + |B|^2
    let len_adj_sq = len_sq + 2.0 * adjdist * dot + adjdist * adjdist;

    if dforward * dforward < target_cos_sq * len_adj_sq {
        return false;
    }

    if let Some(d) = distance_ptr {
        *d = (len_sq.sqrt() - BLOCK_MAX_RADIUS).max(0.0);
    }
    true
}

pub fn get_fov_adj(camera_fov: f32) -> f32 {
    BLOCK_MAX_RADIUS / (camera_fov * 0.5).sin()
}

pub fn get_fov_cos_sq(camera_fov: f32) -> f32 {
    let target_cos = (camera_fov * 0.55_f32).cos();
    target_cos * target_cos
}

pub fn adjust_dist(dist: i16, zoom_fov: f32) -> i16 {
    // 1.775 ~= 72 * PI / 180 * 1.4, the default FOV on the client.
    // The heuristic threshold for zooming is half of that.
    const THRESHOLD_FOV: f32 = 1.775_f32 / 2.0;
    let inner = |dist: f32, zoom_fov: f32| -> f32 {
        if !(0.001..=THRESHOLD_FOV).contains(&zoom_fov) {
            return dist;
        }
        dist * ((1.0 - (THRESHOLD_FOV).cos()) / (1.0 - (zoom_fov / 2.0).cos())).cbrt()
    };
    inner(dist as f32, zoom_fov).round() as i16
}

/// @note Uses (extrinsic) Z-X-Y rotation order, left-handed rotation
pub fn set_pitch_yaw_roll_rad(m: &mut [f32; 16], rot: V3f) {
    // upstream operates on a default-constructed (identity) matrix4
    *m = [
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0, 0.0,
        0.0, 0.0, 1.0, 0.0,
        0.0, 0.0, 0.0, 1.0,
    ];
    let a1 = rot.z as f64;
    let a2 = rot.x as f64;
    let a3 = rot.y as f64;
    let c1 = a1.cos();
    let s1 = a1.sin();
    let c2 = a2.cos();
    let s2 = a2.sin();
    let c3 = a3.cos();
    let s3 = a3.sin();

    m[0] = (s1 * s2 * s3 + c1 * c3) as f32;
    m[1] = (s1 * c2) as f32;
    m[2] = (s1 * s2 * c3 - c1 * s3) as f32;

    m[4] = (c1 * s2 * s3 - s1 * c3) as f32;
    m[5] = (c1 * c2) as f32;
    m[6] = (c1 * s2 * c3 + s1 * s3) as f32;

    m[8] = (c2 * s3) as f32;
    m[9] = (-s2) as f32;
    m[10] = (c2 * c3) as f32;
}

pub fn set_pitch_yaw_roll(m: &mut [f32; 16], rot: V3f) {
    set_pitch_yaw_roll_rad(m, rot * (std::f32::consts::PI / 180.0));
}

pub fn get_pitch_yaw_roll_rad(m: &[f32; 16]) -> V3f {
    let a1 = (m[1] as f64).atan2(m[5] as f64);
    let c2 = ((m[10] as f64) * (m[10] as f64) + (m[8] as f64) * (m[8] as f64)).sqrt() as f32;
    let a2 = (-m[9]).atan2(c2);
    let c1 = a1.cos();
    let s1 = a1.sin();
    let a3 = (s1 * m[6] as f64 - c1 * m[2] as f64, c1 * m[0] as f64 - s1 * m[4] as f64);
    let a3 = a3.0.atan2(a3.1) as f32;

    V3f::new(a2, a3, a1 as f32)
}

pub fn get_pitch_yaw_roll(m: &[f32; 16]) -> V3f {
    get_pitch_yaw_roll_rad(m) * (180.0_f32 / std::f32::consts::PI)
}

/// Multiply the RGB value of a color linearly, and clamp to black/white
pub fn multiply_color_value(color: u32, r#mod: f32) -> u32 {
    let alpha = (color >> 24) & 0xff;
    let clamp = |v: f32| -> u32 { (v as u32).min(255) };
    let red = clamp((color >> 16 & 0xff) as f32 * r#mod);
    let green = clamp((color >> 8 & 0xff) as f32 * r#mod);
    let blue = clamp((color & 0xff) as f32 * r#mod);
    (alpha << 24) | (red << 16) | (green << 8) | blue
}
