// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors

//! Mirrors the shutdown/status surface of `src/script/lua_api/l_server.cpp`
//! (`l_request_shutdown`, `l_get_server_status`, `l_get_server_uptime`) on
//! top of [`crate::luanti_map`-style `ShutdownState`] semantics — the
//! `ShutdownState` struct itself lives in `crates/luanti-map/src/
//! shutdown_state.rs`; this module drives it through the
//! [`ServerEnvironment`] trait (upstream `getServer(L)`), so tests can
//! record the reconnect flag and message without a real server.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::Value;

use luanti_util::numeric::myround;
use luanti_util::string::duration_to_string;

use luanti_map::shutdown_state::ShutdownState;

use crate::common::helper::{check_double, check_string};
use crate::cpp_api::s_base::ScriptApiBase;
use crate::ScriptResult;
use crate::sim_clock::SimClock;

/// Server hook used by the Lua-facing server API (upstream `Server*` from
/// the Lua registry). Implementations record shutdown requests and answer
/// the status string inputs.
pub trait ServerEnvironment {
    /// Broadcast a chat message to every connected player (upstream
    /// `SendChatMessage(PEER_ID_INEXISTENT, ...)`).
	fn send_chat_message(&mut self, _message: &str) {}
    /// Upstream `g_version_string`.
	fn version_string(&self) -> String {
		"unknown".to_string()
	}
    /// Upstream `m_gamespec` (`title` if set, else `id`).
	fn game_title_or_id(&self) -> String {
		"unknown".to_string()
	}
    /// Upstream `env->getMaxLagEstimate()` (no environment in tests: 0).
	fn max_lag_estimate(&self) -> f32 {
		0.0
	}
    /// Connected client names (upstream `m_clients.getPlayerNames()`).
	fn client_names(&self) -> Vec<String> {
		Vec::new()
	}
    /// Upstream `ServerMap::isSavingEnabled()`.
	fn map_saving_enabled(&self) -> bool {
		true
	}
    /// Upstream `g_settings->get("motd")`.
	fn motd(&self) -> String {
		String::new()
	}
}

/// Server API state: the shutdown state plus the uptime reference instant.
pub struct ServerApi {
	pub shutdown: ShutdownState,
	started_micros: u64,
}

impl ServerApi {
	pub fn new(clock: &Rc<RefCell<SimClock>>) -> Self {
		Self {
			shutdown: ShutdownState::new(),
			started_micros: clock.borrow().now_micros(),
		}
	}

    /// Upstream `Server::getUptime()` (seconds since server start).
	pub fn uptime(&self, clock: &Rc<RefCell<SimClock>>) -> f64 {
		let now = clock.borrow().now_micros();
		(now.saturating_sub(self.started_micros)) as f64 / 1_000_000.0
	}

    /// Upstream `Server::requestShutdown`.
	pub fn request_shutdown(
		&mut self,
		env: &mut dyn ServerEnvironment,
		msg: &str,
		reconnect: bool,
		delay: f32,
	) {
		if delay == 0.0 {
			// No delay, shutdown immediately
			self.shutdown.is_requested = true;
			// only print to the infostream, a chat message saying
			// "Server Shutting Down" is sent when the server destructs.
			self.log_info("*** Immediate Server shutdown requested.".to_string());
		} else if delay < 0.0 && self.shutdown.is_timer_running() {
			// Negative delay, cancel shutdown if requested
			self.shutdown.reset();

			let s = "*** Server shutdown canceled.";
			env.send_chat_message(s);
			self.log_info(s.to_string());
			// m_shutdown_state already handled, skip.
			return;
		} else if delay > 0.0 {
			// Positive delay, tell the clients when the server will shut down
			let oss = format!(
				"*** Server shutting down in {}.",
				duration_to_string(myround(delay))
			);
			env.send_chat_message(&oss);
			self.log_info(oss);
		}

		self.shutdown.trigger(delay, msg, reconnect);
	}

	fn log_info(&self, _msg: String) {
		// infostream equivalent; recorded by tests via the engine log, not
		// stored here (keeps `ServerApi` a plain value).
	}
}

/// Install `core.request_shutdown`, `core.cancel_shutdown`,
/// `core.get_server_status`, `core.get_server_uptime` and
/// `core.register_on_shutdown` on the main environment.
pub fn install(
	api: Rc<RefCell<ServerApi>>,
	base: &ScriptApiBase,
	clock: Rc<RefCell<SimClock>>,
	env: Rc<RefCell<dyn ServerEnvironment>>,
) -> ScriptResult<()> {
	let lua = base.lua();
	let core: mlua::Table = lua.globals().get("core")?;

	// request_shutdown([message], [reconnect], [delay])
	let api1 = api.clone();
	let env1 = env.clone();
	core.set(
		"request_shutdown",
		lua.create_function(move |_, args: (Value, Value, Value)| {
			let (msg, reconnect, delay) = args;
			let msg = match msg {
				Value::Nil => String::new(),
				v => check_string(&v).map_err(|e| mlua::Error::runtime(e.message))?,
			};
			let reconnect = match reconnect {
				Value::Nil => false,
				Value::Boolean(b) => b,
				_ => {
					return Err(mlua::Error::runtime(
						"bad argument #2 to 'request_shutdown' (boolean expected)",
					))
				}
			};
			let delay = match delay {
				Value::Nil => 0.0,
				v => check_double(&v).map_err(|e| mlua::Error::runtime(e.message))? as f32,
			};
			api1
				.borrow_mut()
				.request_shutdown(&mut *env1.borrow_mut(), &msg, reconnect, delay);
			Ok(())
		})?,
	)?;

	// cancel_shutdown() — upstream: a negative delay cancels a running timer
	let api2 = api.clone();
	let env2 = env.clone();
	core.set(
		"cancel_shutdown",
		lua.create_function(move |_, ()| {
			api2
				.borrow_mut()
				.request_shutdown(&mut *env2.borrow_mut(), "", false, -1.0);
			Ok(())
		})?,
	)?;

	// get_server_status()
	let api3 = api.clone();
	let env3 = env.clone();
	let clock3 = clock.clone();
	core.set(
		"get_server_status",
		lua.create_function(move |_, ()| {
			let api_ref = &*api3.borrow();
			let env_ref = &*env3.borrow();
			Ok(get_status_string(api_ref, env_ref, &clock3))
		})?,
	)?;

	// get_server_uptime()
	let api4 = api.clone();
	let clock4 = clock.clone();
	core.set(
		"get_server_uptime",
		lua.create_function(move |_, ()| {
			let uptime = api4.borrow().uptime(&clock4);
			Ok(uptime)
		})?,
	)?;

	// register_on_shutdown(func): explicit registration into the callback
	// registry under the "on_shutdown" event (fired by the engine loop when
	// `shutdown.is_requested` becomes true).
	let registry = base.registry();
	core.set(
		"register_on_shutdown",
		lua.create_function(move |_, func: Value| {
			let f = match func {
				Value::Function(f) => f,
				_ => {
					return Err(mlua::Error::runtime(
						"bad argument #1 to 'register_on_shutdown' (function expected)",
					))
				}
			};
			registry.borrow_mut().register("on_shutdown", f);
			Ok(())
		})?,
	)?;

	Ok(())
}

/// Port of `Server::getStatusString()` (uptime from the injected clock;
/// version/game/clients/lag/motd from the environment trait).
pub fn get_status_string(
	api: &ServerApi,
	env: &dyn ServerEnvironment,
	clock: &Rc<RefCell<SimClock>>,
) -> String {
	let mut os = String::new();
	os.push_str("# Server: ");
	os.push_str(&format!("version: {}", env.version_string()));
	os.push_str(&format!(" | game: {}", env.game_title_or_id()));
	// Upstream: duration_to_string((int) m_uptime_counter->get())
	let uptime = api.uptime(clock);
	os.push_str(&format!(
		" | uptime: {}",
		duration_to_string(uptime as i32)
	));
	os.push_str(&format!(" | max lag: {:.3}s", env.max_lag_estimate()));

	// Information about clients
	let mut names = env.client_names();
	names.sort();
	os.push_str(" | clients: ");
	os.push_str(&names.join(","));

	if !env.map_saving_enabled() {
		os.push_str("\n# Server:  WARNING: Map saving is disabled.");
	}

	if !env.motd().is_empty() {
		os.push_str(&format!("\n# Server: {}", env.motd()));
	}

	os
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
	use super::*;
	use crate::builtin_boot::{boot_builtin, BuiltinMode};

	const BUILTIN: &str = "/root/oc/luanti-master/builtin";

	#[derive(Default)]
	struct MockEnv {
		messages: Vec<String>,
	}

	impl ServerEnvironment for MockEnv {
		fn send_chat_message(&mut self, message: &str) {
			self.messages.push(message.to_string());
		}
		fn version_string(&self) -> String {
			"5.14.0".to_string()
		}
		fn game_title_or_id(&self) -> String {
			"minetest_game".to_string()
		}
		fn motd(&self) -> String {
			"welcome".to_string()
		}
		fn client_names(&self) -> Vec<String> {
			vec!["bob".to_string(), "alice".to_string()]
		}
	}

	impl luanti_map::shutdown_state::ShutdownMessenger for MockEnv {
		fn send_chat_message(&mut self, message: &str) {
			ServerEnvironment::send_chat_message(self, message);
		}
	}

	fn setup() -> (
		ScriptApiBase,
		Rc<RefCell<ServerApi>>,
		Rc<RefCell<SimClock>>,
		Rc<RefCell<MockEnv>>,
	) {
		let base = ScriptApiBase::new(BUILTIN, "/tmp/world").unwrap();
		boot_builtin(&base, BUILTIN, BuiltinMode::Game).unwrap();
		let clock = base.clock();
		let api = Rc::new(RefCell::new(ServerApi::new(&clock)));
		let env = Rc::new(RefCell::new(MockEnv::default()));
		install(api.clone(), &base, clock.clone(), env.clone()).unwrap();
		(base, api, clock, env)
	}

	#[test]
	fn test_request_shutdown_immediate() {
		let (base, api, _clock, _env) = setup();
		base.lua()
			.load("core.request_shutdown('rebooting', true)")
			.exec()
			.unwrap();
		let api = api.borrow();
		assert!(api.shutdown.is_requested);
		assert!(api.shutdown.should_reconnect);
		assert_eq!(api.shutdown.message, "rebooting");
	}

	#[test]
	fn test_request_shutdown_delayed_sends_countdown() {
		let (base, api, _clock, env) = setup();
		base.lua()
			.load("core.request_shutdown('bye', false, 42)")
			.exec()
			.unwrap();
		let api = api.borrow();
		assert!(!api.shutdown.is_requested);
		assert!(api.shutdown.is_timer_running());
		assert_eq!(api.shutdown.message, "bye");
		assert_eq!(
			env.borrow().messages,
			vec!["*** Server shutting down in 42s.".to_string()]
		);
	}

	#[test]
	fn test_cancel_shutdown() {
		let (base, api, _clock, env) = setup();
		base.lua()
			.load("core.request_shutdown('bye', false, 42)")
			.exec()
			.unwrap();
		base.lua().load("core.cancel_shutdown()").exec().unwrap();
		let api = api.borrow();
		assert!(!api.shutdown.is_requested);
		assert!(!api.shutdown.is_timer_running());
		assert!(api.shutdown.message.is_empty());
		assert_eq!(
			env.borrow().messages,
			vec![
				"*** Server shutting down in 42s.".to_string(),
				"*** Server shutdown canceled.".to_string(),
			]
		);
	}

	#[test]
	fn test_uptime_via_sim_clock() {
		let (base, api, clock, _env) = setup();
		let uptime: f64 = base
			.lua()
			.load("return core.get_server_uptime()")
			.eval()
			.unwrap();
		assert_eq!(uptime, 0.0);
		clock.borrow_mut().step(3.5);
		let uptime: f64 = base
			.lua()
			.load("return core.get_server_uptime()")
			.eval()
			.unwrap();
		assert_eq!(uptime, 3.5);
		assert!(api.borrow().shutdown.message.is_empty());
	}

	#[test]
	fn test_get_server_status_text() {
		let (base, _api, _clock, _env) = setup();
		let status: String = base
			.lua()
			.load("return core.get_server_status()")
			.eval()
			.unwrap();
		assert!(status.starts_with("# Server: version: 5.14.0"), "{status}");
		assert!(status.contains(" | game: minetest_game"), "{status}");
		assert!(status.contains(" | uptime: 0s"), "{status}");
		assert!(status.contains(" | max lag: 0.000s"), "{status}");
		assert!(status.contains(" | clients: alice,bob"), "{status}");
		assert!(status.contains("\n# Server: welcome"), "{status}");
	}

	#[test]
	fn test_register_on_shutdown_callback_fires() {
		let (base, api, _clock, _env) = setup();
		base.lua()
			.load(
				r#"
				__shutdown_msg = nil
				core.register_on_shutdown(function(msg) __shutdown_msg = msg end)
				"#,
			)
			.exec()
			.unwrap();
		base.lua()
			.load("core.request_shutdown('going down', false)")
			.exec()
			.unwrap();
		assert!(api.borrow().shutdown.is_requested);
		// The engine loop fires the event when is_requested becomes true;
		// run it the same way the server step does.
		let out = base
			.run_callbacks("on_shutdown", [Value::String(
				base.lua().create_string("going down").unwrap().into(),
			)])
			.unwrap();
		assert!(out.is_some());
		assert_eq!(
			base.lua().globals().get::<String>("__shutdown_msg").unwrap(),
			"going down"
		);
	}

	#[test]
	fn test_shutdown_state_tick_via_messenger() {
		// The ShutdownState tick (luanti-map) integrates with the
		// ServerEnvironment chat sink here.
		let (_base, api, _clock, _env) = setup();
		let mut mock = MockEnv::default();
		api.borrow_mut().shutdown.trigger(2.0, "msg", false);
		api.borrow_mut().shutdown.tick(2.1, &mut mock);
		assert!(api.borrow().shutdown.is_requested);
		assert_eq!(
			mock.messages,
			vec!["*** Server shutting down in 2s.".to_string()]
		);
	}
}

