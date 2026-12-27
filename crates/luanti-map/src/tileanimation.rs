//! Tile animation params (upstream: src/tileanimation.{h,cpp}).

use crate::irr_math::{V2f, V2u32};
use crate::serialization::{Reader, SerializationError, Writer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum TileAnimationType {
    None = 0,
    VerticalFrames = 1,
    Sheet2D = 2,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TileAnimationParams {
    pub type_: TileAnimationType,
    /// Vertical frames: (aspect_w, aspect_h, length)
    pub vertical_frames: Option<(u16, u16, f32)>,
    /// Sheet 2D: (frames_w, frames_h, frame_length)
    pub sheet_2d: Option<(u8, u8, f32)>,
}

impl Default for TileAnimationParams {
    fn default() -> Self {
        TileAnimationParams {
            type_: TileAnimationType::None,
            vertical_frames: None,
            sheet_2d: None,
        }
    }
}

impl TileAnimationParams {
    pub fn serialize(&self, os: &mut Writer, protocol_ver: u16) {
        // The particle code overloads the length parameter so that negative
        // numbers indicate an extra feature which old clients don't
        // understand (crash). In hindsight it would have been better to use
        // an extra parameter for this but we're stuck with this now.
        let need_abs = protocol_ver < 40;

        os.write_u8(self.type_ as u8);
        if self.type_ == TileAnimationType::VerticalFrames {
            let (aspect_w, aspect_h, length) = self.vertical_frames.unwrap_or((0, 0, 0.0));
            os.write_u16(aspect_w);
            os.write_u16(aspect_h);
            os.write_f32(if need_abs { length.abs() } else { length });
        } else if self.type_ == TileAnimationType::Sheet2D {
            let (frames_w, frames_h, frame_length) = self.sheet_2d.unwrap_or((0, 0, 0.0));
            os.write_u8(frames_w);
            os.write_u8(frames_h);
            os.write_f32(if need_abs {
                frame_length.abs()
            } else {
                frame_length
            });
        }
    }

    pub fn de_serialize(&mut self, is: &mut Reader<'_>, _protocol_ver: u16) -> Result<(), SerializationError> {
        let type_raw = is.read_u8()?;
        match type_raw {
            0 => {
                self.type_ = TileAnimationType::None;
            }
            1 => {
                self.type_ = TileAnimationType::VerticalFrames;
                let aspect_w = is.read_u16()?;
                let aspect_h = is.read_u16()?;
                let length = is.read_f32()?;
                self.vertical_frames = Some((aspect_w, aspect_h, length));
            }
            2 => {
                self.type_ = TileAnimationType::Sheet2D;
                let frames_w = is.read_u8()?;
                let frames_h = is.read_u8()?;
                let frame_length = is.read_f32()?;
                self.sheet_2d = Some((frames_w, frames_h, frame_length));
            }
            _ => {
                self.type_ = TileAnimationType::None;
            }
        }
        Ok(())
    }

    fn determine_params(
        &self,
        texture_size: V2u32,
    ) -> Result<(i32, i32, V2u32), SerializationError> {
        // (frame_count, frame_length_ms, frame_size); caller should check
        // type != TAT_NONE
        assert!(self.type_ != TileAnimationType::None);
        if self.type_ == TileAnimationType::VerticalFrames {
            let (aspect_w, aspect_h, length) = self.vertical_frames.unwrap_or((0, 0, 0.0));
            let frame_height = (texture_size.x as f32 / aspect_w as f32 * aspect_h as f32) as i32;
            let frame_count = (texture_size.y as i32) / frame_height;
            let frame_length_ms = (1000.0 * length) as i32 / frame_count;
            Ok((frame_count, frame_length_ms, V2u32::new(texture_size.x, frame_height as u32)))
        } else if self.type_ == TileAnimationType::Sheet2D {
            let (frames_w, frames_h, frame_length) = self.sheet_2d.unwrap_or((0, 0, 0.0));
            Ok((
                frames_w as i32 * frames_h as i32,
                (1000.0 * frame_length) as i32,
                V2u32::new(
                    texture_size.x / frames_w as u32,
                    texture_size.y / frames_h as u32,
                ),
            ))
        } else {
            Ok((0, 0, V2u32::new(0, 0)))
        }
    }

    pub fn get_frame_count(&self, texture_size: V2u32) -> i32 {
        self.determine_params(texture_size).map(|v| v.0).unwrap_or(0)
    }

    pub fn get_frame_length_ms(&self, texture_size: V2u32) -> i32 {
        self.determine_params(texture_size).map(|v| v.1).unwrap_or(0)
    }

    pub fn get_frame_size(&self, texture_size: V2u32) -> V2u32 {
        self.determine_params(texture_size).map(|v| v.2).unwrap_or(V2u32::new(0, 0))
    }

    pub fn get_texture_modifer(&self, os: &mut Writer, texture_size: V2u32, frame: i32) {
        if self.type_ == TileAnimationType::None {
            return;
        }
        if self.type_ == TileAnimationType::VerticalFrames {
            let frame_count = self.get_frame_count(texture_size);
            os.buf
                .extend_from_slice(format!("^[verticalframe:{frame_count}:{frame}").as_bytes());
        } else if self.type_ == TileAnimationType::Sheet2D {
            let (frames_w, _frames_h, _) = self.sheet_2d.unwrap_or((0, 0, 0.0));
            let q = frame / frames_w as i32;
            let r = frame % frames_w as i32;
            os.buf.extend_from_slice(
                format!(
                    "^[sheet:{}x{}:{},{}",
                    frames_w, _frames_h, r, q
                )
                .as_bytes(),
            );
        }
    }

    /// Modifies the texture name such that it only contains the first frame
    /// If the texture_size is known (client code), getTextureModifer should
    /// be used instead. This function only exists for compatibility with old
    /// clients.
    pub fn extract_first_frame(&self, name: &mut String) {
        if name.is_empty() {
            return;
        }

        match self.type_ {
            TileAnimationType::VerticalFrames => {
                // Can't use "[verticalframe", since the server doesn't know
                // the texture size.
                let (aspect_w, aspect_h, _) = self.vertical_frames.unwrap_or((0, 0, 0.0));
                str_texture_modifiers_escape(name);
                *name = format!(
                    "[combine:{aspect_w}x{aspect_h}:0,0={name}"
                );
            }
            TileAnimationType::Sheet2D => {
                let (frames_w, frames_h, _) = self.sheet_2d.unwrap_or((0, 0, 0.0));
                *name = format!("{name}^[sheet:{frames_w}x{frames_h}:0,0");
            }
            TileAnimationType::None => {}
        }
    }

    pub fn get_texture_coords(&self, texture_size: V2u32, frame: i32) -> V2f {
        assert!(self.type_ != TileAnimationType::None); // caller should check
        if self.type_ == TileAnimationType::VerticalFrames {
            let (aspect_w, aspect_h, _) = self.vertical_frames.unwrap_or((0, 0, 0.0));
            let frame_height =
                (texture_size.x as f32 / aspect_w as f32 * aspect_h as f32) as u32;
            let ret = V2u32::new(0, frame_height * frame as u32);
            V2f::from(ret) / V2f::from(texture_size)
        } else if self.type_ == TileAnimationType::Sheet2D {
            let frame_size = self.get_frame_size(texture_size);
            let (frames_w, _frames_h, _) = self.sheet_2d.unwrap_or((0, 0, 0.0));
            let q = frame / frames_w as i32;
            let r = frame % frames_w as i32;
            let ret = V2u32::new(
                r as u32 * frame_size.x,
                q as u32 * frame_size.y,
            );
            V2f::from(ret) / V2f::from(texture_size)
        } else {
            V2f::new(0.0, 0.0)
        }
    }
}

/// `str_texture_modifiers_escape` (upstream: util/string.h)
pub fn str_texture_modifiers_escape(str_: &mut String) {
    *str_ = str_.replace('\\', "\\\\");
    *str_ = str_.replace('^', "\\^");
    *str_ = str_.replace(':', "\\:");
}
