import {
  sendConfirmationDecision,
  startHudSubscription,
} from "./lib/bridgeImpl.ts";
import type {
  HudEventSource,
  HudInvokeFn,
  HudSubscriptionOptions,
  HudUnlisten,
} from "./lib/bridgeImpl.ts";

export type {
  HudEventSource,
  HudInvokeFn,
  HudSubscriptionOptions,
  HudUnlisten,
};

/** Subscribes to `ui:state_update` events from a host event source. */
export async function subscribeHudUpdates(
  listenFn: HudEventSource,
  onStateChange: Parameters<typeof startHudSubscription>[1],
  options?: HudSubscriptionOptions
): Promise<HudUnlisten> {
  return startHudSubscription(listenFn, onStateChange, options);
}

/** Sends the Owner's inline Confirmation Gate Confirm/Cancel decision to Rust. */
export async function submitHudConfirmation(
  invokeFn: HudInvokeFn,
  actionId: string,
  approved: boolean
): Promise<boolean> {
  return sendConfirmationDecision(invokeFn, actionId, approved);
}
