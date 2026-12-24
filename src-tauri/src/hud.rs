use crate::host::HudWindowHost;
use crate::ipc::{UiStateUpdate, UltronState};
use crate::tray::update_tray_tooltip;
use tauri::{AppHandle, Emitter, LogicalSize, Manager, Size, WebviewWindowBuilder};

pub(crate) const HUD_WIDTH: f64 = 520.0;
pub(crate) const HUD_COMPACT_HEIGHT: f64 = 120.0;
pub(crate) const HUD_NOTICE_HEIGHT: f64 = 180.0;
pub(crate) const HUD_CONFIRMING_HEIGHT: f64 = 250.0;
pub(crate) const HUD_CONFIRMING_WITH_NOTICE_HEIGHT: f64 = 290.0;

pub(crate) fn target_hud_height(update: &UiStateUpdate) -> f64 {
    let has_notice = update
        .notice
        .as_deref()
        .is_some_and(|n| !n.trim().is_empty());
    if update.state == UltronState::Confirming || update.confirmation.is_some() {
        if has_notice {
            HUD_CONFIRMING_WITH_NOTICE_HEIGHT
        } else {
            HUD_CONFIRMING_HEIGHT
        }
    } else if has_notice {
        HUD_NOTICE_HEIGHT
    } else {
        HUD_COMPACT_HEIGHT
    }
}

pub struct TauriHudHost {
    app: AppHandle,
}

impl TauriHudHost {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

impl HudWindowHost for TauriHudHost {
    fn ensure_hud_created(&self) -> Result<(), String> {
        if self.app.get_webview_window("hud").is_none() {
            let hud_config = self
                .app
                .config()
                .app
                .windows
                .iter()
                .find(|w| w.label == "hud")
                .ok_or_else(|| "missing 'hud' window configuration in tauri.conf.json".to_string())?;

            WebviewWindowBuilder::from_config(&self.app, hud_config)
                .map_err(|e| format!("failed to configure HUD WKWebView: {e}"))?
                .visible(true)
                .build()
                .map_err(|e| format!("failed to build HUD WKWebView: {e}"))?;
        }
        Ok(())
    }

    fn emit_state_update(&self, update: &UiStateUpdate) -> Result<(), String> {
        update_tray_tooltip(&self.app, update.state);
        if let Some(window) = self.app.get_webview_window("hud") {
            if let Err(err) = window.set_size(Size::Logical(LogicalSize::new(
                HUD_WIDTH,
                target_hud_height(update),
            ))) {
                eprintln!("[ultron] failed to resize HUD window: {err}");
            }
        }
        self.app
            .emit("ui:state_update", update)
            .map_err(|e| format!("failed to emit ui:state_update: {e}"))
    }

    fn destroy_hud(&self) -> Result<(), String> {
        if let Some(window) = self.app.get_webview_window("hud") {
            window
                .destroy()
                .map_err(|e| format!("failed to destroy HUD WKWebView: {e}"))?;
        }
        Ok(())
    }

    fn is_hud_active(&self) -> bool {
        self.app.get_webview_window("hud").is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::PendingConfirmation;

    fn sample_confirmation() -> PendingConfirmation {
        PendingConfirmation {
            action_id: "act-1".to_string(),
            action_label: "Delete old.txt".to_string(),
            reason: "File deletion".to_string(),
            category: crate::safety::CategoryLock::FileDeletion,
            touch_id_required: false,
            timeout_ms: 15_000,
            prompt_kind: None,
            confirm_label: None,
            cancel_label: None,
            confirm_hotkey: None,
        }
    }

    #[test]
    fn target_hud_height_scales_for_compact_notice_and_confirming_states() {
        for state in [
            UltronState::Standby,
            UltronState::Listening,
            UltronState::Thinking,
            UltronState::Acting,
            UltronState::Paused,
        ] {
            let update = UiStateUpdate::new(state, "hello", "working");
            assert_eq!(target_hud_height(&update), HUD_COMPACT_HEIGHT);
        }

        let blank_notice = UiStateUpdate::with_notice(UltronState::Listening, "", "", "   ");
        assert_eq!(target_hud_height(&blank_notice), HUD_COMPACT_HEIGHT);

        let with_notice =
            UiStateUpdate::with_notice(UltronState::Standby, "", "", "Try Push-to-Talk");
        assert_eq!(target_hud_height(&with_notice), HUD_NOTICE_HEIGHT);

        let confirming = UiStateUpdate::confirming("delete file", "Confirm", sample_confirmation());
        assert_eq!(target_hud_height(&confirming), HUD_CONFIRMING_HEIGHT);

        let mut confirming_with_notice = confirming;
        confirming_with_notice.notice = Some("Retrying voice confirmation".to_string());
        assert_eq!(
            target_hud_height(&confirming_with_notice),
            HUD_CONFIRMING_WITH_NOTICE_HEIGHT
        );

        let mut non_confirming_with_payload =
            UiStateUpdate::new(UltronState::Acting, "delete file", "Confirm");
        non_confirming_with_payload.confirmation = Some(sample_confirmation());
        assert_eq!(
            target_hud_height(&non_confirming_with_payload),
            HUD_CONFIRMING_HEIGHT
        );
    }
}
