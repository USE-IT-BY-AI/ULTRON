export interface ConfirmationPromptProps {
  actionLabel: string;
  reason?: string;
  touchIdRequired?: boolean;
  onConfirm?: () => void;
  onCancel?: () => void;
}

export function ConfirmationPrompt({
  actionLabel,
  reason,
  touchIdRequired = false,
  onConfirm,
  onCancel,
}: ConfirmationPromptProps) {
  return (
    <div className="mt-2 flex flex-col gap-2 rounded-xl border border-amber-500/30 bg-zinc-900/90 px-3.5 py-2.5 text-sm text-zinc-100">
      <div className="flex items-center justify-between gap-4">
        <div className="min-w-0">
          <p dir="auto" className="truncate text-xs font-medium text-amber-200">
            {actionLabel}
          </p>
          {reason ? (
            <p dir="auto" className="truncate text-[11px] text-zinc-400">
              {reason}
            </p>
          ) : null}
        </div>
        <div className="flex shrink-0 gap-2">
          <button
            type="button"
            onClick={onCancel}
            className="rounded-lg bg-zinc-800 px-3 py-1 text-xs hover:bg-zinc-700"
          >
            Cancel
          </button>
          <button
            type="button"
            onClick={onConfirm}
            className="rounded-lg bg-amber-600 px-3 py-1 text-xs font-medium hover:bg-amber-500"
          >
            {touchIdRequired ? "Confirm (Touch ID)" : "Confirm"}
          </button>
        </div>
      </div>
      <div className="text-[11px] text-zinc-400">
        Speak confirmation, press Ctrl+Option+Return, or click Confirm within
        15s. Silence cancels remaining steps.
      </div>
    </div>
  );
}
