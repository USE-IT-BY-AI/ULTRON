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
1. **macOS** (First Release)
2. **Linux** (Second Release)
3. **Windows** (Third Release)
4. **Mobile Platforms** *(Future consideration — final decision pending)*

---

## 3. Model Flexibility (Bring Your Own Model)
Because ULTRON is built for a wide range of users with different budgets, privacy preferences, and hardware capabilities, the application is strictly **model-agnostic**. Users have full freedom to choose and configure the AI backend that suits them:
* **High-Capability / Flagship Models:** For maximum accuracy and complex reasoning.
* **Lightweight / Fast Models:** For lower cost and faster response times.
* **Local Models:** For offline use, zero API costs, and maximum privacy.

---

## 4. Detailed Features & Capabilities

### 4.1 Always-On Standby & Instant Wake-Up
* Runs continuously in the background in a standby state without interrupting the user's workflow.
* Wakes up immediately upon hearing the user call it, providing prompt feedback to confirm it is listening and ready to receive commands.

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
Because ULTRON has deep control over the user's device, strict boundaries are defined to prevent unauthorized or accidental destructive actions. Two security approaches are planned based on capability feasibility:

### Scenario A: Voiceprint Authentication (Primary Approach)
* **Speaker Verification:** The application identifies and exclusively obeys the primary user's voiceprint, ignoring commands from other voices.
* **Confirmation Gates:** Routine actions execute smoothly, while high-risk or irreversible actions require explicit confirmation from the user before proceeding. High-risk actions include:
  * Deleting files or folders.
  * Moving files from one location to another.
  * Publishing or posting content online (e.g., social media, emails, public uploads).

### Scenario B: Permission-Locked Fallback (If Voiceprint Is Not Supported)
* **Locked by Default:** All high-risk and sensitive capabilities (deleting files, moving files, publishing content, etc.) are disabled by default for safety.
* **User-Controlled Unlock:** Users can manually review and enable specific sensitive permissions themselves through the application settings at their own discretion.