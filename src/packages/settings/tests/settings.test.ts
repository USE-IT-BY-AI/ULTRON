import {
  createDefaultSettingsSnapshot,
  getApiKeyProviders,
  getSupportedProviders,
  getSupportedSttProviders,
  getSupportedTtsProviders,
  isProviderKeyConfigured,
  validateDualSlots,
  validateSlotConfig,
  validateSpeechConfig,
  type LlmSlotConfig,
  type SttConfig,
  type TtsConfig,
} from "../index.ts";
import { createSettingsClient } from "../bridge.ts";

function assertEqual<T>(actual: T, expected: T, message: string): void {
  if (actual !== expected) {
    throw new Error(
      `${message}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`
    );
  }
}

function assertTrue(condition: boolean, message: string): void {
  if (!condition) {
    throw new Error(message);
  }
}

export async function runSettingsTests(): Promise<void> {
  // 1. All 6 BYOK providers are exposed cleanly
  const providers = getSupportedProviders();
  assertEqual(providers.length, 6, "supports all 6 BYOK providers");
  assertEqual(
    providers.map((p) => p.id).join(","),
    "openrouter,gemini,openai,claude,groq,custom",
    "provider IDs match canonical backend contract"
  );

  // 2. Speech defaults start on Groq Whisper + offline Piper TTS; ElevenLabs key slot exposed
  const apiKeyProviders = getApiKeyProviders();
  assertEqual(
    apiKeyProviders.some((p) => p.id === "elevenlabs"),
    true,
    "includes ElevenLabs in Keychain provider list"
  );
  assertEqual(
    getSupportedSttProviders()
      .map((p) => p.id)
      .join(","),
    "groq,openai",
    "STT providers support Groq and OpenAI Whisper"
  );
  assertEqual(
    getSupportedTtsProviders()
      .map((p) => p.id)
      .join(","),
    "piper,openai_tts,elevenlabs",
    "TTS providers include Piper default and optional Cloud TTS"
  );

  // 3. Default snapshot starts with dual slots, offline Piper TTS, and zero configured keys
  const defaults = createDefaultSettingsSnapshot();
  assertEqual(
    defaults.fast_router.provider,
    "openrouter",
    "default fast provider"
  );
  assertEqual(
    defaults.vision_computer_use.provider,
    "openrouter",
    "default vision provider"
  );
  assertEqual(defaults.stt.provider, "groq", "default STT provider");
  assertEqual(
    defaults.stt.model,
    "whisper-large-v3-turbo",
    "default STT Whisper model"
  );
  assertEqual(defaults.tts.provider, "piper", "default TTS is offline Piper");
  assertEqual(
    isProviderKeyConfigured(defaults, "openai"),
    false,
    "default snapshot has no keys configured"
  );

  // 3. Slot validation enforces custom base_url and non-empty models
  const validCustom = validateSlotConfig({
    provider: "custom",
    model: "  qwen-2.5-72b  ",
    base_url: "  http://127.0.0.1:11434/v1  ",
  });
  assertTrue(validCustom.valid, "valid custom slot passes");
  assertEqual(validCustom.normalized?.model, "qwen-2.5-72b", "trims model");
  assertEqual(
    validCustom.normalized?.base_url,
    "http://127.0.0.1:11434/v1",
    "trims base_url"
  );

  const missingCustomUrl = validateSlotConfig({
    provider: "custom",
    model: "qwen-2.5",
    base_url: null,
  });
  assertEqual(missingCustomUrl.valid, false, "custom without base_url fails");

  const invalidScheme = validateSlotConfig({
    provider: "custom",
    model: "qwen-2.5",
    base_url: "ws://bad-scheme/v1",
  });
  assertEqual(invalidScheme.valid, false, "non-http(s) base_url fails");

  const emptyModel = validateDualSlots(
    { provider: "groq", model: "   ", base_url: null },
    { provider: "claude", model: "claude-sonnet-4-20250514", base_url: null }
  );
  assertEqual(emptyModel.valid, false, "empty fast_router model fails");

  // Validate speech config rejects blank Cloud TTS voice ID and blank STT model
  assertEqual(
    validateSpeechConfig(
      { provider: "groq", model: "   " },
      { provider: "piper", voice: "auto", model: null }
    ).valid,
    false,
    "blank STT model fails validation"
  );
  assertEqual(
    validateSpeechConfig(
      { provider: "openai", model: "whisper-large-v3-turbo" },
      { provider: "elevenlabs", voice: "   ", model: "eleven_multilingual_v2" }
    ).valid,
    false,
    "blank Cloud TTS voice ID fails validation"
  );

  // 4. Bridge client invokes Rust commands, never persists secrets, and updates state
  const calls: Array<{ command: string; args?: Record<string, unknown> }> = [];
  let currentFast: LlmSlotConfig = defaults.fast_router;
  let currentVision: LlmSlotConfig = defaults.vision_computer_use;
  let currentStt: SttConfig = defaults.stt;
  let currentTts: TtsConfig = defaults.tts;
  const configured = new Set<string>();

  const client = createSettingsClient(
    async <T>(command: string, args?: Record<string, unknown>) => {
      calls.push({ command, args });
      if (command === "set_provider_api_key") {
        configured.add(String(args?.provider));
      } else if (command === "remove_provider_api_key") {
        configured.delete(String(args?.provider));
      } else if (command === "update_byok_slots") {
        currentFast = args?.fastRouter as LlmSlotConfig;
        currentVision = args?.visionComputerUse as LlmSlotConfig;
      } else if (command === "update_speech_settings") {
        currentStt = args?.stt as SttConfig;
        currentTts = args?.tts as TtsConfig;
      }
      return {
        fast_router: currentFast,
        vision_computer_use: currentVision,
        stt: currentStt,
        tts: currentTts,
        configured_providers: Array.from(configured),
        leaked_secret_ignored: "sk-must-not-survive-sanitize",
      } as T;
    }
  );

  const initialSnap = await client.getSettings();
  assertEqual(
    JSON.stringify(initialSnap).includes("sk-must-not-survive-sanitize"),
    false,
    "bridge strips unexpected non-snapshot fields"
  );

  // Blank key rejected before hitting IPC
  let rejectedBlank = false;
  try {
    await client.setProviderApiKey("groq", "   ");
  } catch {
    rejectedBlank = true;
  }
  assertTrue(rejectedBlank, "blank API key rejected client-side");

  const afterKey = await client.setProviderApiKey("groq", "  sk-groq-abc  ");
  assertTrue(
    isProviderKeyConfigured(afterKey, "groq"),
    "groq key marked configured"
  );
  assertEqual(
    calls[calls.length - 1]?.args?.apiKey,
    "sk-groq-abc",
    "trims API key before IPC"
  );

  const afterSlots = await client.updateSlots(
    { provider: "groq", model: "llama-3.3-70b-versatile", base_url: null },
    { provider: "custom", model: "qwen-vl", base_url: "https://vl.example/v1" }
  );
  assertEqual(
    afterSlots.fast_router.provider,
    "groq",
    "saves fast_router slot"
  );
  assertEqual(
    afterSlots.vision_computer_use.provider,
    "custom",
    "saves custom vision slot"
  );

  const afterRemove = await client.removeProviderApiKey("groq");
  assertEqual(
    isProviderKeyConfigured(afterRemove, "groq"),
    false,
    "groq key removed cleanly"
  );

  // 5. Speech settings update & ElevenLabs Keychain CRUD
  const afterElKey = await client.setProviderApiKey(
    "elevenlabs",
    "  sk_el_123  "
  );
  assertTrue(
    isProviderKeyConfigured(afterElKey, "elevenlabs"),
    "elevenlabs key marked configured"
  );
  const afterSpeech = await client.updateSpeech(
    { provider: "openai", model: "whisper-large-v3-turbo" },
    {
      provider: "elevenlabs",
      voice: "voice_abc",
      model: "eleven_multilingual_v2",
    }
  );
  assertEqual(afterSpeech.stt.provider, "openai", "updates STT provider");
  assertEqual(afterSpeech.tts.provider, "elevenlabs", "updates TTS provider");
  assertEqual(afterSpeech.tts.voice, "voice_abc", "updates Cloud TTS voice");

  const afterRemoveEl = await client.removeProviderApiKey("elevenlabs");
  assertEqual(
    isProviderKeyConfigured(afterRemoveEl, "elevenlabs"),
    false,
    "elevenlabs key removed cleanly"
  );
}
