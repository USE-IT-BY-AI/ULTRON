use crate::host::HudWindowHost;
use crate::ipc::UiStateUpdate;
use crate::tray::update_tray_tooltip;
use tauri::{AppHandle, Emitter, Manager, WebviewWindowBuilder};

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
