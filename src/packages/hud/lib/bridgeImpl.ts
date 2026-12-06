import { createInitialHudViewState, reduceHudState } from "./state.ts";
import type { HudViewState } from "./state.ts";

export type HudUnlisten = () => void;
export type HudEventSource = (
  eventName: string,
  handler: (payload: unknown) => void
) => Promise<HudUnlisten>;

export async function startHudSubscription(
  listenFn: HudEventSource,
  onStateChange: (state: HudViewState) => void,
  initialState: HudViewState = createInitialHudViewState()
): Promise<HudUnlisten> {
  let current = initialState;

  return listenFn("ui:state_update", (payload) => {
    const next = reduceHudState(current, payload);
    if (next !== current) {
      current = next;
      onStateChange(next);
    }
  });
}
