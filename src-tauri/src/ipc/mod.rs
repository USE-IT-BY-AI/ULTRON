use serde::{Deserialize, Serialize};
use std::net::TcpStream;
use tokio_tungstenite::tungstenite;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::stream::MaybeTlsStream;
use tokio_tungstenite::tungstenite::{Message, WebSocket};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UltronState {
    Standby,
    Listening,
    Thinking,
    Acting,
    Paused,
}

impl UltronState {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Listening | Self::Thinking | Self::Acting)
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
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandResult {
    pub id: String,
    pub handled_by: String,
    pub action: String,
    pub language: String,
    pub reply: String,
    pub aborted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type")]
pub enum IpcOutbound {
    #[serde(rename = "command.execute")]
    CommandExecute { id: String, text: String },
    #[serde(rename = "security.abort")]
    SecurityAbort { id: String, reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpcInbound {
    UiStateUpdate(UiStateUpdate),
    CommandResult(CommandResult),
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum TaggedInbound {
    #[serde(rename = "ui.state_update")]
    UiStateUpdate {
        state: UltronState,
        #[serde(default)]
        transcript: String,
        #[serde(default)]
        detail: String,
    },
    #[serde(rename = "command.result")]
    CommandResult(CommandResult),
}

pub trait IpcSession: Send {
    fn send(&mut self, message: &IpcOutbound) -> Result<(), String>;
    fn recv(&mut self) -> Result<Option<IpcInbound>, String>;
}

pub trait IpcTransport: Send + Sync {
    fn connect(&self, port: u16, token: &str) -> Result<Box<dyn IpcSession>, String>;
}

pub struct TungsteniteIpcTransport;

pub struct TungsteniteIpcSession {
    socket: WebSocket<MaybeTlsStream<TcpStream>>,
}

impl IpcSession for TungsteniteIpcSession {
    fn send(&mut self, message: &IpcOutbound) -> Result<(), String> {
        let json = serde_json::to_string(message)
            .map_err(|e| format!("failed to serialize IPC outbound message: {e}"))?;
        self.socket
            .send(Message::Text(json.into()))
            .map_err(|e| format!("failed to send IPC message: {e}"))
    }

    fn recv(&mut self) -> Result<Option<IpcInbound>, String> {
        loop {
            match self.socket.read() {
                Ok(Message::Text(text)) => {
                    let parsed: TaggedInbound = serde_json::from_str(&text)
                        .map_err(|e| format!("invalid IPC inbound JSON '{text}': {e}"))?;
                    return Ok(Some(match parsed {
                        TaggedInbound::UiStateUpdate {
                            state,
                            transcript,
                            detail,
                        } => IpcInbound::UiStateUpdate(UiStateUpdate::new(
                            state,
                            transcript,
                            detail,
                        )),
                        TaggedInbound::CommandResult(res) => IpcInbound::CommandResult(res),
                    }));
                }
                Ok(Message::Ping(payload)) => {
                    let _ = self.socket.send(Message::Pong(payload));
                }
                Ok(Message::Pong(_)) | Ok(Message::Frame(_)) => continue,
                Ok(Message::Binary(_)) => {
                    return Err("unexpected binary IPC message".to_string());
                }
                Ok(Message::Close(_)) => return Ok(None),
                Err(tungstenite::Error::ConnectionClosed)
                | Err(tungstenite::Error::AlreadyClosed) => return Ok(None),
                Err(e) => return Err(format!("IPC read error: {e}")),
            }
        }
    }
}

impl IpcTransport for TungsteniteIpcTransport {
    fn connect(&self, port: u16, token: &str) -> Result<Box<dyn IpcSession>, String> {
        let url = format!("ws://127.0.0.1:{port}/ws");
        let mut request = url
            .into_client_request()
            .map_err(|e| format!("invalid websocket URL: {e}"))?;
        let auth_value = format!("Bearer {token}")
            .parse()
            .map_err(|e| format!("invalid authorization header: {e}"))?;
        request.headers_mut().insert("Authorization", auth_value);

        let (socket, _) = tungstenite::connect(request)
            .map_err(|e| format!("authenticated WebSocket handshake failed: {e}"))?;

        Ok(Box::new(TungsteniteIpcSession { socket }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidecar::{generate_ipc_token, PythonSidecarLauncher, SidecarLauncher};
    use std::path::PathBuf;

    #[test]
    fn real_python_sidecar_rejects_bad_token_and_runs_fast_path_over_ws() {
        let sidecar_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("sidecar");
        let python_bin = sidecar_dir.join(".venv/bin/python");
        let launcher = PythonSidecarLauncher::new(sidecar_dir, python_bin);

        let token = generate_ipc_token().expect("token generation");
        let mut proc = launcher.spawn(&token).expect("spawn real python sidecar");
        let port = proc.port();
        assert!(port > 0);

        let transport = TungsteniteIpcTransport;

        // Wrong token must be rejected during WebSocket handshake
        let bad_conn = transport.connect(port, "wrong-token");
        assert!(bad_conn.is_err(), "mismatched token must fail handshake");

        // Valid token connects and executes Fast-Path commands
        let mut session = transport
            .connect(port, &token)
            .expect("valid token should connect");

        session
            .send(&IpcOutbound::CommandExecute {
                id: "rust-en-1".to_string(),
                text: "Who created you?".to_string(),
            })
            .expect("send English creator command");

        let mut seen_states = Vec::new();
        let mut en_reply = String::new();
        for _ in 0..5 {
            match session.recv().expect("recv message") {
                Some(IpcInbound::UiStateUpdate(update)) => seen_states.push(update.state),
                Some(IpcInbound::CommandResult(res)) => en_reply = res.reply,
                other => panic!("unexpected message: {other:?}"),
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

        session
            .send(&IpcOutbound::CommandExecute {
                id: "rust-ar-1".to_string(),
                text: "من صنعك؟".to_string(),
            })
            .expect("send Arabic creator command");

        let mut ar_reply = String::new();
        for _ in 0..5 {
            if let Some(IpcInbound::CommandResult(res)) = session.recv().expect("recv") {
                ar_reply = res.reply;
            }
        }
        assert!(ar_reply.contains("Abdelhamid Alm-eldeen"));

        drop(session);
        proc.terminate().expect("clean terminate");
        assert!(!proc.is_running());
    }
}
