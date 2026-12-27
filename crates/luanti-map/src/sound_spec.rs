//! Sound specification (upstream: src/sound_spec.{h,cpp}).

use crate::serialization::{Reader, SerializationError, Writer};

/// The order must not be changed. This is sent over the network.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SoundLocation {
    Local = 0,
    Position = 1,
    Object = 2,
}

/// Describes the sound information for playback.
/// Positional handling is done separately.
///
/// `SimpleSoundSpec`, as used by modding, is a `SoundSpec` with only name,
/// gain, pitch and fade.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundSpec {
    /// Name of the sound-group
    pub name: String,
    pub gain: f32,
    pub fade: f32,
    pub pitch: f32,
    pub start_time: f32,
    pub r#loop: bool,
    /// If true, a local fallback (ie. from the user's sound pack) is used if
    /// the sound-group does not exist.
    pub use_local_fallback: bool,
}

impl Default for SoundSpec {
    fn default() -> Self {
        SoundSpec {
            name: String::new(),
            gain: 1.0,
            fade: 0.0,
            pitch: 1.0,
            start_time: 0.0,
            r#loop: false,
            use_local_fallback: true,
        }
    }
}

impl SoundSpec {
    pub fn new(name: &str) -> Self {
        SoundSpec {
            name: name.to_string(),
            ..Default::default()
        }
    }

    pub fn exists(&self) -> bool {
        !self.name.is_empty()
    }

    /// Serialize a `SimpleSoundSpec`.
    pub fn serialize_simple(&self, os: &mut Writer, _protocol_version: u16) {
        os.write_string16(&self.name);
        os.write_f32(self.gain);
        os.write_f32(self.pitch);
        os.write_f32(self.fade);
    }

    /// Deserialize a `SimpleSoundSpec`.
    pub fn de_serialize_simple(
        &mut self,
        is: &mut Reader<'_>,
        _protocol_version: u16,
    ) -> Result<(), SerializationError> {
        self.name = is.read_string16()?;
        self.gain = is.read_f32()?;
        self.pitch = is.read_f32()?;
        self.fade = is.read_f32()?;
        Ok(())
    }
}
