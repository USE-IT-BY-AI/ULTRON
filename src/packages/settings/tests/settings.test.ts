import {
  createDefaultSafetySettingsSnapshot,
  createDefaultSettingsSnapshot,
  getApiKeyProviders,
  getSupportedProviders,
  getSupportedSttProviders,
  getSupportedTtsProviders,
  isProviderKeyConfigured,
  validateDualSlots,
  validateSafetySettingsConfig,
  validateSlotConfig,
  validateSpeechConfig,
  type LlmSlotConfig,
  type SttConfig,
  type TtsConfig,
} from "../index.ts";
import {
  AUDIT_VOICEPRINT_OPTIONS,
  DEFAULT_SESSION_TIMEOUT_SECONDS,
  createAuditWorkspaceController,
} from "../audit.ts";
import { createSettingsClient } from "../bridge.ts";
import {
  createDefaultPrivacySettingsSnapshot,
  createDefaultUpdateStatusSnapshot,
  createUpdatesPrivacyController,
} from "../updates.ts";

function assertEqual<T>(actual: T, expected: T, message: string): void {
  if (actual !== expected) {
    throw new Error(
      `${message}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`
    );
  }
}

function assertTrue(condition: boolean, message: string): void {
  if (!condition) {
    throw new Error(message);
  }
}

export async function runSettingsTests(): Promise<void> {
  // 1. All 6 BYOK providers are exposed cleanly
  const providers = getSupportedProviders();
  assertEqual(providers.length, 6, "supports all 6 BYOK providers");
  assertEqual(
    providers.map((p) => p.id).join(","),
    "openrouter,gemini,openai,claude,groq,custom",
    "provider IDs match canonical backend contract"
  );

  // 2. Speech defaults start on Groq Whisper + offline Piper TTS; ElevenLabs key slot exposed
  const apiKeyProviders = getApiKeyProviders();
  assertEqual(
    apiKeyProviders.some((p) => p.id === "elevenlabs"),
    true,
    "includes ElevenLabs in Keychain provider list"
  );
  assertEqual(
    getSupportedSttProviders()
      .map((p) => p.id)
      .join(","),
    "groq,openai",
    "STT providers support Groq and OpenAI Whisper"
  );
  assertEqual(
    getSupportedTtsProviders()
      .map((p) => p.id)
      .join(","),
    "piper,openai_tts,elevenlabs",
    "TTS providers include Piper default and optional Cloud TTS"
  );

  // 3. Default snapshot starts with dual slots, offline Piper TTS, and zero configured keys
  const defaults = createDefaultSettingsSnapshot();
  assertEqual(
    defaults.fast_router.provider,
    "openrouter",
    "default fast provider"
  );
  assertEqual(
    defaults.vision_computer_use.provider,
    "openrouter",
    "default vision provider"
  );
  assertEqual(defaults.stt.provider, "groq", "default STT provider");
  assertEqual(
    defaults.stt.model,
    "whisper-large-v3-turbo",
    "default STT Whisper model"
  );
  assertEqual(defaults.tts.provider, "piper", "default TTS is offline Piper");
  assertEqual(
    isProviderKeyConfigured(defaults, "openai"),
    false,
    "default snapshot has no keys configured"
  );

  // 3. Slot validation enforces custom base_url and non-empty models
  const validCustom = validateSlotConfig({
    provider: "custom",
    model: "  qwen-2.5-72b  ",
    base_url: "  http://127.0.0.1:11434/v1  ",
  });
  assertTrue(validCustom.valid, "valid custom slot passes");
  assertEqual(validCustom.normalized?.model, "qwen-2.5-72b", "trims model");
  assertEqual(
    validCustom.normalized?.base_url,
    "http://127.0.0.1:11434/v1",
    "trims base_url"
  );

  const missingCustomUrl = validateSlotConfig({
    provider: "custom",
    model: "qwen-2.5",
    base_url: null,
  });
  assertEqual(missingCustomUrl.valid, false, "custom without base_url fails");

  const invalidScheme = validateSlotConfig({
    provider: "custom",
    model: "qwen-2.5",
    base_url: "ws://bad-scheme/v1",
  });
  assertEqual(invalidScheme.valid, false, "non-http(s) base_url fails");

  const emptyModel = validateDualSlots(
    { provider: "groq", model: "   ", base_url: null },
    { provider: "claude", model: "claude-sonnet-4-20250514", base_url: null }
  );
  assertEqual(emptyModel.valid, false, "empty fast_router model fails");

  // Validate speech config rejects blank Cloud TTS voice ID and blank STT model
  assertEqual(
    validateSpeechConfig(
      { provider: "groq", model: "   " },
      { provider: "piper", voice: "auto", model: null }
    ).valid,
    false,
    "blank STT model fails validation"
  );
  assertEqual(
    validateSpeechConfig(
      { provider: "openai", model: "whisper-large-v3-turbo" },
      { provider: "elevenlabs", voice: "   ", model: "eleven_multilingual_v2" }
    ).valid,
    false,
    "blank Cloud TTS voice ID fails validation"
  );

  // 4. Bridge client invokes Rust commands, never persists secrets, and updates state
  const calls: Array<{ command: string; args?: Record<string, unknown> }> = [];
  let currentFast: LlmSlotConfig = defaults.fast_router;
  let currentVision: LlmSlotConfig = defaults.vision_computer_use;
  let currentStt: SttConfig = defaults.stt;
  let currentTts: TtsConfig = defaults.tts;
  const configured = new Set<string>();

  const client = createSettingsClient(
    async <T>(command: string, args?: Record<string, unknown>) => {
      calls.push({ command, args });
      if (command === "set_provider_api_key") {
        configured.add(String(args?.provider));
      } else if (command === "remove_provider_api_key") {
        configured.delete(String(args?.provider));
      } else if (command === "update_byok_slots") {
        currentFast = args?.fastRouter as LlmSlotConfig;
        currentVision = args?.visionComputerUse as LlmSlotConfig;
      } else if (command === "update_speech_settings") {
        currentStt = args?.stt as SttConfig;
        currentTts = args?.tts as TtsConfig;
      }
      return {
        fast_router: currentFast,
        vision_computer_use: currentVision,
        stt: currentStt,
        tts: currentTts,
        configured_providers: Array.from(configured),
        leaked_secret_ignored: "sk-must-not-survive-sanitize",
      } as T;
    }
  );

  const initialSnap = await client.getSettings();
  assertEqual(
    JSON.stringify(initialSnap).includes("sk-must-not-survive-sanitize"),
    false,
    "bridge strips unexpected non-snapshot fields"
  );

  // Blank key rejected before hitting IPC
  let rejectedBlank = false;
  try {
    await client.setProviderApiKey("groq", "   ");
  } catch {
    rejectedBlank = true;
  }
  assertTrue(rejectedBlank, "blank API key rejected client-side");

  const afterKey = await client.setProviderApiKey("groq", "  sk-groq-abc  ");
  assertTrue(
    isProviderKeyConfigured(afterKey, "groq"),
    "groq key marked configured"
  );
  assertEqual(
    calls[calls.length - 1]?.args?.apiKey,
    "sk-groq-abc",
    "trims API key before IPC"
  );

  const afterSlots = await client.updateSlots(
    { provider: "groq", model: "llama-3.3-70b-versatile", base_url: null },
    { provider: "custom", model: "qwen-vl", base_url: "https://vl.example/v1" }
  );
  assertEqual(
    afterSlots.fast_router.provider,
    "groq",
    "saves fast_router slot"
  );
  assertEqual(
    afterSlots.vision_computer_use.provider,
    "custom",
    "saves custom vision slot"
  );

  const afterRemove = await client.removeProviderApiKey("groq");
  assertEqual(
    isProviderKeyConfigured(afterRemove, "groq"),
    false,
    "groq key removed cleanly"
  );

  // 5. Speech settings update & ElevenLabs Keychain CRUD
  const afterElKey = await client.setProviderApiKey(
    "elevenlabs",
    "  sk_el_123  "
  );
  assertTrue(
    isProviderKeyConfigured(afterElKey, "elevenlabs"),
    "elevenlabs key marked configured"
  );
  const afterSpeech = await client.updateSpeech(
    { provider: "openai", model: "whisper-large-v3-turbo" },
    {
      provider: "elevenlabs",
      voice: "voice_abc",
      model: "eleven_multilingual_v2",
    }
  );
  assertEqual(afterSpeech.stt.provider, "openai", "updates STT provider");
  assertEqual(afterSpeech.tts.provider, "elevenlabs", "updates TTS provider");
  assertEqual(afterSpeech.tts.voice, "voice_abc", "updates Cloud TTS voice");

  const afterRemoveEl = await client.removeProviderApiKey("elevenlabs");
  assertEqual(
    isProviderKeyConfigured(afterRemoveEl, "elevenlabs"),
    false,
    "elevenlabs key removed cleanly"
  );

  // 6. Owner Voiceprint 3-phrase enrollment, manual re-enroll, and Push-to-Talk-only skip
  let vpState = {
    status: "unenrolled",
    enrolled_at_epoch_ms: null as number | null,
    phrases_required: 3,
    phrases_recorded: 0,
    standard_threshold: 0.6,
    strict_threshold: 0.75,
    model_available: true,
    wake_word_models_available: true,
  };
  const vpClient = createSettingsClient(async <T>(command: string) => {
    if (command === "get_voiceprint_status") {
      return vpState as T;
    }
    if (command === "record_voiceprint_phrase") {
      const nextRecorded = vpState.phrases_recorded + 1;
      vpState = {
        ...vpState,
        phrases_recorded: nextRecorded,
        status: nextRecorded >= 3 ? "enrolled" : "unenrolled",
        enrolled_at_epoch_ms: nextRecorded >= 3 ? 1_700_000_000_000 : null,
      };
      return vpState as T;
    }
    if (command === "skip_voiceprint_enrollment") {
      vpState = {
        ...vpState,
        status: "skipped_ptt_only",
        phrases_recorded: 0,
        enrolled_at_epoch_ms: null,
      };
      return vpState as T;
    }
    if (command === "clear_voiceprint_enrollment") {
      vpState = {
        ...vpState,
        status: "unenrolled",
        phrases_recorded: 0,
        enrolled_at_epoch_ms: null,
      };
      return vpState as T;
    }
    throw new Error(`unexpected command: ${command}`);
  });

  const initialVp = await vpClient.getVoiceprintStatus();
  assertEqual(initialVp.status, "unenrolled", "starts unenrolled");
  assertEqual(
    initialVp.standard_threshold,
    0.6,
    "exposes 0.60 Standard Threshold"
  );
  assertEqual(
    initialVp.strict_threshold,
    0.75,
    "exposes 0.75 Strict Threshold"
  );

  const p1 = await vpClient.recordVoiceprintPhrase();
  assertEqual(p1.phrases_recorded, 1, "records phrase 1 of 3");
  assertEqual(p1.status, "unenrolled", "stays unenrolled before 3 phrases");
  await vpClient.recordVoiceprintPhrase();
  const p3 = await vpClient.recordVoiceprintPhrase();
  assertEqual(p3.phrases_recorded, 3, "records phrase 3 of 3");
  assertEqual(p3.status, "enrolled", "transitions to enrolled on 3rd phrase");

  const skippedVp = await vpClient.skipVoiceprintEnrollment();
  assertEqual(
    skippedVp.status,
    "skipped_ptt_only",
    "skip enforces Push-to-Talk-only mode"
  );

  // 7. Opt-in Category Locks (none locked by default) & optional Touch ID
  let safetyState = {
    category_locks: {
      file_deletion: false,
      messaging_and_email: false,
      system_and_security: false,
      computer_use_sensitive: false,
    },
    touch_id_enabled: false,
  };
  const safetyClient = createSettingsClient(
    async <T>(command: string, args?: Record<string, unknown>) => {
      if (command === "get_safety_settings") {
        return safetyState as T;
      }
      if (command === "update_safety_settings") {
        const next = args?.safety as typeof safetyState;
        safetyState = {
          category_locks: { ...next.category_locks },
          touch_id_enabled: Boolean(next.touch_id_enabled),
        };
        return safetyState as T;
      }
      throw new Error(`unexpected safety command: ${command}`);
    }
  );

  const loadedSafety = await safetyClient.getSafetySettings();
  assertEqual(
    JSON.stringify(loadedSafety.category_locks),
    JSON.stringify({
      file_deletion: false,
      messaging_and_email: false,
      system_and_security: false,
      computer_use_sensitive: false,
    }),
    "all Category Locks start unlocked by default"
  );
  assertEqual(
    loadedSafety.touch_id_enabled,
    false,
    "Touch ID starts disabled by default"
  );

  const updatedSafety = await safetyClient.updateSafetySettings({
    ...loadedSafety,
    category_locks: {
      ...loadedSafety.category_locks,
      file_deletion: true,
    },
    touch_id_enabled: true,
  });
  assertEqual(
    updatedSafety.category_locks.file_deletion,
    true,
    "updates file_deletion Category Lock"
  );
  assertEqual(updatedSafety.touch_id_enabled, true, "enables Touch ID setting");

  // 8. Session Memory timeout & Owner-purgeable Audit Log workspace controller
  assertEqual(
    DEFAULT_SESSION_TIMEOUT_SECONDS,
    300,
    "Session Memory idle timeout defaults to 300 seconds (5 minutes)"
  );
  assertTrue(
    AUDIT_VOICEPRINT_OPTIONS.includes("failed") &&
      AUDIT_VOICEPRINT_OPTIONS.includes("verified_strict"),
    "exposes failed and strict voiceprint filter options"
  );

  let memoryTimeout = 300;
  let auditRows = [
    {
      id: 1,
      created_at: "2026-12-09T10:00:00.000Z",
      created_at_ms: 1765274400000,
      cmd_id: "cmd-1",
      command_text: "Open Safari",
      voiceprint_status: "verified_standard",
      voiceprint_score: 0.72,
      handled_by: "router",
      action: "tool_call",
      tool_tier: 1,
      tool_name: "open_application",
      action_summary: "Safari",
      outcome: "success",
      reply_text: "Opened Safari.",
      error_code: null,
    },
    {
      id: 2,
      created_at: "2026-12-10T10:00:00.000Z",
      created_at_ms: 1765360800000,
      cmd_id: "cmd-2",
      command_text: "Send message to Ahmed",
      voiceprint_status: "verified_strict",
      voiceprint_score: 0.89,
      handled_by: "router",
      action: "clarifying_question",
      tool_tier: 2,
      tool_name: "send_message",
      action_summary: "Ahmed",
      outcome: "clarifying_question",
      reply_text: "Which Ahmed: Ahmed Ali or Ahmed Hassan?",
      error_code: null,
    },
  ];

  const auditClient = createSettingsClient(
    async <T>(command: string, args?: Record<string, unknown>) => {
      if (command === "get_memory_settings") {
        return { session_timeout_seconds: memoryTimeout } as T;
      }
      if (command === "update_memory_settings") {
        const mem = args?.memory as { session_timeout_seconds: number };
        memoryTimeout = mem.session_timeout_seconds;
        return { session_timeout_seconds: memoryTimeout } as T;
      }
      if (command === "query_audit_logs") {
        const query = (args?.query ?? {}) as Record<string, unknown>;
        const search = String(query.search ?? "").toLowerCase();
        const outcome = String(query.outcome ?? "");
        const filtered = auditRows.filter((row) => {
          if (search && !row.command_text.toLowerCase().includes(search)) {
            return false;
          }
          if (outcome && row.outcome !== outcome) {
            return false;
          }
          return true;
        });
        return { entries: filtered, total_count: filtered.length } as T;
      }
      if (command === "purge_audit_logs") {
        const req = args?.request as {
          scope: "all" | "date_range";
          start_at?: string;
          end_at?: string;
        };
        if (req.scope === "all") {
          const deleted = auditRows.length;
          auditRows = [];
          return { scope: "all", deleted } as T;
        }
        const before = auditRows.length;
        auditRows = auditRows.filter((row) => {
          const day = row.created_at.slice(0, 10);
          return !(
            (!req.start_at || day >= req.start_at) &&
            (!req.end_at || day <= req.end_at)
          );
        });
        return { scope: "date_range", deleted: before - auditRows.length } as T;
      }
      throw new Error(`unexpected audit/memory command: ${command}`);
    }
  );

  const workspace = createAuditWorkspaceController(auditClient);
  assertEqual(
    workspace.getState().canPurgeRange,
    false,
    "range purge disabled until a date bound is entered"
  );

  const hydrated = await workspace.hydrate();
  assertEqual(
    hydrated.memory.session_timeout_seconds,
    300,
    "hydrates default timeout"
  );
  assertEqual(hydrated.page.total_count, 2, "hydrates initial audit entries");

  workspace.setTimeoutDraft(-5);
  const negativeTimeout = await workspace.saveTimeout();
  assertEqual(
    negativeTimeout.ok,
    false,
    "workspace rejects negative session timeout"
  );

  workspace.setTimeoutDraft(90_000);
  const excessiveTimeout = await workspace.saveTimeout();
  assertEqual(
    excessiveTimeout.ok,
    false,
    "workspace rejects session timeout exceeding 24h"
  );

  workspace.setTimeoutDraft(0);
  const badTimeout = await workspace.saveTimeout();
  assertEqual(badTimeout.ok, false, "workspace rejects zero timeout");

  workspace.updateFilters({ start_at: "", end_at: "" });
  const missingRange = await workspace.purgeRange();
  assertEqual(
    missingRange.ok,
    false,
    "workspace rejects date_range purge when both bounds are empty"
  );

  workspace.updateFilters({ start_at: "2026-12-10", end_at: "2026-12-09" });
  const reversedRange = await workspace.purgeRange();
  assertEqual(reversedRange.ok, false, "workspace rejects inverted date range");

  workspace.setTimeoutDraft(180);
  const savedTimeout = await workspace.saveTimeout();
  assertEqual(savedTimeout.ok, true, "workspace saves valid timeout");
  assertEqual(
    workspace.getState().memory.session_timeout_seconds,
    180,
    "updates session timeout state"
  );

  workspace.updateFilters({
    search: "Ahmed",
    outcome: "clarifying_question",
  });
  await workspace.refresh();
  assertEqual(
    workspace.getState().page.total_count,
    1,
    "filters audit logs by keyword and outcome"
  );
  assertEqual(
    workspace.getState().page.entries[0]?.voiceprint_status,
    "verified_strict",
    "preserves voiceprint verification status"
  );

  workspace.updateFilters({
    search: "",
    outcome: "",
    start_at: "2026-12-09",
    end_at: "2026-12-09",
  });
  assertEqual(
    workspace.getState().canPurgeRange,
    true,
    "enables range purge once date bounds are present"
  );
  const rangePurge = await workspace.purgeRange();
  assertEqual(
    rangePurge.result?.deleted,
    1,
    "date-range purge removes matching day"
  );

  // Even when a search filter currently matches 0 rows, Purge All deletes remaining DB rows
  workspace.updateFilters({
    search: "nonexistent-keyword",
    start_at: "",
    end_at: "",
  });
  await workspace.refresh();
  assertEqual(
    workspace.getState().page.total_count,
    0,
    "filtered view currently shows 0 rows"
  );
  const fullPurge = await workspace.purgeAll();
  assertEqual(
    fullPurge.result?.deleted,
    1,
    "complete purge deletes remaining DB rows despite empty filtered view"
  );

  workspace.updateFilters({ search: "" });
  await workspace.refresh();
  assertEqual(
    workspace.getState().page.total_count,
    0,
    "Audit Log is empty after full Owner purge"
  );

  // 8. Safety customization defaults, validation, normalization, and IPC bridge serialization
  const defaultSafety = createDefaultSafetySettingsSnapshot();
  assertEqual(
    defaultSafety.custom_sensitive_keywords.length,
    0,
    "default safety custom keywords start empty"
  );
  assertEqual(
    defaultSafety.standard_threshold,
    0.6,
    "default standard threshold"
  );
  assertEqual(defaultSafety.strict_threshold, 0.75, "default strict threshold");
  assertEqual(
    defaultSafety.kill_switch_hotkey,
    "Cmd+Shift+Escape",
    "default kill switch hotkey"
  );
  assertEqual(
    defaultSafety.computer_use_step_limit,
    25,
    "default computer use step limit"
  );

  const validSafety = validateSafetySettingsConfig({
    ...defaultSafety,
    custom_sensitive_keywords: [
      "  Production Deploy ",
      "wire transfer",
      "production deploy",
      "",
    ],
    standard_threshold: 0.55,
    strict_threshold: 0.85,
    kill_switch_hotkey: "opt + control + k",
  });
  assertEqual(validSafety.valid, true, "valid custom safety settings pass");
  assertEqual(
    validSafety.normalized?.custom_sensitive_keywords.join(","),
    "production deploy,wire transfer",
    "normalizes and deduplicates custom sensitive keywords"
  );
  assertEqual(
    validSafety.normalized?.kill_switch_hotkey,
    "Ctrl+Alt+K",
    "normalizes kill switch hotkey canonically"
  );

  assertEqual(
    validateSafetySettingsConfig({ ...defaultSafety, standard_threshold: 0.35 })
      .valid,
    false,
    "rejects standard threshold below 0.40"
  );
  assertEqual(
    validateSafetySettingsConfig({
      ...defaultSafety,
      standard_threshold: 0.8,
      strict_threshold: 0.7,
    }).valid,
    false,
    "rejects standard > strict threshold"
  );
  assertEqual(
    validateSafetySettingsConfig({
      ...defaultSafety,
      kill_switch_hotkey: "Escape",
    }).valid,
    false,
    "rejects kill switch hotkey without modifier"
  );
  assertEqual(
    validateSafetySettingsConfig({
      ...defaultSafety,
      kill_switch_hotkey: "Cmd+Bogus",
    }).valid,
    false,
    "rejects unsupported kill switch key"
  );
  assertEqual(
    validateSafetySettingsConfig({
      ...defaultSafety,
      custom_sensitive_keywords: ["bad\u0007keyword"],
    }).valid,
    false,
    "rejects control characters in custom sensitive keywords"
  );
  assertEqual(
    validateSafetySettingsConfig({
      ...defaultSafety,
      computer_use_step_limit: 4,
    }).valid,
    false,
    "rejects step limit below 5"
  );
  assertEqual(
    validateSafetySettingsConfig({
      ...defaultSafety,
      computer_use_step_limit: 101,
    }).valid,
    false,
    "rejects step limit above 100"
  );
  assertEqual(
    validateSafetySettingsConfig({
      ...defaultSafety,
      computer_use_step_limit: 40,
    }).normalized?.computer_use_step_limit,
    40,
    "accepts valid step limit"
  );

  // Sanitization falls back cleanly when persisted fields are invalid or legacy
  const fallbackClient = createSettingsClient(
    async <T>() =>
      ({
        category_locks: { file_deletion: true },
        touch_id_enabled: true,
        custom_sensitive_keywords: ["  Deploy ", 42, "deploy"],
        standard_threshold: 0.99,
        strict_threshold: 0.4,
        kill_switch_hotkey: "Escape",
      }) as T
  );
  const sanitizedSafety = await fallbackClient.getSafetySettings();
  assertEqual(
    sanitizedSafety.category_locks.file_deletion,
    true,
    "keeps valid lock"
  );
  assertEqual(
    sanitizedSafety.custom_sensitive_keywords.join(","),
    "deploy",
    "normalizes mixed keyword entries on sanitize"
  );
  assertEqual(
    sanitizedSafety.standard_threshold,
    0.6,
    "resets invalid standard threshold"
  );
  assertEqual(
    sanitizedSafety.strict_threshold,
    0.75,
    "resets invalid strict threshold"
  );
  assertEqual(
    sanitizedSafety.kill_switch_hotkey,
    "Cmd+Shift+Escape",
    "resets invalid hotkey on sanitize"
  );
  assertEqual(
    sanitizedSafety.computer_use_step_limit,
    25,
    "defaults missing/invalid step limit to 25 on sanitize"
  );

  const bridgeCalls: Array<{ cmd: string; args?: Record<string, unknown> }> =
    [];
  const customSafetyClient = createSettingsClient(
    async <T>(cmd: string, args?: Record<string, unknown>) => {
      bridgeCalls.push({ cmd, args });
      return (args?.safety ?? defaultSafety) as T;
    }
  );
  const savedSafety = await customSafetyClient.updateSafetySettings({
    ...defaultSafety,
    custom_sensitive_keywords: ["  Secret Key  "],
    standard_threshold: 0.55,
    strict_threshold: 0.8,
    kill_switch_hotkey: "shift+cmd+esc",
  });
  assertEqual(
    savedSafety.kill_switch_hotkey,
    "Cmd+Shift+Escape",
    "bridge saves normalized hotkey"
  );
  assertEqual(
    bridgeCalls[0]?.cmd,
    "update_safety_settings",
    "invokes update_safety_settings"
  );

  let bridgeRejected = false;
  try {
    await customSafetyClient.updateSafetySettings({
      ...defaultSafety,
      kill_switch_hotkey: "Escape",
    });
  } catch {
    bridgeRejected = true;
  }
  assertTrue(
    bridgeRejected,
    "bridge rejects invalid safety settings before invoking backend"
  );

  // Updates & Opt-In Crash Reporting (ADR-0005): Owner approval + zero default telemetry
  const defaultUpdate = createDefaultUpdateStatusSnapshot();
  assertEqual(defaultUpdate.auto_install_enabled, false, "auto install off");
  assertEqual(defaultUpdate.state, "idle", "initial update state idle");

  const defaultPrivacy = createDefaultPrivacySettingsSnapshot();
  assertEqual(
    defaultPrivacy.crash_reporting_enabled,
    false,
    "crash reporting defaults off"
  );
  assertEqual(
    defaultPrivacy.default_telemetry_enabled,
    false,
    "default telemetry always off"
  );

  const updateCalls: Array<{ cmd: string; args?: Record<string, unknown> }> =
    [];
  const updateClient = createSettingsClient(
    async <T>(cmd: string, args?: Record<string, unknown>) => {
      updateCalls.push({ cmd, args });
      if (cmd === "check_for_updates") {
        return {
          state: "available",
          current_version: "0.1.0",
          available_update: {
            version: "0.2.0",
            current_version: "0.1.0",
            body: "Signed update notes",
            pub_date: "2026-12-23T00:00:00Z",
          },
          message: "v0.2.0 available",
          restart_required: false,
          auto_install_enabled: true, // backend coercion must stay false
        } as T;
      }
      if (cmd === "install_approved_update") {
        return {
          state: "installed",
          current_version: "0.1.0",
          available_update: {
            version: args?.version,
            current_version: "0.1.0",
          },
          message: "Installed",
          restart_required: true,
          auto_install_enabled: false,
        } as T;
      }
      if (cmd === "update_privacy_settings") {
        return {
          crash_reporting_enabled: args?.crashReportingEnabled,
          default_telemetry_enabled: true, // sanitizer must force false
        } as T;
      }
      if (cmd === "preview_scrubbed_crash_report") {
        return {
          app_version: "0.1.0",
          os_version: "macos",
          arch: "aarch64",
          component: "os_tools",
          error_kind: "sample_preview",
          message: "Failed to open [REDACTED_PATH]",
          backtrace_frames: ["ultron_lib::host::run"],
          timestamp_utc_hour: "2026-12-23T09:00Z",
          stripped_fields: ["command_text", "screen_content", "file_paths"],
        } as T;
      }
      return defaultUpdate as T;
    }
  );

  const available = await updateClient.checkForUpdates();
  assertEqual(available.state, "available", "update check returns available");
  assertEqual(
    available.auto_install_enabled,
    false,
    "sanitizer keeps auto_install_enabled false"
  );
  assertEqual(updateCalls.length, 1, "check never triggers install");

  let refusedUnapproved = false;
  try {
    await updateClient.installApprovedUpdate("0.2.0", false);
  } catch {
    refusedUnapproved = true;
  }
  assertTrue(refusedUnapproved, "bridge refuses unapproved update install");
  assertEqual(updateCalls.length, 1, "unapproved install does not call IPC");

  const installed = await updateClient.installApprovedUpdate("0.2.0", true);
  assertEqual(installed.state, "installed", "approved update installs");
  assertEqual(installed.restart_required, true, "installed sets restart flag");

  const optedIn = await updateClient.updatePrivacySettings(true);
  assertEqual(optedIn.crash_reporting_enabled, true, "opt-in persists");
  assertEqual(
    optedIn.default_telemetry_enabled,
    false,
    "default telemetry remains forced false"
  );

  const preview = await updateClient.previewScrubbedCrashReport();
  assertEqual(preview.component, "os_tools", "preview returns component");
  assertTrue(
    preview.stripped_fields.includes("command_text"),
    "preview declares stripped fields"
  );

  const controller = createUpdatesPrivacyController(updateClient);
  await controller.hydrate();
  const checked = await controller.checkForUpdates();
  assertEqual(checked.state.update.state, "available", "controller checks");
  const dismissed = await controller.dismissUpdate();
  assertEqual(dismissed.state.update.state, "idle", "controller dismisses");
  const toggled = await controller.setCrashReporting(true);
  assertEqual(
    toggled.state.privacy.crash_reporting_enabled,
    true,
    "controller toggles opt-in crash reporting"
  );
  const previewed = await controller.previewCrashReport();
  assertEqual(
    previewed.state.previewReport?.component,
    "os_tools",
    "controller loads scrubbed preview"
  );

  // Batch 2: strict custom base_url validation + hydrate error surfacing
  for (const badUrl of [
    "https://:bad/v1",
    "https://user:pass@example.com/v1",
    "http://169.254.169.254/latest/meta-data",
    "http://[fd00:ec2::254]/v1",
    "http://[fd00:0ec2::254]/v1",
    "http://[::ffff:169.254.169.254]/v1",
    "http://[febf::1]/v1",
    "http://metadata.google.internal/v1",
    "http://0.0.0.0:8080/v1",
  ]) {
    const res = validateDualSlots(
      { provider: "custom", model: "local", base_url: badUrl },
      { provider: "openai", model: "gpt-4o", base_url: null }
    );
    assertEqual(
      res.valid,
      false,
      `should reject disallowed base_url ${badUrl}`
    );
  }

  const failingSettingsClient = createSettingsClient(async (command) => {
    throw new Error(`boom:${command}`);
  });
  const failingUpdates = createUpdatesPrivacyController(failingSettingsClient);
  const failedUpState = await failingUpdates.hydrate();
  assertTrue(
    Boolean(failedUpState.errorMessage?.includes("Update status load failed")),
    "updates controller surfaces hydrate errors"
  );
  const failingAudit = createAuditWorkspaceController(failingSettingsClient);
  const failedAuditState = await failingAudit.hydrate();
  assertTrue(
    Boolean(failedAuditState.errorMessage?.includes("Audit Log load failed")),
    "audit controller surfaces hydrate errors"
  );
  const clearedAuditState = failingAudit.setTimeoutDraft(300);
  assertEqual(
    clearedAuditState.errorMessage,
    null,
    "audit controller clears stale hydrate error on subsequent action"
  );
}
