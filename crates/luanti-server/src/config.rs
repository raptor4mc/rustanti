// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
//! Port of the server configuration slice: command-line arguments
//! (`src/main.cpp` + `Server` world args), minetest.conf-style settings
//! through `luanti-util::settings::Settings` (upstream `settings.cpp`),
//! and the server-relevant defaults of `defaultsettings.cpp` (ported
//! verbatim). Also owns the world.mt handling (upstream
//! `Server::loadWorldMt` semantics: gameid, backend, load_mod_* keys).

use std::path::{Path, PathBuf};

use luanti_util::settings::Settings as UtilSettings;

/// `Settings`-backed server configuration assembled from defaults,
/// minetest.conf and world.mt (the `Server` construction arguments).
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// `world_path` (`--world` / `--map-dir` positional in upstream
    /// dedicated-server usage)
    pub world_path: PathBuf,
    /// `--config` (default `<world>/minetest.conf`, upstream
    /// `porting::path_user` + minetest.conf; the dedicated server checks
    /// the world dir first)
    pub config_path: PathBuf,
    /// `--port` override; otherwise `settings port` (default 30000)
    pub port: Option<u16>,
    /// `--gameid` override; otherwise `world.mt gameid` (default `minetest`)
    pub gameid: Option<String>,
    /// `--builtin-path` override for the builtin/ directory (a porting
    /// aid; upstream derives it from `porting::path_share`).
    pub builtin_path: Option<PathBuf>,
}

/// CLI parse failure (message mirrors upstream usage text style).
#[derive(Debug, Clone)]
pub struct ArgError(pub String);

impl ServerConfig {
    /// Parse the dedicated-server argument vector
    /// (`src/main.cpp` `parse_commandline`, server-relevant options).
    ///
    /// Returns `Ok(None)` for `--help` (the caller exits with the printed
    /// usage text), `Err` on unknown flags or a missing `--world`.
    pub fn parse_args(args: &[String]) -> Result<(ServerConfig, bool), ArgError> {
        let mut world: Option<PathBuf> = None;
        let mut config_path: Option<PathBuf> = None;
        let mut port: Option<u16> = None;
        let mut gameid: Option<String> = None;
        let mut builtin: Option<PathBuf> = None;
        let mut help = false;

        let mut it = args.iter();
        while let Some(arg) = it.next() {
            let mut value = || -> Result<String, ArgError> {
                it.next()
                    .map(|v| v.clone())
                    .ok_or_else(|| ArgError(format!("missing value for {arg}")))
            };
            match arg.as_str() {
                "--world" | "--map-dir" | "-w" => world = Some(PathBuf::from(value()?)),
                "--config" => config_path = Some(PathBuf::from(value()?)),
                "--port" => {
                    let v = value()?;
                    port = Some(
                        v.parse::<u16>()
                            .map_err(|_| ArgError(format!("invalid port: {v}")))?,
                    );
                }
                "--gameid" => gameid = Some(value()?),
                "--builtin-path" => builtin = Some(PathBuf::from(value()?)),
                "--help" | "-h" => help = true,
                other => return Err(ArgError(format!("unrecognized argument: {other}"))),
            }
        }

        if help {
            return Ok((ServerConfig {
                world_path: PathBuf::new(),
                config_path: PathBuf::new(),
                port: None,
                gameid: None,
                builtin_path: None,
            }, true));
        }

        let world_path = world.ok_or_else(|| {
            ArgError("world path is required: use --world <path>".to_string())
        })?;

        Ok((
            ServerConfig {
                config_path: config_path.unwrap_or_else(|| world_path.join("minetest.conf")),
                world_path,
                port,
                gameid,
                builtin_path: builtin,
            },
            false,
        ))
    }

    /// The usage text printed for `--help` (mirrors the upstream
    /// dedicated-server option list, server-relevant slice).
    pub fn usage() -> String {
        format!(
            "Usage: {} [options]\n\
             Options:\n\
             \x20 --world <path>       world directory (required)\n\
             \x20 --config <path>      configuration file (default: <world>/minetest.conf)\n\
             \x20 --port <number>      UDP port (default: settings port = 30000)\n\
             \x20 --gameid <id>        game id (default: world.mt gameid = minetest)\n\
             \x20 --builtin-path <p>   builtin/ directory override\n\
             \x20 --help               show this help\n",
            "luanti-server"
        )
    }

    /// Resolve the builtin/ directory: explicit flag, then `LUANTI_BUILTIN_DIR`,
    /// then the upstream source tree layout (porting aid).
    pub fn builtin_dir(&self) -> PathBuf {
        if let Some(p) = &self.builtin_path {
            return p.clone();
        }
        if let Ok(p) = std::env::var("LUANTI_BUILTIN_DIR") {
            if !p.is_empty() {
                return PathBuf::from(p);
            }
        }
        // Fall back to the source checkout relative to the world or cwd
        for base in [self.world_path.as_path(), Path::new(".")].into_iter() {
            let candidate = base.join("luanti-master/builtin");
            if candidate.is_dir() {
                return candidate;
            }
        }
        PathBuf::from("/usr/share/luanti/builtin")
    }

    /// Build the settings hierarchy: server defaults (verbatim from
    /// `defaultsettings.cpp`), then `minetest.conf` (if present), then the
    /// world's `world.mt` (gameid / backend / mod_storage_backend /
    /// load_mod_* and any user settings).
    pub fn build_settings(&self) -> UtilSettings {
        let mut settings = UtilSettings::new("");
        apply_server_defaults(&mut settings);

        if self.config_path.is_file() {
            if let Ok(text) = std::fs::read_to_string(&self.config_path) {
                settings.parse_config_lines(&text);
            }
        }

        let world_mt = self.world_path.join("world.mt");
        if world_mt.is_file() {
            if let Ok(text) = std::fs::read_to_string(&world_mt) {
                settings.parse_config_lines(&text);
            }
        }
        settings
    }

    /// Effective listen port: `--port` overrides the `port` setting.
    pub fn effective_port(&self, settings: &UtilSettings) -> u16 {
        self.port.unwrap_or_else(|| {
            settings
                .get_u16_no_ex("port")
                .unwrap_or(30000)
        })
    }

    /// Effective game id: `--gameid` overrides `world.mt gameid`.
    pub fn effective_gameid(&self, settings: &UtilSettings) -> String {
        self.gameid
            .clone()
            .or_else(|| settings.get_no_ex("gameid"))
            .unwrap_or_else(|| "minetest".to_string())
    }
}

/// The server-relevant defaults of `src/defaultsettings.cpp`, ported
/// verbatim (values and key names identical to upstream, comment groups
/// kept as in upstream's `// Network` / `// Server` blocks). Client-only
/// sections (fonts, graphics, sound, keymap) are deliberately absent.
pub fn apply_server_defaults(settings: &mut UtilSettings) {
    let defaults: &[(&str, &str)] = &[
        // Network (defaultsettings.cpp, // Network block)
        ("enable_ipv6", "true"),
        ("ipv6_server", "true"),
        ("max_packets_per_iteration", "1024"),
        ("port", "30000"),
        ("strict_protocol_version_checking", "false"),
        ("protocol_version_min", "1"),
        ("player_transfer_distance", "0"),
        ("max_simultaneous_block_sends_per_client", "50"),
        // Server
        ("motd", ""),
        ("max_users", "15"),
        ("creative_mode", "false"),
        ("enable_damage", "true"),
        ("default_password", ""),
        ("default_privs", "interact, shout"),
        ("enable_pvp", "true"),
        ("enable_mod_channels", "false"),
        ("disallow_empty_password", "false"),
        ("enable_rollback_recording", "false"),
        ("deprecated_lua_api_handling", "log"),
        ("kick_msg_shutdown", "Server shutting down."),
        (
            "kick_msg_crash",
            "This server has experienced an internal error. You will now be disconnected.",
        ),
        ("ask_reconnect_on_crash", "false"),
        ("chat_message_format", "<@name> @message"),
        ("profiler_print_interval", "0"),
        ("active_object_send_range_blocks", "8"),
        ("active_block_range", "4"),
        ("max_block_send_distance", "13"),
        ("block_send_optimize_distance", "4"),
        ("block_cull_optimize_distance", "25"),
        ("server_side_occlusion_culling", "true"),
        ("csm_restriction_flags", "62"),
        ("csm_restriction_noderange", "0"),
        ("max_clearobjects_extra_loaded_blocks", "4096"),
        ("time_speed", "72"),
        ("world_start_time", "6125"),
        ("server_unload_unused_data_timeout", "29"),
        ("max_objects_per_block", "256"),
        ("server_map_save_interval", "5.3"),
        ("chat_message_max_size", "500"),
        ("chat_message_limit_per_10sec", "8.0"),
        ("chat_message_limit_trigger_kick", "50"),
        ("sqlite_synchronous", "2"),
        ("map_compression_level_disk", "-1"),
        ("map_compression_level_net", "-1"),
        ("full_block_send_enable_min_time_from_building", "2.0"),
        ("dedicated_server_step", "0.09"),
        ("active_block_mgmt_interval", "2.0"),
        ("abm_interval", "1.0"),
        ("abm_time_budget", "0.2"),
        ("nodetimer_interval", "0.2"),
        ("ignore_world_load_errors", "false"),
        ("remote_media", ""),
        ("debug_log_level", "action"),
        ("debug_log_size_max", "50"),
        ("chat_log_level", "error"),
        ("emergequeue_limit_total", "1200"),
        ("emergequeue_limit_diskonly", "150"),
        ("emergequeue_limit_generate", "150"),
        ("num_emerge_threads", "0"),
        ("secure.trusted_mods", ""),
        ("secure.http_mods", ""),
        ("strip_color_codes", "true"),
        ("random_mod_load_order", "false"),
        ("recent_chat_messages", "6"),
    ];
    for (key, value) in defaults {
        settings.set(key, value);
    }
}

/// `Server::loadWorldMt` + the create-default-world path of upstream
/// `main.cpp` / `Database` setup: ensure the world directory exists and
/// contains a minimal world.mt (gameid + backend + mod_storage_backend).
pub fn ensure_world(world: &Path, gameid: &str) -> Result<(), String> {
    std::fs::create_dir_all(world)
        .map_err(|e| format!("failed to create world directory {}: {e}", world.display()))?;
    let world_mt = world.join("world.mt");
    if world_mt.is_file() {
        return Ok(());
    }
    let content = format!(
        "gameid = {gameid}\nbackend = files\nmod_storage_backend = files\n"
    );
    std::fs::write(&world_mt, content)
        .map_err(|e| format!("failed to write {}: {e}", world_mt.display()))
}

/// The map database backend of a world (`world.mt backend`, upstream
/// `ServerMap` database selection). Defaults to `files` like upstream
/// `Database_Files` fallback for worlds without an explicit backend.
pub fn map_backend_from_settings(settings: &UtilSettings) -> MapBackend {
    match settings.get_no_ex("backend").as_deref() {
        Some("sqlite3") => MapBackend::Sqlite3,
        Some("dummy") => MapBackend::Dummy,
        _ => MapBackend::Files,
    }
}

/// Map database backend choices of `world.mt backend`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapBackend {
    Files,
    Sqlite3,
    Dummy,
}
