import { useUltronState } from "../../hooks/useUltronState";
import type { HudStatus } from "../../packages/hud/index.ts";

const STATUS_BADGE: Record<HudStatus, string> = {
  standby: "Standby",
  listening: "Listening",
  thinking: "Thinking",
  acting: "Acting",
  paused: "Paused",
};

export function HudOverlay() {
  const { status, transcript, detail, visible, notice } = useUltronState();

  if (!visible) {
    return null;
  }

  return (
    <div className="flex h-screen w-screen items-center justify-center bg-transparent">
      <div className="w-[480px] rounded-2xl border border-white/10 bg-zinc-950/90 px-5 py-3 text-sm text-zinc-100 shadow-2xl backdrop-blur-md">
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
        {notice ? (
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
