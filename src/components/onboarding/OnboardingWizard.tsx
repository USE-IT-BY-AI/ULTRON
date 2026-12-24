import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

import {
  ONBOARDING_STEPS,
  canCompleteOnboarding,
  type CredentialSlotId,
  type CredentialValidationStatus,
} from "../../packages/onboarding/index.ts";
import { createOnboardingClient } from "../../packages/onboarding/bridge.ts";
import {
  createOnboardingController,
  type OnboardingWizardState,
} from "../../packages/onboarding/controller.ts";
import {
  createDefaultSettingsSnapshot,
  getApiKeyProviders,
  getSupportedSttProviders,
  isProviderKeyConfigured,
  validateDualSlots,
  validateSpeechConfig,
  type ApiKeyProviderId,
  type ByokSettingsSnapshot,
  type LlmSlotConfig,
  type SttConfig,
  type SttProviderId,
} from "../../packages/settings/index.ts";
import { createSettingsClient } from "../../packages/settings/bridge.ts";
import { SlotEditor } from "../settings/ByokEditors.tsx";
import {
  ShortcutsPackPanel,
  TccDiagnosticsPanel,
} from "../settings/DiagnosticsSections.tsx";

const SLOT_LABELS: Readonly<Record<CredentialSlotId, string>> = {
  fast_router: "Fast / Router Slot",
  vision_computer_use: "Vision / Computer Use Slot",
  stt: "Batch Cloud STT (Whisper)",
};

function credentialBadgeClass(status: CredentialValidationStatus): string {
  if (status === "valid") {
    return "bg-emerald-500/15 text-emerald-300";
  }
  if (status === "rate_limited") {
    return "bg-amber-500/15 text-amber-200";
  }
  return "bg-red-500/15 text-red-200";
}

const ENROLLMENT_PROMPTS = [
  '"ULTRON, what is on my calendar today?"',
  '"ULTRON, open Safari and check my messages."',
  '"ULTRON, verify and lock my Owner voiceprint."',
] as const;

export function OnboardingWizard() {
  const onboardingClient = useMemo(
    () => createOnboardingClient((command, args) => invoke(command, args)),
    []
  );
  const settingsClient = useMemo(
    () => createSettingsClient((command, args) => invoke(command, args)),
    []
  );
  const controller = useMemo(
    () => createOnboardingController(onboardingClient, settingsClient),
    [onboardingClient, settingsClient]
  );

  const apiKeyProviders = getApiKeyProviders();
  const sttProviders = getSupportedSttProviders();

  const [view, setView] = useState<OnboardingWizardState>(() =>
    controller.getState()
  );
  const [snapshot, setSnapshot] = useState<ByokSettingsSnapshot>(
    createDefaultSettingsSnapshot
  );
  const [fastSlot, setFastSlot] = useState<LlmSlotConfig>(snapshot.fast_router);
  const [visionSlot, setVisionSlot] = useState<LlmSlotConfig>(
    snapshot.vision_computer_use
  );
  const [sttDraft, setSttDraft] = useState<SttConfig>(snapshot.stt);
  const [keyDrafts, setKeyDrafts] = useState<
    Partial<Record<ApiKeyProviderId, string>>
  >({});
  const [byokBusy, setByokBusy] = useState(false);
  const [byokFeedback, setByokFeedback] = useState<string | null>(null);
  const [byokError, setByokError] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    const unsubscribe = controller.subscribe((next) => {
      if (active) {
        setView(next);
      }
    });
    void controller.hydrate();
    void settingsClient
      .getSettings()
      .then((loaded) => {
        if (!active) {
          return;
        }
        setSnapshot(loaded);
        setFastSlot(loaded.fast_router);
        setVisionSlot(loaded.vision_computer_use);
        setSttDraft(loaded.stt);
      })
      .catch((err) => {
        if (active) {
          setLoadError(
            err instanceof Error ? err.message : "Failed to load BYOK settings."
          );
        }
      });
    return () => {
      active = false;
      unsubscribe();
    };
  }, [controller, settingsClient]);

  useEffect(() => {
    const onFocus = () => {
      if (view.currentStep === "shortcuts") {
        void controller.refreshShortcuts();
      } else if (view.currentStep === "permissions") {
        void controller.refreshTcc();
      }
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [controller, view.currentStep]);

  const busy = view.busy || byokBusy;
  const activeIndex = ONBOARDING_STEPS.findIndex(
    (s) => s.id === view.currentStep
  );
  const isFirst = activeIndex <= 0;
  const isLast = activeIndex >= ONBOARDING_STEPS.length - 1;

  const saveByokDrafts = async (manageBusy = true): Promise<boolean> => {
    const slotCheck = validateDualSlots(fastSlot, visionSlot);
    if (!slotCheck.valid) {
      setByokError(slotCheck.error ?? "Invalid LLM slot configuration.");
      return false;
    }
    const speechCheck = validateSpeechConfig(sttDraft, snapshot.tts);
    if (!speechCheck.valid) {
      setByokError(speechCheck.error ?? "Invalid STT configuration.");
      return false;
    }
    if (manageBusy) {
      setByokBusy(true);
    }
    setByokError(null);
    try {
      const updatedSlots = await settingsClient.updateSlots(
        fastSlot,
        visionSlot
      );
      const updatedSpeech = await settingsClient.updateSpeech(
        sttDraft,
        updatedSlots.tts
      );
      setSnapshot(updatedSpeech);
      setFastSlot(updatedSpeech.fast_router);
      setVisionSlot(updatedSpeech.vision_computer_use);
      setSttDraft(updatedSpeech.stt);
      setByokFeedback("Saved BYOK model and STT configuration.");
      return true;
    } catch (err) {
      setByokError(err instanceof Error ? err.message : String(err));
      return false;
    } finally {
      if (manageBusy) {
        setByokBusy(false);
      }
    }
  };

  const handleSaveKey = async (provider: ApiKeyProviderId) => {
    const draft = keyDrafts[provider] ?? "";
    controller.invalidateCredentialCheck();
    setByokBusy(true);
    setByokError(null);
    try {
      const next = await settingsClient.setProviderApiKey(provider, draft);
      setSnapshot(next);
      setKeyDrafts((prev) => ({ ...prev, [provider]: "" }));
      setByokFeedback(`Stored ${provider} API key securely in macOS Keychain.`);
    } catch (err) {
      setByokError(err instanceof Error ? err.message : String(err));
    } finally {
      setByokBusy(false);
    }
  };

  const handleValidateKeys = async () => {
    controller.invalidateCredentialCheck();
    setByokBusy(true);
    setByokError(null);
    let currentSnapshot = snapshot;
    try {
      for (const [provider, rawDraft] of Object.entries(keyDrafts) as Array<
        [ApiKeyProviderId, string | undefined]
      >) {
        const trimmed = rawDraft?.trim() ?? "";
        if (!trimmed) continue;
        currentSnapshot = await settingsClient.setProviderApiKey(
          provider,
          trimmed
        );
        setKeyDrafts((prev) => ({ ...prev, [provider]: "" }));
      }
      setSnapshot(currentSnapshot);
      const saved = await saveByokDrafts(false);
      if (!saved) {
        return;
      }
      await controller.validateCredentials();
    } catch (err) {
      setByokError(err instanceof Error ? err.message : String(err));
    } finally {
      setByokBusy(false);
    }
  };

  const nextPhraseIndex = Math.min(
    view.voiceprint.phrases_recorded,
    ENROLLMENT_PROMPTS.length - 1
  );

  return (
    <main className="min-h-screen bg-zinc-950 p-6 text-zinc-100">
      <div className="mx-auto max-w-4xl space-y-5">
        <header className="border-b border-zinc-800 pb-4 space-y-3">
          <div>
            <h1 className="text-lg font-semibold">
              Welcome to ULTRON — macOS 15 Setup Wizard
            </h1>
            <p className="mt-1 text-xs text-zinc-400">
              Complete these 5 checks to configure permissions, Screen Privacy,
              the ULTRON Shortcuts Pack, your Owner Voiceprint, and BYOK API
              keys.
            </p>
          </div>

          <nav
            aria-label="Onboarding steps"
            className="grid gap-2 sm:grid-cols-5"
          >
            {ONBOARDING_STEPS.map((step, idx) => {
              const active = step.id === view.currentStep;
              return (
                <button
                  key={step.id}
                  type="button"
                  onClick={() => controller.goToStep(step.id)}
                  className={`rounded-lg border px-2.5 py-2 text-left transition ${
                    active
                      ? "border-emerald-500/60 bg-emerald-950/30 text-emerald-100"
                      : "border-zinc-800 bg-zinc-900/50 text-zinc-400 hover:border-zinc-700 hover:text-zinc-200"
                  }`}
                >
                  <div className="text-[10px] font-mono opacity-80">
                    Step {idx + 1}
                  </div>
                  <div className="text-[11px] font-semibold leading-tight">
                    {step.title}
                  </div>
                </button>
              );
            })}
          </nav>
        </header>

        {loadError ||
        (view.currentStep === "byok" && byokError) ||
        view.errorMessage ? (
          <div
            role="alert"
            className="rounded-lg border border-red-500/40 bg-red-950/50 px-3 py-2 text-xs text-red-200"
          >
            {loadError ||
              (view.currentStep === "byok" && byokError
                ? byokError
                : view.errorMessage)}
          </div>
        ) : null}

        {(view.currentStep === "byok" && byokFeedback) || view.statusMessage ? (
          <div
            role="status"
            className="rounded-lg border border-emerald-500/40 bg-emerald-950/40 px-3 py-2 text-xs text-emerald-200"
          >
            {view.currentStep === "byok" && byokFeedback
              ? byokFeedback
              : view.statusMessage}
          </div>
        ) : null}

        <section className="min-h-[360px] space-y-4">
          {view.currentStep === "permissions" ? (
            <TccDiagnosticsPanel
              tcc={view.tcc}
              busy={busy}
              onRefresh={() => void controller.refreshTcc()}
              onRequest={(pane) => void controller.requestTccPermission(pane)}
              onOpenPane={(pane) => void controller.openTccSettingsPane(pane)}
            />
          ) : null}

          {view.currentStep === "privacy" ? (
            <div className="rounded-xl border border-amber-500/30 bg-zinc-900/80 p-5 space-y-4">
              <div className="space-y-1">
                <h2 className="text-sm font-semibold text-amber-200">
                  Screen Privacy &amp; BYOK LLM Disclosure
                </h2>
                <p className="text-xs text-zinc-300 leading-relaxed">
                  During <strong>Tier 4 Computer Use</strong>, ULTRON captures a
                  screenshot via <code>ScreenCaptureKit</code> and extracts a
                  pruned Accessibility Tree of the frontmost app on every step,
                  then sends both directly to the{" "}
                  <strong>BYOK LLM provider</strong> you configure.
                </p>
              </div>

              <ul className="list-disc pl-5 space-y-1.5 text-xs text-zinc-300">
                <li>
                  ULTRON runs locally with <strong>zero telemetry</strong> and
                  no hosted ULTRON backend.
                </li>
                <li>
                  Password values in <code>AXSecureTextField</code> fields are
                  deterministically stripped in Rust before leaving your Mac.
                </li>
                <li>
                  Screenshot capture is automatically refused while macOS{" "}
                  <strong>Secure Event Input</strong> is active or when a known
                  password manager is frontmost.
                </li>
                <li>
                  The SQLite Audit Log is <strong>text-only</strong> (no
                  screenshots or raw audio are ever saved to disk).
                </li>
              </ul>

              <label className="flex items-start gap-3 rounded-lg border border-zinc-700 bg-zinc-950/70 p-3 text-xs text-zinc-100 cursor-pointer">
                <input
                  type="checkbox"
                  disabled={busy}
                  checked={view.onboarding.screen_privacy_acknowledged}
                  onChange={(event) =>
                    void controller.setScreenPrivacyAcknowledged(
                      event.target.checked
                    )
                  }
                  className="mt-0.5 h-4 w-4 accent-emerald-500"
                />
                <span>
                  I understand that screenshots and UI Accessibility Trees are
                  sent to my chosen BYOK LLM provider during Computer Use.
                </span>
              </label>
            </div>
          ) : null}

          {view.currentStep === "shortcuts" ? (
            <ShortcutsPackPanel
              shortcuts={view.shortcuts}
              busy={busy}
              onRefresh={() => void controller.refreshShortcuts()}
              onInstallMissing={() => void controller.installMissingShortcuts()}
              onReinstallOne={(name) => void controller.reinstallShortcut(name)}
            />
          ) : null}

          {view.currentStep === "voiceprint" ? (
            <div className="rounded-xl border border-zinc-800 bg-zinc-900/70 p-5 space-y-4">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div>
                  <h2 className="text-sm font-semibold text-zinc-100">
                    Owner Voiceprint Enrollment (3 Phrases)
                  </h2>
                  <p className="text-xs text-zinc-400">
                    Enrollment is required for hands-free{" "}
                    <strong>Wake Word</strong> activation. Skipping locks ULTRON
                    to <strong>Push-to-Talk Hotkey</strong>-only mode with the
                    microphone released.
                  </p>
                </div>
                <span className="rounded-full bg-zinc-800 px-2.5 py-0.5 text-[11px] font-medium text-zinc-200">
                  {view.voiceprint.status === "enrolled"
                    ? "Enrolled"
                    : view.voiceprint.status === "skipped_ptt_only"
                      ? "Push-to-Talk Only"
                      : `Phrase ${view.voiceprint.phrases_recorded}/${view.voiceprint.phrases_required}`}
                </span>
              </div>

              {view.voiceprintUnavailable ? (
                <div
                  role="status"
                  className="rounded-lg border border-amber-500/40 bg-amber-950/40 px-3 py-2 text-xs text-amber-100"
                >
                  The voice pipeline is not running right now (grant Microphone
                  permission in Step 1 and restart ULTRON, or finish setup and
                  enroll from Settings anytime).
                </div>
              ) : null}

              <div className="rounded-lg border border-zinc-800 bg-zinc-950/60 p-3 text-xs text-zinc-200">
                Prompt {Math.min(view.voiceprint.phrases_recorded + 1, 3)} of 3:{" "}
                <span className="font-medium text-emerald-300">
                  {ENROLLMENT_PROMPTS[nextPhraseIndex]}
                </span>
              </div>

              <div className="flex flex-wrap items-center gap-2">
                <button
                  type="button"
                  disabled={
                    busy ||
                    view.voiceprintUnavailable ||
                    !view.voiceprint.model_available
                  }
                  onClick={() => void controller.recordVoiceprintPhrase()}
                  className="rounded-lg bg-emerald-500 px-3 py-1.5 text-xs font-medium text-zinc-950 hover:bg-emerald-400 disabled:opacity-50"
                >
                  {view.voiceprint.status === "enrolled"
                    ? "Re-enroll Phrase 1 of 3"
                    : `Record Phrase ${Math.min(view.voiceprint.phrases_recorded + 1, 3)} of 3`}
                </button>
                {view.voiceprint.phrases_recorded > 0 &&
                view.voiceprint.phrases_recorded <
                  view.voiceprint.phrases_required ? (
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => void controller.cancelVoiceprintEnrollment()}
                    className="rounded-lg border border-zinc-700 bg-zinc-800 px-3 py-1.5 text-xs font-medium text-zinc-200 hover:bg-zinc-700 disabled:opacity-50"
                  >
                    Cancel Recording
                  </button>
                ) : null}
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void controller.skipVoiceprintEnrollment()}
                  className="rounded-lg border border-zinc-700 bg-zinc-800 px-3 py-1.5 text-xs font-medium text-zinc-200 hover:bg-zinc-700 disabled:opacity-50"
                >
                  Skip (Push-to-Talk Only)
                </button>
              </div>
            </div>
          ) : null}

          {view.currentStep === "byok" ? (
            <div className="space-y-4">
              <div className="grid gap-3 md:grid-cols-2">
                <SlotEditor
                  title="Fast / Router Slot"
                  subtitle="Routes Commands to deterministic Tools."
                  slot={fastSlot}
                  onChange={(next) => {
                    setFastSlot(next);
                    controller.invalidateCredentialCheck();
                  }}
                />
                <SlotEditor
                  title="Vision / Computer Use Slot"
                  subtitle="Multimodal model for Tier 4 GUI inspection."
                  slot={visionSlot}
                  onChange={(next) => {
                    setVisionSlot(next);
                    controller.invalidateCredentialCheck();
                  }}
                />
              </div>

              <div className="rounded-xl border border-zinc-800 bg-zinc-900/70 p-4 flex flex-wrap items-center justify-between gap-3">
                <div className="text-xs text-zinc-300">
                  <div className="font-semibold text-zinc-100">
                    Batch Cloud STT (Whisper)
                  </div>
                  <div className="text-[11px] text-zinc-400">
                    Offline Piper TTS is enabled by default for spoken replies.
                  </div>
                </div>
                <select
                  aria-label="STT Provider"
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
                    controller.invalidateCredentialCheck();
                  }}
                  className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-xs text-zinc-100"
                >
                  {sttProviders.map((provider) => (
                    <option key={provider.id} value={provider.id}>
                      {provider.label}
                    </option>
                  ))}
                </select>
              </div>

              <div className="grid gap-2 sm:grid-cols-2">
                {apiKeyProviders
                  .filter((p) => p.id !== "elevenlabs")
                  .map((provider) => {
                    const configured = isProviderKeyConfigured(
                      snapshot,
                      provider.id
                    );
                    const draft = keyDrafts[provider.id] ?? "";
                    return (
                      <div
                        key={provider.id}
                        className="rounded-xl border border-zinc-800 bg-zinc-900/60 p-3 space-y-2"
                      >
                        <div className="flex items-center justify-between text-xs">
                          <label
                            htmlFor={`onboarding-key-${provider.id}`}
                            className="font-medium text-zinc-100"
                          >
                            {provider.label}
                          </label>
                          <span
                            className={`rounded-full px-2 py-0.5 text-[10px] ${
                              configured
                                ? "bg-emerald-500/15 text-emerald-300"
                                : "bg-zinc-800 text-zinc-400"
                            }`}
                          >
                            {configured ? "Keychain" : "Not set"}
                          </span>
                        </div>
                        <div className="flex items-center gap-2">
                          <input
                            id={`onboarding-key-${provider.id}`}
                            type="password"
                            autoComplete="off"
                            spellCheck={false}
                            aria-label={`${provider.label} API key`}
                            value={draft}
                            onChange={(event) => {
                              setKeyDrafts((prev) => ({
                                ...prev,
                                [provider.id]: event.target.value,
                              }));
                              controller.invalidateCredentialCheck();
                            }}
                            placeholder={
                              configured
                                ? "Update Keychain key…"
                                : provider.keyPlaceholder
                            }
                            className="w-full rounded-lg border border-zinc-700 bg-zinc-950 px-2.5 py-1 text-xs text-zinc-100"
                          />
                          <button
                            type="button"
                            disabled={busy || !draft.trim()}
                            onClick={() => void handleSaveKey(provider.id)}
                            className="shrink-0 rounded-lg border border-zinc-700 bg-zinc-800 px-2.5 py-1 text-xs text-zinc-100 hover:bg-zinc-700 disabled:opacity-40"
                          >
                            Save
                          </button>
                        </div>
                      </div>
                    );
                  })}
              </div>

              <div className="rounded-xl border border-zinc-800 bg-zinc-900/70 p-4 space-y-3">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <h3 className="text-sm font-semibold text-zinc-100">
                      Live Credential Verification
                    </h3>
                    <p className="text-xs text-zinc-400">
                      Sends redacted auth/models checks using your Keychain keys
                      without writing keys to disk or logs.
                    </p>
                  </div>
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => void handleValidateKeys()}
                    className="rounded-lg bg-emerald-500 px-3 py-1.5 text-xs font-medium text-zinc-950 hover:bg-emerald-400 disabled:opacity-50"
                  >
                    Validate API Keys
                  </button>
                </div>

                {view.credentialCheck ? (
                  <div className="grid gap-2 sm:grid-cols-3">
                    {view.credentialCheck.slots.map((slot) => (
                      <div
                        key={slot.slot}
                        className="rounded-lg border border-zinc-800 bg-zinc-950/60 p-2.5 space-y-1 text-xs"
                      >
                        <div className="flex items-center justify-between gap-1">
                          <span className="font-medium text-zinc-100">
                            {SLOT_LABELS[slot.slot]}
                          </span>
                          <span
                            className={`rounded-full px-1.5 py-0.5 text-[10px] ${credentialBadgeClass(slot.status)}`}
                          >
                            {slot.status}
                          </span>
                        </div>
                        <div className="text-[10px] text-zinc-400">
                          {slot.provider} · {slot.model}
                        </div>
                        <p dir="auto" className="text-[11px] text-zinc-300">
                          {slot.message}
                        </p>
                      </div>
                    ))}
                  </div>
                ) : null}
              </div>
            </div>
          ) : null}
        </section>

        <footer className="flex items-center justify-between border-t border-zinc-800 pt-4">
          <button
            type="button"
            disabled={isFirst || busy}
            onClick={() => controller.prevStep()}
            className="rounded-lg border border-zinc-700 bg-zinc-800 px-4 py-2 text-xs font-medium text-zinc-100 hover:bg-zinc-700 disabled:opacity-40"
          >
            Back
          </button>

          <div className="flex items-center gap-2">
            {!canCompleteOnboarding(
              view.onboarding.screen_privacy_acknowledged,
              Boolean(view.credentialCheck?.all_valid)
            ) && isLast ? (
              <span role="status" className="text-[11px] text-amber-300">
                {!view.onboarding.screen_privacy_acknowledged
                  ? "Acknowledge Screen Privacy in Step 2 to finish."
                  : "Validate your BYOK API keys above to finish."}
              </span>
            ) : null}

            {!isLast ? (
              <button
                type="button"
                disabled={busy}
                onClick={() => controller.nextStep()}
                className="rounded-lg bg-emerald-500 px-4 py-2 text-xs font-medium text-zinc-950 hover:bg-emerald-400 disabled:opacity-50"
              >
                Next
              </button>
            ) : (
              <button
                type="button"
                disabled={
                  busy ||
                  !canCompleteOnboarding(
                    view.onboarding.screen_privacy_acknowledged,
                    Boolean(view.credentialCheck?.all_valid)
                  )
                }
                onClick={() => void controller.completeAndClose()}
                className="rounded-lg bg-emerald-500 px-4 py-2 text-xs font-medium text-zinc-950 hover:bg-emerald-400 disabled:opacity-40"
              >
                Finish Setup
              </button>
            )}
          </div>
        </footer>
      </div>
    </main>
  );
}
