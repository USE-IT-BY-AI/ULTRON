import {
  AUDIT_OUTCOME_OPTIONS,
  AUDIT_VOICEPRINT_OPTIONS,
  DEFAULT_SESSION_TIMEOUT_SECONDS,
  MAX_SESSION_TIMEOUT_SECONDS,
  MIN_SESSION_TIMEOUT_SECONDS,
  buildDefaultAuditLogPage,
  buildDefaultMemorySettingsSnapshot,
  normalizeAuditQuery,
  validateAuditPurgeRequest,
  validateMemorySettings,
  type AuditLogPage,
  type AuditPurgeResult,
  type MemorySettingsSnapshot,
} from "./lib/auditModel.ts";
import type { SettingsClient } from "./bridge.ts";

export {
  AUDIT_OUTCOME_OPTIONS,
  AUDIT_VOICEPRINT_OPTIONS,
  DEFAULT_SESSION_TIMEOUT_SECONDS,
  MAX_SESSION_TIMEOUT_SECONDS,
  MIN_SESSION_TIMEOUT_SECONDS,
};

export interface AuditFilterDraft {
  readonly search: string;
  readonly outcome: string;
  readonly voiceprint_status: string;
  readonly start_at: string;
  readonly end_at: string;
}

export interface AuditWorkspaceState {
  readonly memory: MemorySettingsSnapshot;
  readonly filters: AuditFilterDraft;
  readonly page: AuditLogPage;
  readonly canPurgeRange: boolean;
}

export interface AuditActionFeedback {
  readonly ok: boolean;
  readonly statusMessage: string | null;
  readonly errorMessage: string | null;
}

export interface AuditWorkspaceController {
  getState(): AuditWorkspaceState;
  subscribe(listener: (state: AuditWorkspaceState) => void): () => void;
  hydrate(): Promise<AuditWorkspaceState>;
  setTimeoutDraft(seconds: number): AuditWorkspaceState;
  saveTimeout(): Promise<AuditActionFeedback>;
  updateFilters(patch: Partial<AuditFilterDraft>): AuditWorkspaceState;
  refresh(): Promise<AuditActionFeedback>;
  purgeRange(): Promise<
    AuditActionFeedback & { result: AuditPurgeResult | null }
  >;
  purgeAll(): Promise<
    AuditActionFeedback & { result: AuditPurgeResult | null }
  >;
}

/** Creates a stateful controller managing Session Memory timeout & Owner Audit Log search/filter/purge. */
export function createAuditWorkspaceController(
  client: Pick<
    SettingsClient,
    | "getMemorySettings"
    | "updateMemorySettings"
    | "queryAuditLogs"
    | "purgeAuditLogs"
  >
): AuditWorkspaceController {
  let state: AuditWorkspaceState = {
    memory: buildDefaultMemorySettingsSnapshot(),
    filters: {
      search: "",
      outcome: "",
      voiceprint_status: "",
      start_at: "",
      end_at: "",
    },
    page: buildDefaultAuditLogPage(),
    canPurgeRange: false,
  };
  const listeners = new Set<(next: AuditWorkspaceState) => void>();

  const emit = (next: AuditWorkspaceState): AuditWorkspaceState => {
    state = next;
    for (const listener of listeners) {
      listener(state);
    }
    return state;
  };

  const buildActiveQuery = () =>
    normalizeAuditQuery({
      search: state.filters.search,
      outcome: state.filters.outcome,
      voiceprint_status: state.filters.voiceprint_status,
      start_at: state.filters.start_at,
      end_at: state.filters.end_at,
      limit: 100,
    });

  return {
    getState() {
      return state;
    },

    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },

    async hydrate() {
      const [memory, page] = await Promise.all([
        client
          .getMemorySettings()
          .catch(() => buildDefaultMemorySettingsSnapshot()),
        client
          .queryAuditLogs({ limit: 100 })
          .catch(() => buildDefaultAuditLogPage()),
      ]);
      return emit({
        ...state,
        memory,
        page,
      });
    },

    setTimeoutDraft(seconds) {
      return emit({
        ...state,
        memory: { session_timeout_seconds: seconds },
      });
    },

    async saveTimeout() {
      const check = validateMemorySettings(state.memory);
      if (!check.valid || !check.normalized) {
        return {
          ok: false,
          statusMessage: null,
          errorMessage: check.error ?? "Invalid session memory settings.",
        };
      }
      const saved = await client.updateMemorySettings(check.normalized);
      emit({ ...state, memory: saved });
      return {
        ok: true,
        statusMessage: `Saved Session Memory idle timeout (${saved.session_timeout_seconds}s).`,
        errorMessage: null,
      };
    },

    updateFilters(patch) {
      const filters: AuditFilterDraft = {
        ...state.filters,
        ...patch,
      };
      const canPurgeRange = Boolean(
        filters.start_at.trim() || filters.end_at.trim()
      );
      return emit({
        ...state,
        filters,
        canPurgeRange,
      });
    },

    async refresh() {
      const page = await client.queryAuditLogs(buildActiveQuery());
      emit({ ...state, page });
      return { ok: true, statusMessage: null, errorMessage: null };
    },

    async purgeRange() {
      const check = validateAuditPurgeRequest({
        scope: "date_range",
        start_at: state.filters.start_at,
        end_at: state.filters.end_at,
      });
      if (!check.valid || !check.normalized) {
        return {
          ok: false,
          statusMessage: null,
          errorMessage: check.error ?? "Invalid date-range purge request.",
          result: null,
        };
      }
      const res = await client.purgeAuditLogs(check.normalized);
      const page = await client.queryAuditLogs(buildActiveQuery());
      emit({ ...state, page });
      return {
        ok: true,
        statusMessage: `Purged ${res.deleted} Audit Log ${res.deleted === 1 ? "entry" : "entries"} (date range).`,
        errorMessage: null,
        result: res,
      };
    },

    async purgeAll() {
      const res = await client.purgeAuditLogs({ scope: "all" });
      const page = await client.queryAuditLogs(buildActiveQuery());
      emit({ ...state, page });
      return {
        ok: true,
        statusMessage: `Purged ${res.deleted} Audit Log ${res.deleted === 1 ? "entry" : "entries"} (complete purge).`,
        errorMessage: null,
        result: res,
      };
    },
  };
}
