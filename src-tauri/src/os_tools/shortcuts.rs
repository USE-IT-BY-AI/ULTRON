use super::files::expand_tilde_path;
use super::{run_checked_command, OsToolError};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

pub const ULTRON_SHORTCUT_NAMES: &[&str] = &[
    "ULTRON Focus",
    "ULTRON Night Shift",
    "ULTRON True Tone",
    "ULTRON Low Power Mode",
    "ULTRON Bluetooth",
    "ULTRON AirDrop",
    "ULTRON Brightness",
    "ULTRON Timer",
    "ULTRON Alarm",
    "ULTRON Stopwatch",
    "ULTRON Voice Memo",
    "ULTRON Weather",
    "ULTRON Books",
    "ULTRON Podcasts",
    "ULTRON Home",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShortcutRisk {
    Safe,
    Sensitive,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ShortcutManifestEntry {
    pub name: String,
    pub file: String,
    pub domain: String,
    pub risk: ShortcutRisk,
    pub app_intent: String,
    pub input_format: String,
    pub description_en: String,
    pub description_ar: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ShortcutManifest {
    pub pack_name: String,
    pub version: String,
    pub shortcuts: Vec<ShortcutManifestEntry>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunShortcutOptions<'a> {
    pub input_text: Option<&'a str>,
    pub input_path: Option<&'a str>,
    pub output_path: Option<&'a str>,
}

pub fn is_ultron_pack_shortcut(name: &str) -> bool {
    let trimmed = name.trim();
    ULTRON_SHORTCUT_NAMES
        .iter()
        .any(|known| known.eq_ignore_ascii_case(trimmed))
}

pub fn validate_shortcut_name(raw: &str) -> Result<String, OsToolError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(OsToolError::InvalidInput(
            "shortcut_name cannot be empty".to_string(),
        ));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(OsToolError::InvalidInput(
            "shortcut_name cannot contain control characters".to_string(),
        ));
    }
    if trimmed.starts_with('-') {
        return Err(OsToolError::InvalidInput(
            "shortcut_name cannot start with '-'".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

pub fn bundled_shortcuts_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(macos_dir) = exe.parent() {
            let resources = macos_dir.join("../Resources");
            for rel in ["shortcuts", "_up_/assets/shortcuts", "assets/shortcuts"] {
                let candidate = resources.join(rel);
                if candidate.join("manifest.json").is_file() {
                    return candidate;
                }
            }
        }
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/shortcuts")
}

pub fn load_manifest_from(dir: &Path) -> Result<ShortcutManifest, OsToolError> {
    let manifest_path = dir.join("manifest.json");
    let raw = std::fs::read_to_string(&manifest_path).map_err(|e| {
        OsToolError::Execution(format!(
            "failed to read Shortcuts Pack manifest at {}: {e}",
            manifest_path.display()
        ))
    })?;
    serde_json::from_str::<ShortcutManifest>(&raw).map_err(|e| {
        OsToolError::Execution(format!(
            "failed to parse Shortcuts Pack manifest at {}: {e}",
            manifest_path.display()
        ))
    })
}

fn is_safe_relative_filename(rel: &str) -> bool {
    let p = Path::new(rel);
    if p.is_absolute() {
        return false;
    }
    let mut saw_normal = false;
    for comp in p.components() {
        match comp {
            Component::Normal(_) => saw_normal = true,
            _ => return false,
        }
    }
    saw_normal
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutPackItemStatus {
    pub name: String,
    pub file: String,
    pub domain: String,
    pub risk: ShortcutRisk,
    pub description_en: String,
    pub description_ar: String,
    pub installed: bool,
    pub bundled_available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutsPackStatus {
    pub pack_name: String,
    pub version: String,
    pub bundled_dir: String,
    pub total_count: usize,
    pub installed_count: usize,
    pub missing_count: usize,
    pub items: Vec<ShortcutPackItemStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutsPackInstallResult {
    pub opened_names: Vec<String>,
    pub skipped_already_installed: Vec<String>,
    pub missing_bundle_files: Vec<String>,
    pub status: ShortcutsPackStatus,
}

pub fn resolve_bundled_shortcut_from(dir: &Path, shortcut_name: &str) -> Option<PathBuf> {
    let target = shortcut_name.trim();
    if target.is_empty() {
        return None;
    }
    let manifest = load_manifest_from(dir).ok()?;
    let entry = manifest
        .shortcuts
        .into_iter()
        .find(|s| s.name.eq_ignore_ascii_case(target))?;
    if !is_safe_relative_filename(&entry.file) {
        return None;
    }
    let canonical_dir = std::fs::canonicalize(dir).ok()?;
    let candidate = dir.join(&entry.file);
    if !candidate.is_file() {
        return None;
    }
    let canonical_candidate = std::fs::canonicalize(&candidate).ok()?;
    canonical_candidate
        .starts_with(&canonical_dir)
        .then_some(canonical_candidate)
}

pub fn missing_shortcut_message(
    ar: bool,
    shortcut_name: &str,
    bundled_path: Option<&Path>,
) -> String {
    let clean = shortcut_name.trim();
    if is_ultron_pack_shortcut(clean) {
        let path_hint = bundled_path
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "assets/shortcuts".to_string());
        if ar {
            format!(
                "الاختصار '{clean}' غير مثبّت. يرجى تثبيت حزمة اختصارات ULTRON (ULTRON Shortcuts Pack) المرفقة في '{path_hint}' لتفعيل هذا الأمر."
            )
        } else {
            format!(
                "Shortcut '{clean}' is not installed. Please install the ULTRON Shortcuts Pack (bundled at '{path_hint}') to enable this command."
            )
        }
    } else if ar {
        format!(
            "لم يتم العثور على الاختصار '{clean}' في تطبيق الاختصارات. تحقق من الاسم باستخدام list_shortcuts أو أضفه في تطبيق Shortcuts."
        )
    } else {
        format!(
            "Shortcut '{clean}' was not found in macOS Shortcuts. Check available names with list_shortcuts or add it in the Shortcuts app."
        )
    }
}

fn find_installed_name(installed: &[String], requested: &str) -> Option<String> {
    let target = requested.trim();
    installed
        .iter()
        .find(|name| name.trim() == target)
        .or_else(|| {
            installed
                .iter()
                .find(|name| name.trim().eq_ignore_ascii_case(target))
        })
        .map(|s| s.trim().to_string())
}

pub trait ShortcutsAdapter: Send + Sync {
    fn list_shortcuts(&self, folder: Option<&str>) -> Result<Vec<String>, OsToolError>;
    fn run_shortcut(
        &self,
        shortcut_name: &str,
        opts: &RunShortcutOptions<'_>,
    ) -> Result<String, OsToolError>;

    fn bundled_dir(&self) -> PathBuf {
        bundled_shortcuts_dir()
    }

    fn resolve_bundled_path(&self, shortcut_name: &str) -> Option<PathBuf> {
        resolve_bundled_shortcut_from(&self.bundled_dir(), shortcut_name)
    }

    fn missing_shortcut_error(&self, ar: bool, shortcut_name: &str) -> OsToolError {
        let bundled = self.resolve_bundled_path(shortcut_name);
        OsToolError::Execution(missing_shortcut_message(
            ar,
            shortcut_name,
            bundled.as_deref(),
        ))
    }

    fn is_installed(&self, shortcut_name: &str) -> Result<bool, OsToolError> {
        let list = self.list_shortcuts(None)?;
        Ok(find_installed_name(&list, shortcut_name).is_some())
    }

    fn run_pack_shortcut(
        &self,
        shortcut_name: &str,
        input: &str,
        ar: bool,
    ) -> Result<String, OsToolError> {
        self.run_named_shortcut(
            shortcut_name,
            &RunShortcutOptions {
                input_text: Some(input),
                input_path: None,
                output_path: None,
            },
            ar,
        )
    }

    fn run_named_shortcut(
        &self,
        shortcut_name: &str,
        opts: &RunShortcutOptions<'_>,
        ar: bool,
    ) -> Result<String, OsToolError> {
        let clean = validate_shortcut_name(shortcut_name)?;
        let installed = self.list_shortcuts(None)?;
        let Some(matched_name) = find_installed_name(&installed, &clean) else {
            return Err(self.missing_shortcut_error(ar, &clean));
        };
        self.run_shortcut(&matched_name, opts)
    }

    fn open_shortcut_file(&self, path: &Path) -> Result<(), OsToolError> {
        let path_str = path.to_str().ok_or_else(|| {
            OsToolError::InvalidInput("shortcut file path is not valid UTF-8".to_string())
        })?;
        run_checked_command("/usr/bin/open", &[path_str], "open bundled .shortcut file")
            .map(|_| ())
    }

    fn pack_status(&self) -> ShortcutsPackStatus {
        let dir = self.bundled_dir();
        let (installed, list_error) = match self.list_shortcuts(None) {
            Ok(names) => (names, None),
            Err(err) => (Vec::new(), Some(err.to_string())),
        };
        let manifest = match load_manifest_from(&dir) {
            Ok(m) => m,
            Err(err) => {
                return ShortcutsPackStatus {
                    pack_name: "ULTRON Shortcuts Pack".to_string(),
                    version: "unknown".to_string(),
                    bundled_dir: dir.display().to_string(),
                    total_count: 0,
                    installed_count: 0,
                    missing_count: 0,
                    items: Vec::new(),
                    list_error: Some(
                        list_error.unwrap_or_else(|| err.to_string()),
                    ),
                };
            }
        };

        let mut items = Vec::with_capacity(manifest.shortcuts.len());
        let mut installed_count = 0usize;
        for entry in manifest.shortcuts {
            let is_installed = find_installed_name(&installed, &entry.name).is_some();
            if is_installed {
                installed_count += 1;
            }
            let bundled_available = resolve_bundled_shortcut_from(&dir, &entry.name).is_some();
            items.push(ShortcutPackItemStatus {
                name: entry.name,
                file: entry.file,
                domain: entry.domain,
                risk: entry.risk,
                description_en: entry.description_en,
                description_ar: entry.description_ar,
                installed: is_installed,
                bundled_available,
            });
        }
        let total_count = items.len();
        let missing_count = total_count.saturating_sub(installed_count);
        ShortcutsPackStatus {
            pack_name: manifest.pack_name,
            version: manifest.version,
            bundled_dir: dir.display().to_string(),
            total_count,
            installed_count,
            missing_count,
            items,
            list_error,
        }
    }

    fn install_pack(
        &self,
        selected_names: Option<&[String]>,
        include_installed: bool,
    ) -> Result<ShortcutsPackInstallResult, OsToolError> {
        let dir = self.bundled_dir();
        let canonical_dir = std::fs::canonicalize(&dir).map_err(|e| {
            OsToolError::Execution(format!(
                "bundled Shortcuts Pack directory unavailable at {}: {e}",
                dir.display()
            ))
        })?;
        let status_before = self.pack_status();
        let mut opened_names = Vec::new();
        let mut skipped_already_installed = Vec::new();
        let mut missing_bundle_files = Vec::new();

        for item in &status_before.items {
            if let Some(filter) = selected_names {
                if !filter
                    .iter()
                    .any(|wanted| wanted.trim().eq_ignore_ascii_case(&item.name))
                {
                    continue;
                }
            }
            if item.installed && !include_installed {
                skipped_already_installed.push(item.name.clone());
                continue;
            }
            let Some(resolved) = resolve_bundled_shortcut_from(&dir, &item.name) else {
                missing_bundle_files.push(item.name.clone());
                continue;
            };
            if !resolved.starts_with(&canonical_dir) {
                return Err(OsToolError::InvalidInput(format!(
                    "refused shortcut path outside bundled directory for '{}'",
                    item.name
                )));
            }
            self.open_shortcut_file(&resolved)?;
            opened_names.push(item.name.clone());
        }

        let status = self.pack_status();
        Ok(ShortcutsPackInstallResult {
            opened_names,
            skipped_already_installed,
            missing_bundle_files,
            status,
        })
    }
}

#[derive(Default)]
pub struct MacOsShortcutsAdapter;

impl ShortcutsAdapter for MacOsShortcutsAdapter {
    fn list_shortcuts(&self, folder: Option<&str>) -> Result<Vec<String>, OsToolError> {
        let mut args = vec!["list".to_string()];
        if let Some(raw_folder) = folder.map(str::trim).filter(|s| !s.is_empty()) {
            if raw_folder.chars().any(char::is_control) || raw_folder.starts_with('-') {
                return Err(OsToolError::InvalidInput(
                    "invalid Shortcuts folder name".to_string(),
                ));
            }
            args.push("--folder-name".to_string());
            args.push(raw_folder.to_string());
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = run_checked_command("/usr/bin/shortcuts", &refs, "list macOS shortcuts")?;
        Ok(out
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect())
    }

    fn run_shortcut(
        &self,
        shortcut_name: &str,
        opts: &RunShortcutOptions<'_>,
    ) -> Result<String, OsToolError> {
        let clean_name = validate_shortcut_name(shortcut_name)?;
        let mut cmd = Command::new("/usr/bin/shortcuts");
        cmd.arg("run").arg(&clean_name);

        if let Some(raw_in) = opts.input_path.map(str::trim).filter(|s| !s.is_empty()) {
            let expanded = expand_tilde_path(raw_in)?;
            if !expanded.exists() {
                return Err(OsToolError::InvalidInput(format!(
                    "shortcut input_path does not exist: {}",
                    expanded.display()
                )));
            }
            cmd.arg("--input-path").arg(expanded);
        }

        if let Some(raw_out) = opts.output_path.map(str::trim).filter(|s| !s.is_empty()) {
            let expanded = expand_tilde_path(raw_out)?;
            cmd.arg("--output-path").arg(expanded);
        }

        cmd.stdin(if opts.input_text.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

        let mut child = cmd.spawn().map_err(|e| {
            OsToolError::Execution(format!("failed to invoke shortcut '{clean_name}': {e}"))
        })?;

        if let Some(text) = opts.input_text {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
        }

        // Drain stdout and stderr concurrently to avoid pipe deadlocks on large output.
        let stderr_pipe = child.stderr.take();
        let stderr_handle = std::thread::spawn(move || {
            let mut buf = String::new();
            if let Some(mut err) = stderr_pipe {
                let _ = err.read_to_string(&mut buf);
            }
            buf
        });

        let mut stdout_buf = String::new();
        if let Some(mut out) = child.stdout.take() {
            let _ = out.read_to_string(&mut stdout_buf);
        }
        let stderr_buf = stderr_handle.join().unwrap_or_default();

        let status = child.wait().map_err(|e| {
            OsToolError::Execution(format!("shortcut '{clean_name}' wait failed: {e}"))
        })?;
        if !status.success() {
            let err_detail = stderr_buf.trim();
            return Err(OsToolError::Execution(if err_detail.is_empty() {
                format!("shortcut '{clean_name}' exited with non-zero status")
            } else {
                format!("shortcut '{clean_name}' failed: {err_detail}")
            }));
        }
        Ok(stdout_buf.trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct FakeShortcuts {
        installed: Vec<String>,
        calls: Mutex<Vec<(String, Option<String>)>>,
        opened: Mutex<Vec<PathBuf>>,
    }

    impl FakeShortcuts {
        fn new(installed: &[&str]) -> Self {
            Self {
                installed: installed.iter().map(|s| (*s).to_string()).collect(),
                calls: Mutex::new(Vec::new()),
                opened: Mutex::new(Vec::new()),
            }
        }
    }

    impl ShortcutsAdapter for FakeShortcuts {
        fn list_shortcuts(&self, _folder: Option<&str>) -> Result<Vec<String>, OsToolError> {
            Ok(self.installed.clone())
        }

        fn run_shortcut(
            &self,
            shortcut_name: &str,
            opts: &RunShortcutOptions<'_>,
        ) -> Result<String, OsToolError> {
            self.calls.lock().unwrap().push((
                shortcut_name.to_string(),
                opts.input_text.map(str::to_string),
            ));
            Ok(format!("ran:{shortcut_name}"))
        }

        fn open_shortcut_file(&self, path: &Path) -> Result<(), OsToolError> {
            self.opened.lock().unwrap().push(path.to_path_buf());
            Ok(())
        }
    }

    #[test]
    fn bundled_manifest_and_all_fifteen_shortcut_files_exist_and_resolve() {
        let dir = bundled_shortcuts_dir();
        let manifest = load_manifest_from(&dir).expect("load bundled manifest.json");
        assert_eq!(manifest.shortcuts.len(), 15);
        for name in ULTRON_SHORTCUT_NAMES {
            let path = resolve_bundled_shortcut_from(&dir, name)
                .unwrap_or_else(|| panic!("missing bundled shortcut file for '{name}'"));
            assert!(path.is_file());
            let bytes = std::fs::read(&path).expect("read .shortcut file");
            assert!(
                bytes.starts_with(b"AEA1") || bytes.starts_with(b"bplist00"),
                "expected signed AEA1 or binary plist header for '{name}'"
            );
        }
        assert!(resolve_bundled_shortcut_from(&dir, "../../etc/passwd").is_none());
    }

    #[test]
    fn run_pack_shortcut_detects_missing_and_returns_actionable_en_and_ar_prompts() {
        let fake = FakeShortcuts::new(&["Work space", "ULTRON Timer"]);

        assert!(fake.is_installed("ULTRON Timer").unwrap());
        assert!(!fake.is_installed("ULTRON Focus").unwrap());

        let ok = fake
            .run_pack_shortcut("ultron timer", "set|Tea|300", false)
            .expect("case-insensitive match resolves installed name");
        assert_eq!(ok, "ran:ULTRON Timer");
        assert_eq!(
            *fake.calls.lock().unwrap(),
            vec![("ULTRON Timer".to_string(), Some("set|Tea|300".to_string()))]
        );

        let err_en = fake
            .run_pack_shortcut("ULTRON Focus", "Do Not Disturb|on", false)
            .unwrap_err()
            .to_string();
        assert!(err_en.contains("ULTRON Focus"));
        assert!(err_en.contains("ULTRON Shortcuts Pack"));
        assert!(err_en.contains("ULTRON_Focus.shortcut"));

        let err_ar = fake
            .run_pack_shortcut("ULTRON AirDrop", "Everyone", true)
            .unwrap_err()
            .to_string();
        assert!(err_ar.contains("ULTRON AirDrop"));
        assert!(err_ar.contains("ULTRON Shortcuts Pack"));
        assert!(err_ar.contains("غير مثبّت"));
        assert!(err_ar.contains("ULTRON_AirDrop.shortcut"));

        let custom_missing = fake
            .run_named_shortcut("My Missing Workflow", &RunShortcutOptions::default(), false)
            .unwrap_err()
            .to_string();
        assert!(custom_missing.contains("list_shortcuts"));
        assert!(!custom_missing.contains("ULTRON Shortcuts Pack"));
    }

    #[test]
    fn shortcut_name_validation_rejects_empty_control_and_flag_injection() {
        assert!(validate_shortcut_name("").is_err());
        assert!(validate_shortcut_name("   ").is_err());
        assert!(validate_shortcut_name("--evil").is_err());
        assert!(validate_shortcut_name("Bad\nName").is_err());
        assert_eq!(validate_shortcut_name("  Work space  ").unwrap(), "Work space");
    }

    #[test]
    fn pack_status_and_install_pack_open_only_missing_bundled_shortcuts() {
        let fake = FakeShortcuts::new(&["ULTRON Timer", "ULTRON Focus"]);
        let status = fake.pack_status();
        assert_eq!(status.total_count, 15);
        assert_eq!(status.installed_count, 2);
        assert_eq!(status.missing_count, 13);
        assert!(status.list_error.is_none());
        assert!(status.items.iter().all(|item| item.bundled_available));

        let res = fake
            .install_pack(None, false)
            .expect("install missing shortcuts");
        assert_eq!(res.opened_names.len(), 13);
        assert_eq!(res.skipped_already_installed.len(), 2);
        assert!(res.missing_bundle_files.is_empty());
        let opened = fake.opened.lock().unwrap();
        assert_eq!(opened.len(), 13);
        let canonical_dir = std::fs::canonicalize(bundled_shortcuts_dir()).unwrap();
        assert!(opened.iter().all(|p| p.starts_with(&canonical_dir)));
    }

    #[test]
    fn pack_install_filters_selection_and_rejects_symlink_escape() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("ultron-shortcut-sec-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let outside = std::env::temp_dir().join(format!("ultron-outside-{nanos}.shortcut"));
        std::fs::write(&outside, b"AEA1").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, dir.join("ULTRON_Focus.shortcut")).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            r#"{
                "pack_name": "ULTRON Shortcuts Pack",
                "version": "1.0.0",
                "shortcuts": [{
                    "name": "ULTRON Focus",
                    "file": "ULTRON_Focus.shortcut",
                    "domain": "system_settings",
                    "risk": "safe",
                    "app_intent": "test",
                    "input_format": "on|off",
                    "description_en": "test",
                    "description_ar": "اختبار"
                }]
            }"#,
        )
        .unwrap();

        #[cfg(unix)]
        assert!(
            resolve_bundled_shortcut_from(&dir, "ULTRON Focus").is_none(),
            "symlink escaping bundled directory must be refused"
        );

        let fake = FakeShortcuts::new(&[]);
        let single = fake
            .install_pack(Some(&["ULTRON Weather".to_string()]), true)
            .expect("selected install");
        assert_eq!(single.opened_names, vec!["ULTRON Weather".to_string()]);

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_file(&outside);
    }
}
