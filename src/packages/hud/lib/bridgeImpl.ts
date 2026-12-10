import { createInitialHudViewState, reduceHudState } from "./state.ts";
import type { HudViewState } from "./state.ts";

export type HudUnlisten = () => void;
export type HudEventSource = (
  eventName: string,
  handler: (payload: unknown) => void
) => Promise<HudUnlisten>;

export interface HudSubscriptionOptions {
  fetchInitialState?: () => Promise<unknown>;
}

export type HudInvokeFn = <T = unknown>(
  command: string,
  args?: Record<string, unknown>
) => Promise<T>;

export async function sendConfirmationDecision(
  invokeFn: HudInvokeFn,
  actionId: string,
  approved: boolean
): Promise<boolean> {
  return invokeFn<boolean>("respond_to_confirmation", {
    actionId,
    approved,
  });
}

export async function startHudSubscription(
  listenFn: HudEventSource,
  onStateChange: (state: HudViewState) => void,
  options: HudSubscriptionOptions = {}
): Promise<HudUnlisten> {
  let current = createInitialHudViewState();
  let stopped = false;
  let hydrated = options.fetchInitialState === undefined;
  const buffered: unknown[] = [];

  const applyPayload = (payload: unknown): void => {
    if (stopped) {
      return;
    }
    const next = reduceHudState(current, payload);
    if (next !== current) {
      current = next;
      onStateChange(next);
    }
  };

  const unlisten = await listenFn("ui:state_update", (payload) => {
    if (stopped) {
      return;
    }
    if (!hydrated) {
      buffered.push(payload);
      return;
    }
    applyPayload(payload);
  });

  if (options.fetchInitialState) {
    try {
      const snapshot = await options.fetchInitialState();
      if (!stopped) {
        applyPayload(snapshot);
      }
    } catch {
      // Outside Tauri runtime or transient invoke failure falls back to live stream.
    }
    hydrated = true;
    while (buffered.length > 0 && !stopped) {
      applyPayload(buffered.shift());
    }
  }

  return () => {
    stopped = true;
    unlisten();
  };
}
