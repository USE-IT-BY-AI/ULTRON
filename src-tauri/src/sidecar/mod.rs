use serde::Deserialize;
use std::fmt;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const DEFAULT_IDLE_TTL: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidecarError {
    TokenGeneration(String),
    Discovery(String),
    Spawn(String),
    Readiness(String),
    InvalidReadyState,
    Termination(String),
}

impl fmt::Display for SidecarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TokenGeneration(msg) => write!(f, "failed to generate IPC token: {msg}"),
            Self::Discovery(msg) => write!(f, "failed to discover Python sidecar: {msg}"),
            Self::Spawn(msg) => write!(f, "failed to spawn Python sidecar: {msg}"),
            Self::Readiness(msg) => write!(f, "sidecar readiness failed: {msg}"),
            Self::InvalidReadyState => write!(f, "sidecar reported invalid ready state"),
            Self::Termination(msg) => write!(f, "failed to terminate Python sidecar: {msg}"),
        }
    }
}

impl std::error::Error for SidecarError {}

impl From<SidecarError> for String {
    fn from(err: SidecarError) -> Self {
        err.to_string()
    }
}

pub trait Clock: Send + Sync {
    fn now(&self) -> Duration;
}

pub struct SystemClock {
    origin: Instant,
}

impl SystemClock {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.origin.elapsed()
    }
}

pub trait SidecarProcess: Send {
    fn port(&self) -> u16;
    fn is_running(&mut self) -> bool;
    fn terminate(&mut self) -> Result<(), SidecarError>;
}

pub trait SidecarLauncher: Send + Sync {
    fn spawn(&self, token: &str) -> Result<Box<dyn SidecarProcess>, SidecarError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidecarEndpoint {
    pub port: u16,
    pub token: String,
}

struct RunningSidecar {
    process: Box<dyn SidecarProcess>,
    token: String,
    last_active: Duration,
}

pub struct SidecarManager {
    launcher: Arc<dyn SidecarLauncher>,
    clock: Arc<dyn Clock>,
    idle_ttl: Duration,
    running: Option<RunningSidecar>,
}

impl SidecarManager {
    pub fn new(launcher: Arc<dyn SidecarLauncher>, clock: Arc<dyn Clock>) -> Self {
        Self::with_idle_ttl(launcher, clock, DEFAULT_IDLE_TTL)
    }

    pub fn with_idle_ttl(
        launcher: Arc<dyn SidecarLauncher>,
        clock: Arc<dyn Clock>,
        idle_ttl: Duration,
    ) -> Self {
        Self {
            launcher,
            clock,
            idle_ttl,
            running: None,
        }
    }

    pub fn is_running(&mut self) -> bool {
        let Some(entry) = self.running.as_mut() else {
            return false;
        };
        if entry.process.is_running() {
            true
        } else {
            self.running = None;
            false
        }
    }

    pub fn ensure_started(&mut self) -> Result<SidecarEndpoint, SidecarError> {
        let now = self.clock.now();
        if let Some(entry) = self.running.as_mut() {
            if entry.process.is_running() {
                entry.last_active = now;
                return Ok(SidecarEndpoint {
                    port: entry.process.port(),
                    token: entry.token.clone(),
                });
            }
            self.running = None;
        }

        let token = generate_ipc_token()?;
        let process = self.launcher.spawn(&token)?;
        let port = process.port();
        self.running = Some(RunningSidecar {
            process,
            token: token.clone(),
            last_active: now,
        });

        Ok(SidecarEndpoint { port, token })
    }

    pub fn touch(&mut self) {
        if let Some(entry) = self.running.as_mut() {
            entry.last_active = self.clock.now();
        }
    }

    pub fn evict_if_idle(&mut self) -> Result<bool, SidecarError> {
        let now = self.clock.now();
        let should_evict = {
            let Some(entry) = self.running.as_mut() else {
                return Ok(false);
            };
            if !entry.process.is_running() {
                self.running = None;
                return Ok(false);
            }
            now.saturating_sub(entry.last_active) >= self.idle_ttl
        };

        if should_evict {
            self.shutdown()?;
            return Ok(true);
        }
        Ok(false)
    }

    pub fn shutdown(&mut self) -> Result<(), SidecarError> {
        if let Some(mut entry) = self.running.take() {
            entry.process.terminate()?;
        }
        Ok(())
    }
}

impl Drop for SidecarManager {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

pub fn generate_ipc_token() -> Result<String, SidecarError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| SidecarError::TokenGeneration(e.to_string()))?;
    let mut hex = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

#[derive(Debug, Deserialize)]
struct ReadyEvent {
    event: String,
    port: u16,
}

pub struct PythonSidecarLauncher {
    explicit: Option<(PathBuf, PathBuf)>,
    memory_db_path: Option<PathBuf>,
}

impl PythonSidecarLauncher {
    pub fn new(sidecar_dir: PathBuf, python_bin: PathBuf) -> Self {
        Self {
            explicit: Some((sidecar_dir, python_bin)),
            memory_db_path: None,
        }
    }

    pub fn lazy() -> Self {
        Self {
            explicit: None,
            memory_db_path: None,
        }
    }

    pub fn with_memory_db_path(mut self, path: PathBuf) -> Self {
        self.memory_db_path = Some(path);
        self
    }

    pub fn discover_paths() -> Result<(PathBuf, PathBuf), SidecarError> {
        if let (Ok(dir), Ok(bin)) = (
            std::env::var("ULTRON_SIDECAR_DIR"),
            std::env::var("ULTRON_PYTHON_BIN"),
        ) {
            return Ok((PathBuf::from(dir), PathBuf::from(bin)));
        }

        let candidates = [
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .map(|p| p.join("sidecar"))
                .unwrap_or_default(),
            std::env::current_dir()
                .map(|p| p.join("sidecar"))
                .unwrap_or_default(),
        ];

        for dir in candidates {
            let venv_python = dir.join(".venv/bin/python");
            if venv_python.exists() {
                return Ok((dir, venv_python));
            }
            if dir.join("app/main.py").exists() {
                return Ok((dir, PathBuf::from("python3")));
            }
        }

        Err(SidecarError::Discovery(
            "could not locate Python sidecar directory".to_string(),
        ))
    }

    pub fn discover() -> Result<Self, SidecarError> {
        let (dir, bin) = Self::discover_paths()?;
        Ok(Self::new(dir, bin))
    }
}

pub struct PythonSidecarProcess {
    child: Child,
    port: u16,
    terminated: bool,
}

impl SidecarProcess for PythonSidecarProcess {
    fn port(&self) -> u16 {
        self.port
    }

    fn is_running(&mut self) -> bool {
        if self.terminated {
            return false;
        }
        match self.child.try_wait() {
            Ok(None) => true,
            Ok(Some(_)) | Err(_) => {
                self.terminated = true;
                false
            }
        }
    }

    fn terminate(&mut self) -> Result<(), SidecarError> {
        if self.terminated {
            return Ok(());
        }
        self.terminated = true;

        if self
            .child
            .try_wait()
            .map_err(|e| SidecarError::Termination(e.to_string()))?
            .is_some()
        {
            return Ok(());
        }

        #[cfg(unix)]
        {
            let pid = self.child.id().to_string();
            let _ = Command::new("kill").args(["-TERM", &pid]).status();
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                if matches!(self.child.try_wait(), Ok(Some(_))) {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }

        kill_and_wait(&mut self.child);
        Ok(())
    }
}

fn kill_and_wait(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

impl Drop for PythonSidecarProcess {
    fn drop(&mut self) {
        let _ = self.terminate();
    }
}

impl SidecarLauncher for PythonSidecarLauncher {
    fn spawn(&self, token: &str) -> Result<Box<dyn SidecarProcess>, SidecarError> {
        let (sidecar_dir, python_bin) = match &self.explicit {
            Some((dir, bin)) => (dir.clone(), bin.clone()),
            None => Self::discover_paths()?,
        };

        let mut cmd = Command::new(&python_bin);
        cmd.args(["-m", "app.main", "--port", "0"])
            .current_dir(&sidecar_dir)
            .env("ULTRON_IPC_TOKEN", token);
        if let Some(db_path) = &self.memory_db_path {
            cmd.env("ULTRON_MEMORY_DB_PATH", db_path);
        }
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| SidecarError::Spawn(e.to_string()))?;

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| SidecarError::Readiness("sidecar stdout unavailable".to_string()))?;

        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            let res = reader
                .read_line(&mut line)
                .map_err(|e| SidecarError::Readiness(e.to_string()))
                .and_then(|n| {
                    if n == 0 {
                        Err(SidecarError::Readiness(
                            "sidecar exited before reporting ready port".to_string(),
                        ))
                    } else {
                        serde_json::from_str::<ReadyEvent>(line.trim()).map_err(|e| {
                            SidecarError::Readiness(format!(
                                "invalid sidecar ready payload '{line}': {e}"
                            ))
                        })
                    }
                });
            let _ = tx.send(res);
        });

        let ready = rx
            .recv_timeout(Duration::from_secs(10))
            .map_err(|e| {
                kill_and_wait(&mut child);
                SidecarError::Readiness(format!("timed out waiting for readiness: {e}"))
            })?
            .inspect_err(|_| {
                kill_and_wait(&mut child);
            })?;

        if ready.event != "ready" || ready.port == 0 {
            kill_and_wait(&mut child);
            return Err(SidecarError::InvalidReadyState);
        }

        Ok(Box::new(PythonSidecarProcess {
            child,
            port: ready.port,
            terminated: false,
        }))
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Mutex,
    };

    pub struct FakeClock {
        now: Mutex<Duration>,
    }

    impl FakeClock {
        pub fn new() -> Self {
            Self {
                now: Mutex::new(Duration::from_secs(0)),
            }
        }

        pub fn advance(&self, delta: Duration) {
            let mut guard = self.now.lock().unwrap();
            *guard += delta;
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> Duration {
            *self.now.lock().unwrap()
        }
    }

    pub struct FakeProcess {
        port: u16,
        running: Arc<AtomicBool>,
    }

    impl SidecarProcess for FakeProcess {
        fn port(&self) -> u16 {
            self.port
        }

        fn is_running(&mut self) -> bool {
            self.running.load(Ordering::SeqCst)
        }

        fn terminate(&mut self) -> Result<(), SidecarError> {
            self.running.store(false, Ordering::SeqCst);
            Ok(())
        }
    }

    pub struct FakeLauncher {
        spawns: AtomicUsize,
        tokens: Mutex<Vec<String>>,
        active_flags: Mutex<Vec<Arc<AtomicBool>>>,
    }

    impl FakeLauncher {
        pub fn new() -> Self {
            Self {
                spawns: AtomicUsize::new(0),
                tokens: Mutex::new(Vec::new()),
                active_flags: Mutex::new(Vec::new()),
            }
        }

        pub fn spawn_count(&self) -> usize {
            self.spawns.load(Ordering::SeqCst)
        }

        pub fn any_process_alive(&self) -> bool {
            self.active_flags
                .lock()
                .unwrap()
                .iter()
                .any(|f| f.load(Ordering::SeqCst))
        }

        pub fn recorded_tokens(&self) -> Vec<String> {
            self.tokens.lock().unwrap().clone()
        }
    }

    impl SidecarLauncher for FakeLauncher {
        fn spawn(&self, token: &str) -> Result<Box<dyn SidecarProcess>, SidecarError> {
            let count = self.spawns.fetch_add(1, Ordering::SeqCst) + 1;
            self.tokens.lock().unwrap().push(token.to_string());
            let flag = Arc::new(AtomicBool::new(true));
            self.active_flags.lock().unwrap().push(flag.clone());
            Ok(Box::new(FakeProcess {
                port: 40000 + count as u16,
                running: flag,
            }))
        }
    }

    pub fn dev_sidecar_launcher() -> PythonSidecarLauncher {
        static NEXT_DB_SEQ: AtomicUsize = AtomicUsize::new(1);
        let sidecar_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("sidecar");
        let python_bin = sidecar_dir.join(".venv/bin/python");
        let seq = NEXT_DB_SEQ.fetch_add(1, Ordering::SeqCst);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let test_db = std::env::temp_dir().join(format!(
            "ultron-dev-sidecar-{}-{seq}-{nanos}.db",
            std::process::id()
        ));
        PythonSidecarLauncher::new(sidecar_dir, python_bin).with_memory_db_path(test_db)
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{FakeClock, FakeLauncher};
    use super::*;

    #[test]
    fn lazy_spawn_idle_ttl_and_clean_shutdown() {
        let launcher = Arc::new(FakeLauncher::new());
        let clock = Arc::new(FakeClock::new());
        let mut manager = SidecarManager::new(launcher.clone(), clock.clone());

        assert_eq!(launcher.spawn_count(), 0);
        assert!(!manager.is_running());

        let first = manager.ensure_started().expect("sidecar should spawn");
        assert_eq!(launcher.spawn_count(), 1);
        assert!(first.port > 0);
        assert!(first.token.len() >= 32);
        assert!(manager.is_running());

        // Reuses warm sidecar before idle TTL expires
        clock.advance(Duration::from_secs(599));
        assert!(!manager.evict_if_idle().expect("evict check"));
        let reused = manager.ensure_started().expect("sidecar should reuse");
        assert_eq!(reused.port, first.port);
        assert_eq!(reused.token, first.token);
        assert_eq!(launcher.spawn_count(), 1);

        // Unloads cleanly after 10-minute idle TTL
        clock.advance(Duration::from_secs(600));
        assert!(manager.evict_if_idle().expect("idle TTL should evict"));
        assert!(!manager.is_running());
        assert!(!launcher.any_process_alive());

        // Subsequent command re-spawns with a fresh token
        let second = manager.ensure_started().expect("sidecar should respawn");
        assert_eq!(launcher.spawn_count(), 2);
        assert_ne!(second.token, first.token);
        assert_eq!(launcher.recorded_tokens().len(), 2);

        // App exit terminates with zero orphan processes
        manager.shutdown().expect("shutdown succeeds");
        assert!(!manager.is_running());
        assert!(!launcher.any_process_alive());
    }

    #[test]
    fn lazy_launcher_defers_discovery_until_spawn() {
        let launcher = Arc::new(PythonSidecarLauncher::lazy());
        let mut manager = SidecarManager::new(launcher, Arc::new(FakeClock::new()));
        assert!(!manager.is_running());
    }
}
