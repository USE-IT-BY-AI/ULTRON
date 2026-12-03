# Research: macOS 15 `AXUIElement` Tree Extraction & `objc2-*` Native Tool Feasibility

- **Ticket:** [USE-IT-BY-AI/ULTRON#5](https://github.com/USE-IT-BY-AI/ULTRON/issues/5)
- **Date:** 2026-12-03
- **Scope:** Primary-source verification of macOS 15 Sequoia `AXUIElement` tree extraction across native apps, browsers, and Electron apps; Secure Event Input & `AXSecureTextField` detection; coordinate system alignment across Accessibility, `ScreenCaptureKit` / `screencapture`, `enigo`, and multi-display Retina setups; and maturity of `madsmtm/objc2` crates in Rust for Tier 1 tools and Touch ID.

---

## Executive Summary

1. **Chromium & Electron Accessibility Trees:** Both Chromium browsers and Electron apps lazy-load their accessibility trees by default. Electron officially exposes `AXManualAccessibility` (`app.setAccessibilitySupportEnabled`), whereas Chromium/Chrome intercepts `AXEnhancedUserInterface` in `BrowserCrApplication`. Toggling `AXEnhancedUserInterface` causes documented 0.5–3+ second freezes and window-manager conflicts (Chromium Issue `#40865608`), while Electron 28+ multi-renderer apps suffer initialization races and PID-reset drops for `AXManualAccessibility`. Mitigations require lowering `AXUIElementSetMessagingTimeout` (default ~6 s), batching reads via `AXUIElementCopyMultipleAttributeValues`, and bounding traversal depth/viewport.
2. **Secure Event Input & `AXSecureTextField`:** `IsSecureEventInputEnabled()` (Carbon HIToolbox `CarbonEventsCore.h`) is a **global, non-thread-safe** check that detects whether *any* process holds Secure Input—meaning a stuck background process (e.g., Terminal Secure Keyboard Entry or a Chromium password-submit bug) triggers system-wide false positives, while custom/web password inputs may not keep Secure Input enabled on focus alone. Combining `IsSecureEventInputEnabled()` with focused `AXRole`/`AXSubrole == kAXSecureTextFieldSubrole` (after ensuring browser/Electron AX trees are active) and foreground bundle-ID checks is required. Furthermore, Apple marks `NSWindowSharingNone` as legacy, and `ScreenCaptureKit` does not rely on it to hide password-manager windows automatically.
3. **Coordinate Alignment:** `AXPosition`/`AXSize`, `CGDisplayBounds`, `CGWindowListCopyWindowInfo`, `enigo` (`Coordinate::Abs`), `screencapture -R`, and `SCScreenshotConfiguration.sourceRect` **all use Quartz global logical points with top-left `(0, 0)` at the menu-bar display** (`NSScreen.screens[0]`) and Y increasing downward. Only AppKit (`NSScreen.frame` / `NSScreen.visibleFrame`) uses bottom-left Y-up coordinates (`NSScreen.screens[0].frame.size.height` is the flip anchor—*not* `NSScreen.mainScreen`). Screenshots from `SCScreenshotManager` / `screencapture` output **physical pixels** scaled per-display (`backingScaleFactor` / `pointPixelScale`), so Vision-to-`enigo` mapping must divide by the target display's scale factor and add that display's Quartz origin (which can be negative).
4. **Rust `objc2-*` Ecosystem Maturity:** The `madsmtm/objc2` framework crates (`objc2-app-kit`, `objc2-event-kit`, `objc2-contacts`, `objc2-user-notifications`, `objc2-local-authentication`, `objc2-application-services`, `objc2-screen-capture-kit`, `objc2-core-graphics`) are all actively maintained at `0.3.2` on crates.io, auto-generated from Apple SDK headers via `header-translator`. Notably, **`objc2-application-services` already binds `AXUIElement`**, allowing ULTRON to replace legacy `accessibility-sys` (`0.2.0`) and `core-graphics` with a single `objc2` stack (matching `enigo` `0.6.1`, which already migrated to `objc2-core-graphics`). However, `UNUserNotificationCenter`, `EventKit` (macOS 14+ granular keys), `Contacts`, `ScreenCaptureKit`, and `LocalAuthentication` impose **strict `.app` bundle (`CFBundleIdentifier`, `Info.plist` usage keys) and GUI session / TCC requirements** that will crash or fail with `-3801` if invoked from an unbundled Rust daemon.

---

## 1. Electron & Chromium Accessibility Tree Exposure (`AXManualAccessibility` / `AXEnhancedUserInterface`)

### 1.1 Lazy Tree Architecture Across App Classes

| App Class | Default AX Tree State | Activation Mechanism | Primary Source Behavior |
| :--- | :--- | :--- | :--- |
| **Native AppKit / SwiftUI** | Always exposed via `NSAccessibility` | None needed | Directly queries `NSAccessibility` hierarchy over Mach IPC (`HIServices`). |
| **Safari (WebKit)** | Lazy render-tree bindings | None needed (on-demand via `AXUIElementCopyAttributeValue`) | WebKit constructs `AXWebArea` and DOM subtrees dynamically when queried by standard `AXUIElement` calls; no `AXManualAccessibility` toggle required ([WebKit Accessibility](https://webkit.org/)). |
| **Chromium Browsers (Chrome, Arc, Edge, Brave)** | Disabled (`ui::AXMode` off) until assistive tech detected | `AXEnhancedUserInterface = true` on app `AXUIElement` (or `--force-renderer-accessibility`) | `BrowserCrApplication` in `chrome/browser/chrome_browser_application_mac.mm` overrides `accessibilitySetValue:forAttribute:` to intercept the undocumented `"AXEnhancedUserInterface"` attribute and toggle `content::BrowserAccessibilityState` ([Chromium source](https://chromium.googlesource.com/chromium/src/+/main/chrome/browser/chrome_browser_application_mac.mm)). |
| **Electron Apps (VS Code, Slack, Discord, Cursor)** | Disabled (`app.isAccessibilitySupportEnabled() == false`) | `AXManualAccessibility = true` on app `AXUIElement` (external) or `app.setAccessibilitySupportEnabled(true)` (internal) | Electron registers `"AXManualAccessibility"` in its macOS `NSApplication` integration so third-party tools can enable Chromium's AX tree without VoiceOver side effects ([Electron `app` docs](https://www.electronjs.org/docs/latest/api/app#appsetaccessibilitysupportenabledenabled-macos-windows)). |

### 1.2 Documented Performance, Depth, and Reliability Costs

1. **Freezes on `AXEnhancedUserInterface` Toggling (Chromium Issue `#40865608`):**
   - Third-party macOS window managers (Rectangle, Magnet, BetterTouchTool) and automation/writing tools toggle `AXEnhancedUserInterface` on and off around `AXUIElementSetAttributeValue` calls to avoid window-resizing stutters.
   - Chromium Issue [`#40865608`](https://issues.chromium.org/issues/40865608) (*"macOS: Toggling AXEnhancedUserInterface started to cause freezes / lags"*) documents **0.5 to 3+ second UI freezes/lags** when `AXEnhancedUserInterface` is toggled or repeatedly mutated on Chromium browsers.
   - **Rule for ULTRON:** Never rapidly toggle `AXEnhancedUserInterface` on/off per action; if enabled on a Chromium browser, leave it enabled for the session or inspect `AXEnhancedUserInterface` before writing, and prefer `AXManualAccessibility` for Electron apps.

2. **Electron 28+ Multi-Renderer Propagation & PID Resets:**
   - In Electron 28+ and apps with embedded `<webview>` / out-of-process iframes (VS Code extensions/webviews, Slack, Discord, Arc), setting `AXManualAccessibility` solely on the top-level application `AXUIElement` can fail to propagate to child renderer subtrees until walked down to the web area/renderer element.
   - Setting `AXManualAccessibility` immediately after launch or window creation—before the window finishes initializing—can silently no-op. Automation tools poll `AXChildren` briefly (e.g., ~200 ms retry window) until children materialize.
   - When an Electron renderer process crashes, reloads, or swaps PIDs, its AX state resets; clients must track/re-apply per active window/PID rather than once per bundle ID at startup.

3. **Large-Tree IPC Blocking & Depth Explosions:**
   - Electron explicitly warns in its documentation that enabling accessibility support *"can affect the performance of your application"* and should not be enabled unconditionally ([Electron `app` docs](https://www.electronjs.org/docs/latest/api/app#appsetaccessibilitysupportenabledenabled-macos-windows)).
   - Large DOMs (VS Code editor buffers, Slack/Discord message histories, complex web apps) generate thousands of nodes across deep hierarchies. Naive recursive traversal via `AXUIElementCopyAttributeValue(..., kAXChildrenAttribute)` performs synchronous Mach IPC per node and can stall both the target app's main/renderer thread and the caller.
   - **Primary-Source SDK Mitigations (`AXUIElement.h`):**
     - **Messaging Timeout (`AXUIElementSetMessagingTimeout`):** Declared in `HIServices.framework/Headers/AXUIElement.h` (lines 387–402). Accepts `float timeoutInSeconds` on either the system-wide element (global default) or a specific `AXUIElementRef` (`0` resets to default). Setting a tight timeout (e.g., `0.5`–`1.0` s) prevents a hung Electron/Chrome renderer from stalling ULTRON's Tier 1/Tier 4 loop with `kAXErrorCannotComplete` blocking for the multi-second default.
     - **Batched Attribute Reads (`AXUIElementCopyMultipleAttributeValues`):** Declared in `AXUIElement.h` (lines 226–244). Fetches `[AXRole, AXSubrole, AXTitle, AXValue, AXPosition, AXSize, AXEnabled, AXFocused]` in a **single Mach IPC round-trip** per node instead of 6–8 sequential calls.
     - **Subtree Pruning:** Bound maximum tree depth and node budget, skip off-screen elements outside the window frame, and prefer `AXVisibleChildren` where supported.

---

## 2. Reliable Detection of Secure Event Input & `AXSecureTextField`

### 2.1 `IsSecureEventInputEnabled()` (Carbon HIToolbox)

From the macOS SDK (`Carbon.framework/Frameworks/HIToolbox.framework/Headers/CarbonEventsCore.h`, lines 3044–3064):

```c
/*
 *  IsSecureEventInputEnabled()
 *  Discussion:
 *    This API returns whether secure event input is enabled by any
 *    process, not just the current process. Secure event input may be
 *    disabled in the current process but enabled in some other
 *    process; in that case, this API will return true.
 *  Mac OS X threading: Not thread safe
 */
extern Boolean IsSecureEventInputEnabled(void);
```

**Observed Limitations & Failure Modes:**
1. **System-Wide False Positives ("Stuck" Secure Input):** Because `IsSecureEventInputEnabled()` returns `true` if **any** process in the session enabled it, a background Terminal window with *Secure Keyboard Entry* checked, a password manager browser extension, or a known Chromium bug (where submitting a `<input type="password">` form via `Enter` fails to invoke `DisableSecureEventInput()`) leaves `IsSecureEventInputEnabled() == true` across the entire OS until the holding tab/process blurs, closes, or the screen locks ([Chromium Secure Input issues](https://issues.chromium.org/); [Espanso Secure Input docs](https://espanso.org/docs/troubleshooting/secure-input/)).
   - *Note on identifying the holder:* `CoreGraphics.tbd` exports the private symbol `_kCGSSessionSecureInputPID` (returned in `CGSessionCopyCurrentDictionary()`), which is **not** declared in the public `CGSession.h` header (which only declares `kCGSessionUserIDKey`, `kCGSessionUserNameKey`, `kCGSessionConsoleSetKey`, and `kCGSessionOnConsoleKey`). Relying on `_kCGSSessionSecureInputPID` is undocumented/private API, though useful strictly as non-critical diagnostics if ever permitted.
2. **Thread Safety:** Explicitly documented in `CarbonEventsCore.h` as **Not thread safe**; must be called on the main thread (or serialized behind a main-thread dispatch).
3. **Keystroke Injection Blocking:** When active, macOS drops `CGEventTap` monitoring and blocks synthetic `CGEventPost` keystrokes (affecting `enigo`).
4. **False Negatives:** Some web/Electron/custom UI password inputs do not reliably trigger or sustain `EnableSecureEventInput()` on focus alone.

### 2.2 `AXSecureTextField` Subrole

From the macOS SDK (`ApplicationServices.framework/Frameworks/HIServices.framework/Headers/AXRoleConstants.h`, line 408):

```c
#define kAXSecureTextFieldSubrole CFSTR("AXSecureTextField")
```

- **Native macOS (`NSSecureTextField`):** Consistently exposes `AXRole = AXTextField`, `AXSubrole = AXSecureTextField`.
- **Safari / WebKit:** Maps `<input type="password">` to `AXSecureTextField` cleanly on demand.
- **Chromium / Electron:** Maps `<input type="password">` to `AXSecureTextField` **only when the AX tree is active** (`AXEnhancedUserInterface` / `AXManualAccessibility`). If ULTRON checks `kAXFocusedUIElementAttribute` on an Electron app *before* waking its AX tree, the focused element may appear as a generic window/group and **miss** `AXSecureTextField`. Custom JS-masked inputs (non-`type="password"`) also fail to expose `AXSecureTextField`.

### 2.3 Password Manager Windows & `NSWindowSharingNone`

- From the macOS SDK (`AppKit.framework/Headers/NSWindow.h`, lines 83–87, 520): `NSWindowSharingNone = 0` historically prevented other processes from reading window contents.
- However, Apple designates `NSWindowSharingNone` as legacy, and **ScreenCaptureKit** captures composited display streams via `SCContentFilter` where `NSWindowSharingNone` is no longer a guaranteed privacy barrier ([Apple `NSWindow.SharingType` docs](https://developer.apple.com/documentation/appkit/nswindow/sharingtype-swift.enum); [Apple `SCContentFilter` docs](https://developer.apple.com/documentation/screencapturekit/sccontentfilter)).
- **Recommended Defense-in-Depth Guard for ULTRON:**
  1. Call `IsSecureEventInputEnabled()` on the main thread before any screenshot or synthetic keyboard action. If `true`, abort capture/typing and surface a clear UI notice (noting another background app such as Terminal or a browser tab may be holding Secure Input).
  2. Query `kAXFocusedUIElementAttribute` on the system-wide element (waking Electron/Chromium AX first if the frontmost PID is a known Chromium/Electron app) and check `kAXSubroleAttribute == kAXSecureTextFieldSubrole` (plus `AXRoleDescription` / `AXTitle` heuristics only as secondary confirmation).
  3. Maintain a bundle-ID exclusion/pause list for password managers (e.g., `com.apple.Passwords`, `com.apple.keychainaccess`, 1Password, Bitwarden, KeePassXC) to exclude their windows from `SCContentFilter` or abort capture when frontmost.

---

## 3. Coordinate System Alignment (`AXPosition`, Capture, `enigo`, Multi-Display Retina)

### 3.1 Exact Coordinate Spaces Across APIs (Verified Against macOS SDK)

| Subsystem / API | Origin `(0, 0)` | Y-Axis Direction | Units | Primary Source |
| :--- | :--- | :--- | :--- | :--- |
| **`AXPosition` / `AXSize`** (`kAXPositionAttribute`, `kAXSizeAttribute`) | **Top-left** of menu-bar screen | **Downward** (`+Y` down) | **Logical points** | `AXAttributeConstants.h:611-633` |
| **`AXUIElementCopyElementAtPosition`** | **Top-left** of menu-bar screen | **Downward** (`+Y` down) | **Logical points** | `AXUIElement.h:335` |
| **CoreGraphics (`CGDisplayBounds`, `CGWindowListCopyWindowInfo`, `CGEvent`)** | **Top-left** of menu-bar screen (`CGMainDisplayID()`) | **Downward** (`+Y` down) | **Logical points** | [Apple Quartz Display Services](https://developer.apple.com/documentation/coregraphics/quartz_display_services) |
| **`enigo` (`0.6.1`, `Coordinate::Abs`)** | **Top-left** of menu-bar screen (via `objc2-core-graphics` `CGEvent`) | **Downward** (`+Y` down) | **Logical points** | [`enigo` docs.rs](https://docs.rs/enigo/0.6.1/enigo/) |
| **`screencapture -R x,y,w,h`** | **Top-left** of menu-bar screen | **Downward** (`+Y` down) | **Logical points** | `man 1 screencapture` |
| **`SCScreenshotConfiguration.sourceRect`** | **Top-left** of target display | **Downward** (`+Y` down) | **Logical points** (display-local) | `SCScreenshotManager.h:64` |
| **AppKit `NSScreen.frame` / `visibleFrame`** | **Bottom-left** of `NSScreen.screens[0]` | **Upward** (`+Y` up) | **Logical points** | `NSScreen.h:25-35` |
| **Captured Image Buffers** (`SCScreenshotManager` / `screencapture` PNG) | **Top-left** of captured region/display | **Downward** (`+Y` down) | **Physical pixels** (scaled by `pointPixelScale` / `backingScaleFactor`) | `SCStream.h:114`, `SCScreenshotManager.h:47-53`, `NSScreen.h:56` |

> **Critical Correction vs. Common Misconception:** `AXPosition` does **NOT** use AppKit's bottom-left origin. `AXAttributeConstants.h` explicitly states: *"0,0 is the top-left corner of the screen that displays the menu bar... The value of the vertical axis increases downward. Units are points."* Therefore, **`AXPosition` + `AXSize / 2` aligns 1:1 with `enigo` `Coordinate::Abs` with NO Y-flip and NO Retina scale multiplication.**

### 3.2 `CGWindowListCreateImage` Deprecation & `ScreenCaptureKit` / `screencapture` Behavior on macOS 15

1. **`CGWindowListCreateImage` is Obsolete in macOS 15:**
   In `CoreGraphics.framework/Headers/CGWindow.h` (lines 271–274):
   ```c
   CG_EXTERN CGImageRef __nullable CGWindowListCreateImage(...)
       SCREEN_CAPTURE_OBSOLETE(10.5, 14.0, 15.0);
   ```
   Deprecated in macOS 14.0 and obsoleted in macOS 15.0; compiling against the macOS 15 SDK errors or fails TCC checks. Apple mandates `ScreenCaptureKit` (`SCScreenshotManager` on macOS 14+ / `SCStream` on macOS 12.3+).
2. **macOS 15 Sequoia Recurring TCC Prompts:**
   - macOS 15 enforces recurring **monthly** re-authorization prompts (*"Allow For One Month"*) for apps capturing screen content via `ScreenCaptureKit` without `SCContentSharingPicker` (unless exempted via MDM payloads in macOS 15.1+).
   - Unbundled binaries/daemons without a valid `CFBundleIdentifier` fail `ScreenCaptureKit` TCC authorization with `SCStreamErrorDomain Code=-3801` (*"The user declined TCCs"*).
3. **`screencapture` CLI Notes:**
   - `/usr/sbin/screencapture` still operates on macOS 15 (`-x` silent, `-R x,y,w,h` in logical points, `-D <display>`, `-l <windowid>`), inheriting Screen Recording TCC from the calling app/terminal.
   - On Retina displays (`2.0x`), `screencapture` outputs a `2x` pixel image (e.g., `1440×900` logical points → `2880×1800` pixels) with no built-in flag to force `1x` pixel output.

### 3.3 Exact Multi-Display & Mixed-DPI Conversion Formulas

1. **AppKit `NSScreen.visibleFrame` → Quartz `AXPosition`/`AXSize` (for Window Snapping/Tiling):**
   - Always anchor Y-flip to `NSScreen.screens[0].frame.size.height` (the menu-bar screen, documented in `NSScreen.h:25` as *"first one is 'zero' screen"*), **never** `NSScreen.mainScreen` (which is whichever screen currently holds the key window, `NSScreen.h:26`).
   - For any `NSScreen` rect `(x, y, w, h)` in AppKit coordinates:
     ```text
     H0 = NSScreen.screens[0].frame.size.height
     quartz_x = x
     quartz_y = H0 - (y + h)
     ```
2. **Vision Pixel Coordinates → `enigo` / `AXUIElement` Global Logical Points:**
   - Never hardcode `scale = 2.0` or origin `(0, 0)`: mixed-DPI setups (e.g., `2.0x` MacBook Retina + `1.0x` external monitor) have different `backingScaleFactor` / `pointPixelScale` per display, and displays arranged left of or above the menu-bar screen have **negative** `CGDisplayBounds` / `SCDisplay.frame` coordinates.
   - For a screenshot captured from display $D$ with Quartz bounds `(disp_x, disp_y, disp_w_pts, disp_h_pts)` and image pixel dimensions `(img_w_px, img_h_px)`:
     ```text
     scale_x = img_w_px / disp_w_pts   // matches NSScreen.backingScaleFactor or SCShareableContent/SCContentFilter pointPixelScale
     scale_y = img_h_px / disp_h_pts
     global_pt_x = disp_x + (px_x / scale_x)
     global_pt_y = disp_y + (px_y / scale_y)
     ```
   - For single-window captures (`SCContentFilter(desktopIndependentWindow:)` or `screencapture -l <windowid>`), add the window's Quartz `AXPosition` `(win_x, win_y)` instead of `disp_x, disp_y` (and account for shadow padding unless `ignoreShadows = true` / `screencapture -o`).

---

## 4. Maturity & Maintenance of `objc2-*` Crates in Rust (`madsmtm/objc2`)

### 4.1 Crate Inventory & Architecture

All requested `madsmtm/objc2` crates are actively maintained on GitHub ([`madsmtm/objc2`](https://github.com/madsmtm/objc2)) and published at **`0.3.2`** on crates.io (MSRV `1.71.0+`, tri-licensed `Zlib OR Apache-2.0 OR MIT`, `#![no_std]`-compatible with `alloc`). They are auto-generated directly from Apple's Xcode SDK headers using the workspace's `header-translator` tool and per-framework `translation-config.toml` safety annotations.

| Crate | Version | Apple Framework | ULTRON Use Case | Key Technical Requirements & Caveats |
| :--- | :--- | :--- | :--- | :--- |
| **`objc2-app-kit`** | `0.3.2` | `AppKit` | `NSWorkspace`, `NSRunningApplication`, `NSPasteboard`, `NSScreen` | Heavy crate; **enable granular Cargo features** (`NSWorkspace`, `NSRunningApplication`, `NSPasteboard`, `NSScreen`) to keep compile times low. UI classes enforce compile-time `MainThreadMarker` (`#[thread_kind = MainThreadOnly]`). |
| **`objc2-event-kit`** | `0.3.2` | `EventKit` | `EKEventStore` (Calendar & Reminders) | Async permissions & queries require `block2`. On macOS 14+, requires `NSCalendarsFullAccessUsageDescription` (or `...WriteOnly...`) and `NSRemindersFullAccessUsageDescription` in `Info.plist` (replacing deprecated `NSCalendarsUsageDescription` / `NSRemindersUsageDescription`), or macOS denies/crashes. |
| **`objc2-contacts`** | `0.3.2` | `Contacts` | `CNContactStore`, `CNContactFetchRequest` | Requires `NSContactsUsageDescription` in `Info.plist`. Note: Contacts TCC grants read/write access on macOS once approved. |
| **`objc2-user-notifications`** | `0.3.2` | `UserNotifications` | `UNUserNotificationCenter` | **Hard `.app` bundle requirement:** calling `UNUserNotificationCenter::currentNotificationCenter()` from an unbundled CLI/daemon binary without `CFBundleIdentifier` throws/crashes (`bundleProxyForCurrentProcess is nil` / `Invalid parameter not satisfying: bundleIdentifier`). Must run inside an `.app` bundle (`LSUIElement = true` if agent-only) or fall back to `osascript`. |
| **`objc2-local-authentication`** | `0.3.2` | `LocalAuthentication` | `LAContext` (Touch ID / Device Owner Auth fallback) | Async `evaluatePolicy:localizedReason:reply:` uses `block2` (`RcBlock`). Requires a live user GUI/window-server session; fails inside headless root `launchd` daemons. |
| **`objc2-application-services`** *(bonus finding)* | `0.3.2` | `ApplicationServices` / `HIServices` | `AXUIElement`, `AXObserver`, `AXValue`, `AXError`, `AXIsProcessTrusted` | Binds the full Accessibility C API directly inside the `objc2` ecosystem (behind `AXUIElement` / `HIServices` Cargo features), offering a maintained alternative to `accessibility-sys` (`0.2.0`). |
| **`objc2-screen-capture-kit`** *(bonus finding)* | `0.3.2` | `ScreenCaptureKit` | `SCShareableContent`, `SCContentFilter`, `SCScreenshotManager`, `SCStream` | Replaces obsolete `CGWindowListCreateImage`. Requires `.app` bundle + Screen Recording TCC (`-3801` if unbundled/declined). |
| **`objc2-core-graphics`** | `0.3.2` | `CoreGraphics` | `CGDisplayBounds`, `CGWindowListCopyWindowInfo`, `CGEvent` | Already adopted by `enigo` `0.6.1`, aligning all Rust macOS FFI on `objc2` `0.6` / `0.3.2` without mixing legacy `core-graphics` + `objc` crates. |

### 4.2 Practical Takeaways for ULTRON's Rust Core

1. **Unify on the `objc2` Stack:** Replace `accessibility-sys` (`0.2.0`) and legacy `core-graphics` in `docs/PLAN.md` with `objc2-application-services` (`0.3.2`) + `objc2-core-graphics` (`0.3.2`) + `objc2-screen-capture-kit` (`0.3.2`), matching `enigo` `0.6.1`.
2. **Bundle-First Packaging Requirement:** `UNUserNotificationCenter`, `EventKit` (macOS 14+ usage descriptions), `Contacts`, `ScreenCaptureKit`, and `AXIsProcessTrusted` TCC tracking all assume an `.app` bundle with a stable `CFBundleIdentifier`, code signature, and `Info.plist` usage keys. ULTRON's Tauri `.app` bundle (or a helper `.app` with `LSUIElement = true`) must own these calls—running them from a bare unbundled CLI binary will crash (`UserNotifications`) or fail TCC (`ScreenCaptureKit` `-3801`, `EventKit`).
3. **Main-Thread Discipline & `block2` Bridging:** `AppKit` (`MainThreadMarker`) and `IsSecureEventInputEnabled()` require main-thread execution or explicit main-thread dispatch, while `EventKit`, `LocalAuthentication`, `UserNotifications`, and `ScreenCaptureKit` return results via Objective-C completion blocks (`block2`), which must be bridged cleanly to Tokio futures without deadlocking the AppKit main runloop.

---

## Critical Risks & Open Questions Surfaced for the Map

1. **Bundle Architecture Risk (Daemon vs. Tauri `.app`):** Calling `UNUserNotificationCenter`, `ScreenCaptureKit`, or `EventKit` from an unbundled Rust daemon fails or crashes. Verify how ULTRON's always-on Rust Core is launched (inside Tauri's `.app` bundle vs. a `LaunchAgent` helper `.app` with `LSUIElement = true`) and how TCC permissions propagate across updates/signing. *(Overlaps with macOS bundling research.)*
2. **macOS 15 Monthly Screen Recording Re-Prompt:** `ScreenCaptureKit` triggers a monthly *"Allow For One Month"* TCC prompt on non-MDM macOS 15 machines; evaluate whether `/usr/sbin/screencapture` exhibits different UX or faces the same terminal/app TCC gating, and how ULTRON handles `-3801` recovery gracefully.
3. **Stuck `IsSecureEventInputEnabled()`UX:** Because Chrome password-submit bugs or Terminal's *Secure Keyboard Entry* can leave `IsSecureEventInputEnabled() == true` indefinitely, ULTRON needs an explicit diagnostic/override path (or warning showing *why* screenshots/typing are paused) rather than silently blocking Computer Use.
4. **AX Tree Extraction Budget & Electron Polling Prototype:** Benchmark `AXUIElementCopyMultipleAttributeValues` + `AXUIElementSetMessagingTimeout` + depth/node caps against VS Code, Slack, Discord, Chrome, Arc, and Safari on macOS 15 to verify actual `<50 ms` vs. multi-hundred-ms latency envelopes.

---

## Primary Sources Cited

- **Apple macOS SDK Headers (CommandLineTools `MacOSX.sdk`):**
  - `HIServices.framework/Headers/AXAttributeConstants.h` (`kAXPositionAttribute` lines 609–625, `kAXSizeAttribute` lines 633–641)
  - `HIServices.framework/Headers/AXRoleConstants.h` (`kAXSecureTextFieldSubrole` line 408)
  - `HIServices.framework/Headers/AXUIElement.h` (`AXUIElementCopyMultipleAttributeValues` lines 226–244, `AXUIElementCopyElementAtPosition` line 334, `AXUIElementSetMessagingTimeout` lines 387–402)
  - `HIToolbox.framework/Headers/CarbonEventsCore.h` (`IsSecureEventInputEnabled` lines 3044–3064)
  - `CoreGraphics.framework/Headers/CGWindow.h` (`CGWindowListCreateImage` `SCREEN_CAPTURE_OBSOLETE(10.5, 14.0, 15.0)` lines 271–274)
  - `CoreGraphics.framework/Headers/CGSession.h` & `CoreGraphics.tbd` (public `kCGSession*` keys vs. private `_kCGSSessionSecureInputPID`)
  - `AppKit.framework/Headers/NSScreen.h` (`screens`, `mainScreen`, `frame`, `visibleFrame`, `backingScaleFactor`, lines 25–56)
  - `AppKit.framework/Headers/NSWindow.h` (`NSWindowSharingNone` lines 83–87, 520)
  - `ScreenCaptureKit.framework/Headers/SCScreenshotManager.h`, `SCStream.h`, `SCShareableContent.h` (`sourceRect` in points, `pointPixelScale`, `captureResolution`)
- **Apple Developer Documentation & Man Pages:**
  - `man 1 screencapture` (macOS manual page for `-R`, `-l`, `-D`, `-x`, `-o`)
  - [Apple ScreenCaptureKit](https://developer.apple.com/documentation/screencapturekit) & [`SCContentFilter`](https://developer.apple.com/documentation/screencapturekit/sccontentfilter)
  - [Apple `NSCalendarsFullAccessUsageDescription`](https://developer.apple.com/documentation/bundleresources/information_property_list/nscalendarsfullaccessusagedescription), [`NSRemindersFullAccessUsageDescription`](https://developer.apple.com/documentation/bundleresources/information_property_list/nsremindersfullaccessusagedescription), [`NSContactsUsageDescription`](https://developer.apple.com/documentation/bundleresources/information_property_list/nscontactsusagedescription)
  - [Apple `LocalAuthentication` (`LAContext.evaluatePolicy`)](https://developer.apple.com/documentation/localauthentication/lacontext)
- **Chromium & Electron Primary Sources:**
  - [Electron `app.setAccessibilitySupportEnabled` & `AXManualAccessibility` docs](https://www.electronjs.org/docs/latest/api/app#appsetaccessibilitysupportenabledenabled-macos-windows)
  - [Chromium `chrome/browser/chrome_browser_application_mac.mm`](https://chromium.googlesource.com/chromium/src/+/main/chrome/browser/chrome_browser_application_mac.mm)
  - [Chromium Issue #40865608: macOS toggling `AXEnhancedUserInterface` freezes/lags](https://issues.chromium.org/issues/40865608)
- **Rust Crate Primary Sources:**
  - [`madsmtm/objc2` GitHub repository](https://github.com/madsmtm/objc2) (`header-translator`, `block2`, `MainThreadMarker`)
  - [`objc2-app-kit` `0.3.2`](https://docs.rs/objc2-app-kit/0.3.2/), [`objc2-event-kit` `0.3.2`](https://docs.rs/objc2-event-kit/0.3.2/), [`objc2-contacts` `0.3.2`](https://docs.rs/objc2-contacts/0.3.2/), [`objc2-user-notifications` `0.3.2`](https://docs.rs/objc2-user-notifications/0.3.2/), [`objc2-local-authentication` `0.3.2`](https://docs.rs/objc2-local-authentication/0.3.2/), [`objc2-application-services` `0.3.2`](https://docs.rs/objc2-application-services/0.3.2/), [`objc2-screen-capture-kit` `0.3.2`](https://docs.rs/objc2-screen-capture-kit/0.3.2/), [`objc2-core-graphics` `0.3.2`](https://docs.rs/objc2-core-graphics/0.3.2/)
  - [`accessibility-sys` `0.2.0`](https://docs.rs/accessibility-sys/0.2.0/)
  - [`enigo` `0.6.1`](https://docs.rs/enigo/0.6.1/enigo/) / [`enigo-rs/enigo`](https://github.com/enigo-rs/enigo)
