import { createInitialHudState } from "../packages/hud/index.ts";
import type { HudStatus, HudViewState } from "../packages/hud/index.ts";

export type UltronStatus = HudStatus;
export type UltronState = HudViewState;

export const initialUltronState: UltronState = createInitialHudState();
