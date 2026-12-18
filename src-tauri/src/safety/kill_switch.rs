use super::ptt::{
    HidEventSource, HidKeyEvent, HidKeyUsage, SafetyError, HID_PAGE_KEYBOARD_OR_KEYPAD,
    HID_USAGE_KEYBOARD_LEFT_ALT, HID_USAGE_KEYBOARD_LEFT_CTRL, HID_USAGE_KEYBOARD_RIGHT_ALT,
};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub const DEFAULT_KILL_SWITCH_HOTKEY: &str = "Cmd+Shift+Escape";
pub const HID_USAGE_KEYBOARD_ESCAPE: u32 = 0x29;
pub const HID_USAGE_KEYBOARD_LEFT_SHIFT: u32 = 0xE1;
pub const HID_USAGE_KEYBOARD_LEFT_GUI: u32 = 0xE3;
pub const HID_USAGE_KEYBOARD_RIGHT_CTRL: u32 = 0xE4;
pub const HID_USAGE_KEYBOARD_RIGHT_SHIFT: u32 = 0xE5;
pub const HID_USAGE_KEYBOARD_RIGHT_GUI: u32 = 0xE7;
pub const MACOS_VIRTUAL_KEY_ESCAPE: i64 = 0x35;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KillSwitchHotkeySpec {
    pub canonical: String,
    pub modifiers: Modifiers,
    pub code: Code,
    pub require_cmd: bool,
    pub require_ctrl: bool,
    pub require_alt: bool,
    pub require_shift: bool,
    pub hid_usage: u32,
    pub macos_keycode: i64,
}

struct KeySpecDef {
    canonical: &'static str,
    aliases: &'static [&'static str],
    code: Code,
    hid_usage: u32,
    macos_keycode: i64,
}

const KEY_SPECS: &[KeySpecDef] = &[
    KeySpecDef { canonical: "Escape", aliases: &["escape", "esc"], code: Code::Escape, hid_usage: HID_USAGE_KEYBOARD_ESCAPE, macos_keycode: MACOS_VIRTUAL_KEY_ESCAPE },
    KeySpecDef { canonical: "Space", aliases: &["space", "spacebar"], code: Code::Space, hid_usage: 0x2C, macos_keycode: 0x31 },
    KeySpecDef { canonical: "Tab", aliases: &["tab"], code: Code::Tab, hid_usage: 0x2B, macos_keycode: 0x30 },
    KeySpecDef { canonical: "Enter", aliases: &["enter", "return"], code: Code::Enter, hid_usage: 0x28, macos_keycode: 0x24 },
    KeySpecDef { canonical: "Backspace", aliases: &["backspace", "delete"], code: Code::Backspace, hid_usage: 0x2A, macos_keycode: 0x33 },
    KeySpecDef { canonical: "F1", aliases: &["f1"], code: Code::F1, hid_usage: 0x3A, macos_keycode: 0x7A },
    KeySpecDef { canonical: "F2", aliases: &["f2"], code: Code::F2, hid_usage: 0x3B, macos_keycode: 0x78 },
    KeySpecDef { canonical: "F3", aliases: &["f3"], code: Code::F3, hid_usage: 0x3C, macos_keycode: 0x63 },
    KeySpecDef { canonical: "F4", aliases: &["f4"], code: Code::F4, hid_usage: 0x3D, macos_keycode: 0x76 },
    KeySpecDef { canonical: "F5", aliases: &["f5"], code: Code::F5, hid_usage: 0x3E, macos_keycode: 0x60 },
    KeySpecDef { canonical: "F6", aliases: &["f6"], code: Code::F6, hid_usage: 0x3F, macos_keycode: 0x61 },
    KeySpecDef { canonical: "F7", aliases: &["f7"], code: Code::F7, hid_usage: 0x40, macos_keycode: 0x62 },
    KeySpecDef { canonical: "F8", aliases: &["f8"], code: Code::F8, hid_usage: 0x41, macos_keycode: 0x64 },
    KeySpecDef { canonical: "F9", aliases: &["f9"], code: Code::F9, hid_usage: 0x42, macos_keycode: 0x65 },
    KeySpecDef { canonical: "F10", aliases: &["f10"], code: Code::F10, hid_usage: 0x43, macos_keycode: 0x6D },
    KeySpecDef { canonical: "F11", aliases: &["f11"], code: Code::F11, hid_usage: 0x44, macos_keycode: 0x67 },
    KeySpecDef { canonical: "F12", aliases: &["f12"], code: Code::F12, hid_usage: 0x45, macos_keycode: 0x6F },
    KeySpecDef { canonical: "A", aliases: &["a", "keya"], code: Code::KeyA, hid_usage: 0x04, macos_keycode: 0x00 },
    KeySpecDef { canonical: "B", aliases: &["b", "keyb"], code: Code::KeyB, hid_usage: 0x05, macos_keycode: 0x0B },
    KeySpecDef { canonical: "C", aliases: &["c", "keyc"], code: Code::KeyC, hid_usage: 0x06, macos_keycode: 0x08 },
    KeySpecDef { canonical: "D", aliases: &["d", "keyd"], code: Code::KeyD, hid_usage: 0x07, macos_keycode: 0x02 },
    KeySpecDef { canonical: "E", aliases: &["e", "keye"], code: Code::KeyE, hid_usage: 0x08, macos_keycode: 0x0E },
    KeySpecDef { canonical: "F", aliases: &["f", "keyf"], code: Code::KeyF, hid_usage: 0x09, macos_keycode: 0x03 },
    KeySpecDef { canonical: "G", aliases: &["g", "keyg"], code: Code::KeyG, hid_usage: 0x0A, macos_keycode: 0x05 },
    KeySpecDef { canonical: "H", aliases: &["h", "keyh"], code: Code::KeyH, hid_usage: 0x0B, macos_keycode: 0x04 },
    KeySpecDef { canonical: "I", aliases: &["i", "keyi"], code: Code::KeyI, hid_usage: 0x0C, macos_keycode: 0x22 },
    KeySpecDef { canonical: "J", aliases: &["j", "keyj"], code: Code::KeyJ, hid_usage: 0x0D, macos_keycode: 0x26 },
    KeySpecDef { canonical: "K", aliases: &["k", "keyk"], code: Code::KeyK, hid_usage: 0x0E, macos_keycode: 0x28 },
    KeySpecDef { canonical: "L", aliases: &["l", "keyl"], code: Code::KeyL, hid_usage: 0x0F, macos_keycode: 0x25 },
    KeySpecDef { canonical: "M", aliases: &["m", "keym"], code: Code::KeyM, hid_usage: 0x10, macos_keycode: 0x2E },
    KeySpecDef { canonical: "N", aliases: &["n", "keyn"], code: Code::KeyN, hid_usage: 0x11, macos_keycode: 0x2D },
    KeySpecDef { canonical: "O", aliases: &["o", "keyo"], code: Code::KeyO, hid_usage: 0x12, macos_keycode: 0x1F },
    KeySpecDef { canonical: "P", aliases: &["p", "keyp"], code: Code::KeyP, hid_usage: 0x13, macos_keycode: 0x23 },
    KeySpecDef { canonical: "Q", aliases: &["q", "keyq"], code: Code::KeyQ, hid_usage: 0x14, macos_keycode: 0x0C },
    KeySpecDef { canonical: "R", aliases: &["r", "keyr"], code: Code::KeyR, hid_usage: 0x15, macos_keycode: 0x0F },
    KeySpecDef { canonical: "S", aliases: &["s", "keys"], code: Code::KeyS, hid_usage: 0x16, macos_keycode: 0x01 },
    KeySpecDef { canonical: "T", aliases: &["t", "keyt"], code: Code::KeyT, hid_usage: 0x17, macos_keycode: 0x11 },
    KeySpecDef { canonical: "U", aliases: &["u", "keyu"], code: Code::KeyU, hid_usage: 0x18, macos_keycode: 0x20 },
    KeySpecDef { canonical: "V", aliases: &["v", "keyv"], code: Code::KeyV, hid_usage: 0x19, macos_keycode: 0x09 },
    KeySpecDef { canonical: "W", aliases: &["w", "keyw"], code: Code::KeyW, hid_usage: 0x1A, macos_keycode: 0x0D },
    KeySpecDef { canonical: "X", aliases: &["x", "keyx"], code: Code::KeyX, hid_usage: 0x1B, macos_keycode: 0x07 },
    KeySpecDef { canonical: "Y", aliases: &["y", "keyy"], code: Code::KeyY, hid_usage: 0x1C, macos_keycode: 0x10 },
    KeySpecDef { canonical: "Z", aliases: &["z", "keyz"], code: Code::KeyZ, hid_usage: 0x1D, macos_keycode: 0x06 },
    KeySpecDef { canonical: "1", aliases: &["1", "digit1"], code: Code::Digit1, hid_usage: 0x1E, macos_keycode: 0x12 },
    KeySpecDef { canonical: "2", aliases: &["2", "digit2"], code: Code::Digit2, hid_usage: 0x1F, macos_keycode: 0x13 },
    KeySpecDef { canonical: "3", aliases: &["3", "digit3"], code: Code::Digit3, hid_usage: 0x20, macos_keycode: 0x14 },
    KeySpecDef { canonical: "4", aliases: &["4", "digit4"], code: Code::Digit4, hid_usage: 0x21, macos_keycode: 0x15 },
    KeySpecDef { canonical: "5", aliases: &["5", "digit5"], code: Code::Digit5, hid_usage: 0x22, macos_keycode: 0x17 },
    KeySpecDef { canonical: "6", aliases: &["6", "digit6"], code: Code::Digit6, hid_usage: 0x23, macos_keycode: 0x16 },
    KeySpecDef { canonical: "7", aliases: &["7", "digit7"], code: Code::Digit7, hid_usage: 0x24, macos_keycode: 0x1A },
    KeySpecDef { canonical: "8", aliases: &["8", "digit8"], code: Code::Digit8, hid_usage: 0x25, macos_keycode: 0x1C },
    KeySpecDef { canonical: "9", aliases: &["9", "digit9"], code: Code::Digit9, hid_usage: 0x26, macos_keycode: 0x19 },
    KeySpecDef { canonical: "0", aliases: &["0", "digit0"], code: Code::Digit0, hid_usage: 0x27, macos_keycode: 0x1D },
];

pub fn parse_kill_switch_hotkey(raw: &str) -> Result<KillSwitchHotkeySpec, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Kill Switch hotkey cannot be empty".to_string());
    }
    let parts: Vec<&str> = trimmed
        .split('+')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() < 2 {
        return Err(
            "Kill Switch hotkey must include at least one modifier (Cmd, Ctrl, Alt, Shift) and a key"
                .to_string(),
        );
    }

    let mut require_cmd = false;
    let mut require_ctrl = false;
    let mut require_alt = false;
    let mut require_shift = false;
    let mut modifiers = Modifiers::empty();
    let mut chosen_key: Option<&KeySpecDef> = None;

    for (idx, part) in parts.iter().enumerate() {
        let lower = part.to_ascii_lowercase();
        let is_last = idx + 1 == parts.len();
        if !is_last {
            match lower.as_str() {
                "cmd" | "command" | "meta" | "super" => {
                    if require_cmd {
                        return Err("duplicate Cmd modifier in Kill Switch hotkey".to_string());
                    }
                    require_cmd = true;
                    modifiers |= Modifiers::META;
                }
                "ctrl" | "control" => {
                    if require_ctrl {
                        return Err("duplicate Ctrl modifier in Kill Switch hotkey".to_string());
                    }
                    require_ctrl = true;
                    modifiers |= Modifiers::CONTROL;
                }
                "alt" | "opt" | "option" => {
                    if require_alt {
                        return Err("duplicate Alt modifier in Kill Switch hotkey".to_string());
                    }
                    require_alt = true;
                    modifiers |= Modifiers::ALT;
                }
                "shift" => {
                    if require_shift {
                        return Err("duplicate Shift modifier in Kill Switch hotkey".to_string());
                    }
                    require_shift = true;
                    modifiers |= Modifiers::SHIFT;
                }
                _ => {
                    return Err(format!("unknown modifier '{part}' in Kill Switch hotkey"));
                }
            }
        } else {
            let def = KEY_SPECS
                .iter()
                .find(|spec| spec.aliases.contains(&lower.as_str()))
                .ok_or_else(|| format!("unsupported key '{part}' in Kill Switch hotkey"))?;
            chosen_key = Some(def);
        }
    }

    let def = chosen_key.ok_or_else(|| "Kill Switch hotkey is missing a key".to_string())?;
    let mut canonical_parts = Vec::with_capacity(5);
    if require_cmd {
        canonical_parts.push("Cmd");
    }
    if require_ctrl {
        canonical_parts.push("Ctrl");
    }
    if require_alt {
        canonical_parts.push("Alt");
    }
    if require_shift {
        canonical_parts.push("Shift");
    }
    canonical_parts.push(def.canonical);

    Ok(KillSwitchHotkeySpec {
        canonical: canonical_parts.join("+"),
        modifiers,
        code: def.code,
        require_cmd,
        require_ctrl,
        require_alt,
        require_shift,
        hid_usage: def.hid_usage,
        macos_keycode: def.macos_keycode,
    })
}

pub fn normalize_kill_switch_hotkey(raw: &str) -> Result<String, String> {
    parse_kill_switch_hotkey(raw).map(|spec| spec.canonical)
}

impl KillSwitchHotkeySpec {
    pub fn default_canonical() -> Self {
        parse_kill_switch_hotkey(DEFAULT_KILL_SWITCH_HOTKEY)
            .expect("default kill switch hotkey must be valid")
    }

    pub fn to_hotkey(&self) -> HotKey {
        HotKey::new(Some(self.modifiers), self.code)
    }
}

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

pub fn matches_kill_switch_hid(
    held_keys: &HashSet<HidKeyUsage>,
    spec: &KillSwitchHotkeySpec,
) -> bool {
    let has_cmd = held_keys.contains(&HidKeyUsage {
        usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
        usage: HID_USAGE_KEYBOARD_LEFT_GUI,
    }) || held_keys.contains(&HidKeyUsage {
        usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
        usage: HID_USAGE_KEYBOARD_RIGHT_GUI,
    });
    let has_ctrl = held_keys.contains(&HidKeyUsage {
        usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
        usage: HID_USAGE_KEYBOARD_LEFT_CTRL,
    }) || held_keys.contains(&HidKeyUsage {
        usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
        usage: HID_USAGE_KEYBOARD_RIGHT_CTRL,
    });
    let has_alt = held_keys.contains(&HidKeyUsage {
        usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
        usage: HID_USAGE_KEYBOARD_LEFT_ALT,
    }) || held_keys.contains(&HidKeyUsage {
        usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
        usage: HID_USAGE_KEYBOARD_RIGHT_ALT,
    });
    let has_shift = held_keys.contains(&HidKeyUsage {
        usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
        usage: HID_USAGE_KEYBOARD_LEFT_SHIFT,
    }) || held_keys.contains(&HidKeyUsage {
        usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
        usage: HID_USAGE_KEYBOARD_RIGHT_SHIFT,
    });
    let has_key = held_keys.contains(&HidKeyUsage {
        usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
        usage: spec.hid_usage,
    });
    has_cmd == spec.require_cmd
        && has_ctrl == spec.require_ctrl
        && has_alt == spec.require_alt
        && has_shift == spec.require_shift
        && has_key
}

#[derive(Clone)]
struct KillSwitchBinding {
    hotkey: HotKey,
    hotkey_id: u32,
    spec: KillSwitchHotkeySpec,
}

#[derive(Clone)]
pub struct KillSwitchMonitor {
    binding: Arc<Mutex<KillSwitchBinding>>,
    on_trigger: Arc<dyn Fn(KillSwitchSource) + Send + Sync>,
    coalesce_state: Arc<Mutex<(Duration, Option<Instant>)>>,
}

impl KillSwitchMonitor {
    pub fn canonical_hotkey() -> HotKey {
        HotKey::new(Some(Modifiers::META | Modifiers::SHIFT), Code::Escape)
    }

    pub fn new_mirror_only(on_trigger: Arc<dyn Fn(KillSwitchSource) + Send + Sync>) -> Self {
        Self::new_mirror_only_with_hotkey(DEFAULT_KILL_SWITCH_HOTKEY, on_trigger)
    }

    pub fn new_mirror_only_with_hotkey(
        hotkey_str: &str,
        on_trigger: Arc<dyn Fn(KillSwitchSource) + Send + Sync>,
    ) -> Self {
        let spec = parse_kill_switch_hotkey(hotkey_str)
            .unwrap_or_else(|_| KillSwitchHotkeySpec::default_canonical());
        let hotkey = spec.to_hotkey();
        Self {
            binding: Arc::new(Mutex::new(KillSwitchBinding {
                hotkey_id: hotkey.id(),
                hotkey,
                spec,
            })),
            on_trigger,
            coalesce_state: Arc::new(Mutex::new((Duration::ZERO, None))),
        }
    }

    pub fn register<R: GlobalHotkeyRegistrar>(
        registrar: &mut R,
        on_trigger: Arc<dyn Fn(KillSwitchSource) + Send + Sync>,
    ) -> Result<Self, SafetyError> {
        Self::register_with_hotkey(registrar, DEFAULT_KILL_SWITCH_HOTKEY, on_trigger)
    }

    pub fn register_with_hotkey<R: GlobalHotkeyRegistrar>(
        registrar: &mut R,
        hotkey_str: &str,
        on_trigger: Arc<dyn Fn(KillSwitchSource) + Send + Sync>,
    ) -> Result<Self, SafetyError> {
        let spec = parse_kill_switch_hotkey(hotkey_str).map_err(SafetyError::HidInit)?;
        let hotkey = spec.to_hotkey();
        let hotkey_id = registrar.register_kill_switch(hotkey)?;
        Ok(Self {
            binding: Arc::new(Mutex::new(KillSwitchBinding {
                hotkey,
                hotkey_id,
                spec,
            })),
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
        self.binding
            .lock()
            .map(|b| b.hotkey)
            .unwrap_or_else(|_| Self::canonical_hotkey())
    }

    pub fn hotkey_id(&self) -> u32 {
        self.binding.lock().map(|b| b.hotkey_id).unwrap_or(0)
    }

    pub fn spec(&self) -> KillSwitchHotkeySpec {
        self.binding
            .lock()
            .map(|b| b.spec.clone())
            .unwrap_or_else(|_| KillSwitchHotkeySpec::default_canonical())
    }

    pub fn rebind_mirror_only(&self, hotkey_str: &str) -> Result<HotKey, SafetyError> {
        let new_spec = parse_kill_switch_hotkey(hotkey_str).map_err(SafetyError::HidInit)?;
        let new_hotkey = new_spec.to_hotkey();
        let new_id = new_hotkey.id();
        let mut guard = self
            .binding
            .lock()
            .map_err(|_| SafetyError::HidInit("Kill Switch binding lock poisoned".to_string()))?;
        guard.hotkey = new_hotkey;
        guard.hotkey_id = new_id;
        guard.spec = new_spec;
        Ok(new_hotkey)
    }

    pub fn rebind<R: GlobalHotkeyRegistrar>(
        &self,
        registrar: &mut R,
        hotkey_str: &str,
    ) -> Result<HotKey, SafetyError> {
        let new_spec = parse_kill_switch_hotkey(hotkey_str).map_err(SafetyError::HidInit)?;
        let new_hotkey = new_spec.to_hotkey();
        let old_hotkey = self.hotkey();
        if new_hotkey == old_hotkey {
            if let Ok(mut guard) = self.binding.lock() {
                guard.spec = new_spec;
            }
            return Ok(new_hotkey);
        }

        let new_id = registrar.register_kill_switch(new_hotkey)?;
        {
            let mut guard = self
                .binding
                .lock()
                .map_err(|_| SafetyError::HidInit("Kill Switch binding lock poisoned".to_string()))?;
            guard.hotkey = new_hotkey;
            guard.hotkey_id = new_id;
            guard.spec = new_spec;
        }
        let _ = registrar.unregister_kill_switch(old_hotkey);
        Ok(new_hotkey)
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
        if id == self.hotkey_id() && pressed {
            return self.trigger(KillSwitchSource::CarbonGlobalHotkey);
        }
        false
    }

    pub fn matches_cgevent_chord(
        &self,
        keycode: i64,
        has_cmd: bool,
        has_ctrl: bool,
        has_alt: bool,
        has_shift: bool,
    ) -> bool {
        let spec = self.spec();
        keycode == spec.macos_keycode
            && has_cmd == spec.require_cmd
            && has_ctrl == spec.require_ctrl
            && has_alt == spec.require_alt
            && has_shift == spec.require_shift
    }

    fn detect_hid_edge_for_spec(
        held: &mut HashSet<HidKeyUsage>,
        event: HidKeyEvent,
        spec: &KillSwitchHotkeySpec,
    ) -> bool {
        if event.source != HidEventSource::PhysicalHid {
            return false;
        }
        let was_active = matches_kill_switch_hid(held, spec);
        if event.pressed {
            held.insert(event.key);
        } else {
            held.remove(&event.key);
        }
        let is_active = matches_kill_switch_hid(held, spec);
        !was_active && is_active
    }

    pub fn detect_hid_edge(&self, held: &mut HashSet<HidKeyUsage>, event: HidKeyEvent) -> bool {
        let spec = self.spec();
        Self::detect_hid_edge_for_spec(held, event, &spec)
    }

    /// Updates `held` with a physical HID key transition and returns `true` only on the
    /// rising edge when Cmd+Shift+Esc becomes held. Does not invoke `on_trigger`, so
    /// callers holding a mutex around `held` can drop their lock before calling `trigger`.
    pub fn detect_hid_combo_edge(held: &mut HashSet<HidKeyUsage>, event: HidKeyEvent) -> bool {
        Self::detect_hid_edge_for_spec(held, event, &KillSwitchHotkeySpec::default_canonical())
    }

    pub fn evaluate_hid_event(&self, held: &mut HashSet<HidKeyUsage>, event: HidKeyEvent) -> bool {
        if self.detect_hid_edge(held, event) {
            return self.trigger(KillSwitchSource::IoHidMirror);
        }
        false
    }
}

pub struct GlobalHotkeyWatcher {
    stop_flag: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    _registrar: MainThreadGlobalHotkeyRegistrar,
    monitor: KillSwitchMonitor,
    hotkey: HotKey,
}

impl GlobalHotkeyWatcher {
    pub fn start_with_hotkey_on_main_thread(
        hotkey_str: &str,
        on_trigger: Arc<dyn Fn(KillSwitchSource) + Send + Sync>,
    ) -> Result<(Self, KillSwitchMonitor), SafetyError> {
        let mut registrar = MainThreadGlobalHotkeyRegistrar::try_new_on_main_thread()?;
        let monitor = KillSwitchMonitor::register_with_hotkey(&mut registrar, hotkey_str, on_trigger)?;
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
                monitor: monitor.clone(),
                hotkey,
            },
            monitor,
        ))
    }

    pub fn rebind_on_main_thread(&mut self, hotkey_str: &str) -> Result<(), SafetyError> {
        let new_hotkey = self.monitor.rebind(&mut self._registrar, hotkey_str)?;
        self.hotkey = new_hotkey;
        Ok(())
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

    #[test]
    fn kill_switch_validates_parses_and_rebinds_hotkey_and_hid_mirror_live() {
        assert_eq!(
            normalize_kill_switch_hotkey("  shift + command + esc ").unwrap(),
            "Cmd+Shift+Escape"
        );
        assert_eq!(
            normalize_kill_switch_hotkey("opt+control+k").unwrap(),
            "Ctrl+Alt+K"
        );
        assert!(normalize_kill_switch_hotkey("Escape").is_err());
        assert!(normalize_kill_switch_hotkey("Cmd").is_err());
        assert!(normalize_kill_switch_hotkey("Cmd+Bogus").is_err());
        assert!(normalize_kill_switch_hotkey("").is_err());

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
        .expect("register default");
        let old_id = monitor.hotkey_id();

        monitor
            .rebind(&mut registrar, "Ctrl+Alt+K")
            .expect("rebind kill switch");
        assert_eq!(monitor.hotkey().mods, Modifiers::CONTROL | Modifiers::ALT);
        assert_eq!(monitor.hotkey().key, Code::KeyK);
        assert_ne!(monitor.hotkey_id(), old_id);
        assert!(!monitor.handle_carbon_event(old_id, true));
        assert!(monitor.handle_carbon_event(monitor.hotkey_id(), true));
        assert_eq!(triggers.load(Ordering::SeqCst), 1);

        // Old HID Cmd+Shift+Esc no longer matches; Ctrl+Alt+K does
        let mut held = HashSet::new();
        let ctrl = HidKeyUsage {
            usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
            usage: HID_USAGE_KEYBOARD_LEFT_CTRL,
        };
        let alt = HidKeyUsage {
            usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
            usage: HID_USAGE_KEYBOARD_LEFT_ALT,
        };
        let key_k = HidKeyUsage {
            usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
            usage: 0x0E,
        };
        let _ = monitor.evaluate_hid_event(
            &mut held,
            HidKeyEvent {
                key: ctrl,
                pressed: true,
                source: HidEventSource::PhysicalHid,
            },
        );
        let _ = monitor.evaluate_hid_event(
            &mut held,
            HidKeyEvent {
                key: alt,
                pressed: true,
                source: HidEventSource::PhysicalHid,
            },
        );
        assert!(monitor.evaluate_hid_event(
            &mut held,
            HidKeyEvent {
                key: key_k,
                pressed: true,
                source: HidEventSource::PhysicalHid,
            },
        ));
        assert_eq!(triggers.load(Ordering::SeqCst), 2);
        assert!(matches_kill_switch_hid(&held, &monitor.spec()));
        assert!(monitor.matches_cgevent_chord(monitor.spec().macos_keycode, false, true, true, false));
        assert!(!monitor.matches_cgevent_chord(monitor.spec().macos_keycode, true, true, true, false));

        // Extra held modifier fails strict HID mirror matching
        let mut with_extra = held.clone();
        with_extra.insert(HidKeyUsage {
            usage_page: HID_PAGE_KEYBOARD_OR_KEYPAD,
            usage: HID_USAGE_KEYBOARD_LEFT_GUI,
        });
        assert!(!matches_kill_switch_hid(&with_extra, &monitor.spec()));

        // Invalid hotkey fails without losing active binding
        assert!(monitor.rebind(&mut registrar, "Escape").is_err());
        assert_eq!(monitor.hotkey().key, Code::KeyK);

        // Registrar failure preserves prior binding cleanly
        registrar.fail_register = true;
        assert!(monitor.rebind(&mut registrar, "Cmd+Shift+Escape").is_err());
        assert_eq!(monitor.hotkey().key, Code::KeyK);

        // Mirror-only fallback honors non-default initial hotkey and supports live rebinding
        let mirror = KillSwitchMonitor::new_mirror_only_with_hotkey(
            "Ctrl+Alt+K",
            Arc::new(|_| {}),
        );
        assert_eq!(mirror.spec().canonical, "Ctrl+Alt+K");
        mirror.rebind_mirror_only("Cmd+Shift+F12").unwrap();
        assert_eq!(mirror.spec().canonical, "Cmd+Shift+F12");
    }
}
