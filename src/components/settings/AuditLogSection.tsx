import { useEffect, useState } from "react";

import {
  createDefaultMemorySettingsSnapshot,
  createEmptyAuditLogPage,
  normalizeAuditLogQuery,
  validateAuditPurge,
  validateMemorySettingsConfig,
  type AuditLogPage,
  type MemorySettingsSnapshot,
} from "../../packages/settings/index.ts";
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
  const [memorySettings, setMemorySettings] = useState<MemorySettingsSnapshot>(
    createDefaultMemorySettingsSnapshot
  );
  const [auditPage, setAuditPage] = useState<AuditLogPage>(
    createEmptyAuditLogPage
  );
  const [search, setSearch] = useState("");
  const [outcome, setOutcome] = useState("");
  const [voiceprintStatus, setVoiceprintStatus] = useState("");
  const [startDate, setStartDate] = useState("");
  const [endDate, setEndDate] = useState("");

  useEffect(() => {
    let active = true;
    void (async () => {
      const [loadedMem, loadedAudit] = await Promise.all([
        client
          .getMemorySettings()
          .catch(() => createDefaultMemorySettingsSnapshot()),
        client
          .queryAuditLogs({ limit: 100 })
          .catch(() => createEmptyAuditLogPage()),
      ]);
      if (!active) {
        return;
      }
      setMemorySettings(loadedMem);
      setAuditPage(loadedAudit);
    })();
    return () => {
      active = false;
    };
  }, [client]);

  const refreshAuditLogs = async () => {
    const query = normalizeAuditLogQuery({
      search,
      outcome,
      voiceprint_status: voiceprintStatus,
      start_at: startDate,
      end_at: endDate,
      limit: 100,
    });
    const page = await client.queryAuditLogs(query);
    setAuditPage(page);
  };

  const handleSaveTimeout = () => {
    const check = validateMemorySettingsConfig(memorySettings);
    if (!check.valid) {
      onFeedback(null, check.error ?? "Invalid session memory settings.");
      return;
    }
    void onBusyAction(async () => {
      const saved = await client.updateMemorySettings(memorySettings);
      setMemorySettings(saved);
      onFeedback(
        `Saved Session Memory idle timeout (${saved.session_timeout_seconds}s).`,
        null
      );
    });
  };

  const handlePurge = (scope: "all" | "date_range") => {
    const req =
      scope === "all"
        ? { scope: "all" as const }
        : {
            scope: "date_range" as const,
            start_at: startDate,
            end_at: endDate,
          };
    const check = validateAuditPurge(req);
    if (!check.valid) {
      onFeedback(null, check.error ?? "Invalid audit purge request.");
      return;
    }
    void onBusyAction(async () => {
      const res = await client.purgeAuditLogs(req);
      await refreshAuditLogs();
      onFeedback(
        `Purged ${res.deleted} Audit Log ${res.deleted === 1 ? "entry" : "entries"} (${res.scope === "all" ? "complete purge" : "date range"}).`,
        null
      );
    });
  };

  return (
    <>
      <section className="space-y-3">
        <div>
          <h2 className="text-sm font-semibold text-zinc-200">
            Session Memory &amp; Idle Timeout
          </h2>
          <p className="text-xs text-zinc-400">
            Retains short-term conversational context in SQLite so follow-up
            Commands resolve references, then clears automatically after
            inactivity (default 300s / 5 minutes).
          </p>
        </div>

        <div className="rounded-xl border border-zinc-800 bg-zinc-900/70 p-4 flex flex-wrap items-end gap-3">
          <label className="flex flex-col gap-1 text-xs text-zinc-300">
            <span>Idle Timeout (seconds)</span>
            <input
              type="number"
              min={0}
              max={86400}
              value={memorySettings.session_timeout_seconds}
              onChange={(event) => {
                const parsed = Number.parseInt(event.target.value || "0", 10);
                setMemorySettings({
                  session_timeout_seconds: Number.isNaN(parsed) ? 0 : parsed,
                });
              }}
              className="w-36 rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
            />
          </label>

          <button
            type="button"
            disabled={busy}
            onClick={handleSaveTimeout}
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
              placeholder="Search text or tool..."
              value={search}
              onChange={(event) => setSearch(event.target.value)}
              className="sm:col-span-2 rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
            />
            <select
              value={outcome}
              onChange={(event) => setOutcome(event.target.value)}
              className="rounded-lg border border-zinc-700 bg-zinc-950 px-2.5 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
            >
              <option value="">All Outcomes</option>
              <option value="success">success</option>
              <option value="clarifying_question">clarifying_question</option>
              <option value="rejected">rejected</option>
              <option value="timed_out">timed_out</option>
              <option value="category_locked">category_locked</option>
              <option value="aborted">aborted</option>
              <option value="error">error</option>
            </select>
            <select
              value={voiceprintStatus}
              onChange={(event) => setVoiceprintStatus(event.target.value)}
              className="rounded-lg border border-zinc-700 bg-zinc-950 px-2.5 py-2 text-xs text-zinc-100 outline-none focus:border-emerald-400"
            >
              <option value="">All Voiceprints</option>
              <option value="verified_standard">verified_standard</option>
              <option value="verified_strict">verified_strict</option>
              <option value="ptt_bypass">ptt_bypass</option>
              <option value="failed">failed</option>
              <option value="unenrolled">unenrolled</option>
              <option value="unknown">unknown</option>
              <option value="text_ipc">text_ipc</option>
            </select>
            <button
              type="button"
              disabled={busy}
              onClick={() =>
                void onBusyAction(async () => {
                  await refreshAuditLogs();
                  onFeedback(null, null);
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
                  value={startDate}
                  onChange={(event) => setStartDate(event.target.value)}
                  className="rounded border border-zinc-700 bg-zinc-950 px-2 py-1 text-xs text-zinc-100"
                />
              </label>
              <label className="flex items-center gap-1.5 text-zinc-400">
                <span>To</span>
                <input
                  type="date"
                  value={endDate}
                  onChange={(event) => setEndDate(event.target.value)}
                  className="rounded border border-zinc-700 bg-zinc-950 px-2 py-1 text-xs text-zinc-100"
                />
              </label>
              <button
                type="button"
                disabled={busy || (!startDate && !endDate)}
                onClick={() => handlePurge("date_range")}
                className="rounded-lg border border-amber-500/40 bg-amber-950/30 px-2.5 py-1 text-xs font-medium text-amber-200 hover:bg-amber-900/40 disabled:opacity-50"
              >
                Purge Range
              </button>
            </div>

            <button
              type="button"
              disabled={busy || auditPage.total_count === 0}
              onClick={() => handlePurge("all")}
              className="rounded-lg border border-red-500/40 bg-red-950/40 px-2.5 py-1 text-xs font-medium text-red-200 hover:bg-red-900/50 disabled:opacity-50"
            >
              Purge All ({auditPage.total_count})
            </button>
          </div>

          <div className="max-h-64 overflow-y-auto rounded-lg border border-zinc-800 bg-zinc-950/70 divide-y divide-zinc-800/80 text-xs">
            {auditPage.entries.length === 0 ? (
              <div className="px-3 py-4 text-center text-zinc-500">
                No matching Audit Log entries.
              </div>
            ) : (
              auditPage.entries.map((entry) => (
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
                  <div className="font-medium text-zinc-100">
                    {entry.command_text}
                  </div>
                  {entry.reply_text ? (
                    <div className="text-[11px] text-zinc-400">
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
