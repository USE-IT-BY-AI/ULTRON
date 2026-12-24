import { useEffect } from "react";

export interface ConfirmationPromptProps {
  actionLabel: string;
  reason?: string;
  touchIdRequired?: boolean;
  promptKind?: string;
  confirmLabel?: string;
  cancelLabel?: string;
  timeoutMs?: number;
  confirmHotkey?: string;
  busy?: boolean;
  errorMessage?: string | null;
  onConfirm?: () => void;
  onCancel?: () => void;
}

export function ConfirmationPrompt({
  actionLabel,
  reason,
  touchIdRequired = false,
  promptKind,
  confirmLabel,
  cancelLabel,
  timeoutMs,
  confirmHotkey,
  busy = false,
  errorMessage = null,
  onConfirm,
  onCancel,
}: ConfirmationPromptProps) {
  const isStepLimit = promptKind === "step_limit";
  const resolvedConfirm =
    confirmLabel ?? (touchIdRequired ? "Confirm (Touch ID)" : "Confirm");
  const resolvedCancel = cancelLabel ?? "Cancel";
  const timeoutSeconds =
    typeof timeoutMs === "number" && Number.isFinite(timeoutMs) && timeoutMs > 0
      ? Math.max(1, Math.round(timeoutMs / 1000))
      : 15;
  const hotkeyLabel = confirmHotkey?.trim() || "your Confirm Hotkey";

  useEffect(() => {
    if (!onCancel) {
      return;
    }
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        onCancel();
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [onCancel]);

  return (
    <div
      role="alertdialog"
      aria-live="assertive"
      aria-label={
        isStepLimit ? "Step Limit confirmation" : "Action confirmation"
      }
      className="mt-2 flex flex-col gap-2 rounded-xl border border-amber-500/30 bg-zinc-900/90 px-3.5 py-2.5 text-sm text-zinc-100"
    >
      <div className="flex items-start justify-between gap-4">
        <div className="min-w-0">
          <p
            dir="auto"
            className="break-words text-xs font-medium text-amber-200"
          >
            {actionLabel}
          </p>
          {reason ? (
            <p dir="auto" className="break-words text-[11px] text-zinc-400">
              {reason}
            </p>
          ) : null}
        </div>
        <div className="flex shrink-0 gap-2">
          <button
            type="button"
            disabled={busy}
            onClick={onCancel}
            className="rounded-lg bg-zinc-800 px-3 py-1 text-xs hover:bg-zinc-700 disabled:opacity-50"
          >
            {resolvedCancel}
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={onConfirm}
            className="rounded-lg bg-amber-600 px-3 py-1 text-xs font-medium hover:bg-amber-500 disabled:opacity-50"
          >
            {resolvedConfirm}
          </button>
        </div>
      </div>
      {errorMessage ? (
        <p role="alert" className="text-[11px] text-red-300">
          {errorMessage}
        </p>
      ) : null}
      <div className="text-[11px] text-zinc-400">
        {isStepLimit
          ? `Say 'continue' or 'stop', press ${hotkeyLabel}, or click a button within ${timeoutSeconds}s (Esc cancels).`
          : `Speak confirmation, press ${hotkeyLabel}, or click Confirm within ${timeoutSeconds}s (Esc cancels). Silence cancels remaining steps.`}
      </div>
    </div>
  );
}
