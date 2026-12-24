import {
  createSettingsClientImpl,
  type SettingsClient,
  type SettingsInvokeFn,
} from "./lib/bridgeImpl.ts";

export type { SettingsClient, SettingsInvokeFn };

/** Creates a typed Settings IPC client backed by the package bridge implementation. */
export function createSettingsClient(
  invokeFn: SettingsInvokeFn
): SettingsClient {
  return createSettingsClientImpl(invokeFn);
}
