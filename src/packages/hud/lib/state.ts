export type HudStatus =
  "standby" | "listening" | "thinking" | "acting" | "confirming" | "paused";

export interface ConfirmationPromptPayload {
  action_id: string;
  action_label: string;
  category: string;
  reason: string;
  touch_id_required: boolean;
  timeout_ms: number;
  prompt_kind?: string;
  confirm_label?: string;
  cancel_label?: string;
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
  const payload: ConfirmationPromptPayload = {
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
  if (
    typeof obj.prompt_kind === "string" &&
    obj.prompt_kind.trim().length > 0
  ) {
    payload.prompt_kind = obj.prompt_kind.trim();
  }
  if (
    typeof obj.confirm_label === "string" &&
    obj.confirm_label.trim().length > 0
  ) {
    payload.confirm_label = obj.confirm_label.trim();
  }
  if (
    typeof obj.cancel_label === "string" &&
    obj.cancel_label.trim().length > 0
  ) {
    payload.cancel_label = obj.cancel_label.trim();
  }
  return payload;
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
