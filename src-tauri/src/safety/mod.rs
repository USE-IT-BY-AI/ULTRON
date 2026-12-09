pub mod kill_switch;
pub mod override_monitor;
pub mod ptt;

#[cfg(target_os = "macos")]
pub mod cgevent_tap;
#[cfg(target_os = "macos")]
pub mod iohid;

pub use kill_switch::{
    GlobalHotkeyRegistrar, KillSwitchMonitor, KillSwitchSource, MainThreadGlobalHotkeyRegistrar,
};
pub use override_monitor::{
    generate_session_nonce, InputOverrideConfig, OverrideDecision, PhysicalInputOverrideMonitor,
    PhysicalOverrideReason, TapInputEvent, TapInputKind, PHYSICAL_POINTER_THRESHOLD_PT,
};

pub struct SafetyGate;
