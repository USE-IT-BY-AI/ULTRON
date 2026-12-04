# Lazy Python Sidecar with idle TTL and post-VAD WebSocket IPC

The Rust host stays running 24/7 in the macOS menu bar, keeping the **Wake Word** (`Silero VAD v5` + `OpenWakeWord`) and **Voiceprint** (`WeSpeaker CAM++`) pipeline always ready like Siri while holding **Standby** memory near `~30–50 MB`. Keeping the Python Sidecar (`litellm-core` + `Piper TTS` + `onnxruntime`) resident in **Standby** would consume ~200–300 MB RAM and break that budget.

Instead, Rust spawns the Python Sidecar **lazily** in parallel as soon as the **Wake Word** fires or the **Push-to-Talk Hotkey** is pressed (overlapping startup with the **Owner**'s spoken **Command**), and keeps the Sidecar warm for a **10-minute idle TTL** so follow-up **Commands** execute immediately before unloading back to lightweight **Standby**.

Over the authenticated local WebSocket (`ws://127.0.0.1:<ephemeral_port>` with per-session `ULTRON_IPC_TOKEN`), Rust sends the completed post-VAD audio buffer in `audio.command_stream` (aligned with batch Whisper STT), exchanges bidirectional `os.tool_request` / `os.tool_response` envelopes, broadcasts `ui.state_update` states (including `paused`), and enforces deterministic cancellation via `security.abort`.
