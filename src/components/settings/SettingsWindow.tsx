import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

import {
  createDefaultSettingsSnapshot,
  getApiKeyProviders,
  getSupportedProviders,
  getSupportedSttProviders,
  getSupportedTtsProviders,
  isProviderKeyConfigured,
  validateDualSlots,
  validateSpeechConfig,
  type ApiKeyProviderId,
  type ByokSettingsSnapshot,
  type LlmSlotConfig,
  type ProviderId,
  type SttConfig,
  type SttProviderId,
  type TtsConfig,
  type TtsProviderId,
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
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let active = true;
    void (async () => {
      try {
        const loaded = await client.getSettings();
        if (!active) {
          return;
        }
        setSnapshot(loaded);
        setFastSlot(loaded.fast_router);
        setVisionSlot(loaded.vision_computer_use);
        setSttDraft(loaded.stt);
        setTtsDraft(loaded.tts);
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

  const runMutation = async (
    action: () => Promise<ByokSettingsSnapshot>,
    feedback: string,
    options: {
      syncSlotDrafts?: boolean;
      syncSpeechDrafts?: boolean;
      clearKeyProvider?: ApiKeyProviderId;
    } = {}
  ) => {
    setBusy(true);
    try {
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
    } catch (err) {
      setStatusMessage(null);
      setErrorMessage(
        err instanceof Error ? err.message : "Settings update failed."
      );
    } finally {
      setBusy(false);
    }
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

  const selectedTtsMeta = ttsProviders.find((p) => p.id === ttsDraft.provider);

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
              <label className="flex flex-col gap-1 text-xs text-zinc-300">
                <span>STT Model</span>
                <input
                  type="text"
                  value={sttDraft.model}
                  onChange={(event) =>
                    setSttDraft({ ...sttDraft, model: event.target.value })
                  }
                  placeholder="whisper-large-v3-turbo"
                  className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
                />
              </label>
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
      </div>
    </main>
  );
}
