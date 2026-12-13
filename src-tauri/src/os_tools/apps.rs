use super::{run_checked_command, OsToolError};
use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningAppInfo {
    pub name: String,
    pub bundle_id: Option<String>,
    pub pid: i32,
    pub is_frontmost: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchAppOptions {
    pub app_name: Option<String>,
    pub bundle_id: Option<String>,
    pub new_instance: bool,
    pub fresh: bool,
    pub background: bool,
    pub hidden: bool,
}

pub trait AppManagerAdapter: Send + Sync {
    fn launch_app(&self, opts: &LaunchAppOptions) -> Result<String, OsToolError>;
    fn quit_app(
        &self,
        app_name: Option<&str>,
        bundle_id: Option<&str>,
        pid: Option<i32>,
        force: bool,
    ) -> Result<String, OsToolError>;
    fn set_app_visible(&self, app_name: &str, visible: bool) -> Result<String, OsToolError>;
    fn hide_other_apps(&self, keep_app_name: Option<&str>) -> Result<usize, OsToolError>;
    fn list_running_apps(&self) -> Result<Vec<RunningAppInfo>, OsToolError>;
    fn frontmost_app(&self) -> Result<Option<RunningAppInfo>, OsToolError>;
    fn list_installed_apps(&self, query: Option<&str>) -> Result<Vec<String>, OsToolError>;
    fn list_login_items(&self) -> Result<Vec<String>, OsToolError>;
    fn add_login_item(&self, item_path: &str, hidden: bool) -> Result<String, OsToolError>;
    fn remove_login_item(&self, name: &str) -> Result<String, OsToolError>;
}

#[derive(Default)]
pub struct MacOsAppManager;

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use objc2::rc::Retained;
    use objc2_app_kit::{
        NSApplicationActivationOptions, NSApplicationActivationPolicy, NSRunningApplication,
        NSWorkspace,
    };

    pub fn app_matches(
        app: &NSRunningApplication,
        app_name: Option<&str>,
        bundle_id: Option<&str>,
        pid: Option<i32>,
    ) -> bool {
        if let Some(target_pid) = pid {
            return app.processIdentifier() == target_pid;
        }
        if let Some(target_bid) = bundle_id.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(bid) = app.bundleIdentifier() {
                if bid.to_string().eq_ignore_ascii_case(target_bid) {
                    return true;
                }
            }
        }
        if let Some(target_name) = app_name.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(name) = app.localizedName() {
                let name_str = name.to_string();
                if name_str.eq_ignore_ascii_case(target_name) {
                    return true;
                }
                let normalized_target = target_name.strip_suffix(".app").unwrap_or(target_name);
                if name_str.eq_ignore_ascii_case(normalized_target) {
                    return true;
                }
            }
            if let Some(bid) = app.bundleIdentifier() {
                if bid.to_string().eq_ignore_ascii_case(target_name) {
                    return true;
                }
            }
        }
        false
    }

    pub fn find_running_apps(
        app_name: Option<&str>,
        bundle_id: Option<&str>,
        pid: Option<i32>,
    ) -> Vec<Retained<NSRunningApplication>> {
        let workspace = NSWorkspace::sharedWorkspace();
        let apps = workspace.runningApplications();
        let mut matched = Vec::new();
        for app in apps.iter() {
            if app_matches(&app, app_name, bundle_id, pid) {
                matched.push(app);
            }
        }
        matched
    }

    pub fn to_running_info(
        app: &NSRunningApplication,
        frontmost_pid: Option<i32>,
    ) -> RunningAppInfo {
        let pid = app.processIdentifier();
        let name = app
            .localizedName()
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| app.bundleIdentifier().map(|b| b.to_string()))
            .unwrap_or_else(|| format!("pid:{pid}"));
        let bundle_id = app.bundleIdentifier().map(|b| b.to_string());
        RunningAppInfo {
            name,
            bundle_id,
            pid,
            is_frontmost: frontmost_pid == Some(pid),
        }
    }

    pub fn run_open(opts: &LaunchAppOptions) -> Result<(), OsToolError> {
        let mut cmd = Command::new("/usr/bin/open");
        if opts.new_instance {
            cmd.arg("-n");
        }
        if opts.fresh {
            cmd.arg("-F");
        }
        if opts.background {
            cmd.arg("-g");
        }
        if opts.hidden {
            cmd.arg("-j");
        }
        if let Some(bid) = opts.bundle_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            cmd.arg("-b").arg(bid);
        } else if let Some(name) = opts.app_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            cmd.arg("-a").arg(name);
        } else {
            return Err(OsToolError::InvalidInput(
                "app_name or bundle_id is required to launch an application".to_string(),
            ));
        }

        let output = cmd
            .output()
            .map_err(|e| OsToolError::Execution(format!("failed to invoke open: {e}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let target = opts
                .app_name
                .as_deref()
                .or(opts.bundle_id.as_deref())
                .unwrap_or("application");
            return Err(OsToolError::Execution(if stderr.is_empty() {
                format!("could not launch '{target}'")
            } else {
                format!("could not launch '{target}': {stderr}")
            }));
        }
        Ok(())
    }

    pub fn run_osascript(script: &str, args: &[&str]) -> Result<String, OsToolError> {
        let mut cmd_args = Vec::with_capacity(args.len() + 2);
        cmd_args.push("-e");
        cmd_args.push(script);
        cmd_args.extend_from_slice(args);
        run_checked_command("/usr/bin/osascript", &cmd_args, "AppleScript execution failed")
    }

    pub fn collect_installed_apps(query: Option<&str>) -> Result<Vec<String>, OsToolError> {
        let mut names = BTreeSet::new();
        if let Ok(output) = Command::new("/usr/bin/mdfind")
            .arg("kMDItemContentType == 'com.apple.application-bundle'")
            .output()
        {
            if output.status.success() {
                for line in String::from_utf8_lossy(&output.stdout).lines() {
                    if let Some(stem) = Path::new(line.trim()).file_stem().and_then(|s| s.to_str())
                    {
                        if !stem.is_empty() {
                            names.insert(stem.to_string());
                        }
                    }
                }
            }
        }

        if names.is_empty() {
            for dir in ["/Applications", "/System/Applications"] {
                if let Ok(entries) = std::fs::read_dir(dir) {
                    for entry in entries.flatten() {
                        let path = entry.path();
                        if path.extension().and_then(|e| e.to_str()) == Some("app") {
                            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                                names.insert(stem.to_string());
                            }
                        }
                    }
                }
            }
        }

        let q = query.map(str::trim).filter(|s| !s.is_empty()).map(str::to_lowercase);
        let filtered = names
            .into_iter()
            .filter(|name| match &q {
                Some(needle) => name.to_lowercase().contains(needle),
                None => true,
            })
            .collect();
        Ok(filtered)
    }

    pub fn list_running_regular() -> Vec<RunningAppInfo> {
        let workspace = NSWorkspace::sharedWorkspace();
        let front_pid = workspace
            .frontmostApplication()
            .map(|a| a.processIdentifier());
        workspace
            .runningApplications()
            .iter()
            .filter(|app| app.activationPolicy() == NSApplicationActivationPolicy::Regular)
            .map(|app| to_running_info(&app, front_pid))
            .collect()
    }

    pub fn hide_others(keep_app_name: Option<&str>) -> Result<usize, OsToolError> {
        let workspace = NSWorkspace::sharedWorkspace();
        let keep_trimmed = keep_app_name.map(str::trim).filter(|s| !s.is_empty());
        let front_pid = workspace
            .frontmostApplication()
            .map(|a| a.processIdentifier());
        let mut hidden_count = 0usize;
        for app in workspace.runningApplications().iter() {
            if app.activationPolicy() != NSApplicationActivationPolicy::Regular {
                continue;
            }
            let keep = if let Some(target) = keep_trimmed {
                app_matches(&app, Some(target), None, None)
            } else {
                front_pid == Some(app.processIdentifier())
            };
            if !keep && app.hide() {
                hidden_count += 1;
            }
        }
        Ok(hidden_count)
    }

    #[allow(deprecated)]
    pub fn activate_running_app(app: &NSRunningApplication) -> bool {
        let _ = app.unhide();
        app.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows)
    }

    pub fn resolve_target_running_app(
        app_name: Option<&str>,
    ) -> Result<Retained<NSRunningApplication>, OsToolError> {
        if let Some(target) = app_name.map(str::trim).filter(|s| !s.is_empty()) {
            let matches = find_running_apps(Some(target), None, None);
            return matches.into_iter().next().ok_or_else(|| {
                OsToolError::Execution(format!("no running application matched '{target}'"))
            });
        }
        NSWorkspace::sharedWorkspace()
            .frontmostApplication()
            .ok_or_else(|| {
                OsToolError::Execution("no frontmost application window is active".to_string())
            })
    }
}

#[cfg(target_os = "macos")]
pub(crate) use imp::{activate_running_app, resolve_target_running_app};

impl AppManagerAdapter for MacOsAppManager {
    #[cfg(target_os = "macos")]
    fn launch_app(&self, opts: &LaunchAppOptions) -> Result<String, OsToolError> {
        let label = opts
            .app_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                opts.bundle_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .ok_or_else(|| {
                OsToolError::InvalidInput(
                    "app_name or bundle_id is required to launch an application".to_string(),
                )
            })?
            .to_string();

        if !opts.new_instance && !opts.fresh && !opts.background && !opts.hidden {
            let matches = imp::find_running_apps(
                opts.app_name.as_deref(),
                opts.bundle_id.as_deref(),
                None,
            );
            if let Some(app) = matches.first() {
                let _ = app.unhide();
                if imp::activate_running_app(app) {
                    let resolved = app
                        .localizedName()
                        .map(|s| s.to_string())
                        .unwrap_or(label);
                    return Ok(resolved);
                }
            }
        }

        imp::run_open(opts)?;
        Ok(label)
    }

    #[cfg(not(target_os = "macos"))]
    fn launch_app(&self, _opts: &LaunchAppOptions) -> Result<String, OsToolError> {
        Err(OsToolError::Execution("App management is only supported on macOS".to_string()))
    }

    #[cfg(target_os = "macos")]
    fn quit_app(
        &self,
        app_name: Option<&str>,
        bundle_id: Option<&str>,
        pid: Option<i32>,
        force: bool,
    ) -> Result<String, OsToolError> {
        if app_name.map(str::trim).filter(|s| !s.is_empty()).is_none()
            && bundle_id.map(str::trim).filter(|s| !s.is_empty()).is_none()
            && pid.is_none()
        {
            return Err(OsToolError::InvalidInput(
                "app_name, bundle_id, or pid is required to quit an application".to_string(),
            ));
        }

        let matches = imp::find_running_apps(app_name, bundle_id, pid);
        if matches.is_empty() {
            let target = app_name
                .or(bundle_id)
                .map(str::to_string)
                .unwrap_or_else(|| format!("pid {}", pid.unwrap_or_default()));
            return Err(OsToolError::Execution(format!(
                "no running application matched '{target}'"
            )));
        }

        let mut quit_names = Vec::new();
        for app in matches {
            let resolved = app
                .localizedName()
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("pid {}", app.processIdentifier()));
            let ok = if force {
                app.forceTerminate()
            } else {
                app.terminate()
            };
            if !ok {
                return Err(OsToolError::Execution(format!(
                    "macOS rejected {} quit for '{resolved}'",
                    if force { "force" } else { "graceful" }
                )));
            }
            quit_names.push(resolved);
        }
        Ok(quit_names.join(", "))
    }

    #[cfg(not(target_os = "macos"))]
    fn quit_app(
        &self,
        _app_name: Option<&str>,
        _bundle_id: Option<&str>,
        _pid: Option<i32>,
        _force: bool,
    ) -> Result<String, OsToolError> {
        Err(OsToolError::Execution("App management is only supported on macOS".to_string()))
    }

    #[cfg(target_os = "macos")]
    fn set_app_visible(&self, app_name: &str, visible: bool) -> Result<String, OsToolError> {
        let trimmed = app_name.trim();
        if trimmed.is_empty() {
            return Err(OsToolError::InvalidInput("app_name is required".to_string()));
        }
        let matches = imp::find_running_apps(Some(trimmed), None, None);
        let Some(app) = matches.first() else {
            return Err(OsToolError::Execution(format!(
                "no running application matched '{trimmed}'"
            )));
        };
        let resolved = app
            .localizedName()
            .map(|s| s.to_string())
            .unwrap_or_else(|| trimmed.to_string());
        let ok = if visible { app.unhide() } else { app.hide() };
        if !ok {
            return Err(OsToolError::Execution(format!(
                "failed to {} '{resolved}'",
                if visible { "unhide" } else { "hide" }
            )));
        }
        Ok(resolved)
    }

    #[cfg(not(target_os = "macos"))]
    fn set_app_visible(&self, _app_name: &str, _visible: bool) -> Result<String, OsToolError> {
        Err(OsToolError::Execution("App management is only supported on macOS".to_string()))
    }

    #[cfg(target_os = "macos")]
    fn hide_other_apps(&self, keep_app_name: Option<&str>) -> Result<usize, OsToolError> {
        imp::hide_others(keep_app_name)
    }

    #[cfg(not(target_os = "macos"))]
    fn hide_other_apps(&self, _keep_app_name: Option<&str>) -> Result<usize, OsToolError> {
        Err(OsToolError::Execution("App management is only supported on macOS".to_string()))
    }

    #[cfg(target_os = "macos")]
    fn list_running_apps(&self) -> Result<Vec<RunningAppInfo>, OsToolError> {
        Ok(imp::list_running_regular())
    }

    #[cfg(not(target_os = "macos"))]
    fn list_running_apps(&self) -> Result<Vec<RunningAppInfo>, OsToolError> {
        Err(OsToolError::Execution("App management is only supported on macOS".to_string()))
    }

    #[cfg(target_os = "macos")]
    fn frontmost_app(&self) -> Result<Option<RunningAppInfo>, OsToolError> {
        let workspace = objc2_app_kit::NSWorkspace::sharedWorkspace();
        let front = workspace
            .frontmostApplication()
            .map(|app| imp::to_running_info(&app, Some(app.processIdentifier())));
        Ok(front)
    }

    #[cfg(not(target_os = "macos"))]
    fn frontmost_app(&self) -> Result<Option<RunningAppInfo>, OsToolError> {
        Err(OsToolError::Execution("App management is only supported on macOS".to_string()))
    }

    #[cfg(target_os = "macos")]
    fn list_installed_apps(&self, query: Option<&str>) -> Result<Vec<String>, OsToolError> {
        imp::collect_installed_apps(query)
    }

    #[cfg(not(target_os = "macos"))]
    fn list_installed_apps(&self, _query: Option<&str>) -> Result<Vec<String>, OsToolError> {
        Err(OsToolError::Execution("App management is only supported on macOS".to_string()))
    }

    #[cfg(target_os = "macos")]
    fn list_login_items(&self) -> Result<Vec<String>, OsToolError> {
        let out = imp::run_osascript(
            r#"tell application "System Events" to get the name of every login item"#,
            &[],
        )?;
        if out.is_empty() {
            return Ok(Vec::new());
        }
        Ok(out
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect())
    }

    #[cfg(not(target_os = "macos"))]
    fn list_login_items(&self) -> Result<Vec<String>, OsToolError> {
        Err(OsToolError::Execution("App management is only supported on macOS".to_string()))
    }

    #[cfg(target_os = "macos")]
    fn add_login_item(&self, item_path: &str, hidden: bool) -> Result<String, OsToolError> {
        let trimmed = item_path.trim();
        if trimmed.is_empty() || trimmed.contains('\0') {
            return Err(OsToolError::InvalidInput(
                "valid item_path is required to add a login item".to_string(),
            ));
        }
        let hidden_flag = if hidden { "true" } else { "false" };
        let script = r#"on run argv
            set itemPath to item 1 of argv
            set isHidden to ((item 2 of argv) is "true")
            tell application "System Events"
                make new login item at end with properties {path:itemPath, hidden:isHidden}
                return name of last login item
            end tell
        end run"#;
        imp::run_osascript(script, &[trimmed, hidden_flag])
    }

    #[cfg(not(target_os = "macos"))]
    fn add_login_item(&self, _item_path: &str, _hidden: bool) -> Result<String, OsToolError> {
        Err(OsToolError::Execution("App management is only supported on macOS".to_string()))
    }

    #[cfg(target_os = "macos")]
    fn remove_login_item(&self, name: &str) -> Result<String, OsToolError> {
        let trimmed = name.trim();
        if trimmed.is_empty() || trimmed.contains('\0') {
            return Err(OsToolError::InvalidInput(
                "login item name is required".to_string(),
            ));
        }
        let script = r#"on run argv
            set itemName to item 1 of argv
            tell application "System Events"
                delete login item itemName
            end tell
            return itemName
        end run"#;
        imp::run_osascript(script, &[trimmed])
    }

    #[cfg(not(target_os = "macos"))]
    fn remove_login_item(&self, _name: &str) -> Result<String, OsToolError> {
        Err(OsToolError::Execution("App management is only supported on macOS".to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_app_manager_lists_running_apps_and_frontmost_natively_under_50ms() {
        let mgr = MacOsAppManager;
        let start = Instant::now();
        let running = mgr.list_running_apps().expect("list running apps");
        let front = mgr.frontmost_app().expect("frontmost app");
        let elapsed = start.elapsed();

        assert!(!running.is_empty(), "macOS host should have running apps");
        assert!(front.is_some(), "macOS host should report a frontmost app");
        assert!(
            elapsed.as_millis() < 50,
            "native NSWorkspace lookup took {elapsed:?} (>= 50ms)"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_app_manager_rejects_empty_launch_and_quit_inputs() {
        let mgr = MacOsAppManager;
        assert!(matches!(
            mgr.launch_app(&LaunchAppOptions::default()),
            Err(OsToolError::InvalidInput(_))
        ));
        assert!(matches!(
            mgr.quit_app(None, None, None, false),
            Err(OsToolError::InvalidInput(_))
        ));
    }
}
