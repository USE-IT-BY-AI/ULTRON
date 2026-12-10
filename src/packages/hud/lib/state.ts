export type HudStatus =
  "standby" | "listening" | "thinking" | "acting" | "confirming" | "paused";

export interface ConfirmationPromptPayload {
  action_id: string;
  action_label: string;
  category: string;
  reason: string;
  touch_id_required: boolean;
  timeout_ms: number;
}

export interface HudViewState {
  status: HudStatus;
  transcript: string;
  detail: string;
  visible: boolean;
  notice?: string;
  confirmation?: ConfirmationPromptPayload;
}

export interface UiStateUpdatePayload {
  type: "ui.state_update";
  state: HudStatus;
  transcript?: string;
  detail?: string;
  notice?: string;
  confirmation?: ConfirmationPromptPayload;
}

const VALID_STATUSES: ReadonlySet<string> = new Set<HudStatus>([
  "standby",
  "listening",
  "thinking",
  "acting",
  "confirming",
  "paused",
]);

const ACTIVE_STATUSES: ReadonlySet<HudStatus> = new Set<HudStatus>([
  "listening",
  "thinking",
  "acting",
  "confirming",
]);

export function createInitialHudViewState(): HudViewState {
  return {
    status: "standby",
    transcript: "",
    detail: "",
    visible: false,
  };
}

export function isActiveStatus(status: HudStatus): boolean {
  return ACTIVE_STATUSES.has(status);
}

function parseConfirmationPayload(
  raw: unknown
): ConfirmationPromptPayload | undefined {
  if (typeof raw !== "object" || raw === null) {
    return undefined;
  }
  const obj = raw as Record<string, unknown>;
  if (
    typeof obj.action_id !== "string" ||
    obj.action_id.trim().length === 0 ||
    typeof obj.action_label !== "string"
  ) {
    return undefined;
  }
  return {
    action_id: obj.action_id.trim(),
    action_label: obj.action_label,
    category: typeof obj.category === "string" ? obj.category : "sensitive",
    reason: typeof obj.reason === "string" ? obj.reason : "",
    touch_id_required: Boolean(obj.touch_id_required),
    timeout_ms:
      typeof obj.timeout_ms === "number" &&
      Number.isFinite(obj.timeout_ms) &&
      obj.timeout_ms > 0
        ? obj.timeout_ms
        : 15_000,
  };
}

export function parseUiStateUpdate(raw: unknown): UiStateUpdatePayload | null {
  if (typeof raw !== "object" || raw === null) {
    return null;
  }

  const record = raw as Record<string, unknown>;
  if (record.type !== "ui.state_update") {
    return null;
  }

  if (typeof record.state !== "string" || !VALID_STATUSES.has(record.state)) {
    return null;
  }

  return {
    type: "ui.state_update",
    state: record.state as HudStatus,
    transcript:
      typeof record.transcript === "string" ? record.transcript : undefined,
    detail: typeof record.detail === "string" ? record.detail : undefined,
    notice:
      typeof record.notice === "string" && record.notice.trim().length > 0
        ? record.notice.trim()
        : undefined,
    confirmation: parseConfirmationPayload(record.confirmation),
  };
}

export function reduceHudState(
  current: HudViewState,
  rawMessage: unknown
): HudViewState {
  const payload = parseUiStateUpdate(rawMessage);
  if (!payload) {
    return current;
  }

  const notice = payload.notice;
  const active = isActiveStatus(payload.state);
  const visible = active || notice !== undefined;
  if (!visible) {
    return {
      status: payload.state,
      transcript: "",
      detail: "",
      visible: false,
    };
  }

  const next: HudViewState = {
    status: payload.state,
    transcript: payload.transcript ?? (active ? current.transcript : ""),
    detail: payload.detail ?? "",
    visible: true,
  };
  if (notice !== undefined) {
    next.notice = notice;
  }
  if (payload.state === "confirming" && payload.confirmation !== undefined) {
    next.confirmation = payload.confirmation;
  }
  return next;
}
