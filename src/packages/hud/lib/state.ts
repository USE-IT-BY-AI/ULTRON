export type HudStatus =
  "standby" | "listening" | "thinking" | "acting" | "paused";

export interface HudViewState {
  status: HudStatus;
  transcript: string;
  detail: string;
  visible: boolean;
  notice?: string;
}

export interface UiStateUpdatePayload {
  type: "ui.state_update";
  state: HudStatus;
  transcript?: string;
  detail?: string;
  notice?: string;
}

const VALID_STATUSES: ReadonlySet<string> = new Set<HudStatus>([
  "standby",
  "listening",
  "thinking",
  "acting",
  "paused",
]);

const ACTIVE_STATUSES: ReadonlySet<HudStatus> = new Set<HudStatus>([
  "listening",
  "thinking",
  "acting",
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
  return next;
}
