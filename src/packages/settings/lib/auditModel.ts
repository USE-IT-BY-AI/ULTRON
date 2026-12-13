export const DEFAULT_SESSION_TIMEOUT_SECONDS = 300;
export const MIN_SESSION_TIMEOUT_SECONDS = 1;
export const MAX_SESSION_TIMEOUT_SECONDS = 86_400;

export const AUDIT_OUTCOME_OPTIONS = [
  "success",
  "clarifying_question",
  "rejected",
  "timed_out",
  "category_locked",
  "aborted",
  "error",
] as const;

export const AUDIT_VOICEPRINT_OPTIONS = [
  "verified_standard",
  "verified_strict",
  "ptt_bypass",
  "failed",
  "unenrolled",
  "unknown",
  "text_ipc",
] as const;

export type AuditOutcomeOption = (typeof AUDIT_OUTCOME_OPTIONS)[number];
export type AuditVoiceprintOption = (typeof AUDIT_VOICEPRINT_OPTIONS)[number];
export type AuditPurgeScope = "all" | "date_range";

export interface MemorySettingsSnapshot {
  readonly session_timeout_seconds: number;
}

export interface AuditDateRange {
  readonly start_at?: string;
  readonly end_at?: string;
}

export interface AuditLogEntry {
  readonly id: number;
  readonly created_at: string;
  readonly created_at_ms: number;
  readonly cmd_id: string;
  readonly command_text: string;
  readonly voiceprint_status: string;
  readonly voiceprint_score: number | null;
  readonly handled_by: string;
  readonly action: string;
  readonly tool_tier: number | null;
  readonly tool_name: string | null;
  readonly action_summary: string | null;
  readonly outcome: string;
  readonly reply_text: string;
  readonly error_code: string | null;
}

export interface AuditLogQuery extends AuditDateRange {
  readonly search?: string;
  readonly outcome?: string;
  readonly voiceprint_status?: string;
  readonly tool_name?: string;
  readonly limit?: number;
  readonly offset?: number;
}

export interface AuditLogPage {
  readonly entries: readonly AuditLogEntry[];
  readonly total_count: number;
}

export interface AuditPurgeRequest extends AuditDateRange {
  readonly scope: AuditPurgeScope;
}

export interface AuditPurgeResult {
  readonly scope: AuditPurgeScope;
  readonly deleted: number;
}

export function buildDefaultMemorySettingsSnapshot(): MemorySettingsSnapshot {
  return {
    session_timeout_seconds: DEFAULT_SESSION_TIMEOUT_SECONDS,
  };
}

export function validateMemorySettings(memory: MemorySettingsSnapshot): {
  valid: boolean;
  error: string | null;
  normalized: MemorySettingsSnapshot | null;
} {
  const raw = memory?.session_timeout_seconds;
  if (
    typeof raw !== "number" ||
    !Number.isFinite(raw) ||
    !Number.isInteger(raw)
  ) {
    return {
      valid: false,
      error: "Session timeout must be a whole number of seconds.",
      normalized: null,
    };
  }
  if (raw < MIN_SESSION_TIMEOUT_SECONDS || raw > MAX_SESSION_TIMEOUT_SECONDS) {
    return {
      valid: false,
      error: `Session timeout must be between ${MIN_SESSION_TIMEOUT_SECONDS} and ${MAX_SESSION_TIMEOUT_SECONDS} seconds.`,
      normalized: null,
    };
  }
  return {
    valid: true,
    error: null,
    normalized: { session_timeout_seconds: raw },
  };
}

export function sanitizeMemorySettingsSnapshot(
  raw: unknown
): MemorySettingsSnapshot {
  if (typeof raw !== "object" || raw === null) {
    return buildDefaultMemorySettingsSnapshot();
  }
  const obj = raw as Record<string, unknown>;
  const check = validateMemorySettings({
    session_timeout_seconds:
      typeof obj.session_timeout_seconds === "number"
        ? Math.floor(obj.session_timeout_seconds)
        : DEFAULT_SESSION_TIMEOUT_SECONDS,
  });
  return check.normalized ?? buildDefaultMemorySettingsSnapshot();
}

export function buildDefaultAuditLogPage(): AuditLogPage {
  return {
    entries: [],
    total_count: 0,
  };
}

export function normalizeAuditQuery(query: AuditLogQuery = {}): AuditLogQuery {
  const clean = (val: string | undefined): string | undefined => {
    const trimmed = val?.trim();
    return trimmed ? trimmed : undefined;
  };
  return {
    search: clean(query.search),
    outcome: clean(query.outcome),
    voiceprint_status: clean(query.voiceprint_status),
    tool_name: clean(query.tool_name),
    start_at: clean(query.start_at),
    end_at: clean(query.end_at),
    limit:
      typeof query.limit === "number" && Number.isFinite(query.limit)
        ? Math.max(1, Math.min(500, Math.floor(query.limit)))
        : 100,
    offset:
      typeof query.offset === "number" && Number.isFinite(query.offset)
        ? Math.max(0, Math.floor(query.offset))
        : 0,
  };
}

export function validateAuditPurgeRequest(request: AuditPurgeRequest): {
  valid: boolean;
  error: string | null;
  normalized: AuditPurgeRequest | null;
} {
  if (request.scope === "all") {
    return { valid: true, error: null, normalized: { scope: "all" } };
  }
  if (request.scope === "date_range") {
    const startAt = request.start_at?.trim() || undefined;
    const endAt = request.end_at?.trim() || undefined;
    if (!startAt && !endAt) {
      return {
        valid: false,
        error:
          "Date-range purge requires at least a start date or an end date.",
        normalized: null,
      };
    }
    if (startAt && endAt && startAt > endAt) {
      return {
        valid: false,
        error: "Start date must be on or before end date.",
        normalized: null,
      };
    }
    return {
      valid: true,
      error: null,
      normalized: {
        scope: "date_range",
        start_at: startAt,
        end_at: endAt,
      },
    };
  }
  return {
    valid: false,
    error: "Unsupported purge scope.",
    normalized: null,
  };
}

function sanitizeAuditEntry(raw: unknown): AuditLogEntry | null {
  if (typeof raw !== "object" || raw === null) {
    return null;
  }
  const obj = raw as Record<string, unknown>;
  return {
    id: typeof obj.id === "number" ? obj.id : 0,
    created_at: typeof obj.created_at === "string" ? obj.created_at : "",
    created_at_ms:
      typeof obj.created_at_ms === "number" ? obj.created_at_ms : 0,
    cmd_id: typeof obj.cmd_id === "string" ? obj.cmd_id : "",
    command_text: typeof obj.command_text === "string" ? obj.command_text : "",
    voiceprint_status:
      typeof obj.voiceprint_status === "string"
        ? obj.voiceprint_status
        : "unknown",
    voiceprint_score:
      typeof obj.voiceprint_score === "number" ? obj.voiceprint_score : null,
    handled_by: typeof obj.handled_by === "string" ? obj.handled_by : "",
    action: typeof obj.action === "string" ? obj.action : "",
    tool_tier: typeof obj.tool_tier === "number" ? obj.tool_tier : null,
    tool_name: typeof obj.tool_name === "string" ? obj.tool_name : null,
    action_summary:
      typeof obj.action_summary === "string" ? obj.action_summary : null,
    outcome: typeof obj.outcome === "string" ? obj.outcome : "",
    reply_text: typeof obj.reply_text === "string" ? obj.reply_text : "",
    error_code: typeof obj.error_code === "string" ? obj.error_code : null,
  };
}

export function sanitizeAuditLogPage(raw: unknown): AuditLogPage {
  if (typeof raw !== "object" || raw === null) {
    return buildDefaultAuditLogPage();
  }
  const obj = raw as Record<string, unknown>;
  const rawEntries = Array.isArray(obj.entries) ? obj.entries : [];
  const entries = rawEntries
    .map(sanitizeAuditEntry)
    .filter((entry): entry is AuditLogEntry => entry !== null);
  const totalCount =
    typeof obj.total_count === "number" && Number.isFinite(obj.total_count)
      ? Math.max(0, Math.floor(obj.total_count))
      : entries.length;
  return {
    entries,
    total_count: totalCount,
  };
}

export function sanitizeAuditPurgeResult(raw: unknown): AuditPurgeResult {
  if (typeof raw !== "object" || raw === null) {
    return { scope: "all", deleted: 0 };
  }
  const obj = raw as Record<string, unknown>;
  return {
    scope: obj.scope === "date_range" ? "date_range" : "all",
    deleted:
      typeof obj.deleted === "number" && Number.isFinite(obj.deleted)
        ? Math.max(0, Math.floor(obj.deleted))
        : 0,
  };
}
