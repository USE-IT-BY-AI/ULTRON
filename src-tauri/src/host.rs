use crate::ipc::{
    CommandResult, IpcInbound, IpcOutbound, IpcSession, IpcTransport, UiStateUpdate, UltronState,
};
use crate::sidecar::SidecarManager;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub trait HudWindowHost: Send + Sync {
    fn ensure_hud_created(&self) -> Result<(), String>;
    fn emit_state_update(&self, update: &UiStateUpdate) -> Result<(), String>;
    fn destroy_hud(&self) -> Result<(), String>;
    fn is_hud_active(&self) -> bool;
}

pub struct UltronHost {
    sidecar: SidecarManager,
    transport: Arc<dyn IpcTransport>,
    hud: Arc<dyn HudWindowHost>,
    session: Option<Box<dyn IpcSession>>,
    state: UiStateUpdate,
    next_command_seq: AtomicU64,
}

impl UltronHost {
    pub fn new(
        sidecar: SidecarManager,
        transport: Arc<dyn IpcTransport>,
        hud: Arc<dyn HudWindowHost>,
    ) -> Self {
        Self {
            sidecar,
            transport,
            hud,
            session: None,
            state: UiStateUpdate::new(UltronState::Standby, "", ""),
            next_command_seq: AtomicU64::new(1),
        }
    }

    pub fn current_state(&self) -> &UiStateUpdate {
        &self.state
    }

    pub fn is_sidecar_running(&mut self) -> bool {
        self.sidecar.is_running()
    }

    pub fn issue_command(&mut self, text: &str) -> Result<CommandResult, String> {
        self.ensure_connected()?;

        let cmd_id = format!(
            "cmd-{}",
            self.next_command_seq.fetch_add(1, Ordering::SeqCst)
        );
        let mut session = self
            .session
            .take()
            .ok_or_else(|| "IPC session unavailable".to_string())?;

        session.send(&IpcOutbound::CommandExecute {
            id: cmd_id.clone(),
            text: text.to_string(),
        })?;

        let mut command_result: Option<CommandResult> = None;
        let mut keep_session = true;
        loop {
            let Some(msg) = session.recv()? else {
                keep_session = false;
                break;
            };
            match msg {
                IpcInbound::UiStateUpdate(update) => {
                    let is_resting = !update.state.is_active();
                    apply_hud_state_update(&*self.hud, &mut self.state, update)?;
                    if is_resting && command_result.is_some() {
                        break;
                    }
                }
                IpcInbound::CommandResult(result) => {
                    command_result = Some(result);
                }
            }
        }

        if keep_session {
            self.session = Some(session);
        }
        self.sidecar.touch();
        command_result.ok_or_else(|| format!("sidecar closed before completing {cmd_id}"))
    }

    pub fn toggle_pause(&mut self) -> Result<UltronState, String> {
        let next = match self.state.state {
            UltronState::Paused => UltronState::Standby,
            _ => UltronState::Paused,
        };
        let update = UiStateUpdate::new(next, "", "");
        apply_hud_state_update(&*self.hud, &mut self.state, update)?;
        Ok(next)
    }

    pub fn abort(&mut self) -> Result<(), String> {
        if let Some(mut session) = self.session.take() {
            let sent = session
                .send(&IpcOutbound::SecurityAbort {
                    id: format!(
                        "abort-{}",
                        self.next_command_seq.fetch_add(1, Ordering::SeqCst)
                    ),
                    reason: "host_abort".to_string(),
                })
                .is_ok();
            if sent {
                let mut saw_standby = false;
                let mut saw_result = false;
                while let Ok(Some(msg)) = session.recv() {
                    match msg {
                        IpcInbound::UiStateUpdate(update) => {
                            if update.state == UltronState::Standby {
                                saw_standby = true;
                            }
                            apply_hud_state_update(&*self.hud, &mut self.state, update)?;
                        }
                        IpcInbound::CommandResult(_) => {
                            saw_result = true;
                        }
                    }
                    if saw_standby && saw_result {
                        break;
                    }
                }
                self.session = Some(session);
            }
        }
        apply_hud_state_update(
            &*self.hud,
            &mut self.state,
            UiStateUpdate::new(UltronState::Standby, "", ""),
        )?;
        Ok(())
    }

    pub fn tick_idle_ttl(&mut self) -> Result<bool, String> {
        let evicted = self.sidecar.evict_if_idle()?;
        if evicted {
            self.session = None;
        }
        Ok(evicted)
    }

    pub fn shutdown(&mut self) -> Result<(), String> {
        self.session = None;
        self.hud.destroy_hud()?;
        self.sidecar.shutdown()
    }

    fn ensure_connected(&mut self) -> Result<(), String> {
        let was_running = self.sidecar.is_running();
        let endpoint = self.sidecar.ensure_started()?;
        if !was_running || self.session.is_none() {
            let session = self.transport.connect(endpoint.port, &endpoint.token)?;
            self.session = Some(session);
        }
        Ok(())
    }
}

fn apply_hud_state_update(
    hud: &dyn HudWindowHost,
    state: &mut UiStateUpdate,
    update: UiStateUpdate,
) -> Result<(), String> {
    let active = update.state.is_active();
    *state = update.clone();
    if active {
        hud.ensure_hud_created()?;
    } else {
        hud.destroy_hud()?;
    }
    hud.emit_state_update(&update)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::{
        CommandResult, IpcInbound, IpcOutbound, IpcSession, IpcTransport, TungsteniteIpcTransport,
        UiStateUpdate, UltronState,
    };
    use crate::sidecar::{
        Clock, PythonSidecarLauncher, SidecarLauncher, SidecarManager, SidecarProcess, SystemClock,
    };
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Mutex,
    };
    use std::time::Duration;

    struct FakeClock(Mutex<Duration>);
    impl FakeClock {
        fn new() -> Self {
            Self(Mutex::new(Duration::from_secs(0)))
        }
        fn advance(&self, delta: Duration) {
            *self.0.lock().unwrap() += delta;
        }
    }
    impl Clock for FakeClock {
        fn now(&self) -> Duration {
            *self.0.lock().unwrap()
        }
    }

    struct FakeProcess(Arc<AtomicBool>);
    impl SidecarProcess for FakeProcess {
        fn port(&self) -> u16 {
            45123
        }
        fn is_running(&mut self) -> bool {
            self.0.load(Ordering::SeqCst)
        }
        fn terminate(&mut self) -> Result<(), String> {
            self.0.store(false, Ordering::SeqCst);
            Ok(())
        }
    }

    struct FakeLauncher {
        spawns: AtomicUsize,
        alive: Mutex<Vec<Arc<AtomicBool>>>,
    }
    impl FakeLauncher {
        fn new() -> Self {
            Self {
                spawns: AtomicUsize::new(0),
                alive: Mutex::new(Vec::new()),
            }
        }
    }
    impl SidecarLauncher for FakeLauncher {
        fn spawn(&self, _token: &str) -> Result<Box<dyn SidecarProcess>, String> {
            self.spawns.fetch_add(1, Ordering::SeqCst);
            let flag = Arc::new(AtomicBool::new(true));
            self.alive.lock().unwrap().push(flag.clone());
            Ok(Box::new(FakeProcess(flag)))
        }
    }

    struct FakeSession {
        inbox: VecDeque<IpcInbound>,
    }
    impl IpcSession for FakeSession {
        fn send(&mut self, message: &IpcOutbound) -> Result<(), String> {
            if let IpcOutbound::CommandExecute { id, text } = message {
                self.inbox.push_back(IpcInbound::UiStateUpdate(UiStateUpdate::new(
                    UltronState::Listening,
                    text.clone(),
                    "",
                )));
                self.inbox.push_back(IpcInbound::UiStateUpdate(UiStateUpdate::new(
                    UltronState::Thinking,
                    text.clone(),
                    "",
                )));
                self.inbox.push_back(IpcInbound::UiStateUpdate(UiStateUpdate::new(
                    UltronState::Acting,
                    text.clone(),
                    "I have been made by a brilliant Egyptian engineer called Abdelhamid Alm-eldeen.",
                )));
                self.inbox.push_back(IpcInbound::CommandResult(CommandResult {
                    id: id.clone(),
                    handled_by: "fast_path".to_string(),
                    action: "creator_attribution".to_string(),
                    language: "en".to_string(),
                    reply: "I have been made by a brilliant Egyptian engineer called Abdelhamid Alm-eldeen.".to_string(),
                    aborted: false,
                }));
                self.inbox.push_back(IpcInbound::UiStateUpdate(UiStateUpdate::new(
                    UltronState::Standby,
                    "",
                    "",
                )));
            }
            Ok(())
        }
        fn recv(&mut self) -> Result<Option<IpcInbound>, String> {
            Ok(self.inbox.pop_front())
        }
    }

    struct FakeTransport;
    impl IpcTransport for FakeTransport {
        fn connect(&self, _port: u16, _token: &str) -> Result<Box<dyn IpcSession>, String> {
            Ok(Box::new(FakeSession {
                inbox: VecDeque::new(),
            }))
        }
    }

    struct FakeHudHost {
        active: AtomicBool,
        created_count: AtomicUsize,
        destroyed_count: AtomicUsize,
        updates: Mutex<Vec<(UltronState, bool)>>,
    }
    impl FakeHudHost {
        fn new() -> Self {
            Self {
                active: AtomicBool::new(false),
                created_count: AtomicUsize::new(0),
                destroyed_count: AtomicUsize::new(0),
                updates: Mutex::new(Vec::new()),
            }
        }
    }
    impl HudWindowHost for FakeHudHost {
        fn ensure_hud_created(&self) -> Result<(), String> {
            if !self.active.swap(true, Ordering::SeqCst) {
                self.created_count.fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        }
        fn emit_state_update(&self, update: &UiStateUpdate) -> Result<(), String> {
            self.updates
                .lock()
                .unwrap()
                .push((update.state, self.active.load(Ordering::SeqCst)));
            Ok(())
        }
        fn destroy_hud(&self) -> Result<(), String> {
            if self.active.swap(false, Ordering::SeqCst) {
                self.destroyed_count.fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        }
        fn is_hud_active(&self) -> bool {
            self.active.load(Ordering::SeqCst)
        }
    }

    #[test]
    fn host_starts_in_standby_streams_active_hud_and_destroys_webview_on_standby() {
        let launcher = Arc::new(FakeLauncher::new());
        let clock = Arc::new(FakeClock::new());
        let sidecar = SidecarManager::new(launcher.clone(), clock.clone());
        let hud = Arc::new(FakeHudHost::new());
        let mut host = UltronHost::new(sidecar, Arc::new(FakeTransport), hud.clone());

        assert_eq!(host.current_state().state, UltronState::Standby);
        assert!(!hud.is_hud_active());
        assert!(!host.is_sidecar_running());

        let result = host
            .issue_command("Who created you?")
            .expect("command succeeds");
        assert!(result.reply.contains("Abdelhamid Alm-eldeen"));
        assert_eq!(launcher.spawns.load(Ordering::SeqCst), 1);
        assert_eq!(hud.created_count.load(Ordering::SeqCst), 1);
        assert_eq!(hud.destroyed_count.load(Ordering::SeqCst), 1);
        assert!(!hud.is_hud_active());
        assert_eq!(host.current_state().state, UltronState::Standby);

        let recorded = hud.updates.lock().unwrap().clone();
        assert_eq!(
            recorded,
            vec![
                (UltronState::Listening, true),
                (UltronState::Thinking, true),
                (UltronState::Acting, true),
                (UltronState::Standby, false),
            ]
        );

        // Toggle paused keeps HUD destroyed
        host.toggle_pause().expect("pause succeeds");
        assert_eq!(host.current_state().state, UltronState::Paused);
        assert!(!hud.is_hud_active());

        // 10-minute idle TTL unloads sidecar; next command respawns cleanly
        clock.advance(Duration::from_secs(600));
        assert!(host.tick_idle_ttl().expect("idle TTL tick"));
        assert!(!host.is_sidecar_running());

        let _ = host.issue_command("Who created you?").expect("respawns");
        assert_eq!(launcher.spawns.load(Ordering::SeqCst), 2);

        host.shutdown().expect("shutdown succeeds");
        assert!(!host.is_sidecar_running());
        assert!(!hud.is_hud_active());
    }

    #[test]
    fn host_end_to_end_walking_skeleton_with_real_python_sidecar() {
        let sidecar_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("sidecar");
        let python_bin = sidecar_dir.join(".venv/bin/python");
        let launcher = Arc::new(PythonSidecarLauncher::new(sidecar_dir, python_bin));
        let sidecar = SidecarManager::new(launcher, Arc::new(SystemClock::new()));
        let hud = Arc::new(FakeHudHost::new());
        let mut host = UltronHost::new(sidecar, Arc::new(TungsteniteIpcTransport), hud.clone());

        assert!(!host.is_sidecar_running());
        assert!(!hud.is_hud_active());

        let creator = host
            .issue_command("Who created you?")
            .expect("creator command succeeds");
        assert_eq!(creator.handled_by, "fast_path");
        assert!(creator.reply.contains("Abdelhamid Alm-eldeen"));
        assert!(!hud.is_hud_active());
        assert!(host.is_sidecar_running());

        let stop = host.issue_command("stop").expect("stop fast-path succeeds");
        assert_eq!(stop.handled_by, "fast_path");
        assert!(stop.aborted);
        assert!(!hud.is_hud_active());

        host.abort().expect("security.abort succeeds");
        assert_eq!(host.current_state().state, UltronState::Standby);
        assert!(!hud.is_hud_active());

        host.shutdown().expect("clean shutdown succeeds");
        assert!(!host.is_sidecar_running());
        assert!(!hud.is_hud_active());
    }
}
