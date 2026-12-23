use super::{run_checked_command, run_osascript, OsToolError};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

const ALLOWED_TEXTUTIL_FORMATS: &[&str] = &[
    "txt",
    "html",
    "rtf",
    "rtfd",
    "doc",
    "docx",
    "wordml",
    "odt",
    "webarchive",
];

const ALLOWED_SIPS_FORMATS: &[&str] = &[
    "jpeg", "jpg", "png", "tiff", "gif", "bmp", "heic", "webp", "pdf",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMetadataInfo {
    pub path: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub modified_epoch_secs: Option<u64>,
    pub kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageConvertOptions {
    pub input_path: String,
    pub output_path: String,
    pub format: Option<String>,
    pub max_dimension: Option<u32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub overwrite: bool,
}

pub fn expand_tilde_path(raw: &str) -> Result<PathBuf, OsToolError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(OsToolError::InvalidInput("file path cannot be empty".to_string()));
    }
    if trimmed.contains('\0') {
        return Err(OsToolError::InvalidInput(
            "file path contains invalid NUL byte".to_string(),
        ));
    }
    if trimmed == "~" {
        let home = std::env::var_os("HOME")
            .ok_or_else(|| OsToolError::Execution("HOME environment variable is unset".to_string()))?;
        return Ok(PathBuf::from(home));
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        let home = std::env::var_os("HOME")
            .ok_or_else(|| OsToolError::Execution("HOME environment variable is unset".to_string()))?;
        return Ok(PathBuf::from(home).join(rest));
    }
    Ok(PathBuf::from(trimmed))
}

fn ensure_exists(path: &Path) -> Result<(), OsToolError> {
    if !path.exists() {
        return Err(OsToolError::InvalidInput(format!(
            "path does not exist: {}",
            path.display()
        )));
    }
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path, overwrite: bool) -> Result<(), OsToolError> {
    if let Ok(meta) = fs::symlink_metadata(src) {
        if meta.file_type().is_symlink() {
            return Err(OsToolError::InvalidInput(format!(
                "refusing to follow root symlink during recursive copy: {}",
                src.display()
            )));
        }
    }
    if let Ok(canon_src) = fs::canonicalize(src) {
        let candidate = dst
            .parent()
            .and_then(|p| fs::canonicalize(p).ok())
            .map(|p| match dst.file_name() {
                Some(name) => p.join(name),
                None => p,
            })
            .unwrap_or_else(|| dst.to_path_buf());
        if candidate == canon_src || candidate.starts_with(&canon_src) {
            return Err(OsToolError::InvalidInput(format!(
                "cannot copy directory '{}' into itself or a descendant '{}'",
                src.display(),
                dst.display()
            )));
        }
    }
    if dst.exists() {
        if !overwrite {
            return Err(OsToolError::InvalidInput(format!(
                "destination already exists: {}",
                dst.display()
            )));
        }
        if dst.is_file() {
            fs::remove_file(dst)
                .map_err(|e| OsToolError::Execution(format!("failed to replace file: {e}")))?;
        }
    }
    fs::create_dir_all(dst)
        .map_err(|e| OsToolError::Execution(format!("failed to create directory: {e}")))?;
    let entries = fs::read_dir(src)
        .map_err(|e| OsToolError::Execution(format!("failed to read directory: {e}")))?;
    for entry in entries {
        let entry = entry.map_err(|e| OsToolError::Execution(e.to_string()))?;
        let src_child = entry.path();
        let dst_child = dst.join(entry.file_name());
        let meta = fs::symlink_metadata(&src_child)
            .map_err(|e| OsToolError::Execution(format!("failed to inspect entry: {e}")))?;
        if meta.file_type().is_symlink() {
            return Err(OsToolError::InvalidInput(format!(
                "refusing to follow symlink during recursive copy: {}",
                src_child.display()
            )));
        }
        if meta.is_dir() {
            copy_dir_recursive(&src_child, &dst_child, overwrite)?;
        } else {
            if let Ok(dst_meta) = fs::symlink_metadata(&dst_child) {
                if dst_meta.file_type().is_symlink() {
                    return Err(OsToolError::InvalidInput(format!(
                        "refusing to overwrite symlink destination: {}",
                        dst_child.display()
                    )));
                }
            }
            if dst_child.exists() && !overwrite {
                return Err(OsToolError::InvalidInput(format!(
                    "destination already exists: {}",
                    dst_child.display()
                )));
            }
            fs::copy(&src_child, &dst_child)
                .map_err(|e| OsToolError::Execution(format!("failed to copy file: {e}")))?;
        }
    }
    Ok(())
}

pub fn build_spotlight_predicate(query: &str, file_type: Option<&str>, by_name: bool) -> String {
    let escape_single = |s: &str| s.replace('\\', "\\\\").replace('\'', "\\'");
    let escaped_q = escape_single(query);
    if let Some(ft) = file_type.map(str::trim).filter(|s| !s.is_empty()) {
        let escaped_ft = escape_single(ft);
        if by_name {
            format!(
                "kMDItemFSName == '*{escaped_q}*'cd && (kMDItemContentTypeTree == '*{escaped_ft}*'cd || kMDItemKind == '*{escaped_ft}*'cd)"
            )
        } else {
            format!(
                "(kMDItemFSName == '*{escaped_q}*'cd || kMDItemTextContent == '*{escaped_q}*'cd) && (kMDItemContentTypeTree == '*{escaped_ft}*'cd || kMDItemKind == '*{escaped_ft}*'cd)"
            )
        }
    } else {
        query.to_string()
    }
}

fn is_valid_dev_disk_path(s: &str) -> bool {
    let Some(rest) = s
        .strip_prefix("/dev/rdisk")
        .or_else(|| s.strip_prefix("/dev/disk"))
    else {
        return false;
    };
    is_valid_disk_unit(rest)
}

fn is_valid_disk_unit(s: &str) -> bool {
    let mut parts = s.split('s');
    let Some(first) = parts.next() else {
        return false;
    };
    if first.is_empty() || !first.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    parts.all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

fn is_boot_disk0(trimmed: &str) -> bool {
    let lower = trimmed.to_ascii_lowercase();
    let unit = lower
        .strip_prefix("/dev/rdisk")
        .or_else(|| lower.strip_prefix("/dev/disk"))
        .or_else(|| lower.strip_prefix("disk"))
        .unwrap_or("");
    unit == "0"
        || unit
            .strip_prefix("0s")
            .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()))
}

pub fn validate_disk_identifier(raw: &str) -> Result<String, OsToolError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.chars().any(char::is_control)
        || trimmed.contains("..")
    {
        return Err(OsToolError::InvalidInput(
            "disk identifier or volume name is invalid".to_string(),
        ));
    }
    if trimmed.contains('/') && !is_valid_dev_disk_path(trimmed) {
        return Err(OsToolError::InvalidInput(
            "disk path must match /dev/diskN[sM]".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

pub fn validate_disk_identifier_for_eject(raw: &str) -> Result<String, OsToolError> {
    let valid = validate_disk_identifier(raw)?;
    if is_boot_disk0(&valid) {
        return Err(OsToolError::InvalidInput(
            "refusing to eject internal boot disk0".to_string(),
        ));
    }
    Ok(valid)
}

pub fn parse_diskutil_list(raw: &str) -> Vec<String> {
    raw.lines()
        .map(str::trim)
        .filter(|line| {
            line.starts_with("/dev/disk")
                || line.contains("Apple_APFS")
                || line.contains("Apple_HFS")
                || line.contains("DOS_FAT")
                || line.contains("ExFAT")
        })
        .map(str::to_string)
        .collect()
}

pub trait FileManagerAdapter: Send + Sync {
    fn search_files(
        &self,
        query: &str,
        scope_dir: Option<&str>,
        file_type: Option<&str>,
        by_name: bool,
        limit: usize,
    ) -> Result<Vec<String>, OsToolError>;
    fn file_metadata(&self, path: &str) -> Result<FileMetadataInfo, OsToolError>;
    fn open_path(&self, path: &str, app_name: Option<&str>) -> Result<String, OsToolError>;
    fn reveal_in_finder(&self, path: &str) -> Result<String, OsToolError>;
    fn create_folder(
        &self,
        parent_path: Option<&str>,
        folder_name: &str,
    ) -> Result<String, OsToolError>;
    fn copy_path(&self, source: &str, dest: &str, overwrite: bool) -> Result<String, OsToolError>;
    fn move_or_rename(&self, source: &str, dest: &str) -> Result<String, OsToolError>;
    fn trash_paths(&self, paths: &[String]) -> Result<Vec<String>, OsToolError>;
    fn empty_trash(&self) -> Result<String, OsToolError>;
    fn compress_paths(
        &self,
        source_paths: &[String],
        output_zip_path: &str,
        overwrite: bool,
    ) -> Result<String, OsToolError>;
    fn convert_image(&self, opts: &ImageConvertOptions) -> Result<String, OsToolError>;
    fn convert_document(
        &self,
        input_path: &str,
        format: &str,
        output_path: Option<&str>,
        overwrite: bool,
    ) -> Result<String, OsToolError>;
    fn finder_selection(&self) -> Result<Vec<String>, OsToolError> {
        Err(OsToolError::Execution(
            "finder_selection is not implemented for this adapter".to_string(),
        ))
    }
    fn list_disks(&self) -> Result<Vec<String>, OsToolError> {
        Err(OsToolError::Execution(
            "list_disks is not implemented for this adapter".to_string(),
        ))
    }
    fn mount_disk(&self, disk: &str) -> Result<String, OsToolError> {
        let _ = disk;
        Err(OsToolError::Execution(
            "mount_disk is not implemented for this adapter".to_string(),
        ))
    }
    fn eject_disk(&self, disk: &str) -> Result<String, OsToolError> {
        let _ = disk;
        Err(OsToolError::Execution(
            "eject_disk is not implemented for this adapter".to_string(),
        ))
    }
}

#[derive(Default)]
pub struct MacOsFileManager;

impl FileManagerAdapter for MacOsFileManager {
    fn search_files(
        &self,
        query: &str,
        scope_dir: Option<&str>,
        file_type: Option<&str>,
        by_name: bool,
        limit: usize,
    ) -> Result<Vec<String>, OsToolError> {
        let q = query.trim();
        if q.is_empty() || q.contains('\0') {
            return Err(OsToolError::InvalidInput("search query cannot be empty".to_string()));
        }
        let max_results = limit.clamp(1, 50);
        let mut args: Vec<String> = Vec::new();
        if let Some(dir) = scope_dir.map(str::trim).filter(|s| !s.is_empty()) {
            let expanded = expand_tilde_path(dir)?;
            ensure_exists(&expanded)?;
            args.push("-onlyin".to_string());
            args.push(expanded.to_string_lossy().to_string());
        }

        if by_name && file_type.is_none() {
            args.push("-name".to_string());
            args.push(q.to_string());
        } else {
            args.push(build_spotlight_predicate(q, file_type, by_name));
        }

        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let stdout = run_checked_command("/usr/bin/mdfind", &arg_refs, "Spotlight search failed")?;

        let results = stdout
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .take(max_results)
            .map(str::to_string)
            .collect();
        Ok(results)
    }

    fn file_metadata(&self, path: &str) -> Result<FileMetadataInfo, OsToolError> {
        let p = expand_tilde_path(path)?;
        ensure_exists(&p)?;
        let meta = fs::metadata(&p)
            .map_err(|e| OsToolError::Execution(format!("metadata failed: {e}")))?;
        let modified_epoch_secs = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs());

        let kind = Command::new("/usr/bin/mdls")
            .args(["-name", "kMDItemKind", "-raw"])
            .arg(&p)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty() && s != "(null)");

        Ok(FileMetadataInfo {
            path: p.display().to_string(),
            is_dir: meta.is_dir(),
            size_bytes: meta.len(),
            modified_epoch_secs,
            kind,
        })
    }

    fn open_path(&self, path: &str, app_name: Option<&str>) -> Result<String, OsToolError> {
        let p = expand_tilde_path(path)?;
        ensure_exists(&p)?;
        let p_str = p.to_string_lossy().to_string();
        let mut args = Vec::new();
        if let Some(app) = app_name.map(str::trim).filter(|s| !s.is_empty()) {
            args.push("-a");
            args.push(app);
        }
        args.push(&p_str);
        run_checked_command("/usr/bin/open", &args, &format!("failed to open {}", p.display()))?;
        Ok(p.display().to_string())
    }

    fn reveal_in_finder(&self, path: &str) -> Result<String, OsToolError> {
        let p = expand_tilde_path(path)?;
        ensure_exists(&p)?;
        let p_str = p.to_string_lossy().to_string();
        run_checked_command("/usr/bin/open", &["-R", &p_str], "failed to reveal in Finder")?;
        Ok(p.display().to_string())
    }

    fn create_folder(
        &self,
        parent_path: Option<&str>,
        folder_name: &str,
    ) -> Result<String, OsToolError> {
        let name = folder_name.trim();
        if name.is_empty() || name.contains('\0') {
            return Err(OsToolError::InvalidInput("folder_name is required".to_string()));
        }
        let target = if let Some(parent) = parent_path.map(str::trim).filter(|s| !s.is_empty()) {
            expand_tilde_path(parent)?.join(name)
        } else {
            expand_tilde_path(name)?
        };
        fs::create_dir_all(&target)
            .map_err(|e| OsToolError::Execution(format!("failed to create folder: {e}")))?;
        Ok(target.display().to_string())
    }

    fn copy_path(&self, source: &str, dest: &str, overwrite: bool) -> Result<String, OsToolError> {
        let src = expand_tilde_path(source)?;
        let mut dst = expand_tilde_path(dest)?;
        ensure_exists(&src)?;

        if dst.is_dir() {
            if let Some(name) = src.file_name() {
                dst = dst.join(name);
            }
        }
        if src.is_dir() {
            copy_dir_recursive(&src, &dst, overwrite)?;
        } else {
            if dst.exists() && !overwrite {
                return Err(OsToolError::InvalidInput(format!(
                    "destination already exists: {}",
                    dst.display()
                )));
            }
            if let Some(parent) = dst.parent() {
                if !parent.exists() {
                    fs::create_dir_all(parent).map_err(|e| {
                        OsToolError::Execution(format!("failed to create parent directory: {e}"))
                    })?;
                }
            }
            fs::copy(&src, &dst)
                .map_err(|e| OsToolError::Execution(format!("failed to copy file: {e}")))?;
        }
        Ok(dst.display().to_string())
    }

    fn move_or_rename(&self, source: &str, dest: &str) -> Result<String, OsToolError> {
        let src = expand_tilde_path(source)?;
        let mut dst = expand_tilde_path(dest)?;
        ensure_exists(&src)?;

        if dst.is_dir() {
            if let Some(name) = src.file_name() {
                dst = dst.join(name);
            }
        }
        if let Some(parent) = dst.parent() {
            if !parent.exists() {
                fs::create_dir_all(parent).map_err(|e| {
                    OsToolError::Execution(format!("failed to create destination directory: {e}"))
                })?;
            }
        }
        fs::rename(&src, &dst)
            .map_err(|e| OsToolError::Execution(format!("failed to move/rename path: {e}")))?;
        Ok(dst.display().to_string())
    }

    fn trash_paths(&self, paths: &[String]) -> Result<Vec<String>, OsToolError> {
        if paths.is_empty() {
            return Err(OsToolError::InvalidInput(
                "at least one path is required to move to Trash".to_string(),
            ));
        }
        let mut resolved = Vec::with_capacity(paths.len());
        for raw in paths {
            let p = expand_tilde_path(raw)?;
            ensure_exists(&p)?;
            resolved.push(p);
        }
        trash::delete_all(&resolved)
            .map_err(|e| OsToolError::Execution(format!("failed to move to Trash: {e}")))?;
        Ok(resolved.into_iter().map(|p| p.display().to_string()).collect())
    }

    fn empty_trash(&self) -> Result<String, OsToolError> {
        run_checked_command(
            "/usr/bin/osascript",
            &["-e", r#"tell application "Finder" to empty trash"#],
            "failed to empty Trash",
        )?;
        Ok("Trash emptied".to_string())
    }

    fn compress_paths(
        &self,
        source_paths: &[String],
        output_zip_path: &str,
        overwrite: bool,
    ) -> Result<String, OsToolError> {
        if source_paths.is_empty() {
            return Err(OsToolError::InvalidInput(
                "at least one source path is required to compress".to_string(),
            ));
        }
        let out = expand_tilde_path(output_zip_path)?;
        if out.exists() && !overwrite {
            return Err(OsToolError::InvalidInput(format!(
                "output archive already exists: {}",
                out.display()
            )));
        }
        if let Some(parent) = out.parent() {
            if !parent.exists() {
                fs::create_dir_all(parent).map_err(|e| {
                    OsToolError::Execution(format!("failed to create archive parent directory: {e}"))
                })?;
            }
        }
        if out.exists() && overwrite {
            let _ = fs::remove_file(&out);
        }

        if source_paths.len() == 1 {
            let src = expand_tilde_path(&source_paths[0])?;
            ensure_exists(&src)?;
            let src_s = src.to_string_lossy().to_string();
            let out_s = out.to_string_lossy().to_string();
            run_checked_command(
                "/usr/bin/ditto",
                &["-c", "-k", "--sequesterRsrc", "--keepParent", &src_s, &out_s],
                "ditto compression failed",
            )?;
            return Ok(out.display().to_string());
        }

        let mut resolved = Vec::with_capacity(source_paths.len());
        for raw in source_paths {
            let p = expand_tilde_path(raw)?;
            ensure_exists(&p)?;
            resolved.push(p.to_string_lossy().to_string());
        }
        let out_s = out.to_string_lossy().to_string();
        let mut args: Vec<&str> = vec!["-r", &out_s];
        for p in &resolved {
            args.push(p.as_str());
        }
        run_checked_command("/usr/bin/zip", &args, "zip compression failed")?;
        Ok(out.display().to_string())
    }

    fn convert_image(&self, opts: &ImageConvertOptions) -> Result<String, OsToolError> {
        let src = expand_tilde_path(&opts.input_path)?;
        ensure_exists(&src)?;
        let dst = expand_tilde_path(&opts.output_path)?;
        if dst.exists() && !opts.overwrite {
            return Err(OsToolError::InvalidInput(format!(
                "output image already exists: {}",
                dst.display()
            )));
        }
        if let Some(parent) = dst.parent() {
            if !parent.exists() {
                fs::create_dir_all(parent).map_err(|e| {
                    OsToolError::Execution(format!("failed to create output directory: {e}"))
                })?;
            }
        }

        let mut args: Vec<String> = Vec::new();
        if let Some(fmt) = opts.format.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let fmt_lower = fmt.to_lowercase();
            let normalized = if fmt_lower == "jpg" {
                "jpeg"
            } else {
                fmt_lower.as_str()
            };
            if !ALLOWED_SIPS_FORMATS.contains(&fmt_lower.as_str()) {
                return Err(OsToolError::InvalidInput(format!(
                    "unsupported image format '{fmt}'"
                )));
            }
            args.push("-s".to_string());
            args.push("format".to_string());
            args.push(normalized.to_string());
        }
        if let Some(max_dim) = opts.max_dimension {
            args.push("-Z".to_string());
            args.push(max_dim.to_string());
        } else if let (Some(w), Some(h)) = (opts.width, opts.height) {
            args.push("-z".to_string());
            args.push(h.to_string());
            args.push(w.to_string());
        } else if let Some(w) = opts.width {
            args.push("--resampleWidth".to_string());
            args.push(w.to_string());
        } else if let Some(h) = opts.height {
            args.push("--resampleHeight".to_string());
            args.push(h.to_string());
        }

        args.push(src.to_string_lossy().to_string());
        args.push("--out".to_string());
        args.push(dst.to_string_lossy().to_string());
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        run_checked_command("/usr/bin/sips", &arg_refs, "sips failed")?;
        Ok(dst.display().to_string())
    }

    fn convert_document(
        &self,
        input_path: &str,
        format: &str,
        output_path: Option<&str>,
        overwrite: bool,
    ) -> Result<String, OsToolError> {
        let src = expand_tilde_path(input_path)?;
        ensure_exists(&src)?;
        let fmt = format.trim().to_lowercase();
        if !ALLOWED_TEXTUTIL_FORMATS.contains(&fmt.as_str()) {
            return Err(OsToolError::InvalidInput(format!(
                "unsupported document conversion format '{format}'"
            )));
        }
        let dst = if let Some(raw_out) = output_path.map(str::trim).filter(|s| !s.is_empty()) {
            expand_tilde_path(raw_out)?
        } else {
            src.with_extension(&fmt)
        };
        if dst.exists() && !overwrite {
            return Err(OsToolError::InvalidInput(format!(
                "output document already exists: {}",
                dst.display()
            )));
        }
        let src_s = src.to_string_lossy().to_string();
        let dst_s = dst.to_string_lossy().to_string();
        run_checked_command(
            "/usr/bin/textutil",
            &["-convert", &fmt, &src_s, "-output", &dst_s],
            "textutil failed",
        )?;
        Ok(dst.display().to_string())
    }

    fn finder_selection(&self) -> Result<Vec<String>, OsToolError> {
        let script = r#"tell application "Finder"
    set selItems to selection as alias list
    set outPaths to {}
    repeat with anItem in selItems
        set end of outPaths to POSIX path of anItem
    end repeat
    set AppleScript's text item delimiters to linefeed
    return outPaths as string
end tell"#;
        let out = run_osascript(script, &[], "get Finder selection")?;
        Ok(out
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect())
    }

    fn list_disks(&self) -> Result<Vec<String>, OsToolError> {
        let out = run_checked_command("/usr/sbin/diskutil", &["list"], "list disks")?;
        Ok(parse_diskutil_list(&out))
    }

    fn mount_disk(&self, disk: &str) -> Result<String, OsToolError> {
        let valid = validate_disk_identifier(disk)?;
        run_checked_command("/usr/sbin/diskutil", &["mount", &valid], "mount disk")?;
        Ok(valid)
    }

    fn eject_disk(&self, disk: &str) -> Result<String, OsToolError> {
        let valid = validate_disk_identifier_for_eject(disk)?;
        run_checked_command("/usr/sbin/diskutil", &["eject", &valid], "eject disk")?;
        Ok(valid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_workspace(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("ultron-files-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn expand_tilde_path_expands_home_and_rejects_empty_or_nul() {
        assert!(matches!(expand_tilde_path("   "), Err(OsToolError::InvalidInput(_))));
        assert!(matches!(expand_tilde_path("a\0b"), Err(OsToolError::InvalidInput(_))));
        let home = std::env::var("HOME").unwrap();
        assert_eq!(expand_tilde_path("~/Desktop").unwrap(), PathBuf::from(&home).join("Desktop"));
        assert_eq!(expand_tilde_path("~").unwrap(), PathBuf::from(&home));
    }

    #[test]
    fn file_manager_creates_copies_moves_compresses_and_converts_real_files() {
        let root = temp_workspace("ops");
        let mgr = MacOsFileManager;

        let created_dir = mgr
            .create_folder(Some(&root.to_string_lossy()), "assets/nested")
            .expect("create folder");
        let src_file = PathBuf::from(&created_dir).join("note.txt");
        fs::write(&src_file, "hello ultron").unwrap();

        let meta = mgr
            .file_metadata(&src_file.to_string_lossy())
            .expect("file metadata");
        assert!(!meta.is_dir);
        assert_eq!(meta.size_bytes, 12);

        let copied = PathBuf::from(&created_dir).join("note_copy.txt");
        mgr.copy_path(&src_file.to_string_lossy(), &copied.to_string_lossy(), false)
            .expect("copy without overwrite");
        assert!(copied.exists());

        // Overwrite=false must reject existing target
        assert!(matches!(
            mgr.copy_path(&src_file.to_string_lossy(), &copied.to_string_lossy(), false),
            Err(OsToolError::InvalidInput(_))
        ));

        fs::write(&src_file, "updated content").unwrap();
        mgr.copy_path(&src_file.to_string_lossy(), &copied.to_string_lossy(), true)
            .expect("copy with overwrite=true");
        assert_eq!(fs::read_to_string(&copied).unwrap(), "updated content");

        let moved = PathBuf::from(&created_dir).join("note_moved.txt");
        mgr.move_or_rename(&copied.to_string_lossy(), &moved.to_string_lossy())
            .expect("move/rename");
        assert!(!copied.exists());
        assert!(moved.exists());

        let zip_path = root.join("bundle.zip");
        mgr.compress_paths(std::slice::from_ref(&created_dir), &zip_path.to_string_lossy(), false)
            .expect("compress with ditto");
        assert!(zip_path.exists());
        assert!(fs::metadata(&zip_path).unwrap().len() > 0);
        // Existing zip must fail without overwrite=true, and succeed with overwrite=true
        assert!(matches!(
            mgr.compress_paths(std::slice::from_ref(&created_dir), &zip_path.to_string_lossy(), false),
            Err(OsToolError::InvalidInput(_))
        ));
        mgr.compress_paths(std::slice::from_ref(&created_dir), &zip_path.to_string_lossy(), true)
            .expect("compress with overwrite=true");

        let pred = build_spotlight_predicate("O'Reilly\\book", Some("pdf"), true);
        assert!(pred.contains(r"O\'Reilly\\book"));
        assert!(!pred.contains("O'Reilly"));

        #[cfg(target_os = "macos")]
        {
            let html_out = PathBuf::from(&created_dir).join("note.html");
            mgr.convert_document(
                &src_file.to_string_lossy(),
                "html",
                Some(&html_out.to_string_lossy()),
                false,
            )
            .expect("convert txt to html via textutil");
            assert!(html_out.exists());

            // Non-overwrite conversion must refuse to overwrite an existing output document
            assert!(matches!(
                mgr.convert_document(
                    &src_file.to_string_lossy(),
                    "html",
                    Some(&html_out.to_string_lossy()),
                    false,
                ),
                Err(OsToolError::InvalidInput(_))
            ));

            // Unsupported format must be rejected cleanly
            assert!(matches!(
                mgr.convert_document(&src_file.to_string_lossy(), "exe", None, false),
                Err(OsToolError::InvalidInput(_))
            ));
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn diskutil_list_parsing_and_identifier_validation() {
        let sample = "\
/dev/disk0 (internal, physical):\n\
   #:                       TYPE NAME                    SIZE       IDENTIFIER\n\
   1:                Apple_APFS Container disk3         494.4 GB   disk0s2\n\
/dev/disk4 (external, physical):\n\
   1:                ExFAT USB_DRIVE                    32.0 GB    disk4s1\n";
        let disks = parse_diskutil_list(sample);
        assert_eq!(disks.len(), 4);
        assert!(disks[0].starts_with("/dev/disk0"));
        assert!(disks[3].contains("USB_DRIVE"));

        assert_eq!(validate_disk_identifier(" disk4s1 ").unwrap(), "disk4s1");
        assert_eq!(
            validate_disk_identifier("/dev/disk4s1").unwrap(),
            "/dev/disk4s1"
        );
        assert_eq!(
            validate_disk_identifier("My USB Drive").unwrap(),
            "My USB Drive"
        );
        assert!(validate_disk_identifier("").is_err());
        assert!(validate_disk_identifier("-force").is_err());
        assert!(validate_disk_identifier("disk4\0s1").is_err());
        assert!(validate_disk_identifier("/dev/tty").is_err());
        assert!(validate_disk_identifier("../../foo").is_err());
        assert!(validate_disk_identifier_for_eject("disk0").is_err());
        assert!(validate_disk_identifier_for_eject("/dev/disk0s2").is_err());
        assert_eq!(
            validate_disk_identifier_for_eject("disk4s1").unwrap(),
            "disk4s1"
        );
    }

    #[cfg(unix)]
    #[test]
    fn copy_dir_recursive_rejects_symlink_cycle_and_out_of_tree_symlink() {
        use std::os::unix::fs::symlink;

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("ultron-symlink-test-{}-{nanos}", std::process::id()));
        let outside = std::env::temp_dir().join(format!("ultron-symlink-out-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let secret = outside.join("secret.txt");
        fs::write(&secret, "top-secret").unwrap();

        // 1) Out-of-tree symlink inside src
        let src_escape = root.join("src_escape");
        fs::create_dir_all(&src_escape).unwrap();
        symlink(&secret, src_escape.join("leak.txt")).unwrap();
        let dst_escape = root.join("dst_escape");
        assert!(matches!(
            copy_dir_recursive(&src_escape, &dst_escape, false),
            Err(OsToolError::InvalidInput(_))
        ));
        assert!(!dst_escape.join("leak.txt").exists());

        // 2) Directory symlink cycle inside src
        let src_cycle = root.join("src_cycle");
        fs::create_dir_all(&src_cycle).unwrap();
        symlink(&src_cycle, src_cycle.join("loop")).unwrap();
        let dst_cycle = root.join("dst_cycle");
        assert!(matches!(
            copy_dir_recursive(&src_cycle, &dst_cycle, false),
            Err(OsToolError::InvalidInput(_))
        ));

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }
}
