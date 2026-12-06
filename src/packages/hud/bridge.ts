import { startHudSubscription } from "./lib/bridgeImpl.ts";
import type {
  HudEventSource,
  HudSubscriptionOptions,
  HudUnlisten,
} from "./lib/bridgeImpl.ts";

export type { HudEventSource, HudSubscriptionOptions, HudUnlisten };

/** Subscribes to `ui:state_update` events from a host event source. */
export async function subscribeHudUpdates(
  listenFn: HudEventSource,
  onStateChange: Parameters<typeof startHudSubscription>[1],
  options?: HudSubscriptionOptions
): Promise<HudUnlisten> {
  return startHudSubscription(listenFn, onStateChange, options);
}
