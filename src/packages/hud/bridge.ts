import { startHudSubscription } from "./lib/bridgeImpl.ts";
import type { HudEventSource, HudUnlisten } from "./lib/bridgeImpl.ts";
import type { HudViewState } from "./lib/state.ts";

export type { HudEventSource, HudUnlisten };

/** Subscribes to `ui.state_update` events from a host event source. */
export async function subscribeHudUpdates(
  listenFn: HudEventSource,
  onStateChange: (state: HudViewState) => void,
  initialState?: HudViewState
): Promise<HudUnlisten> {
  return startHudSubscription(listenFn, onStateChange, initialState);
}
