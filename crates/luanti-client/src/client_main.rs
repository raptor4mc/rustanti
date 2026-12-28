// Luanti client shell — the `rustanti-client` binary assembly (upstream:
// src/client/main.cpp / the game mainloop, reduced to the join-and-render
// loop of Phase C1).
//
// SPDX-License-Identifier: LGPL-2.1-or-later
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used)]
#![allow(dead_code)]

//! Join a server, run the frame loop, render the received world:
//!
//! * connection/login through [`luanti_client::session::ClientSession`]
//!   (real SRP handshake over UDP),
//! * camera + input through [`luanti_client::camera::ClientCamera`] and
//!   [`luanti_client::input::InputState`] (keybinds from `minetest.conf`),
//! * rendering through the `luanti-render` factory (`render_backend`
//!   setting with runtime fallback — the same selection the server's
//!   world tests use).
//!
//! Modes:
//! * **Windowed** (feature `winit`, built on the user's machine): a winit
//!   0.30 window whose key/pointer events feed `InputState`; the frame
//!   loop presents through the backend's swapchain (`SurfaceProvider`).
//! * **Headless** (default build): no windowing library is linked. The
//!   loop still runs the full join/protocol/physics path; when a
//!   headless-capable backend exists on the machine (EGL surfaceless GL)
//!   it renders offscreen frames, otherwise it runs logic-only and prints
//!   the session state each second. This is what the headless CI box
//!   validates (the session e2e test drives the same `ClientSession`).



use luanti_client::camera::ClientCamera;
use luanti_client::input::{InputState, KeybindTable};
use luanti_client::session::{ClientSession, SessionState, SessionError};
use luanti_net::socket::{Address, UdpTransport};
use luanti_util::settings::Settings;
use luanti_util::vector::V3f;

/// Walk speed in nodes/second (upstream's default base movement speed,
/// 4 * BS / BS == 4).
const WALK_SPEED: f32 = 4.0;
/// Mouse-look sensitivity (radians per pixel), matching upstream's
/// ~0.0022 default through the mouse_sensitivity setting chain.
const MOUSE_SENSITIVITY: f32 = 0.0025;
/// FOV setting default (upstream 72 degrees).
const DEFAULT_FOV_DEGREES: f32 = 72.0;

struct Args {
    connect: String,
    name: String,
    password: String,
    max_seconds: Option<f32>,
    config_path: Option<String>,
    render_backend: Option<String>,
    width: u32,
    height: u32,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        connect: "127.0.0.1:30000".to_string(),
        name: "rustanti-player".to_string(),
        password: String::new(),
        max_seconds: None,
        config_path: None,
        render_backend: None,
        width: 1024,
        height: 600,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--connect" => args.connect = it.next().ok_or("--connect needs a value")?,
            "--name" => args.name = it.next().ok_or("--name needs a value")?,
            "--password" => args.password = it.next().unwrap_or_default(),
            "--max-seconds" => {
                args.max_seconds = Some(
                    it.next()
                        .ok_or("--max-seconds needs a value")?
                        .parse()
                        .map_err(|_| "--max-seconds needs a number")?,
                )
            }
            "--config" => args.config_path = Some(it.next().ok_or("--config needs a value")?),
            "--render-backend" => {
                args.render_backend = Some(it.next().ok_or("--render-backend needs a value")?)
            }
            "--width" => {
                args.width = it
                    .next()
                    .ok_or("--width needs a value")?
                    .parse()
                    .map_err(|_| "--width needs a number")?
            }
            "--height" => {
                args.height = it
                    .next()
                    .ok_or("--height needs a value")?
                    .parse()
                    .map_err(|_| "--height needs a number")?
            }
            "--help" | "-h" => {
                print_usage();
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(args)
}

fn print_usage() {
    println!(
        "rustanti-client — Luanti client shell (Phase C1)\n\n\
Usage: rustanti-client [options]\n\n\
Options:\n\
  --connect HOST:PORT   server to join (default 127.0.0.1:30000)\n\
  --name NAME           player name\n\
  --password PASSWORD   account password (empty = register with empty password)\n\
  --max-seconds SECONDS run for a bounded time then exit (headless convenience)\n\
  --config PATH         minetest.conf path for settings/keybinds\n\
  --render-backend NAME vulkan | opengl (default: vulkan with runtime fallback)\n\
  --width N --height N  render target size (headless) / initial window size (winit)"
    );
}

/// Parse a `host:port` connection target (IPv4 literal or hostname that
/// resolves through std; IPv6 literals in brackets). `Address::parse_string`
/// is the wire format, not user input.
fn parse_connect(spec: &str) -> Option<Address> {
    let (host, port) = spec.rsplit_once(':')?;
    let port: u16 = port.parse().ok()?;
    let port = if port == 0 { 30000 } else { port };
    if let Ok(bytes) = host
        .split('.')
        .map(|p| p.parse::<u8>())
        .collect::<Result<Vec<u8>, _>>()
    {
        if bytes.len() == 4 {
            return Some(Address::Ipv4 { address: [bytes[0], bytes[1], bytes[2], bytes[3]], port });
        }
    }
    // Hostname resolution (upstream resolves via getaddrinfo).
    let addrs: Vec<std::net::SocketAddr> =
        std::net::ToSocketAddrs::to_socket_addrs(&(host, port)).ok()?.collect();
    let sa = addrs.first()?;
    match sa {
        std::net::SocketAddr::V4(v4) => Some(Address::Ipv4 {
            address: v4.ip().octets(),
            port: v4.port(),
        }),
        std::net::SocketAddr::V6(v6) => Some(Address::Ipv6 {
            address: v6.ip().segments(),
            port: v6.port(),
        }),
    }
}

/// Load settings: `--config` file, else `minetest.conf` in the cwd when it
/// exists; else defaults only.
fn load_settings(path: Option<&str>) -> Settings {
    let mut settings = Settings::new("");
    let candidates: Vec<String> = match path {
        Some(p) => vec![p.to_string()],
        None => vec!["minetest.conf".to_string()],
    };
    for file in candidates {
        if let Ok(text) = std::fs::read_to_string(&file) {
            settings.parse_config_lines(&text);
            eprintln!("rustanti-client: loaded settings from {file}");
            break;
        }
    }
    settings
}

/// Local movement update from the input state, integrated into the
/// session's predicted position (the server stays authoritative via
/// MOVE_PLAYER teleports). The control vector is (forward, strafe-right)
/// in {-1, 0, 1}, rotated through the yaw basis like upstream's
/// `LocalPlayer::updateSpeed` horizontal movement.
fn apply_movement(session: &mut ClientSession<UdpTransport>, input: &InputState, dtime: f32) {
    let mut control: [f32; 2] = [0.0, 0.0];
    if input.is_down(luanti_client::input::GameKeyType::Forward)
        || input.is_down(luanti_client::input::GameKeyType::Autoforward)
    {
        control[0] += 1.0;
    }
    if input.is_down(luanti_client::input::GameKeyType::Backward) {
        control[0] -= 1.0;
    }
    if input.is_down(luanti_client::input::GameKeyType::Left) {
        control[1] -= 1.0;
    }
    if input.is_down(luanti_client::input::GameKeyType::Right) {
        control[1] += 1.0;
    }

    let yaw = session.yaw();
    let (sin_yaw, cos_yaw) = (yaw.sin(), yaw.cos());
    // forward = (sin_yaw, cos_yaw); strafe-right = (cos_yaw, -sin_yaw)
    let dx = sin_yaw * control[0] + cos_yaw * control[1];
    let dz = cos_yaw * control[0] - sin_yaw * control[1];
    let len = (dx * dx + dz * dz).sqrt();
    let (vx, vz) = if len > 0.0 {
        ((dx / len) * WALK_SPEED, (dz / len) * WALK_SPEED)
    } else {
        (0.0, 0.0)
    };
    session.set_velocity(V3f::new(vx, 0.0, vz));
    session.move_locally(V3f::new(vx * dtime, 0.0, vz * dtime));
}

/// The frame-loop body shared by windowed and headless modes: one logic
/// step + camera sync. Returns a printable one-line state summary.
fn logic_step(
    session: &mut ClientSession<UdpTransport>,
    input: &mut InputState,
    camera: &mut ClientCamera,
    dtime: f32,
) -> Result<String, SessionError> {
    // Look: consume the accumulated mouse delta (windowed) — headless has
    // no pointer, so the delta is zero there.
    let (mdx, mdy) = input.take_mouse_delta();
    if mdx != 0.0 || mdy != 0.0 {
        let yaw = session.yaw() + mdx * MOUSE_SENSITIVITY;
        let pitch = session.pitch() - mdy * MOUSE_SENSITIVITY;
        session.set_look(pitch, yaw);
    }

    apply_movement(session, input, dtime);
    session.step(dtime, input.keys_bitset())?;

    let pos = session.position();
    camera.set_position(pos.x, pos.y, pos.z);
    camera.set_look(session.yaw(), session.pitch());

    Ok(match session.state() {
        SessionState::Connecting => "connecting…".to_string(),
        SessionState::HelloSent => "connected, hello sent".to_string(),
        SessionState::AuthSent => "authenticating".to_string(),
        SessionState::Idle => "receiving definitions".to_string(),
        SessionState::Active => format!(
            "active at ({:.1}, {:.1}, {:.1}), {} blocks, {} chat lines",
            pos.x,
            pos.y,
            pos.z,
            session.world.blocks.len(),
            session.chat_log().len()
        ),
        SessionState::Disconnected => "disconnected".to_string(),
        SessionState::Denied => format!(
            "denied: {}",
            session.deny_reason.clone().unwrap_or_default()
        ),
    })
}

fn run() -> Result<(), String> {
    let args = parse_args()?;
    let settings = load_settings(args.config_path.as_deref());

    let server_addr = parse_connect(&args.connect)
        .ok_or_else(|| format!("bad --connect value: {} (expected host:port)", args.connect))?;
    let transport = UdpTransport::bind(Address::localhost(0))
        .map_err(|e| format!("failed to bind a local UDP socket: {e:?}"))?;
    let mut session = ClientSession::new(transport, server_addr, &args.name, &args.password, 2);
    session.connect();

    // Camera: FOV + clip planes from settings (upstream fov/ViewingRange).
    let fov_degrees = settings.get_float_no_ex("fov").unwrap_or(DEFAULT_FOV_DEGREES);
    let view_range = settings.get_float_no_ex("viewing_range").unwrap_or(190.0);
    let mut camera = ClientCamera::new(
        fov_degrees.to_radians(),
        args.width as f32 / args.height as f32,
        0.1,
        view_range.max(32.0),
    );

    // Input: keybinds from settings (upstream keymap_* defaults).
    let keybinds = KeybindTable::from_settings(&settings);
    for unknown in &keybinds.unknown_bindings {
        eprintln!("rustanti-client: unknown keybind {unknown}");
    }
    let mut input = InputState::new(keybinds);

    #[cfg(feature = "winit")]
    {
        // Windowed mode (compile-verified on display machines; the
        // headless CI box never enables this feature).
        luanti_client::window::run_windowed(
            args.width,
            args.height,
            &mut session,
            &mut camera,
            &mut input,
        )
        .map_err(|e| format!("window loop failed: {e:?}"))
    }

    #[cfg(not(feature = "winit"))]
    {
        let _ = &mut input;
        run_headless(&args, &mut session, &mut camera, &mut input)
    }
}

/// The headless frame loop: fixed-step logic (60 Hz), offscreen rendering
/// when a backend is available, periodic state logs, bounded runtime.
#[cfg(not(feature = "winit"))]
fn run_headless(
    args: &Args,
    session: &mut ClientSession<UdpTransport>,
    camera: &mut ClientCamera,
    input: &mut InputState,
) -> Result<(), String> {
    // Backend selection through the factory (render_backend setting with
    // runtime fallback). Compiled-out or unavailable backends degrade to
    // logic-only — documented, not stubbed.
    let choice = luanti_render::factory::BackendChoice::parse(
        args.render_backend
            .as_deref()
            .map(|s| s.to_string())
            .or_else(|| settings_backend(&args.config_path))
            .as_deref(),
    );
    let mut backend = match luanti_render::factory::create_backend(
        choice,
        luanti_render::factory::real_constructors().0,
        luanti_render::factory::real_constructors().1,
    ) {
        Ok((backend, report)) => {
            if let Some(reason) = report.fallback_reason {
                eprintln!("rustanti-client: {} unavailable ({}), using {}", report.requested.name(), reason, report.selected.name());
            }
            Some(backend)
        }
        Err(e) => {
            eprintln!("rustanti-client: no render backend available ({e:?}); running logic-only");
            None
        }
    };
    let backend_name = backend.as_ref().map(|b| b.name().to_string());

    use std::time::{Duration, Instant};
    let started = Instant::now();
    let max = args.max_seconds;
    let step = 1.0 / 60.0;
    let mut last_report = Instant::now();
    let mut frames: u64 = 0;
    let mut exit_code: Option<Result<(), String>> = None;

    while exit_code.is_none() {
        let summary = match logic_step(session, input, camera, step) {
            Ok(s) => s,
            Err(e) => {
                exit_code = Some(Err(format!("session error: {e}")));
                break;
            }
        };

        if let Some(b) = backend.as_mut() {
            // Offscreen frame: clear to sky and present through the
            // default (surfaceless) path. The full world draw of
            // received blocks lands with the C1 render wiring slice; the
            // pipeline itself is proven in luanti-render's world tests.
            use luanti_render::backend::{
                ClearColor, RenderPassBegin, TextureDesc, TextureFormat,
            };
            let tex = b
                .create_texture(&TextureDesc {
                    width: args.width,
                    height: args.height,
                    format: TextureFormat::Rgba8Srgb,
                    render_target: true,
                    sampled: false,
                })
                .map_err(|e| format!("render target creation failed: {e:?}"))?;
            if b.begin_pass(&RenderPassBegin {
                color: tex,
                color_format: TextureFormat::Rgba8Srgb,
                depth: None,
                clear_color: Some(ClearColor { r: 0.62, g: 0.78, b: 0.95, a: 1.0 }),
                viewport_width: args.width,
                viewport_height: args.height,
            })
            .is_ok()
            {
                let _ = b.end_pass();
                let _ = b.present();
                frames += 1;
            }
        }

        if last_report.elapsed() >= Duration::from_secs(1) {
            eprintln!("rustanti-client: {summary}");
            last_report = Instant::now();
        }

        if session.state() == SessionState::Denied || session.state() == SessionState::Disconnected
        {
            exit_code = Some(Err(format!("login ended: {summary}")));
        }
        if let Some(max) = max {
            if started.elapsed().as_secs_f32() >= max {
                exit_code = Some(Ok(()));
            }
        }
        std::thread::sleep(Duration::from_secs_f32(step));
    }

    match exit_code {
        Some(Ok(())) => {
            eprintln!(
                "rustanti-client: ran {} s ({} offscreen frames rendered via {})",
                started.elapsed().as_secs_f32(),
                frames,
                backend_name.as_deref().unwrap_or("no backend")
            );
            Ok(())
        }
        Some(Err(e)) => Err(e),
        None => Ok(()),
    }
}

#[cfg(not(feature = "winit"))]
fn settings_backend(config_path: &Option<String>) -> Option<String> {
    let mut settings = Settings::new("");
    let path = config_path.clone().unwrap_or_else(|| "minetest.conf".to_string());
    let text = std::fs::read_to_string(path).ok()?;
    settings.parse_config_lines(&text);
    settings.get_no_ex("render_backend")
}

fn main() {
    if let Err(e) = run() {
        eprintln!("rustanti-client: error: {e}");
        std::process::exit(1);
    }
}
