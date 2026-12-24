import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useUltronState } from "../../hooks/useUltronState";
import type { HudStatus } from "../../packages/hud/index.ts";
import { submitHudConfirmation } from "../../packages/hud/bridge.ts";
import { ConfirmationPrompt } from "../confirmation/ConfirmationPrompt";

const STATUS_BADGE: Record<HudStatus, string> = {
  standby: "Standby",
  listening: "Listening",
  thinking: "Thinking",
  acting: "Acting",
  confirming: "Confirming",
  paused: "Paused",
};

export function HudOverlay() {
  const { status, transcript, detail, visible, notice, confirmation } =
    useUltronState();
  const [confirmBusy, setConfirmBusy] = useState(false);
  const [confirmError, setConfirmError] = useState<string | null>(null);
  const inFlightActionRef = useRef<string | null>(null);

  useEffect(() => {
    inFlightActionRef.current = null;
    setConfirmBusy(false);
    setConfirmError(null);
  }, [confirmation?.action_id]);

  if (!visible) {
    return null;
  }

  const handleConfirmationDecision = (approved: boolean) => {
    if (!confirmation || inFlightActionRef.current === confirmation.action_id) {
      return;
    }
    const actionId = confirmation.action_id;
    inFlightActionRef.current = actionId;
    setConfirmBusy(true);
    setConfirmError(null);
    void submitHudConfirmation(
      (command, args) => invoke(command, args),
      actionId,
      approved
    ).catch((err) => {
      if (inFlightActionRef.current === actionId) {
        inFlightActionRef.current = null;
        setConfirmBusy(false);
        setConfirmError(
          err instanceof Error
            ? err.message
            : "Failed to send confirmation decision."
        );
      }
    });
  };

  return (
    <div className="flex h-screen w-screen items-center justify-center bg-transparent p-1.5">
      <div className="max-h-[calc(100vh-12px)] w-[480px] overflow-y-auto rounded-2xl border border-white/10 bg-zinc-950/90 px-5 py-3 text-sm text-zinc-100 shadow-2xl backdrop-blur-md">
        <div className="flex items-center justify-between gap-3">
          <span className="font-semibold tracking-wide text-zinc-100">
            ULTRON
          </span>
          <span className="rounded-full bg-white/10 px-2.5 py-0.5 text-xs font-medium text-emerald-300">
            {STATUS_BADGE[status]}
          </span>
        </div>
        {transcript ? (
          <p dir="auto" className="mt-1.5 truncate text-xs text-zinc-400">
            {transcript}
          </p>
        ) : null}
        {detail ? (
          <p dir="auto" className="mt-1 line-clamp-2 text-xs text-zinc-200">
            {detail}
          </p>
        ) : null}
        {status === "confirming" && confirmation ? (
          <ConfirmationPrompt
            actionLabel={confirmation.action_label}
            reason={confirmation.reason}
            touchIdRequired={confirmation.touch_id_required}
            promptKind={confirmation.prompt_kind}
            confirmLabel={confirmation.confirm_label}
            cancelLabel={confirmation.cancel_label}
            timeoutMs={confirmation.timeout_ms}
            confirmHotkey={confirmation.confirm_hotkey}
            busy={confirmBusy}
            errorMessage={confirmError}
            onConfirm={() => handleConfirmationDecision(true)}
            onCancel={() => handleConfirmationDecision(false)}
          />
        ) : null}
        {notice?.trim() ? (
          <p
            dir="auto"
            className="mt-1.5 rounded-lg border border-amber-500/30 bg-amber-950/40 px-2.5 py-1 text-xs text-amber-200"
          >
            {notice}
          </p>
        ) : null}
      </div>
    </div>
  );
}
