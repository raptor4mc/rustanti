//! Legacy node metadata deserialization
//! (upstream: src/content_nodemeta.{h,cpp}).

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2013 celeron55, Perttu Ahola <celeron55@gmail.com>

use crate::irr_math::V3s16;
use crate::metadata::{IMetadata, NodeMetadata, NodeMetadataList};
use crate::nodetimer::{NodeTimer, NodeTimerList};
use crate::serialization::{Reader, SerializationError};

const NODEMETA_GENERIC: i16 = 1;
const NODEMETA_SIGN: i16 = 14;
const NODEMETA_CHEST: i16 = 15;
const NODEMETA_FURNACE: i16 = 16;
const NODEMETA_LOCKABLE_CHEST: i16 = 17;

/// Returns true if a node timer must be set.
/// `content_nodemeta_deserialize_legacy_body`
fn content_nodemeta_deserialize_legacy_body(
    is: &mut Reader<'_>,
    id: i16,
    meta: &mut NodeMetadata,
) -> Result<bool, SerializationError> {
    meta.clear();

    if id == NODEMETA_GENERIC {
        // GenericNodeMetadata (0.4-dev)
        meta.get_inventory_mut().de_serialize(is)?;
        is.read_string32()?; // m_text
        is.read_string16()?; // m_owner

        meta.set_string("infotext", &is.read_string16()?);
        meta.set_string("formspec", &is.read_string16()?);
        is.read_u8()?; // m_allow_text_input
        is.read_u8()?; // m_allow_removal
        is.read_u8()?; // m_enforce_owner

        let num_vars = is.read_u32()?;
        for _ in 0..num_vars {
            let name = is.read_string16()?;
            let var = is.read_string32()?;
            meta.set_string(&name, &var);
        }
        Ok(false)
    } else if id == NODEMETA_SIGN {
        // SignNodeMetadata
        meta.set_string("text", &is.read_string16()?);
        meta.set_string("infotext", &format!("\"{}\"", meta.get_string("text")));
        meta.set_string("formspec", "field[text;;${text}]");
        Ok(false)
    } else if id == NODEMETA_CHEST {
        // ChestNodeMetadata
        meta.get_inventory_mut().de_serialize(is)?;

        // Rename inventory list "0" to "main"
        rename_list_zero_to(meta, "main");

        meta.set_string(
            "formspec",
            "size[8,9]list[current_name;main;0,0;8,4;]list[current_player;main;0,5;8,4;]",
        );
        Ok(false)
    } else if id == NODEMETA_LOCKABLE_CHEST {
        // LockingChestNodeMetadata
        meta.set_string("owner", &is.read_string16()?);
        meta.get_inventory_mut().de_serialize(is)?;

        rename_list_zero_to(meta, "main");

        meta.set_string(
            "formspec",
            "size[8,9]list[current_name;main;0,0;8,4;]list[current_player;main;0,5;8,4;]",
        );
        Ok(false)
    } else if id == NODEMETA_FURNACE {
        // FurnaceNodeMetadata
        meta.get_inventory_mut().de_serialize(is)?;
        // upstream reads with `is >> temp` (whitespace-separated text ints)
        let temp = read_text_int(is)?;
        meta.set_string("fuel_totaltime", &luanti_util::string::ftos(temp as f32 / 10.0));
        let temp = read_text_int(is)?;
        meta.set_string("fuel_time", &luanti_util::string::ftos(temp as f32 / 10.0));
        let _ = read_text_int(is)?;
        // meta->setString("src_totaltime", ftos((float)temp/10));
        let temp = read_text_int(is)?;
        meta.set_string("src_time", &luanti_util::string::ftos(temp as f32 / 10.0));

        meta.set_string(
            "formspec",
            "size[8,9]list[current_name;fuel;2,3;1,1;]list[current_name;src;2,1;1,1;]list[current_name;dst;5,1;2,2;]list[current_player;main;0,5;8,4;]",
        );
        Ok(true)
    } else {
        Err(SerializationError::Serialization(
            "Unknown legacy node metadata".into(),
        ))
    }
}

/// Rename an inventory list "0" to `new_name` (chest conversion quirk).
fn rename_list_zero_to(meta: &mut NodeMetadata, new_name: &str) {
    if let Some(inv) = meta.get_inventory_mut().inventory_mut() {
        if inv.get_list("main").is_none() {
            if let Some(list) = inv.get_list("0") {
                if list.get_name() == "0" {
                    // upstream mutates the found list in place
                    if let Some(l) = inv.get_list_mut("0") {
                        l.set_name(new_name);
                    }
                }
            }
        }
    }
}

/// `is >> temp` equivalent: skip whitespace, then read a decimal integer.
/// Upstream leaves `temp = 0` when extraction fails (failbit set), so a
/// missing/garbled number yields 0 rather than an error.
fn read_text_int(is: &mut Reader<'_>) -> Result<i32, SerializationError> {
    // skip whitespace
    loop {
        let saved = is.pos();
        if !is.can_read() {
            break;
        }
        let b = is.take(1)?[0];
        if b == b' ' || b == b'\n' || b == b'\r' || b == b'\t' {
            continue;
        }
        is.set_pos(saved);
        break;
    }
    let mut digits = String::new();
    loop {
        if !is.can_read() {
            break;
        }
        let saved = is.pos();
        let b = is.take(1)?[0];
        if b.is_ascii_digit() || b == b'-' {
            digits.push(b as char);
        } else {
            is.set_pos(saved);
            break;
        }
    }
    Ok(digits.parse::<i32>().unwrap_or(0))
}

/// `content_nodemeta_deserialize_legacy_meta` — reads id + data, returns
/// whether a node timer must be set.
fn content_nodemeta_deserialize_legacy_meta(
    is: &mut Reader<'_>,
    meta: &mut NodeMetadata,
) -> Result<bool, SerializationError> {
    // Read id
    let id = is.read_s16()?;

    // Read data
    let data = is.read_string16()?;
    content_nodemeta_deserialize_legacy_body(&mut Reader::new(data.as_bytes()), id, meta)
}

/// `content_nodemeta_deserialize_legacy`
pub fn content_nodemeta_deserialize_legacy(
    is: &[u8],
    meta: &mut NodeMetadataList,
    timers: &mut NodeTimerList,
    inventory_factory: &dyn Fn() -> Box<dyn crate::metadata::InventoryHandle>,
) -> Result<(), SerializationError> {
    meta.clear();
    timers.clear();

    let mut is = Reader::new(is);

    let version = is.read_u16()?;

    if version > 1 {
        return Err(SerializationError::Serialization(
            "content_nodemeta_deserialize_legacy: version not supported".into(),
        ));
    }

    let count = is.read_u16()?;

    for _ in 0..count {
        let p16 = is.read_u16()?;

        let z = (p16 as i32 / 16 / 16) as i16;
        let mut rem = p16;
        rem -= (z as u16) * 16 * 16;
        let y = (rem as i32 / 16) as i16;
        rem -= (y as u16) * 16;
        let x = rem as i16;
        let p = V3s16::new(x, y, z);

        if meta.get(p).is_some() {
            // already set data at position: Ignoring
            continue;
        }

        let mut data = NodeMetadata::new(inventory_factory());
        let need_timer = content_nodemeta_deserialize_legacy_meta(&mut is, &mut data)?;
        meta.set(p, data);

        if need_timer {
            timers.set(NodeTimer::new(1.0, 0.0, p));
        }
    }
    Ok(())
}
