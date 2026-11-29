import { useUltronState } from "../../hooks/useUltronState";

export function HudOverlay() {
  const { status } = useUltronState();

  return (
    <div className="flex h-screen w-screen items-center justify-center bg-transparent">
      <div className="rounded-2xl border border-white/10 bg-zinc-950/85 px-5 py-3 text-sm text-zinc-100 backdrop-blur-md">
        <span>ULTRON: {status}</span>
      </div>
    </div>
  );
}
