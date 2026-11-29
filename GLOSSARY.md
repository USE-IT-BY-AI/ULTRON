# ULTRON

A hands-free, voice-controlled desktop assistant that executes everyday commands and unscripted GUI tasks on the **Owner**'s computer.

## Product & People

**ULTRON**:
The working codename of the product; the final commercial name is still to be decided.
_Avoid_: treating it as the final brand

**USE IT BY AI**:
The organization that publishes the product.
_Avoid_: company name, brand (when meaning the publisher)

**Owner**:
The single enrolled person, one per operating-system account, whose **Voiceprint** the assistant obeys.
_Avoid_: primary user, user (when meaning the enrolled person), master

**Creator Attribution**:
The fixed answer naming Abdelhamid Alm-eldeen whenever the assistant is asked who made it.
_Avoid_: about message, credits

## Voice & Identity

**Wake Word**:
The single fixed spoken name, the final product name, that moves the assistant out of **Standby** to receive a **Command**.
_Avoid_: hotword, trigger phrase

**Standby**:
The resting state in which the assistant only listens for the **Wake Word**.
_Avoid_: idle, sleep

**Paused**:
The state in which the microphone is fully released and only the **Push-to-Talk Hotkey** can start a **Command**.
_Avoid_: muted, sleeping

**Command**:
A single spoken request from the **Owner**, captured after the **Wake Word**.
_Avoid_: query, prompt, utterance

**Voiceprint**:
The enrolled voice signature of the **Owner**, used to verify who is speaking.
_Avoid_: voice ID, speaker profile

**Standard Threshold**:
The **Voiceprint** confidence a **Command** must reach to be obeyed at all; below it the **Command** is ignored.

**Strict Threshold**:
The higher **Voiceprint** confidence required to confirm a **Sensitive** action by voice.

**Push-to-Talk Hotkey**:
A held physical key combination that captures a **Command** without the **Wake Word** or a **Voiceprint** check.
_Avoid_: PTT button, manual mode

**Follow-up Window**:
The few seconds after a spoken reply during which the **Owner** can give another **Command** without the **Wake Word**.
_Avoid_: conversation mode, continuous listening

## Routing & Execution

**Router**:
The decision step that chooses which **Tool** fulfils a **Command**.
_Avoid_: dispatcher, intent classifier

**Tool**:
One named capability the **Router** can invoke, such as launching an app or sending a message.
_Avoid_: action, skill, function

**Domain**:
One of the eleven capability groups that organize the deterministic **Tools**.
_Avoid_: category, module

**Tier**:
The execution channel a **Tool** uses, ordered by speed: native OS (1), AppleScript (2), **Shortcuts Pack** (3), **Computer Use** (4).
_Avoid_: level, layer

**Fast-Path**:
A small fixed set of phrases answered locally without the **Router**, such as stop and the creator question.
_Avoid_: shortcut, hardcoded intents

**Computer Use**:
The **Tier** 4 **Tool** that operates the screen like a human, by looking, clicking and typing, for tasks with no deterministic **Tool**.
_Avoid_: agent mode, GUI automation, RPA

**Shortcuts Pack**:
The bundle of pre-built macOS Shortcuts shipped with the product to reach capabilities that have no other interface.

**Step Limit**:
The maximum number of **Computer Use** steps one **Command** may take before the assistant must ask the **Owner** to continue.
_Avoid_: max iterations, budget

**Clarifying Question**:
The single spoken question the assistant asks when a **Command** matches several possible targets.
_Avoid_: disambiguation prompt

## Safety

**Safe**:
The risk level of a **Tool** use that is read-only or easily reversible and runs without confirmation.

**Sensitive**:
The risk level of a **Tool** use that is destructive, irreversible, externally visible, or security-altering, and must pass the **Confirmation Gate**.
_Avoid_: high-risk, HIGH_RISK, dangerous

**Confirmation Gate**:
The mandatory pause before any **Sensitive** action until the **Owner** confirms it.
_Avoid_: approval prompt, permission check

**Confirm Hotkey**:
A physical key combination that satisfies the **Confirmation Gate**, equivalent to the **HUD** Confirm button.
_Avoid_: approve shortcut

**Category Lock**:
An opt-in setting by which the **Owner** disables a whole group of **Sensitive** capabilities.
_Avoid_: permission lock, locked-by-default

**Kill Switch**:
The global hotkey that instantly halts everything the assistant is doing.
_Avoid_: panic button, hardware kill switch

**Physical Input Override**:
The rule that any real mouse or keyboard input by the **Owner** immediately stops **Computer Use**.
_Avoid_: mouse override, manual takeover

## Memory & Records

**Session Memory**:
Short-lived conversational context that lets follow-up **Commands** refer to earlier ones.
_Avoid_: context, history

**Audit Log**:
The local record of every **Command**, **Tool** use, and outcome, reviewable by the **Owner**.
_Avoid_: history, activity log

**HUD**:
The small floating overlay that shows the assistant's current state, transcript, and **Confirmation Gate** prompts.
_Avoid_: popup, overlay window
