import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

import {
  createInitialHudState,
  type HudViewState,
} from "../packages/hud/index.ts";
import { subscribeHudUpdates } from "../packages/hud/bridge.ts";

export function useUltronState(): HudViewState {
  const [state, setState] = useState<HudViewState>(createInitialHudState);

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;

    void (async () => {
      try {
        const stop = await subscribeHudUpdates(
          async (eventName, handler) =>
            listen(eventName, (event) => handler(event.payload)),
          (next) => {
            if (active) {
              setState(next);
            }
          },
          {
            fetchInitialState: () => invoke<unknown>("get_hud_state"),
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
