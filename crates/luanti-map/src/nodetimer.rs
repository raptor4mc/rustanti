//! Node timers (upstream: src/nodetimer.{h,cpp}).

use crate::irr_math::V3s16;
use crate::serialization::{Reader, SerializationError, Writer};
use std::collections::BTreeMap;

pub const MAP_BLOCKSIZE: u16 = 16;

/// NodeTimer provides per-node timed callback functionality.
/// Can be used for:
/// - Furnaces, to keep the fire burnin'
/// - "activated" nodes that snap back to their original state
///   after a fixed amount of time (mesecons buttons, for example)
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct NodeTimer {
    pub timeout: f32,
    pub elapsed: f32,
    pub position: V3s16,
}

impl NodeTimer {
    pub fn new(timeout: f32, elapsed: f32, position: V3s16) -> Self {
        NodeTimer {
            timeout,
            elapsed,
            position,
        }
    }

    pub fn at_position(position: V3s16) -> Self {
        NodeTimer {
            timeout: 0.0,
            elapsed: 0.0,
            position,
        }
    }

    pub fn serialize(&self, os: &mut Writer) {
        os.write_f1000(self.timeout);
        os.write_f1000(self.elapsed);
    }

    pub fn de_serialize(&mut self, is: &mut Reader<'_>) -> Result<(), SerializationError> {
        self.timeout = is.read_f1000()?;
        self.elapsed = is.read_f1000()?;
        Ok(())
    }
}

/// List of timers of all the nodes of a block.
///
/// The C++ version uses a `std::multimap<double, NodeTimer>` keyed by trigger
/// time; here an ordered map of (trigger_time, Vec<NodeTimer>) keeps the same
/// ordering semantics (including duplicate trigger times).
#[derive(Debug, Default)]
pub struct NodeTimerList {
    m_timers: BTreeMap<OrdF64Key, Vec<NodeTimer>>,
    m_iterators: BTreeMap<V3s16, OrdF64Key>,
    m_next_trigger_time: f64,
    m_time: f64,
}

/// Key type: f64 ordered as total order (NaN never occurs upstream).
/// Store f64 bits with sign flip so BTreeMap ordering == float ordering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct OrdF64Key(u64);

fn f64_to_key(v: f64) -> OrdF64Key {
    let bits = v.to_bits();
    if bits & (1 << 63) != 0 {
        OrdF64Key(!bits)
    } else {
        OrdF64Key(bits | (1 << 63))
    }
}

fn key_to_f64(k: OrdF64Key) -> f64 {
    let bits = k.0;
    if bits & (1 << 63) != 0 {
        f64::from_bits(bits & !(1 << 63))
    } else {
        f64::from_bits(!bits)
    }
}

impl NodeTimerList {
    pub fn new() -> Self {
        NodeTimerList {
            m_timers: BTreeMap::new(),
            m_iterators: BTreeMap::new(),
            m_next_trigger_time: -1.0,
            m_time: 0.0,
        }
    }

    /// Get timer
    pub fn get(&self, p: V3s16) -> NodeTimer {
        let Some(key) = self.m_iterators.get(&p) else {
            return NodeTimer::default();
        };
        let t = *self
            .m_timers
            .get(key)
            .and_then(|v| v.first())
            .unwrap_or(&NodeTimer::default());
        let trigger_time = key_to_f64(*key);
        let mut t2 = t;
        t2.elapsed = t.timeout - (trigger_time - self.m_time) as f32;
        t2
    }

    /// Deletes timer
    pub fn remove(&mut self, p: V3s16) {
        let Some(key) = self.m_iterators.remove(&p) else {
            return;
        };
        let removed_time = key_to_f64(key);
        if let Some(v) = self.m_timers.get_mut(&key) {
            v.retain(|t| t.position != p);
            if v.is_empty() {
                self.m_timers.remove(&key);
            }
        }
        // Yes, this is float equality, but it is not a problem
        // since we only test equality of floats as an ordered type
        // and thus we never lose precision
        if removed_time == self.m_next_trigger_time {
            if self.m_timers.is_empty() {
                self.m_next_trigger_time = -1.;
            } else if let Some(first) = self.m_timers.keys().next() {
                self.m_next_trigger_time = key_to_f64(*first);
            }
        }
    }

    /// Undefined behavior if there already is a timer
    pub fn insert(&mut self, timer: NodeTimer) {
        let p = timer.position;
        let trigger_time =
            self.m_time + (timer.timeout - timer.elapsed) as f64;
        let key = f64_to_key(trigger_time);
        self.m_timers.entry(key).or_default().push(timer);
        self.m_iterators.insert(p, key);
        if self.m_next_trigger_time == -1. || trigger_time < self.m_next_trigger_time {
            self.m_next_trigger_time = trigger_time;
        }
    }

    /// Total number of stored timers
    pub fn len(&self) -> usize {
        self.m_timers.values().map(Vec::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Deletes old timer and sets a new one
    pub fn set(&mut self, timer: NodeTimer) {
        self.remove(timer.position);
        self.insert(timer);
    }

    /// Deletes all timers
    pub fn clear(&mut self) {
        self.m_timers.clear();
        self.m_iterators.clear();
        self.m_next_trigger_time = -1.;
    }

    /// Move forward in time, returns elapsed timers
    pub fn step(&mut self, dtime: f32) -> Vec<NodeTimer> {
        let mut elapsed_timers = Vec::new();
        self.m_time += dtime as f64;
        if self.m_next_trigger_time == -1. || self.m_time < self.m_next_trigger_time {
            return elapsed_timers;
        }

        // Process timers (ordered by trigger time)
        let mut consumed: Vec<OrdF64Key> = Vec::new();
        for (key, timers) in self.m_timers.iter() {
            let trigger_time = key_to_f64(*key);
            if trigger_time > self.m_time {
                break;
            }
            for t in timers {
                let mut t = *t;
                t.elapsed = t.timeout + (self.m_time - trigger_time) as f32;
                elapsed_timers.push(t);
                self.m_iterators.remove(&t.position);
            }
            consumed.push(*key);
        }
        // Delete elapsed timers
        for key in consumed {
            self.m_timers.remove(&key);
        }
        if self.m_timers.is_empty() {
            self.m_next_trigger_time = -1.;
        } else if let Some(first) = self.m_timers.keys().next() {
            self.m_next_trigger_time = key_to_f64(*first);
        }
        elapsed_timers
    }

    pub fn serialize(&self, os: &mut Writer, map_format_version: u8) {
        if map_format_version == 24 {
            // Version 0 is a placeholder for "nothing to see here; go away."
            if self.m_timers.is_empty() {
                os.write_u8(0); // version
                return;
            }
            os.write_u8(1); // version
            os.write_u16(self.m_timers.values().map(Vec::len).sum::<usize>() as u16);
        }

        if map_format_version >= 25 {
            os.write_u8(2 + 4 + 4); // length of the data for a single timer
            os.write_u16(self.m_timers.values().map(Vec::len).sum::<usize>() as u16);
        }

        for (key, timers) in &self.m_timers {
            for t in timers {
                let nt = NodeTimer::new(
                    t.timeout,
                    t.timeout - (key_to_f64(*key) - self.m_time) as f32,
                    t.position,
                );
                let p = t.position;

                let p16: u16 = (p.z as u16) * MAP_BLOCKSIZE * MAP_BLOCKSIZE
                    + (p.y as u16) * MAP_BLOCKSIZE
                    + p.x as u16;
                os.write_u16(p16);
                nt.serialize(os);
            }
        }
    }

    pub fn de_serialize(&mut self, is: &mut Reader<'_>, map_format_version: u8) -> Result<(), SerializationError> {
        self.clear();

        if map_format_version == 24 {
            let timer_version = is.read_u8()?;
            if timer_version == 0 {
                return Ok(());
            }
            if timer_version != 1 {
                return Err(SerializationError::Serialization(
                    "unsupported NodeTimerList version".into(),
                ));
            }
        }

        if map_format_version >= 25 {
            let timer_data_len = is.read_u8()?;
            if timer_data_len != 2 + 4 + 4 {
                return Err(SerializationError::Serialization(
                    "unsupported NodeTimer data length".into(),
                ));
            }
        }

        let count = is.read_u16()?;

        for _ in 0..count {
            let p16 = is.read_u16()?;
            let p = decode_block_pos(p16);

            let mut t = NodeTimer::at_position(p);
            t.de_serialize(is)?;

            if t.timeout <= 0.0 {
                continue; // invalid data: ignoring (upstream warns)
            }

            if self.m_iterators.contains_key(&p) {
                continue; // already set data: ignoring (upstream warns)
            }

            self.insert(t);
        }
        Ok(())
    }
}

/// Decode a packed block position (upstream decode order: Z, Y, X).
fn decode_block_pos(mut p16: u16) -> V3s16 {
    let z = p16 / MAP_BLOCKSIZE / MAP_BLOCKSIZE;
    p16 &= MAP_BLOCKSIZE * MAP_BLOCKSIZE - 1;
    let y = p16 / MAP_BLOCKSIZE;
    p16 &= MAP_BLOCKSIZE - 1;
    let x = p16;
    V3s16::new(x as i16, y as i16, z as i16)
}
