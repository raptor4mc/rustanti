// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors

//! Mirrors `Server::ShutdownState` from `src/server.h` / `src/server.cpp`
//! (`reset`, `trigger`, `tick`, `getShutdownTimerMessage`), ported 1:1 with
//! the same shutdown-announcement times. The upstream `Server*` argument of
//! `tick` becomes a [`ShutdownMessenger`] trait (the server sends the
//! periodic shutdown chat message to every connected player); tests install
//! a mock messenger, mirroring upstream `MockServer` in
//! `unittest/mock_server.h`.

use luanti_util::numeric::myround;
use luanti_util::string::duration_to_string;

/// Automated countdown announcements (upstream `shutdown_msg_times[]`).
const SHUTDOWN_MSG_TIMES: [f32; 16] =
	[1.0, 2.0, 3.0, 4.0, 5.0, 10.0, 20.0, 40.0, 60.0, 120.0, 180.0, 300.0, 600.0, 1200.0, 1800.0, 3600.0];

/// Chat sink used by `tick` for the periodic countdown messages (upstream:
/// `server->SendChatMessage(PEER_ID_INEXISTENT, periodicMsg)`).
pub trait ShutdownMessenger {
    /// Send a (wide-string-rendered) chat message to all players. The
    /// message arrives as the UTF-8 form, like upstream `wide_to_utf8`.
	fn send_chat_message(&mut self, message: &str);
}

/// Shutdown request bookkeeping (upstream `Server::ShutdownState`).
#[derive(Debug, Clone, Default)]
pub struct ShutdownState {
	pub is_requested: bool,
	pub should_reconnect: bool,
	pub message: String,
	timer: f32,
}

impl ShutdownState {
	pub fn new() -> Self {
		Self::default()
	}

	pub fn reset(&mut self) {
		self.timer = 0.0;
		self.message.clear();
		self.should_reconnect = false;
		self.is_requested = false;
	}

	pub fn trigger(&mut self, delay: f32, msg: &str, reconnect: bool) {
		self.timer = delay;
		self.message = msg.to_string();
		self.should_reconnect = reconnect;
	}

	pub fn tick(&mut self, dtime: f32, server: &mut dyn ShutdownMessenger) {
		if self.timer <= 0.0 {
			return;
		}

		// Timed shutdown: automated messages
		if self.timer < SHUTDOWN_MSG_TIMES[SHUTDOWN_MSG_TIMES.len() - 1] {
			for t in SHUTDOWN_MSG_TIMES {
				// If shutdown timer matches an automessage, shot it
				if self.timer > t && self.timer - dtime < t {
					let periodic_msg = self.get_shutdown_timer_message();
					server.send_chat_message(&periodic_msg);
					break;
				}
			}
		}

		self.timer -= dtime;
		if self.timer < 0.0 {
			self.timer = 0.0;
			self.is_requested = true;
		}
	}

	pub fn get_shutdown_timer_message(&self) -> String {
		format!(
			"*** Server shutting down in {}.",
			duration_to_string(myround(self.timer))
		)
	}

	pub fn is_timer_running(&self) -> bool {
		self.timer > 0.0
	}
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
	use super::*;

    /// Port of upstream `MockServer` usage in
    /// `unittest/test_server_shutdown_state.cpp`.
	struct MockServer {
		sent: Vec<String>,
	}

	impl MockServer {
		fn new() -> Self {
			Self { sent: Vec::new() }
		}
	}

	impl ShutdownMessenger for MockServer {
		fn send_chat_message(&mut self, message: &str) {
			self.sent.push(message.to_string());
		}
	}

	#[test]
	fn test_init() {
		let ss = ShutdownState::new();
		assert!(!ss.is_requested);
		assert!(!ss.should_reconnect);
		assert!(ss.message.is_empty());
		assert!(!ss.is_timer_running());
	}

	#[test]
	fn test_reset() {
		let mut ss = ShutdownState::new();
		ss.reset();
		assert!(!ss.is_requested);
		assert!(!ss.should_reconnect);
		assert!(ss.message.is_empty());
		assert!(!ss.is_timer_running());
	}

	#[test]
	fn test_trigger() {
		let mut ss = ShutdownState::new();
		ss.trigger(3.0, "testtrigger", true);
		assert!(!ss.is_requested);
		assert!(ss.should_reconnect);
		assert_eq!(ss.message, "testtrigger");
		assert_eq!(ss.get_shutdown_timer_message(), "*** Server shutting down in 3s.");
	}

	#[test]
	fn test_tick() {
		let mut server = MockServer::new();
		let mut ss = ShutdownState::new();
		ss.trigger(28.0, "testtrigger", true);
		ss.tick(0.0, &mut server);

		// Tick with no time should not change anything
		assert!(!ss.is_requested);
		assert!(ss.should_reconnect);
		assert_eq!(ss.message, "testtrigger");
		assert!(ss.is_timer_running());
		assert!(server.sent.is_empty());

		// Tick 2 seconds (timer crosses no automessage boundary)
		ss.tick(2.0, &mut server);
		assert!(!ss.is_requested);
		assert!(ss.should_reconnect);
		assert_eq!(ss.message, "testtrigger");
		assert!(server.sent.is_empty());

		// Tick remaining seconds + additional expire
		ss.tick(26.1, &mut server);
		assert!(ss.is_requested);
		assert!(ss.should_reconnect);
		assert_eq!(ss.message, "testtrigger");
		assert!(!ss.is_timer_running());
		// The 20s automessage fired on the way down.
		assert_eq!(server.sent, vec!["*** Server shutting down in 26s.".to_string()]);
	}

	#[test]
	fn test_reset_clears_everything() {
		let mut ss = ShutdownState::new();
		ss.trigger(10.0, "bye", true);
		ss.reset();
		assert!(!ss.is_requested);
		assert!(!ss.should_reconnect);
		assert!(ss.message.is_empty());
		assert!(!ss.is_timer_running());
	}

	#[test]
	fn test_tick_without_trigger_is_noop() {
		let mut server = MockServer::new();
		let mut ss = ShutdownState::new();
		ss.tick(100.0, &mut server);
		assert!(!ss.is_requested);
		assert!(server.sent.is_empty());
	}
}
