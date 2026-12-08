use std::collections::HashSet;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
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
    pub usage_page: u32,
    pub usage: u32,
    pub pressed: bool,
    pub source: HidEventSource,
}

impl HidKeyEvent {
    pub fn key_usage(self) -> HidKeyUsage {
        HidKeyUsage {
            usage_page: self.usage_page,
            usage: self.usage,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushToTalkHotkey {
    pub keys: Vec<HidKeyUsage>,
}

impl PushToTalkHotkey {
    pub fn single(usage_page: u32, usage: u32) -> Self {
        Self {
            keys: vec![HidKeyUsage { usage_page, usage }],
        }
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
        Self::single(HID_PAGE_KEYBOARD_OR_KEYPAD, HID_USAGE_KEYBOARD_RIGHT_ALT)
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
    state: Arc<PushToTalkState>,
    _handle: Option<Box<dyn HidListenerHandle>>,
}

struct PushToTalkState {
    hotkey: PushToTalkHotkey,
    held_keys: Mutex<HashSet<HidKeyUsage>>,
    pressed: AtomicBool,
    rejected_synthetic_count: AtomicUsize,
}

impl PushToTalkState {
    fn evaluate(&self, event: HidKeyEvent) -> Option<PushToTalkEvent> {
        if event.source != HidEventSource::PhysicalHid {
            self.rejected_synthetic_count.fetch_add(1, Ordering::SeqCst);
            return None;
        }

        let key = event.key_usage();
        let all_held = {
            let Ok(mut held) = self.held_keys.lock() else {
                return None;
            };
            if event.pressed {
                held.insert(key);
            } else {
                held.remove(&key);
            }
            self.hotkey.keys.iter().all(|k| held.contains(k))
        };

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
    pub fn start(
        adapter: &dyn HidInputAdapter,
        hotkey: PushToTalkHotkey,
        on_ptt: impl Fn(PushToTalkEvent) + Send + Sync + 'static,
    ) -> Result<Self, SafetyError> {
        let state = Arc::new(PushToTalkState {
            hotkey,
            held_keys: Mutex::new(HashSet::new()),
            pressed: AtomicBool::new(false),
            rejected_synthetic_count: AtomicUsize::new(0),
        });
        let cb_state = state.clone();
        let handle = adapter.start_keyboard_listener(Arc::new(move |ev| {
            if let Some(ptt_ev) = cb_state.evaluate(ev) {
                on_ptt(ptt_ev);
            }
        }))?;
        Ok(Self {
            state,
            _handle: Some(handle),
        })
    }

    pub fn is_pressed(&self) -> bool {
        self.state.pressed.load(Ordering::SeqCst)
    }

    pub fn rejected_synthetic_count(&self) -> usize {
        self.state.rejected_synthetic_count.load(Ordering::SeqCst)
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

        let monitor = PushToTalkMonitor::start(&adapter, PushToTalkHotkey::default(), move |ev| {
            events_cb.lock().unwrap().push(ev);
        })
        .expect("start PTT monitor");

        // Synthetic CGEvent/enigo key down/up must be deterministically rejected
        adapter.emit(HidKeyEvent {
            usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
            usage: HID_USAGE_KEYBOARD_RIGHT_ALT,
            pressed: true,
            source: HidEventSource::SyntheticCgEvent,
        });
        adapter.emit(HidKeyEvent {
            usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
            usage: HID_USAGE_KEYBOARD_RIGHT_ALT,
            pressed: false,
            source: HidEventSource::SyntheticCgEvent,
        });
        assert_eq!(monitor.rejected_synthetic_count(), 2);
        assert!(events.lock().unwrap().is_empty());
        assert!(!monitor.is_pressed());

        // Unrelated physical key is ignored
        adapter.emit(HidKeyEvent {
            usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
            usage: 0x04, // 'A'
            pressed: true,
            source: HidEventSource::PhysicalHid,
        });
        assert!(events.lock().unwrap().is_empty());

        // Physical PTT key hold + repeat + release emits single Pressed and Released
        adapter.emit(HidKeyEvent {
            usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
            usage: HID_USAGE_KEYBOARD_RIGHT_ALT,
            pressed: true,
            source: HidEventSource::PhysicalHid,
        });
        adapter.emit(HidKeyEvent {
            usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
            usage: HID_USAGE_KEYBOARD_RIGHT_ALT,
            pressed: true,
            source: HidEventSource::PhysicalHid,
        });
        assert!(monitor.is_pressed());

        adapter.emit(HidKeyEvent {
            usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
            usage: HID_USAGE_KEYBOARD_RIGHT_ALT,
            pressed: false,
            source: HidEventSource::PhysicalHid,
        });
        assert!(!monitor.is_pressed());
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

        let combo = PushToTalkHotkey::combo(vec![
            HidKeyUsage {
                usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
                usage: 0xE4, // Right Control
            },
            HidKeyUsage {
                usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
                usage: 0x2C, // Space
            },
        ]);

        let monitor = PushToTalkMonitor::start(&adapter, combo, move |ev| {
            events_cb.lock().unwrap().push(ev);
        })
        .expect("start combo PTT monitor");

        // Pressing only first key does not activate PTT
        adapter.emit(HidKeyEvent {
            usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
            usage: 0xE4,
            pressed: true,
            source: HidEventSource::PhysicalHid,
        });
        assert!(!monitor.is_pressed());
        assert!(events.lock().unwrap().is_empty());

        // Synthetic second key must NOT complete the physical chord
        adapter.emit(HidKeyEvent {
            usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
            usage: 0x2C,
            pressed: true,
            source: HidEventSource::SyntheticCgEvent,
        });
        assert!(!monitor.is_pressed());
        assert_eq!(monitor.rejected_synthetic_count(), 1);

        // Physical second key activates Pressed; lifting either emits Released
        adapter.emit(HidKeyEvent {
            usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
            usage: 0x2C,
            pressed: true,
            source: HidEventSource::PhysicalHid,
        });
        assert!(monitor.is_pressed());

        adapter.emit(HidKeyEvent {
            usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
            usage: 0x2C,
            pressed: false,
            source: HidEventSource::PhysicalHid,
        });
        assert!(!monitor.is_pressed());
        assert_eq!(
            *events.lock().unwrap(),
            vec![PushToTalkEvent::Pressed, PushToTalkEvent::Released]
        );
    }
}
