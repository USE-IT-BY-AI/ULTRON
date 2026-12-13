use super::{run_checked_command, OsToolError};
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
        if src_child.is_dir() {
            copy_dir_recursive(&src_child, &dst_child, overwrite)?;
        } else {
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
    ) -> Result<String, OsToolError>;
    fn convert_image(&self, opts: &ImageConvertOptions) -> Result<String, OsToolError>;
    fn convert_document(
        &self,
        input_path: &str,
        format: &str,
        output_path: Option<&str>,
        overwrite: bool,
    ) -> Result<String, OsToolError>;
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
        let mut cmd = Command::new("/usr/bin/mdfind");
        if let Some(dir) = scope_dir.map(str::trim).filter(|s| !s.is_empty()) {
            let expanded = expand_tilde_path(dir)?;
            ensure_exists(&expanded)?;
            cmd.arg("-onlyin").arg(expanded);
        }

        if by_name && file_type.is_none() {
            cmd.arg("-name").arg(q);
        } else {
            let escaped_q = q.replace('"', "\\\"");
            if let Some(ft) = file_type.map(str::trim).filter(|s| !s.is_empty()) {
                let escaped_ft = ft.replace('"', "\\\"");
                let predicate = if by_name {
                    format!(
                        "kMDItemFSName == '*{escaped_q}*'cd && (kMDItemContentTypeTree == '*{escaped_ft}*'cd || kMDItemKind == '*{escaped_ft}*'cd)"
                    )
                } else {
                    format!(
                        "(kMDItemFSName == '*{escaped_q}*'cd || kMDItemTextContent == '*{escaped_q}*'cd) && (kMDItemContentTypeTree == '*{escaped_ft}*'cd || kMDItemKind == '*{escaped_ft}*'cd)"
                    )
                };
                cmd.arg(predicate);
            } else {
                cmd.arg(q);
            }
        }

        let output = cmd
            .output()
            .map_err(|e| OsToolError::Execution(format!("Spotlight mdfind failed: {e}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(OsToolError::Execution(format!(
                "Spotlight search failed: {stderr}"
            )));
        }

        let results = String::from_utf8_lossy(&output.stdout)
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
        let mut cmd = Command::new("/usr/bin/open");
        if let Some(app) = app_name.map(str::trim).filter(|s| !s.is_empty()) {
            cmd.arg("-a").arg(app);
        }
        cmd.arg(&p);
        let output = cmd
            .output()
            .map_err(|e| OsToolError::Execution(format!("failed to open path: {e}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(OsToolError::Execution(if stderr.is_empty() {
                format!("failed to open {}", p.display())
            } else {
                stderr
            }));
        }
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
    ) -> Result<String, OsToolError> {
        if source_paths.is_empty() {
            return Err(OsToolError::InvalidInput(
                "at least one source path is required to compress".to_string(),
            ));
        }
        let out = expand_tilde_path(output_zip_path)?;
        if let Some(parent) = out.parent() {
            if !parent.exists() {
                fs::create_dir_all(parent).map_err(|e| {
                    OsToolError::Execution(format!("failed to create archive parent directory: {e}"))
                })?;
            }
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
            resolved.push(p);
        }
        let mut cmd = Command::new("/usr/bin/zip");
        cmd.arg("-r").arg(&out);
        for p in &resolved {
            cmd.arg(p);
        }
        let output = cmd
            .output()
            .map_err(|e| OsToolError::Execution(format!("zip compression failed: {e}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(OsToolError::Execution(format!(
                "zip compression failed: {stderr}"
            )));
        }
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

        let mut cmd = Command::new("/usr/bin/sips");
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
            cmd.args(["-s", "format", normalized]);
        }
        if let Some(max_dim) = opts.max_dimension {
            cmd.arg("-Z").arg(max_dim.to_string());
        } else if let (Some(w), Some(h)) = (opts.width, opts.height) {
            cmd.args(["-z", &h.to_string(), &w.to_string()]);
        } else if let Some(w) = opts.width {
            cmd.args(["--resampleWidth", &w.to_string()]);
        } else if let Some(h) = opts.height {
            cmd.args(["--resampleHeight", &h.to_string()]);
        }

        cmd.arg(&src).arg("--out").arg(&dst);
        let output = cmd
            .output()
            .map_err(|e| OsToolError::Execution(format!("sips failed: {e}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(OsToolError::Execution(format!("sips failed: {stderr}")));
        }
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
        mgr.compress_paths(&[created_dir.clone()], &zip_path.to_string_lossy())
            .expect("compress with ditto");
        assert!(zip_path.exists());
        assert!(fs::metadata(&zip_path).unwrap().len() > 0);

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
}
