import { useEffect, useMemo, useRef, useState } from "react";

import {
  AUDIT_OUTCOME_OPTIONS,
  AUDIT_VOICEPRINT_OPTIONS,
  MAX_SESSION_TIMEOUT_SECONDS,
  MIN_SESSION_TIMEOUT_SECONDS,
  createAuditWorkspaceController,
  type AuditActionFeedback,
  type AuditWorkspaceState,
} from "../../packages/settings/audit.ts";
import type { SettingsClient } from "../../packages/settings/bridge.ts";

interface AuditLogSectionProps {
  client: SettingsClient;
  busy: boolean;
  onBusyAction: (action: () => Promise<void>) => Promise<void>;
  onFeedback: (status: string | null, error: string | null) => void;
}

export function AuditLogSection({
  client,
  busy,
  onBusyAction,
  onFeedback,
}: AuditLogSectionProps) {
  const controller = useMemo(
    () => createAuditWorkspaceController(client),
    [client]
  );
  const [view, setView] = useState<AuditWorkspaceState>(() =>
    controller.getState()
  );
  const [confirmPurgeAll, setConfirmPurgeAll] = useState(false);
  const onFeedbackRef = useRef(onFeedback);
  onFeedbackRef.current = onFeedback;

  useEffect(() => {
    const unsubscribe = controller.subscribe((next) => {
      setView(next);
      if (next.errorMessage) {
        onFeedbackRef.current(null, next.errorMessage);
      }
    });
    void controller.hydrate();
    return unsubscribe;
  }, [controller]);

  const applyFeedback = (feedback: AuditActionFeedback) => {
    onFeedback(feedback.statusMessage, feedback.errorMessage);
  };

  return (
    <>
      <section className="space-y-3">
        <div>
          <h2 className="text-sm font-semibold text-zinc-200">
            Session Memory &amp; Idle Timeout
          </h2>
          <p className="text-xs text-zinc-400">
            Retains short-term Session Memory in SQLite so follow-up Commands
            resolve references, then clears automatically after inactivity
            (default 300s / 5 minutes).
          </p>
        </div>

        <div className="rounded-xl border border-zinc-800 bg-zinc-900/70 p-4 flex flex-wrap items-end gap-3">
          <label className="flex flex-col gap-1 text-xs text-zinc-300">
            <span>Idle Timeout (seconds)</span>
            <input
              type="number"
              min={MIN_SESSION_TIMEOUT_SECONDS}
              max={MAX_SESSION_TIMEOUT_SECONDS}
              value={view.memory.session_timeout_seconds}
              onChange={(event) => {
                const parsed = Number.parseInt(event.target.value || "0", 10);
                controller.setTimeoutDraft(Number.isNaN(parsed) ? 0 : parsed);
              }}
              className="w-36 rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
            />
          </label>

          <button
            type="button"
            disabled={busy}
            onClick={() =>
              void onBusyAction(async () => {
                applyFeedback(await controller.saveTimeout());
              })
            }
            className="rounded-lg bg-emerald-500 px-3 py-2 text-xs font-medium text-zinc-950 hover:bg-emerald-400 disabled:opacity-50"
          >
            Save Timeout
          </button>
        </div>
      </section>

      <section className="space-y-3">
        <div>
          <h2 className="text-sm font-semibold text-zinc-200">
            Owner-Purgeable Audit Log (Text Only)
          </h2>
          <p className="text-xs text-zinc-400">
            Append-only for ULTRON. Records Commands, Voiceprint verification
            status, Tier/Tool/action, and outcomes strictly as text (no raw
            audio, screenshots, passwords, or API keys).
          </p>
        </div>

        <div className="rounded-xl border border-zinc-800 bg-zinc-900/70 p-4 space-y-3">
          <div className="grid gap-2 sm:grid-cols-5">
            <input
              type="text"
              dir="auto"
              aria-label="Search Audit Log"
              placeholder="Search text or tool..."
              value={view.filters.search}
              onChange={(event) =>
                controller.updateFilters({ search: event.target.value })
              }
              className="sm:col-span-2 rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
            />
            <select
              aria-label="Filter by outcome"
              value={view.filters.outcome}
              onChange={(event) =>
                controller.updateFilters({ outcome: event.target.value })
              }
              className="rounded-lg border border-zinc-700 bg-zinc-950 px-2.5 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
            >
              <option value="">All Outcomes</option>
              {AUDIT_OUTCOME_OPTIONS.map((opt) => (
                <option key={opt} value={opt}>
                  {opt}
                </option>
              ))}
            </select>
            <select
              aria-label="Filter by Voiceprint status"
              value={view.filters.voiceprint_status}
              onChange={(event) =>
                controller.updateFilters({
                  voiceprint_status: event.target.value,
                })
              }
              className="rounded-lg border border-zinc-700 bg-zinc-950 px-2.5 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
            >
              <option value="">All Voiceprints</option>
              {AUDIT_VOICEPRINT_OPTIONS.map((opt) => (
                <option key={opt} value={opt}>
                  {opt}
                </option>
              ))}
            </select>
            <button
              type="button"
              disabled={busy}
              onClick={() =>
                void onBusyAction(async () => {
                  applyFeedback(await controller.refresh());
                })
              }
              className="rounded-lg bg-zinc-800 border border-zinc-700 px-3 py-2 text-xs font-medium text-zinc-100 hover:bg-zinc-700 disabled:opacity-50"
            >
              Search / Refresh
            </button>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
            <div className="flex flex-wrap items-center gap-2">
              <label className="flex items-center gap-1.5 text-zinc-400">
                <span>From</span>
                <input
                  type="date"
                  value={view.filters.start_at}
                  onChange={(event) =>
                    controller.updateFilters({ start_at: event.target.value })
                  }
                  className="rounded border border-zinc-700 bg-zinc-950 px-2 py-1 text-xs text-zinc-100"
                />
              </label>
              <label className="flex items-center gap-1.5 text-zinc-400">
                <span>To</span>
                <input
                  type="date"
                  value={view.filters.end_at}
                  onChange={(event) =>
                    controller.updateFilters({ end_at: event.target.value })
                  }
                  className="rounded border border-zinc-700 bg-zinc-950 px-2 py-1 text-xs text-zinc-100"
                />
              </label>
              <button
                type="button"
                disabled={busy || !view.canPurgeRange}
                onClick={() =>
                  void onBusyAction(async () => {
                    applyFeedback(await controller.purgeRange());
                  })
                }
                className="rounded-lg border border-amber-500/40 bg-amber-950/30 px-2.5 py-1 text-xs font-medium text-amber-200 hover:bg-amber-900/40 disabled:opacity-50"
              >
                Purge Range
              </button>
            </div>

            {confirmPurgeAll ? (
              <div className="flex items-center gap-1.5">
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => {
                    setConfirmPurgeAll(false);
                    void onBusyAction(async () => {
                      applyFeedback(await controller.purgeAll());
                    });
                  }}
                  className="rounded-lg border border-red-500/60 bg-red-700 px-2.5 py-1 text-xs font-medium text-white hover:bg-red-600 disabled:opacity-50"
                >
                  Confirm Purge All
                </button>
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => setConfirmPurgeAll(false)}
                  className="rounded-lg border border-zinc-700 bg-zinc-800 px-2 py-1 text-xs text-zinc-200 hover:bg-zinc-700 disabled:opacity-50"
                >
                  Cancel
                </button>
              </div>
            ) : (
              <button
                type="button"
                disabled={busy}
                onClick={() => setConfirmPurgeAll(true)}
                className="rounded-lg border border-red-500/40 bg-red-950/40 px-2.5 py-1 text-xs font-medium text-red-200 hover:bg-red-900/50 disabled:opacity-50"
              >
                Purge All Logs
              </button>
            )}
          </div>

          <div className="max-h-64 overflow-y-auto rounded-lg border border-zinc-800 bg-zinc-950/70 divide-y divide-zinc-800/80 text-xs">
            {view.page.entries.length === 0 ? (
              <div className="px-3 py-4 text-center text-zinc-500">
                No matching Audit Log entries.
              </div>
            ) : (
              view.page.entries.map((entry) => (
                <div key={entry.id} className="px-3 py-2 space-y-1">
                  <div className="flex flex-wrap items-center justify-between gap-2 text-[11px] text-zinc-400">
                    <span>{entry.created_at}</span>
                    <span>
                      {entry.voiceprint_status}
                      {entry.tool_name
                        ? ` · T${entry.tool_tier ?? "?"} ${entry.tool_name}`
                        : ` · ${entry.action}`}{" "}
                      · {entry.outcome}
                    </span>
                  </div>
                  <div dir="auto" className="font-medium text-zinc-100">
                    {entry.command_text}
                  </div>
                  {entry.reply_text ? (
                    <div dir="auto" className="text-[11px] text-zinc-400">
                      {entry.reply_text}
                    </div>
                  ) : null}
                </div>
              ))
            )}
          </div>
        </div>
      </section>
    </>
  );
}
