use crate::safety::confirmation::normalize_tier1_operation;
use crate::safety::{
    CategoryLock, ConfirmationChannel, PendingConfirmation, SensitiveActionTarget,
};
use crate::settings::audit::{
    AuditAppendRequest, AuditLogPage, AuditLogQuery, AuditPurgeRequest, AuditPurgeResult,
    AuditPurgeScope, VoiceprintAuditStatus,
};
use crate::settings::{RuntimeSlotConfig, RuntimeSttConfig, RuntimeTtsConfig, TtsProviderId};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::{mpsc, Arc};
use tokio::sync::mpsc as tokio_mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpcError {
    InvalidUrl(String),
    InvalidHeader(String),
    Handshake(String),
    Serialize(String),
    Deserialize(String),
    Transport(String),
    UnexpectedBinary,
}

impl fmt::Display for IpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl(msg) => write!(f, "invalid websocket URL: {msg}"),
            Self::InvalidHeader(msg) => write!(f, "invalid authorization header: {msg}"),
            Self::Handshake(msg) => write!(f, "authenticated WebSocket handshake failed: {msg}"),
            Self::Serialize(msg) => write!(f, "failed to serialize IPC message: {msg}"),
            Self::Deserialize(msg) => write!(f, "invalid IPC inbound JSON: {msg}"),
            Self::Transport(msg) => write!(f, "IPC transport error: {msg}"),
            Self::UnexpectedBinary => write!(f, "unexpected binary IPC message"),
        }
    }
}

impl std::error::Error for IpcError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UltronState {
    Standby,
    Listening,
    Thinking,
    Acting,
    Confirming,
    Paused,
}

impl UltronState {
    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::Listening | Self::Thinking | Self::Acting | Self::Confirming
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiStateUpdate {
    #[serde(rename = "type")]
    pub kind: String,
    pub state: UltronState,
    #[serde(default)]
    pub transcript: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmation: Option<PendingConfirmation>,
}

impl UiStateUpdate {
    pub fn new(
        state: UltronState,
        transcript: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            kind: "ui.state_update".to_string(),
            state,
            transcript: transcript.into(),
            detail: detail.into(),
            notice: None,
            confirmation: None,
        }
    }

    pub fn with_notice(
        state: UltronState,
        transcript: impl Into<String>,
        detail: impl Into<String>,
        notice: impl Into<String>,
    ) -> Self {
        Self {
            kind: "ui.state_update".to_string(),
            state,
            transcript: transcript.into(),
            detail: detail.into(),
            notice: Some(notice.into()),
            confirmation: None,
        }
    }

    pub fn confirming(
        transcript: impl Into<String>,
        detail: impl Into<String>,
        confirmation: PendingConfirmation,
    ) -> Self {
        Self {
            kind: "ui.state_update".to_string(),
            state: UltronState::Confirming,
            transcript: transcript.into(),
            detail: detail.into(),
            notice: None,
            confirmation: Some(confirmation),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandResult {
    pub id: String,
    pub handled_by: String,
    pub action: String,
    pub language: String,
    pub reply: String,
    pub aborted: bool,
    #[serde(default)]
    pub tool_name: Option<String>,
    #[serde(default)]
    pub tool_arguments: Option<serde_json::Value>,
    #[serde(default)]
    pub tool_tier: Option<u8>,
    #[serde(default)]
    pub slot_used: Option<String>,
    #[serde(default)]
    pub error_code: Option<String>,
    #[serde(default)]
    pub transcript: Option<String>,
    #[serde(default)]
    pub tts_engine: Option<String>,
    #[serde(default)]
    pub tts_fallback_used: Option<bool>,
    #[serde(default)]
    pub needs_follow_up: bool,
    #[serde(default)]
    pub chosen_target: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioEncoding {
    #[serde(rename = "pcm_s16le")]
    PcmS16le,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioReplyPayload {
    pub id: String,
    pub audio_base64: String,
    pub mime_type: String,
    pub sample_rate: u32,
    pub channels: u8,
    pub language: String,
    pub engine: TtsProviderId,
    #[serde(default)]
    pub fallback_used: bool,
    #[serde(default)]
    pub voice_id: String,
    #[serde(default)]
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioTranscribeResult {
    pub id: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub error_code: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OsToolRequest {
    pub request_id: String,
    pub tool_name: String,
    #[serde(default)]
    pub operation: Option<String>,
    #[serde(default)]
    pub action_label: String,
    #[serde(default)]
    pub element_label: Option<String>,
    #[serde(default)]
    pub element_role: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub modifiers: Vec<String>,
    #[serde(default)]
    pub text_input_focused: bool,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub arguments: Option<serde_json::Value>,
    #[serde(default)]
    pub language: Option<String>,
}

impl OsToolRequest {
    pub fn is_arabic(&self) -> bool {
        self.language
            .as_deref()
            .map(str::trim)
            .is_some_and(|l| l.eq_ignore_ascii_case("ar"))
    }

    pub fn effective_operation(&self) -> Option<String> {
        normalize_tier1_operation(
            &self.tool_name,
            self.operation.as_deref(),
            self.arguments.as_ref(),
            self.key.is_some() || self.text.is_some(),
        )
    }

    pub fn to_action_target(&self) -> SensitiveActionTarget {
        let tool_lower = self.tool_name.trim().to_lowercase();
        let is_computer_use = tool_lower.is_empty() || tool_lower == "computer_use";
        if is_computer_use {
            let op_lower = self
                .effective_operation()
                .unwrap_or_default()
                .to_lowercase();
            if crate::safety::confirmation::is_safe_computer_use_op(&op_lower) {
                return SensitiveActionTarget::Tool {
                    name: "computer_use".to_string(),
                    operation: Some(op_lower),
                    target_summary: String::new(),
                };
            }
            if let Some(element_label) = &self.element_label {
                return SensitiveActionTarget::ComputerUseClick {
                    element_label: element_label.clone(),
                    element_role: self
                        .element_role
                        .clone()
                        .unwrap_or_else(|| "AXButton".to_string()),
                };
            }
            if let Some(key) = &self.key {
                return SensitiveActionTarget::ComputerUseKeystroke {
                    key: key.clone(),
                    modifiers: self.modifiers.clone(),
                    text_input_focused: self.text_input_focused,
                };
            }
            if let Some(text) = &self.text {
                return SensitiveActionTarget::ComputerUseTypeText { text: text.clone() };
            }
        }

        let target_summary = if self.action_label.trim().is_empty() {
            self.arguments
                .as_ref()
                .map(|v| sanitize_json_for_summary(v).to_string())
                .unwrap_or_default()
        } else {
            self.action_label.clone()
        };
        SensitiveActionTarget::Tool {
            name: self.tool_name.clone(),
            operation: self.effective_operation(),
            target_summary,
        }
    }
}

fn sanitize_json_for_summary(val: &serde_json::Value) -> serde_json::Value {
    match val {
        serde_json::Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                let low = k.trim().to_lowercase();
                if matches!(
                    low.as_str(),
                    "password"
                        | "wifi_password"
                        | "network_password"
                        | "passwd"
                        | "passcode"
                        | "secret"
                        | "token"
                        | "api_key"
                        | "apikey"
                        | "api-key"
                        | "x-api-key"
                        | "x_api_key"
                        | "authorization"
                        | "audio_base64"
                        | "screenshot_base64"
                        | "png_base64"
                        | "image_base64"
                        | "image"
                        | "screenshot"
                        | "raw_audio"
                ) {
                    out.insert(k.clone(), serde_json::Value::String("[REDACTED]".to_string()));
                } else {
                    out.insert(k.clone(), sanitize_json_for_summary(v));
                }
            }
            serde_json::Value::Object(out)
        }
        serde_json::Value::Array(arr) => {
            serde_json::Value::Array(arr.iter().map(sanitize_json_for_summary).collect())
        }
        _ => val.clone(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OsToolStatus {
    Executed,
    Ambiguous,
    CategoryLocked,
    Rejected,
    TimedOut,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OsToolCandidate {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OsToolResponse {
    pub request_id: String,
    pub status: OsToolStatus,
    pub summary: String,
    #[serde(default)]
    pub completed_steps: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<CategoryLock>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_by: Option<ConfirmationChannel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub touch_id_verified: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_safe: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rankable: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<OsToolCandidate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcCapabilities {
    pub os_tool_bridge: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type")]
pub enum IpcOutbound {
    #[serde(rename = "config.sync")]
    ConfigSync {
        fast_router: Box<RuntimeSlotConfig>,
        vision_computer_use: Box<RuntimeSlotConfig>,
        stt: Box<RuntimeSttConfig>,
        tts: Box<RuntimeTtsConfig>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        capabilities: Option<IpcCapabilities>,
        session_timeout_seconds: u64,
        computer_use_step_limit: u32,
    },
    #[serde(rename = "command.execute")]
    CommandExecute { id: String, text: String },
    #[serde(rename = "audio.command_stream")]
    AudioCommandStream {
        id: String,
        audio_base64: String,
        encoding: AudioEncoding,
        sample_rate: u32,
        channels: u8,
        voiceprint_score: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voiceprint_status: Option<VoiceprintAuditStatus>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        is_follow_up: Option<bool>,
    },
    #[serde(rename = "audio.transcribe")]
    AudioTranscribe {
        id: String,
        audio_base64: String,
        encoding: AudioEncoding,
        sample_rate: u32,
        channels: u8,
    },
    #[serde(rename = "audio.synthesize")]
    AudioSynthesize {
        id: String,
        text: String,
        language: String,
        force_local_piper: bool,
    },
    #[serde(rename = "os.tool_response")]
    OsToolResponse(OsToolResponse),
    #[serde(rename = "security.abort")]
    SecurityAbort { id: String, reason: String },
    #[serde(rename = "audit.query")]
    AuditQuery {
        id: String,
        #[serde(flatten)]
        query: AuditLogQuery,
    },
    #[serde(rename = "audit.purge")]
    AuditPurge {
        id: String,
        owner_confirmed: bool,
        #[serde(flatten)]
        request: AuditPurgeRequest,
    },
    #[serde(rename = "audit.append")]
    AuditAppend {
        id: String,
        #[serde(flatten)]
        request: AuditAppendRequest,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct AuditQueryResultPayload {
    pub id: String,
    pub page: AuditLogPage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditPurgeResultPayload {
    pub id: String,
    pub result: AuditPurgeResult,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditAppendResultPayload {
    pub id: String,
    pub ok: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditErrorPayload {
    pub id: String,
    pub error: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AudioSynthesizeResult {
    pub id: String,
    #[serde(default)]
    pub audio_base64: String,
    #[serde(default)]
    pub mime_type: String,
    #[serde(default)]
    pub sample_rate: u32,
    #[serde(default)]
    pub channels: u8,
    #[serde(default)]
    pub engine: String,
    #[serde(default)]
    pub error_code: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum IpcInbound {
    ConfigSynced,
    UiStateUpdate(UiStateUpdate),
    AudioReply(AudioReplyPayload),
    AudioTranscribeResult(AudioTranscribeResult),
    AudioSynthesizeResult(AudioSynthesizeResult),
    OsToolRequest(OsToolRequest),
    CommandResult(CommandResult),
    AuditQueryResult(AuditQueryResultPayload),
    AuditPurgeResult(AuditPurgeResultPayload),
    AuditAppendResult(AuditAppendResultPayload),
    AuditError(AuditErrorPayload),
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum TaggedInbound {
    #[serde(rename = "config.synced")]
    ConfigSynced,
    #[serde(rename = "ui.state_update")]
    UiStateUpdate {
        state: UltronState,
        #[serde(default)]
        transcript: String,
        #[serde(default)]
        detail: String,
        #[serde(default)]
        notice: Option<String>,
        #[serde(default)]
        confirmation: Option<PendingConfirmation>,
    },
    #[serde(rename = "audio.reply")]
    AudioReply(AudioReplyPayload),
    #[serde(rename = "audio.transcribe_result")]
    AudioTranscribeResult(AudioTranscribeResult),
    #[serde(rename = "audio.synthesize_result")]
    AudioSynthesizeResult(AudioSynthesizeResult),
    #[serde(rename = "os.tool_request")]
    OsToolRequest(OsToolRequest),
    #[serde(rename = "command.result")]
    CommandResult(CommandResult),
    #[serde(rename = "audit.query_result")]
    AuditQueryResult {
        #[serde(default)]
        id: String,
        #[serde(flatten)]
        page: AuditLogPage,
    },
    #[serde(rename = "audit.purge_result")]
    AuditPurgeResult {
        #[serde(default)]
        id: String,
        scope: AuditPurgeScope,
        deleted: usize,
    },
    #[serde(rename = "audit.append_result")]
    AuditAppendResult {
        #[serde(default)]
        id: String,
        #[serde(default)]
        ok: bool,
    },
    #[serde(rename = "audit.error")]
    AuditError {
        #[serde(default)]
        id: String,
        #[serde(default)]
        error: String,
    },
}

pub trait IpcSender: Send + Sync {
    fn send(&self, message: &IpcOutbound) -> Result<(), IpcError>;
}

pub trait IpcReceiver: Send {
    fn recv(&mut self) -> Result<Option<IpcInbound>, IpcError>;
}

pub type IpcConnection = (Arc<dyn IpcSender>, Box<dyn IpcReceiver>);

pub trait IpcTransport: Send + Sync {
    fn connect(&self, port: u16, token: &str) -> Result<IpcConnection, IpcError>;
}

pub struct TungsteniteIpcTransport;

struct TungsteniteIpcSender {
    outbound_tx: tokio_mpsc::UnboundedSender<String>,
}

impl IpcSender for TungsteniteIpcSender {
    fn send(&self, message: &IpcOutbound) -> Result<(), IpcError> {
        let json =
            serde_json::to_string(message).map_err(|e| IpcError::Serialize(e.to_string()))?;
        self.outbound_tx
            .send(json)
            .map_err(|_| IpcError::Transport("IPC writer closed".to_string()))
    }
}

struct TungsteniteIpcReceiver {
    inbound_rx: mpsc::Receiver<Result<Option<IpcInbound>, IpcError>>,
}

impl IpcReceiver for TungsteniteIpcReceiver {
    fn recv(&mut self) -> Result<Option<IpcInbound>, IpcError> {
        match self.inbound_rx.recv() {
            Ok(item) => item,
            Err(_) => Ok(None),
        }
    }
}

impl IpcTransport for TungsteniteIpcTransport {
    fn connect(&self, port: u16, token: &str) -> Result<IpcConnection, IpcError> {
        let url = format!("ws://127.0.0.1:{port}/ws");
        let mut request = url
            .into_client_request()
            .map_err(|e| IpcError::InvalidUrl(e.to_string()))?;
        let auth_value = format!("Bearer {token}")
            .parse()
            .map_err(|e: tokio_tungstenite::tungstenite::http::header::InvalidHeaderValue| {
                IpcError::InvalidHeader(e.to_string())
            })?;
        request.headers_mut().insert("Authorization", auth_value);

        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), IpcError>>();
        let (outbound_tx, mut outbound_rx) = tokio_mpsc::unbounded_channel::<String>();
        let (inbound_tx, inbound_rx) =
            mpsc::channel::<Result<Option<IpcInbound>, IpcError>>();

        tauri::async_runtime::spawn(async move {
            let (ws_stream, _) = match tokio_tungstenite::connect_async(request).await {
                Ok(pair) => pair,
                Err(e) => {
                    let _ = ready_tx.send(Err(IpcError::Handshake(e.to_string())));
                    return;
                }
            };
            let _ = ready_tx.send(Ok(()));

            let (mut write, mut read) = ws_stream.split();

            let writer_task = tauri::async_runtime::spawn(async move {
                while let Some(json) = outbound_rx.recv().await {
                    if write.send(Message::Text(json.into())).await.is_err() {
                        break;
                    }
                }
                let _ = write.close().await;
            });

            while let Some(frame) = read.next().await {
                match frame {
                    Ok(Message::Text(text)) => {
                        match serde_json::from_str::<TaggedInbound>(&text) {
                            Ok(TaggedInbound::ConfigSynced) => {
                                if inbound_tx.send(Ok(Some(IpcInbound::ConfigSynced))).is_err() {
                                    break;
                                }
                            }
                            Ok(TaggedInbound::UiStateUpdate {
                                state,
                                transcript,
                                detail,
                                notice,
                                confirmation,
                            }) => {
                                let mut update = UiStateUpdate::new(state, transcript, detail);
                                update.notice = notice;
                                update.confirmation = confirmation;
                                if inbound_tx
                                    .send(Ok(Some(IpcInbound::UiStateUpdate(update))))
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Ok(TaggedInbound::AudioReply(audio)) => {
                                if inbound_tx
                                    .send(Ok(Some(IpcInbound::AudioReply(audio))))
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Ok(TaggedInbound::AudioTranscribeResult(res)) => {
                                if inbound_tx
                                    .send(Ok(Some(IpcInbound::AudioTranscribeResult(res))))
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Ok(TaggedInbound::OsToolRequest(req)) => {
                                if inbound_tx
                                    .send(Ok(Some(IpcInbound::OsToolRequest(req))))
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Ok(TaggedInbound::CommandResult(res)) => {
                                if inbound_tx
                                    .send(Ok(Some(IpcInbound::CommandResult(res))))
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Ok(TaggedInbound::AuditQueryResult { id, page }) => {
                                if inbound_tx
                                    .send(Ok(Some(IpcInbound::AuditQueryResult(
                                        AuditQueryResultPayload { id, page },
                                    ))))
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Ok(TaggedInbound::AuditPurgeResult { id, scope, deleted }) => {
                                if inbound_tx
                                    .send(Ok(Some(IpcInbound::AuditPurgeResult(
                                        AuditPurgeResultPayload {
                                            id,
                                            result: AuditPurgeResult { scope, deleted },
                                        },
                                    ))))
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Ok(TaggedInbound::AuditAppendResult { id, ok }) => {
                                if inbound_tx
                                    .send(Ok(Some(IpcInbound::AuditAppendResult(
                                        AuditAppendResultPayload { id, ok },
                                    ))))
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Ok(TaggedInbound::AudioSynthesizeResult(res)) => {
                                if inbound_tx
                                    .send(Ok(Some(IpcInbound::AudioSynthesizeResult(res))))
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Ok(TaggedInbound::AuditError { id, error }) => {
                                if inbound_tx
                                    .send(Ok(Some(IpcInbound::AuditError(AuditErrorPayload {
                                        id,
                                        error,
                                    }))))
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Err(e) => {
                                let _ = inbound_tx
                                    .send(Err(IpcError::Deserialize(format!("'{text}': {e}"))));
                                break;
                            }
                        }
                    }
                    Ok(Message::Ping(_)) | Ok(Message::Pong(_)) | Ok(Message::Frame(_)) => continue,
                    Ok(Message::Binary(_)) => {
                        let _ = inbound_tx.send(Err(IpcError::UnexpectedBinary));
                        break;
                    }
                    Ok(Message::Close(_)) => {
                        let _ = inbound_tx.send(Ok(None));
                        break;
                    }
                    Err(e) => {
                        let _ = inbound_tx.send(Err(IpcError::Transport(e.to_string())));
                        break;
                    }
                }
            }

            writer_task.abort();
        });

        ready_rx
            .recv()
            .map_err(|e| IpcError::Handshake(e.to_string()))??;

        Ok((
            Arc::new(TungsteniteIpcSender { outbound_tx }),
            Box::new(TungsteniteIpcReceiver { inbound_rx }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidecar::test_support::dev_sidecar_launcher;
    use crate::sidecar::{generate_ipc_token, SidecarLauncher};

    #[test]
    fn real_python_sidecar_rejects_bad_token_and_runs_fast_path_over_ws() {
        let launcher = dev_sidecar_launcher();

        let token = generate_ipc_token().expect("token generation");
        let mut proc = launcher.spawn(&token).expect("spawn real python sidecar");
        let port = proc.port();
        assert!(port > 0);

        let transport = TungsteniteIpcTransport;

        // Wrong token must be rejected during WebSocket handshake
        let bad_conn = transport.connect(port, "wrong-token");
        assert!(bad_conn.is_err(), "mismatched token must fail handshake");

        // Valid token connects and executes Fast-Path commands
        let (sender, mut receiver) = transport
            .connect(port, &token)
            .expect("valid token should connect");

        sender
            .send(&IpcOutbound::CommandExecute {
                id: "rust-en-1".to_string(),
                text: "Who created you?".to_string(),
            })
            .expect("send English creator command");

        let mut seen_states = Vec::new();
        let mut en_reply = String::new();
        for _ in 0..5 {
            match receiver.recv().expect("recv message") {
                Some(IpcInbound::ConfigSynced)
                | Some(IpcInbound::AudioReply(_))
                | Some(IpcInbound::AudioTranscribeResult(_))
                | Some(IpcInbound::AudioSynthesizeResult(_))
                | Some(IpcInbound::OsToolRequest(_))
                | Some(IpcInbound::AuditQueryResult(_))
                | Some(IpcInbound::AuditPurgeResult(_))
                | Some(IpcInbound::AuditAppendResult(_))
                | Some(IpcInbound::AuditError(_)) => {}
                Some(IpcInbound::UiStateUpdate(update)) => seen_states.push(update.state),
                Some(IpcInbound::CommandResult(res)) => en_reply = res.reply,
                None => panic!("unexpected EOF"),
            }
        }

        assert_eq!(
            seen_states,
            vec![
                UltronState::Listening,
                UltronState::Thinking,
                UltronState::Acting,
                UltronState::Standby,
            ]
        );
        assert!(en_reply.contains("Abdelhamid Alm-eldeen"));

        sender
            .send(&IpcOutbound::CommandExecute {
                id: "rust-ar-1".to_string(),
                text: "من صنعك؟".to_string(),
            })
            .expect("send Arabic creator command");

        let mut ar_reply = String::new();
        for _ in 0..5 {
            if let Some(IpcInbound::CommandResult(res)) = receiver.recv().expect("recv") {
                ar_reply = res.reply;
            }
        }
        assert!(ar_reply.contains("Abdelhamid Alm-eldeen"));

        // Dedicated audio.transcribe RPC returns structured audio.transcribe_result without invoking LLM
        use base64::Engine as _;
        sender
            .send(&IpcOutbound::AudioTranscribe {
                id: "stt-check-1".to_string(),
                audio_base64: base64::engine::general_purpose::STANDARD.encode(vec![0u8; 320]),
                encoding: AudioEncoding::PcmS16le,
                sample_rate: 16_000,
                channels: 1,
            })
            .expect("send audio.transcribe");
        let stt_msg = receiver.recv().expect("recv transcribe result").expect("not eof");
        match stt_msg {
            IpcInbound::AudioTranscribeResult(res) => {
                assert_eq!(res.id, "stt-check-1");
                // Without STT configured, sidecar returns structured stt_not_configured error
                assert_eq!(res.error_code.as_deref(), Some("stt_not_configured"));
            }
            other => panic!("expected AudioTranscribeResult, got {other:?}"),
        }

        drop(sender);
        drop(receiver);
        proc.terminate().expect("clean terminate");
        assert!(!proc.is_running());
    }

    #[test]
    fn os_tool_request_to_action_target_cannot_downgrade_sensitive_tier1_flags() {
        let force_quit = OsToolRequest {
            request_id: "r1".to_string(),
            tool_name: "quit_application".to_string(),
            operation: None,
            action_label: "Quit Finder".to_string(),
            arguments: Some(serde_json::json!({"app_name": "Finder", "force": true})),
            ..Default::default()
        };
        assert!(matches!(
            force_quit.to_action_target(),
            SensitiveActionTarget::Tool {
                name,
                operation: Some(op),
                ..
            } if name == "quit_application" && op == "force_quit"
        ));

        let overwrite_copy = OsToolRequest {
            request_id: "r2".to_string(),
            tool_name: "manage_files".to_string(),
            operation: Some("copy".to_string()),
            action_label: "Copy file".to_string(),
            arguments: Some(serde_json::json!({
                "operation": "copy",
                "source_path": "/tmp/a",
                "dest_path": "/tmp/b",
                "overwrite": true
            })),
            ..Default::default()
        };
        assert!(matches!(
            overwrite_copy.to_action_target(),
            SensitiveActionTarget::Tool {
                name,
                operation: Some(op),
                ..
            } if name == "manage_files" && op == "overwrite"
        ));

        let inplace_sips = OsToolRequest {
            request_id: "r3".to_string(),
            tool_name: "manage_files".to_string(),
            operation: Some("convert_image".to_string()),
            action_label: "Convert image".to_string(),
            arguments: Some(serde_json::json!({
                "operation": "convert_image",
                "input_path": "/tmp/a.png"
            })),
            ..Default::default()
        };
        assert!(matches!(
            inplace_sips.to_action_target(),
            SensitiveActionTarget::Tool {
                name,
                operation: Some(op),
                ..
            } if name == "manage_files" && op == "overwrite"
        ));

        let window_keystroke = OsToolRequest {
            request_id: "r4".to_string(),
            tool_name: "manage_window".to_string(),
            operation: Some("snap_left".to_string()),
            action_label: "Send keystroke".to_string(),
            key: Some("s".to_string()),
            modifiers: vec!["Cmd".to_string()],
            text_input_focused: false,
            ..Default::default()
        };
        assert!(matches!(
            window_keystroke.to_action_target(),
            SensitiveActionTarget::Tool {
                name,
                operation: Some(op),
                ..
            } if name == "manage_window" && op == "send_keystroke"
        ));

        let overwrite_doc = OsToolRequest {
            request_id: "r5".to_string(),
            tool_name: "manage_files".to_string(),
            operation: Some("convert_document".to_string()),
            action_label: "Convert doc".to_string(),
            arguments: Some(serde_json::json!({
                "operation": "convert_document",
                "input_path": "/tmp/a.rtf",
                "format": "txt",
                "overwrite": true
            })),
            ..Default::default()
        };
        assert!(matches!(
            overwrite_doc.to_action_target(),
            SensitiveActionTarget::Tool {
                name,
                operation: Some(op),
                ..
            } if name == "manage_files" && op == "overwrite"
        ));

        let overwrite_compress = OsToolRequest {
            request_id: "r6".to_string(),
            tool_name: "manage_files".to_string(),
            operation: Some("compress".to_string()),
            action_label: "Compress folder".to_string(),
            arguments: Some(serde_json::json!({
                "operation": "compress",
                "source_path": "/tmp/folder",
                "output_path": "/tmp/folder.zip",
                "overwrite": true
            })),
            ..Default::default()
        };
        assert!(matches!(
            overwrite_compress.to_action_target(),
            SensitiveActionTarget::Tool {
                name,
                operation: Some(op),
                ..
            } if name == "manage_files" && op == "overwrite"
        ));

        let invite_event = OsToolRequest {
            request_id: "r7".to_string(),
            tool_name: "calendar_and_reminders".to_string(),
            operation: Some("create_event".to_string()),
            action_label: "Create meeting".to_string(),
            arguments: Some(serde_json::json!({
                "operation": "create_event",
                "title": "Demo",
                "attendees": ["alice@example.com"]
            })),
            ..Default::default()
        };
        assert!(matches!(
            invite_event.to_action_target(),
            SensitiveActionTarget::Tool {
                name,
                operation: Some(op),
                ..
            } if name == "calendar_and_reminders" && op == "create_event_with_invites"
        ));

        let wifi_setting = OsToolRequest {
            request_id: "r8".to_string(),
            tool_name: "set_system_setting".to_string(),
            operation: None,
            action_label: "Turn off Wi-Fi".to_string(),
            arguments: Some(serde_json::json!({
                "setting": "wifi",
                "enabled": false
            })),
            ..Default::default()
        };
        assert!(matches!(
            wifi_setting.to_action_target(),
            SensitiveActionTarget::Tool {
                name,
                operation: Some(op),
                ..
            } if name == "set_system_setting" && op == "toggle_wifi"
        ));

        let fallback_redacted = OsToolRequest {
            request_id: "r9".to_string(),
            tool_name: "manage_network".to_string(),
            operation: Some("connect_wifi".to_string()),
            action_label: String::new(),
            arguments: Some(serde_json::json!({
                "operation": "connect_wifi",
                "ssid": "Studio5G",
                "password": "secret-password-value"
            })),
            ..Default::default()
        };
        assert!(matches!(
            fallback_redacted.to_action_target(),
            SensitiveActionTarget::Tool { target_summary, .. }
                if !target_summary.contains("secret-password-value")
                    && target_summary.contains("[REDACTED]")
        ));
    }

    #[test]
    fn sanitize_json_for_summary_redacts_aligned_sensitive_keys() {
        let raw = serde_json::json!({
            "api-key": "sk-test-1",
            "X-API-Key": "sk-test-2",
            "x_api_key": "sk-test-3",
            "audio_base64": "AAAA",
            "screenshot_base64": "BBBB",
            "image_base64": "CCCC",
            "screenshot": "DDDD",
            "raw_audio": "EEEE",
            "nested": [{ "token": "tok-123", "safe": "ok" }],
        });
        let redacted = sanitize_json_for_summary(&raw);
        let serialized = redacted.to_string();
        for secret in ["sk-test-1", "sk-test-2", "sk-test-3", "AAAA", "BBBB", "CCCC", "DDDD", "EEEE", "tok-123"] {
            assert!(!serialized.contains(secret), "leaked secret {secret}");
        }
        assert_eq!(redacted["nested"][0]["safe"], "ok");
    }
}
