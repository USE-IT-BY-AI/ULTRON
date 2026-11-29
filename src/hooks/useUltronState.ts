import { initialUltronState, type UltronState } from "../store/ultronStore";

export function useUltronState(): UltronState {
  return initialUltronState;
}
