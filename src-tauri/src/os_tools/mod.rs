pub mod apps;
pub mod calendar;
pub mod communication;
pub mod executor;
pub mod files;
pub mod media;
pub mod network;
pub mod replies;
pub mod secure_input;
pub mod system;
pub mod utilities;
pub mod windows;

use crate::safety::override_monitor::PhysicalInputOverrideMonitor;
use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub trait MainThreadRunner: Send + Sync {
    fn dispatch(&self, task: Box<dyn FnOnce() + Send + 'static>) -> Result<(), String>;
}

pub(crate) fn run_on_main_thread_sync<T: Send + 'static>(
    runner: Option<&Arc<dyn MainThreadRunner>>,
    f: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    #[cfg(target_os = "macos")]
    {
        if objc2::MainThreadMarker::new().is_some() {
            return Some(f());
        }
    }
    let runner = runner?;
    let (tx, rx) = mpsc::sync_channel(1);
    if runner
        .dispatch(Box::new(move || {
            let _ = tx.send(f());
        }))
        .is_err()
    {
        return None;
    }
    rx.recv_timeout(Duration::from_secs(2)).ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModifierKey {
    Command,
    Control,
    Option,
    Shift,
}

impl ModifierKey {
    pub fn parse(raw: &str) -> Result<Self, OsToolError> {
        match raw.trim().to_lowercase().as_str() {
            "cmd" | "command" | "meta" | "super" => Ok(Self::Command),
            "ctrl" | "control" => Ok(Self::Control),
            "alt" | "opt" | "option" => Ok(Self::Option),
            "shift" => Ok(Self::Shift),
            other => Err(OsToolError::InvalidInput(format!(
                "unsupported modifier key '{other}'"
            ))),
        }
    }
}

pub(crate) fn run_checked_command(
    program: &str,
    args: &[&str],
    err_ctx: &str,
) -> Result<String, OsToolError> {
    let output = std::process::Command::new(program)
        .args(args)
        .output()
        .map_err(|e| OsToolError::Execution(format!("{err_ctx}: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(OsToolError::Execution(if stderr.is_empty() {
            err_ctx.to_string()
        } else {
            format!("{err_ctx}: {stderr}")
        }));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

pub(crate) fn run_osascript(
    script: &str,
    argv: &[&str],
    err_ctx: &str,
) -> Result<String, OsToolError> {
    let mut cmd = std::process::Command::new("/usr/bin/osascript");
    cmd.arg("-e").arg(script);
    if !argv.is_empty() {
        cmd.arg("--");
        cmd.args(argv);
    }
    let output = cmd
        .output()
        .map_err(|e| OsToolError::Execution(format!("{err_ctx}: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(OsToolError::Execution(if stderr.is_empty() {
            err_ctx.to_string()
        } else {
            format!("{err_ctx}: {stderr}")
        }));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

pub(crate) fn run_shortcut_with_input(
    shortcut_name: &str,
    input: &str,
) -> Result<(), OsToolError> {
    use std::io::Write;
    let mut child = std::process::Command::new("/usr/bin/shortcuts")
        .args(["run", shortcut_name])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| OsToolError::Execution(format!("failed to invoke shortcut '{shortcut_name}': {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    let status = child
        .wait()
        .map_err(|e| OsToolError::Execution(format!("shortcut '{shortcut_name}' wait failed: {e}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(OsToolError::Execution(format!(
            "shortcut '{shortcut_name}' exited with non-zero status"
        )))
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn dlopen_sym(
    path: &std::ffi::CStr,
    sym: &std::ffi::CStr,
) -> Option<*mut std::ffi::c_void> {
    let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_LAZY) };
    if handle.is_null() {
        return None;
    }
    let ptr = unsafe { libc::dlsym(handle, sym.as_ptr()) };
    if ptr.is_null() {
        None
    } else {
        Some(ptr)
    }
}

pub(crate) type AsyncResultSlot<T> = Arc<(Mutex<Option<T>>, Condvar)>;

pub(crate) fn wait_slot_timeout<T>(
    slot: &AsyncResultSlot<T>,
    timeout: Duration,
    timeout_msg: &str,
) -> Result<T, OsToolError> {
    let deadline = Instant::now() + timeout;
    let mut guard = slot
        .0
        .lock()
        .map_err(|_| OsToolError::Execution("async completion mutex poisoned".to_string()))?;
    while guard.is_none() {
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            return Err(OsToolError::Execution(timeout_msg.to_string()));
        };
        let (next, res) = slot
            .1
            .wait_timeout(guard, rem)
            .map_err(|_| OsToolError::Execution("async completion condvar poisoned".to_string()))?;
        guard = next;
        if guard.is_none() && res.timed_out() {
            return Err(OsToolError::Execution(timeout_msg.to_string()));
        }
    }
    guard
        .take()
        .ok_or_else(|| OsToolError::Execution(timeout_msg.to_string()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionPath {
    Native,
    PrivateApi,
    PublicFallback,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FallbackOutcome<T> {
    pub value: T,
    pub path: ExecutionPath,
    pub used_fallback: bool,
}

impl<T> FallbackOutcome<T> {
    pub fn native(value: T) -> Self {
        Self {
            value,
            path: ExecutionPath::Native,
            used_fallback: false,
        }
    }

    pub fn private_api(value: T) -> Self {
        Self {
            value,
            path: ExecutionPath::PrivateApi,
            used_fallback: false,
        }
    }

    pub fn public_fallback(value: T) -> Self {
        Self {
            value,
            path: ExecutionPath::PublicFallback,
            used_fallback: true,
        }
    }
}

pub(crate) fn try_private_with_fallback<T>(
    private_fn: impl FnOnce() -> Result<T, OsToolError>,
    fallback_fn: impl FnOnce() -> Result<T, OsToolError>,
) -> Result<FallbackOutcome<T>, OsToolError> {
    match private_fn() {
        Ok(val) => Ok(FallbackOutcome::private_api(val)),
        Err(_) => fallback_fn().map(FallbackOutcome::public_fallback),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimulatedKey {
    Return,
    Escape,
    Tab,
    Space,
    Char(char),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OsAction {
    MoveMouseAbs { x: i32, y: i32 },
    Click(MouseButton),
    Scroll { dx: i32, dy: i32 },
    TypeText(String),
    KeyPress(SimulatedKey),
    KeyCombo {
        key: SimulatedKey,
        modifiers: Vec<ModifierKey>,
    },
    WaitMs(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OsToolError {
    Aborted(String),
    InputSimulation(String),
    InvalidInput(String),
    PermissionDenied(String),
    Execution(String),
}

impl fmt::Display for OsToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Aborted(reason) => write!(f, "OS execution aborted: {reason}"),
            Self::InputSimulation(msg) => write!(f, "OS input simulation failed: {msg}"),
            Self::InvalidInput(msg) => write!(f, "invalid OS tool input: {msg}"),
            Self::PermissionDenied(msg) => write!(f, "permission denied: {msg}"),
            Self::Execution(msg) => write!(f, "OS execution failed: {msg}"),
        }
    }
}

impl std::error::Error for OsToolError {}

pub trait InputSimulatorAdapter: Send {
    fn session_nonce(&self) -> i64;
    fn perform(&mut self, action: &OsAction) -> Result<(), OsToolError>;
}

pub trait InputSimulatorFactory: Send + Sync {
    fn create(&self, session_nonce: i64) -> Result<Box<dyn InputSimulatorAdapter>, OsToolError>;
}

pub struct EnigoSimulatorAdapter {
    nonce: i64,
    enigo: Enigo,
}

impl InputSimulatorAdapter for EnigoSimulatorAdapter {
    fn session_nonce(&self) -> i64 {
        self.nonce
    }

    fn perform(&mut self, action: &OsAction) -> Result<(), OsToolError> {
        let map_err = |e: enigo::InputError| OsToolError::InputSimulation(e.to_string());
        match action {
            OsAction::MoveMouseAbs { x, y } => {
                self.enigo.move_mouse(*x, *y, Coordinate::Abs).map_err(map_err)
            }
            OsAction::Click(btn) => {
                let button = match btn {
                    MouseButton::Left => Button::Left,
                    MouseButton::Right => Button::Right,
                    MouseButton::Middle => Button::Middle,
                };
                self.enigo.button(button, Direction::Click).map_err(map_err)
            }
            OsAction::Scroll { dx, dy } => {
                if *dy != 0 {
                    self.enigo.scroll(*dy, Axis::Vertical).map_err(map_err)?;
                }
                if *dx != 0 {
                    self.enigo.scroll(*dx, Axis::Horizontal).map_err(map_err)?;
                }
                Ok(())
            }
            OsAction::TypeText(text) => self.enigo.text(text).map_err(map_err),
            OsAction::KeyPress(key) => {
                let mapped = map_simulated_key(key);
                self.enigo.key(mapped, Direction::Click).map_err(map_err)
            }
            OsAction::KeyCombo { key, modifiers } => {
                let mut held = Vec::with_capacity(modifiers.len());
                for m in modifiers {
                    let mod_key = map_modifier_key(*m);
                    self.enigo.key(mod_key, Direction::Press).map_err(map_err)?;
                    held.push(mod_key);
                }
                let press_res = self.enigo.key(map_simulated_key(key), Direction::Click);
                for mod_key in held.into_iter().rev() {
                    let _ = self.enigo.key(mod_key, Direction::Release);
                }
                press_res.map_err(map_err)
            }
            OsAction::WaitMs(_) => Ok(()),
        }
    }
}

fn map_simulated_key(key: &SimulatedKey) -> Key {
    match key {
        SimulatedKey::Return => Key::Return,
        SimulatedKey::Escape => Key::Escape,
        SimulatedKey::Tab => Key::Tab,
        SimulatedKey::Space => Key::Space,
        SimulatedKey::Char(ch) => Key::Unicode(*ch),
    }
}

fn map_modifier_key(modifier: ModifierKey) -> Key {
    match modifier {
        ModifierKey::Command => Key::Meta,
        ModifierKey::Control => Key::Control,
        ModifierKey::Option => Key::Alt,
        ModifierKey::Shift => Key::Shift,
    }
}

pub struct EnigoSimulatorFactory;

impl EnigoSimulatorFactory {
    pub fn build_settings(session_nonce: i64) -> Settings {
        Settings {
            event_source_user_data: Some(session_nonce),
            release_keys_when_dropped: true,
            open_prompt_to_get_permissions: false,
            ..Settings::default()
        }
    }
}

impl InputSimulatorFactory for EnigoSimulatorFactory {
    fn create(&self, session_nonce: i64) -> Result<Box<dyn InputSimulatorAdapter>, OsToolError> {
        let settings = Self::build_settings(session_nonce);
        let enigo = Enigo::new(&settings)
            .map_err(|err| OsToolError::InputSimulation(format!("Enigo init failed: {err}")))?;
        Ok(Box::new(EnigoSimulatorAdapter {
            nonce: session_nonce,
            enigo,
        }))
    }
}

struct ComputerUseScopeGuard<'a> {
    monitor: &'a PhysicalInputOverrideMonitor,
}

impl<'a> ComputerUseScopeGuard<'a> {
    fn enter(monitor: &'a PhysicalInputOverrideMonitor) -> Self {
        monitor.set_computer_use_active(true);
        Self { monitor }
    }
}

impl Drop for ComputerUseScopeGuard<'_> {
    fn drop(&mut self) {
        self.monitor.set_computer_use_active(false);
    }
}

struct QueueState {
    aborted: bool,
    epoch: u64,
    pending: VecDeque<Vec<OsAction>>,
}

pub struct OsExecutor {
    override_monitor: Arc<PhysicalInputOverrideMonitor>,
    factory: Arc<dyn InputSimulatorFactory>,
    aborted: AtomicBool,
    epoch: AtomicU64,
    abort_signal: (Mutex<bool>, Condvar),
    queue_state: Mutex<QueueState>,
    exec_lock: Mutex<()>,
}

impl OsExecutor {
    pub fn new(
        override_monitor: Arc<PhysicalInputOverrideMonitor>,
        factory: Arc<dyn InputSimulatorFactory>,
    ) -> Self {
        Self {
            override_monitor,
            factory,
            aborted: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
            abort_signal: (Mutex::new(false), Condvar::new()),
            queue_state: Mutex::new(QueueState {
                aborted: false,
                epoch: 0,
                pending: VecDeque::new(),
            }),
            exec_lock: Mutex::new(()),
        }
    }

    pub fn session_nonce(&self) -> i64 {
        self.override_monitor.session_nonce()
    }

    fn set_aborted_state(&self, aborted: bool, clear_queue: bool) {
        let mut queue_guard = self.queue_state.lock().ok();
        if let Some(ref mut state) = queue_guard {
            state.aborted = aborted;
            if aborted {
                state.epoch = state.epoch.wrapping_add(1);
                self.epoch.store(state.epoch, Ordering::SeqCst);
            }
            if clear_queue {
                state.pending.clear();
            }
        } else if aborted {
            self.epoch.fetch_add(1, Ordering::SeqCst);
        }
        self.aborted.store(aborted, Ordering::SeqCst);
        if aborted {
            self.override_monitor.set_computer_use_active(false);
        }
        if let Ok(mut guard) = self.abort_signal.0.lock() {
            *guard = aborted;
            if aborted {
                self.abort_signal.1.notify_all();
            }
        }
    }

    pub fn prepare_for_new_command(&self) {
        // Clears abort without taking `exec_lock`; any older sequence halted in an earlier
        // epoch still fails its `epoch != entry_epoch` check and cannot resume.
        self.set_aborted_state(false, false);
    }

    pub fn halt(&self) {
        self.set_aborted_state(true, true);
    }

    pub fn is_aborted(&self) -> bool {
        self.aborted.load(Ordering::SeqCst)
    }

    pub fn enqueue_sequence(&self, actions: Vec<OsAction>) {
        if let Ok(mut state) = self.queue_state.lock() {
            if !state.aborted && !self.is_aborted() {
                state.pending.push_back(actions);
            }
        }
    }

    pub fn pending_queue_len(&self) -> usize {
        self.queue_state
            .lock()
            .map(|s| s.pending.len())
            .unwrap_or(0)
    }

    fn is_cancelled_for_epoch(&self, entry_epoch: u64) -> bool {
        self.is_aborted() || self.epoch.load(Ordering::SeqCst) != entry_epoch
    }

    fn wait_interruptibly(&self, duration: Duration, entry_epoch: u64) -> Result<(), OsToolError> {
        let deadline = Instant::now() + duration;
        let Ok(mut guard) = self.abort_signal.0.lock() else {
            return Err(OsToolError::Aborted("abort lock poisoned".to_string()));
        };
        while !*guard && !self.is_cancelled_for_epoch(entry_epoch) {
            let now = Instant::now();
            if now >= deadline {
                return Ok(());
            }
            let (next_guard, _) = self
                .abort_signal
                .1
                .wait_timeout(guard, deadline - now)
                .map_err(|_| OsToolError::Aborted("abort lock poisoned".to_string()))?;
            guard = next_guard;
        }
        Err(OsToolError::Aborted(
            "OS action interrupted by emergency abort".to_string(),
        ))
    }

    pub fn execute_sequence(&self, actions: Vec<OsAction>) -> Result<usize, OsToolError> {
        let entry_epoch = self.epoch.load(Ordering::SeqCst);

        // Serialize OS sequences so ComputerUseScopeGuard never overlaps across callers,
        // while keeping `halt()` and `prepare_for_new_command()` free of `exec_lock`.
        let _exec_guard = self
            .exec_lock
            .lock()
            .map_err(|_| OsToolError::Aborted("OS executor lock poisoned".to_string()))?;

        // Check abort/epoch and arm ComputerUseScopeGuard atomically under `queue_state`.
        let _scope = {
            let state = self
                .queue_state
                .lock()
                .map_err(|_| OsToolError::Aborted("OS queue lock poisoned".to_string()))?;
            if state.aborted || self.is_cancelled_for_epoch(entry_epoch) || state.epoch != entry_epoch
            {
                return Err(OsToolError::Aborted("OS executor is halted".to_string()));
            }
            ComputerUseScopeGuard::enter(&self.override_monitor)
        };

        let mut simulator = self.factory.create(self.session_nonce())?;
        let mut completed = 0usize;

        for action in &actions {
            if self.is_cancelled_for_epoch(entry_epoch) {
                return Err(OsToolError::Aborted("OS execution halted".to_string()));
            }
            match action {
                OsAction::WaitMs(ms) => {
                    self.wait_interruptibly(Duration::from_millis(*ms), entry_epoch)?
                }
                _ => simulator.perform(action)?,
            }
            completed += 1;
            if self.is_cancelled_for_epoch(entry_epoch) {
                return Err(OsToolError::Aborted("OS execution halted".to_string()));
            }
        }

        if self.is_cancelled_for_epoch(entry_epoch) {
            return Err(OsToolError::Aborted("OS execution halted".to_string()));
        }

        Ok(completed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::override_monitor::{generate_session_nonce, InputOverrideConfig};
    use std::time::{Duration, Instant};

    struct RecordingSimulator {
        nonce: i64,
        log: Arc<Mutex<Vec<(i64, OsAction)>>>,
        started_first: Option<Arc<(Mutex<bool>, Condvar)>>,
    }

    impl InputSimulatorAdapter for RecordingSimulator {
        fn session_nonce(&self) -> i64 {
            self.nonce
        }

        fn perform(&mut self, action: &OsAction) -> Result<(), OsToolError> {
            self.log.lock().unwrap().push((self.nonce, action.clone()));
            if let Some(ref sig) = self.started_first {
                let mut ready = sig.0.lock().unwrap();
                *ready = true;
                sig.1.notify_all();
            }
            Ok(())
        }
    }

    struct RecordingFactory {
        log: Arc<Mutex<Vec<(i64, OsAction)>>>,
        started_first: Option<Arc<(Mutex<bool>, Condvar)>>,
    }

    impl InputSimulatorFactory for RecordingFactory {
        fn create(&self, session_nonce: i64) -> Result<Box<dyn InputSimulatorAdapter>, OsToolError> {
            Ok(Box::new(RecordingSimulator {
                nonce: session_nonce,
                log: self.log.clone(),
                started_first: self.started_first.clone(),
            }))
        }
    }

    #[test]
    fn enigo_settings_embed_per_launch_csprng_nonce_without_permission_popup() {
        let nonce = generate_session_nonce().expect("generate nonce");
        let settings = EnigoSimulatorFactory::build_settings(nonce);
        assert_eq!(settings.event_source_user_data, Some(nonce));
        assert!(settings.release_keys_when_dropped);
        assert!(!settings.open_prompt_to_get_permissions);
    }

    #[test]
    fn halt_immediately_stops_inflight_os_execution_and_clears_pending_queue() {
        let nonce = generate_session_nonce().expect("nonce");
        let monitor = Arc::new(PhysicalInputOverrideMonitor::new(
            nonce,
            101,
            InputOverrideConfig::default(),
        ));
        let log = Arc::new(Mutex::new(Vec::new()));
        let started_first = Arc::new((Mutex::new(false), Condvar::new()));
        let executor = Arc::new(OsExecutor::new(
            monitor.clone(),
            Arc::new(RecordingFactory {
                log: log.clone(),
                started_first: Some(started_first.clone()),
            }),
        ));

        executor.enqueue_sequence(vec![OsAction::Click(MouseButton::Left)]);
        executor.enqueue_sequence(vec![OsAction::TypeText("should not run".to_string())]);
        assert_eq!(executor.pending_queue_len(), 2);

        let exec_clone = executor.clone();
        let handle = std::thread::spawn(move || {
            exec_clone.execute_sequence(vec![
                OsAction::MoveMouseAbs { x: 100, y: 200 },
                OsAction::WaitMs(5_000),
                OsAction::TypeText("must never type".to_string()),
            ])
        });

        // Wait until first step executes and enters active Computer Use
        {
            let mut guard = started_first.0.lock().unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            while !*guard && Instant::now() < deadline {
                guard = started_first.1.wait_timeout(guard, Duration::from_millis(20)).unwrap().0;
            }
            assert!(*guard);
        }
        assert!(monitor.is_computer_use_active());

        // Halt immediately interrupts WaitMs(5_000), clears queue, and deactivates Computer Use
        executor.halt();
        let outcome = handle.join().unwrap();
        assert!(matches!(outcome, Err(OsToolError::Aborted(_))));
        assert!(executor.is_aborted());
        assert_eq!(executor.pending_queue_len(), 0);
        assert!(!monitor.is_computer_use_active());

        let recorded = log.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0], (nonce, OsAction::MoveMouseAbs { x: 100, y: 200 }));
        drop(recorded);

        // Halted empty sequence must reject without arming override monitor
        assert!(matches!(
            executor.execute_sequence(Vec::new()),
            Err(OsToolError::Aborted(_))
        ));
        assert!(!monitor.is_computer_use_active());

        // Clearing abort allows a subsequent fresh sequence cleanly
        executor.prepare_for_new_command();
        assert_eq!(
            executor
                .execute_sequence(vec![OsAction::Click(MouseButton::Right)])
                .expect("fresh sequence executes"),
            1
        );
    }
}
