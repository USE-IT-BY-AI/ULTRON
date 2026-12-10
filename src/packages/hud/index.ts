import {
  createInitialHudViewState,
  isActiveStatus,
  reduceHudState,
} from "./lib/state.ts";
import type {
  ConfirmationPromptPayload,
  HudStatus,
  HudViewState,
  UiStateUpdatePayload,
} from "./lib/state.ts";

export type {
  ConfirmationPromptPayload,
  HudStatus,
  HudViewState,
  UiStateUpdatePayload,
};

/** Returns the resting Standby HUD state with the overlay hidden. */
export function createInitialHudState(): HudViewState {
  return createInitialHudViewState();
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
  return reduceHudState(current, rawMessage);
}
