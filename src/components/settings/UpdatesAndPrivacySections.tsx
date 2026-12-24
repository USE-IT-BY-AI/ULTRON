import type {
  PrivacySettingsSnapshot,
  ScrubbedCrashReport,
  UpdateStatusSnapshot,
} from "../../packages/settings/updates.ts";

interface UpdatesSectionProps {
  readonly status: UpdateStatusSnapshot;
  readonly busy: boolean;
  readonly onCheck: () => void;
  readonly onApproveInstall: (version: string) => void;
  readonly onDismiss: () => void;
}

export function UpdatesSection({
  status,
  busy,
  onCheck,
  onApproveInstall,
  onDismiss,
}: UpdatesSectionProps) {
  const pending = status.available_update;

  return (
    <section id="updates" className="space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h2 className="text-sm font-semibold text-zinc-200">
            Signed Updates (Owner Approval Required)
          </h2>
          <p className="text-xs text-zinc-400">
            Current version:{" "}
            <span className="font-mono text-zinc-200">
              v{status.current_version}
            </span>
            . Silent auto-install is permanently disabled; every signed release
            requires your explicit approval before downloading or installing.
          </p>
        </div>
        <button
          type="button"
          disabled={busy || status.state === "installing"}
          onClick={onCheck}
          className="shrink-0 rounded-lg border border-zinc-700 bg-zinc-800 px-3 py-1.5 text-xs font-medium text-zinc-100 hover:bg-zinc-700 disabled:opacity-50"
        >
          Check for Updates
        </button>
      </div>

      <div className="rounded-xl border border-zinc-800 bg-zinc-900/70 p-4 space-y-3 text-xs">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span
            role={status.state === "error" ? "alert" : "status"}
            className="text-zinc-200"
          >
            {status.message}
          </span>
          <span
            className={`rounded-full px-2 py-0.5 text-[10px] font-medium ${
              status.state === "available"
                ? "bg-amber-500/15 text-amber-300"
                : status.state === "installed" || status.state === "up_to_date"
                  ? "bg-emerald-500/15 text-emerald-300"
                  : status.state === "error"
                    ? "bg-red-500/15 text-red-300"
                    : "bg-zinc-800 text-zinc-300"
            }`}
          >
            {status.state.replace(/_/g, " ")}
          </span>
        </div>

        {status.state === "available" && pending ? (
          <div className="rounded-lg border border-amber-500/30 bg-amber-950/20 p-3 space-y-2">
            <div className="font-semibold text-amber-200">
              ULTRON v{pending.version} Ready for Approval
            </div>
            {pending.body ? (
              <p dir="auto" className="whitespace-pre-wrap text-zinc-300">
                {pending.body}
              </p>
            ) : null}
            <div className="flex flex-wrap items-center gap-2 pt-1">
              <button
                type="button"
                disabled={busy}
                onClick={() => onApproveInstall(pending.version)}
                className="rounded-lg bg-emerald-500 px-3 py-1.5 text-xs font-medium text-zinc-950 hover:bg-emerald-400 disabled:opacity-50"
              >
                Approve &amp; Install v{pending.version}
              </button>
              <button
                type="button"
                disabled={busy}
                onClick={onDismiss}
                className="rounded-lg border border-zinc-700 bg-zinc-800 px-3 py-1.5 text-xs font-medium text-zinc-200 hover:bg-zinc-700 disabled:opacity-50"
              >
                Dismiss
              </button>
            </div>
          </div>
        ) : null}
      </div>
    </section>
  );
}

interface PrivacyTelemetrySectionProps {
  readonly privacy: PrivacySettingsSnapshot;
  readonly previewReport: ScrubbedCrashReport | null;
  readonly busy: boolean;
  readonly onToggleCrashReporting: (enabled: boolean) => void;
  readonly onPreviewReport: () => void;
}

export function PrivacyTelemetrySection({
  privacy,
  previewReport,
  busy,
  onToggleCrashReporting,
  onPreviewReport,
}: PrivacyTelemetrySectionProps) {
  return (
    <section id="privacy" className="space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h2 className="text-sm font-semibold text-zinc-200">
            Privacy, Zero Telemetry &amp; Opt-In Crash Reporting
          </h2>
          <p className="text-xs text-zinc-400">
            ULTRON collects zero usage analytics or telemetry by default.
            Optional crash reports are strictly opt-in and scrub Command text,
            screen content, file names/paths, and API keys locally before
            leaving your Mac.
          </p>
        </div>
        <span className="rounded-full bg-emerald-500/15 px-2.5 py-0.5 text-[10px] font-medium text-emerald-300">
          Default Telemetry: Off
        </span>
      </div>

      <div className="rounded-xl border border-zinc-800 bg-zinc-900/70 p-4 space-y-3 text-xs">
        <label className="flex items-start justify-between gap-3 rounded-lg border border-zinc-800 bg-zinc-950/60 px-3 py-2.5">
          <div>
            <div className="font-medium text-zinc-100">
              Enable Opt-In Scrubbed Crash Reporting
            </div>
            <div className="text-[11px] text-zinc-400">
              Off by default. Strips spoken Commands, transcripts, screenshots,
              screen text, file names, user paths, and API keys.
            </div>
          </div>
          <input
            type="checkbox"
            disabled={busy}
            checked={privacy.crash_reporting_enabled}
            onChange={(event) => onToggleCrashReporting(event.target.checked)}
            className="mt-1 h-4 w-4 accent-emerald-500"
          />
        </label>

        <div className="flex items-center justify-between gap-2">
          <span className="text-[11px] text-zinc-400">
            Inspect a sample scrubbed report to verify exactly what is kept and
            removed.
          </span>
          <button
            type="button"
            disabled={busy}
            onClick={onPreviewReport}
            className="shrink-0 rounded-lg border border-zinc-700 bg-zinc-800 px-3 py-1.5 text-xs font-medium text-zinc-100 hover:bg-zinc-700 disabled:opacity-50"
          >
            Preview Scrubbed Report
          </button>
        </div>

        {previewReport ? (
          <pre className="max-h-52 overflow-auto rounded-lg border border-zinc-800 bg-zinc-950 p-3 font-mono text-[11px] text-zinc-300">
            {JSON.stringify(previewReport, null, 2)}
          </pre>
        ) : null}
      </div>
    </section>
  );
}
