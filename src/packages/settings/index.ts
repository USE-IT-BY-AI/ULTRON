import {
  buildDefaultSnapshot,
  hasConfiguredKey,
  listProviders,
  validateSlot,
  validateSlots,
} from "./lib/model.ts";
import type {
  ByokSettingsSnapshot,
  LlmSlotConfig,
  ProviderId,
  ProviderMetadata,
  SlotValidationResult,
} from "./lib/model.ts";

export type {
  ByokSettingsSnapshot,
  LlmSlotConfig,
  ProviderId,
  ProviderMetadata,
  SlotValidationResult,
};

/** Returns metadata for all supported BYOK LLM providers. */
export function getSupportedProviders(): readonly ProviderMetadata[] {
  return listProviders();
}

/** Returns the default dual-slot BYOK snapshot before hydration. */
export function createDefaultSettingsSnapshot(): ByokSettingsSnapshot {
  return buildDefaultSnapshot();
}

/** Validates and normalizes a single LLM slot configuration. */
export function validateSlotConfig(slot: LlmSlotConfig): SlotValidationResult {
  return validateSlot(slot);
}

/** Validates both Fast/Router and Vision/Computer Use slot configurations. */
export function validateDualSlots(
  fastRouter: LlmSlotConfig,
  visionComputerUse: LlmSlotConfig
): { valid: boolean; error: string | null } {
  return validateSlots(fastRouter, visionComputerUse);
}

/** Returns true when a provider currently has an API key stored in the Keychain. */
export function isProviderKeyConfigured(
  snapshot: ByokSettingsSnapshot,
  provider: ProviderId
): boolean {
  return hasConfiguredKey(snapshot, provider);
}
