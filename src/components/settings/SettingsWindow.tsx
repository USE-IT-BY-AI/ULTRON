import { useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

import {
  createDefaultSafetySettingsSnapshot,
  createDefaultSettingsSnapshot,
  createDefaultVoiceprintSnapshot,
  getApiKeyProviders,
  getCategoryLockMetadata,
  getSupportedSttProviders,
  getSupportedTtsProviders,
  isProviderKeyConfigured,
  validateDualSlots,
  validateSafetySettingsConfig,
  validateSpeechConfig,
  type ApiKeyProviderId,
  type ByokSettingsSnapshot,
  type CategoryLockId,
  type LlmSlotConfig,
  type SafetySettingsSnapshot,
  type SttConfig,
  type SttProviderId,
  type TtsConfig,
  type TtsProviderId,
  type VoiceprintSnapshot,
} from "../../packages/settings/index.ts";
import { createSettingsClient } from "../../packages/settings/bridge.ts";
import {
  createDefaultPrivacySettingsSnapshot,
  createDefaultUpdateStatusSnapshot,
  createUpdatesPrivacyController,
  type UpdatesPrivacyState,
} from "../../packages/settings/updates.ts";
import {
  createDefaultShortcutsPackStatus,
  createDefaultTccDiagnostics,
  type ShortcutsPackStatus,
  type TccDiagnosticsSnapshot,
  type TccSettingsPane,
} from "../../packages/onboarding/index.ts";
import { createOnboardingClient } from "../../packages/onboarding/bridge.ts";
import { AuditLogSection } from "./AuditLogSection.tsx";
import { SlotEditor } from "./ByokEditors.tsx";
import {
  ShortcutsPackPanel,
  TccDiagnosticsPanel,
} from "./DiagnosticsSections.tsx";
import {
  PrivacyTelemetrySection,
  UpdatesSection,
} from "./UpdatesAndPrivacySections.tsx";

export function SettingsWindow() {
  const client = useMemo(
    () => createSettingsClient((command, args) => invoke(command, args)),
    []
  );
  const onboardingClient = useMemo(
    () => createOnboardingClient((command, args) => invoke(command, args)),
    []
  );
  const apiKeyProviders = getApiKeyProviders();
  const categoryLockDefs = getCategoryLockMetadata();
  const sttProviders = getSupportedSttProviders();
  const ttsProviders = getSupportedTtsProviders();

  const [snapshot, setSnapshot] = useState<ByokSettingsSnapshot>(
    createDefaultSettingsSnapshot
  );
  const [fastSlot, setFastSlot] = useState<LlmSlotConfig>(snapshot.fast_router);
  const [visionSlot, setVisionSlot] = useState<LlmSlotConfig>(
    snapshot.vision_computer_use
  );
  const [sttDraft, setSttDraft] = useState<SttConfig>(snapshot.stt);
  const [ttsDraft, setTtsDraft] = useState<TtsConfig>(snapshot.tts);
  const [keyDrafts, setKeyDrafts] = useState<
    Partial<Record<ApiKeyProviderId, string>>
  >({});
  const [voiceprint, setVoiceprint] = useState<VoiceprintSnapshot>(
    createDefaultVoiceprintSnapshot
  );
  const [safetySettings, setSafetySettings] = useState<SafetySettingsSnapshot>(
    createDefaultSafetySettingsSnapshot
  );
  const [keywordsDraft, setKeywordsDraft] = useState("");
  const [standardThresholdDraft, setStandardThresholdDraft] = useState(
    safetySettings.standard_threshold
  );
  const [strictThresholdDraft, setStrictThresholdDraft] = useState(
    safetySettings.strict_threshold
  );
  const [killSwitchHotkeyDraft, setKillSwitchHotkeyDraft] = useState(
    safetySettings.kill_switch_hotkey
  );
  const [stepLimitDraft, setStepLimitDraft] = useState(
    safetySettings.computer_use_step_limit
  );
  const [tcc, setTcc] = useState<TccDiagnosticsSnapshot>(
    createDefaultTccDiagnostics
  );
  const [shortcuts, setShortcuts] = useState<ShortcutsPackStatus>(
    createDefaultShortcutsPackStatus
  );
  const updatesController = useMemo(
    () => createUpdatesPrivacyController(client),
    [client]
  );
  const [updatesPrivacy, setUpdatesPrivacy] = useState<UpdatesPrivacyState>(
    () => ({
      update: createDefaultUpdateStatusSnapshot(),
      privacy: createDefaultPrivacySettingsSnapshot(),
      previewReport: null,
      errorMessage: null,
    })
  );
  const [enrolling, setEnrolling] = useState(false);
  const [confirmRemoveProvider, setConfirmRemoveProvider] =
    useState<ApiKeyProviderId | null>(null);
  const [confirmResetVoiceprint, setConfirmResetVoiceprint] = useState(false);
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const auditLogRef = useRef<HTMLDivElement | null>(null);
  const updatesRef = useRef<HTMLDivElement | null>(null);
  const pendingSectionRef = useRef<"audit-log" | "updates" | null>(null);

  const scrollToSection = (section: "audit-log" | "updates") => {
    const ref = section === "updates" ? updatesRef : auditLogRef;
    ref.current?.scrollIntoView({
      behavior: "smooth",
      block: "start",
    });
  };

  useEffect(() => {
    const win = window as Window & {
      __ULTRON_INITIAL_SETTINGS_SECTION__?: string;
    };
    const querySection = new URLSearchParams(window.location.search).get(
      "section"
    );
    const requestedInitial =
      win.__ULTRON_INITIAL_SETTINGS_SECTION__ ??
      (window.location.hash === "#audit-log" || querySection === "audit-log"
        ? "audit-log"
        : window.location.hash === "#updates" || querySection === "updates"
          ? "updates"
          : null);
    if (requestedInitial === "audit-log" || requestedInitial === "updates") {
      delete win.__ULTRON_INITIAL_SETTINGS_SECTION__;
      pendingSectionRef.current = requestedInitial;
      requestAnimationFrame(() => scrollToSection(requestedInitial));
    }

    let active = true;
    let unlisten: (() => void) | undefined;
    void listen<string>("settings:navigate", (event) => {
      if (event.payload === "audit-log" || event.payload === "updates") {
        scrollToSection(event.payload);
      }
    })
      .then((fn) => {
        if (!active) {
          fn();
        } else {
          unlisten = fn;
        }
      })
      .catch(() => {
        // Ignore in non-Tauri browser preview contexts
      });

    return () => {
      active = false;
      if (unlisten) {
        unlisten();
      }
    };
  }, []);

  useEffect(() => {
    let active = true;
    void (async () => {
      try {
        const [
          loaded,
          vpRes,
          safetyRes,
          tccRes,
          shortcutsRes,
          loadedUpdatesPrivacy,
        ] = await Promise.all([
          client.getSettings(),
          Promise.resolve()
            .then(() => client.getVoiceprintStatus())
            .then(
              (value) => ({ ok: true as const, value }),
              (reason: unknown) => ({ ok: false as const, reason })
            ),
          Promise.resolve()
            .then(() => client.getSafetySettings())
            .then(
              (value) => ({ ok: true as const, value }),
              (reason: unknown) => ({ ok: false as const, reason })
            ),
          Promise.resolve()
            .then(() => onboardingClient.getTccDiagnostics())
            .then(
              (value) => ({ ok: true as const, value }),
              (reason: unknown) => ({ ok: false as const, reason })
            ),
          Promise.resolve()
            .then(() => onboardingClient.getShortcutsPackStatus())
            .then(
              (value) => ({ ok: true as const, value }),
              (reason: unknown) => ({ ok: false as const, reason })
            ),
          updatesController.hydrate(),
        ]);
        if (!active) {
          return;
        }
        const loadErrors: string[] = [];
        const loadedVp = vpRes.ok
          ? vpRes.value
          : (loadErrors.push(`Voiceprint load failed: ${String(vpRes.reason)}`),
            createDefaultVoiceprintSnapshot());
        const loadedSafety = safetyRes.ok
          ? safetyRes.value
          : (loadErrors.push(
              `Safety settings load failed: ${String(safetyRes.reason)}`
            ),
            createDefaultSafetySettingsSnapshot());
        const loadedTcc = tccRes.ok
          ? tccRes.value
          : (loadErrors.push(
              `TCC diagnostics load failed: ${String(tccRes.reason)}`
            ),
            createDefaultTccDiagnostics());
        const loadedShortcuts = shortcutsRes.ok
          ? shortcutsRes.value
          : (loadErrors.push(
              `Shortcuts status load failed: ${String(shortcutsRes.reason)}`
            ),
            createDefaultShortcutsPackStatus());
        if (loadedUpdatesPrivacy.errorMessage) {
          loadErrors.push(loadedUpdatesPrivacy.errorMessage);
        }
        setSnapshot(loaded);
        setFastSlot(loaded.fast_router);
        setVisionSlot(loaded.vision_computer_use);
        setSttDraft(loaded.stt);
        setTtsDraft(loaded.tts);
        setVoiceprint(loadedVp);
        setSafetySettings(loadedSafety);
        setKeywordsDraft(loadedSafety.custom_sensitive_keywords.join(", "));
        setStandardThresholdDraft(loadedSafety.standard_threshold);
        setStrictThresholdDraft(loadedSafety.strict_threshold);
        setKillSwitchHotkeyDraft(loadedSafety.kill_switch_hotkey);
        setStepLimitDraft(loadedSafety.computer_use_step_limit);
        setTcc(loadedTcc);
        setShortcuts(loadedShortcuts);
        setUpdatesPrivacy(loadedUpdatesPrivacy);
        if (loadErrors.length > 0) {
          setErrorMessage(loadErrors.join(" | "));
        }
        if (pendingSectionRef.current) {
          const target = pendingSectionRef.current;
          pendingSectionRef.current = null;
          requestAnimationFrame(() => scrollToSection(target));
        }
      } catch (err) {
        if (active) {
          setErrorMessage(
            err instanceof Error ? err.message : "Failed to load BYOK settings."
          );
        }
      }
    })();
    return () => {
      active = false;
    };
  }, [client]);

  const runBusyAction = async (action: () => Promise<void>) => {
    setBusy(true);
    try {
      await action();
    } catch (err) {
      setStatusMessage(null);
      setErrorMessage(
        err instanceof Error ? err.message : "Settings update failed."
      );
    } finally {
      setBusy(false);
    }
  };

  const runMutation = async (
    action: () => Promise<ByokSettingsSnapshot>,
    feedback: string,
    options: {
      syncSlotDrafts?: boolean;
      syncSpeechDrafts?: boolean;
      clearKeyProvider?: ApiKeyProviderId;
    } = {}
  ) =>
    runBusyAction(async () => {
      const next = await action();
      setSnapshot(next);
      if (options.syncSlotDrafts) {
        setFastSlot(next.fast_router);
        setVisionSlot(next.vision_computer_use);
      }
      if (options.syncSpeechDrafts) {
        setSttDraft(next.stt);
        setTtsDraft(next.tts);
      }
      if (options.clearKeyProvider) {
        const provider = options.clearKeyProvider;
        setKeyDrafts((prev) => ({ ...prev, [provider]: "" }));
      }
      setErrorMessage(null);
      setStatusMessage(feedback);
    });

  const syncSafetyDrafts = (next: SafetySettingsSnapshot) => {
    setSafetySettings(next);
    setKeywordsDraft(next.custom_sensitive_keywords.join(", "));
    setStandardThresholdDraft(next.standard_threshold);
    setStrictThresholdDraft(next.strict_threshold);
    setKillSwitchHotkeyDraft(next.kill_switch_hotkey);
    setStepLimitDraft(next.computer_use_step_limit);
  };

  const saveSafetySettings = (
    nextSafety: SafetySettingsSnapshot,
    feedback: string,
    syncDrafts = false
  ) => {
    const check = validateSafetySettingsConfig(nextSafety);
    if (!check.valid || !check.normalized) {
      setStatusMessage(null);
      setErrorMessage(check.error ?? "Invalid safety settings configuration.");
      return;
    }
    const normalized = check.normalized;
    void runBusyAction(async () => {
      const saved = await client.updateSafetySettings(normalized);
      if (syncDrafts) {
        syncSafetyDrafts(saved);
      } else {
        setSafetySettings(saved);
      }
      const updatedVp = await client.getVoiceprintStatus().catch(() => null);
      if (updatedVp) {
        setVoiceprint(updatedVp);
      }
      setStatusMessage(feedback);
      setErrorMessage(null);
    });
  };

  const handleSaveSafetyCustomization = () => {
    const keywords = keywordsDraft
      .split(/[\n,]/)
      .map((kw) => kw.trim())
      .filter(Boolean);
    saveSafetySettings(
      {
        ...safetySettings,
        custom_sensitive_keywords: keywords,
        standard_threshold: standardThresholdDraft,
        strict_threshold: strictThresholdDraft,
        kill_switch_hotkey: killSwitchHotkeyDraft,
        computer_use_step_limit: stepLimitDraft,
      },
      "Saved custom sensitive keywords, Voiceprint thresholds, Kill Switch hotkey, and Computer Use Step Limit.",
      true
    );
  };

  const handleSaveSlots = async () => {
    const check = validateDualSlots(fastSlot, visionSlot);
    if (!check.valid) {
      setStatusMessage(null);
      setErrorMessage(check.error ?? "Invalid LLM slot configuration.");
      return;
    }

    await runMutation(
      () => client.updateSlots(fastSlot, visionSlot),
      "Saved Fast/Router and Vision/Computer Use slots.",
      { syncSlotDrafts: true }
    );
  };

  const handleSaveSpeech = async () => {
    const check = validateSpeechConfig(sttDraft, ttsDraft);
    if (!check.valid) {
      setStatusMessage(null);
      setErrorMessage(check.error ?? "Invalid speech configuration.");
      return;
    }

    await runMutation(
      () => client.updateSpeech(sttDraft, ttsDraft),
      "Saved Cloud STT and TTS preferences.",
      { syncSpeechDrafts: true }
    );
  };

  const handleSaveKey = async (provider: ApiKeyProviderId) => {
    const draft = keyDrafts[provider] ?? "";
    await runMutation(
      () => client.setProviderApiKey(provider, draft),
      `Saved ${provider} API key securely in macOS Keychain.`,
      { clearKeyProvider: provider }
    );
  };

  const handleRemoveKey = async (provider: ApiKeyProviderId) => {
    await runMutation(
      () => client.removeProviderApiKey(provider),
      `Removed ${provider} API key from macOS Keychain.`
    );
  };

  const runVoiceprintMutation = async (
    action: () => Promise<VoiceprintSnapshot>,
    feedback: string | ((next: VoiceprintSnapshot) => string),
    nextEnrolling?: (next: VoiceprintSnapshot) => boolean
  ) =>
    runBusyAction(async () => {
      const next = await action();
      setVoiceprint(next);
      if (nextEnrolling) {
        setEnrolling(nextEnrolling(next));
      }
      setErrorMessage(null);
      setStatusMessage(
        typeof feedback === "function" ? feedback(next) : feedback
      );
    });

  const ENROLLMENT_PROMPTS = [
    '"ULTRON, what is on my calendar today?"',
    '"ULTRON, open Safari and check my messages."',
    '"ULTRON, verify and lock my Owner voiceprint."',
  ] as const;

  const handleRecordPhrase = async () => {
    setEnrolling(true);
    await runVoiceprintMutation(
      () => client.recordVoiceprintPhrase(),
      (next) =>
        next.status === "enrolled" &&
        next.phrases_recorded >= next.phrases_required
          ? "Owner Voiceprint enrolled across 3 phrases. Wake Word and Follow-up Window are now active."
          : `Captured phrase ${next.phrases_recorded} of ${next.phrases_required}. Record the next phrase when ready.`,
      (next) =>
        next.phrases_recorded > 0 &&
        next.phrases_recorded < next.phrases_required
    );
  };

  const handleCancelEnrollment = async () => {
    await runVoiceprintMutation(
      () => client.cancelVoiceprintEnrollment(),
      "Cancelled in-progress Voiceprint recording without modifying your Voiceprint.",
      () => false
    );
  };

  const handleSkipVoiceprint = async () => {
    await runVoiceprintMutation(
      () => client.skipVoiceprintEnrollment(),
      "Voiceprint skipped — ULTRON is locked to Push-to-Talk Hotkey mode with the microphone released.",
      () => false
    );
  };

  const handleClearVoiceprint = async () => {
    await runVoiceprintMutation(
      () => client.clearVoiceprintEnrollment(),
      "Cleared enrolled Owner Voiceprint. Wake Word stays paused until manual re-enrollment.",
      () => false
    );
  };

  const selectedTtsMeta = ttsProviders.find((p) => p.id === ttsDraft.provider);
  const isEnrollmentActive =
    enrolling ||
    (voiceprint.phrases_recorded > 0 &&
      voiceprint.phrases_recorded < voiceprint.phrases_required);

  return (
    <main className="min-h-screen bg-zinc-950 p-6 text-zinc-100">
      <div className="mx-auto max-w-3xl space-y-6">
        <header className="flex flex-wrap items-start justify-between gap-3 border-b border-zinc-800 pb-4">
          <div>
            <h1 className="text-lg font-semibold">
              ULTRON Settings — BYOK LLM Routing
            </h1>
            <p className="mt-1 text-xs text-zinc-400">
              API keys are stored exclusively in the macOS Keychain and synced
              in memory to the Python Sidecar only when active. They are never
              written to JSON or SQLite.
            </p>
          </div>
          <button
            type="button"
            disabled={busy}
            onClick={() =>
              void runBusyAction(async () => {
                await onboardingClient.openOnboardingWindow();
                setStatusMessage("Opened the Onboarding Setup Wizard.");
                setErrorMessage(null);
              })
            }
            className="shrink-0 rounded-lg border border-zinc-700 bg-zinc-800 px-3 py-1.5 text-xs font-medium text-zinc-100 hover:bg-zinc-700 disabled:opacity-50"
          >
            Re-run Onboarding Wizard
          </button>
        </header>

        {errorMessage ? (
          <div
            role="alert"
            className="rounded-lg border border-red-500/40 bg-red-950/50 px-3 py-2 text-xs text-red-200"
          >
            {errorMessage}
          </div>
        ) : null}

        {statusMessage ? (
          <div
            role="status"
            className="rounded-lg border border-emerald-500/40 bg-emerald-950/40 px-3 py-2 text-xs text-emerald-200"
          >
            {statusMessage}
          </div>
        ) : null}

        <section className="space-y-3">
          <div className="flex items-center justify-between">
            <h2 className="text-sm font-semibold text-zinc-200">
              Dual LLM Slots
            </h2>
            <button
              type="button"
              disabled={busy}
              onClick={() => void handleSaveSlots()}
              className="rounded-lg bg-emerald-500 px-3 py-1.5 text-xs font-medium text-zinc-950 hover:bg-emerald-400 disabled:opacity-50"
            >
              Save Model Slots
            </button>
          </div>

          <SlotEditor
            title="Fast / Router Slot"
            subtitle="Used by the Python litellm-core Router for deterministic Tool selection & Computer Use dispatch."
            slot={fastSlot}
            onChange={setFastSlot}
          />

          <SlotEditor
            title="Vision / Computer Use Slot"
            subtitle="Dedicated multimodal model slot configured for Tier 4 GUI inspection."
            slot={visionSlot}
            onChange={setVisionSlot}
          />
        </section>

        <section className="space-y-3">
          <div className="flex items-center justify-between">
            <h2 className="text-sm font-semibold text-zinc-200">
              Speech — Cloud STT & Offline / Cloud TTS
            </h2>
            <button
              type="button"
              disabled={busy}
              onClick={() => void handleSaveSpeech()}
              className="rounded-lg bg-emerald-500 px-3 py-1.5 text-xs font-medium text-zinc-950 hover:bg-emerald-400 disabled:opacity-50"
            >
              Save Speech Settings
            </button>
          </div>

          <div className="grid gap-3 sm:grid-cols-2">
            <div className="rounded-xl border border-zinc-800 bg-zinc-900/70 p-4 space-y-3">
              <div>
                <h3 className="text-sm font-semibold text-zinc-100">
                  Batch Cloud STT (Whisper)
                </h3>
                <p className="text-xs text-zinc-400">
                  Multilingual & Arabic/English code-switching transcription
                  using your Groq or OpenAI key.
                </p>
              </div>
              <label className="flex flex-col gap-1 text-xs text-zinc-300">
                <span>STT Provider</span>
                <select
                  value={sttDraft.provider}
                  onChange={(event) => {
                    const nextProvider = event.target.value as SttProviderId;
                    const meta = sttProviders.find(
                      (p) => p.id === nextProvider
                    );
                    setSttDraft({
                      provider: nextProvider,
                      model: meta?.defaultModel ?? sttDraft.model,
                    });
                  }}
                  className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
                >
                  {sttProviders.map((provider) => (
                    <option key={provider.id} value={provider.id}>
                      {provider.label}
                    </option>
                  ))}
                </select>
              </label>
              <div className="flex flex-col gap-1 text-xs text-zinc-400">
                <span>STT Model</span>
                <div className="rounded-lg border border-zinc-800 bg-zinc-950/60 px-3 py-2 text-xs text-zinc-300">
                  {sttDraft.model}
                </div>
              </div>
            </div>

            <div className="rounded-xl border border-zinc-800 bg-zinc-900/70 p-4 space-y-3">
              <div>
                <h3 className="text-sm font-semibold text-zinc-100">
                  Spoken Reply TTS
                </h3>
                <p className="text-xs text-zinc-400">
                  {selectedTtsMeta?.description ??
                    "Defaults to zero-cost offline Piper TTS."}
                </p>
              </div>
              <label className="flex flex-col gap-1 text-xs text-zinc-300">
                <span>TTS Engine</span>
                <select
                  value={ttsDraft.provider}
                  onChange={(event) => {
                    const nextProvider = event.target.value as TtsProviderId;
                    const meta = ttsProviders.find(
                      (p) => p.id === nextProvider
                    );
                    setTtsDraft({
                      provider: nextProvider,
                      voice: meta?.defaultVoice ?? "auto",
                      model: meta?.defaultModel ?? null,
                    });
                  }}
                  className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
                >
                  {ttsProviders.map((provider) => (
                    <option key={provider.id} value={provider.id}>
                      {provider.label}
                    </option>
                  ))}
                </select>
              </label>
              {ttsDraft.provider !== "piper" ? (
                <div className="grid gap-2 sm:grid-cols-2">
                  <label className="flex flex-col gap-1 text-xs text-zinc-300">
                    <span>Voice ID</span>
                    <input
                      type="text"
                      value={ttsDraft.voice}
                      onChange={(event) =>
                        setTtsDraft({ ...ttsDraft, voice: event.target.value })
                      }
                      placeholder={selectedTtsMeta?.defaultVoice ?? "alloy"}
                      className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
                    />
                  </label>
                  <label className="flex flex-col gap-1 text-xs text-zinc-300">
                    <span>Model ID</span>
                    <input
                      type="text"
                      value={ttsDraft.model ?? ""}
                      onChange={(event) =>
                        setTtsDraft({
                          ...ttsDraft,
                          model:
                            event.target.value.length > 0
                              ? event.target.value
                              : null,
                        })
                      }
                      placeholder={selectedTtsMeta?.defaultModel ?? "tts-1"}
                      className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
                    />
                  </label>
                </div>
              ) : null}
            </div>
          </div>
        </section>

        <section className="space-y-3">
          <h2 className="text-sm font-semibold text-zinc-200">
            Provider API Keys (macOS Keychain)
          </h2>

          <div className="space-y-2.5">
            {apiKeyProviders.map((provider) => {
              const configured = isProviderKeyConfigured(snapshot, provider.id);
              const draft = keyDrafts[provider.id] ?? "";
              return (
                <div
                  key={provider.id}
                  className="flex flex-col gap-2 rounded-xl border border-zinc-800 bg-zinc-900/60 p-3.5 sm:flex-row sm:items-center sm:justify-between"
                >
                  <div className="min-w-[180px]">
                    <div className="flex items-center gap-2">
                      <label
                        htmlFor={`settings-key-${provider.id}`}
                        className="text-xs font-semibold text-zinc-100"
                      >
                        {provider.label}
                      </label>
                      <span
                        className={`rounded-full px-2 py-0.5 text-[10px] font-medium ${
                          configured
                            ? "bg-emerald-500/15 text-emerald-300"
                            : "bg-zinc-800 text-zinc-400"
                        }`}
                      >
                        {configured ? "Stored in Keychain" : "Not configured"}
                      </span>
                    </div>
                  </div>

                  <div className="flex flex-1 items-center gap-2">
                    <input
                      id={`settings-key-${provider.id}`}
                      type="password"
                      autoComplete="off"
                      spellCheck={false}
                      aria-label={`${provider.label} API key`}
                      value={draft}
                      onChange={(event) =>
                        setKeyDrafts((prev) => ({
                          ...prev,
                          [provider.id]: event.target.value,
                        }))
                      }
                      placeholder={
                        configured
                          ? "Enter new key to update…"
                          : provider.keyPlaceholder
                      }
                      className="w-full rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-xs text-zinc-100 outline-none focus:border-emerald-400"
                    />
                    <button
                      type="button"
                      disabled={busy || !draft.trim()}
                      onClick={() => void handleSaveKey(provider.id)}
                      className="shrink-0 rounded-lg border border-zinc-700 bg-zinc-800 px-3 py-1.5 text-xs font-medium text-zinc-100 hover:bg-zinc-700 disabled:opacity-40"
                    >
                      {configured ? "Update" : "Save"}
                    </button>
                    {configured ? (
                      confirmRemoveProvider === provider.id ? (
                        <div className="flex shrink-0 items-center gap-1.5">
                          <button
                            type="button"
                            disabled={busy}
                            onClick={() => {
                              setConfirmRemoveProvider(null);
                              void handleRemoveKey(provider.id);
                            }}
                            className="rounded-lg border border-red-500/60 bg-red-700 px-2.5 py-1.5 text-xs font-medium text-white hover:bg-red-600 disabled:opacity-40"
                          >
                            Confirm Remove
                          </button>
                          <button
                            type="button"
                            disabled={busy}
                            onClick={() => setConfirmRemoveProvider(null)}
                            className="rounded-lg border border-zinc-700 bg-zinc-800 px-2 py-1.5 text-xs text-zinc-200 hover:bg-zinc-700 disabled:opacity-40"
                          >
                            Cancel
                          </button>
                        </div>
                      ) : (
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => setConfirmRemoveProvider(provider.id)}
                          className="shrink-0 rounded-lg border border-red-500/40 bg-red-950/40 px-2.5 py-1.5 text-xs font-medium text-red-200 hover:bg-red-900/50 disabled:opacity-40"
                        >
                          Remove
                        </button>
                      )
                    ) : null}
                  </div>
                </div>
              );
            })}
          </div>
        </section>

        <section className="space-y-3">
          <div className="flex items-center justify-between">
            <div>
              <h2 className="text-sm font-semibold text-zinc-200">
                Owner Voiceprint &amp; Verification (WeSpeaker CAM++)
              </h2>
              <p className="text-xs text-zinc-400">
                Single Owner Voiceprint per OS account enrolled from 3 spoken
                phrases. Never adapts automatically; re-enrollment is
                manual-only.
              </p>
            </div>
            <span
              className={`rounded-full px-2.5 py-0.5 text-[11px] font-medium ${
                voiceprint.status === "enrolled"
                  ? "bg-emerald-500/15 text-emerald-300"
                  : voiceprint.status === "skipped_ptt_only"
                    ? "bg-amber-500/15 text-amber-300"
                    : "bg-zinc-800 text-zinc-300"
              }`}
            >
              {voiceprint.status === "enrolled"
                ? "Enrolled (Wake Word active)"
                : voiceprint.status === "skipped_ptt_only"
                  ? "Push-to-Talk Only"
                  : "Not Enrolled"}
            </span>
          </div>

          <div className="rounded-xl border border-zinc-800 bg-zinc-900/70 p-4 space-y-3">
            <div className="grid gap-2 text-xs text-zinc-300 sm:grid-cols-3">
              <div className="rounded-lg border border-zinc-800 bg-zinc-950/60 px-3 py-2">
                <div className="text-[11px] text-zinc-400">
                  Standard Threshold
                </div>
                <div className="font-mono text-zinc-100">
                  {voiceprint.standard_threshold.toFixed(2)} (Commands &amp;
                  Follow-up)
                </div>
              </div>
              <div className="rounded-lg border border-zinc-800 bg-zinc-950/60 px-3 py-2">
                <div className="text-[11px] text-zinc-400">
                  Strict Threshold
                </div>
                <div className="font-mono text-zinc-100">
                  {voiceprint.strict_threshold.toFixed(2)} (Sensitive
                  Confirmations)
                </div>
              </div>
              <div className="rounded-lg border border-zinc-800 bg-zinc-950/60 px-3 py-2">
                <div className="text-[11px] text-zinc-400">
                  WeSpeaker CAM++ Model
                </div>
                <div className="text-zinc-100">
                  {voiceprint.model_available
                    ? "Ready (Lazy-loaded on Wake)"
                    : "Missing voxceleb_CAM++.onnx"}
                </div>
              </div>
            </div>

            {isEnrollmentActive ? (
              <div className="rounded-lg border border-emerald-500/30 bg-emerald-950/20 p-3 space-y-2">
                {(() => {
                  const inProgress =
                    voiceprint.status === "enrolled" &&
                    voiceprint.phrases_recorded >= voiceprint.phrases_required
                      ? 0
                      : voiceprint.phrases_recorded;
                  const nextIndex = Math.min(
                    inProgress,
                    ENROLLMENT_PROMPTS.length - 1
                  );
                  return (
                    <>
                      <div className="text-xs font-medium text-emerald-200">
                        Enrollment Phrase {inProgress + 1} of{" "}
                        {voiceprint.phrases_required}
                      </div>
                      <p className="text-xs text-zinc-200">
                        Speak clearly when clicking Record:{" "}
                        <span className="font-medium text-emerald-300">
                          {ENROLLMENT_PROMPTS[nextIndex]}
                        </span>
                      </p>
                    </>
                  );
                })()}
              </div>
            ) : null}

            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                disabled={busy || !voiceprint.model_available}
                onClick={() => void handleRecordPhrase()}
                className="rounded-lg bg-emerald-500 px-3 py-1.5 text-xs font-medium text-zinc-950 hover:bg-emerald-400 disabled:opacity-50"
              >
                {voiceprint.phrases_recorded > 0 &&
                voiceprint.phrases_recorded < voiceprint.phrases_required
                  ? `Record Phrase ${voiceprint.phrases_recorded + 1} of ${voiceprint.phrases_required}`
                  : voiceprint.status === "enrolled"
                    ? "Manual Re-enroll (Phrase 1 of 3)"
                    : "Enroll Voiceprint (Phrase 1 of 3)"}
              </button>

              {isEnrollmentActive ? (
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void handleCancelEnrollment()}
                  className="rounded-lg border border-zinc-700 bg-zinc-800 px-3 py-1.5 text-xs font-medium text-zinc-200 hover:bg-zinc-700 disabled:opacity-50"
                >
                  Cancel Recording
                </button>
              ) : null}

              {voiceprint.status !== "skipped_ptt_only" ? (
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void handleSkipVoiceprint()}
                  className="rounded-lg border border-zinc-700 bg-zinc-800 px-3 py-1.5 text-xs font-medium text-zinc-200 hover:bg-zinc-700 disabled:opacity-50"
                >
                  Skip (Push-to-Talk Only)
                </button>
              ) : null}

              {voiceprint.status === "enrolled" ? (
                confirmResetVoiceprint ? (
                  <div className="flex items-center gap-1.5">
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() => {
                        setConfirmResetVoiceprint(false);
                        void handleClearVoiceprint();
                      }}
                      className="rounded-lg border border-red-500/60 bg-red-700 px-3 py-1.5 text-xs font-medium text-white hover:bg-red-600 disabled:opacity-50"
                    >
                      Confirm Reset
                    </button>
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() => setConfirmResetVoiceprint(false)}
                      className="rounded-lg border border-zinc-700 bg-zinc-800 px-2.5 py-1.5 text-xs text-zinc-200 hover:bg-zinc-700 disabled:opacity-50"
                    >
                      Cancel
                    </button>
                  </div>
                ) : (
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => setConfirmResetVoiceprint(true)}
                    className="rounded-lg border border-red-500/40 bg-red-950/40 px-3 py-1.5 text-xs font-medium text-red-200 hover:bg-red-900/50 disabled:opacity-50"
                  >
                    Reset Voiceprint
                  </button>
                )
              ) : null}
            </div>
          </div>
        </section>

        <section className="space-y-3">
          <div>
            <h2 className="text-sm font-semibold text-zinc-200">
              Confirmation Gate, Touch ID &amp; Category Locks
            </h2>
            <p className="text-xs text-zinc-400">
              All Category Locks are disabled by default. Enabling a lock
              deterministically blocks that group of Sensitive Tools in Rust.
            </p>
          </div>

          <div className="rounded-xl border border-zinc-800 bg-zinc-900/70 p-4 space-y-3">
            <label className="flex items-start justify-between gap-3 rounded-lg border border-zinc-800 bg-zinc-950/60 px-3 py-2.5 text-xs">
              <div>
                <div className="font-medium text-zinc-100">
                  Require Touch ID at Confirmation Gate (with automatic macOS
                  password / Apple Watch fallback)
                </div>
                <div className="text-[11px] text-zinc-400">
                  Invokes macOS LocalAuthentication (deviceOwnerAuthentication)
                  as an extra presence check after confirming Sensitive Tool
                  uses.
                </div>
              </div>
              <input
                type="checkbox"
                disabled={busy}
                checked={safetySettings.touch_id_enabled}
                onChange={(event) => {
                  saveSafetySettings(
                    {
                      ...safetySettings,
                      touch_id_enabled: event.target.checked,
                    },
                    "Updated Touch ID Confirmation setting."
                  );
                }}
                className="mt-1 h-4 w-4 accent-emerald-500"
              />
            </label>

            <div className="grid gap-2 sm:grid-cols-2">
              {categoryLockDefs.map((lockDef) => {
                const locked =
                  safetySettings.category_locks[lockDef.id as CategoryLockId];
                return (
                  <label
                    key={lockDef.id}
                    className="flex items-start justify-between gap-3 rounded-lg border border-zinc-800 bg-zinc-950/60 px-3 py-2 text-xs"
                  >
                    <div>
                      <div className="font-medium text-zinc-100">
                        {lockDef.label}
                      </div>
                      <div className="text-[11px] text-zinc-400">
                        {lockDef.description}
                      </div>
                    </div>
                    <input
                      type="checkbox"
                      disabled={busy}
                      checked={locked}
                      onChange={(event) => {
                        saveSafetySettings(
                          {
                            ...safetySettings,
                            category_locks: {
                              ...safetySettings.category_locks,
                              [lockDef.id]: event.target.checked,
                            },
                          },
                          `Updated ${lockDef.label} Category Lock.`
                        );
                      }}
                      className="mt-1 h-4 w-4 accent-amber-500"
                    />
                  </label>
                );
              })}
            </div>

            <div className="space-y-3 rounded-lg border border-zinc-800 bg-zinc-950/60 p-3 text-xs">
              <div className="font-medium text-zinc-100">
                Custom Sensitive Keywords, Voiceprint Strictness &amp; Kill
                Switch
              </div>

              <label className="flex flex-col gap-1 text-zinc-300">
                <span>
                  Custom Sensitive Keywords (comma or newline separated — always
                  gated at Confirmation Gate)
                </span>
                <textarea
                  rows={2}
                  dir="auto"
                  spellCheck={false}
                  disabled={busy}
                  value={keywordsDraft}
                  onChange={(event) => setKeywordsDraft(event.target.value)}
                  placeholder="wire transfer, production deploy, terminate"
                  className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
                />
              </label>

              <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
                <label className="flex flex-col gap-1 text-zinc-300">
                  <span>
                    Standard Threshold ({standardThresholdDraft.toFixed(2)})
                  </span>
                  <input
                    type="number"
                    min={0.4}
                    max={0.95}
                    step={0.05}
                    disabled={busy}
                    value={standardThresholdDraft}
                    onChange={(event) =>
                      setStandardThresholdDraft(Number(event.target.value))
                    }
                    className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
                  />
                </label>

                <label className="flex flex-col gap-1 text-zinc-300">
                  <span>
                    Strict Threshold ({strictThresholdDraft.toFixed(2)})
                  </span>
                  <input
                    type="number"
                    min={0.4}
                    max={0.95}
                    step={0.05}
                    disabled={busy}
                    value={strictThresholdDraft}
                    onChange={(event) =>
                      setStrictThresholdDraft(Number(event.target.value))
                    }
                    className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
                  />
                </label>

                <label className="flex flex-col gap-1 text-zinc-300">
                  <span>Kill Switch Hotkey</span>
                  <input
                    type="text"
                    autoComplete="off"
                    spellCheck={false}
                    disabled={busy}
                    value={killSwitchHotkeyDraft}
                    onChange={(event) =>
                      setKillSwitchHotkeyDraft(event.target.value)
                    }
                    placeholder="Cmd+Shift+Escape"
                    className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
                  />
                </label>

                <label className="flex flex-col gap-1 text-zinc-300">
                  <span>Computer Use Step Limit</span>
                  <input
                    type="number"
                    min={5}
                    max={100}
                    step={1}
                    disabled={busy}
                    value={stepLimitDraft}
                    onChange={(event) =>
                      setStepLimitDraft(Number(event.target.value))
                    }
                    className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
                  />
                </label>
              </div>

              <div className="flex items-center justify-between gap-2">
                <span className="text-[11px] text-zinc-400">
                  Thresholds must satisfy 0.40 &le; Standard &le; Strict &le;
                  0.95.
                </span>
                <button
                  type="button"
                  disabled={busy}
                  onClick={handleSaveSafetyCustomization}
                  className="rounded-lg bg-emerald-500 px-3 py-1.5 text-xs font-medium text-zinc-950 hover:bg-emerald-400 disabled:opacity-50"
                >
                  Save Safety Rules
                </button>
              </div>
            </div>
          </div>
        </section>

        <section className="space-y-4">
          <h2 className="text-sm font-semibold text-zinc-200">
            System Health &amp; ULTRON Shortcuts Pack
          </h2>
          <TccDiagnosticsPanel
            tcc={tcc}
            busy={busy}
            onRefresh={() =>
              void runBusyAction(async () => {
                setTcc(await onboardingClient.getTccDiagnostics());
                setStatusMessage("Refreshed macOS 15 TCC diagnostics.");
                setErrorMessage(null);
              })
            }
            onRequest={(pane: TccSettingsPane) =>
              void runBusyAction(async () => {
                setTcc(await onboardingClient.requestTccPermission(pane));
                setStatusMessage("Requested macOS permission.");
                setErrorMessage(null);
              })
            }
            onOpenPane={(pane: TccSettingsPane) =>
              void runBusyAction(async () => {
                await onboardingClient.openTccSettingsPane(pane);
                setStatusMessage("Opened System Settings pane.");
                setErrorMessage(null);
              })
            }
          />
          <ShortcutsPackPanel
            shortcuts={shortcuts}
            busy={busy}
            onRefresh={() =>
              void runBusyAction(async () => {
                setShortcuts(await onboardingClient.getShortcutsPackStatus());
                setStatusMessage("Refreshed ULTRON Shortcuts Pack status.");
                setErrorMessage(null);
              })
            }
            onInstallMissing={() =>
              void runBusyAction(async () => {
                const res = await onboardingClient.installShortcutsPack({
                  includeInstalled: false,
                });
                setShortcuts(res.status);
                setStatusMessage(
                  res.opened_names.length > 0
                    ? `Opened ${res.opened_names.length} bundled shortcut(s) in Shortcuts.`
                    : "All bundled shortcuts are already installed."
                );
                setErrorMessage(null);
              })
            }
            onReinstallOne={(name) =>
              void runBusyAction(async () => {
                const res = await onboardingClient.installShortcutsPack({
                  names: [name],
                  includeInstalled: true,
                });
                setShortcuts(res.status);
                setStatusMessage(`Opened '${name}' in Shortcuts.`);
                setErrorMessage(null);
              })
            }
          />
        </section>

        <div ref={updatesRef}>
          <UpdatesSection
            status={updatesPrivacy.update}
            busy={busy}
            onCheck={() =>
              void runBusyAction(async () => {
                const { state, feedback } =
                  await updatesController.checkForUpdates();
                setUpdatesPrivacy(state);
                setStatusMessage(feedback.statusMessage);
                setErrorMessage(feedback.errorMessage);
              })
            }
            onApproveInstall={(version) =>
              void runBusyAction(async () => {
                const { state, feedback } =
                  await updatesController.approveAndInstall(version);
                setUpdatesPrivacy(state);
                setStatusMessage(feedback.statusMessage);
                setErrorMessage(feedback.errorMessage);
              })
            }
            onDismiss={() =>
              void runBusyAction(async () => {
                const { state, feedback } =
                  await updatesController.dismissUpdate();
                setUpdatesPrivacy(state);
                setStatusMessage(feedback.statusMessage);
                setErrorMessage(feedback.errorMessage);
              })
            }
          />
        </div>

        <PrivacyTelemetrySection
          privacy={updatesPrivacy.privacy}
          previewReport={updatesPrivacy.previewReport}
          busy={busy}
          onToggleCrashReporting={(enabled) =>
            void runBusyAction(async () => {
              const { state, feedback } =
                await updatesController.setCrashReporting(enabled);
              setUpdatesPrivacy(state);
              setStatusMessage(feedback.statusMessage);
              setErrorMessage(feedback.errorMessage);
            })
          }
          onPreviewReport={() =>
            void runBusyAction(async () => {
              const { state, feedback } =
                await updatesController.previewCrashReport();
              setUpdatesPrivacy(state);
              setStatusMessage(feedback.statusMessage);
              setErrorMessage(feedback.errorMessage);
            })
          }
        />

        <div id="audit-log" ref={auditLogRef}>
          <AuditLogSection
            client={client}
            busy={busy}
            onBusyAction={runBusyAction}
            onFeedback={(nextStatus, nextError) => {
              setStatusMessage(nextStatus);
              setErrorMessage(nextError);
            }}
          />
        </div>
      </div>
    </main>
  );
}
