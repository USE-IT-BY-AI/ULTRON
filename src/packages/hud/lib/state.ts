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
  confirm_hotkey?: string;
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

function readNonEmptyString(raw: unknown): string | undefined {
  return typeof raw === "string" && raw.trim().length > 0
    ? raw.trim()
    : undefined;
}

function parseConfirmationPayload(
  raw: unknown
): ConfirmationPromptPayload | undefined {
  if (typeof raw !== "object" || raw === null) {
    return undefined;
  }
  const obj = raw as Record<string, unknown>;
  const actionId = readNonEmptyString(obj.action_id);
  if (!actionId || typeof obj.action_label !== "string") {
    return undefined;
  }
  const payload: ConfirmationPromptPayload = {
    action_id: actionId,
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
  const promptKind = readNonEmptyString(obj.prompt_kind);
  const confirmLabel = readNonEmptyString(obj.confirm_label);
  const cancelLabel = readNonEmptyString(obj.cancel_label);
  if (promptKind) payload.prompt_kind = promptKind;
  if (confirmLabel) payload.confirm_label = confirmLabel;
  if (cancelLabel) payload.cancel_label = cancelLabel;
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
    notice: readNonEmptyString(record.notice),
    confirmation: parseConfirmationPayload(record.confirmation),
  };
}
