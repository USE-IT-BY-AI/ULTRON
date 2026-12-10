import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

import {
  createDefaultMemorySettingsSnapshot,
  createDefaultSafetySettingsSnapshot,
  createDefaultSettingsSnapshot,
  createDefaultVoiceprintSnapshot,
  createEmptyAuditLogPage,
  getApiKeyProviders,
  getCategoryLockMetadata,
  getSupportedProviders,
  getSupportedSttProviders,
  getSupportedTtsProviders,
  isProviderKeyConfigured,
  normalizeAuditLogQuery,
  validateAuditPurge,
  validateDualSlots,
  validateMemorySettingsConfig,
  validateSpeechConfig,
  type ApiKeyProviderId,
  type AuditLogPage,
  type ByokSettingsSnapshot,
  type CategoryLockId,
  type LlmSlotConfig,
  type MemorySettingsSnapshot,
  type ProviderId,
  type SafetySettingsSnapshot,
  type SttConfig,
  type SttProviderId,
  type TtsConfig,
  type TtsProviderId,
  type VoiceprintSnapshot,
} from "../../packages/settings/index.ts";
import { createSettingsClient } from "../../packages/settings/bridge.ts";

interface SlotEditorProps {
  title: string;
  subtitle: string;
  slot: LlmSlotConfig;
  onChange: (next: LlmSlotConfig) => void;
}

function SlotEditor({ title, subtitle, slot, onChange }: SlotEditorProps) {
  const providers = getSupportedProviders();
  const currentMeta = providers.find((p) => p.id === slot.provider);

  return (
    <div className="rounded-xl border border-zinc-800 bg-zinc-900/70 p-4">
      <div className="mb-3">
        <h3 className="text-sm font-semibold text-zinc-100">{title}</h3>
        <p className="text-xs text-zinc-400">{subtitle}</p>
      </div>

      <div className="grid gap-3 sm:grid-cols-2">
        <label className="flex flex-col gap-1 text-xs text-zinc-300">
          <span>Provider</span>
          <select
            value={slot.provider}
            onChange={(event) => {
              const nextProvider = event.target.value as ProviderId;
              const nextMeta = providers.find((p) => p.id === nextProvider);
              onChange({
                provider: nextProvider,
                model: nextMeta?.defaultModel ?? slot.model,
                base_url:
                  nextProvider === "custom" ? (slot.base_url ?? "") : null,
              });
            }}
            className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
          >
            {providers.map((provider) => (
              <option key={provider.id} value={provider.id}>
                {provider.label}
              </option>
            ))}
          </select>
        </label>

        <label className="flex flex-col gap-1 text-xs text-zinc-300">
          <span>Model ID</span>
          <input
            type="text"
            value={slot.model}
            onChange={(event) =>
              onChange({ ...slot, model: event.target.value })
            }
            placeholder={currentMeta?.defaultModel ?? "model-id"}
            className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
          />
        </label>
      </div>

      {slot.provider === "custom" ? (
        <label className="mt-3 flex flex-col gap-1 text-xs text-zinc-300">
          <span>Base URL (OpenAI-compatible endpoint)</span>
          <input
            type="url"
            value={slot.base_url ?? ""}
            onChange={(event) =>
              onChange({
                ...slot,
                base_url:
                  event.target.value.length > 0 ? event.target.value : null,
              })
            }
            placeholder="https://api.example.com/v1"
            className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
          />
        </label>
      ) : null}
    </div>
  );
}

export function SettingsWindow() {
  const client = useMemo(
    () => createSettingsClient((command, args) => invoke(command, args)),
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
  const [memorySettings, setMemorySettings] = useState<MemorySettingsSnapshot>(
    createDefaultMemorySettingsSnapshot
  );
  const [auditPage, setAuditPage] = useState<AuditLogPage>(
    createEmptyAuditLogPage
  );
  const [auditSearch, setAuditSearch] = useState("");
  const [auditOutcome, setAuditOutcome] = useState("");
  const [auditVoiceprintFilter, setAuditVoiceprintFilter] = useState("");
  const [auditStartDate, setAuditStartDate] = useState("");
  const [auditEndDate, setAuditEndDate] = useState("");
  const [enrolling, setEnrolling] = useState(false);
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let active = true;
    void (async () => {
      try {
        const [loaded, loadedVp, loadedSafety, loadedMemory, loadedAudit] =
          await Promise.all([
            client.getSettings(),
            client
              .getVoiceprintStatus()
              .catch(() => createDefaultVoiceprintSnapshot()),
            client
              .getSafetySettings()
              .catch(() => createDefaultSafetySettingsSnapshot()),
            client
              .getMemorySettings()
              .catch(() => createDefaultMemorySettingsSnapshot()),
            client
              .queryAuditLogs({ limit: 100 })
              .catch(() => createEmptyAuditLogPage()),
          ]);
        if (!active) {
          return;
        }
        setSnapshot(loaded);
        setFastSlot(loaded.fast_router);
        setVisionSlot(loaded.vision_computer_use);
        setSttDraft(loaded.stt);
        setTtsDraft(loaded.tts);
        setVoiceprint(loadedVp);
        setSafetySettings(loadedSafety);
        setMemorySettings(loadedMemory);
        setAuditPage(loadedAudit);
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

  const saveSafetySettings = (
    nextSafety: SafetySettingsSnapshot,
    feedback: string
  ) =>
    void runBusyAction(async () => {
      const saved = await client.updateSafetySettings(nextSafety);
      setSafetySettings(saved);
      setStatusMessage(feedback);
      setErrorMessage(null);
    });

  const refreshAuditLogs = async () => {
    const query = normalizeAuditLogQuery({
      search: auditSearch,
      outcome: auditOutcome,
      voiceprint_status: auditVoiceprintFilter,
      start_at: auditStartDate,
      end_at: auditEndDate,
      limit: 100,
    });
    const page = await client.queryAuditLogs(query);
    setAuditPage(page);
  };

  const handleSaveMemorySettings = () => {
    const check = validateMemorySettingsConfig(memorySettings);
    if (!check.valid) {
      setStatusMessage(null);
      setErrorMessage(check.error ?? "Invalid session memory settings.");
      return;
    }
    void runBusyAction(async () => {
      const saved = await client.updateMemorySettings(memorySettings);
      setMemorySettings(saved);
      setErrorMessage(null);
      setStatusMessage(
        `Saved Session Memory idle timeout (${saved.session_timeout_seconds}s).`
      );
    });
  };

  const handleSearchAuditLogs = () =>
    void runBusyAction(async () => {
      await refreshAuditLogs();
      setErrorMessage(null);
    });

  const handlePurgeAuditLogs = (scope: "all" | "date_range") => {
    const req =
      scope === "all"
        ? { scope: "all" as const }
        : {
            scope: "date_range" as const,
            start_at: auditStartDate,
            end_at: auditEndDate,
          };
    const check = validateAuditPurge(req);
    if (!check.valid) {
      setStatusMessage(null);
      setErrorMessage(check.error ?? "Invalid audit purge request.");
      return;
    }
    void runBusyAction(async () => {
      const res = await client.purgeAuditLogs(req);
      await refreshAuditLogs();
      setErrorMessage(null);
      setStatusMessage(
        `Purged ${res.deleted} Audit Log ${res.deleted === 1 ? "entry" : "entries"} (${res.scope === "all" ? "complete purge" : "date range"}).`
      );
    });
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
        <header className="border-b border-zinc-800 pb-4">
          <h1 className="text-lg font-semibold">
            ULTRON Settings — BYOK LLM Routing
          </h1>
          <p className="mt-1 text-xs text-zinc-400">
            API keys are stored exclusively in the macOS Keychain and synced in
            memory to the Python Sidecar only when active. They are never
            written to JSON or SQLite.
          </p>
        </header>

        {errorMessage ? (
          <div className="rounded-lg border border-red-500/40 bg-red-950/50 px-3 py-2 text-xs text-red-200">
            {errorMessage}
          </div>
        ) : null}

        {statusMessage ? (
          <div className="rounded-lg border border-emerald-500/40 bg-emerald-950/40 px-3 py-2 text-xs text-emerald-200">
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
                      <span className="text-xs font-semibold text-zinc-100">
                        {provider.label}
                      </span>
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
                      type="password"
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
                      <button
                        type="button"
                        disabled={busy}
                        onClick={() => void handleRemoveKey(provider.id)}
                        className="shrink-0 rounded-lg border border-red-500/40 bg-red-950/40 px-2.5 py-1.5 text-xs font-medium text-red-200 hover:bg-red-900/50 disabled:opacity-40"
                      >
                        Remove
                      </button>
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
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void handleClearVoiceprint()}
                  className="rounded-lg border border-red-500/40 bg-red-950/40 px-3 py-1.5 text-xs font-medium text-red-200 hover:bg-red-900/50 disabled:opacity-50"
                >
                  Reset Voiceprint
                </button>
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
              deterministically blocks that group of Sensitive actions in Rust.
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
                  as an extra presence check after confirming Sensitive actions.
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
          </div>
        </section>

        <section className="space-y-3">
          <div>
            <h2 className="text-sm font-semibold text-zinc-200">
              Session Memory &amp; Idle Timeout
            </h2>
            <p className="text-xs text-zinc-400">
              Retains short-term conversational context in SQLite so follow-up
              Commands resolve references, then clears automatically after
              inactivity (default 300s / 5 minutes).
            </p>
          </div>

          <div className="rounded-xl border border-zinc-800 bg-zinc-900/70 p-4 flex flex-wrap items-end gap-3">
            <label className="flex flex-col gap-1 text-xs text-zinc-300">
              <span>Idle Timeout (seconds)</span>
              <input
                type="number"
                min={0}
                max={86400}
                value={memorySettings.session_timeout_seconds}
                onChange={(event) => {
                  const parsed = Number.parseInt(event.target.value || "0", 10);
                  setMemorySettings({
                    session_timeout_seconds: Number.isNaN(parsed) ? 0 : parsed,
                  });
                }}
                className="w-36 rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
              />
            </label>

            <button
              type="button"
              disabled={busy}
              onClick={handleSaveMemorySettings}
              className="rounded-lg bg-emerald-500 px-3 py-2 text-xs font-medium text-zinc-950 hover:bg-emerald-400 disabled:opacity-50"
            >
              Save Timeout
            </button>
          </div>
        </section>

        <section className="space-y-3">
          <div>
            <h2 className="text-sm font-semibold text-zinc-200">
              Owner-Purgeable Audit Log (Text Only)
            </h2>
            <p className="text-xs text-zinc-400">
              Append-only for ULTRON. Records Commands, Voiceprint verification
              status, Tier/Tool/action, and outcomes strictly as text (no raw
              audio, screenshots, passwords, or API keys).
            </p>
          </div>

          <div className="rounded-xl border border-zinc-800 bg-zinc-900/70 p-4 space-y-3">
            <div className="grid gap-2 sm:grid-cols-5">
              <input
                type="text"
                placeholder="Search text or tool..."
                value={auditSearch}
                onChange={(event) => setAuditSearch(event.target.value)}
                className="sm:col-span-2 rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
              />
              <select
                value={auditOutcome}
                onChange={(event) => setAuditOutcome(event.target.value)}
                className="rounded-lg border border-zinc-700 bg-zinc-950 px-2.5 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
              >
                <option value="">All Outcomes</option>
                <option value="success">success</option>
                <option value="clarifying_question">clarifying_question</option>
                <option value="rejected">rejected</option>
                <option value="timed_out">timed_out</option>
                <option value="category_locked">category_locked</option>
                <option value="aborted">aborted</option>
                <option value="error">error</option>
              </select>
              <select
                value={auditVoiceprintFilter}
                onChange={(event) =>
                  setAuditVoiceprintFilter(event.target.value)
                }
                className="rounded-lg border border-zinc-700 bg-zinc-950 px-2.5 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
              >
                <option value="">All Voiceprints</option>
                <option value="verified_standard">verified_standard</option>
                <option value="verified_strict">verified_strict</option>
                <option value="ptt_bypass">ptt_bypass</option>
                <option value="text_ipc">text_ipc</option>
              </select>
              <button
                type="button"
                disabled={busy}
                onClick={handleSearchAuditLogs}
                className="rounded-lg bg-zinc-800 border border-zinc-700 px-3 py-2 text-xs font-medium text-zinc-100 hover:bg-zinc-700 disabled:opacity-50"
              >
                Search / Refresh
              </button>
            </div>

            <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
              <div className="flex flex-wrap items-center gap-2">
                <label className="flex items-center gap-1.5 text-zinc-400">
                  <span>From</span>
                  <input
                    type="date"
                    value={auditStartDate}
                    onChange={(event) => setAuditStartDate(event.target.value)}
                    className="rounded border border-zinc-700 bg-zinc-950 px-2 py-1 text-xs text-zinc-100"
                  />
                </label>
                <label className="flex items-center gap-1.5 text-zinc-400">
                  <span>To</span>
                  <input
                    type="date"
                    value={auditEndDate}
                    onChange={(event) => setAuditEndDate(event.target.value)}
                    className="rounded border border-zinc-700 bg-zinc-950 px-2 py-1 text-xs text-zinc-100"
                  />
                </label>
                <button
                  type="button"
                  disabled={busy || (!auditStartDate && !auditEndDate)}
                  onClick={() => handlePurgeAuditLogs("date_range")}
                  className="rounded-lg border border-amber-500/40 bg-amber-950/30 px-2.5 py-1 text-xs font-medium text-amber-200 hover:bg-amber-900/40 disabled:opacity-50"
                >
                  Purge Range
                </button>
              </div>

              <button
                type="button"
                disabled={busy || auditPage.total_count === 0}
                onClick={() => handlePurgeAuditLogs("all")}
                className="rounded-lg border border-red-500/40 bg-red-950/40 px-2.5 py-1 text-xs font-medium text-red-200 hover:bg-red-900/50 disabled:opacity-50"
              >
                Purge All ({auditPage.total_count})
              </button>
            </div>

            <div className="max-h-64 overflow-y-auto rounded-lg border border-zinc-800 bg-zinc-950/70 divide-y divide-zinc-800/80 text-xs">
              {auditPage.entries.length === 0 ? (
                <div className="px-3 py-4 text-center text-zinc-500">
                  No matching Audit Log entries.
                </div>
              ) : (
                auditPage.entries.map((entry) => (
                  <div key={entry.id} className="px-3 py-2 space-y-1">
                    <div className="flex flex-wrap items-center justify-between gap-2 text-[11px] text-zinc-400">
                      <span>{entry.created_at}</span>
                      <span>
                        {entry.voiceprint_status}
                        {entry.tool_name
                          ? ` · T${entry.tool_tier ?? "?"} ${entry.tool_name}`
                          : ` · ${entry.action}`}{" "}
                        · {entry.outcome}
                      </span>
                    </div>
                    <div className="font-medium text-zinc-100">
                      {entry.command_text}
                    </div>
                    {entry.reply_text ? (
                      <div className="text-[11px] text-zinc-400">
                        {entry.reply_text}
                      </div>
                    ) : null}
                  </div>
                ))
              )}
            </div>
          </div>
        </section>
      </div>
    </main>
  );
}
