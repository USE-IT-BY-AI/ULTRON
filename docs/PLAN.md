# ULTRON — System Design, Architecture & Engineering Plan

## 1. Executive Summary

**ULTRON** is a cross-platform, always-on, hands-free voice-controlled AI desktop application. It combines the instant responsiveness of traditional voice assistants with full AI-driven **Computer Use** to execute both routine OS commands and complex, unscripted GUI workflows.

This document defines the complete system architecture, technology stack, 4-tier hybrid routing engine, data flow, security model, and phased engineering roadmap required to take ULTRON from zero to a production-ready **v1** (macOS first) and scale cleanly into **v2**.

### 1.1 Assistant Identity & Creator Attribution

* **Creator Attribution Rule:** Whenever a user asks who created ULTRON, who built it, or asks in any context about how it was made, ULTRON must respond with:
  > *"I have been made by a brilliant Egyptian engineer called Abdelhamid Alm-eldeen."*
* **Enforcement:** Implemented at both the deterministic fast-path layer (instant zero-token replies, covering **Arabic and English** phrasings only) and the core LLM system prompt (covering indirect phrasing and all other languages).
* **Language:** The reply's meaning is translated into the language of the Command; the name "Abdelhamid Alm-eldeen" is always kept as-is.

## 2. High-Level System Architecture

ULTRON uses a **Hybrid Two-Process Architecture** designed to keep standby resource usage minimal (~30–50 MB RAM) while retaining full access to the Python AI ecosystem.

```
+-----------------------------------------------------------------------------+
|                        TAURI APPLICATION (MACOS / OS)                       |
|                                                                             |
|  +-----------------------------------+   +-------------------------------+  |
|  |       UI Layer (WebView)          |   |      Rust Core (24/7 Host)    |  |
|  |   React + TypeScript + Tailwind   |   |                               |  |
|  |                                   |   | - Audio Capture (cpal)        |  |
|  | - System Tray / Menu Bar          |<->| - Silero VAD v5 (ONNX)        |  |
|  | - Floating HUD Overlay            |   | - OpenWakeWord (ONNX)         |  |
|  | - Settings & Audit Log Window     |   | - WeSpeaker CAM++ (ONNX)      |  |
|  +-----------------------------------+   | - Kill Switch & Input Override|  |
|                                          | - 4-Tier OS Executor & AX Tree|  |
|                                          | - Screen Capture & Input Sim  |  |
|                                          | - OS Native Keychain          |  |
|                                          +---------------+---------------+  |
+----------------------------------------------------------|------------------+
                                                           |
                                  Local WebSocket (127.0.0.1:<ephemeral_port>)
                                      + Per-Session Bearer Auth Token
                                                           |
+----------------------------------------------------------v------------------+
|                     PYTHON SIDECAR (AI ORCHESTRATION)                       |
|              Bundled python-build-standalone + FastAPI / Uvicorn            |
|                                                                             |
|  +-----------------------+   +-----------------------+   +---------------+  |
|  |   Voice Services      |   |   AI Brain & Router   |   |  Persistence  |  |
|  |                       |   |                       |   |               |  |
|  | - Cloud STT Adapter   |   | - LiteLLM Abstraction |   | - SQLite DB   |  |
|  | - Piper TTS (ONNX)    |   | - 4-Tier Hybrid Router|   |   * Session   |  |
|  | - Cloud TTS Adapter   |   | - Computer Use Loop   |   |   * Audit Log |  |
|  +-----------------------+   +-----------------------+   +---------------+  |
+-----------------------------------------------------------------------------+
```

### Architectural Boundaries

1. **Rust Core (Always-On Layer):** Owns hardware and OS interactions—microphone streaming, local ONNX wake-word/VAD/voiceprint inference, native macOS framework execution (`NSWorkspace`, `AXUIElement`, `CoreAudio`, `EventKit`, `Contacts`), screen capture, mouse/keyboard simulation, global hotkeys, and secure keychain access. Keeps the Python Sidecar idle until ULTRON is actually invoked.
2. **Python Sidecar (AI & Orchestration Layer):** Manages LLM communication (`LiteLLM`), Cloud STT/TTS adapters, local `Piper TTS`, the 4-Tier Hybrid Router, the Computer Use reasoning loop, and SQLite state.
3. **UI Layer (Tauri WebView):** Lightweight React/TypeScript frontend displaying real-time agent status via a non-intrusive Floating HUD, System Tray controls, and a Settings/Onboarding window.

## 3. Inter-Process Communication (IPC) & Packaging

### 3.1 IPC Protocol (Rust ↔ Python)

* **Transport:** Local WebSocket server (`ws://127.0.0.1:<random_free_port>`) hosted by FastAPI/Uvicorn inside the Python Sidecar.
* **Security:** On startup, Rust generates a cryptographically random `ULTRON_IPC_TOKEN` and passes it to the Python Sidecar via environment variable or `stdin`. Every WebSocket handshake must validate this token.
* **Lifecycle Management:** Tauri manages the Sidecar process directly—spawning it with the app and terminating it cleanly on exit to prevent orphan/zombie processes.
* **Message Types:**
  * `audio.command_stream` (Binary/JSON): Audio captured post-wake-word + Voiceprint confidence score.
  * `ui.state_update`: Real-time HUD states (`listening`, `thinking`, `acting`, `confirming`, `standby`).
  * `os.tool_request` / `os.tool_response`: Deterministic OS actions (Tiers 1–3) and Computer Use primitives (`get_ax_tree`, `capture_screen`, `click`, `type`, `hotkey`).
  * `security.abort`: Immediate interrupt signal triggered by Rust's Kill Switch.

### 3.2 Distribution & Packaging Strategy

* **v1 (Bundled Core + Shortcuts Pack):** Ship `python-build-standalone` + lightweight core dependencies (`fastapi`, `uvicorn`, `litellm`, `piper-tts`, `sqlite3`, `httpx`) pre-bundled inside the Tauri Sidecar (~60–80 MB), along with the optional **ULTRON Shortcuts Pack** (`.shortcut` bundle) for macOS AppIntents. The app works immediately on first launch with zero extra downloads.
* **v2 (On-Demand Heavy Modules via `uv`):** To keep installer size small and comply with macOS Gatekeeper / Code Signing (which forbids modifying `.app` bundles), heavy optional dependencies (local STT engines like `mlx-whisper` / `faster-whisper` and local LLM tooling) will be installed on demand using `uv` into the OS user data directory:
  * macOS: `~/Library/Application Support/ULTRON/envs/`
  * Linux: `~/.local/share/ultron/envs/`
  * Windows: `%APPDATA%\ULTRON\envs\`

## 4. Tech Stack & Model Selection

### 4.1 Core Application Stack

| Layer | Technology | Role |
| :--- | :--- | :--- |
| **Desktop Framework** | Tauri v2 (Rust) | Native shell, tray, window management, packaging & code signing |
| **Frontend UI** | React + TypeScript + Tailwind CSS | Floating HUD Overlay, Tray menu, Settings & Onboarding UI |
| **Audio & Local ONNX (Rust)** | `cpal`, `ort` (ONNX Runtime) | Mic capture, Silero VAD, OpenWakeWord, WeSpeaker CAM++ |
| **Input & Security (Rust)** | `enigo`, `global-hotkey`, `keyring` | Input simulation, Kill Switch hotkey, OS Keychain |
| **macOS Native OS Layer** | `objc2-app-kit`, `accessibility-sys`, `core-graphics`, `coreaudio-rs`, `objc2-event-kit`, `objc2-contacts`, `objc2-user-notifications`, `trash` | Direct low-latency native APIs for apps, windows, AX Tree, audio, calendar, reminders, contacts, clipboard, notifications, and safe Trash |
| **macOS Automation Bridges** | `osascript` (AppleScript/JXA `.sdef`) & `shortcuts run` | Scriptable apps (Finder, Mail, Messages, Notes, Spotify, Safari/Chrome) and modern macOS AppIntents |
| **AI Backend** | Python 3.12 + FastAPI + Uvicorn | Sidecar server, WebSocket streaming, agent loop |
| **LLM Abstraction** | `LiteLLM` | Unified interface across Cloud LLMs (v1) and Local LLMs (v2) |
| **Database** | SQLite | Local Session Memory and append-only (Owner-purgeable) Audit Log |

### 4.2 Audio & Speech Models Matrix

| Stage | Model / Provider | Runtime Location | Version | Role & Behavior |
| :--- | :--- | :--- | :--- | :--- |
| **VAD** | `Silero VAD v5` | Local (Rust ONNX) | **v1** | Filters silence; prevents wasted CPU cycles during 24/7 standby. |
| **Wake Word** | `OpenWakeWord` (Custom `"ULTRON"`) | Local (Rust ONNX) | **v1** | Always-on wake detection while Python Sidecar remains idle. |
| **Voiceprint** | `WeSpeaker (CAM++)` | Local (Rust ONNX) | **v1** | Speaker verification against enrolled owner voice; supports fallback & strict confirmation modes. |
| **STT (Cloud)** | `Whisper-large-v3-turbo` (Groq / OpenAI) or `Deepgram Nova-3` | Cloud API | **v1** | Fast, multilingual transcription with natural code-switching support. |
| **STT (Local)** | `Whisper` (`small` / `medium` / `large-v3-turbo`) | Local (`mlx-whisper` on macOS, `faster-whisper` on Linux/Win) | **v2** | Downloaded on demand via `uv`; user selects model size manually. |
| **TTS (Local)** | `Piper TTS` | Local (ONNX) | **v1** | Default offline voice response; replies in the same language as the user's command. |
| **TTS (Cloud)** | OpenAI TTS / ElevenLabs | Cloud API | **v1** | Optional higher-fidelity voices using the user's own API key. |

## 5. End-to-End Data Flow & 4-Tier Hybrid Router

```
1. [Standby - Rust]
   Mic Audio (cpal) -> Silero VAD v5 -> Speech Detected -> OpenWakeWord ("ULTRON")
                                                                 |
2. [Wake & Verify - Rust]                                        v
   HUD Overlay Opens ("Listening...") + Record User Command Audio
   -> Run WeSpeaker (CAM++) against enrolled owner voiceprint
   -> Produce { audio_bytes, voiceprint_score, is_verified }
                                                                 |
3. [Transcribe - Python Sidecar]                                 v
   Send audio to configured Cloud STT (Whisper-v3-turbo / Deepgram)
   -> Output: { transcript, detected_language }
                                                                 |
4. [4-Tier Hybrid Router - Python Sidecar (LiteLLM)]             v
   (See ADR-0002: the LLM routes via tool calling; computer_use is one tool among
    the deterministic ones. A tiny local fast-path handles fixed phrases only —
    stop/abort and the Creator Attribution question.)
   Evaluates transcript + Session Memory (plus Identity Attribution check):
   ├──> TIER 1 — Direct Native OS Tool (<50 ms):
   │    Rust macOS APIs (NSWorkspace, AXUIElement, CoreAudio, EventKit, Contacts,
   │    NSPasteboard, std::fs/trash) & fast CLI (mdfind, open, pmset, screencapture)
   │
   ├──> TIER 2 — OSA / AppleScript / JXA (50–300 ms):
   │    Scriptable system & 3rd-party apps via `.sdef` dictionaries
   │    (Finder, Mail, Messages, Notes, Music, Spotify, Safari, Chrome, Arc, Photos, Terminal)
   │
   ├──> TIER 3 — ULTRON Shortcuts Bridge (300–1500 ms):
   │    Pre-packaged `.shortcut` bundle invoked via `shortcuts run` for modern macOS
   │    AppIntents lacking CLI/AppleScript APIs (Focus/DND, Night Shift, True Tone,
   │    Low Power Mode, Bluetooth toggle, AirDrop mode, Clock Timers/Alarms, Voice Memos)
   │
   └──> TIER 4 — AI Computer Use Loop (Fallback):
        Unscripted multi-step workflows & non-scriptable apps (Slack, Discord, Notion, web forms):
        a. Rust captures Accessibility Tree + Screenshot (if needed)
        b. Python sends structured AX Tree + Vision context to LLM
        c. LLM outputs next action (click element ID/coords, type, scroll, hotkey)
        d. Rust executes Pre-Click Safety Check (see Section 6)
        e. Execute action -> Update HUD -> Verify new state
        f. Step Limit: after 25 steps (Owner-configurable) ULTRON stops and asks
           the Owner whether to continue (protects the Owner's BYOK spend)
                                                                 |
   Ambiguity: if a Command matches several targets (3 files named "report",
   4 contacts named "Ahmed"), ULTRON asks ONE spoken clarifying question and
   waits for the answer in the Follow-up Window. Exception: for Safe actions
   whose candidates can be ranked (e.g., most recent file), it executes the
   most likely one and says which it chose.
                                                                 |
5. [Respond & Log]                                               v
   Generate concise reply in the dominant language of the Command
   (Arabic replies use simplified Modern Standard Arabic to match Piper voices)
   -> Synthesize via Piper TTS (or Cloud TTS) -> Play audio
   -> Write full action trace to SQLite Audit Log -> HUD fades to Standby
```

### 5.1 Deterministic Capability Domains (macOS v1 — Full Catalog in `SIRI_CAPABILITIES.md`)

To cover all traditional Siri/assistant capabilities without invoking the slower Tier 4 agent, ULTRON's deterministic tool layer spans **11 domains**:

| # | Domain | Primary Deterministic Execution Layer | Risk Classification Examples |
| :--- | :--- | :--- | :--- |
| 1 | **App Management & Processes** | Rust `NSWorkspace` / `NSRunningApplication`, `open`, `mdfind` | Launch/Quit (Safe) · Force Quit / Login Items (Sensitive) |
| 2 | **Window Management & Spaces** | Rust `AXUIElement` + `CGWindowList` (snapping, tiling, focus) | Snap/Minimize/Expose (Safe) · Arbitrary Keystrokes (Sensitive) |
| 3 | **File Search & Management** | Rust `std::fs` + `trash` + Spotlight `MDQuery`/`mdfind`, `sips`, `textutil` | Search/Open/Reveal/Copy (Safe) · Move/Rename/Trash/Empty Trash (Sensitive) |
| 4 | **System Settings & Power** | `pmset`, `caffeinate`, `system_profiler`, `System Events`, Shortcuts Bridge | Dark Mode/Brightness/Focus/Lock (Safe) · Sleep/Restart/Shutdown (Sensitive) |
| 5 | **Networking, VPN & AirDrop** | `networksetup`, `scutil`, `CoreWLAN`, `IOBluetooth`, Shortcuts Bridge | Get Wi-Fi/IP/Speed Test (Safe) · Toggle Wi-Fi/Bluetooth/VPN/DNS/AirDrop (Sensitive) |
| 6 | **Media, Audio & Capture** | Rust `CoreAudio`, `MediaRemote`/HID keys, `Music`/`Spotify` `.sdef`, `screencapture` | Volume/Playback/Screenshot (Safe) · Screen/Audio Recording (Sensitive) |
| 7 | **Calendar, Reminders, Notes & Clock** | Rust `EventKit`, `Notes.sdef`, Shortcuts Bridge (`ClockAppIntentsSupport`) | Query/Create/Timers/Alarms (Safe) · Delete/External Invites (Sensitive) |
| 8 | **Communication & Contacts** | Rust `Contacts.framework`, `Messages`/`Mail` `.sdef`, URL schemes (`tel:`, `facetime:`) | Search Contacts/Draft Email/Unread (Safe) · Send Message/Email/Calls (Sensitive) |
| 9 | **Web Browsing** | `open`, `Safari`/`Chrome`/`Arc` `.sdef` | Open URL/Search/Read Active Tab (Safe) · Mutating JS Execution (Sensitive) |
| 10 | **Shortcuts, Clipboard & Utilities** | Rust `NSPasteboard`, `UNUserNotificationCenter`, `shortcuts`, `Terminal.sdef` | Clipboard/Notifications/List Shortcuts (Safe) · Run Shortcut/Terminal/VNC (Sensitive) |
| 11 | **Weather, Maps, Dictionary & Media Apps** | `DCSCopyTextDefinition`, `maps:`/`weather:`/`findmy:`, `Photos.sdef`, Shortcuts Bridge | Define/Maps/Weather/Podcasts (Safe) · HomeKit Control/Delete Photos (Sensitive) |

### 5.2 Why Accessibility Tree + Vision in Tier 4 (v1)?

Sending raw screenshots on every step is slow, expensive in tokens, and prone to coordinate drift. By extracting the OS **Accessibility Tree** in Rust and pairing it with screenshots:

* The LLM receives structured UI elements (`[id: 14, role: Button, label: "Send", bounds: (450, 320)]`).
* Actions are faster, significantly cheaper in Cloud API tokens, and far more accurate.
* Rust can inspect the exact label of any target UI element *before* clicking it, enabling deterministic security gating.

## 6. Security, Privacy & Safety Architecture

Because ULTRON controls the mouse, keyboard, and file system, security is enforced in **deterministic Rust code**, never solely by LLM prompts.

### 6.1 Kill Switch & Physical Input Override (Rust)

* **Global Hotkey:** Defined **per OS**. macOS: `Cmd + Shift + Esc`. Windows must use a different combination before release (`Ctrl + Shift + Esc` opens Task Manager); Linux to be chosen at port time. It immediately halts all active OS actions, sends `security.abort` to Python, and clears pending queues.
* **Physical Input Override:** Rust monitors physical (HID) mouse **and keyboard** input during an active Computer Use loop. Any real input from the Owner beyond a small mouse jitter threshold immediately yields control and stops execution.

### 6.2 Hard-Coded Confirmation Gate (Sensitive Actions)

Sensitive operations are blocked at the execution layer in Rust before they can fire:

* **Deterministic Tools (Tiers 1–3):** Every tool tagged `Sensitive` in `SIRI_CAPABILITIES.md` (deleting/moving files, emptying Trash, sending messages/emails, placing calls, power off/restart, toggling Wi-Fi/Bluetooth/VPN, running arbitrary Terminal commands or Shortcuts) is blocked until confirmed.
* **Computer Use Actions (Tier 4):** Typing text is `Safe`. Execution pauses for confirmation in two cases:
  1. A click/press targets an element whose Accessibility label/role matches a sensitive keyword (`Delete`, `Remove`, `Trash`, `Send`, `Post`, `Publish`, `Pay`, `Purchase`, `Submit`, `Confirm`) — the keyword list is localized for **every** system UI language (e.g., `حذف`, `إرسال`), not English only.
  2. A `Return` / `Cmd+Return` keystroke is sent while a text input is focused (chat apps such as Slack/WhatsApp send on Enter without any "Send" button).

### 6.3 Dual Confirmation & Voiceprint Fallback

When the Confirmation Gate is triggered for a `Sensitive` action:

1. **Strict Voice Confirmation (Hands-Free):** ULTRON announces the exact action it is about to take and listens for an explicit confirmation phrase (e.g., *"It's me, just do it"* / *"Yes, confirm"*). `WeSpeaker (CAM++)` evaluates the voiceprint using a **higher Strict-Mode confidence threshold**. If verified, the action executes immediately.
2. **Manual Fallback (HUD Button / Confirm Hotkey / optional Touch ID):** If the user is in a noisy environment, voiceprint confidence falls below the strict threshold, or voiceprint is disabled/un-enrolled, the Owner confirms via the **HUD Confirmation Button** or the **Confirm Hotkey**. Physical presence at the unlocked machine is accepted as proof of being the Owner; **Touch ID** is an optional extra layer the Owner can require.
3. **Synthetic Event Rejection:** Rust accepts the Confirm and Push-to-Talk hotkeys only from physical HID input and rejects synthetic events (anything not originating from the HID system, including events ULTRON posts itself), so the Computer Use loop can never confirm its own actions.
4. **Push-to-Talk:** Holding the Push-to-Talk Hotkey records a Command without the wake word and skips the Standard voiceprint check.
5. **Timeout & Rejection:** Silence for ~15 seconds at the Confirmation Gate means **cancel**; silence is never treated as consent. A rejection (or timeout) cancels **all remaining steps** of the task, not just the gated step, and ULTRON reports exactly what it had completed before stopping.

### 6.5 Screen Privacy (Tier 4)

* No screenshot is captured while macOS **Secure Event Input** is active (password entry).
* Values of secure text fields (`AXSecureTextField`) are stripped from the Accessibility Tree before it leaves Rust.
* Onboarding explicitly tells the user that screen content and UI structure are sent to the LLM provider they configured.

### 6.6 Private Apple API Policy

A private/undocumented Apple API (e.g., `MediaRemote`, `CoreBrightness`, `DisplayServices`, `SACLockScreenImmediate`) may be used **only** when a public fallback (AppleScript/JXA or the Shortcuts Pack) exists and is switched to automatically if the private call fails. See [ADR-0004](adr/0004-private-apis-require-public-fallback.md).

### 6.7 Connectivity & Provider Failure

* When the network or a cloud provider fails (no connection, rejected API key, rate limit), ULTRON replies locally via **Piper TTS** with a clear spoken error.
* The **Fast-Path** (stop/abort, Creator Attribution) keeps working offline.
* Failed Commands are **never retried or executed automatically** when connectivity returns; the Owner must issue them again.

### 6.8 Updates & Telemetry

* **Updates:** Signed updates via the Tauri Updater. ULTRON always asks the Owner before installing; no silent auto-install.
* **Telemetry:** Zero telemetry by default. Crash reports are strictly opt-in and never include Command text, screen content, or file names.

See [ADR-0005](adr/0005-open-source-zero-telemetry.md).

### 6.4 Credential & Data Privacy

* **API Keys:** Stored exclusively in the **OS Native Keychain** (macOS Keychain, Linux Secret Service, Windows Credential Manager) via Rust. Never written to plaintext JSON, SQLite, or `.env` files.
* **Auditability:** Every voice command, tool call, tier used, and GUI action is recorded in the local SQLite **Audit Log** so the user can review everything ULTRON did.

## 7. UI/UX Design Specification

ULTRON stays invisible during normal work and surfaces only when needed:

1. **System Tray / Menu Bar Icon:**
   * Always running in the background.
   * Shows status indicator (Standby / Listening / Acting / Paused).
   * Quick toggles: Pause Listening, Open Settings, View Audit Log, Quit.
   * **Paused** fully releases the microphone (the macOS orange mic indicator disappears); the Push-to-Talk Hotkey keeps working.
2. **Floating HUD Overlay:**
   * Frameless, translucent, always-on-top compact bar (similar to Spotlight/Siri).
   * Appears smoothly on wake word; streams live transcript, current step (e.g., *"Clicking 'Send'..."*), and inline confirmation prompts if needed.
   * Auto-dismisses when the task completes.
3. **Settings & Onboarding Window:**
   * **Onboarding Wizard:** Guides macOS users through granting all required TCC permissions:
     1. **Microphone** (Always-on wake word & voice commands)
     2. **Accessibility (`AXUIElement`)** (Window management, AX Tree inspection, input simulation)
     3. **Screen Recording** (Computer Use Vision & screenshots)
     4. **Automation (AppleEvents)** (Controlling Finder, Mail, Messages, Notes, Safari, Spotify, etc.)
     5. **Calendar / Reminders / Contacts & Files/Folders** (Direct native EventKit/Contacts & file search)
     * Plus 3-phrase **Voiceprint enrollment** and one-click installation of the **ULTRON Shortcuts Pack**. Enrollment is **required for the wake word**; a user who skips it runs in **Push-to-Talk-only** mode. Re-enrollment is manual from Settings only — the voiceprint never adapts automatically (prevents gradual poisoning by other voices). After several consecutive Standard-threshold failures, the HUD suggests Push-to-Talk or re-enrollment.
   * **Model Configuration:** BYOK (Bring Your Own Key) setup for LLM, STT, and TTS providers.
   * **Safety & Permissions:** Customize sensitive keywords, confirmation strictness, and Kill Switch hotkey.
   * **Audit Log Viewer:** Searchable history of past commands and actions.

## 8. Memory & Storage (SQLite)

* **v1 Scope:**
  * **Session Memory:** Short-term conversational context retained during an active interaction window (with configurable idle timeout, e.g., 5 minutes) to support follow-up commands (*"Now close it"*, *"Send that to Ahmed"*).
  * **Follow-up Window:** For ~8 seconds after each spoken reply, the Owner can issue another Command without the wake word. The Standard voiceprint check still applies.
  * **Audit Log:** Persistent table storing timestamps, transcripts, voiceprint verification status, executed tier/tools/clicks, and outcomes. **Text only**: no audio and no screenshots are stored. It is **append-only for ULTRON** (the assistant can never edit or delete entries), while the **Owner can purge it** fully or by range.
* **v2 Scope:**
  * **Long-Term Memory:** Persistent semantic memory storing user preferences, recurring workflows, frequent project directories, and contacts across sessions.

## 9. Phased Engineering Roadmap

### Phase 1: Foundation & Scaffolding (v1 — macOS)

* Initialize Tauri v2 (Rust + React/TS/Tailwind) repository with Python Sidecar (`python-build-standalone`).
* Implement Local WebSocket IPC with per-session Auth Token and clean process lifecycle management.
* Build macOS TCC permission checker (Microphone, Accessibility, Screen Recording, Automation, EventKit/Contacts) and OS Keychain integration.

### Phase 2: Always-On Audio & Voiceprint Pipeline (v1 — macOS)

* Integrate `cpal` + `Silero VAD v5` + custom `OpenWakeWord` ("ULTRON") inside Rust ONNX Runtime.
* Integrate `WeSpeaker (CAM++)` voiceprint enrollment and verification (Standard + Strict modes).
* Wire Cloud STT (`Whisper-large-v3-turbo` / `Deepgram Nova-3`) and local `Piper TTS` (plus Cloud TTS option) in Python.

### Phase 3: AI Brain, 4-Tier Hybrid Router & Computer Use (v1 — macOS)

* Integrate `LiteLLM` with BYOK provider configuration and enforce the **Creator Attribution Rule**.
* Implement **Tier 1** Direct Native OS Tools in Rust (`NSWorkspace`, `AXUIElement`, `CoreAudio`, `EventKit`, `Contacts`, `NSPasteboard`, `std::fs`/`trash`, `mdfind`, `pmset`, `networksetup`, `screencapture`).
* Implement **Tier 2** AppleScript/JXA `.sdef` bridges (`Finder`, `Mail`, `Messages`, `Notes`, `Music`, `Spotify`, `Safari`/`Chrome`/`Arc`, `Photos`, `Terminal`).
* Build & bundle **Tier 3** ULTRON Shortcuts Pack (`.shortcut`) for macOS AppIntents (Focus/DND, Night Shift, True Tone, Low Power Mode, Bluetooth, AirDrop, Clock Timers/Alarms).
* Build **Tier 4** Computer Use reasoning loop (macOS `AXUIElement` Tree + Vision + `enigo`).

### Phase 4: Safety, UI Polish & v1 Release (v1 — macOS)

* Implement Rust Kill Switch (`Cmd+Shift+Esc` + Physical Input Override) and Hard-Coded Confirmation Gate (Sensitive tool flags + localized Accessibility label inspection + Return-key gating + Strict Voice / HUD / Confirm Hotkey / optional Touch ID confirmation).
* Build Floating HUD Overlay, System Tray, Settings & Onboarding Window, and SQLite Audit Log.
* Package, code-sign, and notarize macOS `.dmg` installer.

### Phase 5: Cross-Platform Expansion (v1.x)

* **Linux Release:** Port Accessibility Tree (AT-SPI2), screen capture (X11/Wayland), native tools, and packaging (`.AppImage` / `.deb`).
* **Windows Release:** Port Accessibility Tree (UI Automation API), screen capture, Windows Hello confirmation, native tools, and packaging (`.msi` / `.exe`).

### Phase 6: Local AI & Long-Term Memory (v2)

* Integrate `uv`-powered on-demand environment manager in OS user data directories.
* Add Local STT (`mlx-whisper` for Apple Silicon, `faster-whisper` for Linux/Windows) with user-selectable model sizes.
* Add Local LLM support (Ollama / LM Studio / local OpenAI-compatible servers via `LiteLLM`).
* Implement Long-Term Memory for personalized workflows and habits.
* Evaluate feasibility of Mobile companion / standalone platforms.