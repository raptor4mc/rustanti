// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors

//! Deterministic clock injected into the script engine, replacing the
//! engine's real-time `get_us_time()` (mirrors `porting::get_us_time` use in
//! `src/script/cpp_api/s_base.cpp` and `l_mainmenu`-style time functions).

/// Monotonic simulation clock with microsecond resolution.
///
/// Starts at a fixed base so that identical operation sequences produce
/// identical results (determinism requirement). The Lua environment's
/// `os.time()` is derived from this clock as well.
#[derive(Debug, Clone)]
pub struct SimClock {
    /// Fixed epoch used for `os.time()` (seconds since Unix epoch).
	base_epoch_secs: i64,
	micros: u64,
}

impl SimClock {
    /// New clock frozen at the fixed deterministic base instant.
	pub fn new() -> Self {
		Self { base_epoch_secs: 0, micros: 0 }
	}

    /// New clock with an explicit base epoch for `os.time()`.
	pub fn with_base_epoch(base_epoch_secs: i64) -> Self {
		Self { base_epoch_secs, micros: 0 }
	}

    /// Current time in microseconds (deterministic).
	pub fn now_micros(&self) -> u64 {
		self.micros
	}

    /// Current `os.time()` value derived from the clock.
	pub fn now_epoch_secs(&self) -> i64 {
		self.base_epoch_secs + (self.micros / 1_000_000) as i64
	}

    /// Advance the clock by `dt` seconds (e.g. one server step).
	pub fn step(&mut self, dt_secs: f64) {
		let dt = (dt_secs * 1_000_000.0).round().max(0.0) as u64;
		self.micros += dt;
	}
}

impl Default for SimClock {
	fn default() -> Self {
		Self::new()
	}
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
	use super::*;

	#[test]
	fn test_step_is_additive_and_deterministic() {
		let mut a = SimClock::new();
		let mut b = SimClock::new();
		a.step(0.1);
		a.step(0.05);
		b.step(0.1);
		b.step(0.05);
		assert_eq!(a.now_micros(), b.now_micros());
		assert_eq!(a.now_micros(), 150_000);
	}

	#[test]
	fn test_negative_step_clamps_to_zero() {
		let mut c = SimClock::new();
		c.step(-5.0);
		assert_eq!(c.now_micros(), 0);
	}

	#[test]
	fn test_epoch_follows_clock() {
		let mut c = SimClock::with_base_epoch(100);
		assert_eq!(c.now_epoch_secs(), 100);
		c.step(1.5);
		assert_eq!(c.now_epoch_secs(), 101);
	}
}
