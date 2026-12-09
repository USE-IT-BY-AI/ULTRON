use super::kill_switch::KillSwitchMonitor;
use std::collections::HashSet;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub const HID_PAGE_KEYBOARD_OR_KEYPAD: u32 = 0x07;
pub const HID_USAGE_KEYBOARD_RIGHT_ALT: u32 = 0xE6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SafetyError {
    InputMonitoringDenied,
    HidInit(String),
}

impl fmt::Display for SafetyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputMonitoringDenied => write!(
                f,
                "macOS Input Monitoring permission is required for hardware Push-to-Talk"
            ),
            Self::HidInit(msg) => write!(f, "failed to initialize HID monitor: {msg}"),
        }
    }
}

impl std::error::Error for SafetyError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HidEventSource {
    PhysicalHid,
    SyntheticCgEvent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HidKeyUsage {
    pub usage_page: u32,
    pub usage: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HidKeyEvent {
    pub key: HidKeyUsage,
    pub pressed: bool,
    pub source: HidEventSource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushToTalkHotkey {
    pub keys: Vec<HidKeyUsage>,
}

impl PushToTalkHotkey {
    pub fn single(key: HidKeyUsage) -> Self {
        Self { keys: vec![key] }
    }

    pub fn combo(keys: Vec<HidKeyUsage>) -> Self {
        if keys.is_empty() {
            Self::default()
        } else {
            Self { keys }
        }
    }
}

impl Default for PushToTalkHotkey {
    fn default() -> Self {
        Self::single(HidKeyUsage {
            usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
            usage: HID_USAGE_KEYBOARD_RIGHT_ALT,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushToTalkEvent {
    Pressed,
    Released,
}

pub type HidEventCallback = Arc<dyn Fn(HidKeyEvent) + Send + Sync>;

pub trait HidListenerHandle: Send {}

pub trait HidInputAdapter: Send + Sync {
    fn start_keyboard_listener(
        &self,
        on_event: HidEventCallback,
    ) -> Result<Box<dyn HidListenerHandle>, SafetyError>;
}

pub struct PushToTalkMonitor {
    _handle: Box<dyn HidListenerHandle>,
}

struct PushToTalkState {
    hotkey: PushToTalkHotkey,
    held_keys: Mutex<HashSet<HidKeyUsage>>,
    pressed: AtomicBool,
    kill_switch: Option<KillSwitchMonitor>,
}

impl PushToTalkState {
    fn evaluate(&self, event: HidKeyEvent) -> Option<PushToTalkEvent> {
        if event.source != HidEventSource::PhysicalHid {
            return None;
        }

        let (all_held, kill_switch_edge) = {
            let Ok(mut held) = self.held_keys.lock() else {
                return None;
            };
            // Evaluate Kill Switch edge using the same physical `held` set before releasing lock.
            let ks_edge = self.kill_switch.is_some()
                && KillSwitchMonitor::detect_hid_combo_edge(&mut held, event);
            if self.kill_switch.is_none() {
                if event.pressed {
                    held.insert(event.key);
                } else {
                    held.remove(&event.key);
                }
            }
            let all_held = self.hotkey.keys.iter().all(|k| held.contains(k));
            (all_held, ks_edge)
        };

        if kill_switch_edge {
            if let Some(ref ks) = self.kill_switch {
                ks.trigger(crate::safety::kill_switch::KillSwitchSource::IoHidMirror);
            }
        }

        if all_held {
            if !self.pressed.swap(true, Ordering::SeqCst) {
                return Some(PushToTalkEvent::Pressed);
            }
        } else if self.pressed.swap(false, Ordering::SeqCst) {
            return Some(PushToTalkEvent::Released);
        }
        None
    }
}

impl PushToTalkMonitor {
    #[cfg(test)]
    pub fn start(
        adapter: &dyn HidInputAdapter,
        hotkey: PushToTalkHotkey,
        on_ptt: impl Fn(PushToTalkEvent) + Send + Sync + 'static,
    ) -> Result<Self, SafetyError> {
        Self::start_with_kill_switch(adapter, hotkey, None, on_ptt)
    }

    pub fn start_with_kill_switch(
        adapter: &dyn HidInputAdapter,
        hotkey: PushToTalkHotkey,
        kill_switch: Option<KillSwitchMonitor>,
        on_ptt: impl Fn(PushToTalkEvent) + Send + Sync + 'static,
    ) -> Result<Self, SafetyError> {
        let state = Arc::new(PushToTalkState {
            hotkey,
            held_keys: Mutex::new(HashSet::new()),
            pressed: AtomicBool::new(false),
            kill_switch,
        });
        let cb_state = state.clone();
        let handle = adapter.start_keyboard_listener(Arc::new(move |ev| {
            if let Some(ptt_ev) = cb_state.evaluate(ev) {
                on_ptt(ptt_ev);
            }
        }))?;
        Ok(Self { _handle: handle })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeHidHandle;
    impl HidListenerHandle for FakeHidHandle {}

    struct FakeHidAdapter {
        callback: Mutex<Option<HidEventCallback>>,
    }

    impl FakeHidAdapter {
        fn new() -> Self {
            Self {
                callback: Mutex::new(None),
            }
        }

        fn emit(&self, ev: HidKeyEvent) {
            if let Some(cb) = self.callback.lock().unwrap().as_ref() {
                cb(ev);
            }
        }
    }

    impl HidInputAdapter for FakeHidAdapter {
        fn start_keyboard_listener(
            &self,
            on_event: HidEventCallback,
        ) -> Result<Box<dyn HidListenerHandle>, SafetyError> {
            *self.callback.lock().unwrap() = Some(on_event);
            Ok(Box::new(FakeHidHandle))
        }
    }

    #[test]
    fn ptt_accepts_physical_hid_hotkey_and_rejects_synthetic_cgevent_enigo_events() {
        let adapter = FakeHidAdapter::new();
        let events = Arc::new(Mutex::new(Vec::new()));
        let events_cb = events.clone();

        let _monitor = PushToTalkMonitor::start(&adapter, PushToTalkHotkey::default(), move |ev| {
            events_cb.lock().unwrap().push(ev);
        })
        .expect("start PTT monitor");

        let right_alt = HidKeyUsage {
            usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
            usage: HID_USAGE_KEYBOARD_RIGHT_ALT,
        };

        // Synthetic CGEvent/enigo key down/up must be deterministically rejected
        adapter.emit(HidKeyEvent {
            key: right_alt,
            pressed: true,
            source: HidEventSource::SyntheticCgEvent,
        });
        adapter.emit(HidKeyEvent {
            key: right_alt,
            pressed: false,
            source: HidEventSource::SyntheticCgEvent,
        });
        assert!(events.lock().unwrap().is_empty());

        // Unrelated physical key is ignored
        adapter.emit(HidKeyEvent {
            key: HidKeyUsage {
                usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
                usage: 0x04,
            },
            pressed: true,
            source: HidEventSource::PhysicalHid,
        });
        assert!(events.lock().unwrap().is_empty());

        // Physical PTT key hold + repeat + release emits single Pressed and Released
        adapter.emit(HidKeyEvent {
            key: right_alt,
            pressed: true,
            source: HidEventSource::PhysicalHid,
        });
        adapter.emit(HidKeyEvent {
            key: right_alt,
            pressed: true,
            source: HidEventSource::PhysicalHid,
        });
        adapter.emit(HidKeyEvent {
            key: right_alt,
            pressed: false,
            source: HidEventSource::PhysicalHid,
        });
        assert_eq!(
            *events.lock().unwrap(),
            vec![PushToTalkEvent::Pressed, PushToTalkEvent::Released]
        );
    }

    #[test]
    fn ptt_supports_physical_key_combinations_and_releases_when_any_key_lifted() {
        let adapter = FakeHidAdapter::new();
        let events = Arc::new(Mutex::new(Vec::new()));
        let events_cb = events.clone();

        let rctrl = HidKeyUsage {
            usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
            usage: 0xE4,
        };
        let space = HidKeyUsage {
            usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
            usage: 0x2C,
        };

        let combo = PushToTalkHotkey::combo(vec![rctrl, space]);
        let _monitor = PushToTalkMonitor::start(&adapter, combo, move |ev| {
            events_cb.lock().unwrap().push(ev);
        })
        .expect("start combo PTT monitor");

        // Pressing only first key does not activate PTT
        adapter.emit(HidKeyEvent {
            key: rctrl,
            pressed: true,
            source: HidEventSource::PhysicalHid,
        });
        assert!(events.lock().unwrap().is_empty());

        // Synthetic second key must NOT complete the physical chord
        adapter.emit(HidKeyEvent {
            key: space,
            pressed: true,
            source: HidEventSource::SyntheticCgEvent,
        });
        assert!(events.lock().unwrap().is_empty());

        // Physical second key activates Pressed; lifting either emits Released
        adapter.emit(HidKeyEvent {
            key: space,
            pressed: true,
            source: HidEventSource::PhysicalHid,
        });
        adapter.emit(HidKeyEvent {
            key: space,
            pressed: false,
            source: HidEventSource::PhysicalHid,
        });
        assert_eq!(
            *events.lock().unwrap(),
            vec![PushToTalkEvent::Pressed, PushToTalkEvent::Released]
        );
    }
}
