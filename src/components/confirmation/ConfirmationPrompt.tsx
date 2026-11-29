export interface ConfirmationPromptProps {
  actionLabel: string;
  onConfirm?: () => void;
  onCancel?: () => void;
}

export function ConfirmationPrompt({
  actionLabel,
  onConfirm,
  onCancel,
}: ConfirmationPromptProps) {
  return (
    <div className="flex items-center justify-between gap-4 rounded-xl border border-amber-500/30 bg-zinc-900/90 px-4 py-2 text-sm text-zinc-100">
      <span>{actionLabel}</span>
      <div className="flex gap-2">
        <button
          type="button"
          onClick={onCancel}
          className="rounded-lg bg-zinc-800 px-3 py-1 text-xs"
        >
          Cancel
        </button>
        <button
          type="button"
          onClick={onConfirm}
          className="rounded-lg bg-amber-600 px-3 py-1 text-xs font-medium"
        >
          Confirm
        </button>
      </div>
    </div>
  );
}
