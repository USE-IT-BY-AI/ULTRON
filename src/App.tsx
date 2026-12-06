import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";

import { HudOverlay } from "./components/hud/HudOverlay";
import { SettingsWindow } from "./components/settings/SettingsWindow";

function isSettingsWindow(): boolean {
  try {
    if (getCurrentWebviewWindow().label === "settings") {
      return true;
    }
  } catch {
    // Fallback for plain browser preview outside Tauri runtime.
  }

  if (typeof window !== "undefined") {
    return (
      new URLSearchParams(window.location.search).get("window") === "settings"
    );
  }
  return false;
}

export function App() {
  return isSettingsWindow() ? <SettingsWindow /> : <HudOverlay />;
}

export default App;
