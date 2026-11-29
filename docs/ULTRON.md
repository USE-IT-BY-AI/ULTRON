# ULTRON — Hands-Free Voice-Controlled AI Agent

## 1. Project Overview
**ULTRON** is a publicly distributable desktop application designed to give users complete, hands-free control over their devices using natural voice commands. Operating continuously in standby mode, ULTRON wakes up instantly when called and combines the speed and convenience of traditional voice assistants with the power of AI-driven **Computer Use** to execute both routine and complex, unscripted tasks.

### Core Principles
* **Public Product:** Built as an end-user application for general distribution, not a single-user personal script.
* **Multilingual Support:** Designed to understand and process commands in any language, including natural code-switching (mixing multiple languages in the same command).
* **AI-First from Day One:** The AI reasoning layer and Computer Use capabilities are core components from the very first release, ensuring the assistant can handle dynamic requests that are not pre-programmed as static scripts.

---

## 2. Target Platforms (Rollout Roadmap)
The application will be released sequentially across operating systems in the following priority order:
1. **macOS** (First Release — minimum supported version: macOS 15 Sequoia)
2. **Linux** (Second Release)
3. **Windows** (Third Release)
4. **Mobile Platforms** *(Future consideration — final decision pending)*

---

## 3. Model Flexibility (Bring Your Own Model)
Because ULTRON is built for a wide range of users with different budgets, privacy preferences, and hardware capabilities, the application is strictly **model-agnostic**. Users have full freedom to choose and configure the AI backend that suits them:
* **High-Capability / Flagship Models:** For maximum accuracy and complex reasoning.
* **Lightweight / Fast Models:** For lower cost and faster response times.
* **Local Models (v2):** For offline use, zero API costs, and maximum privacy. Not officially supported in v1 (see Section 6).

---

## 4. Detailed Features & Capabilities

### 4.1 Always-On Standby & Instant Wake-Up
* Runs continuously in the background in a standby state without interrupting the user's workflow.
* Wakes up immediately upon hearing its single, fixed wake word (the final product name), providing prompt feedback to confirm it is listening and ready to receive commands. Users who prefer not to use a wake word can use the Push-to-Talk Hotkey instead.
* Can be **Paused** from the menu bar, which fully releases the microphone.

### 4.2 Traditional Voice Assistant Capabilities
ULTRON supports the full range of everyday tasks expected from standard voice assistants (such as Siri or Google Assistant), including:
* **Application Management:** Opening, closing, and switching between installed applications.
* **File System Navigation & Search:** Quickly searching for files and folders across the device and opening them on command.
* **System & Device Controls:** Managing standard OS settings and utilities (e.g., volume, brightness, media playback, connectivity, timers, and reminders).
* **Information & Quick Actions:** Answering general questions, performing quick lookups, and handling everyday conversational requests.

### 4.3 Advanced AI & Computer Use
Beyond standard assistant commands, ULTRON leverages **Computer Use** to operate the device visually and interactively just like a human user:
* **Unscripted Task Execution:** Capable of understanding and executing complex or novel requests that do not have pre-written scripts.
* **Full UI Interaction:** Can navigate graphical user interfaces, interact with third-party desktop applications and web browsers, click elements, type text, and perform multi-step workflows across different windows.
* **End-to-End Hands-Free Operation:** Enables the user to accomplish virtually any task on their computer without physically touching the mouse or keyboard.

---

## 5. Security, Privacy & Execution Boundaries
Because ULTRON has deep control over the user's device, strict boundaries are defined to prevent unauthorized or accidental destructive actions. There is a single security model (see [ADR-0001](adr/0001-single-voiceprint-security-model.md)):

* **Owner-Only Listening:** ULTRON obeys only the **Owner** (the enrolled user). There is exactly one Owner per OS user account; other household members use their own OS account with a separate ULTRON install. Voiceprint enrollment is required to use the wake word; users who skip it can only use Push-to-Talk. Re-enrollment is manual only — the voiceprint never adapts automatically. Any command whose voiceprint does not pass the **Standard** threshold is ignored entirely — including Safe ones — to protect the Owner's privacy (calendar, contacts, open tabs, etc.).
* **Confirmation Gate:** Safe actions execute immediately. **Sensitive** actions (destructive, irreversible, externally visible, or security-altering — e.g., deleting or moving files, sending messages/emails, publishing content online) require explicit confirmation from the Owner before proceeding, verified against the higher **Strict** voiceprint threshold.
* **Non-Voice Fallback:** When the voice cannot be verified at Strict level (noise, hoarse voice, voiceprint not enrolled), the Owner can confirm via the HUD Confirm button or a Confirm Hotkey. Physical presence at the unlocked computer counts as proof of being the Owner; Touch ID is an optional extra layer.
* **Push-to-Talk:** Holding the Push-to-Talk Hotkey lets the Owner issue a Command without the wake word and without the Standard voiceprint check (physical presence is the proof).
* **Synthetic Input Rejected:** Confirm and Push-to-Talk hotkeys only accept physical keyboard events, so ULTRON can never confirm its own actions.
* **Optional Category Locks:** Users may additionally disable whole categories of Sensitive capabilities from Settings. These locks are opt-in; nothing is locked by default.
* **Screen Privacy:** ULTRON never captures the screen while macOS Secure Input is active, strips password field values before sending UI structure to the AI provider, and states clearly during onboarding that screen content is sent to the provider the user chose.

---

## 6. v1 Scope Boundaries
* **Cloud-Required:** v1 requires an internet connection and cloud AI providers (LLM and STT). Wake word, voice activity detection, voiceprint verification, and default TTS still run locally. Fully local/offline AI is a v2 goal (see [ADR-0003](adr/0003-v1-cloud-byok-power-users.md)).
* **Bring Your Own Key (BYOK) Only:** Users supply their own provider API keys. There is no hosted service or subscription in v1. Advanced users may point ULTRON at any custom OpenAI-compatible base URL (e.g., a local server) without official support.
* **Target Audience:** Power users and developers who are comfortable obtaining and configuring API keys.
* **Naming:** "ULTRON" is a working codename. The final product name must be decided before the wake word model is trained. The product is published by **USE IT BY AI**.
* **Free & Open Source:** v1 is free and its source code is public (see [ADR-0005](adr/0005-open-source-zero-telemetry.md)).
* **Zero Telemetry:** No usage data is collected by default. Crash reports are opt-in and never contain command text, screen content, or file names.
* **Owner-Approved Updates:** Updates are signed and are installed only after the Owner approves them.
* **Graceful Offline Behavior:** When the connection or a provider fails, ULTRON explains the problem aloud using its local voice, keeps its stop command working, and never re-runs failed commands on its own.