import { buildSettingsClient } from "./lib/bridgeImpl.ts";
import type { SettingsClient, SettingsInvokeFn } from "./lib/bridgeImpl.ts";

export type { SettingsClient, SettingsInvokeFn };

/** Creates a typed BYOK Settings IPC client bound to a Tauri invoke function. */
export function createSettingsClient(
  invokeFn: SettingsInvokeFn
): SettingsClient {
  return buildSettingsClient(invokeFn);
}
