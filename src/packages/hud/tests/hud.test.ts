import {
  applyUiStateUpdate,
  createInitialHudState,
  isHudActiveState,
} from "../index.ts";
import { submitHudConfirmation, subscribeHudUpdates } from "../bridge.ts";

function assertEqual<T>(actual: T, expected: T, message: string): void {
  if (actual !== expected) {
    throw new Error(
      `${message}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`
    );
  }
}

function assertDeepEqual(
  actual: unknown,
  expected: unknown,
  message: string
): void {
  const actualJson = JSON.stringify(actual);
  const expectedJson = JSON.stringify(expected);
  if (actualJson !== expectedJson) {
    throw new Error(`${message}: expected ${expectedJson}, got ${actualJson}`);
  }
}

export async function runHudTests(): Promise<void> {
  // 1. Initial state
  const initial = createInitialHudState();
  assertDeepEqual(
    initial,
    { status: "standby", transcript: "", detail: "", visible: false },
    "initial HUD state starts in standby with overlay hidden"
  );
  assertEqual(isHudActiveState(initial.status), false, "standby is not active");

  // 2. Active & resting transitions via ui.state_update
  let state = applyUiStateUpdate(initial, {
    type: "ui.state_update",
    state: "listening",
    transcript: "Who created you?",
  });
  assertEqual(state.status, "listening", "transitions to listening");
  assertEqual(state.visible, true, "listening makes HUD visible");
  assertEqual(state.transcript, "Who created you?", "sets transcript");

  state = applyUiStateUpdate(state, {
    type: "ui.state_update",
    state: "thinking",
    transcript: "Who created you?",
  });
  assertEqual(state.status, "thinking", "transitions to thinking");
  assertEqual(state.visible, true, "thinking keeps HUD visible");

  state = applyUiStateUpdate(state, {
    type: "ui.state_update",
    state: "acting",
    transcript: "Who created you?",
    detail:
      "I have been made by a brilliant Egyptian engineer called Abdelhamid Alm-eldeen.",
  });
  assertEqual(state.status, "acting", "transitions to acting");
  assertEqual(state.visible, true, "acting keeps HUD visible");
  if (!state.detail.includes("Abdelhamid Alm-eldeen")) {
    throw new Error("acting detail should retain creator name");
  }

  state = applyUiStateUpdate(state, {
    type: "ui.state_update",
    state: "standby",
  });
  assertEqual(state.status, "standby", "returns to standby");
  assertEqual(state.visible, false, "standby hides HUD");
  assertEqual(state.transcript, "", "standby clears transcript");
  assertEqual(state.detail, "", "standby clears detail");

  state = applyUiStateUpdate(state, {
    type: "ui.state_update",
    state: "paused",
  });
  assertEqual(state.status, "paused", "supports paused state");
  assertEqual(state.visible, false, "paused keeps HUD hidden");

  // 3. Invalid payloads do not corrupt state
  const active = applyUiStateUpdate(initial, {
    type: "ui.state_update",
    state: "listening",
    transcript: "test",
  });
  assertDeepEqual(
    applyUiStateUpdate(active, { type: "command.result", reply: "ok" }),
    active,
    "ignores unrelated message types"
  );
  assertDeepEqual(
    applyUiStateUpdate(active, { type: "ui.state_update", state: "unknown" }),
    active,
    "ignores invalid status values"
  );
  assertDeepEqual(applyUiStateUpdate(active, null), active, "ignores null");

  // 4. Bridge subscription forwards ui.state_update events and unsubscribes cleanly
  let listener: ((payload: unknown) => void) | null = null;
  let unsubscribed = false;
  const snapshots: string[] = [];

  const stop = await subscribeHudUpdates(
    async (eventName, handler) => {
      assertEqual(
        eventName,
        "ui:state_update",
        "subscribes to ui:state_update"
      );
      listener = handler;
      return () => {
        unsubscribed = true;
        listener = null;
      };
    },
    (next) => {
      snapshots.push(`${next.status}:${next.visible}`);
    }
  );

  if (!listener) {
    throw new Error("listener was not registered");
  }
  const emit = listener as (payload: unknown) => void;
  emit({ type: "ui.state_update", state: "listening", transcript: "hi" });
  emit({ type: "ui.state_update", state: "standby" });
  stop();

  assertDeepEqual(
    snapshots,
    ["listening:true", "standby:false"],
    "bridge streams reduced HUD states"
  );
  assertEqual(unsubscribed, true, "bridge calls cleanup function on stop");

  // 5. Bridge registers listener before fetching snapshot and buffers in-flight events
  const orderedLog: string[] = [];
  let resolveSnapshot!: (value: unknown) => void;
  const snapshotPromise = new Promise<unknown>((resolve) => {
    resolveSnapshot = resolve;
  });

  let bufferedListener: ((payload: unknown) => void) | null = null;
  const bufferedEvents: string[] = [];
  const subPromise = subscribeHudUpdates(
    async (_eventName, handler) => {
      orderedLog.push("listen");
      bufferedListener = handler;
      return () => {};
    },
    (next) => {
      bufferedEvents.push(`${next.status}:${next.detail}`);
    },
    {
      fetchInitialState: () => {
        orderedLog.push("fetch");
        return snapshotPromise;
      },
    }
  );

  // Wait a microtask so listen() has registered and fetchInitialState() is pending
  await Promise.resolve();
  assertDeepEqual(
    orderedLog,
    ["listen", "fetch"],
    "listener is registered before snapshot fetch"
  );

  if (!bufferedListener) {
    throw new Error("buffered listener was not registered");
  }
  const emitBuffered = bufferedListener as (payload: unknown) => void;
  emitBuffered({
    type: "ui.state_update",
    state: "acting",
    transcript: "Who created you?",
    detail: "Abdelhamid Alm-eldeen",
  });

  resolveSnapshot({
    type: "ui.state_update",
    state: "listening",
    transcript: "Who created you?",
  });

  const stopBuffered = await subPromise;
  stopBuffered();

  assertDeepEqual(
    bufferedEvents,
    ["listening:", "acting:Abdelhamid Alm-eldeen"],
    "snapshot seeds initial state and buffered live events replay after without overwrite"
  );

  // 6. Spoken audio HUD flow: listening (Transcribing...) -> code-switched transcript while thinking -> acting -> standby
  let speechHud = createInitialHudState();
  speechHud = applyUiStateUpdate(speechHud, {
    type: "ui.state_update",
    state: "listening",
    transcript: "",
    detail: "Transcribing...",
  });
  assertEqual(
    speechHud.visible,
    true,
    "listening transcribing state shows HUD"
  );
  assertEqual(
    speechHud.detail,
    "Transcribing...",
    "shows transcribing indicator"
  );

  speechHud = applyUiStateUpdate(speechHud, {
    type: "ui.state_update",
    state: "thinking",
    transcript: "افتح Safari وشوف الـ calendar",
    detail: "Routing command...",
  });
  assertEqual(speechHud.status, "thinking", "transitions to thinking");
  assertEqual(
    speechHud.transcript,
    "افتح Safari وشوف الـ calendar",
    "displays code-switched Arabic/English transcript while Router runs"
  );

  speechHud = applyUiStateUpdate(speechHud, {
    type: "ui.state_update",
    state: "acting",
    transcript: "افتح Safari وشوف الـ calendar",
    detail: "تم تنفيذ الأمر.",
  });
  assertEqual(
    speechHud.status,
    "acting",
    "transitions to acting with spoken reply"
  );

  speechHud = applyUiStateUpdate(speechHud, {
    type: "ui.state_update",
    state: "standby",
  });
  assertEqual(
    speechHud.visible,
    false,
    "hides HUD once spoken playback completes"
  );

  // 7. Follow-up Window and consecutive Voiceprint failure suggestion notice
  let followUpHud = applyUiStateUpdate(initial, {
    type: "ui.state_update",
    state: "listening",
    transcript: "",
    detail: "Follow-up listening...",
  });
  assertEqual(followUpHud.visible, true, "Follow-up Window shows HUD");
  assertEqual(
    followUpHud.detail,
    "Follow-up listening...",
    "shows follow-up listening detail"
  );

  followUpHud = applyUiStateUpdate(followUpHud, {
    type: "ui.state_update",
    state: "standby",
    transcript: "",
    detail: "",
    notice:
      "Voiceprint not recognized. Try the Push-to-Talk Hotkey (Right Option) or manually re-enroll in Settings.",
  });
  assertEqual(
    followUpHud.visible,
    true,
    "keeps HUD visible when Voiceprint failure suggestion notice is present"
  );
  assertEqual(
    (followUpHud as { notice?: string }).notice?.includes("Push-to-Talk"),
    true,
    "includes Push-to-Talk Hotkey suggestion in notice"
  );

  followUpHud = applyUiStateUpdate(followUpHud, {
    type: "ui.state_update",
    state: "standby",
  });
  assertEqual(
    followUpHud.visible,
    false,
    "hides HUD once notice clears to plain standby"
  );

  // 8. Confirmation Gate inline prompt & confirming state
  const confirmingHud = applyUiStateUpdate(initial, {
    type: "ui.state_update",
    state: "confirming",
    transcript: "Trash secret.txt",
    detail: "Confirm action: Trash ~/Desktop/secret.txt",
    confirmation: {
      action_id: "confirm-1",
      action_label: "Trash ~/Desktop/secret.txt",
      category: "file_deletion",
      reason: "deleting/trashing '~/Desktop/secret.txt'",
      touch_id_required: true,
      timeout_ms: 15000,
    },
  });
  assertEqual(
    confirmingHud.status,
    "confirming" as never,
    "transitions to confirming"
  );
  assertEqual(confirmingHud.visible, true, "confirming keeps HUD visible");
  assertEqual(
    isHudActiveState("confirming" as never),
    true,
    "confirming is an active HUD state"
  );
  assertEqual(
    (confirmingHud as { confirmation?: { action_id: string } }).confirmation
      ?.action_id,
    "confirm-1",
    "retains confirmation prompt payload"
  );

  const stepLimitHud = applyUiStateUpdate(initial, {
    type: "ui.state_update",
    state: "confirming",
    transcript: "Organize invoices",
    detail: "Continue Computer Use for another 25 steps? (25 steps completed)",
    confirmation: {
      action_id: "confirm-limit",
      action_label:
        "Continue Computer Use for another 25 steps? (25 steps completed)",
      category: "computer_use_sensitive",
      reason: "Reached Step Limit (25 steps).",
      touch_id_required: false,
      timeout_ms: 15000,
      prompt_kind: "step_limit",
      confirm_label: "Continue (+25)",
      cancel_label: "Stop",
    },
  });
  const limitPayload = (
    stepLimitHud as {
      confirmation?: {
        prompt_kind?: string;
        confirm_label?: string;
        cancel_label?: string;
      };
    }
  ).confirmation;
  assertEqual(
    limitPayload?.prompt_kind,
    "step_limit",
    "parses step_limit prompt_kind"
  );
  assertEqual(
    limitPayload?.confirm_label,
    "Continue (+25)",
    "parses step_limit confirm_label"
  );
  assertEqual(
    limitPayload?.cancel_label,
    "Stop",
    "parses step_limit cancel_label"
  );

  const clearedConfirmHud = applyUiStateUpdate(confirmingHud, {
    type: "ui.state_update",
    state: "standby",
  });
  assertEqual(
    (clearedConfirmHud as { confirmation?: unknown }).confirmation,
    undefined,
    "clears confirmation payload upon returning to standby"
  );

  let invokedCommand: {
    command: string;
    args?: Record<string, unknown>;
  } | null = null;
  const decisionOk = await submitHudConfirmation(
    async <T>(command: string, args?: Record<string, unknown>) => {
      invokedCommand = { command, args };
      return true as T;
    },
    "confirm-1",
    true
  );
  assertEqual(decisionOk, true, "forwards confirm decision to host");
  assertDeepEqual(
    invokedCommand,
    {
      command: "respond_to_confirmation",
      args: { actionId: "confirm-1", approved: true },
    },
    "invokes respond_to_confirmation Tauri command"
  );

  let rejectedBlank = false;
  try {
    await submitHudConfirmation(async () => true as never, "   ", true);
  } catch {
    rejectedBlank = true;
  }
  assertEqual(
    rejectedBlank,
    true,
    "rejects empty confirmation actionId at the bridge seam"
  );
}
