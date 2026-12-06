use crate::ipc::{
    CommandResult, IpcError, IpcInbound, IpcOutbound, IpcReceiver, IpcSender, IpcTransport,
    UiStateUpdate, UltronState,
};
use crate::sidecar::{SidecarError, SidecarManager};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostError {
    Sidecar(SidecarError),
    Ipc(IpcError),
    Hud(String),
    Protocol(String),
    LockPoisoned,
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sidecar(err) => write!(f, "{err}"),
            Self::Ipc(err) => write!(f, "{err}"),
            Self::Hud(msg) => write!(f, "HUD error: {msg}"),
            Self::Protocol(msg) => write!(f, "IPC protocol error: {msg}"),
            Self::LockPoisoned => write!(f, "host lock poisoned"),
        }
    }
}

impl std::error::Error for HostError {}

impl From<SidecarError> for HostError {
    fn from(err: SidecarError) -> Self {
        Self::Sidecar(err)
    }
}

impl From<IpcError> for HostError {
    fn from(err: IpcError) -> Self {
        Self::Ipc(err)
    }
}

impl From<HostError> for String {
    fn from(err: HostError) -> Self {
        err.to_string()
    }
}

pub trait HudWindowHost: Send + Sync {
    fn ensure_hud_created(&self) -> Result<(), String>;
    fn emit_state_update(&self, update: &UiStateUpdate) -> Result<(), String>;
    fn destroy_hud(&self) -> Result<(), String>;
    fn is_hud_active(&self) -> bool;
}

pub struct UltronHost {
    sidecar: Mutex<SidecarManager>,
    command_gate: Mutex<()>,
    transport: Arc<dyn IpcTransport>,
    hud: Arc<dyn HudWindowHost>,
    session_sender: Mutex<Option<Arc<dyn IpcSender>>>,
    session_receiver: Mutex<Option<Box<dyn IpcReceiver>>>,
    latest_state: Mutex<UiStateUpdate>,
    abort_signal: (Mutex<bool>, Condvar),
    standby_linger: Duration,
    next_command_seq: AtomicU64,
}

impl UltronHost {
    pub fn new(
        sidecar: SidecarManager,
        transport: Arc<dyn IpcTransport>,
        hud: Arc<dyn HudWindowHost>,
    ) -> Self {
        Self::with_standby_linger(sidecar, transport, hud, Duration::ZERO)
    }

    pub fn with_standby_linger(
        sidecar: SidecarManager,
        transport: Arc<dyn IpcTransport>,
        hud: Arc<dyn HudWindowHost>,
        standby_linger: Duration,
    ) -> Self {
        Self {
            sidecar: Mutex::new(sidecar),
            command_gate: Mutex::new(()),
            transport,
            hud,
            session_sender: Mutex::new(None),
            session_receiver: Mutex::new(None),
            latest_state: Mutex::new(UiStateUpdate::new(UltronState::Standby, "", "")),
            abort_signal: (Mutex::new(false), Condvar::new()),
            standby_linger,
            next_command_seq: AtomicU64::new(1),
        }
    }

    pub fn current_state(&self) -> UiStateUpdate {
        self.latest_state
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| UiStateUpdate::new(UltronState::Standby, "", ""))
    }

    pub fn is_sidecar_running(&self) -> bool {
        self.sidecar
            .lock()
            .map(|mut guard| guard.is_running())
            .unwrap_or(false)
    }

    pub fn issue_command(&self, text: &str) -> Result<CommandResult, HostError> {
        let _cmd_guard = self
            .command_gate
            .lock()
            .map_err(|_| HostError::LockPoisoned)?;

        {
            let mut flag = self
                .abort_signal
                .0
                .lock()
                .map_err(|_| HostError::LockPoisoned)?;
            *flag = false;
        }

        self.ensure_connected()?;

        let cmd_id = format!(
            "cmd-{}",
            self.next_command_seq.fetch_add(1, Ordering::SeqCst)
        );
        let sender = self
            .session_sender
            .lock()
            .map_err(|_| HostError::LockPoisoned)?
            .clone()
            .ok_or_else(|| HostError::Protocol("IPC sender unavailable".to_string()))?;
        let mut receiver = self
            .session_receiver
            .lock()
            .map_err(|_| HostError::LockPoisoned)?
            .take()
            .ok_or_else(|| HostError::Protocol("IPC receiver unavailable".to_string()))?;

        let outcome = self.run_command_session(&*sender, &mut *receiver, &cmd_id, text);
        match outcome {
            Ok((result, eof)) => {
                if !eof {
                    if let Ok(mut rx_guard) = self.session_receiver.lock() {
                        *rx_guard = Some(receiver);
                    }
                } else {
                    self.clear_session();
                }
                if let Ok(mut sc) = self.sidecar.lock() {
                    sc.touch();
                }
                Ok(result)
            }
            Err(err) => {
                self.clear_session();
                let _ = self.reset_to_standby();
                Err(err)
            }
        }
    }

    fn run_command_session(
        &self,
        sender: &dyn IpcSender,
        receiver: &mut dyn IpcReceiver,
        cmd_id: &str,
        text: &str,
    ) -> Result<(CommandResult, bool), HostError> {
        sender.send(&IpcOutbound::CommandExecute {
            id: cmd_id.to_string(),
            text: text.to_string(),
        })?;

        let mut command_result: Option<CommandResult> = None;
        let mut deferred_resting_update: Option<UiStateUpdate> = None;
        let mut eof = false;

        loop {
            let Some(msg) = receiver.recv()? else {
                eof = true;
                break;
            };

            match msg {
                IpcInbound::UiStateUpdate(update) => {
                    if update.state.is_active() {
                        if !self.is_aborted() {
                            self.apply_hud_state_update(update)?;
                        }
                    } else {
                        deferred_resting_update = Some(update);
                        if command_result.is_some() {
                            break;
                        }
                    }
                }
                IpcInbound::CommandResult(result) => {
                    command_result = Some(result);
                    if deferred_resting_update.is_some() {
                        break;
                    }
                }
            }
        }

        let result = command_result.ok_or_else(|| {
            HostError::Protocol(format!("sidecar closed before completing {cmd_id}"))
        })?;

        if !result.aborted && self.standby_linger > Duration::ZERO && !self.is_aborted() {
            self.wait_interruptible_linger(self.standby_linger);
        }

        let final_update = deferred_resting_update
            .unwrap_or_else(|| UiStateUpdate::new(UltronState::Standby, "", ""));
        self.apply_hud_state_update(final_update)?;

        Ok((result, eof))
    }

    pub fn toggle_pause(&self) -> Result<UltronState, HostError> {
        let next = {
            let current = self.current_state();
            match current.state {
                UltronState::Paused => UltronState::Standby,
                _ => UltronState::Paused,
            }
        };
        let update = UiStateUpdate::new(next, "", "");
        self.apply_hud_state_update(update)?;
        Ok(next)
    }

    pub fn abort(&self) -> Result<(), HostError> {
        {
            let mut flag = self
                .abort_signal
                .0
                .lock()
                .map_err(|_| HostError::LockPoisoned)?;
            *flag = true;
            self.abort_signal.1.notify_all();
        }

        let sender = self
            .session_sender
            .lock()
            .map_err(|_| HostError::LockPoisoned)?
            .clone();

        if let Some(sender) = sender {
            let _ = sender.send(&IpcOutbound::SecurityAbort {
                id: format!(
                    "abort-{}",
                    self.next_command_seq.fetch_add(1, Ordering::SeqCst)
                ),
                reason: "host_abort".to_string(),
            });

            // If no command is currently holding command_gate, drain the abort ack
            // frames immediately so the socket stays clean for the next command.
            if let Ok(_cmd_guard) = self.command_gate.try_lock() {
                if let Ok(mut rx_guard) = self.session_receiver.lock() {
                    if let Some(receiver) = rx_guard.as_mut() {
                        drain_abort_ack(&mut **receiver);
                    }
                }
            }
        }

        self.reset_to_standby()
    }

    pub fn tick_idle_ttl(&self) -> Result<bool, HostError> {
        let Ok(_cmd_guard) = self.command_gate.try_lock() else {
            return Ok(false);
        };
        let evicted = self
            .sidecar
            .lock()
            .map_err(|_| HostError::LockPoisoned)?
            .evict_if_idle()?;
        if evicted {
            self.clear_session();
        }
        Ok(evicted)
    }

    pub fn shutdown(&self) -> Result<(), HostError> {
        if let Ok(mut flag) = self.abort_signal.0.lock() {
            *flag = true;
            self.abort_signal.1.notify_all();
        }
        self.clear_session();
        let hud_res = self.reset_to_standby();
        let sidecar_res = self
            .sidecar
            .lock()
            .map_err(|_| HostError::LockPoisoned)?
            .shutdown()
            .map_err(HostError::from);
        hud_res.and(sidecar_res)
    }

    fn ensure_connected(&self) -> Result<(), HostError> {
        let (was_running, endpoint) = {
            let mut sc = self.sidecar.lock().map_err(|_| HostError::LockPoisoned)?;
            let was_running = sc.is_running();
            let endpoint = sc.ensure_started()?;
            (was_running, endpoint)
        };

        let needs_connect = !was_running
            || self
                .session_sender
                .lock()
                .map_err(|_| HostError::LockPoisoned)?
                .is_none()
            || self
                .session_receiver
                .lock()
                .map_err(|_| HostError::LockPoisoned)?
                .is_none();

        if needs_connect {
            let (sender, receiver) = self.transport.connect(endpoint.port, &endpoint.token)?;
            *self
                .session_sender
                .lock()
                .map_err(|_| HostError::LockPoisoned)? = Some(sender);
            *self
                .session_receiver
                .lock()
                .map_err(|_| HostError::LockPoisoned)? = Some(receiver);
        }
        Ok(())
    }

    fn clear_session(&self) {
        if let Ok(mut tx) = self.session_sender.lock() {
            *tx = None;
        }
        if let Ok(mut rx) = self.session_receiver.lock() {
            *rx = None;
        }
    }

    fn is_aborted(&self) -> bool {
        self.abort_signal
            .0
            .lock()
            .map(|guard| *guard)
            .unwrap_or(false)
    }

    fn wait_interruptible_linger(&self, duration: Duration) {
        if let Ok(guard) = self.abort_signal.0.lock() {
            if !*guard {
                let _ = self.abort_signal.1.wait_timeout(guard, duration);
            }
        }
    }

    fn reset_to_standby(&self) -> Result<(), HostError> {
        self.apply_hud_state_update(UiStateUpdate::new(UltronState::Standby, "", ""))
    }

    fn apply_hud_state_update(&self, update: UiStateUpdate) -> Result<(), HostError> {
        {
            let mut guard = self
                .latest_state
                .lock()
                .map_err(|_| HostError::LockPoisoned)?;
            *guard = update.clone();
        }
        if update.state.is_active() {
            self.hud.ensure_hud_created().map_err(HostError::Hud)?;
        } else {
            self.hud.destroy_hud().map_err(HostError::Hud)?;
        }
        self.hud
            .emit_state_update(&update)
            .map_err(HostError::Hud)
    }
}

fn drain_abort_ack(receiver: &mut dyn IpcReceiver) {
    let mut saw_standby = false;
    let mut saw_result = false;
    while let Ok(Some(msg)) = receiver.recv() {
        match msg {
            IpcInbound::UiStateUpdate(update) => {
                if !update.state.is_active() {
                    saw_standby = true;
                }
            }
            IpcInbound::CommandResult(_) => {
                saw_result = true;
            }
        }
        if saw_standby && saw_result {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::{IpcConnection, TungsteniteIpcTransport};
    use crate::sidecar::test_support::{dev_sidecar_launcher, FakeClock, FakeLauncher};
    use crate::sidecar::{SidecarManager, SystemClock};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc;

    struct FakeChannelPair {
        outbound: Arc<Mutex<Vec<IpcOutbound>>>,
        inbound_tx: mpsc::Sender<Result<Option<IpcInbound>, IpcError>>,
        inbound_rx: mpsc::Receiver<Result<Option<IpcInbound>, IpcError>>,
        manual_mode: bool,
    }

    struct FakeSender {
        outbound: Arc<Mutex<Vec<IpcOutbound>>>,
        inbound_tx: mpsc::Sender<Result<Option<IpcInbound>, IpcError>>,
        manual_mode: bool,
    }

    impl IpcSender for FakeSender {
        fn send(&self, message: &IpcOutbound) -> Result<(), IpcError> {
            self.outbound.lock().unwrap().push(message.clone());
            if self.manual_mode {
                if let IpcOutbound::SecurityAbort { id, .. } = message {
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(
                        UiStateUpdate::new(UltronState::Standby, "", "Aborted"),
                    ))));
                    let _ = self.inbound_tx.send(Ok(Some(IpcInbound::CommandResult(
                        CommandResult {
                            id: id.clone(),
                            handled_by: "fast_path".to_string(),
                            action: "abort".to_string(),
                            language: "en".to_string(),
                            reply: "Stopped.".to_string(),
                            aborted: true,
                        },
                    ))));
                }
                return Ok(());
            }

            if let IpcOutbound::CommandExecute { id, text } = message {
                let _ = self.inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(
                    UiStateUpdate::new(UltronState::Listening, text.clone(), ""),
                ))));
                let _ = self.inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(
                    UiStateUpdate::new(UltronState::Thinking, text.clone(), ""),
                ))));
                let _ = self.inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(
                    UiStateUpdate::new(
                        UltronState::Acting,
                        text.clone(),
                        "I have been made by a brilliant Egyptian engineer called Abdelhamid Alm-eldeen.",
                    ),
                ))));
                let _ = self.inbound_tx.send(Ok(Some(IpcInbound::CommandResult(
                    CommandResult {
                        id: id.clone(),
                        handled_by: "fast_path".to_string(),
                        action: "creator_attribution".to_string(),
                        language: "en".to_string(),
                        reply: "I have been made by a brilliant Egyptian engineer called Abdelhamid Alm-eldeen.".to_string(),
                        aborted: false,
                    },
                ))));
                let _ = self.inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(
                    UiStateUpdate::new(UltronState::Standby, "", ""),
                ))));
            } else if let IpcOutbound::SecurityAbort { id, .. } = message {
                let _ = self.inbound_tx.send(Ok(Some(IpcInbound::UiStateUpdate(
                    UiStateUpdate::new(UltronState::Standby, "", "Aborted"),
                ))));
                let _ = self.inbound_tx.send(Ok(Some(IpcInbound::CommandResult(
                    CommandResult {
                        id: id.clone(),
                        handled_by: "fast_path".to_string(),
                        action: "abort".to_string(),
                        language: "en".to_string(),
                        reply: "Stopped.".to_string(),
                        aborted: true,
                    },
                ))));
            }
            Ok(())
        }
    }

    struct FakeReceiver {
        inbound_rx: mpsc::Receiver<Result<Option<IpcInbound>, IpcError>>,
    }

    impl IpcReceiver for FakeReceiver {
        fn recv(&mut self) -> Result<Option<IpcInbound>, IpcError> {
            match self.inbound_rx.recv() {
                Ok(v) => v,
                Err(_) => Ok(None),
            }
        }
    }

    type ManualChannelSetup = (
        FakeTransport,
        mpsc::Sender<Result<Option<IpcInbound>, IpcError>>,
        Arc<Mutex<Vec<IpcOutbound>>>,
    );

    struct FakeTransport {
        next_pair: Mutex<Option<FakeChannelPair>>,
    }

    impl FakeTransport {
        fn auto() -> Self {
            Self {
                next_pair: Mutex::new(None),
            }
        }

        fn with_manual_channel() -> ManualChannelSetup {
            let (tx, rx) = mpsc::channel();
            let outbound = Arc::new(Mutex::new(Vec::new()));
            let pair = FakeChannelPair {
                outbound: outbound.clone(),
                inbound_tx: tx.clone(),
                inbound_rx: rx,
                manual_mode: true,
            };
            (
                Self {
                    next_pair: Mutex::new(Some(pair)),
                },
                tx,
                outbound,
            )
        }
    }

    impl IpcTransport for FakeTransport {
        fn connect(&self, _port: u16, _token: &str) -> Result<IpcConnection, IpcError> {
            if let Some(pair) = self.next_pair.lock().unwrap().take() {
                return Ok((
                    Arc::new(FakeSender {
                        outbound: pair.outbound,
                        inbound_tx: pair.inbound_tx,
                        manual_mode: pair.manual_mode,
                    }),
                    Box::new(FakeReceiver {
                        inbound_rx: pair.inbound_rx,
                    }),
                ));
            }
            let (tx, rx) = mpsc::channel();
            Ok((
                Arc::new(FakeSender {
                    outbound: Arc::new(Mutex::new(Vec::new())),
                    inbound_tx: tx,
                    manual_mode: false,
                }),
                Box::new(FakeReceiver { inbound_rx: rx }),
            ))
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
        let host = UltronHost::new(sidecar, Arc::new(FakeTransport::auto()), hud.clone());

        assert_eq!(host.current_state().state, UltronState::Standby);
        assert!(!hud.is_hud_active());
        assert!(!host.is_sidecar_running());

        let result = host
            .issue_command("Who created you?")
            .expect("command succeeds");
        assert!(result.reply.contains("Abdelhamid Alm-eldeen"));
        assert_eq!(launcher.spawn_count(), 1);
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

        host.toggle_pause().expect("pause succeeds");
        assert_eq!(host.current_state().state, UltronState::Paused);
        assert!(!hud.is_hud_active());

        clock.advance(Duration::from_secs(600));
        assert!(host.tick_idle_ttl().expect("idle TTL tick"));
        assert!(!host.is_sidecar_running());

        let _ = host.issue_command("Who created you?").expect("respawns");
        assert_eq!(launcher.spawn_count(), 2);

        host.shutdown().expect("shutdown succeeds");
        assert!(!host.is_sidecar_running());
        assert!(!hud.is_hud_active());
    }

    #[test]
    fn abort_executes_immediately_while_command_is_in_flight() {
        let launcher = Arc::new(FakeLauncher::new());
        let clock = Arc::new(FakeClock::new());
        let sidecar = SidecarManager::new(launcher, clock);
        let (transport, inbound_tx, outbound) = FakeTransport::with_manual_channel();
        let hud = Arc::new(FakeHudHost::new());
        let host = Arc::new(UltronHost::new(sidecar, Arc::new(transport), hud.clone()));

        let worker_host = host.clone();
        let handle = std::thread::spawn(move || worker_host.issue_command("long command"));

        // Push Listening so the HUD is created while command remains blocked waiting on recv()
        inbound_tx
            .send(Ok(Some(IpcInbound::UiStateUpdate(UiStateUpdate::new(
                UltronState::Listening,
                "long command",
                "",
            )))))
            .unwrap();

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !hud.is_hud_active() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(hud.is_hud_active());

        // Abort must NOT block on issue_command's command_gate
        host.abort().expect("abort succeeds concurrently");
        assert!(!hud.is_hud_active());
        assert_eq!(host.current_state().state, UltronState::Standby);

        let sent = outbound.lock().unwrap().clone();
        assert!(sent
            .iter()
            .any(|msg| matches!(msg, IpcOutbound::SecurityAbort { .. })));

        let cmd_result = handle.join().unwrap().expect("in-flight command resolves");
        assert!(cmd_result.aborted);
    }

    #[test]
    fn error_or_disconnect_mid_command_destroys_hud_and_resets_to_standby() {
        let launcher = Arc::new(FakeLauncher::new());
        let clock = Arc::new(FakeClock::new());
        let sidecar = SidecarManager::new(launcher, clock);
        let (transport, inbound_tx, _outbound) = FakeTransport::with_manual_channel();
        let hud = Arc::new(FakeHudHost::new());
        let host = UltronHost::new(sidecar, Arc::new(transport), hud.clone());

        inbound_tx
            .send(Ok(Some(IpcInbound::UiStateUpdate(UiStateUpdate::new(
                UltronState::Listening,
                "partial",
                "",
            )))))
            .unwrap();
        inbound_tx.send(Ok(None)).unwrap();

        let err = host
            .issue_command("partial")
            .expect_err("disconnect mid-command must return error");
        assert!(matches!(err, HostError::Protocol(_)));
        assert!(!hud.is_hud_active());
        assert_eq!(host.current_state().state, UltronState::Standby);
    }

    #[test]
    fn standby_linger_keeps_hud_visible_and_wakes_immediately_on_abort() {
        let launcher = Arc::new(FakeLauncher::new());
        let clock = Arc::new(FakeClock::new());
        let sidecar = SidecarManager::new(launcher, clock);
        let hud = Arc::new(FakeHudHost::new());
        let host = Arc::new(UltronHost::with_standby_linger(
            sidecar,
            Arc::new(FakeTransport::auto()),
            hud.clone(),
            Duration::from_secs(5),
        ));

        let worker = host.clone();
        let handle = std::thread::spawn(move || worker.issue_command("Who created you?"));

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while host.current_state().state != UltronState::Acting
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(host.current_state().state, UltronState::Acting);
        assert!(hud.is_hud_active());

        let started_abort = std::time::Instant::now();
        host.abort().expect("abort interrupts linger");
        assert!(started_abort.elapsed() < Duration::from_secs(1));
        assert!(!hud.is_hud_active());

        let result = handle.join().unwrap().expect("command completes");
        assert!(result.reply.contains("Abdelhamid Alm-eldeen"));
        assert!(!hud.is_hud_active());
    }

    #[test]
    fn host_end_to_end_walking_skeleton_with_real_python_sidecar() {
        let launcher = Arc::new(dev_sidecar_launcher());
        let sidecar = SidecarManager::new(launcher, Arc::new(SystemClock::new()));
        let hud = Arc::new(FakeHudHost::new());
        let host = UltronHost::new(sidecar, Arc::new(TungsteniteIpcTransport), hud.clone());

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
