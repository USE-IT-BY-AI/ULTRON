import {
  ONBOARDING_STEPS,
  canCompleteOnboarding,
  evaluateOnboardingReadiness,
  tccStatusLabel,
  type TccDiagnosticsSnapshot,
} from "../index.ts";
import { createOnboardingClient } from "../bridge.ts";
import {
  createOnboardingController,
  type OnboardingVoiceprintGateway,
} from "../controller.ts";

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

export async function runOnboardingTests(): Promise<void> {
  assertEqual(ONBOARDING_STEPS.length, 5, "wizard exposes 5 sequential steps");
  assertEqual(
    canCompleteOnboarding(false, true),
    false,
    "blocks completion without privacy ack"
  );
  assertEqual(
    canCompleteOnboarding(true, false),
    false,
    "blocks completion without validated BYOK credentials"
  );
  assertEqual(
    canCompleteOnboarding(true, true),
    true,
    "allows completion after privacy ack and credential validation"
  );
  assertEqual(
    evaluateOnboardingReadiness(false, true).blockingMessage,
    "Acknowledge Screen Privacy in Step 2 to finish.",
    "explains privacy blocker"
  );
  assertEqual(
    evaluateOnboardingReadiness(true, false).blockingMessage,
    "Validate your BYOK API keys above to finish.",
    "explains credential validation blocker"
  );
  assertEqual(
    evaluateOnboardingReadiness(true, true).canComplete,
    true,
    "marks onboarding ready when both gates pass"
  );
  assertEqual(
    tccStatusLabel("restart_required"),
    "Restart Required",
    "labels Input Monitoring restart state"
  );
  assertEqual(
    tccStatusLabel("needs_reauth"),
    "Re-auth Required (-3801)",
    "labels Screen Recording -3801 re-auth state"
  );

  let screenPrivacyAck = false;
  let onboardingCompleted = false;
  let closed = false;
  const installedSet = new Set<string>(["ULTRON Timer"]);
  const openedPanes: string[] = [];

  let tccState: TccDiagnosticsSnapshot = {
    all_granted: false,
    input_monitoring_restart_required: true,
    screen_recording_reauth_required: true,
    permissions: [
      {
        id: "microphone",
        title: "Microphone",
        summary: "Voice input",
        status: "granted",
        pane: "privacy_microphone",
        settings_url:
          "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
        requires_restart: false,
        can_request_natively: true,
        guidance_en: "Granted",
        guidance_ar: "تم المنح",
        error_code: null,
        sub_checks: [],
      },
      {
        id: "accessibility",
        title: "Accessibility",
        summary: "AX Tree",
        status: "granted",
        pane: "privacy_accessibility",
        settings_url:
          "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
        requires_restart: false,
        can_request_natively: true,
        guidance_en: "Granted",
        guidance_ar: "تم المنح",
        error_code: null,
        sub_checks: [],
      },
      {
        id: "input_monitoring",
        title: "Input Monitoring",
        summary: "IOHIDManager / CGEventTap",
        status: "restart_required",
        pane: "privacy_listen_event",
        settings_url:
          "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent",
        requires_restart: true,
        can_request_natively: true,
        guidance_en: "Restart ULTRON after granting Input Monitoring.",
        guidance_ar: "أعد تشغيل ULTRON.",
        error_code: null,
        sub_checks: [],
      },
      {
        id: "screen_recording",
        title: "Screen Recording",
        summary: "ScreenCaptureKit",
        status: "needs_reauth",
        pane: "privacy_screen_capture",
        settings_url:
          "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
        requires_restart: true,
        can_request_natively: true,
        guidance_en: "Monthly re-authorization (-3801).",
        guidance_ar: "إعادة الموافقة شهريًا (-3801).",
        error_code: -3801,
        sub_checks: [],
      },
      {
        id: "automation",
        title: "Automation",
        summary: "AppleEvents",
        status: "not_determined",
        pane: "privacy_automation",
        settings_url:
          "x-apple.systempreferences:com.apple.preference.security?Privacy_Automation",
        requires_restart: false,
        can_request_natively: false,
        guidance_en: "Prompted per app.",
        guidance_ar: "لكل تطبيق.",
        error_code: null,
        sub_checks: [],
      },
      {
        id: "calendar_reminders_contacts",
        title: "Calendars, Reminders & Contacts",
        summary: "EventKit / Contacts",
        status: "partial",
        pane: "privacy_calendars",
        settings_url:
          "x-apple.systempreferences:com.apple.preference.security?Privacy_Calendars",
        requires_restart: false,
        can_request_natively: true,
        guidance_en: "Grant Full Access.",
        guidance_ar: "الوصول الكامل.",
        error_code: null,
        sub_checks: [
          {
            id: "calendars",
            label: "Calendars",
            status: "partial",
            pane: "privacy_calendars",
            settings_url:
              "x-apple.systempreferences:com.apple.preference.security?Privacy_Calendars",
            detail: "Write-Only",
          },
          {
            id: "reminders",
            label: "Reminders",
            status: "granted",
            pane: "privacy_reminders",
            settings_url:
              "x-apple.systempreferences:com.apple.preference.security?Privacy_Reminders",
            detail: "Full Access",
          },
          {
            id: "contacts",
            label: "Contacts",
            status: "denied",
            pane: "privacy_contacts",
            settings_url:
              "x-apple.systempreferences:com.apple.preference.security?Privacy_Contacts",
            detail: "Denied",
          },
        ],
      },
    ],
  };

  const makeShortcutsPayload = () => {
    const names = ["ULTRON Timer", "ULTRON Focus", "ULTRON AirDrop"];
    const items = names.map((name) => ({
      name,
      file: `${name.replace(/ /g, "_")}.shortcut`,
      domain: "system_settings",
      risk: name === "ULTRON AirDrop" ? "sensitive" : "safe",
      description_en: `Desc for ${name}`,
      description_ar: `وصف ${name}`,
      installed: installedSet.has(name),
      bundled_available: true,
    }));
    return {
      pack_name: "ULTRON Shortcuts Pack",
      version: "1.0.0",
      bundled_dir: "assets/shortcuts",
      total_count: items.length,
      installed_count: installedSet.size,
      missing_count: items.length - installedSet.size,
      items,
      list_error: null,
    };
  };

  const onboardingClient = createOnboardingClient(
    async <T>(command: string, args?: Record<string, unknown>) => {
      if (command === "get_tcc_diagnostics") {
        return tccState as T;
      }
      if (command === "open_tcc_settings_pane") {
        openedPanes.push(String(args?.pane));
        return undefined as T;
      }
      if (command === "request_tcc_permission") {
        if (args?.pane === "privacy_screen_capture") {
          tccState = {
            ...tccState,
            screen_recording_reauth_required: false,
            permissions: tccState.permissions.map((p) =>
              p.id === "screen_recording"
                ? { ...p, status: "granted", error_code: null }
                : p
            ),
          };
        }
        return tccState as T;
      }
      if (command === "get_shortcuts_pack_status") {
        return makeShortcutsPayload() as T;
      }
      if (command === "install_shortcuts_pack") {
        const requestedNames = args?.names as string[] | null;
        if (requestedNames && requestedNames.length > 0) {
          for (const name of requestedNames) {
            installedSet.add(name);
          }
          return {
            opened_names: requestedNames,
            skipped_already_installed: [],
            missing_bundle_files: [],
            status: makeShortcutsPayload(),
          } as T;
        }
        installedSet.add("ULTRON Focus");
        return {
          opened_names: ["ULTRON Focus", "ULTRON AirDrop"],
          skipped_already_installed: ["ULTRON Timer"],
          missing_bundle_files: [],
          status: makeShortcutsPayload(),
        } as T;
      }
      if (command === "validate_byok_credentials") {
        return {
          all_valid: true,
          slots: [
            {
              slot: "fast_router",
              provider: "openrouter",
              model: "google/gemini-2.5-flash",
              status: "valid",
              message: "Authenticated with openrouter.",
              http_status: 200,
            },
            {
              slot: "vision_computer_use",
              provider: "openai",
              model: "gpt-4o",
              status: "valid",
              message: "Authenticated with openai.",
              http_status: 200,
            },
            {
              slot: "stt",
              provider: "groq",
              model: "whisper-large-v3-turbo",
              status: "valid",
              message: "Authenticated with groq.",
              http_status: 200,
            },
          ],
        } as T;
      }
      if (command === "get_onboarding_settings") {
        return {
          onboarding_completed: onboardingCompleted,
          screen_privacy_acknowledged: screenPrivacyAck,
        } as T;
      }
      if (command === "set_screen_privacy_acknowledged") {
        screenPrivacyAck = Boolean(args?.acknowledged);
        return {
          onboarding_completed: onboardingCompleted,
          screen_privacy_acknowledged: screenPrivacyAck,
        } as T;
      }
      if (command === "complete_onboarding") {
        onboardingCompleted = true;
        screenPrivacyAck = Boolean(args?.screenPrivacyAcknowledged);
        return {
          onboarding_completed: onboardingCompleted,
          screen_privacy_acknowledged: screenPrivacyAck,
        } as T;
      }
      if (command === "close_onboarding_window") {
        closed = true;
        return undefined as T;
      }
      throw new Error(`unexpected onboarding command: ${command}`);
    }
  );

  let vpStatus: "unenrolled" | "enrolled" | "skipped_ptt_only" = "unenrolled";
  let vpRecorded = 0;
  const vpGateway: OnboardingVoiceprintGateway = {
    async getVoiceprintStatus() {
      return {
        status: vpStatus,
        enrolled_at_epoch_ms:
          vpStatus === "enrolled" ? 1_700_000_000_000 : null,
        phrases_required: 3,
        phrases_recorded: vpRecorded,
        standard_threshold: 0.6,
        strict_threshold: 0.75,
        model_available: true,
        wake_word_models_available: true,
      };
    },
    async recordVoiceprintPhrase() {
      vpRecorded += 1;
      if (vpRecorded >= 3) {
        vpStatus = "enrolled";
      }
      return vpGateway.getVoiceprintStatus();
    },
    async cancelVoiceprintEnrollment() {
      vpRecorded = 0;
      return vpGateway.getVoiceprintStatus();
    },
    async skipVoiceprintEnrollment() {
      vpStatus = "skipped_ptt_only";
      vpRecorded = 0;
      return vpGateway.getVoiceprintStatus();
    },
  };

  // Rejects invalid pane before hitting IPC
  let rejectedPane = false;
  try {
    await onboardingClient.openTccSettingsPane(
      "https://evil.example" as Parameters<
        typeof onboardingClient.openTccSettingsPane
      >[0]
    );
  } catch {
    rejectedPane = true;
  }
  assertTrue(
    rejectedPane,
    "client rejects non-allowlisted System Settings panes"
  );

  const controller = createOnboardingController(onboardingClient, vpGateway);
  const hydrated = await controller.hydrate();
  assertEqual(
    hydrated.currentStep,
    "permissions",
    "starts on permissions step"
  );
  assertEqual(
    hydrated.tcc.permissions.length,
    6,
    "hydrates all 6 TCC permissions"
  );
  assertTrue(
    hydrated.tcc.input_monitoring_restart_required,
    "surfaces Input Monitoring restart flag"
  );
  assertTrue(
    hydrated.tcc.screen_recording_reauth_required,
    "surfaces Screen Recording -3801 re-auth flag"
  );
  assertEqual(
    hydrated.tcc.permissions[5]?.status,
    "partial",
    "preserves Calendar/Reminders/Contacts partial permission state"
  );

  await controller.openTccSettingsPane("privacy_contacts");
  assertEqual(openedPanes[0], "privacy_contacts", "opens exact TCC sub-pane");

  // Live recovery of Screen Recording -3801 via requestTccPermission + refreshTcc
  const srReq = await controller.requestTccPermission("privacy_screen_capture");
  assertTrue(srReq.ok, "requests Screen Recording permission");
  assertEqual(
    controller.getState().tcc.screen_recording_reauth_required,
    false,
    "clears -3801 flag after live re-authorization"
  );
  const refreshedTcc = await controller.refreshTcc();
  assertEqual(
    refreshedTcc.tcc.permissions[3]?.status,
    "granted",
    "refreshTcc reflects live granted Screen Recording status"
  );

  // Completing before Screen Privacy acknowledgment must fail cleanly
  const blockedPrivacy = await controller.completeAndClose();
  assertEqual(
    blockedPrivacy.ok,
    false,
    "blocks completion without privacy ack"
  );
  assertEqual(onboardingCompleted, false, "does not persist completion early");

  // Step navigation: nextStep, prevStep, goToStep
  controller.nextStep();
  assertEqual(
    controller.getState().currentStep,
    "privacy",
    "moves to privacy step"
  );
  controller.prevStep();
  assertEqual(
    controller.getState().currentStep,
    "permissions",
    "moves back with prevStep"
  );
  controller.goToStep("privacy");
  const ackRes = await controller.setScreenPrivacyAcknowledged(true);
  assertTrue(ackRes.ok, "persists privacy acknowledgment");

  // Completing after privacy ack but BEFORE BYOK validation must still be blocked
  const blockedByok = await controller.completeAndClose();
  assertEqual(
    blockedByok.ok,
    false,
    "blocks completion until BYOK credentials are validated"
  );

  // Shortcuts Pack install, single reinstall, and live re-check
  controller.nextStep();
  assertEqual(
    controller.getState().currentStep,
    "shortcuts",
    "moves to shortcuts step"
  );
  assertEqual(
    controller.getState().shortcuts.missing_count,
    2,
    "shows missing shortcuts"
  );
  const installRes = await controller.installMissingShortcuts();
  assertTrue(installRes.ok, "installs missing shortcuts");
  assertEqual(
    controller.getState().shortcuts.installed_count,
    2,
    "updates live installed count after install"
  );
  const reinstallRes = await controller.reinstallShortcut("ULTRON AirDrop");
  assertTrue(reinstallRes.ok, "reinstalls single shortcut");
  const refreshedShortcuts = await controller.refreshShortcuts();
  assertEqual(
    refreshedShortcuts.shortcuts.installed_count,
    3,
    "refreshShortcuts verifies all 3 shortcuts installed"
  );

  // Voiceprint: 3-phrase enrollment AND explicit Push-to-Talk-only skip
  controller.nextStep();
  assertEqual(
    controller.getState().currentStep,
    "voiceprint",
    "moves to voiceprint step"
  );
  await controller.recordVoiceprintPhrase();
  assertEqual(
    controller.getState().voiceprint.phrases_recorded,
    1,
    "records phrase 1"
  );
  await controller.recordVoiceprintPhrase();
  await controller.recordVoiceprintPhrase();
  assertEqual(
    controller.getState().voiceprint.status,
    "enrolled",
    "enrolls Voiceprint after 3 phrases"
  );
  const skipRes = await controller.skipVoiceprintEnrollment();
  assertTrue(skipRes.ok, "allows explicit Push-to-Talk-only skip");
  assertEqual(
    controller.getState().voiceprint.status,
    "skipped_ptt_only",
    "sets Push-to-Talk-only state"
  );

  // BYOK credential validation and completion
  controller.nextStep();
  assertEqual(controller.getState().currentStep, "byok", "moves to BYOK step");
  const credRes = await controller.validateCredentials();
  assertTrue(credRes.ok, "validates live BYOK credentials");
  assertTrue(
    Boolean(controller.getState().credentialCheck?.all_valid),
    "records all 3 validated slots"
  );

  // Editing BYOK inputs invalidates stale credentialCheck and blocks Finish Setup until re-validated.
  controller.invalidateCredentialCheck();
  assertEqual(
    controller.getState().credentialCheck,
    null,
    "clears credentialCheck on BYOK edit"
  );
  const blockedStaleFinish = await controller.completeAndClose();
  assertTrue(
    !blockedStaleFinish.ok,
    "blocks onboarding completion with stale invalidated credentials"
  );
  assertTrue(
    !onboardingCompleted,
    "must not mark onboarding_completed after invalidation"
  );
  // Safe no-op when already null
  const noopState = controller.invalidateCredentialCheck();
  assertEqual(noopState.credentialCheck, null, "noop invalidation stays null");

  const revalidatedRes = await controller.validateCredentials();
  assertTrue(revalidatedRes.ok, "re-validates live BYOK credentials");
  assertTrue(
    Boolean(controller.getState().credentialCheck?.all_valid),
    "restores all_valid after re-validation"
  );

  const finishRes = await controller.completeAndClose();
  assertTrue(
    finishRes.ok,
    "completes onboarding once privacy ack and BYOK validation succeed"
  );
  assertTrue(onboardingCompleted, "marks onboarding_completed");
  assertTrue(closed, "closes onboarding window after completion");

  // Gracefully handles unavailable voice pipeline during hydrate
  const failingVp: OnboardingVoiceprintGateway = {
    ...vpGateway,
    async getVoiceprintStatus() {
      throw new Error("voice pipeline is not running");
    },
  };
  const degradedController = createOnboardingController(
    onboardingClient,
    failingVp
  );
  const degraded = await degradedController.hydrate();
  assertTrue(
    degraded.voiceprintUnavailable,
    "marks voiceprintUnavailable without crashing wizard hydrate"
  );

  // Hydrate / refreshTcc / refreshShortcuts surface IPC failures instead of throwing unhandled rejections.
  const failingOnboarding = createOnboardingClient(async (command) => {
    throw new Error(`IPC failed: ${command}`);
  });
  const errController = createOnboardingController(
    failingOnboarding,
    vpGateway
  );
  const errHydrated = await errController.hydrate();
  assertTrue(
    Boolean(errHydrated.errorMessage?.includes("TCC check failed")),
    "hydrate surfaces TCC/onboarding/shortcuts failures"
  );
  const errTcc = await errController.refreshTcc();
  assertTrue(
    Boolean(errTcc.errorMessage?.includes("get_tcc_diagnostics")),
    "refreshTcc captures IPC error cleanly"
  );
  const errShortcuts = await errController.refreshShortcuts();
  assertTrue(
    Boolean(errShortcuts.errorMessage?.includes("get_shortcuts_pack_status")),
    "refreshShortcuts captures IPC error cleanly"
  );
}
