import { sanitizeSnapshot, validateSlots } from "./model.ts";
import type {
  ByokSettingsSnapshot,
  LlmSlotConfig,
  ProviderId,
} from "./model.ts";

export type SettingsInvokeFn = <T = unknown>(
  command: string,
  args?: Record<string, unknown>
) => Promise<T>;

export interface SettingsClient {
  getSettings(): Promise<ByokSettingsSnapshot>;
  updateSlots(
    fastRouter: LlmSlotConfig,
    visionComputerUse: LlmSlotConfig
  ): Promise<ByokSettingsSnapshot>;
  setProviderApiKey(
    provider: ProviderId,
    apiKey: string
  ): Promise<ByokSettingsSnapshot>;
  removeProviderApiKey(provider: ProviderId): Promise<ByokSettingsSnapshot>;
}

export function buildSettingsClient(
  invokeFn: SettingsInvokeFn
): SettingsClient {
  return {
    async getSettings() {
      const raw = await invokeFn("get_byok_settings");
      return sanitizeSnapshot(raw);
    },

    async updateSlots(fastRouter, visionComputerUse) {
      const check = validateSlots(fastRouter, visionComputerUse);
      if (!check.valid || !check.fastRouter || !check.visionComputerUse) {
        throw new Error(check.error ?? "Invalid LLM slot configuration.");
      }

      const raw = await invokeFn("update_byok_slots", {
        fastRouter: check.fastRouter,
        visionComputerUse: check.visionComputerUse,
      });
      return sanitizeSnapshot(raw);
    },

    async setProviderApiKey(provider, apiKey) {
      const trimmed = apiKey.trim();
      if (!trimmed) {
        throw new Error("API key cannot be empty or whitespace.");
      }
      const raw = await invokeFn("set_provider_api_key", {
        provider,
        apiKey: trimmed,
      });
      return sanitizeSnapshot(raw);
    },

    async removeProviderApiKey(provider) {
      const raw = await invokeFn("remove_provider_api_key", { provider });
      return sanitizeSnapshot(raw);
    },
  };
}
