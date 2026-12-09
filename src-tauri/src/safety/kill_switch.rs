use super::ptt::{HidEventSource, HidKeyEvent, HidKeyUsage, SafetyError};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub const HID_PAGE_KEYBOARD_OR_KEYPAD: u32 = 0x07;
pub const HID_USAGE_KEYBOARD_ESCAPE: u32 = 0x29;
pub const HID_USAGE_KEYBOARD_LEFT_SHIFT: u32 = 0xE1;
pub const HID_USAGE_KEYBOARD_LEFT_GUI: u32 = 0xE3;
pub const HID_USAGE_KEYBOARD_RIGHT_SHIFT: u32 = 0xE5;
pub const HID_USAGE_KEYBOARD_RIGHT_GUI: u32 = 0xE7;
pub const MACOS_VIRTUAL_KEY_ESCAPE: i64 = 0x35;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KillSwitchSource {
    CarbonGlobalHotkey,
    CgEventTapMirror,
    IoHidMirror,
}

pub trait GlobalHotkeyRegistrar {
    fn register_kill_switch(&mut self, hotkey: HotKey) -> Result<u32, SafetyError>;
    fn unregister_kill_switch(&mut self, hotkey: HotKey) -> Result<(), SafetyError>;
}

pub struct MainThreadGlobalHotkeyRegistrar {
    manager: GlobalHotKeyManager,
}

impl MainThreadGlobalHotkeyRegistrar {
    /// Must be called on the macOS main thread (`CarbonEvents` `RegisterEventHotKey`).
    /// Requires zero TCC permissions and continues firing under `EnableSecureEventInput()`.
    pub fn try_new_on_main_thread() -> Result<Self, SafetyError> {
        let manager = GlobalHotKeyManager::new()
            .map_err(|err| SafetyError::HidInit(format!("failed to create GlobalHotKeyManager: {err}")))?;
        Ok(Self { manager })
    }
}

impl GlobalHotkeyRegistrar for MainThreadGlobalHotkeyRegistrar {
    fn register_kill_switch(&mut self, hotkey: HotKey) -> Result<u32, SafetyError> {
        self.manager
            .register(hotkey)
            .map_err(|err| SafetyError::HidInit(format!("failed to register Kill Switch hotkey: {err}")))?;
        Ok(hotkey.id())
    }

    fn unregister_kill_switch(&mut self, hotkey: HotKey) -> Result<(), SafetyError> {
        self.manager
            .unregister(hotkey)
            .map_err(|err| SafetyError::HidInit(format!("failed to unregister Kill Switch hotkey: {err}")))
    }
}

pub fn is_cmd_shift_esc_hid_combo(held_keys: &HashSet<HidKeyUsage>) -> bool {
    let has_cmd = held_keys.contains(&HidKeyUsage {
        usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
        usage: HID_USAGE_KEYBOARD_LEFT_GUI,
    }) || held_keys.contains(&HidKeyUsage {
        usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
        usage: HID_USAGE_KEYBOARD_RIGHT_GUI,
    });
    let has_shift = held_keys.contains(&HidKeyUsage {
        usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
        usage: HID_USAGE_KEYBOARD_LEFT_SHIFT,
    }) || held_keys.contains(&HidKeyUsage {
        usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
        usage: HID_USAGE_KEYBOARD_RIGHT_SHIFT,
    });
    let has_esc = held_keys.contains(&HidKeyUsage {
        usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
        usage: HID_USAGE_KEYBOARD_ESCAPE,
    });
    has_cmd && has_shift && has_esc
}

#[derive(Clone)]
pub struct KillSwitchMonitor {
    hotkey: HotKey,
    hotkey_id: u32,
    on_trigger: Arc<dyn Fn(KillSwitchSource) + Send + Sync>,
    coalesce_state: Arc<Mutex<(Duration, Option<Instant>)>>,
}

impl KillSwitchMonitor {
    pub fn canonical_hotkey() -> HotKey {
        HotKey::new(Some(Modifiers::META | Modifiers::SHIFT), Code::Escape)
    }

    pub fn new_mirror_only(on_trigger: Arc<dyn Fn(KillSwitchSource) + Send + Sync>) -> Self {
        let hotkey = Self::canonical_hotkey();
        Self {
            hotkey_id: hotkey.id(),
            hotkey,
            on_trigger,
            coalesce_state: Arc::new(Mutex::new((Duration::ZERO, None))),
        }
    }

    pub fn register<R: GlobalHotkeyRegistrar>(
        registrar: &mut R,
        on_trigger: Arc<dyn Fn(KillSwitchSource) + Send + Sync>,
    ) -> Result<Self, SafetyError> {
        let hotkey = Self::canonical_hotkey();
        let hotkey_id = registrar.register_kill_switch(hotkey)?;
        Ok(Self {
            hotkey,
            hotkey_id,
            on_trigger,
            coalesce_state: Arc::new(Mutex::new((Duration::ZERO, None))),
        })
    }

    pub fn with_coalesce_window(self, window: Duration) -> Self {
        if let Ok(mut guard) = self.coalesce_state.lock() {
            guard.0 = window;
        }
        self
    }

    pub fn hotkey(&self) -> HotKey {
        self.hotkey
    }

    pub fn hotkey_id(&self) -> u32 {
        self.hotkey_id
    }

    pub fn trigger(&self, source: KillSwitchSource) -> bool {
        {
            let Ok(mut guard) = self.coalesce_state.lock() else {
                return false;
            };
            let (window, ref mut last) = *guard;
            if !window.is_zero() {
                let now = Instant::now();
                if let Some(prev) = *last {
                    if now.saturating_duration_since(prev) < window {
                        return false;
                    }
                }
                *last = Some(now);
            }
        }
        (self.on_trigger)(source);
        true
    }

    pub fn handle_carbon_event(&self, id: u32, pressed: bool) -> bool {
        if id == self.hotkey_id && pressed {
            return self.trigger(KillSwitchSource::CarbonGlobalHotkey);
        }
        false
    }

    /// Updates `held` with a physical HID key transition and returns `true` only on the
    /// rising edge when Cmd+Shift+Esc becomes held. Does not invoke `on_trigger`, so
    /// callers holding a mutex around `held` can drop their lock before calling `trigger`.
    pub fn detect_hid_combo_edge(held: &mut HashSet<HidKeyUsage>, event: HidKeyEvent) -> bool {
        if event.source != HidEventSource::PhysicalHid {
            return false;
        }
        let was_active = is_cmd_shift_esc_hid_combo(held);
        if event.pressed {
            held.insert(event.key);
        } else {
            held.remove(&event.key);
        }
        let is_active = is_cmd_shift_esc_hid_combo(held);
        !was_active && is_active
    }

    pub fn evaluate_hid_event(&self, held: &mut HashSet<HidKeyUsage>, event: HidKeyEvent) -> bool {
        if Self::detect_hid_combo_edge(held, event) {
            return self.trigger(KillSwitchSource::IoHidMirror);
        }
        false
    }
}

pub struct GlobalHotkeyWatcher {
    stop_flag: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    _registrar: MainThreadGlobalHotkeyRegistrar,
    hotkey: HotKey,
}

impl GlobalHotkeyWatcher {
    pub fn start_on_main_thread(
        on_trigger: Arc<dyn Fn(KillSwitchSource) + Send + Sync>,
    ) -> Result<(Self, KillSwitchMonitor), SafetyError> {
        let mut registrar = MainThreadGlobalHotkeyRegistrar::try_new_on_main_thread()?;
        let monitor = KillSwitchMonitor::register(&mut registrar, on_trigger)?;
        let watcher_monitor = monitor.clone();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let worker_stop = stop_flag.clone();
        let hotkey = monitor.hotkey();
        let worker = match thread::Builder::new()
            .name("ultron-kill-switch-carbon".to_string())
            .spawn(move || {
                let receiver = GlobalHotKeyEvent::receiver();
                while !worker_stop.load(Ordering::SeqCst) {
                    if let Ok(event) = receiver.recv_timeout(Duration::from_millis(50)) {
                        let pressed = event.state == HotKeyState::Pressed;
                        watcher_monitor.handle_carbon_event(event.id, pressed);
                    }
                }
            }) {
            Ok(thread) => thread,
            Err(err) => {
                let _ = registrar.unregister_kill_switch(hotkey);
                return Err(SafetyError::HidInit(format!(
                    "failed to spawn Kill Switch thread: {err}"
                )));
            }
        };

        Ok((
            Self {
                stop_flag,
                worker: Some(worker),
                _registrar: registrar,
                hotkey,
            },
            monitor,
        ))
    }
}

impl Drop for GlobalHotkeyWatcher {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        let _ = self._registrar.unregister_kill_switch(self.hotkey);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeRegistrar {
        registered: Vec<HotKey>,
        fail_register: bool,
    }

    impl GlobalHotkeyRegistrar for FakeRegistrar {
        fn register_kill_switch(&mut self, hotkey: HotKey) -> Result<u32, SafetyError> {
            if self.fail_register {
                return Err(SafetyError::HidInit(
                    "Carbon RegisterEventHotKey failed".to_string(),
                ));
            }
            self.registered.push(hotkey);
            Ok(hotkey.id())
        }

        fn unregister_kill_switch(&mut self, _hotkey: HotKey) -> Result<(), SafetyError> {
            Ok(())
        }
    }

    #[test]
    fn kill_switch_registers_cmd_shift_esc_without_tcc_and_triggers_from_carbon_and_hid_mirror() {
        let mut registrar = FakeRegistrar {
            registered: Vec::new(),
            fail_register: false,
        };
        let triggers = Arc::new(AtomicUsize::new(0));
        let cb_triggers = triggers.clone();
        let monitor = KillSwitchMonitor::register(
            &mut registrar,
            Arc::new(move |_src| {
                cb_triggers.fetch_add(1, Ordering::SeqCst);
            }),
        )
        .expect("register kill switch");

        assert_eq!(registrar.registered, vec![KillSwitchMonitor::canonical_hotkey()]);
        assert_eq!(monitor.hotkey().mods, Modifiers::META | Modifiers::SHIFT);
        assert_eq!(monitor.hotkey().key, Code::Escape);

        // Carbon RegisterEventHotKey press triggers Kill Switch; release or wrong ID does not
        assert!(monitor.handle_carbon_event(monitor.hotkey_id(), true));
        assert!(!monitor.handle_carbon_event(monitor.hotkey_id(), false));
        assert!(!monitor.handle_carbon_event(monitor.hotkey_id().wrapping_add(1), true));
        assert_eq!(triggers.load(Ordering::SeqCst), 1);

        // IOHIDManager mirror triggers on physical Cmd+Shift+Esc (ignores synthetic)
        let mut held = HashSet::new();
        let cmd = HidKeyUsage {
            usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
            usage: HID_USAGE_KEYBOARD_LEFT_GUI,
        };
        let shift = HidKeyUsage {
            usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
            usage: HID_USAGE_KEYBOARD_LEFT_SHIFT,
        };
        let esc = HidKeyUsage {
            usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
            usage: HID_USAGE_KEYBOARD_ESCAPE,
        };

        assert!(!monitor.evaluate_hid_event(
            &mut held,
            HidKeyEvent {
                key: cmd,
                pressed: true,
                source: HidEventSource::PhysicalHid,
            }
        ));
        assert!(!monitor.evaluate_hid_event(
            &mut held,
            HidKeyEvent {
                key: shift,
                pressed: true,
                source: HidEventSource::PhysicalHid,
            }
        ));
        assert!(monitor.evaluate_hid_event(
            &mut held,
            HidKeyEvent {
                key: esc,
                pressed: true,
                source: HidEventSource::PhysicalHid,
            }
        ));
        assert_eq!(triggers.load(Ordering::SeqCst), 2);

        // Coalesce window prevents mirror storms across Carbon, CGEventTap, and IOHID
        let coalesced_triggers = Arc::new(AtomicUsize::new(0));
        let c_cb = coalesced_triggers.clone();
        let coalesced = KillSwitchMonitor::new_mirror_only(Arc::new(move |_| {
            c_cb.fetch_add(1, Ordering::SeqCst);
        }))
        .with_coalesce_window(Duration::from_millis(250));
        assert!(coalesced.trigger(KillSwitchSource::CarbonGlobalHotkey));
        assert!(!coalesced.trigger(KillSwitchSource::CgEventTapMirror));
        assert!(!coalesced.trigger(KillSwitchSource::IoHidMirror));
        assert_eq!(coalesced_triggers.load(Ordering::SeqCst), 1);

        // Registration error propagates without panic
        let mut failing_registrar = FakeRegistrar {
            registered: Vec::new(),
            fail_register: true,
        };
        assert!(KillSwitchMonitor::register(&mut failing_registrar, Arc::new(|_| {})).is_err());
    }
}
