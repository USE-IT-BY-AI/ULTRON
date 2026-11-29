# macOS Deterministic Capabilities Inventory (`SIRI_CAPABILITIES.md`)

**Target System Inspected:** macOS `26.5.2` (Build `25F84`, ARM64)  
**Purpose:** Capability catalog for **ULTRON's Hybrid Router** — mapping deterministic Native OS Tools (Rust FFI / macOS Frameworks / AppleScript / JXA / CLI / Shortcuts / URL Schemes) vs. tasks that require a Shortcuts bridge or AI **Computer Use** fallback.

---

## 1. Inspection Methodology & Key Findings

This inventory was compiled by inspecting publicly exposed automation interfaces on this machine:

1. **AppleScript / OSA Scripting Dictionaries (`.sdef`):**
   - Core Services: `Finder.sdef`, `SystemEvents.sdef`, `StandardAdditions.sdef`, `ImageEvents.sdef`, `VoiceOver.sdef`, `Shortcuts.sdef`
   - System Apps: `com.apple.Music.sdef`, `com.apple.TV.sdef`, `iCal.sdef` (Calendar), `Reminders.sdef`, `Notes.sdef`, `Mail.sdef`, `Messages.sdef`, `Contacts.sdef`, `Photos.sdef`, `QuickTimePlayerX.sdef`, `SystemPreferences.sdef` (System Settings), `Safari.sdef`, `Terminal.sdef`, `Bluetooth File Exchange.sdef`
   - Installed 3rd-Party Scriptable Apps observed on this host: `Google Chrome`, `Arc`, `Spotify`, `Ghostty`, `UTM`, `Pages`, `cmux`
2. **AppIntents & Siri/Shortcuts Metadata (`extract.actionsdata` & `.loctable`):**
   - 53 `ExtensionKit` bundles under `/System/Library/ExtensionKit/Extensions/*.appex` (including `AccessibilitySettingsWidgetExtension`, `BatterySettingsIntentsExtension`, `BluetoothSettingsAppIntentsWidgetExtension`, `ControlCenterSettingsIntents`, `DesktopSettingsIntents`, `DisplaysSettingsIntentsExtension`, `DoNotDisturbAppIntents`, `LockScreenIntentsExtension`, `MediaRemoteAppIntentsExtension`, `NetworkSettingsIntents`, `SoundIntentsExtension`, `VPNAppIntentWidgetExtension`, `WritingToolsAppIntentsExtension`, etc.)
   - System app `Metadata.appintents/extract.actionsdata` (`Finder`, `Dock`, `ControlCenter` DisplayControls, `WindowManager`, `WallpaperAgent`, `Screenshot`, `Print Center`, `Notes`, `Reminders`, `Mail`, `Messages`, `VoiceMemos`, `Weather`, `Home`, `Books`, `Podcasts`, `Preview`, `Calculator`, `Freeform`, `Journal`, `Shortcuts`, `ActionKit`)
   - `ClockAppIntentsSupport.framework` (`AppIntents.loctable`) and `ActionKit.framework` (`Localizable.loctable`)
3. **macOS System URL Schemes (`CFBundleURLTypes` in system `Info.plist` files):**
   - Verified schemes including `x-apple.systempreferences:`, `facetime:`, `facetime-audio:`, `tel:`, `sms:`, `imessage:`, `mailto:`, `dict:`, `maps:`, `notes:`, `x-apple-reminderkit:`, `ical:`, `webcal:`, `addressbook:`, `music:`, `podcasts:`, `shortcuts:`, `weather:`, `stocks:`, `findmy:`, `vnc:`, `ssh:`
4. **Standard macOS CLI Utilities Verified on Host:**
   - `/usr/bin/osascript`, `/usr/bin/mdfind`, `/usr/bin/mdls`, `/usr/bin/pmset`, `/usr/bin/open`, `/usr/sbin/networksetup`, `/usr/bin/shortcuts`, `/usr/bin/defaults`, `/usr/sbin/screencapture`, `/usr/bin/pbcopy`, `/usr/bin/pbpaste`, `/usr/bin/say`, `/usr/bin/caffeinate`, `/usr/sbin/diskutil`, `/usr/bin/tmutil`, `/usr/sbin/system_profiler`, `/usr/bin/lsappinfo`, `/usr/bin/sips`, `/usr/bin/textutil`, `/usr/bin/afplay`, `/usr/sbin/scutil`, `/usr/bin/lp`, `/usr/bin/lpstat`, `/usr/bin/killall`, `/usr/bin/pkill`

### Critical Architectural Takeaways for ULTRON's Hybrid Router

- **Direct Native APIs Beat `osascript` for Latency & Reliability:** Whenever a Rust/Swift helper can call macOS frameworks directly (`NSWorkspace`, `CoreAudio`, `CGWindowList`, `AXUIElement`, `EventKit`, `Contacts`, `CoreWLAN`), avoid spawning `osascript` subprocesses (~50–200 ms overhead + TCC Automation prompt per target app).
- **AppIntents Gap (`shortcuts run` Bridge):** macOS exposes hundreds of modern Siri/Settings actions via **AppIntents** (e.g., WindowManager tiling, Clock timers/alarms, Focus/DND, Night Shift, True Tone, Low Power Mode, AirDrop, VPN toggle, Voice Memos). However, Apple does **not** provide a public CLI to invoke arbitrary AppIntents by ID. Deterministic execution requires either:
  1. A native framework/CLI/AppleScript alternative, **or**
  2. A pre-installed ULTRON Shortcuts pack invoked via `shortcuts run "<name>"` (currently only 1 user shortcut `"Work space"` exists on this host), **or**
  3. Falling back to **Computer Use** when neither API nor pre-registered Shortcut exists.
- **TCC Permissions Required by ULTRON:**
  - **Accessibility (`AXUIElement`)**: Window management, UI element inspection/clicking (`System Events` Processes Suite), synthetic keystrokes.
  - **Automation (AppleEvents)**: Controlling `Finder`, `Mail`, `Messages`, `Notes`, `Music`, `Safari`, `Calendar`, `Reminders`, `Terminal`.
  - **Full Disk Access / Files & Folders**: Searching/modifying protected user folders (`Desktop`, `Documents`, `Downloads`) or reading Mail/Messages databases.
  - **Calendar / Reminders / Contacts**: Direct `EventKit` and `Contacts` framework access.
  - **Screen Recording**: `screencapture` / `CGWindowListCreateImage` / `ScreenCaptureKit`.

---

## 2. Risk Level & Execution Tiers

| Risk Level | Meaning in ULTRON Hybrid Router |
| :--- | :--- |
| **Safe** | Read-only queries, reversible UI/playback/focus/display adjustments, opening apps/files/URLs. Executes immediately without confirmation. |
| **Sensitive (Requires Confirmation)** | Destructive, irreversible, externally visible, security-altering, or privileged operations (deleting/moving files, emptying Trash, sending messages/emails, placing calls, power off/restart/logout, modifying network/DNS/VPN/system defaults, running arbitrary scripts). Must pass ULTRON's Confirmation Gate (Strict voiceprint, or Touch ID / HUD fallback). |

---

## 3. Domain Inventory

### 3.1 Domain 1: App Management & Process Control

Sources: `open(1)`, `lsappinfo(8)`, `SystemEvents.sdef` (`Processes Suite`), `Finder.sdef`, `NSWorkspace` (`AppKit`), `killall(1)` / `pkill(1)`.

| Action Name | Example Voice Command | Required Parameters | Best Deterministic Execution Method | Risk Level |
| :--- | :--- | :--- | :--- | :--- |
| **Launch / Activate App** | "Open Spotify" / "Switch to Safari" | `app_name` (or `bundle_id`) | **Rust (`NSWorkspace`)** `openApplication(at:)` or CLI: `open -a "<app_name>"` / `open -b "<bundle_id>"` | **Safe** |
| **Launch New App Instance** | "Open a new window of Terminal fresh" | `app_name`, `fresh?: bool` | **CLI:** `open -n -a "<app_name>"` (add `-F` for fresh state) | **Safe** |
| **Open App in Background** | "Launch Slack in the background" | `app_name` | **CLI:** `open -g -a "<app_name>"` (or `-j` hidden) | **Safe** |
| **Quit App Gracefully** | "Quit Music" / "Close Safari" | `app_name` | **Rust (`NSRunningApplication.terminate()`)** or AppleScript: `tell application "<app_name>" to quit` | **Safe** (prompts on unsaved docs) |
| **Force Quit App / Process** | "Force quit Chrome" | `app_name` (or `pid`) | **Rust (`NSRunningApplication.forceTerminate()`)** or CLI: `killall -9 "<process_name>"` / `kill -9 <pid>` | **Sensitive (Requires Confirmation)** |
| **Hide / Unhide App** | "Hide Mail" / "Show Finder" | `app_name`, `visible: bool` | **Rust (`NSRunningApplication.hide()` / `unhide()`)** or AppleScript (`System Events`): `set visible of process "<app_name>" to false` | **Safe** |
| **Hide All Other Apps** | "Hide everything except VS Code" | `keep_app_name` | **Rust (`NSWorkspace` / `NSRunningApplication`)** or AppleScript (`System Events`): `set visible of (every process whose name is not "<app>") to false` | **Safe** |
| **List Running Apps** | "What apps are currently open?" | *(none)* | **Rust (`NSWorkspace.runningApplications`)** or CLI: `lsappinfo list` / AppleScript (`System Events`): `get name of every application process whose background only is false` | **Safe** |
| **Get Frontmost App** | "Which app am I in?" | *(none)* | **Rust (`NSWorkspace.frontmostApplication`)** or CLI: `lsappinfo front` / AppleScript (`System Events`) | **Safe** |
| **List Installed Apps** | "Do I have Obsidian installed?" | `query?: string` | **CLI:** `mdfind "kMDItemContentType == 'com.apple.application-bundle'"` or scan `/Applications` & `/System/Applications` | **Safe** |
| **Manage Login Items** | "Show my login items" / "Add Spotify to login items" | `item_path?: string`, `hidden?: bool` | **AppleScript (`System Events` Login Items Suite):** `get/make new login item` (or `ServiceManagement` `SMAppService`) | **Sensitive (Requires Confirmation)** (on add/remove); **Safe** (on list) |

---

### 3.2 Domain 2: Window Management, Spaces & UI Automation

Sources: `WindowManagerControlsExtension` (`extract.actionsdata`), `DesktopSettingsIntents`, `Finder.sdef`, `Terminal.sdef`, `SystemEvents.sdef` (`Processes Suite`), CoreGraphics (`CGWindowListCopyWindowInfo`), Accessibility API (`AXUIElement`).

> **Note:** macOS Sequoia/Tahoe's built-in `WindowManager` AppIntents (`TwoUpTileAction`, `ThreeUpTileAction`, `CornersTileAction`, `MissionControlAction`, `AppExposeAction`, `ShowDesktopAction`, `StageManagerToggleIntent`) are exposed to Siri/Shortcuts, not directly via CLI. For deterministic, zero-latency window snapping in Rust, **Accessibility (`AXUIElement`)** setting `AXPosition` & `AXSize` on the focused window is far faster and more flexible than `WindowManager` intents.

| Action Name | Example Voice Command | Required Parameters | Best Deterministic Execution Method | Risk Level |
| :--- | :--- | :--- | :--- | :--- |
| **List Open Windows** | "What windows are open?" | `app_name?: string` | **Rust (`CGWindowListCopyWindowInfo` + `AXUIElement`)** | **Safe** |
| **Focus / Raise Window** | "Switch to the Downloads Finder window" | `app_name`, `window_title` | **Rust (`AXUIElement` `kAXRaiseAction` + `NSRunningApplication.activate`)** or AppleScript (`System Events`) | **Safe** |
| **Move / Resize / Snap Window** | "Tile this window to the left half" / "Maximize Safari" | `target_window` (default: focused), `preset` (`left_half`, `right_half`, `maximize`, `center`, `top_left`, etc.) or `bounds` | **Rust (`AXUIElement`: set `kAXPositionAttribute` & `kAXSizeAttribute` relative to `NSScreen.visibleFrame`)** | **Safe** |
| **Minimize / Unminimize Window** | "Minimize this window" | `app_name?: string`, `window_title?: string` | **Rust (`AXUIElement`: `kAXMinimizedAttribute`)** or AppleScript: `set miniaturized of window 1 to true` | **Safe** |
| **Close Window / Tab** | "Close this window" | `app_name?: string` | **Rust (`AXUIElement`: press `kAXCloseButtonAttribute`)** or AppleScript: `tell app "<app>" to close front window` | **Safe** (apps prompt on unsaved work) |
| **Toggle Full Screen** | "Make this window full screen" | `app_name?: string` | **Rust (`AXUIElement`: `AXFullScreen` attribute)** | **Safe** |
| **Tile Two/Three Windows** | "Tile Safari left and Terminal right" | `layout` (`two_up`, `three_up`, `corners`) | **Rust (`AXUIElement`)** (recommended) or **Shortcuts Bridge** (`TwoUpTileAction`, `ThreeUpTileAction`, `CornersTileAction`) | **Safe** |
| **Show Desktop / Mission Control / App Exposé** | "Show desktop" / "Open Mission Control" | `view` (`desktop`, `mission_control`, `app_expose`) | **CLI:** `open -a "Mission Control"` (or `open -b com.apple.exposelauncher`), or **Shortcuts Bridge** (`ShowDesktopAction`, `MissionControlAction`, `AppExposeAction`) | **Safe** |
| **Toggle Stage Manager** | "Turn on Stage Manager" | `enabled: bool` | **CLI/Defaults + Shortcuts Bridge:** `StageManagerToggleIntent` (`WindowManagerControlsExtension`) or `defaults write com.apple.WindowManager GloballyEnabled -bool <true/false>` | **Safe** |
| **Click Menu Bar Item / UI Element** | "Click File then Export in Preview" | `app_name`, `menu_path` (or `element_name`) | **Rust (`AXUIElement` menu traversal)** or AppleScript (`System Events` `click menu item ... of menu ... of menu bar 1`) | **Safe** (read/nav) / **Sensitive** (destructive menu items) |
| **Send Keystroke / Shortcut** | "Press Command S" / "Type hello" | `key` / `text`, `modifiers?: list` | **Rust (`CGEventCreateKeyboardEvent` / `CGEventPost`)** or AppleScript (`System Events` `keystroke` / `key code`) | **Sensitive (Requires Confirmation)** (if typing into arbitrary UI or destructive shortcuts) |

---

### 3.3 Domain 3: File Search, Navigation & Filesystem Management

Sources: `mdfind(1)`, `mdls(1)`, `Finder.sdef`, `Finder/extract.actionsdata`, `StandardAdditions.sdef`, `SystemEvents.sdef` (`Disk-Folder-File Suite`), `open(1)`, `sips(1)`, `textutil(1)`, `diskutil(8)`.

| Action Name | Example Voice Command | Required Parameters | Best Deterministic Execution Method | Risk Level |
| :--- | :--- | :--- | :--- | :--- |
| **Spotlight File Search** | "Find PDFs about drones modified this week" | `query`, `scope_dir?: path`, `file_type?: string`, `limit?: int` | **CLI / Rust (`MDQuery` C API or `mdfind`)**: `mdfind -onlyin <dir> "<spotlight_predicate>"` | **Safe** |
| **Search File by Name** | "Find the file ULTRON.md" | `filename`, `scope_dir?: path` | **CLI:** `mdfind -name "<filename>"` (with `-onlyin <dir>`) | **Safe** |
| **Get File Metadata** | "When was dos_traffic.pcap created and how big is it?" | `path` | **Rust (`std::fs::metadata`)** + **CLI:** `mdls "<path>"` (for Spotlight tags, dimensions, author, duration) | **Safe** |
| **Open File / Folder** | "Open my Downloads folder" / "Open weekly-planner.pdf" | `path`, `app_name?: string` | **CLI:** `open "<path>"` (or `open -a "<app>" "<path>"`) | **Safe** |
| **Reveal File in Finder** | "Show that file in Finder" | `path` | **CLI:** `open -R "<path>"` (or AppleScript `Finder`: `reveal POSIX file "<path>"`) | **Safe** |
| **Get Finder Selection** | "What files do I have selected in Finder?" | *(none)* | **AppleScript (`Finder`):** `tell application "Finder" to get selection` -> POSIX paths | **Safe** |
| **Create Folder** | "Create a folder called Assets on my Desktop" | `parent_path`, `folder_name` | **Rust (`std::fs::create_dir_all`)** | **Safe** |
| **Copy / Duplicate File or Folder** | "Copy report.pdf to Documents" | `source_paths`, `dest_dir`, `overwrite?: bool` | **Rust (`std::fs::copy` / recursive copy)** | **Safe** (unless `overwrite=true`) |
| **Move / Rename File or Folder** | "Move screenshot.png to Pictures" / "Rename draft.txt to final.txt" | `source_path`, `dest_path` | **Rust (`std::fs::rename`)** or AppleScript `Finder` `move` | **Sensitive (Requires Confirmation)** (per ULTRON.md Security Section 5) |
| **Move File to Trash** | "Delete old_notes.txt" | `paths` | **Rust (`trash` crate / `NSFileManager.trashItem(at:resultingItemURL:)`)** or AppleScript `Finder`: `delete POSIX file "<path>"` | **Sensitive (Requires Confirmation)** |
| **Empty Trash** | "Empty the trash" | `security?: bool` | **AppleScript (`Finder`):** `tell application "Finder" to empty trash` | **Sensitive (Requires Confirmation)** |
| **Compress / Archive Files** | "Zip the ULTRON folder" | `source_paths`, `output_zip_path` | **CLI:** `ditto -c -k --sequesterRsrc --keepParent "<src>" "<dest.zip>"` or `zip -r` | **Safe** |
| **Convert / Resize Image** | "Resize banner.png to 1200px wide" / "Convert photo.heic to jpg" | `input_path`, `output_path`, `width/height/format` | **CLI:** `sips -Z <max_px> "<in>" --out "<out>"` / `sips -s format jpeg` (or `Image Events` AppleScript) | **Safe** (when writing new file); **Sensitive** (if overwriting in-place) |
| **Convert Document Format** | "Convert notes.rtf to plain text" | `input_path`, `format` (`txt`, `html`, `rtf`, `docx`) | **CLI:** `textutil -convert <fmt> "<input>" -output "<output>"` | **Safe** |
| **List / Mount / Eject Disks** | "Eject my USB drive" / "What drives are mounted?" | `disk_name` (for eject) | **CLI:** `diskutil list` (Safe) / `diskutil eject "<disk>"` or AppleScript `Finder` `eject` | **Safe** (list) / **Sensitive** (eject) |
| **List Finder / System Folders** | "Open my Desktop / Documents / Applications" | `domain_folder` | **CLI:** `open ~/Desktop` or AppleScript `path to desktop folder` (`StandardAdditions.sdef`) | **Safe** |

---

### 3.4 Domain 4: System Settings, Display, Power & Hardware Controls

Sources: `pmset(1)`, `caffeinate(8)`, `system_profiler(8)`, `defaults(1)`, `SystemEvents.sdef` (`Appearance`, `Dock`, `Screen Saver`, `Power`, `Security`), `SystemPreferences.sdef`, `ControlCenter/DisplayControls`, `BatterySettingsIntentsExtension`, `DisplaysSettingsIntentsExtension`, `LockScreenIntentsExtension`, `DockControls`, `WallpaperIntents`, `TimeMachineSettingsIntents`, `tmutil(8)`.

| Action Name | Example Voice Command | Required Parameters | Best Deterministic Execution Method | Risk Level |
| :--- | :--- | :--- | :--- | :--- |
| **Lock Screen** | "Lock my Mac" | *(none)* | **CLI / Private LoginSession API:** `pmset displaysleepnow` (if require-password-on-sleep) or `SACLockScreenImmediate` (Login framework) or `CGSession -suspend` / **Shortcuts Bridge** (`LockScreenIntent`) | **Safe** |
| **Put Display to Sleep** | "Turn off the screen" | *(none)* | **CLI:** `pmset displaysleepnow` | **Safe** |
| **Sleep Computer** | "Put my Mac to sleep" | *(none)* | **CLI:** `pmset sleepnow` (or AppleScript `System Events`: `sleep`) | **Sensitive (Requires Confirmation)** |
| **Keep Mac Awake (Caffeinate)** | "Keep my Mac awake for 2 hours" | `duration_seconds?: int`, `prevent_display_sleep?: bool` | **CLI:** `caffeinate -d -i -t <seconds>` (spawned managed background task) | **Safe** |
| **Restart / Shut Down / Log Out** | "Restart my Mac" / "Shut down" | `action` (`restart`, `shutdown`, `logout`) | **AppleScript (`System Events` Power Suite):** `restart` / `shut down` / `log out` | **Sensitive (Requires Confirmation)** |
| **Get Battery & Power Status** | "What's my battery percentage?" | *(none)* | **CLI / Rust (`IOPSCopyPowerSourcesInfo`):** `pmset -g batt` | **Safe** |
| **Toggle Low Power Mode** | "Turn on Low Power Mode" | `enabled: bool` | **CLI (needs sudo via `pmset -a lowpowermode <0/1>`)** or **Shortcuts Bridge** (`ToggleLowPowerModeIntent` — runs without sudo prompt!) | **Safe** |
| **Toggle Dark Mode** | "Switch to Dark Mode" | `enabled: bool` (or `toggle`) | **AppleScript (`System Events` Appearance Suite):** `tell app "System Events" to tell appearance preferences to set dark mode to <true/false>` | **Safe** |
| **Set Display Brightness** | "Set brightness to 60%" | `level` (`0.0`–`1.0`) | **Rust (`DisplayServicesSetBrightness` / `CoreDisplay`)** or **Shortcuts Bridge** (`SetBrightness`) | **Safe** |
| **Toggle Night Shift / True Tone** | "Turn on Night Shift" / "Disable True Tone" | `enabled: bool` | **Swift/Rust (`CoreBrightness` private framework)** or **Shortcuts Bridge** (`SetNightShiftEnabledIntent`, `SetTrueToneEnabledIntent`) | **Safe** |
| **Start / Stop Screen Saver** | "Start the screen saver" | `action` (`start`, `stop`) | **AppleScript (`System Events` Screen Saver Suite):** `start current screen saver` / `stop current screen saver` | **Safe** |
| **Set Wallpaper** | "Change my wallpaper to space.jpg" | `image_path`, `all_spaces?: bool` | **Rust (`NSWorkspace.setDesktopImageURL`)** or AppleScript (`System Events` Desktop Suite) | **Safe** |
| **Configure Dock (Auto-hide / Size / Position)** | "Auto-hide the Dock" / "Move Dock to the left" | `autohide?: bool`, `size?: float`, `edge?: left\|bottom\|right` | **AppleScript (`System Events` Dock Preferences Suite):** `set autohide of dock preferences to true` | **Safe** |
| **Toggle Focus / Do Not Disturb** | "Turn on Do Not Disturb" / "Enable Work focus" | `focus_name`, `enabled: bool` | **Shortcuts Bridge** (`SetFocusState` in `DoNotDisturbAppIntents.appex`) | **Safe** |
| **Open Specific System Settings Pane** | "Open Bluetooth settings" / "Open Privacy & Security" | `pane_anchor` (e.g., `com.apple.BluetoothSettings`, `com.apple.Network-Settings.extension`, `com.apple.Sound-Settings.extension`) | **CLI:** `open "x-apple.systempreferences:<pane_id>"` or AppleScript (`System Settings` `reveal pane id ...`) | **Safe** |
| **Get Hardware / System Info** | "What Mac model and RAM do I have?" | `category` (`SPHardwareDataType`, `SPDisplaysDataType`, `SPAudioDataType`, `SPStorageDataType`) | **CLI:** `system_profiler -json <DataType>` / `sysctl` / `sw_vers` | **Safe** |
| **Check / Trigger Time Machine Backup** | "Start a Time Machine backup" / "When was my last backup?" | `action` (`status`, `latestbackup`, `startbackup`) | **CLI:** `tmutil status` / `tmutil latestbackup` (Safe) / `tmutil startbackup` (Sensitive) | **Safe** (status) / **Sensitive** (start/delete) |
| **Check for macOS Software Updates** | "Check for system updates" | *(none)* | **CLI:** `softwareupdate -l` or **Shortcuts Bridge** (`CheckForUpdatesIntent`) | **Safe** |

---

### 3.5 Domain 5: Networking, Connectivity & AirDrop/VPN

Sources: `networksetup(8)`, `scutil(8)`, `SystemEvents.sdef` (`Network Preferences Suite`), `CoreWLAN`, `IOBluetooth`, `BluetoothSettingsAppIntentsWidgetExtension`, `VPNAppIntentWidgetExtension`, `AirDropHandoffIntentsExtension`.

| Action Name | Example Voice Command | Required Parameters | Best Deterministic Execution Method | Risk Level |
| :--- | :--- | :--- | :--- | :--- |
| **Toggle Wi-Fi Power** | "Turn Wi-Fi off" / "Turn on Wi-Fi" | `device` (e.g., `en0`, auto-detected via `networksetup -listallhardwareports`), `state` (`on` \| `off`) | **CLI:** `networksetup -setairportpower <device> <on/off>` (or Rust `CoreWLAN` `setPower`) | **Sensitive (Requires Confirmation)** (turning off disconnects network/cloud AI!) |
| **Get Current Wi-Fi & IP Info** | "What Wi-Fi am I connected to?" / "What is my IP?" | `service_name` (e.g., `Wi-Fi`) | **CLI:** `networksetup -getairportnetwork <dev>` / `networksetup -getinfo "<service>"` / `ipconfig getifaddr en0` | **Safe** |
| **Connect to Wi-Fi Network** | "Connect to OfficeWiFi" | `device`, `ssid`, `password?: string` | **CLI:** `networksetup -setairportnetwork <dev> "<ssid>" [password]` (or `CoreWLAN`) | **Sensitive (Requires Confirmation)** |
| **Toggle Bluetooth** | "Turn Bluetooth on" / "Turn off Bluetooth" | `enabled: bool` | **Rust/Swift (`IOBluetooth` `IOBluetoothPreferenceSetControllerPowerState`)** or **Shortcuts Bridge** (`UpdateBluetoothPowerEntityValueIntent`) | **Sensitive (Requires Confirmation)** (disconnects voice mic/peripherals if wireless!) |
| **Connect / Disconnect VPN** | "Connect to my Work VPN" | `vpn_name`, `action` (`connect` \| `disconnect`) | **CLI:** `scutil --nc start "<vpn_name>"` / `scutil --nc stop "<vpn_name>"` (or `System Events` `connect`/`disconnect` service) | **Sensitive (Requires Confirmation)** |
| **List VPN / Network Services** | "What VPNs are configured?" | *(none)* | **CLI:** `scutil --nc list` / `networksetup -listallnetworkservices` | **Safe** |
| **Switch Network Location** | "Switch network location to Work" | `location_name` | **CLI:** `networksetup -switchtolocation "<name>"` | **Sensitive (Requires Confirmation)** |
| **Configure DNS / Proxy** | "Set DNS to Cloudflare 1.1.1.1" | `service`, `dns_servers` / `proxy` | **CLI:** `networksetup -setdnsservers "<service>" 1.1.1.1` | **Sensitive (Requires Confirmation)** |
| **Set AirDrop Receiving Mode** | "Set AirDrop to Contacts Only" / "Turn off AirDrop" | `mode` (`Off`, `Contacts Only`, `Everyone`) | **Shortcuts Bridge** (`UpdateAirDropEntityValueIntent` / `Set AirDrop Receiving`) | **Sensitive (Requires Confirmation)** |
| **Run Network Speed / Quality Test** | "Test my internet speed" | *(none)* | **CLI:** `networkQuality -c` (built-in macOS JSON output) | **Safe** |

---

### 3.6 Domain 6: Media, Audio, Speech & Screen Capture

Sources: `StandardAdditions.sdef` (`set volume`, `get volume settings`, `say`, `beep`), `com.apple.Music.sdef`, `com.apple.TV.sdef`, `QuickTimePlayerX.sdef`, `VoiceMemos/extract.actionsdata`, `Screenshot/extract.actionsdata`, `screencapture(1)`, `say(1)`, `afplay(1)`, `CoreAudio`, `MediaRemote`.

| Action Name | Example Voice Command | Required Parameters | Best Deterministic Execution Method | Risk Level |
| :--- | :--- | :--- | :--- | :--- |
| **Set Output Volume** | "Set volume to 50%" / "Turn volume up" | `level` (`0`–`100`) or `delta` | **Rust (`CoreAudio` `kAudioHardwareServiceDeviceProperty_VirtualMainVolume`)** or AppleScript: `set volume output volume <0-100>` | **Safe** |
| **Mute / Unmute Output Audio** | "Mute the Mac" / "Unmute audio" | `muted: bool` | **Rust (`CoreAudio` `kAudioDevicePropertyMute`)** or AppleScript: `set volume output muted <true/false>` | **Safe** |
| **Set Input (Mic) Volume** | "Set microphone volume to 80%" | `level` (`0`–`100`) | **Rust (`CoreAudio`)** or AppleScript: `set volume input volume <0-100>` | **Safe** |
| **Get Volume Settings** | "What's my current volume?" | *(none)* | **Rust (`CoreAudio`)** or AppleScript: `get volume settings` | **Safe** |
| **Switch Audio Output / Input Device** | "Switch audio to AirPods" | `device_name`, `role` (`output` \| `input`) | **Rust (`CoreAudio` `kAudioHardwarePropertyDefaultOutputDevice`)** or **Shortcuts Bridge** (`ConnectToSpeakerIntent`) | **Safe** |
| **Global Media Playback Control** | "Play" / "Pause" / "Next track" / "Previous track" | `command` (`play`, `pause`, `toggle`, `next`, `previous`) | **Rust (`MediaRemote` / HID media key `NX_KEYTYPE_PLAY` / `NEXT` / `PREVIOUS`)** — works for Spotify, Chrome, Music, etc. | **Safe** |
| **Apple Music Control & Search** | "Play my Chill playlist in Music" / "What song is playing?" | `action`, `query?: string`, `playlist?: string` | **AppleScript (`Music.app`):** `play`, `pause`, `next track`, `current track`, `search playlist 1 for "<q>"`, `AirPlay devices` | **Safe** |
| **Spotify Control (3rd-Party `.sdef`)** | "Play next song on Spotify" / "What's playing on Spotify?" | `action` (`play`, `pause`, `next track`, `current track`, `sound volume`) | **AppleScript (`Spotify.app` `/Applications/Spotify.app/Contents/Resources/Spotify.sdef`)** | **Safe** |
| **Apple TV Playback** | "Pause Apple TV" | `action` | **AppleScript (`TV.app` `com.apple.TV.sdef`):** `play`, `pause`, `playpause`, `stop` | **Safe** |
| **Text-to-Speech (`say`)** | "Read this text aloud" | `text`, `voice?: string`, `rate?: int` | **CLI / Rust (`AVSpeechSynthesizer`):** `say [-v <voice>] [-r <wpm>] "<text>"` (or AppleScript `say`) | **Safe** |
| **Play Sound File** | "Play chime.wav" | `file_path` | **CLI / Rust (`AVAudioPlayer`):** `afplay "<path>"` | **Safe** |
| **Take Screenshot** | "Take a screenshot" / "Screenshot to clipboard" | `mode` (`fullscreen`, `window`, `selection`), `output_path` (or `clipboard: bool`) | **CLI:** `screencapture -x [-c \| -w \| -i] "<path.png>"` | **Safe** |
| **Record Screen / Audio / Movie** | "Start a screen recording" / "Record a voice memo" | `type` (`screen`, `audio`, `movie`), `output_path?: path` | **AppleScript (`QuickTime Player`):** `new screen recording` / `new audio recording` + `start` / `stop` or **Shortcuts Bridge** (`RecordVoiceMemoIntent` / `StopRecording`) | **Sensitive (Requires Confirmation)** (recording mic/screen involves privacy) |

---

### 3.7 Domain 7: Calendar, Reminders, Notes & Clock

Sources: `iCal.sdef`, `Reminders.sdef`, `Notes.sdef`, `Notes/extract.actionsdata`, `Reminders/extract.actionsdata`, `ClockAppIntentsSupport.framework` (`AppIntents.loctable`), `EventKit`.

| Action Name | Example Voice Command | Required Parameters | Best Deterministic Execution Method | Risk Level |
| :--- | :--- | :--- | :--- | :--- |
| **Query Calendar Events** | "What's on my calendar today?" | `start_date`, `end_date`, `calendar_name?: string` | **Rust/Swift (`EventKit` `EKEventStore.events(matching:)`)** (100x faster than AppleScript `Calendar.app`) | **Safe** |
| **Create Calendar Event** | "Schedule a meeting with Ali tomorrow at 3 PM" | `title`, `start_date`, `end_date`, `calendar_name?: string`, `location?: string` | **Rust/Swift (`EventKit` `EKEventStore.save(_:span:)`)** or AppleScript (`Calendar.app` `make new event`) | **Safe** (local personal event) / **Sensitive** (if inviting external `attendees`) |
| **Show Calendar Date / Switch View** | "Show my calendar for next Monday in week view" | `date`, `view` (`day` \| `week` \| `month`) | **AppleScript (`Calendar.app`):** `view calendar at <date>` / `switch view to <view>` | **Safe** |
| **List / Search Reminders** | "What are my overdue reminders?" | `list_name?: string`, `completed?: bool` | **Rust/Swift (`EventKit` `EKEventStore.fetchReminders`)** (fast) or AppleScript (`Reminders.app`) | **Safe** |
| **Create Reminder** | "Remind me to buy milk at 6 PM" | `title`, `due_date?: datetime`, `list_name?: string`, `priority?: int`, `notes?: string` | **Rust/Swift (`EventKit` `EKReminder`)** or AppleScript (`Reminders.app`: `make new reminder`) | **Safe** |
| **Complete / Flag Reminder** | "Mark 'Pay rent' as done" | `reminder_id` (or `title`), `completed: bool` | **Rust/Swift (`EventKit`)** or AppleScript (`Reminders.app`) | **Safe** |
| **Delete Reminder** | "Delete the 'Test' reminder" | `reminder_id` | **Rust/Swift (`EventKit` `remove(_:commit:)`)** or AppleScript (`Reminders.app`) | **Sensitive (Requires Confirmation)** |
| **Create Note** | "Create a note called Project Ideas with bullet points" | `title`, `body`, `folder_name?: string` | **AppleScript (`Notes.app`):** `make new note at folder "<folder>" with properties {name:..., body:...}` | **Safe** |
| **Search / Read Notes** | "Find my note about Wi-Fi passwords" | `query` | **AppleScript (`Notes.app`):** search `notes` by `name` / `plaintext` | **Safe** |
| **Append to Note / Show Quick Note** | "Open a Quick Note" / "Add Milk to my Groceries note" | `note_name`, `text` | **Shortcuts Bridge** (`AppendToNoteLinkAction`, `ShowQuickNoteIntent`) or AppleScript (`Notes.app` `body`) | **Safe** |
| **Delete Note** | "Delete the note called Old Draft" | `note_name` / `id` | **AppleScript (`Notes.app`):** `delete note ...` | **Sensitive (Requires Confirmation)** |
| **Set / Manage Timers** | "Set a timer for 10 minutes" / "Pause timer" / "Cancel timer" | `action` (`set`, `pause`, `resume`, `cancel`), `duration_seconds` | **Shortcuts Bridge** (`ClockAppIntentsSupport`: `Set New Timer`, `Pause Timer`, `Resume Timer`, `Cancel Timers`) — or ULTRON internal timer daemon + `say`/`afplay` | **Safe** |
| **Add / Toggle / Delete Alarms** | "Set an alarm for 7:30 AM" / "Turn off my 7 AM alarm" | `time`, `label?: string`, `action` (`add`, `update`, `delete`, `snooze`, `dismiss`) | **Shortcuts Bridge** (`ClockAppIntentsSupport`: `Add Alarm`, `Update Alarm`, `Delete Alarms`, `Snooze Alarm`, `Dismiss Alarm`) | **Safe** (add/snooze) / **Sensitive** (delete) |
| **Stopwatch Control** | "Start a stopwatch" / "Lap" / "Stop stopwatch" | `action` (`start`, `stop`, `lap`, `reset`) | **Shortcuts Bridge** (`ClockAppIntentsSupport`: `Start Stopwatch`, `Stop Stopwatch`, `Lap Stopwatch`, `Reset Stopwatch`) | **Safe** |

---

### 3.8 Domain 8: Communication (Messages, Mail, FaceTime, Phone & Contacts)

Sources: `Messages.sdef`, `Mail.sdef`, `Mail/extract.actionsdata`, `Contacts.sdef`, `Contacts.framework`, `ActionKit` (`StartCallTopHitAction`, `StartFaceTimeAudioCallTopHitAction`, `StartFaceTimeVideoCallTopHitAction`), URL schemes (`sms:`, `imessage:`, `mailto:`, `facetime:`, `facetime-audio:`, `tel:`).

| Action Name | Example Voice Command | Required Parameters | Best Deterministic Execution Method | Risk Level |
| :--- | :--- | :--- | :--- | :--- |
| **Search Contacts** | "What is Ahmed's phone number and email?" | `query` (name / phone / email) | **Rust/Swift (`Contacts.framework` `CNContactStore`)** (preferred) or AppleScript (`Contacts.app` `every person whose name contains ...`) | **Safe** |
| **Create / Update Contact** | "Add a contact for Omar, 010..." | `first_name`, `last_name`, `phone?: string`, `email?: string` | **Rust/Swift (`Contacts.framework` `CNSaveRequest`)** or AppleScript (`Contacts.app` `make new person`) | **Safe** (add) / **Sensitive** (delete) |
| **Open Chat / Pre-fill iMessage or SMS** | "Open a message to Sarah" | `recipient` (phone/email) | **CLI:** `open "imessage://<recipient>"` or `open "sms://<recipient>"` | **Safe** |
| **Send iMessage / SMS** | "Text Ahmed I'm running 5 minutes late" | `recipient` (phone/email/buddy), `message_body` | **AppleScript (`Messages.app`):** `send "<body >" to participant "<id>" of account 1` (or `chat`) | **Sensitive (Requires Confirmation)** |
| **Check / List Unread Emails** | "Do I have any unread emails?" | `mailbox?: string` (default `inbox`), `limit?: int` | **AppleScript (`Mail.app`):** `messages of inbox whose read status is false` (also `check for new mail`) | **Safe** |
| **Compose Email Draft (Show UI)** | "Draft an email to HR about the invoice" | `to`, `subject`, `body`, `cc?: list` | **CLI:** `open "mailto:<to>?subject=...&body=..."` or AppleScript (`Mail.app` `make new outgoing message with properties {visible:true}`) | **Safe** (does not send) |
| **Send Email Directly** | "Send an email to John saying the build passed" | `to`, `subject`, `body`, `attachments?: list` | **AppleScript (`Mail.app`):** `make new outgoing message` + `send` | **Sensitive (Requires Confirmation)** |
| **Archive / Flag / Move / Delete Email** | "Flag the email from Google" / "Delete that spam email" | `message_id`, `action` (`flag`, `read`, `move`, `delete`) | **AppleScript (`Mail.app`):** `set flagged status` / `move` / `delete` | **Safe** (read/flag) / **Sensitive** (delete) |
| **Start FaceTime Video / Audio Call** | "FaceTime Mom" / "Call Ali on FaceTime Audio" | `contact_handle` (phone/email), `video: bool` | **CLI:** `open "facetime://<handle>"` or `open "facetime-audio://<handle>"` | **Sensitive (Requires Confirmation)** |
| **Start Phone Call (Continuity)** | "Call +2010..." | `phone_number` | **CLI:** `open "tel:<number>"` | **Sensitive (Requires Confirmation)** |

---

### 3.9 Domain 9: Web Browsing & Browser Automation (Safari, Chrome, Arc)

Sources: `Safari.sdef`, `/Applications/Google Chrome.app/Contents/Resources/scripting.sdef`, `/Applications/Arc.app/Contents/Resources/Arc.sdef`, `open(1)`.

| Action Name | Example Voice Command | Required Parameters | Best Deterministic Execution Method | Risk Level |
| :--- | :--- | :--- | :--- | :--- |
| **Open URL in Default Browser** | "Open github.com" | `url` | **CLI:** `open "<https://...>"` (or AppleScript `open location "<url>"`) | **Safe** |
| **Web Search** | "Search Google for Rust CoreAudio" | `query`, `engine?: string` | **CLI:** `open "https://www.google.com/search?q=<urlencoded>"` or AppleScript (`Safari.sdef`: `search the web for "<query>"`) | **Safe** |
| **Get Active Tab URL & Title** | "What webpage am I looking at?" | `browser` (`Safari` \| `Google Chrome` \| `Arc`) | **AppleScript:** `URL of current tab of front window` (`Safari`) / `URL of active tab of front window` (`Chrome`/`Arc`) | **Safe** |
| **Extract Active Page Text** | "Read the text on this webpage" | `browser` | **AppleScript (`Safari`):** `get text of current tab of front window` (or `do JavaScript "document.body.innerText"`) | **Safe** |
| **Add to Safari Reading List** | "Save this page to my Reading List" | `url`, `title?: string` | **AppleScript (`Safari`):** `add reading list item "<url>" with title "<title>"` | **Safe** |
| **Run JavaScript in Active Tab** | "Scroll down on this page" / "Pause the YouTube video" | `browser`, `js_code` | **AppleScript:** `tell app "Safari" to do JavaScript "<js>" in current tab of front window` (or `execute` in `Chrome`) | **Sensitive (Requires Confirmation)** (if mutating web state/forms; **Safe** for read-only/scroll) |

---

### 3.10 Domain 10: Shortcuts, Clipboard, Notifications & Utilities

Sources: `shortcuts(1)`, `Shortcuts.sdef`, `pbcopy(1)` / `pbpaste(1)`, `StandardAdditions.sdef`, `UserNotifications`, `WritingToolsAppIntentsExtension`, `Screen Sharing.sdef`.

| Action Name | Example Voice Command | Required Parameters | Best Deterministic Execution Method | Risk Level |
| :--- | :--- | :--- | :--- | :--- |
| **List Available Shortcuts** | "What Siri shortcuts do I have?" | `folder?: string` | **CLI:** `shortcuts list` (currently returns `Work space`) | **Safe** |
| **Run a Named Shortcut** | "Run my Work space shortcut" | `shortcut_name`, `input_path?: path`, `output_path?: path` | **CLI:** `shortcuts run "<name>" [-i <in>] [-o <out>]` (or AppleScript `Shortcuts Events`: `run shortcut "<name>"`) | **Sensitive (Requires Confirmation)** (depends on shortcut side effects) |
| **Read Clipboard** | "What's in my clipboard?" | *(none)* | **Rust (`NSPasteboard.general`)** or CLI: `pbpaste` | **Safe** |
| **Write to Clipboard** | "Copy my IP address to the clipboard" | `text` | **Rust (`NSPasteboard.general`)** or CLI: `pbcopy` | **Safe** |
| **Show System Notification** | "Notify me when the build finishes" | `title`, `body`, `subtitle?: string`, `sound?: string` | **Rust/Swift (`UNUserNotificationCenter`)** or AppleScript: `display notification "<body>" with title "<title>"` | **Safe** |
| **Show Native Alert / Dialog / Prompt** | "Ask user to confirm deletion" | `title`, `message`, `buttons` | **AppleScript (`StandardAdditions`):** `display alert` / `display dialog` / `choose from list` | **Safe** |
| **Run Command in Terminal** | "Run `cargo test` in Terminal" | `command`, `terminal_app` (`Terminal` \| `Ghostty`) | **AppleScript (`Terminal.sdef`):** `tell app "Terminal" to do script "<cmd>"` | **Sensitive (Requires Confirmation)** |
| **Connect Screen Sharing (VNC)** | "Connect to Mac Mini screen sharing" | `host` | **CLI:** `open "vnc://<host>"` | **Sensitive (Requires Confirmation)** |

---

### 3.11 Domain 11: Weather, Maps, Dictionary, Photos, Books, Podcasts & Home

Sources: `Weather/extract.actionsdata`, `Photos.sdef`, `Books/extract.actionsdata`, `PodcastsAppIntents`, `Home/extract.actionsdata`, `Info.plist` URL schemes (`weather:`, `maps:`, `dict:`, `stocks:`, `ibooks:`, `podcasts:`, `findmy:`).

| Action Name | Example Voice Command | Required Parameters | Best Deterministic Execution Method | Risk Level |
| :--- | :--- | :--- | :--- | :--- |
| **Look Up Word Definition** | "Define serendipity" | `word` | **Rust/Swift (`CoreServices` `DCSCopyTextDefinition`)** (returns text directly!) or CLI: `open "dict://<word>"` | **Safe** |
| **Open Maps / Search / Directions** | "Show directions to Cairo Airport in Maps" | `query` / `dest`, `source?: string`, `mode?: d\|w\|r` | **CLI:** `open "maps://?q=<query>"` or `open "maps://?saddr=<src>&daddr=<dst>&dirflg=d"` | **Safe** |
| **Open Weather / Air Quality** | "Open the weather in Cairo" | `location?: string` | **CLI:** `open "weather://"` or **Shortcuts Bridge** (`GetCurrentWeather` / `GetWeatherForecast` / `OpenWeatherAirQualityIntent`) | **Safe** |
| **Search / Export Photos & Slideshow** | "Search Photos for beach" / "Start a slideshow of Favorites" | `query` / `album_name` | **AppleScript (`Photos.sdef`):** `search for "<query>"`, `start slideshow using album "<name>"`, `export` | **Safe** (search/slideshow) / **Sensitive** (delete/export sensitive media) |
| **Open / Play Book or Audiobook** | "Resume my last audiobook" | `book_title?: string` | **Shortcuts Bridge** (`OpenMostRecentBookIntent`, `PlayMostRecentAudiobookIntent`, `PlaySpecificAudiobookIntent`) | **Safe** |
| **Play / Search Podcasts** | "Play the latest episode of..." | `podcast_name` / `query` | **CLI:** `open "podcasts://"` or **Shortcuts Bridge** (`PlayPodcastTopHitAction`, `PlayAudioIntent`) | **Safe** |
| **Open HomeKit Scene / Accessory** | "Open living room lights in Home" | `home_url` | **Shortcuts Bridge** (`OpenURLInHomeIntent`) | **Sensitive (Requires Confirmation)** (physical home devices) |
| **Open Find My** | "Where are my AirPods?" | `target` (`devices` \| `items` \| `people`) | **CLI:** `open "findmy://"` | **Safe** |

---

## 4. Recommended Rust Native Crate & Framework Mapping for ULTRON

To minimize latency and avoid brittle shell/AppleScript parsing where native macOS APIs exist, ULTRON's **Native OS Tools** layer should prefer direct Rust bindings (Swift FFI bridge or `objc2` ecosystem):

| Domain | Recommended Native Layer (Rust / Swift FFI) | Fallback when Native API is Private/Restricted |
| :--- | :--- | :--- |
| **App Lifecycle** | `objc2-app-kit` (`NSWorkspace`, `NSRunningApplication`) | `open -a` / `lsappinfo` / `osascript` |
| **Window Management** | `accessibility-sys` (`AXUIElement`) + `core-graphics` (`CGWindowListCopyWindowInfo`) | `Shortcuts` (`WindowManagerControlsExtension` intents) or Computer Use |
| **File Search & Ops** | `std::fs` + `trash` crate + Spotlight `MDQuery` (`CoreServices`) / `mdfind` | `Finder.sdef` via `osascript` (only for Finder selection / empty trash) |
| **Audio & Volume** | `coreaudio-rs` / `coreaudio-sys` (`AudioObjectGetPropertyData` / `SetPropertyData`) | `osascript -e "set volume ..."` |
| **Media Playback** | `MediaRemote.framework` / `CGEvent` media keys (`NX_KEYTYPE_*`) | `Music.sdef` / `Spotify.sdef` via `osascript` |
| **Calendar & Reminders** | `objc2-event-kit` (`EKEventStore`) | `iCal.sdef` / `Reminders.sdef` via `osascript` |
| **Contacts** | `objc2-contacts` (`CNContactStore`) | `Contacts.sdef` via `osascript` |
| **Clipboard & Notifications** | `objc2-app-kit` (`NSPasteboard`) + `objc2-user-notifications` | `pbcopy`/`pbpaste` + `display notification` |
| **System Power & Network** | `pmset`, `networksetup`, `scutil`, `IOPSCopyPowerSourcesInfo`, `CoreWLAN` | `Shortcuts` AppIntents bridge (`ToggleLowPowerModeIntent`, `SetFocusState`, `UpdateBluetoothPowerEntityValueIntent`) |
| **Apple-Private AppIntents** | Pre-packaged ULTRON `.shortcut` bundle executed via `shortcuts run` | **AI Computer Use Agent** fallback |

---

## 5. Hybrid Router Decision Policy (Summary)

1. **Tier 1 — Direct Deterministic Native Tool (Fast Path, `<50 ms`):** Rust API (`NSWorkspace`, `AXUIElement`, `CoreAudio`, `EventKit`, `Contacts`, `std::fs`, `NSPasteboard`) or direct CLI (`mdfind`, `open`, `pmset`, `networksetup`, `screencapture`, `sips`, `say`).
2. **Tier 2 — OSA / AppleScript / JXA (`50–300 ms`):** Scriptable system & 3rd-party apps with `.sdef` dictionaries (`Finder`, `Mail`, `Messages`, `Notes`, `Music`, `Spotify`, `Safari`, `Chrome`, `Photos`, `Terminal`, `System Events`).
3. **Tier 3 — ULTRON Shortcuts Bridge (`300–1500 ms`):** Modern macOS AppIntents lacking CLI/AppleScript equivalents (`Focus/DND`, `Night Shift`, `True Tone`, `Low Power Mode`, `Bluetooth` toggle, `AirDrop` mode, `Clock` Timers/Alarms/Stopwatch, `Voice Memos`, `HomeKit`).
4. **Tier 4 — AI Computer Use Agent (Fallback):** Unscripted multi-step workflows, 3rd-party apps without `.sdef` or URL schemes (e.g., Notion, Obsidian, Slack, WhatsApp, Discord UI interactions), web form filling, or settings panes not exposed via `defaults` / AppIntents.
