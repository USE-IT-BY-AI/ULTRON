use crate::settings::SettingsError;
use crate::sidecar::{configure_sidecar_python_cmd, DiscoveredSidecarPaths, PythonSidecarLauncher};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceprintAuditStatus {
    VerifiedStandard,
    VerifiedStrict,
    PttBypass,
    Failed,
    Unenrolled,
    TextIpc,
    Unknown,
}

impl VoiceprintAuditStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::VerifiedStandard => "verified_standard",
            Self::VerifiedStrict => "verified_strict",
            Self::PttBypass => "ptt_bypass",
            Self::Failed => "failed",
            Self::Unenrolled => "unenrolled",
            Self::TextIpc => "text_ipc",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditOutcomeKind {
    Success,
    ClarifyingQuestion,
    Rejected,
    TimedOut,
    CategoryLocked,
    Aborted,
    Error,
}

impl AuditOutcomeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::ClarifyingQuestion => "clarifying_question",
            Self::Rejected => "rejected",
            Self::TimedOut => "timed_out",
            Self::CategoryLocked => "category_locked",
            Self::Aborted => "aborted",
            Self::Error => "error",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditLogEntry {
    pub id: i64,
    pub created_at: String,
    pub created_at_ms: i64,
    pub cmd_id: String,
    pub command_text: String,
    pub voiceprint_status: String,
    pub voiceprint_score: Option<f64>,
    pub handled_by: String,
    pub action: String,
    pub tool_tier: Option<u8>,
    pub tool_name: Option<String>,
    pub action_summary: Option<String>,
    pub outcome: String,
    pub reply_text: String,
    pub error_code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AuditLogQuery {
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub voiceprint_status: Option<String>,
    #[serde(default)]
    pub tool_name: Option<String>,
    #[serde(default)]
    pub start_at: Option<String>,
    #[serde(default)]
    pub end_at: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub offset: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AuditLogPage {
    pub entries: Vec<AuditLogEntry>,
    pub total_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditPurgeScope {
    All,
    DateRange,
}

impl AuditPurgeScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::DateRange => "date_range",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditPurgeRequest {
    pub scope: AuditPurgeScope,
    #[serde(default)]
    pub start_at: Option<String>,
    #[serde(default)]
    pub end_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditPurgeResult {
    pub scope: AuditPurgeScope,
    pub deleted: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditAppendRequest {
    pub cmd_id: String,
    pub command_text: String,
    pub voiceprint_status: VoiceprintAuditStatus,
    #[serde(default)]
    pub voiceprint_score: Option<f64>,
    pub handled_by: String,
    pub action: String,
    pub outcome: AuditOutcomeKind,
    pub reply_text: String,
    #[serde(default)]
    pub error_code: Option<String>,
}

/// Read/purge interface for the local SQLite Audit Log used by Settings without waking Sidecar.
pub trait AuditLogStore: Send + Sync {
    fn query_entries(&self, query: &AuditLogQuery) -> Result<AuditLogPage, SettingsError>;
    fn purge_entries(&self, request: &AuditPurgeRequest) -> Result<AuditPurgeResult, SettingsError>;
    fn append_entry(&self, _request: &AuditAppendRequest) -> Result<(), SettingsError> {
        Ok(())
    }
}

#[derive(Default)]
pub struct NoopAuditLogStore;

impl AuditLogStore for NoopAuditLogStore {
    fn query_entries(&self, _query: &AuditLogQuery) -> Result<AuditLogPage, SettingsError> {
        Ok(AuditLogPage::default())
    }

    fn purge_entries(&self, request: &AuditPurgeRequest) -> Result<AuditPurgeResult, SettingsError> {
        Ok(AuditPurgeResult {
            scope: request.scope,
            deleted: 0,
        })
    }
}

pub struct SidecarCliAuditStore {
    db_path: PathBuf,
    explicit_paths: Option<(PathBuf, PathBuf)>,
}

impl SidecarCliAuditStore {
    pub fn new(db_path: PathBuf) -> Self {
        Self {
            db_path,
            explicit_paths: None,
        }
    }

    pub fn with_paths(db_path: PathBuf, sidecar_dir: PathBuf, python_bin: PathBuf) -> Self {
        Self {
            db_path,
            explicit_paths: Some((sidecar_dir, python_bin)),
        }
    }

    fn resolve_cli_paths(&self) -> Result<DiscoveredSidecarPaths, SettingsError> {
        match &self.explicit_paths {
            Some((sidecar_dir, python_bin)) => Ok(DiscoveredSidecarPaths {
                sidecar_dir: sidecar_dir.clone(),
                python_bin: python_bin.clone(),
                python_home: None,
                voices_dir: None,
            }),
            None => PythonSidecarLauncher::discover_full_paths()
                .map_err(|err| SettingsError::Io(err.to_string())),
        }
    }

    fn run_cli(&self, args: &[String]) -> Result<String, SettingsError> {
        let discovered = self.resolve_cli_paths()?;
        let mut cmd = Command::new(&discovered.python_bin);
        cmd.arg("-m")
            .arg("app.memory.cli")
            .arg("--db")
            .arg(&self.db_path)
            .args(args)
            .current_dir(&discovered.sidecar_dir);
        configure_sidecar_python_cmd(
            &mut cmd,
            discovered.python_home.as_deref(),
            discovered.voices_dir.as_deref(),
        );
        let output = cmd
            .output()
            .map_err(|e| SettingsError::Io(format!("failed to run audit CLI: {e}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(SettingsError::Io(if stderr.is_empty() {
                format!("audit CLI exited with status {}", output.status)
            } else {
                stderr
            }));
        }

        String::from_utf8(output.stdout)
            .map_err(|e| SettingsError::Serialization(format!("invalid UTF-8 from audit CLI: {e}")))
    }
}

fn push_opt_flag(args: &mut Vec<String>, flag: &str, value: Option<&str>) {
    if let Some(raw) = value {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            args.push(flag.to_string());
            args.push(trimmed.to_string());
        }
    }
}

impl AuditLogStore for SidecarCliAuditStore {
    fn query_entries(&self, query: &AuditLogQuery) -> Result<AuditLogPage, SettingsError> {
        let mut args = vec!["query".to_string()];
        push_opt_flag(&mut args, "--search", query.search.as_deref());
        push_opt_flag(&mut args, "--outcome", query.outcome.as_deref());
        push_opt_flag(
            &mut args,
            "--voiceprint-status",
            query.voiceprint_status.as_deref(),
        );
        push_opt_flag(&mut args, "--tool-name", query.tool_name.as_deref());
        push_opt_flag(&mut args, "--start-at", query.start_at.as_deref());
        push_opt_flag(&mut args, "--end-at", query.end_at.as_deref());
        if let Some(limit) = query.limit {
            args.push("--limit".to_string());
            args.push(limit.to_string());
        }
        if let Some(offset) = query.offset {
            args.push("--offset".to_string());
            args.push(offset.to_string());
        }

        let stdout = self.run_cli(&args)?;
        serde_json::from_str::<AuditLogPage>(&stdout)
            .map_err(|e| SettingsError::Serialization(format!("failed to parse audit page: {e}")))
    }

    fn purge_entries(&self, request: &AuditPurgeRequest) -> Result<AuditPurgeResult, SettingsError> {
        if request.scope == AuditPurgeScope::DateRange
            && request
                .start_at
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_none()
            && request
                .end_at
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_none()
        {
            return Err(SettingsError::Validation(
                "Date-range purge requires start_at or end_at.".to_string(),
            ));
        }

        let mut args = vec![
            "purge".to_string(),
            "--scope".to_string(),
            request.scope.as_str().to_string(),
        ];
        push_opt_flag(&mut args, "--start-at", request.start_at.as_deref());
        push_opt_flag(&mut args, "--end-at", request.end_at.as_deref());

        let stdout = self.run_cli(&args)?;
        serde_json::from_str::<AuditPurgeResult>(&stdout)
            .map_err(|e| SettingsError::Serialization(format!("failed to parse purge result: {e}")))
    }

    fn append_entry(&self, request: &AuditAppendRequest) -> Result<(), SettingsError> {
        let mut args = vec![
            "append".to_string(),
            "--cmd-id".to_string(),
            request.cmd_id.clone(),
            "--command-text".to_string(),
            request.command_text.clone(),
            "--voiceprint-status".to_string(),
            request.voiceprint_status.as_str().to_string(),
            "--handled-by".to_string(),
            request.handled_by.clone(),
            "--action".to_string(),
            request.action.clone(),
            "--outcome".to_string(),
            request.outcome.as_str().to_string(),
            "--reply-text".to_string(),
            request.reply_text.clone(),
        ];
        if let Some(score) = request.voiceprint_score {
            args.push("--voiceprint-score".to_string());
            args.push(score.to_string());
        }
        if let Some(err_code) = &request.error_code {
            args.push("--error-code".to_string());
            args.push(err_code.clone());
        }
        let _ = self.run_cli(&args)?;
        Ok(())
    }
}
