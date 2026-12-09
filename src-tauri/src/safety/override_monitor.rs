use super::ptt::SafetyError;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

pub const PHYSICAL_POINTER_THRESHOLD_PT: f64 = 15.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InputOverrideConfig {
    pub pointer_threshold_pt: f64,
}

impl Default for InputOverrideConfig {
    fn default() -> Self {
        Self {
            pointer_threshold_pt: PHYSICAL_POINTER_THRESHOLD_PT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TapInputKind {
    KeyDown,
    MouseDown,
    ScrollWheel,
    PointerMoved { x: f64, y: f64 },
    KillSwitchChord,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TapInputEvent {
    pub kind: TapInputKind,
    pub user_data: i64,
    pub source_pid: i64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PhysicalOverrideReason {
    Keystroke,
    MouseClick,
    Scroll,
    PointerMoved { distance_pt: f64 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OverrideDecision {
    IgnoredSelfSimulated,
    IgnoredInactive,
    IgnoredNonPhysical,
    BelowThreshold { cumulative_distance_pt: f64 },
    TriggerOverride(PhysicalOverrideReason),
    TriggerKillSwitch,
}

pub fn generate_session_nonce() -> Result<i64, SafetyError> {
    let mut bytes = [0u8; 8];
    loop {
        getrandom::fill(&mut bytes).map_err(|err| {
            SafetyError::HidInit(format!("CSPRNG failed while generating event nonce: {err}"))
        })?;
        let nonce = i64::from_le_bytes(bytes);
        if nonce != 0 {
            return Ok(nonce);
        }
    }
}

#[derive(Default)]
struct PointerTrackingState {
    last_position: Option<(f64, f64)>,
    cumulative_distance_pt: f64,
}

pub struct PhysicalInputOverrideMonitor {
    session_nonce: i64,
    self_pid: i64,
    config: InputOverrideConfig,
    active: AtomicBool,
    pointer_state: Mutex<PointerTrackingState>,
}

impl PhysicalInputOverrideMonitor {
    pub fn new(session_nonce: i64, self_pid: i64, config: InputOverrideConfig) -> Self {
        Self {
            session_nonce,
            self_pid,
            config,
            active: AtomicBool::new(false),
            pointer_state: Mutex::new(PointerTrackingState::default()),
        }
    }

    pub fn for_current_process(session_nonce: i64) -> Self {
        Self::new(
            session_nonce,
            i64::from(std::process::id()),
            InputOverrideConfig::default(),
        )
    }

    pub fn session_nonce(&self) -> i64 {
        self.session_nonce
    }

    pub fn self_pid(&self) -> i64 {
        self.self_pid
    }

    pub fn set_computer_use_active(&self, active: bool) {
        self.active.store(active, Ordering::SeqCst);
        if let Ok(mut state) = self.pointer_state.lock() {
            state.last_position = None;
            state.cumulative_distance_pt = 0.0;
        }
    }

    pub fn is_computer_use_active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    pub fn evaluate_tap_event(&self, event: TapInputEvent) -> OverrideDecision {
        // Check BOTH (user_data == session_nonce && source_pid == getpid()) before overriding.
        if event.user_data == self.session_nonce && event.source_pid == self.self_pid {
            if let TapInputKind::PointerMoved { x, y } = event.kind {
                if x.is_finite() && y.is_finite() {
                    if let Ok(mut state) = self.pointer_state.lock() {
                        state.last_position = Some((x, y));
                    }
                }
            }
            return OverrideDecision::IgnoredSelfSimulated;
        }

        if event.kind == TapInputKind::KillSwitchChord {
            return OverrideDecision::TriggerKillSwitch;
        }

        if !self.is_computer_use_active() {
            return OverrideDecision::IgnoredInactive;
        }

        // Physical hardware HID events originate from kernel/WindowServer (source_pid == 0).
        if event.source_pid != 0 {
            return OverrideDecision::IgnoredNonPhysical;
        }

        match event.kind {
            TapInputKind::KeyDown => self.disarm_on_override(PhysicalOverrideReason::Keystroke),
            TapInputKind::MouseDown => self.disarm_on_override(PhysicalOverrideReason::MouseClick),
            TapInputKind::ScrollWheel => self.disarm_on_override(PhysicalOverrideReason::Scroll),
            TapInputKind::PointerMoved { x, y } => {
                let Ok(mut state) = self.pointer_state.lock() else {
                    return OverrideDecision::IgnoredInactive;
                };
                if !x.is_finite() || !y.is_finite() {
                    return OverrideDecision::BelowThreshold {
                        cumulative_distance_pt: state.cumulative_distance_pt,
                    };
                }
                if let Some((lx, ly)) = state.last_position {
                    let delta = (x - lx).hypot(y - ly);
                    if delta.is_finite() {
                        state.cumulative_distance_pt += delta;
                    }
                }
                state.last_position = Some((x, y));
                let cumulative_distance_pt = state.cumulative_distance_pt;
                drop(state);
                if cumulative_distance_pt > self.config.pointer_threshold_pt {
                    self.disarm_on_override(PhysicalOverrideReason::PointerMoved {
                        distance_pt: cumulative_distance_pt,
                    })
                } else {
                    OverrideDecision::BelowThreshold {
                        cumulative_distance_pt,
                    }
                }
            }
            TapInputKind::KillSwitchChord => OverrideDecision::TriggerKillSwitch,
        }
    }

    fn disarm_on_override(&self, reason: PhysicalOverrideReason) -> OverrideDecision {
        // Atomically disarm so rapid trackpad/input bursts trigger at most one abort.
        if self.active.swap(false, Ordering::SeqCst) {
            OverrideDecision::TriggerOverride(reason)
        } else {
            OverrideDecision::IgnoredInactive
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_nonce_is_random_non_zero_and_filters_only_matching_nonce_and_pid() {
        let n1 = generate_session_nonce().expect("generate nonce 1");
        let n2 = generate_session_nonce().expect("generate nonce 2");
        assert_ne!(n1, 0);
        assert_ne!(n2, 0);
        assert_ne!(n1, n2, "per-launch CSPRNG nonces must not be hardcoded");

        let monitor = PhysicalInputOverrideMonitor::new(n1, 4242, InputOverrideConfig::default());
        monitor.set_computer_use_active(true);

        // Self-simulated event matching BOTH (user_data == session_nonce && source_pid == self_pid) is ignored
        assert_eq!(
            monitor.evaluate_tap_event(TapInputEvent {
                kind: TapInputKind::MouseDown,
                user_data: n1,
                source_pid: 4242,
            }),
            OverrideDecision::IgnoredSelfSimulated
        );

        // Matching nonce with wrong PID is rejected (never treated as self)
        assert_eq!(
            monitor.evaluate_tap_event(TapInputEvent {
                kind: TapInputKind::MouseDown,
                user_data: n1,
                source_pid: 9999,
            }),
            OverrideDecision::IgnoredNonPhysical
        );

        // Self PID with wrong nonce is NOT treated as ULTRON self-event
        assert_ne!(
            monitor.evaluate_tap_event(TapInputEvent {
                kind: TapInputKind::KeyDown,
                user_data: n1 ^ 0xFF,
                source_pid: 4242,
            }),
            OverrideDecision::IgnoredSelfSimulated
        );

        // Kill Switch mirror fires even when Computer Use is idle
        monitor.set_computer_use_active(false);
        assert_eq!(
            monitor.evaluate_tap_event(TapInputEvent {
                kind: TapInputKind::KillSwitchChord,
                user_data: 0,
                source_pid: 0,
            }),
            OverrideDecision::TriggerKillSwitch
        );
    }

    #[test]
    fn physical_input_override_enforces_15pt_threshold_and_triggers_on_click_key_scroll() {
        let monitor =
            PhysicalInputOverrideMonitor::new(0x1234_5678, 777, InputOverrideConfig::default());

        // Physical input outside Computer Use does NOT trigger override
        assert_eq!(
            monitor.evaluate_tap_event(TapInputEvent {
                kind: TapInputKind::MouseDown,
                user_data: 0,
                source_pid: 0,
            }),
            OverrideDecision::IgnoredInactive
        );

        monitor.set_computer_use_active(true);

        // ULTRON self move sets pointer anchor without adding jitter, so tiny 5 pt twitch stays below 15 pt
        assert_eq!(
            monitor.evaluate_tap_event(TapInputEvent {
                kind: TapInputKind::PointerMoved { x: 500.0, y: 500.0 },
                user_data: 0x1234_5678,
                source_pid: 777,
            }),
            OverrideDecision::IgnoredSelfSimulated
        );
        assert_eq!(
            monitor.evaluate_tap_event(TapInputEvent {
                kind: TapInputKind::PointerMoved { x: 505.0, y: 500.0 },
                user_data: 0,
                source_pid: 0,
            }),
            OverrideDecision::BelowThreshold {
                cumulative_distance_pt: 5.0
            }
        );

        // Cumulative 15.0 pt exact is still <= 15 pt
        assert_eq!(
            monitor.evaluate_tap_event(TapInputEvent {
                kind: TapInputKind::PointerMoved { x: 515.0, y: 500.0 },
                user_data: 0,
                source_pid: 0,
            }),
            OverrideDecision::BelowThreshold {
                cumulative_distance_pt: 15.0
            }
        );

        // Non-finite coordinates must not poison last_position; re-arming happens once on override.
        assert!(matches!(
            monitor.evaluate_tap_event(TapInputEvent {
                kind: TapInputKind::PointerMoved {
                    x: f64::NAN,
                    y: 500.0
                },
                user_data: 0,
                source_pid: 0,
            }),
            OverrideDecision::BelowThreshold {
                cumulative_distance_pt
            } if (cumulative_distance_pt - 15.0).abs() < f64::EPSILON
        ));

        // Crossing > 15.0 pt triggers Physical Input Override once and disarms bursts
        assert_eq!(
            monitor.evaluate_tap_event(TapInputEvent {
                kind: TapInputKind::PointerMoved { x: 516.0, y: 500.0 },
                user_data: 0,
                source_pid: 0,
            }),
            OverrideDecision::TriggerOverride(PhysicalOverrideReason::PointerMoved {
                distance_pt: 16.0
            })
        );
        assert_eq!(
            monitor.evaluate_tap_event(TapInputEvent {
                kind: TapInputKind::PointerMoved { x: 600.0, y: 500.0 },
                user_data: 0,
                source_pid: 0,
            }),
            OverrideDecision::IgnoredInactive
        );

        // Physical keystroke, mouse click, and scroll trigger immediately
        for (kind, expected) in [
            (TapInputKind::KeyDown, PhysicalOverrideReason::Keystroke),
            (TapInputKind::MouseDown, PhysicalOverrideReason::MouseClick),
            (TapInputKind::ScrollWheel, PhysicalOverrideReason::Scroll),
        ] {
            monitor.set_computer_use_active(true);
            assert_eq!(
                monitor.evaluate_tap_event(TapInputEvent {
                    kind,
                    user_data: 0,
                    source_pid: 0,
                }),
                OverrideDecision::TriggerOverride(expected)
            );
        }
    }
}
