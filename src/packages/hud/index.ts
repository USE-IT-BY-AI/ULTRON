import {
  isActiveStatus,
  parseUiStateUpdate,
  type ConfirmationPromptPayload,
  type HudStatus,
  type HudViewState,
  type UiStateUpdatePayload,
} from "./lib/state.ts";

export type {
  ConfirmationPromptPayload,
  HudStatus,
  HudViewState,
  UiStateUpdatePayload,
};

/** Returns the resting Standby HUD state with the overlay hidden. */
export function createInitialHudState(): HudViewState {
  return {
    status: "standby",
    transcript: "",
    detail: "",
    visible: false,
  };
}

/** Returns true when the HUD should be visible on screen. */
export function isHudActiveState(status: HudStatus): boolean {
  return isActiveStatus(status);
}

/** Applies an incoming `ui.state_update` payload onto the current HUD state. */
export function applyUiStateUpdate(
  current: HudViewState,
  rawMessage: unknown
): HudViewState {
  const payload = parseUiStateUpdate(rawMessage);
  if (!payload) {
    return current;
  }

  const active = isActiveStatus(payload.state);
  const notice = payload.notice;
  const visible = active || notice !== undefined;
  if (!visible) {
    return {
      status: payload.state,
      transcript: "",
      detail: "",
      visible: false,
    };
  }

  const next: HudViewState = {
    status: payload.state,
    transcript: payload.transcript ?? (active ? current.transcript : ""),
    detail: payload.detail ?? "",
    visible: true,
  };
  if (notice !== undefined) {
    next.notice = notice;
  }
  if (payload.state === "confirming" && payload.confirmation !== undefined) {
    next.confirmation = payload.confirmation;
  }
  return next;
}
