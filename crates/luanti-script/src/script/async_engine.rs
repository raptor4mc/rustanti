// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2026 luanti-rs contributors

//! Mirrors `src/script/cpp_api/s_async.{h,cpp}` + `l_async.cpp` +
//! `builtin/async/game.lua`: the asynchronous job engine.
//!
//! Upstream runs N worker *threads*; this port is the required
//! single-threaded deterministic equivalent: one [`AsyncWorker`] (its own
//! Lua state booted with `INIT = "async_game"` from the real builtin tree)
//! executes queued jobs synchronously inside [`AsyncEngine::step`]. Job
//! functions travel as `string.dump` bytecode, arguments and results as
//! [`PackedValue`]s, exactly like upstream `LuaJobInfo`.
//!
//! * `run_job` mirrors `AsyncWorkerThread::run`: the chunk is loaded with
//!   name `"=(async)"`, `core.job_processor(func, params)` is called, the
//!   single return value is packed; on any error the raw message is
//!   reported and **no** result is queued.
//! * `step` mirrors `AsyncEngine::step`: deliver results via
//!   `core.async_event_handler(id, retval)` in the *main* environment,
//!   then the autoscale and stuck-warning timers over the injected
//!   [`SimClock`] (`AUTOSCALE_DELAY_MS = 1000`, `STUCK_DELAY_MS = 11500`).
//! * `getThreadingCapacity()` is 1 (one worker; `autoscale_max_workers = 0`
//!   disables scaling, as in a machine that reports too few cores).
//!
//! Omissions (documented, not stubs): mod-security path sandboxing inside
//! the worker (no filesystem security layer exists in this crate yet) and
//! real threads (`autoscale_max_workers` > 1 only grows the virtual worker
//! count used by `getThreadingCapacity`, it never runs jobs in parallel).

use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use mlua::{Function, Value};

use crate::common::c_internal::{lua_error_description, script_error_from_lua};
use crate::common::c_packer::PackedValue;
use crate::cpp_api::s_base::ScriptApiBase;
use crate::ScriptResult;
use crate::sim_clock::SimClock;

/// If a job is waiting for this duration, an additional thread would be
/// spawned upstream (upstream `AUTOSCALE_DELAY_MS`).
pub const AUTOSCALE_DELAY_MS: u64 = 1000;
/// If jobs are waiting for this duration, a warning is printed
/// (upstream `STUCK_DELAY_MS`).
pub const STUCK_DELAY_MS: u64 = 11500;

/// Data required to queue a job (upstream `LuaJobInfo`).
#[derive(Debug, Clone, Default)]
pub struct LuaJobInfo {
    /// Function to be called in the async environment (from `string.dump`).
	pub function: Vec<u8>,
    /// Parameter to be passed to the function.
	pub params_ext: Option<PackedValue>,
    /// Result of the function call.
	pub result_ext: Option<PackedValue>,
    /// Name of the mod who invoked this call.
	pub mod_origin: String,
    /// JobID used to identify a job and match it to a callback.
	pub id: u32,
}

/// One deterministic worker state (upstream `AsyncWorkerThread`).
pub struct AsyncWorker {
	base: ScriptApiBase,
}

impl AsyncWorker {
    /// Create a worker: fresh Lua state booted with `INIT = "async_game"`,
    /// then the mod init files (upstream `m_async_init_files` collected via
    /// `core.register_async_dofile`) are loaded, mirroring
    /// `ServerScripting::onAsyncEnvSetup`.
	pub fn new(builtin_dir: &Path, async_init_files: &[(String, String)]) -> ScriptResult<Self> {
		let base = ScriptApiBase::new(builtin_dir, "")?;
		prepare_environment(&base, builtin_dir)?;
		for (modname, path) in async_init_files {
			let source = std::fs::read(path).map_err(|e| {
				crate::ScriptError::new(format!(
					"Failed to load mod script inside async environment: cannot open {}: {}",
					path, e
				))
			})?;
			base.set_origin_direct(modname);
			base.lua()
				.load(source)
				.set_name(format!("@{path}"))
				.exec()
				.map_err(|e| crate::ScriptError::new(lua_error_description(&e)))?;
		}
		Ok(Self { base })
	}

    /// Execute one job (upstream `AsyncWorkerThread::run` main loop body).
    /// On success the packed return value is stored in `job.result_ext`;
    /// on failure the raw error message is returned and **no** result is
    /// queued.
	pub fn run_job(&mut self, job: &mut LuaJobInfo) -> Result<(), String> {
		let lua = self.base.lua();
		let core: mlua::Table = lua
			.globals()
			.get("core")
			.map_err(|e| lua_error_description(&e))?;
		let processor: Function = core
			.get("job_processor")
			.map_err(|e| lua_error_description(&e))?;

		// Upstream: luaL_loadbuffer(..., "=(async)"); on failure it logs
		// "ASYNC WORKER: Unable to deserialize function" and pushes nil,
		// making job_processor error out. The raw message is reported and
		// no result is queued.
		let func = match lua.load(job.function.clone()).set_name("=(async)").into_function() {
			Ok(f) => Value::Function(f),
			Err(_) => {
				self.base.set_origin_direct(&job.mod_origin);
				return Err("ASYNC WORKER: Unable to deserialize function".to_string());
			}
		};

		let params = match job.params_ext.take() {
			Some(p) => p.unpack(lua).map_err(|e| e.message)?,
			None => Value::Nil,
		};
		self.base.set_origin_direct(&job.mod_origin);
		match processor.call::<Value>((func, params)) {
			Ok(retval) => {
				let packed = PackedValue::pack(lua, retval).map_err(|e| e.message)?;
				job.result_ext = Some(packed);
				Ok(())
			}
			Err(e) => Err(lua_error_description(&e)),
		}
	}
}

/// Upstream `AsyncEngine::prepareEnvironment`: `INIT` global, transferred
/// globals placeholder (empty item registries — items are out of scope this
/// wave) and the real `builtin/init.lua` boot, which runs
/// `builtin/async/game.lua` defining `core.job_processor`.
fn prepare_environment(base: &ScriptApiBase, builtin_dir: &Path) -> ScriptResult<()> {
	let lua = base.lua();
	lua.globals().set("INIT", "async_game")?;
	lua.globals().set("DIR_DELIM", "/")?;
	let core: mlua::Table = lua.globals().get("core")?;
	// Upstream unpacks the serialized globals transferred from the main
	// environment. This crate has no live item managers to transfer yet, so
	// provide the empty skeleton `builtin/async/game.lua` reassembles.
	let transferred = lua.create_table()?;
	for key in [
		"registered_items",
		"registered_aliases",
		"nodedef_default",
		"craftitemdef_default",
		"tooldef_default",
		"noneitemdef_default",
	] {
		transferred.set(key, lua.create_table()?)?;
	}
	core.set("transferred_globals", transferred)?;

	let init_path = builtin_dir.join("init.lua");
	let source = std::fs::read_to_string(&init_path).map_err(|e| {
		crate::ScriptError::new(format!(
			"Failed to load builtin init.lua at {}: {}",
			init_path.display(),
			e
		))
	})?;
	lua.globals().set(
		"__luanti_boot_chunk",
		lua.load(source)
			.set_name("@builtin/init.lua")
			.into_function()?,
	)?;
	lua.load(
		r#"
		local chunk = __luanti_boot_chunk
		__luanti_boot_chunk = nil
		local ok, err = xpcall(chunk, debug.traceback)
		if not ok then error(err, 0) end
		"#,
	)
	.set_name("=async_boot")
	.exec()
	.map_err(|e| {
		crate::ScriptError::new(format!(
			"Execution of async base environment failed: {}",
			lua_error_description(&e)
		))
	})?;

	// Sanity: the async environment must define the job processor.
	let defined: bool = core.get::<Option<Function>>("job_processor")?.is_some();
	if !defined {
		return Err(crate::ScriptError::new(
			"async environment incomplete: core.job_processor was not defined",
		));
	}
	Ok(())
}

/// Asynchronous job management (upstream `AsyncEngine`), single-threaded
/// and driven by the injected [`SimClock`].
pub struct AsyncEngine {
    /// Raw async error reports (upstream `reportAsyncError` messages).
	pub errors: Vec<String>,
    /// Stuck-warning lines (upstream `warningstream`).
	pub warnings: Vec<String>,
    /// Info lines (upstream `infostream`).
	pub log: Vec<String>,

	builtin_dir: PathBuf,
	job_queue: VecDeque<LuaJobInfo>,
	result_queue: VecDeque<LuaJobInfo>,
	job_id_counter: u32,
	worker: Option<AsyncWorker>,
    /// When `false` the worker never runs (used to simulate a saturated
    /// worker for the stuck-warning/autoscale tests).
	pub worker_enabled: bool,
	worker_threads: u32,
	autoscale_max_workers: u32,
	autoscale_timer_ms: u64,
	autoscale_seen_jobs: HashSet<u32>,
	stuck_timer_ms: u64,
	stuck_seen_jobs: HashSet<u32>,
    /// (modname, path) pairs recorded via `core.register_async_dofile`
    /// (upstream `Server::m_async_init_files`), loaded into the worker at
    /// worker creation.
	pub async_init_files: Vec<(String, String)>,
}

impl AsyncEngine {
	pub fn new(builtin_dir: impl Into<PathBuf>) -> Self {
		Self {
			errors: Vec::new(),
			warnings: Vec::new(),
			log: Vec::new(),
			builtin_dir: builtin_dir.into(),
			job_queue: VecDeque::new(),
			result_queue: VecDeque::new(),
			job_id_counter: 0,
			worker: None,
			worker_enabled: true,
			// One worker exists from initialization on (upstream
			// `initialize()` starts the first worker thread immediately);
			// its Lua state is created lazily on the first `step`.
			worker_threads: 1,
			autoscale_max_workers: 0,
			autoscale_timer_ms: 0,
			autoscale_seen_jobs: HashSet::new(),
			stuck_timer_ms: 0,
			stuck_seen_jobs: HashSet::new(),
			async_init_files: Vec::new(),
		}
	}

    /// Queue an async job (upstream `AsyncEngine::queueAsyncJob`).
	pub fn queue_async_job(&mut self, function: Vec<u8>, params: PackedValue, mod_origin: &str) -> u32 {
		assert!(!function.is_empty(), "empty async job function");
		let id = self.job_id_counter;
		self.job_id_counter += 1;
		self.job_queue.push_back(LuaJobInfo {
			function,
			params_ext: Some(params),
			result_ext: None,
			mod_origin: mod_origin.to_string(),
			id,
		});
		id
	}

    /// Try to cancel an async job (upstream `cancelAsyncJob`).
	pub fn cancel_async_job(&mut self, id: u32) -> bool {
		let before = self.job_queue.len();
		self.job_queue.retain(|job| job.id != id);
		self.job_queue.len() != before
	}

    /// Upstream `getThreadingCapacity()`: `MYMAX(workerThreads.size(),
    /// autoscaleMaxWorkers)`. With the default configuration this is 1.
	pub fn get_threading_capacity(&self) -> u32 {
		self.worker_threads.max(self.autoscale_max_workers)
	}

	fn ensure_worker(&mut self) -> Result<(), ()> {
		if self.worker.is_some() || !self.worker_enabled {
			return Ok(());
		}
		match AsyncWorker::new(&self.builtin_dir, &self.async_init_files) {
			Ok(w) => {
				self.worker = Some(w);
				Ok(())
			}
			Err(e) => {
				// Upstream: "Execution of async base environment failed"
				self.errors.push(e.message);
				Err(())
			}
		}
	}

    /// Engine step (upstream `AsyncEngine::step`): run queued jobs in the
    /// worker, deliver finished results in the *main* environment, then run
    /// the autoscale and stuck-warning timers over the injected clock.
	pub fn step(&mut self, main: &ScriptApiBase, clock: &Rc<RefCell<SimClock>>) -> ScriptResult<()> {
		if !self.job_queue.is_empty() {
			let _ = self.ensure_worker();
			while let Some(mut job) = self.job_queue.pop_front() {
				match self.worker.as_mut() {
					Some(worker) => match worker.run_job(&mut job) {
						Ok(()) => self.result_queue.push_back(job),
						Err(msg) => self.errors.push(msg),
					},
					None => {
						// No worker available: put the job back untouched
						// (upstream: job stays queued until a thread frees
						// up). Timers below then see it as waiting.
						self.job_queue.push_front(job);
						break;
					}
				}
			}
		}
		self.step_job_results(main)?;
		self.step_autoscale(clock);
		self.step_stuck_warning(clock);
		Ok(())
	}

    /// Process finished job callbacks (upstream `stepJobResults`): call
    /// `core.async_event_handler(id, retval)` with the job's mod origin
    /// set. Errors are formatted like upstream `script_error(L, result,
    /// origin, "<async>")`.
	fn step_job_results(&mut self, main: &ScriptApiBase) -> ScriptResult<()> {
		if self.result_queue.is_empty() {
			return Ok(());
		}
		let lua = main.lua();
		let core: mlua::Table = lua.globals().get("core")?;
		let handler: Function = core
			.get("async_event_handler")
			.map_err(|e| crate::ScriptError::new(lua_error_description(&e)))?;
		for job in self.result_queue.drain(..) {
			let retval = match &job.result_ext {
				Some(p) => p.unpack(lua)?,
				None => Value::Nil,
			};
			main.set_origin_direct(&job.mod_origin);
			if let Err(e) = handler.call::<()>((job.id, retval)) {
				let last_run_mod = main.get_current_modname();
				let msg = script_error_from_lua(&e, &last_run_mod, "<async>");
				return Err(crate::ScriptError::new(msg));
			}
		}
		Ok(())
	}

    /// Handle automatic scaling of worker threads (upstream
    /// `stepAutoscale`) over the injected clock.
	fn step_autoscale(&mut self, clock: &Rc<RefCell<SimClock>>) {
		if self.worker_threads >= self.autoscale_max_workers {
			return;
		}
		let now = clock.borrow().now_micros() / 1000;

		// 2) If the timer elapsed, check again
		if self.autoscale_timer_ms != 0 && now >= self.autoscale_timer_ms {
			self.autoscale_timer_ms = 0;
			// Determine overlap with previous snapshot
			let n = self.compare_jobs(&self.autoscale_seen_jobs);
			self.log.push(format!(
				"AsyncEngine: {n} jobs were still waiting after {AUTOSCALE_DELAY_MS}ms, adding more threads."
			));
			// Start this many new threads (virtual: single-threaded port)
			while self.worker_threads < self.autoscale_max_workers && n > 0 {
				self.worker_threads += 1;
			}
			return;
		}

		// 1) Check queue contents
		if self.autoscale_timer_ms == 0 && !self.job_queue.is_empty() {
			self.autoscale_seen_jobs.clear();
			let seen = &mut self.autoscale_seen_jobs;
			for job in &self.job_queue {
				seen.insert(job.id);
			}
			self.autoscale_timer_ms = now + AUTOSCALE_DELAY_MS;
		}
	}

    /// Print warning message if too many jobs are stuck (upstream
    /// `stepStuckWarning`) over the injected clock.
	fn step_stuck_warning(&mut self, clock: &Rc<RefCell<SimClock>>) {
		let now = clock.borrow().now_micros() / 1000;

		// 2) If the timer elapsed, check again
		if self.stuck_timer_ms != 0 && now >= self.stuck_timer_ms {
			self.stuck_timer_ms = 0;
			let n = self.compare_jobs(&self.stuck_seen_jobs);
			if n > 0 {
				self.warnings.push(format!(
					"AsyncEngine: {n} jobs seem to be stuck in queue ({} workers active)",
					self.worker_threads
				));
			}
			// fallthrough
		}

		// 1) Check queue contents
		if self.stuck_timer_ms == 0 && !self.job_queue.is_empty() {
			self.stuck_seen_jobs.clear();
			let seen = &mut self.stuck_seen_jobs;
			for job in &self.job_queue {
				seen.insert(job.id);
			}
			self.stuck_timer_ms = now + STUCK_DELAY_MS;
		}
	}

	#[allow(dead_code)]
	fn compare_jobs(&self, from: &HashSet<u32>) -> usize {
		self.job_queue.iter().filter(|job| from.contains(&job.id)).count()
	}
}

/// Install the `ModApiAsync` surface (`l_async.cpp`) plus
/// `core.register_async_dofile` (`l_server.cpp`) on the main environment's
/// `core` table, all backed by the shared [`AsyncEngine`].
pub fn install(engine: Rc<RefCell<AsyncEngine>>, base: &ScriptApiBase) -> ScriptResult<()> {
	let lua = base.lua();
	let core: mlua::Table = lua.globals().get("core")?;

	// do_async_callback(func, params, mod_origin)
	let eng = engine.clone();
	core.set(
		"do_async_callback",
		lua.create_function(move |lua, args: (Value, Value, Value)| {
			let (func, params, origin) = args;
			let func = match func {
				Value::Function(f) => f,
				_ => {
					return Err(mlua::Error::runtime(
						"bad argument #1 to 'do_async_callback' (function expected)",
					))
				}
			};
			let params_value = match params {
				Value::Table(_) => params,
				_ => {
					return Err(mlua::Error::runtime(
						"bad argument #2 to 'do_async_callback' (table expected)",
					))
				}
			};
			let origin = crate::common::helper::check_string(&origin).map_err(|e| {
				mlua::Error::runtime(format!(
					"bad argument #3 to 'do_async_callback' (string expected): {}",
					e.message
				))
			})?;
			let serialized = func.dump(false);
			let packed = PackedValue::pack(lua, params_value)?;
			let id = eng.borrow_mut().queue_async_job(serialized, packed, &origin);
			Ok(id)
		})?,
	)?;

	// cancel_async_callback(id)
	let eng = engine.clone();
	core.set(
		"cancel_async_callback",
		lua.create_function(move |_, id: Value| {
			let id = crate::common::helper::check_integer(&id).map_err(|_| {
				mlua::Error::runtime("bad argument #1 to 'cancel_async_callback' (number expected)")
			})?;
			if id < 0 {
				return Err(mlua::Error::runtime(
					"bad argument #1 to 'cancel_async_callback' (number expected)",
				));
			}
			Ok(eng.borrow_mut().cancel_async_job(id as u32))
		})?,
	)?;

	// get_async_threading_capacity()
	let eng = engine.clone();
	core.set(
		"get_async_threading_capacity",
		lua.create_function(move |_, ()| Ok(eng.borrow().get_threading_capacity() as i64))?,
	)?;

	// register_async_dofile(path) — records the file for loading into the
	// async worker when it is created (upstream l_register_async_dofile;
	// the CHECK_SECURE_PATH sandbox does not exist in this crate yet).
	let eng = engine.clone();
	let get_modname: Function = core.get("get_current_modname")?;
	core.set(
		"register_async_dofile",
		lua.create_function(move |_, path: Value| {
			let path = crate::common::helper::check_string(&path).map_err(|_| {
				mlua::Error::runtime("bad argument #1 to 'register_async_dofile' (string expected)")
			})?;
			let modname: String = get_modname
				.call::<String>(())
				.map_err(mlua::Error::external)?;
			if modname.is_empty() || modname == "??" {
				return Err(mlua::Error::runtime("cannot determine mod name"));
			}
			eng.borrow_mut().async_init_files.push((modname, path));
			Ok(true)
		})?,
	)?;

	Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
	use super::*;
	use crate::builtin_boot::{boot_builtin, BuiltinMode};
	use crate::sim_clock::SimClock;
	use std::rc::Rc;

	const BUILTIN: &str = "/root/oc/luanti-master/builtin";

    /// Boot the game builtin and install the async engine surface.
	fn setup() -> (
		ScriptApiBase,
		Rc<RefCell<AsyncEngine>>,
		Rc<RefCell<SimClock>>,
	) {
		let base = ScriptApiBase::new(BUILTIN, "/tmp/world").unwrap();
		boot_builtin(&base, BUILTIN, BuiltinMode::Game).unwrap();
		let clock = base.clock();
		let engine = Rc::new(RefCell::new(AsyncEngine::new(BUILTIN)));
		install(engine.clone(), &base).unwrap();
		(base, engine, clock)
	}

	#[test]
	fn test_queue_job_and_callback_with_values() {
		let (base, engine, clock) = setup();
		// dofile-style job: function dumped from the main env, multi-return
		// and a nested table travel through PackedValue.
		base.lua()
			.load(
				r#"
				__test_result = nil
				core.handle_async(
					function(a, b) return a + b, {nested = {x = a * b}} end,
					function(sum, t) __test_result = {sum = sum, x = t.nested.x} end,
					2, 3)
				"#,
			)
			.exec()
			.unwrap();
		engine.borrow_mut().step(&base, &clock).unwrap();
		assert!(engine.borrow().errors.is_empty(), "errors: {:?}", engine.borrow().errors);
		let result: mlua::Table = base.lua().globals().get("__test_result").unwrap();
		assert_eq!(result.get::<i64>("sum").unwrap(), 5);
		assert_eq!(result.get::<i64>("x").unwrap(), 6);
	}

	#[test]
	fn test_id_routing() {
		let (base, engine, clock) = setup();
		base.lua()
			.load(
				r#"
				__route_a, __route_b = nil, nil
				core.handle_async(function() return "a" end, function(v) __route_a = v end)
				core.handle_async(function() return "b" end, function(v) __route_b = v end)
				"#,
			)
			.exec()
			.unwrap();
		engine.borrow_mut().step(&base, &clock).unwrap();
		let g = base.lua().globals();
		assert_eq!(g.get::<String>("__route_a").unwrap(), "a");
		assert_eq!(g.get::<String>("__route_b").unwrap(), "b");
	}

	#[test]
	fn test_error_propagation_reports_raw_message_no_result() {
		let (base, engine, clock) = setup();
		base.lua()
			.load(
				r#"
				__test_result = "untouched"
				core.handle_async(function() error("exploded") end, function() __test_result = "fired" end)
				"#,
			)
			.exec()
			.unwrap();
		engine.borrow_mut().step(&base, &clock).unwrap();
		assert_eq!(
			base.lua().globals().get::<String>("__test_result").unwrap(),
			"untouched"
		);
		let errors = engine.borrow().errors.clone();
		assert_eq!(errors.len(), 1);
		assert!(errors[0].contains("exploded"), "raw message: {}", errors[0]);
	}

	#[test]
	fn test_cancel_single_and_double() {
		let (base, engine, clock) = setup();
		base.lua()
			.load(
				r#"
				__test_result = nil
				__job_a = core.handle_async(function() return 1 end, function() __test_result = "a" end)
				__job_b = core.handle_async(function() return 2 end, function() __test_result = "b" end)
				"#,
			)
			.exec()
			.unwrap();
		// Single cancel succeeds; double cancel reports false.
		let cancelled: bool = base
			.lua()
			.load("return __job_a:cancel()")
			.eval()
			.unwrap();
		assert!(cancelled);
		let cancelled_again: bool = base
			.lua()
			.load("return __job_a:cancel()")
			.eval()
			.unwrap();
		assert!(!cancelled_again);
		engine.borrow_mut().step(&base, &clock).unwrap();
		assert_eq!(
			base.lua().globals().get::<String>("__test_result").unwrap(),
			"b"
		);
	}

	#[test]
	fn test_mod_origin_recorded_and_restored() {
		let (base, engine, clock) = setup();
		base.lua()
			.load(
				r#"
				__origin = nil
				core.set_last_run_mod("mymod")
				local id = core.do_async_callback(function() return 0 end, {}, "mymod")
				core.async_jobs[id] = function() __origin = core.get_last_run_mod() end
				core.set_last_run_mod("other")
				"#,
			)
			.exec()
			.unwrap();
		engine.borrow_mut().step(&base, &clock).unwrap();
		assert!(
			engine.borrow().errors.is_empty(),
			"errors: {:?}",
			engine.borrow().errors
		);
		assert_eq!(
			base.lua().globals().get::<String>("__origin").unwrap(),
			"mymod"
		);
	}

	#[test]
	fn test_stuck_warning_text_after_stuck_delay() {
		let (base, engine, clock) = setup();
		{
			let mut eng = engine.borrow_mut();
			eng.worker_enabled = false; // worker saturated, nothing runs
			let dump: Vec<u8> = base
				.lua()
				.load("return function() return 1 end")
				.eval::<mlua::Function>()
				.unwrap()
				.dump(false);
			eng.queue_async_job(
				dump,
				PackedValue::pack(base.lua(), Value::Nil).unwrap(),
				"",
			);
		}
		// Before STUCK_DELAY_MS: no warning.
		engine.borrow_mut().step(&base, &clock).unwrap();
		assert!(engine.borrow().warnings.is_empty());
		// Advance the injected clock past STUCK_DELAY_MS (11.5s).
		clock.borrow_mut().step(STUCK_DELAY_MS as f64 / 1000.0 + 0.1);
		engine.borrow_mut().step(&base, &clock).unwrap();
		let warnings = engine.borrow().warnings.clone();
		assert_eq!(
			warnings,
			vec!["AsyncEngine: 1 jobs seem to be stuck in queue (1 workers active)".to_string()]
		);
	}

	#[test]
	fn test_autoscale_timer_over_sim_clock() {
		let (base, engine, clock) = setup();
		{
			let mut eng = engine.borrow_mut();
			eng.worker_enabled = false;
			eng.autoscale_max_workers = 2;
			let dump: Vec<u8> = base
				.lua()
				.load("return function() return 1 end")
				.eval::<mlua::Function>()
				.unwrap()
				.dump(false);
			eng.queue_async_job(dump, PackedValue::Nil, "");
		}
		// Before AUTOSCALE_DELAY_MS: nothing yet.
		engine.borrow_mut().step(&base, &clock).unwrap();
		assert!(engine.borrow().log.is_empty());
		clock.borrow_mut().step(AUTOSCALE_DELAY_MS as f64 / 1000.0 + 0.05);
		engine.borrow_mut().step(&base, &clock).unwrap();
		let eng = engine.borrow();
		assert!(eng.log[0].contains(
			"AsyncEngine: 1 jobs were still waiting after 1000ms, adding more threads."
		), "log: {:?}", eng.log);
		assert_eq!(eng.get_threading_capacity(), 2);
	}

	#[test]
	fn test_threading_capacity_is_one_by_default() {
		let (_base, engine, _clock) = setup();
		assert_eq!(engine.borrow().get_threading_capacity(), 1);
		let cap: i64 = _base
			.lua()
			.load("return core.get_async_threading_capacity()")
			.eval()
			.unwrap();
		assert_eq!(cap, 1);
	}

	#[test]
	fn test_do_async_callback_argument_checks() {
		let (base, _engine, _clock) = setup();
		let err = base
			.lua()
			.load("core.do_async_callback(42, {}, 'm')")
			.exec()
			.unwrap_err();
		let msg = crate::common::c_internal::lua_error_to_string(err);
		assert!(msg.contains("bad argument #1 to 'do_async_callback' (function expected)"), "msg: {msg}");

		let err = base
			.lua()
			.load("core.do_async_callback(function() end, 42, 'm')")
			.exec()
			.unwrap_err();
		let msg = crate::common::c_internal::lua_error_to_string(err);
		assert!(msg.contains("(table expected)"), "msg: {msg}");
	}

	#[test]
	fn test_register_async_dofile_loaded_into_worker() {
		let (base, engine, clock) = setup();
		let path = std::env::temp_dir().join("luanti_async_init_test.lua");
		std::fs::write(
			&path,
			"function __async_init_fn(x) return x * 2 end\n__init_marker = true\n",
		)
		.unwrap();
		base.lua()
			.load(r#"core.set_last_run_mod("mymod")"#)
			.exec()
			.unwrap();
		let ok: bool = base
			.lua()
			.load(format!(
				"return core.register_async_dofile('{}')",
				path.display()
			))
			.eval()
			.unwrap();
		assert!(ok);
		base.lua()
			.load(
				r#"
				__doubled = nil
				core.set_last_run_mod("mymod")
				local id = core.do_async_callback(function(x) return __async_init_fn(x) end, {n = 1, 21}, "mymod")
				core.async_jobs[id] = function(v) __doubled = v end
				"#,
			)
			.exec()
			.unwrap();
		engine.borrow_mut().step(&base, &clock).unwrap();
		assert_eq!(
			base.lua().globals().get::<i64>("__doubled").unwrap(),
			42
		);
	}

	#[test]
	fn test_packed_value_roundtrip_nested_table() {
		let (base, _engine, _clock) = setup();
		let lua = base.lua();
		let original: Value = lua
			.load(
				r#"return {1, -2.5, "str", true, {a = "b", [10] = function() return 7 end}}"#,
			)
			.eval()
			.unwrap();
		let packed = PackedValue::pack(lua, original).unwrap();
		let unpacked = packed.unpack(lua).unwrap();
		// Re-unpack into a fresh Lua table and inspect it.
		lua.globals().set("__roundtrip", unpacked).unwrap();
		let results: (i64, f64, String, bool, String, i64) = lua
			.load(
				r#"
				local t = __roundtrip
				return t[1], t[2], t[3], t[4], t[5].a, t[5][10]()
				"#,
			)
			.eval()
			.unwrap();
		assert_eq!(results.0, 1);
		assert_eq!(results.1, -2.5);
		assert_eq!(results.2, "str");
		assert!(results.3);
		assert_eq!(results.4, "b");
		assert_eq!(results.5, 7);
	}

	#[test]
	fn test_worker_boot_defines_job_processor() {
		let (base, engine, _clock) = setup();
		let _ = engine.borrow_mut().ensure_worker();
		let eng = engine.borrow();
		assert!(eng.worker.is_some(), "errors: {:?}", eng.errors);
		let _ = base; // worker state is separate; main env untouched
	}
}

