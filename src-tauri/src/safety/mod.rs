pub(crate) mod confirmation;
pub(crate) mod kill_switch;
pub(crate) mod override_monitor;
pub(crate) mod ptt;

#[cfg(target_os = "macos")]
pub(crate) mod cgevent_tap;
#[cfg(target_os = "macos")]
pub(crate) mod iohid;

pub use confirmation::{
    classify_action_risk, classify_action_risk_with_custom_keywords,
    classify_spoken_confirmation_intent, ActionRisk, CategoryLock, CategoryLocks,
    ConfirmationChannel, ConfirmationGateEngine, CustomKeywordFilter, DeviceAuthError,
    DeviceAuthenticator, GateOutcome, LocalAuthenticationAuthenticator, PendingConfirmation,
    SensitiveActionTarget, SpokenConfirmationIntent, DEFAULT_CONFIRMATION_TIMEOUT,
};
pub use ptt::{ConfirmHotkey, HidEventSource};

pub use kill_switch::{
    normalize_kill_switch_hotkey, GlobalHotkeyRegistrar, KillSwitchHotkeySpec, KillSwitchMonitor,
    KillSwitchSource, MainThreadGlobalHotkeyRegistrar, DEFAULT_KILL_SWITCH_HOTKEY,
};
pub use override_monitor::{
    generate_session_nonce, InputOverrideConfig, OverrideDecision, PhysicalInputOverrideMonitor,
    PhysicalOverrideReason, TapInputEvent, TapInputKind, PHYSICAL_POINTER_THRESHOLD_PT,
};
