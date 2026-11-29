export type UltronStatus =
  | "standby"
  | "listening"
  | "thinking"
  | "acting"
  | "confirming";

export interface UltronState {
  status: UltronStatus;
  transcript: string;
}

export const initialUltronState: UltronState = {
  status: "standby",
  transcript: "",
};
