import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";

import { HudOverlay } from "./components/hud/HudOverlay";
import { OnboardingWizard } from "./components/onboarding/OnboardingWizard";
import { SettingsWindow } from "./components/settings/SettingsWindow";

type ActiveWindow = "hud" | "settings" | "onboarding";

function getActiveWindow(): ActiveWindow {
  try {
    const label = getCurrentWebviewWindow().label;
    if (label === "settings" || label === "onboarding") {
      return label;
    }
  } catch {
    // Fallback for plain browser preview outside Tauri runtime.
  }

  if (typeof window !== "undefined") {
    const param = new URLSearchParams(window.location.search).get("window");
    if (param === "settings" || param === "onboarding") {
      return param;
    }
  }
  return "hud";
}

export function App() {
  const active = getActiveWindow();
  if (active === "onboarding") {
    return <OnboardingWizard />;
  }
  return active === "settings" ? <SettingsWindow /> : <HudOverlay />;
}

export default App;
