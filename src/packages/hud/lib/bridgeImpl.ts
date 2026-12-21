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

export function listenStateUpdates(
  listenFn: HudEventSource,
  handler: (payload: unknown) => void
): Promise<HudUnlisten> {
  return listenFn("ui:state_update", handler);
}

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
