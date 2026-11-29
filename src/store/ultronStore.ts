export type UltronStatus =
  | "idle"
  | "listening"
  | "thinking"
  | "acting"
  | "confirming";

export interface UltronState {
  status: UltronStatus;
  transcript: string;
}

export const initialUltronState: UltronState = {
  status: "idle",
  transcript: "",
};
