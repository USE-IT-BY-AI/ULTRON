use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use tauri::AppHandle;
use tauri_plugin_updater::{Update, UpdaterExt};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub version: String,
    pub current_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pub_date: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateCheckState {
    Idle,
    NotConfigured,
    UpToDate,
    Available,
    Installing,
    Installed,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateStatusSnapshot {
    pub state: UpdateCheckState,
    pub current_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_update: Option<UpdateInfo>,
    pub message: String,
    pub restart_required: bool,
    pub auto_install_enabled: bool,
}

impl UpdateStatusSnapshot {
    pub fn idle(current_version: impl Into<String>) -> Self {
        Self {
            state: UpdateCheckState::Idle,
            current_version: current_version.into(),
            available_update: None,
            message: "Updates are never installed automatically. Check manually when ready."
                .to_string(),
            restart_required: false,
            auto_install_enabled: false,
        }
    }
}

pub trait UpdateBackend: Send + Sync {
    fn is_configured(&self) -> bool;
    fn current_version(&self) -> String;
    fn check(&self) -> Result<Option<UpdateInfo>, String>;
    fn download_and_install(&self, expected_version: &str) -> Result<(), String>;
}

pub struct TauriUpdateBackend {
    app: AppHandle,
    pending: Mutex<Option<Update>>,
}

impl TauriUpdateBackend {
    pub fn new(app: AppHandle) -> Self {
        Self {
            app,
            pending: Mutex::new(None),
        }
    }

    fn configured_pubkey(&self) -> Option<String> {
        self.app
            .config()
            .plugins
            .0
            .get("updater")
            .and_then(|v| v.get("pubkey"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }
}

impl UpdateBackend for TauriUpdateBackend {
    fn is_configured(&self) -> bool {
        self.configured_pubkey().is_some()
    }

    fn current_version(&self) -> String {
        self.app.package_info().version.to_string()
    }

    fn check(&self) -> Result<Option<UpdateInfo>, String> {
        if !self.is_configured() {
            return Err("Signed updater public key is not configured in this build.".to_string());
        }
        let updater = self
            .app
            .updater()
            .map_err(|err| format!("Failed to initialize updater: {err}"))?;
        let update = tauri::async_runtime::block_on(updater.check())
            .map_err(|err| format!("Failed to check for updates: {err}"))?;

        let info = update.as_ref().map(|u| UpdateInfo {
            version: u.version.clone(),
            current_version: u.current_version.clone(),
            body: u.body.clone(),
            pub_date: u.date.map(|d| d.to_string()),
        });

        let mut guard = self
            .pending
            .lock()
            .map_err(|_| "Updater pending lock poisoned".to_string())?;
        *guard = update;
        Ok(info)
    }

    fn download_and_install(&self, expected_version: &str) -> Result<(), String> {
        let update = {
            let mut guard = self
                .pending
                .lock()
                .map_err(|_| "Updater pending lock poisoned".to_string())?;
            let Some(pending) = guard.as_ref() else {
                return Err("No pending update is ready to install.".to_string());
            };
            if pending.version != expected_version {
                return Err(format!(
                    "Pending update version '{}' does not match approved version '{expected_version}'.",
                    pending.version
                ));
            }
            guard.take().ok_or_else(|| "No pending update.".to_string())?
        };

        tauri::async_runtime::block_on(update.download_and_install(|_, _| {}, || {}))
            .map_err(|err| format!("Failed to download and install signed update: {err}"))
    }
}

pub struct OwnerApprovedUpdater {
    backend: Arc<dyn UpdateBackend>,
    state: Mutex<UpdateStatusSnapshot>,
}

impl OwnerApprovedUpdater {
    pub fn new(backend: Arc<dyn UpdateBackend>) -> Self {
        let current = backend.current_version();
        Self {
            backend,
            state: Mutex::new(UpdateStatusSnapshot::idle(current)),
        }
    }

    pub fn status(&self) -> UpdateStatusSnapshot {
        self.state
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| UpdateStatusSnapshot::idle(self.backend.current_version()))
    }

    /// Checks for a signed release without downloading or installing anything.
    pub fn check_for_updates(&self) -> UpdateStatusSnapshot {
        let current = self.backend.current_version();
        if !self.backend.is_configured() {
            let snap = UpdateStatusSnapshot {
                state: UpdateCheckState::NotConfigured,
                current_version: current,
                available_update: None,
                message:
                    "Signed updates are not configured in this local build (missing updater public key). Official signed releases enable Owner-approved updates."
                        .to_string(),
                restart_required: false,
                auto_install_enabled: false,
            };
            self.replace_state(snap.clone());
            return snap;
        }

        let snap = match self.backend.check() {
            Ok(Some(info)) => UpdateStatusSnapshot {
                state: UpdateCheckState::Available,
                current_version: current,
                message: format!(
                    "ULTRON v{} is available. Review the release notes and approve before downloading or installing.",
                    info.version
                ),
                available_update: Some(info),
                restart_required: false,
                auto_install_enabled: false,
            },
            Ok(None) => UpdateStatusSnapshot {
                state: UpdateCheckState::UpToDate,
                current_version: current.clone(),
                available_update: None,
                message: format!("ULTRON v{current} is up to date."),
                restart_required: false,
                auto_install_enabled: false,
            },
            Err(err) => UpdateStatusSnapshot {
                state: UpdateCheckState::Error,
                current_version: current,
                available_update: None,
                message: err,
                restart_required: false,
                auto_install_enabled: false,
            },
        };
        self.replace_state(snap.clone());
        snap
    }

    /// Downloads and installs ONLY after explicit Owner approval for the exact pending version.
    pub fn install_approved_update(
        &self,
        approved_version: &str,
        owner_approved: bool,
    ) -> Result<UpdateStatusSnapshot, String> {
        if !owner_approved {
            return Err(
                "Update cancelled: explicit Owner approval is required before downloading or installing any update."
                    .to_string(),
            );
        }
        let target = approved_version.trim();
        let pending = {
            let guard = self
                .state
                .lock()
                .map_err(|_| "Updater state lock poisoned".to_string())?;
            if guard.state != UpdateCheckState::Available {
                return Err("No available update is awaiting approval.".to_string());
            }
            guard
                .available_update
                .clone()
                .ok_or_else(|| "No available update metadata found.".to_string())?
        };
        if target.is_empty() || pending.version != target {
            return Err(format!(
                "Approved version '{target}' does not match available update '{}'. Re-check for updates.",
                pending.version
            ));
        }

        self.replace_state(UpdateStatusSnapshot {
            state: UpdateCheckState::Installing,
            current_version: self.backend.current_version(),
            available_update: Some(pending.clone()),
            message: format!("Downloading and verifying signed update v{}...", pending.version),
            restart_required: false,
            auto_install_enabled: false,
        });

        match self.backend.download_and_install(&pending.version) {
            Ok(()) => {
                let done = UpdateStatusSnapshot {
                    state: UpdateCheckState::Installed,
                    current_version: self.backend.current_version(),
                    available_update: Some(pending.clone()),
                    message: format!(
                        "Signed update v{} installed. Restart ULTRON when ready to apply it.",
                        pending.version
                    ),
                    restart_required: true,
                    auto_install_enabled: false,
                };
                self.replace_state(done.clone());
                Ok(done)
            }
            Err(err) => {
                let failed = UpdateStatusSnapshot {
                    state: UpdateCheckState::Error,
                    current_version: self.backend.current_version(),
                    available_update: Some(pending),
                    message: err.clone(),
                    restart_required: false,
                    auto_install_enabled: false,
                };
                self.replace_state(failed);
                Err(err)
            }
        }
    }

    pub fn dismiss_update(&self) -> UpdateStatusSnapshot {
        let snap = UpdateStatusSnapshot::idle(self.backend.current_version());
        self.replace_state(snap.clone());
        snap
    }

    fn replace_state(&self, next: UpdateStatusSnapshot) {
        if let Ok(mut guard) = self.state.lock() {
            *guard = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeUpdateBackend {
        configured: bool,
        current: String,
        available: Option<UpdateInfo>,
        install_calls: AtomicUsize,
        installed_versions: Mutex<Vec<String>>,
    }

    impl FakeUpdateBackend {
        fn new(configured: bool, available: Option<UpdateInfo>) -> Self {
            Self {
                configured,
                current: "0.1.0".to_string(),
                available,
                install_calls: AtomicUsize::new(0),
                installed_versions: Mutex::new(Vec::new()),
            }
        }

        fn install_count(&self) -> usize {
            self.install_calls.load(Ordering::SeqCst)
        }
    }

    impl UpdateBackend for FakeUpdateBackend {
        fn is_configured(&self) -> bool {
            self.configured
        }

        fn current_version(&self) -> String {
            self.current.clone()
        }

        fn check(&self) -> Result<Option<UpdateInfo>, String> {
            Ok(self.available.clone())
        }

        fn download_and_install(&self, expected_version: &str) -> Result<(), String> {
            self.install_calls.fetch_add(1, Ordering::SeqCst);
            self.installed_versions
                .lock()
                .unwrap()
                .push(expected_version.to_string());
            Ok(())
        }
    }

    #[test]
    fn check_never_auto_installs_and_requires_explicit_owner_approval() {
        let backend = Arc::new(FakeUpdateBackend::new(
            true,
            Some(UpdateInfo {
                version: "0.2.0".to_string(),
                current_version: "0.1.0".to_string(),
                body: Some("Security fixes".to_string()),
                pub_date: Some("2026-12-23T00:00:00Z".to_string()),
            }),
        ));
        let updater = OwnerApprovedUpdater::new(backend.clone());

        assert!(updater
            .install_approved_update("0.2.0", true)
            .is_err());

        let checked = updater.check_for_updates();
        assert_eq!(checked.state, UpdateCheckState::Available);
        assert!(!checked.auto_install_enabled);
        assert_eq!(
            checked.available_update.as_ref().map(|u| u.version.as_str()),
            Some("0.2.0")
        );
        assert_eq!(backend.install_count(), 0);

        // Unapproved or mismatched-version installs MUST be refused.
        assert!(updater.install_approved_update("0.2.0", false).is_err());
        assert!(updater.install_approved_update("0.9.9", true).is_err());
        assert_eq!(backend.install_count(), 0);

        let installed = updater
            .install_approved_update("0.2.0", true)
            .expect("explicit Owner approval for matching version installs update");
        assert_eq!(installed.state, UpdateCheckState::Installed);
        assert!(installed.restart_required);
        assert!(!installed.auto_install_enabled);
        assert_eq!(backend.install_count(), 1);
    }

    #[test]
    fn unconfigured_build_reports_not_configured_without_error_and_dismiss_resets() {
        let unconfigured = Arc::new(FakeUpdateBackend::new(false, None));
        let updater = OwnerApprovedUpdater::new(unconfigured);
        let snap = updater.check_for_updates();
        assert_eq!(snap.state, UpdateCheckState::NotConfigured);
        assert!(!snap.auto_install_enabled);

        let dismissed = updater.dismiss_update();
        assert_eq!(dismissed.state, UpdateCheckState::Idle);
    }
}
