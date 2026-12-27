// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 celeron55, Perttu Ahola <celeron55@gmail.com>
//
//! Port of the dedicated-server main (upstream `src/main.cpp` dedicated
//! branch + `Server::run`): argument parsing, world directory creation,
//! startup log lines, the step-driven main loop over a real
//! `std::net::UdpSocket` transport, and clean shutdown on SIGINT.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use luanti_net::socket::{Address, UdpTransport};
use luanti_server::config::{ensure_world, ServerConfig};
use luanti_server::server::{ServerError, Server};

/// SIGINT / SIGTERM flag (upstream: `g_killed` / porting signal handler).
static KILLED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_sig: libc::c_int) {
    KILLED.store(true, Ordering::SeqCst);
}

fn install_signal_handlers() {
    unsafe {
        libc::signal(libc::SIGINT, on_signal as *const () as usize);
        libc::signal(libc::SIGTERM, on_signal as *const () as usize);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (config, help) = match ServerConfig::parse_args(&args) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{}: {}", env!("CARGO_BIN_NAME"), e.0);
            eprint!("{}", ServerConfig::usage());
            std::process::exit(1);
        }
    };
    if help {
        print!("{}", ServerConfig::usage());
        return;
    }

    match run(config) {
        Ok(()) => println!("Server shut down cleanly."),
        Err(e) => {
            eprintln!("Server error: {}", e.0);
            std::process::exit(1);
        }
    }
}

fn run(config: ServerConfig) -> Result<(), ServerError> {
    install_signal_handlers();

    // Effective game id (before world creation: world.mt defaults to it).
    let probe_settings = config.build_settings();
    let gameid = config.effective_gameid(&probe_settings);

    // Create the world directory + a minimal world.mt if missing.
    ensure_world(&config.world_path, &gameid)
        .map_err(ServerError)?;

    // Assemble the server (script boot, mods, env, databases).
    let settings = config.build_settings();
    let port = config.effective_port(&settings);
    let backend = luanti_server::config::map_backend_from_settings(&settings);

    // Bind the real UDP socket (upstream UDPSocket::Bind + Connection).
    let bind = Address::Ipv4 { address: [0, 0, 0, 0], port };
    let transport = UdpTransport::bind(bind)
        .map_err(|e| ServerError(format!("failed to bind UDP port {port}: {e}")))?;

    // Startup lines (upstream-style: actionstream output of Server).
    println!("Minetest dedicated server (Rust port of src/server.cpp)");
    println!("World path: {}", config.world_path.display());
    println!("Config path: {}", config.config_path.display());
    println!("Game id: {gameid}");
    println!(
        "Using map backend: {}",
        match backend {
            luanti_server::config::MapBackend::Files => "files",
            luanti_server::config::MapBackend::Sqlite3 => "sqlite3",
            luanti_server::config::MapBackend::Dummy => "dummy",
        }
    );
    println!("Listening on 0.0.0.0:{port}");

    let mut server = Server::new(config, transport)?;

    // Main loop: step-driven like upstream Server::run's receive/mstep
    // cycle, paced at the dedicated_server_step quantum.
    let step = server
        .settings
        .get_float_no_ex("dedicated_server_step")
        .unwrap_or(0.09)
        .max(0.01);
    let started = Instant::now();
    let mut last = Instant::now();

    while !KILLED.load(Ordering::SeqCst) {
        // Real dtime from the wall clock, clamped like upstream
        // (Server::run caps at dedicated_server_step bounds).
        let dt = last.elapsed().as_secs_f32();
        last = Instant::now();

        server.step(dt.max(0.0).min(step * 4.0))?;

        if server.shutdown.is_requested {
            break;
        }

        std::thread::sleep(Duration::from_secs_f32(step));
    }

    if KILLED.load(Ordering::SeqCst) {
        println!("Received SIGINT/SIGTERM, shutting down.");
    }

    // Clean shutdown: save players, persist environment + map.
    server.shutdown_state_save();
    let _ = started;
    Ok(())
}
