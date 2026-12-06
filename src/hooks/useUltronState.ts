import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

import { applyUiStateUpdate } from "../packages/hud/index.ts";
import { subscribeHudUpdates } from "../packages/hud/bridge.ts";
import { initialUltronState, type UltronState } from "../store/ultronStore";

export function useUltronState(): UltronState {
  const [state, setState] = useState<UltronState>(initialUltronState);

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;

    void (async () => {
      try {
        const snapshot = await invoke<unknown>("get_hud_state");
        if (active) {
          setState((prev) => applyUiStateUpdate(prev, snapshot));
        }
      } catch {
        // Non-Tauri browser preview falls back to resting Standby state.
      }

      try {
        const stop = await subscribeHudUpdates(
          async (eventName, handler) =>
            listen(eventName, (event) => handler(event.payload)),
          (next) => {
            if (active) {
              setState(next);
            }
          }
        );

        if (active) {
          unlisten = stop;
        } else {
          stop();
        }
      } catch {
        // Ignore event subscription errors outside Tauri runtime.
      }
    })();

    return () => {
      active = false;
      unlisten?.();
    };
  }, []);

  return state;
}
