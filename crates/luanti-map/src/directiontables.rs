//! Direction tables (upstream: src/util/directiontables.{h,cpp}).

use crate::irr_math::V3s16;

/// Direction in the 6D format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Direction6D {
    // 0
    Zp,
    Yp,
    Xp,
    Zn,
    Yn,
    Xn,
    // 6
    XnYp,
    XpYp,
    YpZp,
    YpZn,
    XnZp,
    XpZp,
    XnZn,
    XpZn,
    XnYn,
    XpYn,
    YnZp,
    YnZn,
    // 18
    XnYpZp,
    XpYpZp,
    XnYpZn,
    XpYpZn,
    XnYnZp,
    XpYnZp,
    XnYnZn,
    XpYnZn,
    // 26
    D6d,
}

// aliases (upstream names)
pub const D6D_BACK: Direction6D = Direction6D::Zp;
pub const D6D_TOP: Direction6D = Direction6D::Yp;
pub const D6D_RIGHT: Direction6D = Direction6D::Xp;
pub const D6D_FRONT: Direction6D = Direction6D::Zn;
pub const D6D_BOTTOM: Direction6D = Direction6D::Yn;
pub const D6D_LEFT: Direction6D = Direction6D::Xn;

/// Direction in the wallmounted format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum DirectionWallmounted {
    Yp,
    Yn,
    Xp,
    Xn,
    Zp,
    Zn,
    // 2 additional special states (3 bits)
    S1,
    S2,
    Count,
}

pub use DirectionWallmounted::{S1 as DwmS1, S2 as DwmS2, Count as DWM_COUNT};

pub const G_6DIRS: [V3s16; 6] = [
    V3s16::new(0, 0, 1),  // back
    V3s16::new(0, 1, 0),  // top
    V3s16::new(1, 0, 0),  // right
    V3s16::new(0, 0, -1), // front
    V3s16::new(0, -1, 0), // bottom
    V3s16::new(-1, 0, 0), // left
];

pub const G_7DIRS: [V3s16; 7] = [
    V3s16::new(0, 0, 1),  // back
    V3s16::new(0, 1, 0),  // top
    V3s16::new(1, 0, 0),  // right
    V3s16::new(0, 0, -1), // front
    V3s16::new(0, -1, 0), // bottom
    V3s16::new(-1, 0, 0), // left
    V3s16::new(0, 0, 0),  // self
];

pub const G_26DIRS: [V3s16; 26] = [
    // +right, +top, +back
    V3s16::new(0, 0, 1),
    V3s16::new(0, 1, 0),
    V3s16::new(1, 0, 0),
    V3s16::new(0, 0, -1),
    V3s16::new(0, -1, 0),
    V3s16::new(-1, 0, 0),
    // 6
    V3s16::new(-1, 1, 0), // top left
    V3s16::new(1, 1, 0),  // top right
    V3s16::new(0, 1, 1),  // top back
    V3s16::new(0, 1, -1), // top front
    V3s16::new(-1, 0, 1), // back left
    V3s16::new(1, 0, 1),  // back right
    V3s16::new(-1, 0, -1), // front left
    V3s16::new(1, 0, -1), // front right
    V3s16::new(-1, -1, 0), // bottom left
    V3s16::new(1, -1, 0), // bottom right
    V3s16::new(0, -1, 1), // bottom back
    V3s16::new(0, -1, -1), // bottom front
    // 18
    V3s16::new(-1, 1, 1), // top back-left
    V3s16::new(1, 1, 1),  // top back-right
    V3s16::new(-1, 1, -1), // top front-left
    V3s16::new(1, 1, -1), // top front-right
    V3s16::new(-1, -1, 1), // bottom back-left
    V3s16::new(1, -1, 1), // bottom back-right
    V3s16::new(-1, -1, -1), // bottom front-left
    V3s16::new(1, -1, -1), // bottom front-right
    // 26
];

/// 26th is (0,0,0)
pub const G_27DIRS: [V3s16; 27] = {
    let mut d = [V3s16::new(0, 0, 0); 27];
    let mut i = 0;
    while i < 26 {
        d[i] = G_26DIRS[i];
        i += 1;
    }
    d[26] = V3s16::new(0, 0, 0);
    d
};

pub const WALLMOUNTED_TO_FACEDIR: [u8; 8] = [
    20,
    0,
    16 + 1,
    12 + 3,
    8,
    4 + 2,
    20 + 1, // special 1
    0 + 1,  // special 2
];

pub const WALLMOUNTED_DIRS: [V3s16; 8] = [
    V3s16::new(0, 1, 0),
    V3s16::new(0, -1, 0),
    V3s16::new(1, 0, 0),
    V3s16::new(-1, 0, 0),
    V3s16::new(0, 0, 1),
    V3s16::new(0, 0, -1),
    V3s16::new(0, 0, 0), // (upstream only lists 6; the remaining 2 entries are
    V3s16::new(0, 0, 0), //  zero-initialized in C++)
];

pub const FACEDIR_DIRS: [V3s16; 32] = [
    //0
    V3s16::new(0, 0, 1),
    V3s16::new(1, 0, 0),
    V3s16::new(0, 0, -1),
    V3s16::new(-1, 0, 0),
    //4
    V3s16::new(0, -1, 0),
    V3s16::new(1, 0, 0),
    V3s16::new(0, 1, 0),
    V3s16::new(-1, 0, 0),
    //8
    V3s16::new(0, 1, 0),
    V3s16::new(1, 0, 0),
    V3s16::new(0, -1, 0),
    V3s16::new(-1, 0, 0),
    //12
    V3s16::new(0, 0, 1),
    V3s16::new(0, -1, 0),
    V3s16::new(0, 0, -1),
    V3s16::new(0, 1, 0),
    //16
    V3s16::new(0, 0, 1),
    V3s16::new(0, 1, 0),
    V3s16::new(0, 0, -1),
    V3s16::new(0, -1, 0),
    //20
    V3s16::new(0, 0, 1),
    V3s16::new(-1, 0, 0),
    V3s16::new(0, 0, -1),
    V3s16::new(1, 0, 0),
    // upstream declares 32 entries but only initializes 24; the rest are
    // zero-initialized:
    V3s16::new(0, 0, 0),
    V3s16::new(0, 0, 0),
    V3s16::new(0, 0, 0),
    V3s16::new(0, 0, 0),
    V3s16::new(0, 0, 0),
    V3s16::new(0, 0, 0),
    V3s16::new(0, 0, 0),
    V3s16::new(0, 0, 0),
];

pub const FOURDIR_DIRS: [V3s16; 4] = [
    V3s16::new(0, 0, 1),
    V3s16::new(1, 0, 0),
    V3s16::new(0, 0, -1),
    V3s16::new(-1, 0, 0),
];
