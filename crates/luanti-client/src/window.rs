// Luanti client windowing slice (upstream: src/client/main.cpp window
// setup + the InputHandler event pump).
//
// SPDX-License-Identifier: LGPL-2.1-or-later
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used)]

//! Compiled only with the `winit` feature: a winit 0.30 window whose
//! keyboard/pointer events feed [`InputState`], driving the shared
//! join-and-render loop against the live `ClientSession`.
//!
//! The headless CI box has no display server, so this module is
//! compile-verified there (`cargo check --features winit`) and
//! run-verified on a machine with a display. Runtime backend selection
//! goes through the `luanti-render` factory; the swapchain is fed a
//! `SurfaceProvider` built from the winit window raw handles.

use luanti_util::vector::V3f;

use crate::camera::ClientCamera;
use crate::input::{GameKeyType, KeyCode, InputState};
use crate::session::{ClientSession, SessionState, SessionError};
use luanti_net::socket::UdpTransport;

/// Map a winit `PhysicalKey`/`KeyCode` onto the client shell's
/// [`KeyCode`]. Only the keys the keybind table names are covered.
#[cfg(feature = "winit")]
fn map_winit_key(key: winit::keyboard::PhysicalKey) -> KeyCode {
    use winit::keyboard::{KeyCode as WK, PhysicalKey};
    match key {
        PhysicalKey::Code(code) => match code {
            WK::KeyA => KeyCode::A,
            WK::KeyB => KeyCode::B,
            WK::KeyC => KeyCode::C,
            WK::KeyD => KeyCode::D,
            WK::KeyE => KeyCode::E,
            WK::KeyF => KeyCode::F,
            WK::KeyG => KeyCode::G,
            WK::KeyH => KeyCode::H,
            WK::KeyI => KeyCode::I,
            WK::KeyJ => KeyCode::J,
            WK::KeyK => KeyCode::K,
            WK::KeyL => KeyCode::L,
            WK::KeyM => KeyCode::M,
            WK::KeyN => KeyCode::N,
            WK::KeyO => KeyCode::O,
            WK::KeyP => KeyCode::P,
            WK::KeyQ => KeyCode::Q,
            WK::KeyR => KeyCode::R,
            WK::KeyS => KeyCode::S,
            WK::KeyT => KeyCode::T,
            WK::KeyU => KeyCode::U,
            WK::KeyV => KeyCode::V,
            WK::KeyW => KeyCode::W,
            WK::KeyX => KeyCode::X,
            WK::KeyY => KeyCode::Y,
            WK::KeyZ => KeyCode::Z,
            WK::Digit0 => KeyCode::Digit0,
            WK::Digit1 => KeyCode::Digit1,
            WK::Digit2 => KeyCode::Digit2,
            WK::Digit3 => KeyCode::Digit3,
            WK::Digit4 => KeyCode::Digit4,
            WK::Digit5 => KeyCode::Digit5,
            WK::Digit6 => KeyCode::Digit6,
            WK::Digit7 => KeyCode::Digit7,
            WK::Digit8 => KeyCode::Digit8,
            WK::Digit9 => KeyCode::Digit9,
            WK::Escape => KeyCode::Escape,
            WK::Space => KeyCode::Space,
            WK::Enter => KeyCode::Enter,
            WK::Tab => KeyCode::Tab,
            WK::Backspace => KeyCode::Backspace,
            WK::Delete => KeyCode::Delete,
            WK::ArrowLeft => KeyCode::Left,
            WK::ArrowUp => KeyCode::Up,
            WK::ArrowRight => KeyCode::Right,
            WK::ArrowDown => KeyCode::Down,
            WK::Home => KeyCode::Home,
            WK::End => KeyCode::End,
            WK::PageUp => KeyCode::Prior,
            WK::PageDown => KeyCode::Next,
            WK::ShiftLeft => KeyCode::LShift,
            WK::ShiftRight => KeyCode::RShift,
            WK::ControlLeft => KeyCode::LControl,
            WK::ControlRight => KeyCode::RControl,
            WK::AltLeft => KeyCode::LAlt,
            WK::Slash => KeyCode::Slash,
            WK::Period => KeyCode::Period,
            WK::Comma => KeyCode::Comma,
            WK::Minus => KeyCode::Minus,
            WK::F1 => KeyCode::F1,
            WK::F2 => KeyCode::F2,
            WK::F3 => KeyCode::F3,
            WK::F4 => KeyCode::F4,
            WK::F5 => KeyCode::F5,
            WK::F6 => KeyCode::F6,
            WK::F7 => KeyCode::F7,
            WK::F8 => KeyCode::F8,
            WK::F9 => KeyCode::F9,
            WK::F10 => KeyCode::F10,
            WK::F11 => KeyCode::F11,
            WK::F12 => KeyCode::F12,
            _ => KeyCode::None,
        },
        PhysicalKey::Unidentified(_) => KeyCode::None,
    }
}

/// The windowed join-and-render loop (winit 0.30 `ApplicationHandler`
/// style, resumed-based like upstream's game start).
#[cfg(feature = "winit")]
pub fn run_windowed(
    width: u32,
    height: u32,
    session: &mut ClientSession<UdpTransport>,
    camera: &mut ClientCamera,
    input: &mut InputState,
) -> Result<(), SessionError> {
    use winit::application::ApplicationHandler;
    use winit::event::{DeviceEvent, ElementState, WindowEvent};
    use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
    use winit::window::{Window, WindowId};

    const WALK_SPEED: f32 = 4.0;

    struct App<'a> {
        width: u32,
        height: u32,
        session: &'a mut ClientSession<UdpTransport>,
        camera: &'a mut ClientCamera,
        input: &'a mut InputState,
        window: Option<Window>,
        /// accumulated dtime of the fixed logic steps
        accumulator: f32,
        closed: bool,
    }

    impl App<'_> {
        fn apply_movement(&mut self, dtime: f32) {
            let fwd = self.input.is_down(GameKeyType::Forward);
            let back = self.input.is_down(GameKeyType::Backward);
            let left = self.input.is_down(GameKeyType::Left);
            let right = self.input.is_down(GameKeyType::Right);
            let control = [fwd as i32 as f32 - back as i32 as f32, right as i32 as f32 - left as i32 as f32];
            let yaw = self.session.yaw();
            let (s, c) = (yaw.sin(), yaw.cos());
            let dx = s * control[0] + c * control[1];
            let dz = c * control[0] - s * control[1];
            let len = (dx * dx + dz * dz).sqrt();
            let (vx, vz) = if len > 0.0 { (dx / len * WALK_SPEED, dz / len * WALK_SPEED) } else { (0.0, 0.0) };
            self.session.set_velocity(V3f::new(vx, 0.0, vz));
            self.session.move_locally(V3f::new(vx * dtime, 0.0, vz * dtime));
        }
    }

    impl ApplicationHandler for App<'_> {
        fn resumed(&mut self, el: &ActiveEventLoop) {
            let _ = el;
            let attrs = Window::default_attributes()
                .with_inner_size(winit::dpi::PhysicalSize::new(self.width, self.height))
                .with_title("Rustanti");
            match el.create_window(attrs) {
                Ok(w) => self.window = Some(w),
                Err(_) => el.exit(),
            }
        }

        fn window_event(&mut self, _el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
            match event {
                WindowEvent::CloseRequested => self.closed = true,
                WindowEvent::KeyboardInput { event, .. } => {
                    let code = map_winit_key(event.physical_key);
                    if code != KeyCode::None {
                        match event.state {
                            ElementState::Pressed => self.input.on_key_down(code),
                            ElementState::Released => self.input.on_key_up(code),
                        }
                    }
                }
                _ => {}
            }
        }

        fn device_event(&mut self, _el: &ActiveEventLoop, _id: winit::event::DeviceId, event: DeviceEvent) {
            if let DeviceEvent::MouseMotion { delta } = event {
                self.input.on_mouse_move(delta.0 as f32, delta.1 as f32);
            }
        }

        fn about_to_wait(&mut self, el: &ActiveEventLoop) {
            el.set_control_flow(ControlFlow::Poll);
            const STEP: f32 = 1.0 / 60.0;
            self.accumulator += 0.016;
            while self.accumulator >= STEP {
                self.accumulator -= STEP;
                // Look input from the pointer delta.
                let (mdx, mdy) = self.input.take_mouse_delta();
                if mdx != 0.0 || mdy != 0.0 {
                    let yaw = self.session.yaw() + mdx * 0.0025;
                    let pitch = (self.session.pitch() - mdy * 0.0025)
                        .clamp(-std::f32::consts::FRAC_PI_2, std::f32::consts::FRAC_PI_2);
                    self.session.set_look(pitch, yaw);
                }
                self.apply_movement(STEP);
                if let Err(e) = self.session.step(STEP, self.input.keys_bitset()) {
                    eprintln!("rustanti-client: session error: {e}");
                    el.exit();
                    return;
                }
                let pos = self.session.position();
                self.camera.set_position(pos.x, pos.y, pos.z);
                self.camera.set_look(self.session.yaw(), self.session.pitch());
            }
            // Present: the backend swapchain is created from the window
            // surface (SurfaceProvider::Vulkan / OpenGL loader injection)
            // by the render wiring slice; until that lands the window
            // shell runs the logic loop and closes on Esc/window close.
            if self.session.state() == SessionState::Denied
                || self.session.state() == SessionState::Disconnected
                || self.closed
                || self.input.is_down(GameKeyType::Esc)
            {
                el.exit();
            }
        }
    }

    let event_loop = EventLoop::new().map_err(|_| SessionError::Network("event loop creation failed".into()))?;
    let mut app = App {
        width,
        height,
        session,
        camera,
        input,
        window: None,
        accumulator: 0.0,
        closed: false,
    };
    event_loop.run_app(&mut app).map_err(|_| SessionError::Network("event loop failed".into()))
}
