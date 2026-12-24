import { useState } from "react";
import {
  tccStatusLabel,
  type ShortcutsPackStatus,
  type TccDiagnosticsSnapshot,
  type TccSettingsPane,
  type TccStatus,
} from "../../packages/onboarding/index.ts";

function defaultUiLocale(): "en" | "ar" {
  if (
    typeof navigator !== "undefined" &&
    navigator.language?.toLowerCase().startsWith("ar")
  ) {
    return "ar";
  }
  return "en";
}

function statusBadgeClass(status: TccStatus): string {
  switch (status) {
    case "granted":
      return "bg-emerald-500/15 text-emerald-300 border-emerald-500/30";
    case "restart_required":
    case "needs_reauth":
      return "bg-amber-500/20 text-amber-200 border-amber-500/40";
    case "partial":
      return "bg-sky-500/15 text-sky-200 border-sky-500/30";
    case "denied":
      return "bg-red-500/15 text-red-200 border-red-500/30";
    case "not_determined":
      return "bg-zinc-800 text-zinc-300 border-zinc-700";
  }
}

interface TccDiagnosticsPanelProps {
  tcc: TccDiagnosticsSnapshot;
  busy: boolean;
  onRefresh: () => void;
  onRequest: (pane: TccSettingsPane) => void;
  onOpenPane: (pane: TccSettingsPane) => void;
}

export function TccDiagnosticsPanel({
  tcc,
  busy,
  onRefresh,
  onRequest,
  onOpenPane,
}: TccDiagnosticsPanelProps) {
  const [lang, setLang] = useState<"en" | "ar">(defaultUiLocale);
  return (
    <div className="space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h3 className="text-sm font-semibold text-zinc-100">
            macOS 15 TCC Permissions (6 Required Checks)
          </h3>
          <p className="text-xs text-zinc-400">
            Inspects live permission health without loading WeSpeaker CAM++ or
            spawning the Python Sidecar.
          </p>
        </div>
        <div className="flex items-center gap-2">
          <button
            type="button"
            aria-label={
              lang === "en"
                ? "Switch permission guidance to Arabic"
                : "Switch permission guidance to English"
            }
            onClick={() => setLang((prev) => (prev === "en" ? "ar" : "en"))}
            className="rounded-lg border border-zinc-700 bg-zinc-900 px-2.5 py-1.5 text-[11px] font-medium text-zinc-200 hover:bg-zinc-800"
          >
            {lang === "en" ? "العربية" : "EN"}
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={onRefresh}
            className="rounded-lg border border-zinc-700 bg-zinc-800 px-3 py-1.5 text-xs font-medium text-zinc-100 hover:bg-zinc-700 disabled:opacity-50"
          >
            Re-check Permissions
          </button>
        </div>
      </div>

      {tcc.input_monitoring_restart_required ? (
        <div
          role="alert"
          className="rounded-lg border border-amber-500/40 bg-amber-950/40 px-3 py-2 text-xs text-amber-100"
        >
          <strong>Restart Required for Input Monitoring:</strong> macOS caches
          Input Monitoring at launch. Quit and reopen ULTRON to activate the
          hardware-only Push-to-Talk Hotkey and Confirm Hotkey (
          <code>IOHIDManager</code>), plus the listen-only Physical Input
          Override (<code>CGEventTap</code>).
        </div>
      ) : null}

      {tcc.screen_recording_reauth_required ? (
        <div
          role="alert"
          className="rounded-lg border border-amber-500/40 bg-amber-950/40 px-3 py-2 text-xs text-amber-100"
        >
          <strong>Screen Recording Re-authorization Needed (-3801):</strong>{" "}
          macOS 15 Sequoia requires monthly re-authorization for
          ScreenCaptureKit captures. Open Privacy &amp; Security &gt; Screen
          Recording, re-enable ULTRON, and restart if prompted.
        </div>
      ) : null}

      <div className="space-y-2.5">
        {tcc.permissions.map((perm) => (
          <div
            key={perm.id}
            className="rounded-xl border border-zinc-800 bg-zinc-900/70 p-3.5 space-y-2"
          >
            <div className="flex flex-wrap items-start justify-between gap-2">
              <div className="space-y-0.5 max-w-xl">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="text-xs font-semibold text-zinc-100">
                    {perm.title}
                  </span>
                  <span
                    className={`rounded-full border px-2 py-0.5 text-[10px] font-medium ${statusBadgeClass(perm.status)}`}
                  >
                    {tccStatusLabel(perm.status)}
                  </span>
                  {perm.requires_restart ? (
                    <span className="rounded-full border border-zinc-700 bg-zinc-950 px-2 py-0.5 text-[10px] text-zinc-300">
                      Restart required after grant
                    </span>
                  ) : null}
                </div>
                <p className="text-[11px] text-zinc-400">{perm.summary}</p>
                <p
                  dir={lang === "ar" ? "rtl" : "ltr"}
                  lang={lang}
                  className="text-[11px] text-zinc-300"
                >
                  {lang === "ar" && perm.guidance_ar
                    ? perm.guidance_ar
                    : perm.guidance_en}
                </p>
              </div>

              <div className="flex flex-wrap items-center gap-2">
                {perm.can_request_natively && perm.status !== "granted" ? (
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => onRequest(perm.pane)}
                    className="rounded-lg bg-emerald-500 px-2.5 py-1 text-[11px] font-medium text-zinc-950 hover:bg-emerald-400 disabled:opacity-50"
                  >
                    Request
                  </button>
                ) : null}
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => onOpenPane(perm.pane)}
                  className="rounded-lg border border-zinc-700 bg-zinc-800 px-2.5 py-1 text-[11px] font-medium text-zinc-100 hover:bg-zinc-700 disabled:opacity-50"
                >
                  Open System Settings
                </button>
              </div>
            </div>

            {perm.sub_checks.length > 0 ? (
              <div className="grid gap-2 pt-1 sm:grid-cols-3">
                {perm.sub_checks.map((sub) => (
                  <div
                    key={sub.id}
                    className="rounded-lg border border-zinc-800 bg-zinc-950/60 p-2.5 space-y-1.5"
                  >
                    <div className="flex items-center justify-between gap-2">
                      <span className="text-[11px] font-medium text-zinc-100">
                        {sub.label}
                      </span>
                      <span
                        className={`rounded-full border px-1.5 py-0.5 text-[10px] ${statusBadgeClass(sub.status)}`}
                      >
                        {tccStatusLabel(sub.status)}
                      </span>
                    </div>
                    <p className="text-[10px] text-zinc-400">{sub.detail}</p>
                    <div className="flex flex-wrap gap-1.5">
                      {perm.can_request_natively && sub.status !== "granted" ? (
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => onRequest(sub.pane)}
                          className="rounded border border-emerald-500/40 bg-emerald-950/40 px-2 py-0.5 text-[10px] text-emerald-200 hover:bg-emerald-900/40 disabled:opacity-50"
                        >
                          Request
                        </button>
                      ) : null}
                      <button
                        type="button"
                        disabled={busy}
                        onClick={() => onOpenPane(sub.pane)}
                        className="rounded border border-zinc-700 bg-zinc-900 px-2 py-0.5 text-[10px] text-zinc-200 hover:bg-zinc-800 disabled:opacity-50"
                      >
                        Open Pane
                      </button>
                    </div>
                  </div>
                ))}
              </div>
            ) : null}
          </div>
        ))}
      </div>
    </div>
  );
}

interface ShortcutsPackPanelProps {
  shortcuts: ShortcutsPackStatus;
  busy: boolean;
  onRefresh: () => void;
  onInstallMissing: () => void;
  onReinstallOne: (name: string) => void;
}

export function ShortcutsPackPanel({
  shortcuts,
  busy,
  onRefresh,
  onInstallMissing,
  onReinstallOne,
}: ShortcutsPackPanelProps) {
  const [lang, setLang] = useState<"en" | "ar">(defaultUiLocale);
  return (
    <div className="space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h3 className="text-sm font-semibold text-zinc-100">
            {shortcuts.pack_name} ({shortcuts.installed_count}/
            {shortcuts.total_count} Installed)
          </h3>
          <p className="text-xs text-zinc-400">
            Signed Tier 3 AppIntent shortcuts bundled in{" "}
            <code className="text-zinc-300">{shortcuts.bundled_dir}</code>.
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            aria-label={
              lang === "en"
                ? "Switch shortcut descriptions to Arabic"
                : "Switch shortcut descriptions to English"
            }
            onClick={() => setLang((prev) => (prev === "en" ? "ar" : "en"))}
            className="rounded-lg border border-zinc-700 bg-zinc-900 px-2.5 py-1.5 text-[11px] font-medium text-zinc-200 hover:bg-zinc-800"
          >
            {lang === "en" ? "العربية" : "EN"}
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={onRefresh}
            className="rounded-lg border border-zinc-700 bg-zinc-800 px-3 py-1.5 text-xs font-medium text-zinc-100 hover:bg-zinc-700 disabled:opacity-50"
          >
            Re-check
          </button>
          <button
            type="button"
            disabled={busy || shortcuts.total_count === 0}
            onClick={onInstallMissing}
            className="rounded-lg bg-emerald-500 px-3 py-1.5 text-xs font-medium text-zinc-950 hover:bg-emerald-400 disabled:opacity-50"
          >
            {shortcuts.missing_count > 0
              ? `Install Missing Shortcuts (${shortcuts.missing_count})`
              : "All Installed"}
          </button>
        </div>
      </div>

      {shortcuts.list_error ? (
        <div
          role="alert"
          className="rounded-lg border border-amber-500/40 bg-amber-950/40 px-3 py-2 text-xs text-amber-100"
        >
          {shortcuts.list_error}
        </div>
      ) : null}

      <div className="grid gap-2 sm:grid-cols-2">
        {shortcuts.items.map((item) => (
          <div
            key={item.name}
            className="rounded-xl border border-zinc-800 bg-zinc-900/70 p-3 flex flex-col justify-between gap-2"
          >
            <div className="space-y-1">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="text-xs font-semibold text-zinc-100">
                  {item.name}
                </span>
                <div className="flex items-center gap-1.5">
                  <span
                    className={`rounded-full px-1.5 py-0.5 text-[10px] font-medium ${
                      item.risk === "sensitive"
                        ? "bg-amber-500/15 text-amber-300"
                        : "bg-zinc-800 text-zinc-300"
                    }`}
                  >
                    {item.risk === "sensitive" ? "Sensitive" : "Safe"}
                  </span>
                  <span
                    className={`rounded-full px-1.5 py-0.5 text-[10px] font-medium ${
                      item.installed
                        ? "bg-emerald-500/15 text-emerald-300"
                        : "bg-red-500/15 text-red-200"
                    }`}
                  >
                    {item.installed ? "Installed" : "Missing"}
                  </span>
                </div>
              </div>
              <p
                dir={lang === "ar" ? "rtl" : "ltr"}
                lang={lang}
                className="text-[11px] text-zinc-400"
              >
                {lang === "ar" && item.description_ar
                  ? item.description_ar
                  : item.description_en}
              </p>
            </div>

            <div className="flex items-center justify-between text-[10px] text-zinc-500">
              <span className="truncate">{item.file}</span>
              <button
                type="button"
                disabled={busy || !item.bundled_available}
                onClick={() => onReinstallOne(item.name)}
                className="shrink-0 rounded border border-zinc-700 bg-zinc-800 px-2 py-0.5 text-[10px] font-medium text-zinc-200 hover:bg-zinc-700 disabled:opacity-40"
              >
                {item.installed ? "Re-install" : "Install"}
              </button>
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}
