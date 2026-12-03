# macOS 15 Sequoia HID Monitoring & Synthetic Event Rejection

**Research Ticket:** [USE-IT-BY-AI/ULTRON#4](https://github.com/USE-IT-BY-AI/ULTRON/issues/4)  
**Scope:** Primary-source verification of macOS 15 Sequoia input monitoring APIs, TCC permissions, synthetic event spoofing/rejection, and Rust crate selection for ULTRON's **Kill Switch**, **Confirm Hotkey**, **Push-to-Talk Hotkey**, and **Physical Input Override**.

---

## Executive Summary & Architecture Recommendation

No single macOS API satisfies all four ULTRON safety mechanisms simultaneously:

1. **Confirm Hotkey & Push-to-Talk Hotkey (`IOHIDManager` primary + `CGEventTap` correlation optional):**  
   Use **`IOHIDManager`** (`IOKit/hid/IOHIDManager.h`) listening to physical keyboard devices (`kHIDPage_GenericDesktop` / `kHIDUsage_GD_Keyboard`). `CGEventPost` / `enigo` events are injected into WindowServer's Quartz event stream *above* IOKit HID and **never appear in `IOHIDManager` callbacks**. This deterministically prevents ULTRON's **Computer Use** loop from confirming its own **Sensitive** actions or triggering **Push-to-Talk Hotkey**, and cannot be spoofed by any external process lacking Apple's restricted `com.apple.developer.hid.virtual.device` entitlement (or a DriverKit HID extension).
2. **Kill Switch (`global-hotkey` / `RegisterEventHotKey` primary + `CGEventTap` / `IOHIDManager` mirror):**  
   Use **`global-hotkey`** (Carbon `RegisterEventHotKey`) as the primary **Kill Switch** (`Cmd+Shift+Esc`) listener. Unlike `CGEventTap`, `NSEvent`, and `IOHIDManager`, `RegisterEventHotKey` **requires no TCC permissions** and **continues to fire even while `EnableSecureEventInput()` is active** (e.g., password prompts or Terminal Secure Keyboard Entry). Because halting ULTRON is fail-safe, synthetic triggering is not a privilege escalation vector; mirror it in `CGEventTap` / `IOHIDManager` if an active frontmost app consumes raw events before Carbon sees them.
3. **Physical Input Override (`CGEventTap` listen-only + per-launch random `event_source_user_data` nonce):**  
   Use **`CGEventTapCreate`** (`kCGSessionEventTap`, `kCGEventTapOptionListenOnly`) to monitor unified pointer motion (including built-in MacBook trackpads that `IOHIDManager` generic mouse matching misses), mouse clicks, scroll, and keystrokes with screen coordinates for the jitter threshold. Tag all ULTRON-synthesized events via `enigo::Settings { event_source_user_data: Some(session_nonce), .. }` using a **per-launch CSPRNG `i64` nonce** (never a hardcoded constant) and reject events matching `(user_data == session_nonce && source_pid == getpid())` before evaluating override thresholds.

---

## 1. API & Rust Crate Capabilities and Limitations on macOS 15 Sequoia

### 1.1 `CGEventTap` (`CoreGraphics`)

Defined in `<CoreGraphics/CGEvent.h>` and `<CoreGraphics/CGEventTypes.h>`:

- **Modes:**
  - `kCGEventTapOptionListenOnly` (`0x00000001`): Passive observer; receives events asynchronously/inline without ability to modify or drop them.
  - `kCGEventTapOptionDefault` (`0x00000000`): Active filter; callback may return the modified `CGEventRef`, a replacement event, or `NULL` to drop the event from downstream delivery.
- **Tap Locations (`CGEventTapLocation`):**
  - `kCGHIDEventTap` (`0`): Entry point where HIDSystem events enter WindowServer. Historical SDK headers (`CGEvent.h`) state taps here require `root`; on macOS 10.15+, non-root user-session apps can observe at `kCGSessionEventTap` (and listen-only/TCC-authorized taps), while `kCGSessionEventTap` (`1`) is the standard session-wide tap point receiving both physical HID events and `CGEventPost` synthetic events.
  - `kCGAnnotatedSessionEventTap` (`2`): After WindowServer targets the event to a destination process.
- **Capabilities:**
  - Captures unified mouse and **Apple built-in trackpad** pointer movement (`kCGEventMouseMoved`, `kCGEventLeftMouseDragged`, clicks, scroll wheel) in global display coordinates (`CGEventGetLocation`).
  - Captures keyboard events (`kCGEventKeyDown`, `kCGEventKeyUp`) and standalone modifier changes (`kCGEventFlagsChanged`).
  - Exposes `CGEventField` source metadata (`kCGEventSourceUnixProcessID`, `kCGEventSourceUserData`, `kCGEventSourceStateID`).
- **Limitations:**
  - **Blocked by `EnableSecureEventInput()`:** Per `<Carbon/.../CarbonEventsCore.h>`, while any process holds Secure Event Input (password fields, keychain dialogs, Terminal Secure Keyboard Entry), keyboard events are withheld from global event taps.
  - **Timeout auto-disable:** WindowServer sends `kCGEventTapDisabledByTimeout` (`0xFFFFFFFE`) or `kCGEventTapDisabledByUserInput` (`0xFFFFFFFF`) and disables the tap if the callback blocks or stalls. Callbacks must never block (dispatch work to a channel/actor) and must explicitly re-enable via `CGEventTapEnable(tap, true)`.
  - **RunLoop requirement:** Must be attached to an active `CFRunLoop` via `CFMachPortCreateRunLoopSource` + `CFRunLoopAddSource`.
  - **App Sandbox:** Incompatible with Mac App Store App Sandbox constraints for arbitrary global input taps.

### 1.2 `IOHIDManager` (`IOKit.framework`)

Defined in `<IOKit/hid/IOHIDManager.h>`, `<IOKit/hid/IOHIDKeys.h>`, and `<IOKit/hid/IOHIDUsageTables.h>`:

- **Capabilities:**
  - Enumerates hardware HID devices directly from IOKit using `IOHIDManagerSetDeviceMatching` / `IOHIDManagerSetDeviceMatchingMultiple` (e.g., `kIOHIDDeviceUsagePageKey = kHIDPage_GenericDesktop` (`0x01`) with `kIOHIDDeviceUsageKey = kHIDUsage_GD_Keyboard` (`0x06`), `kHIDUsage_GD_Mouse` (`0x02`), `kHIDUsage_GD_Pointer` (`0x01`)).
  - Delivers raw `IOHIDValueRef` / input reports via `IOHIDManagerRegisterInputValueCallback` or `IOHIDManagerRegisterInputReportCallback`, scheduled on either a `CFRunLoop` or a modern GCD queue (`IOHIDManagerSetDispatchQueue` + `IOHIDManagerActivate`, macOS 10.15+).
  - **Sees hardware HID only (never `CGEventPost`):** Because `CGEventPost` injects into WindowServer *above* IOKit HID drivers, `IOHIDManager` never receives events posted by `enigo`, `CGEventPost`, or AppleScript `System Events`.
- **Limitations:**
  - **Built-in Trackpad gap:** External USB/Bluetooth mice expose standard `kHIDUsage_GD_Mouse` reports, whereas Apple internal trackpads (`AppleMultitouchDriver` / `AppleHIDTransport`) process multi-touch telemetry through vendor-defined usage pages and proprietary multitouch stacks rather than clean generic mouse deltas. `IOHIDManager` alone is unreliable for MacBook trackpad cursor-jitter detection unless paired with `CGEventTap`.
  - **Blocked by `EnableSecureEventInput()`:** Per Apple Technical Note TN2150 and macOS 10.15+ kernel enforcement, keyboard HID monitoring and `kIOHIDOptionsTypeSeizeDevice` fail/are withheld (`kIOReturnNotPermitted`) while Secure Input is active.
  - **No screen coordinates / no modification:** `IOHIDManagerOpen(..., kIOHIDOptionsTypeNone)` is strictly read-only and reports raw device deltas/usages, not desktop cursor coordinates. Exclusive seizing (`kIOHIDOptionsTypeSeizeDevice`) swallows all input from the device for the entire OS and is unsafe for normal desktop coexistence.

### 1.3 `NSEvent::addGlobalMonitorForEventsMatchingMask` (`AppKit`)

Defined in `<AppKit/NSEvent.h>`:

- **Capabilities:**
  - Simple AppKit block API observing events dispatched to *other* applications.
  - Exposes the underlying `CGEventRef` via `-[NSEvent CGEvent]` (`nsEvent.cgEvent`) to inspect `CGEventField` values.
- **Limitations:**
  - **Misses ULTRON's own windows:** Explicitly documented in `NSEvent.h`: *"Note that your handler will not be called for events that are sent to your own application."* If the **Owner** clicks or presses a key while ULTRON's **HUD** or Settings window is key, the global monitor does not fire unless paired with `addLocalMonitorForEventsMatchingMask`.
  - **Observation-only & asynchronous:** Cannot modify or swallow events.
  - **Blocked by `EnableSecureEventInput()`** for key events.
  - **Main-thread / AppKit lifecycle coupling** and incompatible with Mac App Store App Sandbox.

### 1.4 `global-hotkey` Rust Crate (Carbon `RegisterEventHotKey`)

Backed by HIToolbox `RegisterEventHotKey` / `InstallEventHandler` in `<Carbon/.../CarbonEvents.h>`:

- **Capabilities:**
  - Emits both `HotKeyState::Pressed` (`kEventHotKeyPressed = 5`) and `HotKeyState::Released` (`kEventHotKeyReleased = 6`), supporting hold-to-talk behavior for standard modifier+key chords.
  - **Zero TCC prompts:** WindowServer only notifies the process when the specific registered chord occurs (`kEventParamDirectObject` = `EventHotKeyID`); no keystroke stream is exposed, so neither Accessibility nor Input Monitoring is required.
  - **Immune to `EnableSecureEventInput()`:** Continues firing when password fields or Terminal Secure Keyboard Entry block `CGEventTap` and `IOHIDManager`.
- **Limitations:**
  - **Zero synthetic-event filtering:** `kEventHotKeyPressed` / `kEventHotKeyReleased` carries only `EventHotKeyID`—no `CGEventRef`, no `kCGEventSourceUnixProcessID`, and no `kCGEventSourceUserData`. Furthermore, `CGEventPost(kCGHIDEventTap, ...)` with matching modifier flags **can** trigger `RegisterEventHotKey`. It is **unsafe as the sole verifier** for **Confirm Hotkey** or **Push-to-Talk Hotkey**.
  - **Cannot bind modifier-only keys:** Requires a non-modifier virtual keycode (`inHotKeyCode`) plus modifiers (cannot bind holding `Right Option` or `Fn` alone).
  - **macOS 15 Sequoia `Option`-key regression:** macOS **15.0–15.1** rejected `RegisterEventHotKey` calls using only `Option` (`⌥`) or `Option+Shift` (`⌥⇧`) modifiers with error `-9868` (`eventInternalErr`); Apple reverted this in **macOS 15.2**. Avoid Option-only default hotkeys (ULTRON's `Cmd+Shift+Esc` Kill Switch is unaffected).
  - **Main-thread only:** `CarbonEvents.h` marks `RegisterEventHotKey` *"Not thread safe"*; `global-hotkey` requires initialization and event polling on the main thread.
  - **Frontmost interception:** Frontmost apps (e.g., terminal emulators) or another app holding `kEventHotKeyExclusive`, or macOS 15 Sequoia window-tiling shortcuts, can consume a chord before Carbon dispatches it.

### 1.5 Other Rust Crates (`enigo`, `core-graphics`, `objc2`, `rdev`)

| Crate | Underlying macOS API | Key Findings & Status for ULTRON |
| :--- | :--- | :--- |
| **`enigo`** | `CGEventSource` (`CombinedSessionState`) + `CGEventPost(kCGHIDEventTap)` | **Use for simulation.** Exposes `Settings::event_source_user_data: Option<i64>`, `open_prompt_to_get_permissions`, and `release_keys_when_dropped`. **Caveat:** Unicode/TSM calls (`TSMGetInputSourceProperty`) crash (`_dispatch_assert_queue_fail`) if invoked off the main thread. |
| **`core-graphics`** (`servo/core-graphics-rs`) | Hand-written CoreGraphics wrappers | **Avoid for new code.** Repository was **archived/deprecated in July 2023**; lacks ergonomic/complete `CGEventTap` and `IOHIDManager` coverage. |
| **`objc2-core-graphics` / `objc2-core-foundation`** | Auto-generated Apple SDK bindings (`madsmtm/objc2`) | **Recommended** for custom `CGEventTap`, `CGEventSourceSetUserData`, `CGEventSourceSetLocalEventsSuppressionInterval`, and TCC preflight calls (with thin `IOKit.framework` FFI for `IOHIDManager`). |
| **`rdev`** (`Narsil/rdev`) | `CGEventTapCreate` + `UCKeyTranslate` | **Do not use.** Largely unmaintained upstream; invokes Carbon/TSM `UCKeyTranslate` on background threads (crashes on modern macOS) and lacks clean tap teardown. |

---

## 2. Synthetic Event Distinction & Spoofing Risk

### 2.1 `CGEventField` Inspection (`CGEventTap` / `NSEvent.cgEvent`)

When inspecting a `CGEventRef` via `CGEventGetIntegerValueField`:

- **`kCGEventSourceUnixProcessID` (`41`):**
  - Physical hardware HID events entering through the kernel/`hidd`/WindowServer pipeline carry **`0`**.
  - Synthetic events posted via `CGEventPost` carry the **Unix PID** of the posting process (`> 0`). Used by Chrome Remote Desktop (`ui`/`remoting`) and macOS security tools (e.g., Patrick Wardle / Objective-See's *Synthetic Reality* defenses) to distinguish hardware input from user-space injection.
- **`kCGEventSourceUserData` (`42`):**
  - A 64-bit integer field (`int64_t`) attached via `CGEventSourceSetUserData` or `CGEventSetIntegerValueField`. Defaults to **`0`** for physical hardware events.
- **`kCGEventSourceStateID` (`45`):**
  - `kCGEventSourceStatePrivate` (`-1`), `kCGEventSourceStateCombinedSessionState` (`0`), or `kCGEventSourceStateHIDSystemState` (`1`). Cannot prove physical origin on its own because any `CGEventPost` caller can pass `CGEventSourceCreate(kCGEventSourceStateHIDSystemState)`.

### 2.2 Spoofing Risk Analysis

| Threat Actor | Can it spoof `CGEventTap` metadata? | Can it trigger `RegisterEventHotKey`? | Can it inject into `IOHIDManager`? |
| :--- | :--- | :--- | :--- |
| **ULTRON's own `enigo` / `CGEventPost` loop** | **No** if ULTRON tags events with a per-launch random `event_source_user_data` nonce (or checks `source_pid == getpid()`). | **Yes** (`CGEventPost(kCGHIDEventTap, ...)` can fire Carbon hotkeys). | **No** (architecturally impossible; `CGEventPost` bypasses IOKit HID). |
| **Local app with Accessibility (`kTCCServicePostEvent`)** | **Partially / Yes for `userData`:** Can set arbitrary `kCGEventSourceUserData` (breaking any hardcoded magic number). While WindowServer/TCC governs `kCGEventSourceUnixProcessID` dispatch integrity, relying solely on `CGEventTap` field checks against another Accessibility-permitted app is fragile. | **Yes** (`CGEventPost(kCGHIDEventTap, ...)` triggers Carbon hotkeys with no source inspection). | **No** (`CGEventPost` and AppleScript `System Events` never reach `IOHIDManager`). |
| **Virtual HID driver / entitled daemon** | Yes | Yes | **Only** if signed with Apple's restricted `com.apple.developer.hid.virtual.device` entitlement (`HIDVirtualDevice`/`IOHIDUserDevice`) or a user-approved DriverKit HID extension (`com.apple.developer.driverkit.family.hid.device`). |

**Conclusion for ULTRON:**
- For **Confirm Hotkey** and **Push-to-Talk Hotkey** (where synthetic self-confirmation or third-party macro triggering violates ULTRON's security model), **`IOHIDManager` is the only API that deterministically rejects `CGEventPost`/`enigo` synthetic events without relying on `CGEventField` metadata**.
- For **Physical Input Override** (where a missed trackpad jitter is a UX bug rather than a privilege bypass, and false positives merely stop automation safely), **`CGEventTap` + per-launch secret `kCGEventSourceUserData` nonce + `kCGEventSourceUnixProcessID != getpid()`** is reliable and handles built-in trackpads cleanly.

---

## 3. Exact TCC Permissions on macOS 15 Sequoia

macOS Privacy & Security enforces three distinct TCC services for input:

| API / Mechanism | Required TCC Service | Preflight / Request APIs | Notes on macOS 15 Sequoia |
| :--- | :--- | :--- | :--- |
| **`global-hotkey`** (`RegisterEventHotKey`) | **None** | N/A | Works without Accessibility or Input Monitoring. |
| **`IOHIDManager`** (`IOHIDManagerOpen` / `kIOHIDOptionsTypeNone`) | **Input Monitoring** (`kTCCServiceListenEvent`) | `IOHIDCheckAccess(kIOHIDRequestTypeListenEvent)` / `IOHIDRequestAccess(kIOHIDRequestTypeListenEvent)` | Denials log `TCC deny IOHIDDeviceOpen` / `kIOReturnNotPermitted`. |
| **`CGEventTapCreate`** (`kCGEventTapOptionListenOnly`) | **Input Monitoring** (`kTCCServiceListenEvent`) | `CGPreflightListenEventAccess()` / `CGRequestListenEventAccess()` | Returns `NULL` if denied. |
| **`CGEventTapCreate`** (`kCGEventTapOptionDefault` active filter) | **Accessibility** (`kTCCServiceAccessibility`) (+ Input Monitoring) | `AXIsProcessTrustedWithOptions` | Required to modify or drop events. |
| **`NSEvent::addGlobalMonitorForEventsMatchingMask`** (key events) | **Accessibility** (`kTCCServiceAccessibility`) | `AXIsProcessTrusted()` / `AXIsProcessTrustedWithOptions` | `NSEvent.h` requires Accessibility for key events; fails silently (handler never called) if denied. |
| **`enigo` / `CGEventPost`** (event injection) | **Accessibility** / PostEvent (`kTCCServiceAccessibility` / `kTCCServicePostEvent`) | `CGPreflightPostEventAccess()` / `CGRequestPostEventAccess()` / `AXIsProcessTrustedWithOptions` | `enigo::Settings::open_prompt_to_get_permissions` defaults to `true`. |

### Operational TCC Gotchas on macOS 15 Sequoia

1. **Process Restart Required After Grant:** TCC caches `kTCCServiceListenEvent` (Input Monitoring) per process at launch. Toggling Input Monitoring on in *System Settings → Privacy & Security → Input Monitoring* while ULTRON is running does **not** activate `IOHIDManager` or `CGEventTap` until ULTRON restarts.
2. **Sequoia Toggle-Sync & Code Signature Sensitivity:** Changing a binary's ad-hoc or dev signature invalidates the TCC entry's code requirement / `cdhash`. On macOS 15 Sequoia, users/devs sometimes must remove (`-`) and re-add (`+`) the app in System Settings rather than toggling the switch if TCC state desynchronizes.
3. **One-Shot System Dialogs:** `CGRequestListenEventAccess()` and `IOHIDRequestAccess(kIOHIDRequestTypeListenEvent)` only display the native prompt once per bundle ID; subsequent denied states require guiding the **Owner** to System Settings.

---

## 4. Safe Pattern for Preventing Self-Triggered Physical Input Override

When **Computer Use** drives the mouse and keyboard via `enigo`, ULTRON must ignore its own synthesized events while reacting immediately to real input from the **Owner**:

1. **Generate a Per-Launch Secret Nonce:** At startup, generate a cryptographically random non-zero `i64` (e.g., `let session_nonce: i64 = rand::random()` with `0` disallowed). Never hardcode a constant tag.
2. **Tag Every Outgoing `enigo` Event:** Construct `Enigo` with:
   ```rust
   let settings = enigo::Settings {
       event_source_user_data: Some(session_nonce),
       release_keys_when_dropped: true,
       open_prompt_to_get_permissions: false, // manage TCC onboarding explicitly in HUD
       ..Default::default()
   };
   ```
   (If posting directly via `objc2-core-graphics`, set `CGEventSourceSetUserData(source, session_nonce)` and explicitly set `CGEventSourceSetLocalEventsSuppressionInterval(source, 0.0)` with `kCGEventFilterMaskPermitAllEvents` so macOS's default `0.25` second `kCGEventSuppressionStateSuppressionInterval` never delays or suppresses the **Owner**'s physical mouse/keyboard input right after a synthetic action.)
3. **Filter in the `CGEventTap` (`kCGSessionEventTap`, `kCGEventTapOptionListenOnly`) Callback:**
   - First check `type`: if `kCGEventTapDisabledByTimeout` or `kCGEventTapDisabledByUserInput`, call `CGEventTapEnable(tap, true)` and return immediately.
   - Read `user_data = CGEventGetIntegerValueField(event, kCGEventSourceUserData)` and `source_pid = CGEventGetIntegerValueField(event, kCGEventSourceUnixProcessID)`.
   - **Ignore self-generated events:** If `user_data == session_nonce || source_pid == std::process::id() as i64`, return `event` without triggering override.
   - **Ignore non-hardware synthetic events:** Require `source_pid == 0` (and `user_data == 0`) so other background apps' synthetic events do not falsely look like physical **Owner** activity.
   - **Apply jitter threshold for pointer motion:** Accumulate displacement (`hypot(dx, dy)` or distance from last synthetic cursor target) on `kCGEventMouseMoved` / dragged events and trigger `security.abort` only once cumulative physical movement exceeds the jitter threshold (e.g., > 5 px), or immediately on any physical mouse button down, scroll wheel, or keyboard event.
4. **Isolate Confirm & Push-to-Talk Hotkeys on `IOHIDManager`:** Never accept Confirm Hotkey or Push-to-Talk Hotkey solely from `CGEventTap` or `global-hotkey` without verifying the key event came through `IOHIDManager` (`kIOHIDOptionsTypeNone`, `kHIDPage_GenericDesktop` + `kHIDUsage_GD_Keyboard`).

---

## Primary Sources

- Apple MacOSX SDK (`MacOSX.sdk`):
  - `CoreGraphics.framework/Headers/CGEvent.h` (`CGEventTapCreate`, `CGEventPost`, `CGPreflightListenEventAccess`, `CGPreflightPostEventAccess`, `CGEventTapEnable`)
  - `CoreGraphics.framework/Headers/CGEventTypes.h` (`CGEventField` constants `41`–`45`, `CGEventTapOptions`, `kCGEventTapDisabledByTimeout`)
  - `CoreGraphics.framework/Headers/CGEventSource.h` (`CGEventSourceSetUserData`, `CGEventSourceSetLocalEventsSuppressionInterval`)
  - `CoreGraphics.framework/Headers/CGRemoteOperation.h` (`CGEventFilterMask`, `CGEventSuppressionState`)
  - `IOKit.framework/Headers/hid/IOHIDManager.h`, `IOHIDKeys.h`, `IOHIDUsageTables.h`, `hidsystem/IOHIDLib.h` (`IOHIDCheckAccess`, `IOHIDRequestAccess`, `kIOHIDRequestTypeListenEvent`, `kIOHIDOptionsTypeSeizeDevice`)
  - `AppKit.framework/Headers/NSEvent.h` (`addGlobalMonitorForEventsMatchingMask:handler:`)
  - `Carbon.framework/Frameworks/HIToolbox.framework/Headers/CarbonEvents.h` (`RegisterEventHotKey`, `kEventHotKeyPressed`, `kEventHotKeyReleased`) & `CarbonEventsCore.h` (`EnableSecureEventInput`, `IsSecureEventInputEnabled`)
- Apple Technical Note TN2150 (*Using Secure Event Input Fairly*) & Apple Developer Documentation (`com.apple.developer.hid.virtual.device` / `HIDVirtualDevice`)
- Chromium macOS source (`chromium.googlesource.com`: `kCGEventSourceUnixProcessID` & `kCGEventSourceStateHIDSystemState` origin checks)
- Patrick Wardle / Objective-See (*Synthetic Reality*, `macsysadmin.se`: `kCGEventSourceUnixProcessID` inspection & synthetic click security)
- Rust Crate Sources & Documentation:
  - [`tauri-apps/global-hotkey`](https://github.com/tauri-apps/global-hotkey) / [`docs.rs/global-hotkey`](https://docs.rs/global-hotkey/) (and macOS 15.0–15.2 `RegisterEventHotKey` Option-key `-9868` regression)
  - [`enigo-rs/enigo`](https://github.com/enigo-rs/enigo) / [`docs.rs/enigo`](https://docs.rs/enigo/) (`Settings::event_source_user_data`, `CGEventSourceStateID::CombinedSessionState`, TSM main-thread requirement)
  - [`servo/core-graphics-rs`](https://github.com/servo/core-graphics-rs) (archived July 2023) & [`madsmtm/objc2`](https://github.com/madsmtm/objc2) (`objc2-core-graphics`)
  - [`Narsil/rdev`](https://github.com/Narsil/rdev) (unmaintained status, `UCKeyTranslate` threading crash)
