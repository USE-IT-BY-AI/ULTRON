import {
  getSupportedProviders,
  type LlmSlotConfig,
  type ProviderId,
} from "../../packages/settings/index.ts";

interface SlotEditorProps {
  title: string;
  subtitle: string;
  slot: LlmSlotConfig;
  onChange: (next: LlmSlotConfig) => void;
}

export function SlotEditor({
  title,
  subtitle,
  slot,
  onChange,
}: SlotEditorProps) {
  const providers = getSupportedProviders();
  const currentMeta = providers.find((p) => p.id === slot.provider);

  return (
    <div className="rounded-xl border border-zinc-800 bg-zinc-900/70 p-4">
      <div className="mb-3">
        <h3 className="text-sm font-semibold text-zinc-100">{title}</h3>
        <p className="text-xs text-zinc-400">{subtitle}</p>
      </div>

      <div className="grid gap-3 sm:grid-cols-2">
        <label className="flex flex-col gap-1 text-xs text-zinc-300">
          <span>Provider</span>
          <select
            value={slot.provider}
            onChange={(event) => {
              const nextProvider = event.target.value as ProviderId;
              const nextMeta = providers.find((p) => p.id === nextProvider);
              onChange({
                provider: nextProvider,
                model: nextMeta?.defaultModel ?? slot.model,
                base_url:
                  nextProvider === "custom" ? (slot.base_url ?? "") : null,
              });
            }}
            className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
          >
            {providers.map((provider) => (
              <option key={provider.id} value={provider.id}>
                {provider.label}
              </option>
            ))}
          </select>
        </label>

        <label className="flex flex-col gap-1 text-xs text-zinc-300">
          <span>Model ID</span>
          <input
            type="text"
            autoComplete="off"
            spellCheck={false}
            value={slot.model}
            onChange={(event) =>
              onChange({ ...slot, model: event.target.value })
            }
            placeholder={currentMeta?.defaultModel ?? "model-id"}
            className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
          />
        </label>
      </div>

      {slot.provider === "custom" ? (
        <label className="mt-3 flex flex-col gap-1 text-xs text-zinc-300">
          <span>Base URL (OpenAI-compatible endpoint)</span>
          <input
            type="url"
            autoComplete="off"
            spellCheck={false}
            value={slot.base_url ?? ""}
            onChange={(event) =>
              onChange({
                ...slot,
                base_url:
                  event.target.value.length > 0 ? event.target.value : null,
              })
            }
            placeholder="https://api.example.com/v1"
            className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
          />
        </label>
      ) : null}
    </div>
  );
}
