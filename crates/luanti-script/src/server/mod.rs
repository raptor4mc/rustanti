// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors
//
//! Server-side mod loading and mod storage, the glue the future Server
//! assembly consumes:
//!
//! * [`mods`] — 1:1 port of `src/server/mods.{h,cpp}` (ServerModManager)
//!   plus `src/content/mods.{h,cpp}` (ModSpec, getModsInPath,
//!   parseModContents, flattenMods, ModStorage) and
//!   `src/content/mod_configuration.{h,cpp}` (ModConfiguration: world.mt /
//!   mod.conf parsing, dependency resolution with the exact upstream
//!   conflict / circular-dependency error messages).
//! * [`mod_storage`] — port of `src/database/database-files.cpp`
//!   (`ModStorageDatabaseFiles`, the default `mod_storage_backend = files`)
//!   behind a [`mod_storage::ModStorageDatabase`] trait, plus the
//!   `ModStorage` key-value store from `src/content/mods.cpp` and the
//!   `core.get_mod_storage` Lua surface from `src/script/lua_api/l_storage.cpp`.

pub mod mod_storage;
pub mod mods;
