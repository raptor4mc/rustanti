// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
//! Port of the dig-anticheat state machine of `src/server/player_sao.h`
//! (`LagPool`, `m_nocheat_dig_pos/time`) plus the pure helpers of the
//! `handleCommand_Interact` dig path (`src/network/serverpackethandler.cpp`
//! `INTERACT_DIGGING_COMPLETED` cheat checks).
//!
//! Upstream keeps this state on the `PlayerSAO`; the ported player stack
//! (`luanti-map::remoteplayer::PlayerSao`) carries only the persistent
//! fields, so the per-session anticheat state lives on the assembled
//! `Server` keyed by player name (behaviour bit-exact, storage location
//! documented in README).

use luanti_map::irr_math::V3s16;

/// `v3s16(32767, 32767, 32767)` (upstream `PlayerSAO::m_nocheat_dig_pos`
/// initializer).
pub const NOCHEAT_DIG_POS_NONE: V3s16 = V3s16::new(32767, 32767, 32767);

/// `LagPool` (upstream `src/server/player_sao.h`): a pool that drains at
/// `dtime` per second via [`LagPool::add`] and is refilled by successful
/// actions via [`LagPool::grab`].
#[derive(Debug, Clone)]
pub struct LagPool {
    m_pool: f32,
    m_max: f32,
}

impl Default for LagPool {
    fn default() -> Self {
        LagPool {
            m_pool: 15.0,
            m_max: 15.0,
        }
    }
}

impl LagPool {
    /// `LagPool::setMax`: `if (m_pool > new_max) m_pool = new_max;`
    pub fn set_max(&mut self, new_max: f32) {
        self.m_max = new_max;
        if self.m_pool > new_max {
            self.m_pool = new_max;
        }
    }

    /// `LagPool::add` — drains the pool (`m_pool -= dtime`, clamped at 0).
    pub fn add(&mut self, dtime: f32) {
        self.m_pool -= dtime;
        if self.m_pool < 0.0 {
            self.m_pool = 0.0;
        }
    }

    /// `LagPool::empty`
    pub fn empty(&mut self) {
        self.m_pool = self.m_max;
    }

    /// `LagPool::grab`
    pub fn grab(&mut self, dtime: f32) -> bool {
        if dtime <= 0.0 {
            return true;
        }
        if self.m_pool + dtime > self.m_max {
            return false;
        }
        self.m_pool += dtime;
        if self.m_pool > self.m_max {
            self.m_pool = self.m_max;
        }
        true
    }

    pub fn pool(&self) -> f32 {
        self.m_pool
    }
}

/// The `PlayerSAO` nocheat-dig slice: `noCheatDigStart` /
/// `getNoCheatDigPos` / `getNoCheatDigTime` / `noCheatDigEnd` and the
/// per-step `m_nocheat_dig_time += dtime` increment
/// (upstream `src/server/player_sao.cpp`).
#[derive(Debug, Clone)]
pub struct NoCheatDig {
    /// `m_nocheat_dig_pos`
    pub pos: V3s16,
    /// `m_nocheat_dig_time`
    pub time: f32,
    /// `m_dig_pool` (`PlayerSAO::getDigPool`)
    pub dig_pool: LagPool,
}

impl Default for NoCheatDig {
    fn default() -> Self {
        NoCheatDig {
            pos: NOCHEAT_DIG_POS_NONE,
            time: 0.0,
            dig_pool: LagPool::default(),
        }
    }
}

impl NoCheatDig {
    /// `PlayerSAO::noCheatDigStart`
    pub fn start(&mut self, p: V3s16) {
        self.pos = p;
        self.time = 0.0;
    }

    /// `PlayerSAO::noCheatDigEnd`
    pub fn end(&mut self) {
        self.pos = NOCHEAT_DIG_POS_NONE;
    }

    /// `PlayerSAO::step` slice: `m_nocheat_dig_time += dtime;` plus the
    /// lag-pool drain. Upstream sets the pool maximum to
    /// `max(LAG_POOL_MIN, 2 * max_lag_estimate)` each step; the ported
    /// server has no lag estimator yet, so the estimate is 0 and the
    /// maximum is the `LAG_POOL_MIN` of 5.0 (documented in README).
    pub fn step(&mut self, dtime: f32) {
        const LAG_POOL_MIN: f32 = 5.0;
        self.dig_pool.set_max(LAG_POOL_MIN);
        self.dig_pool.add(dtime);
        self.time += dtime;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// Behaviour table from the upstream header inline code.
    #[test]
    fn test_lag_pool_exact_semantics() {
        let mut pool = LagPool::default();
        assert_eq!(pool.pool(), 15.0);
        // Full pool: any positive grab fails (pool + d > max).
        assert!(!pool.grab(0.1));
        // Zero/negative grab always succeeds.
        assert!(pool.grab(0.0));
        // Drain: 15 s of step time empties the pool.
        for _ in 0..150 {
            pool.add(0.1);
        }
        assert_eq!(pool.pool(), 0.0);
        assert!(pool.grab(5.0));
        assert_eq!(pool.pool(), 5.0);
        // Over-grab beyond the max fails and leaves the pool untouched
        // (5.0 + 5.1 > 15 → refused).
        assert!(!pool.grab(15.1));
        assert_eq!(pool.pool(), 5.0);
        assert!(pool.grab(9.9));
        assert_eq!(pool.pool(), 14.9);
        // setMax clamps the pool down.
        pool.set_max(2.0);
        assert_eq!(pool.pool(), 2.0);
        // Full pool at max: grab of the remaining headroom succeeds,
        // beyond it fails.
        assert!(!pool.grab(2.1));
        assert_eq!(pool.pool(), 2.0);
        pool.set_max(5.0);
        pool.empty();
        // A refilled pool has no headroom: any positive grab fails.
        assert!(!pool.grab(0.1));
        assert_eq!(pool.pool(), 5.0);
        // empty() refills to the (new) max.
        pool.empty();
        assert_eq!(pool.pool(), 5.0);
    }

    #[test]
    fn test_nocheat_dig_lifecycle() {
        let mut st = NoCheatDig::default();
        assert_eq!(st.pos, NOCHEAT_DIG_POS_NONE);
        st.start(V3s16::new(3, -7, 12));
        assert_eq!(st.pos, V3s16::new(3, -7, 12));
        assert_eq!(st.time, 0.0);
        st.step(1.5);
        assert_eq!(st.time, 1.5);
        st.end();
        assert_eq!(st.pos, NOCHEAT_DIG_POS_NONE);
        // Time keeps counting after end (upstream does not reset it).
        st.step(0.5);
        assert_eq!(st.time, 2.0);
    }
}
