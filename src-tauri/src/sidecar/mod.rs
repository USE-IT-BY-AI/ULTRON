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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredSidecarPaths {
    pub sidecar_dir: PathBuf,
    pub python_bin: PathBuf,
    pub python_home: Option<PathBuf>,
    pub voices_dir: Option<PathBuf>,
}

fn find_bundled_python(contents_dir: &std::path::Path) -> Option<(PathBuf, PathBuf)> {
    // Per ADR-0007 and Apple bundle rules, all Python Mach-O binaries & native extensions
    // live outside Contents/Resources/ inside Python.framework/Versions/3.12/.
    let home = contents_dir.join("Frameworks/Python.framework/Versions/3.12");
    for bin in [home.join("Python"), home.join("bin/python3.12")] {
        if bin.is_file() {
            return Some((home, bin));
        }
    }
    None
}

fn find_bundled_sidecar_dir(contents_dir: &std::path::Path) -> Option<PathBuf> {
    let candidates = [
        contents_dir.join("Resources/sidecar"),
        contents_dir.join("Resources/_up_/sidecar"),
    ];
    candidates
        .into_iter()
        .find(|dir| dir.join("app/main.py").is_file())
}

pub fn configure_sidecar_python_cmd(
    cmd: &mut Command,
    python_home: Option<&std::path::Path>,
    voices_dir: Option<&std::path::Path>,
) {
    // Never emit .pyc files inside a signed .app bundle, load user site-packages,
    // or fetch remote LiteLLM metadata (ADR-0005 offline / zero-telemetry discipline).
    cmd.env("PYTHONDONTWRITEBYTECODE", "1")
        .env("PYTHONNOUSERSITE", "1")
        .env("LITELLM_LOCAL_MODEL_COST_MAP", "True")
        .env("LITELLM_OFFLINE_MODE", "true")
        .env("LITELLM_LOCAL_ANTHROPIC_BETA_HEADERS", "True");
    if let Some(home) = python_home {
        if std::env::var_os("PYTHONHOME").is_none() {
            cmd.env("PYTHONHOME", home);
        }
    }
    if let Some(voices) = voices_dir {
        if std::env::var_os("ULTRON_PIPER_VOICES_DIR").is_none() {
            cmd.env("ULTRON_PIPER_VOICES_DIR", voices);
        }
    }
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

    pub fn discover_full_paths_from(
        env_dir: Option<&str>,
        env_bin: Option<&str>,
        exe_path: Option<&std::path::Path>,
        repo_sidecar_dir: Option<&std::path::Path>,
        cwd_sidecar_dir: Option<&std::path::Path>,
    ) -> Result<DiscoveredSidecarPaths, SidecarError> {
        if let (Some(dir), Some(bin)) = (
            env_dir.map(str::trim).filter(|s| !s.is_empty()),
            env_bin.map(str::trim).filter(|s| !s.is_empty()),
        ) {
            return Ok(DiscoveredSidecarPaths {
                sidecar_dir: PathBuf::from(dir),
                python_bin: PathBuf::from(bin),
                python_home: None,
                voices_dir: None,
            });
        }

        if let Some(exe) = exe_path {
            if let Some(macos_dir) = exe.parent() {
                if macos_dir.file_name().and_then(|n| n.to_str()) == Some("MacOS") {
                    if let Some(contents_dir) = macos_dir.parent() {
                        let bundled_py = find_bundled_python(contents_dir);
                        let bundled_sidecar = find_bundled_sidecar_dir(contents_dir);
                        let voices_dir = Some(contents_dir.join("Resources/voices"))
                            .filter(|p| p.is_dir());
                        if let (Some((home, bin)), Some(sidecar_dir)) =
                            (bundled_py.as_ref(), bundled_sidecar.as_ref())
                        {
                            return Ok(DiscoveredSidecarPaths {
                                sidecar_dir: sidecar_dir.clone(),
                                python_bin: bin.clone(),
                                python_home: Some(home.clone()),
                                voices_dir,
                            });
                        }
                        if bundled_sidecar.is_some() && bundled_py.is_none() {
                            return Err(SidecarError::Discovery(
                                "bundled .app sidecar found without Contents/Helpers/python or Contents/Frameworks/Python.framework runtime"
                                    .to_string(),
                            ));
                        }
                    }
                }
            }
        }

        for dir in [repo_sidecar_dir, cwd_sidecar_dir].into_iter().flatten() {
            let venv_python = dir.join(".venv/bin/python");
            if venv_python.exists() {
                return Ok(DiscoveredSidecarPaths {
                    sidecar_dir: dir.to_path_buf(),
                    python_bin: venv_python,
                    python_home: None,
                    voices_dir: None,
                });
            }
            if dir.join("app/main.py").exists() {
                return Ok(DiscoveredSidecarPaths {
                    sidecar_dir: dir.to_path_buf(),
                    python_bin: PathBuf::from("python3"),
                    python_home: None,
                    voices_dir: None,
                });
            }
        }

        Err(SidecarError::Discovery(
            "could not locate Python sidecar directory".to_string(),
        ))
    }

    pub fn discover_full_paths() -> Result<DiscoveredSidecarPaths, SidecarError> {
        let env_dir = std::env::var("ULTRON_SIDECAR_DIR").ok();
        let env_bin = std::env::var("ULTRON_PYTHON_BIN").ok();
        let exe_path = std::env::current_exe().ok();
        let repo_sidecar = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .map(|p| p.join("sidecar"));
        let cwd_sidecar = std::env::current_dir().ok().map(|p| p.join("sidecar"));
        Self::discover_full_paths_from(
            env_dir.as_deref(),
            env_bin.as_deref(),
            exe_path.as_deref(),
            repo_sidecar.as_deref(),
            cwd_sidecar.as_deref(),
        )
    }

    pub fn discover_paths() -> Result<(PathBuf, PathBuf), SidecarError> {
        let discovered = Self::discover_full_paths()?;
        Ok((discovered.sidecar_dir, discovered.python_bin))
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
            let pgid_target = format!("-{}", self.child.id());
            let pid = self.child.id().to_string();
            // Terminate the entire process group first; fall back to direct PID if signaling group fails.
            let group_ok = Command::new("kill")
                .args(["-TERM", "--", &pgid_target])
                .status()
                .is_ok_and(|s| s.success());
            if !group_ok {
                let _ = Command::new("kill").args(["-TERM", &pid]).status();
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                if matches!(self.child.try_wait(), Ok(Some(_))) {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            let _ = Command::new("kill").args(["-KILL", "--", &pgid_target]).status();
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
        let discovered = match &self.explicit {
            Some((dir, bin)) => DiscoveredSidecarPaths {
                sidecar_dir: dir.clone(),
                python_bin: bin.clone(),
                python_home: None,
                voices_dir: None,
            },
            None => Self::discover_full_paths()?,
        };

        let mut cmd = Command::new(&discovered.python_bin);
        cmd.args(["-m", "app.main", "--port", "0"])
            .current_dir(&discovered.sidecar_dir)
            .env("ULTRON_IPC_TOKEN", token)
            .env("ULTRON_PARENT_PID", std::process::id().to_string());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        configure_sidecar_python_cmd(
            &mut cmd,
            discovered.python_home.as_deref(),
            discovered.voices_dir.as_deref(),
        );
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

    #[test]
    fn discovers_bundled_app_python_outside_resources_and_rejects_resources_python() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("ultron-bundle-disc-{}-{nanos}", std::process::id()));
        let contents = root.join("ULTRON.app/Contents");
        let exe = contents.join("MacOS/ultron");
        let sidecar_dir = contents.join("Resources/sidecar");
        let voices_dir = contents.join("Resources/voices");
        let bad_py = contents.join("Resources/python/bin/python3.12");

        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"").unwrap();
        std::fs::create_dir_all(sidecar_dir.join("app")).unwrap();
        std::fs::write(sidecar_dir.join("app/main.py"), b"").unwrap();
        std::fs::create_dir_all(&voices_dir).unwrap();
        std::fs::create_dir_all(bad_py.parent().unwrap()).unwrap();
        std::fs::write(&bad_py, b"").unwrap();

        // Must refuse to fall back to Contents/Resources/python or system python3.
        assert!(matches!(
            PythonSidecarLauncher::discover_full_paths_from(None, None, Some(&exe), None, None),
            Err(SidecarError::Discovery(_))
        ));

        // Once placed inside Contents/Frameworks/Python.framework/Versions/3.12/, discovery succeeds.
        let fw_home = contents.join("Frameworks/Python.framework/Versions/3.12");
        let fw_py = fw_home.join("Python");
        std::fs::create_dir_all(&fw_home).unwrap();
        std::fs::write(&fw_py, b"").unwrap();

        let found = PythonSidecarLauncher::discover_full_paths_from(
            None,
            None,
            Some(&exe),
            None,
            None,
        )
        .expect("should discover bundled Python.framework runtime");
        assert_eq!(found.sidecar_dir, sidecar_dir);
        assert_eq!(found.python_bin, fw_py);
        assert_eq!(found.python_home.as_deref(), Some(fw_home.as_path()));
        assert_eq!(found.voices_dir.as_deref(), Some(voices_dir.as_path()));

        let _ = std::fs::remove_dir_all(&root);
    }
}
