from dataclasses import dataclass
import re
import unicodedata

_TRASH_MAILBOX_SUBSTRINGS = (
    "trash",
    "deleted",
    "junk",
    "spam",
    "سلة",
    "المحذوفات",
    "مزعج",
    "عشوائي",
    "corbeille",
    "papierkorb",
    "papelera",
    "cestino",
    "lixeira",
    "prullenbak",
    "корзин",
    "кошик",
    "çöp",
    "废纸篓",
    "垃圾",
    "ゴミ箱",
    "迷惑メール",
    "휴지통",
    "kosz",
    "papperskorg",
    "papirkurv",
    "roskakori",
    "κάδος",
    "koš",
    "kuka",
    "coș",
    "סל",
)

_SAFE_READ_ONLY_JS = frozenset(
    {
        "document.title",
        "document.URL",
        "window.location.href",
        "location.href",
        "document.body.innerText",
        "document.body.textContent",
        "document.documentElement.innerText",
        "document.documentElement.textContent",
        "document.getSelection().toString()",
        "window.getSelection().toString()",
        "window.scrollY",
        "window.scrollX",
        "document.documentElement.scrollHeight",
        "document.body.scrollHeight",
        "window.innerHeight",
        "window.innerWidth",
    }
)
_SAFE_SCROLL_PROPS = frozenset(
    {
        "window.innerHeight",
        "-window.innerHeight",
        "window.innerWidth",
        "-window.innerWidth",
        "document.body.scrollHeight",
        "document.documentElement.scrollHeight",
    }
)
_SAFE_SCROLL_INT_RE = re.compile(r"^-?[0-9]{1,5}$", re.ASCII)
_BROWSER_JS_OPS = frozenset(
    {
        "run_javascript",
        "run_safe_javascript",
        "execute_javascript",
        "run_js",
        "javascript",
        "js",
    }
)


def _is_safe_scroll_arg(raw: str) -> bool:
    arg = raw.strip()
    return arg in _SAFE_SCROLL_PROPS or bool(_SAFE_SCROLL_INT_RE.fullmatch(arg))


def is_safe_browser_js(js_code: str) -> bool:
    """Fail-closed allowlist matching Rust os_tools::browser::is_safe_browser_js."""
    trimmed = js_code.strip()
    if not trimmed or any(unicodedata.category(ch) == "Cc" for ch in trimmed):
        return False
    normalized = trimmed[:-1].strip() if trimmed.endswith(";") else trimmed
    if not normalized or ";" in normalized:
        return False
    if normalized in _SAFE_READ_ONLY_JS:
        return True
    for prefix in ("window.scrollBy(", "window.scrollTo("):
        if normalized.startswith(prefix) and normalized.endswith(")"):
            args_str = normalized[len(prefix) : -1]
            if "(" in args_str or ")" in args_str:
                return False
            parts = args_str.split(",")
            return len(parts) == 2 and all(_is_safe_scroll_arg(p) for p in parts)
    return False


def _has_bin_token(lower: str) -> bool:
    return any(
        tok == "bin"
        for tok in "".join(ch if ch.isalnum() else " " for ch in lower).split()
    )


def _is_trash_mailbox_name(mailbox: str) -> bool:
    lower = mailbox.strip().lower()
    if not lower:
        return False
    return _has_bin_token(lower) or any(
        term in lower for term in _TRASH_MAILBOX_SUBSTRINGS
    )


_STATUS_QUERY_VALUES = frozenset(
    {"status", "list", "get", "check", "read", "info", "state", "query"}
)


def _has_mutation_value_or_enabled(arguments: dict[str, object]) -> bool:
    if isinstance(arguments.get("enabled"), bool):
        return True
    raw_val = arguments.get("value")
    if raw_val is None:
        return False
    if isinstance(raw_val, bool):
        return True
    return bool(str(raw_val).strip())


def _is_status_query_value(arguments: dict[str, object]) -> bool:
    if isinstance(arguments.get("enabled"), bool):
        return False
    raw_val = arguments.get("value")
    if raw_val is None:
        return False
    return str(raw_val).strip().lower() in _STATUS_QUERY_VALUES


@dataclass(frozen=True)
class ToolDefinition:
    name: str
    description: str
    tier: int
    domain: str
    parameters: dict[str, object]
    safe_rankable: bool = False
    safe_operations: frozenset[str] = frozenset()
    sensitive_flag_keys: frozenset[str] = frozenset({"force", "overwrite", "empty_trash"})
    sensitive_presence_keys: frozenset[str] = frozenset()
    sensitive_nonempty_keys: frozenset[str] = frozenset()
    require_distinct_output_ops: frozenset[str] = frozenset()
    forbid_same_output_ops: frozenset[str] = frozenset()
    primary_op_keys: tuple[str, ...] = ("operation", "action", "setting")

    def is_safe_rankable(
        self, arguments: dict[str, object] | None = None
    ) -> bool:
        op = ""
        if isinstance(arguments, dict):
            if any(arguments.get(k) is True for k in self.sensitive_flag_keys):
                return False
            if any(arguments.get(k) is not None for k in self.sensitive_presence_keys):
                return False
            for k in self.sensitive_nonempty_keys:
                val = arguments.get(k)
                if isinstance(val, str) and val.strip():
                    return False
                if isinstance(val, (list, tuple, set)) and any(
                    str(item).strip() for item in val
                ):
                    return False
            for key in self.primary_op_keys:
                raw_op = arguments.get(key)
                if raw_op is not None and str(raw_op).strip():
                    op = str(raw_op).strip().lower()
                    break
            if self.name == "open_url":
                raw_js = arguments.get("js_code")
                if raw_js is None:
                    raw_js = arguments.get("script")
                js_str = raw_js if isinstance(raw_js, str) else ""
                if js_str.strip() or op in _BROWSER_JS_OPS:
                    return is_safe_browser_js(js_str)
                if not op:
                    return bool(
                        str(arguments.get("url") or "").strip()
                        or str(arguments.get("query") or "").strip()
                    )
            if self.name == "media_control":
                legacy_action = str(arguments.get("action") or "").strip().lower()
                if (
                    "record" in legacy_action and legacy_action != "stop_recording"
                ) or "voice_memo" in legacy_action:
                    return False
            if self.name == "send_message" and op == "move_email":
                dest_vals = [
                    str(arguments.get(k) or "").strip()
                    for k in ("destination_mailbox", "mailbox")
                    if str(arguments.get(k) or "").strip()
                ]
                if not dest_vals or any(_is_trash_mailbox_name(v) for v in dest_vals):
                    return False
            if self.name == "set_system_setting":
                if op in {"low_power_mode", "get_low_power_mode", "set_low_power_mode"}:
                    if _has_mutation_value_or_enabled(arguments) and not _is_status_query_value(
                        arguments
                    ):
                        return False
                    return True
                if op in {"wifi", "wi-fi", "bluetooth", "vpn"}:
                    return _is_status_query_value(arguments)
                if op == "airdrop":
                    return False
            if op in self.require_distinct_output_ops or op in self.forbid_same_output_ops:
                in_p = str(
                    arguments.get("input_path")
                    or arguments.get("source_path")
                    or arguments.get("path")
                    or ""
                ).strip()
                out_p = str(
                    arguments.get("output_path")
                    or arguments.get("dest_path")
                    or ""
                ).strip()
                if op in self.require_distinct_output_ops and (
                    not out_p or (in_p and out_p == in_p)
                ):
                    return False
                if op in self.forbid_same_output_ops and in_p and out_p == in_p:
                    return False
        if self.safe_rankable:
            return True
        if self.safe_operations and isinstance(arguments, dict):
            return op in self.safe_operations
        return False

    def to_openai_tool(self) -> dict[str, object]:
        return {
            "type": "function",
            "function": {
                "name": self.name,
                "description": self.description,
                "parameters": self.parameters,
            },
        }


DEFAULT_TOOLS: tuple[ToolDefinition, ...] = (
    ToolDefinition(
        name="open_application",
        description="Launch or focus a macOS application by name or bundle ID.",
        tier=1,
        domain="app_management",
        safe_rankable=True,
        parameters={
            "type": "object",
            "properties": {
                "app_name": {
                    "type": "string",
                    "description": "Name of the application to open or focus.",
                },
                "bundle_id": {"type": "string"},
                "new_instance": {"type": "boolean"},
                "fresh": {"type": "boolean"},
                "background": {"type": "boolean"},
                "hidden": {"type": "boolean"},
            },
        },
    ),
    ToolDefinition(
        name="quit_application",
        description="Quit a running macOS application gracefully or force-quit (Sensitive).",
        tier=1,
        domain="app_management",
        safe_operations=frozenset({"quit", "graceful"}),
        parameters={
            "type": "object",
            "properties": {
                "app_name": {
                    "type": "string",
                    "description": "Name of the application to quit.",
                },
                "bundle_id": {"type": "string"},
                "pid": {"type": "integer"},
                "force": {"type": "boolean"},
                "operation": {
                    "type": "string",
                    "description": "quit (Safe) or force_quit (Sensitive).",
                },
            },
        },
    ),
    ToolDefinition(
        name="manage_applications",
        description=(
            "List running/installed apps, inspect frontmost app, hide/unhide apps, "
            "or inspect/manage Login Items (add/remove Login Items are Sensitive)."
        ),
        tier=1,
        domain="app_management",
        safe_operations=frozenset(
            {
                "list_running",
                "frontmost",
                "list_installed",
                "hide",
                "unhide",
                "hide_others",
                "list_login_items",
            }
        ),
        parameters={
            "type": "object",
            "properties": {
                "operation": {
                    "type": "string",
                    "description": (
                        "Operation: list_running, frontmost, list_installed, hide, unhide, "
                        "hide_others, list_login_items, add_login_item, remove_login_item."
                    ),
                },
                "app_name": {"type": "string"},
                "keep_app_name": {"type": "string"},
                "query": {"type": "string"},
                "item_path": {"type": "string"},
                "hidden": {"type": "boolean"},
            },
            "required": ["operation"],
        },
    ),
    ToolDefinition(
        name="manage_window",
        description=(
            "List, focus, resize, snap, tile, minimize, close, toggle fullscreen, "
            "trigger Mission Control, Show Desktop, App Exposé, or Stage Manager, "
            "or send gated keystrokes."
        ),
        tier=1,
        domain="window_management",
        sensitive_presence_keys=frozenset({"key", "text"}),
        safe_operations=frozenset(
            {
                "list",
                "focus",
                "raise",
                "left",
                "left_half",
                "snap_left",
                "tile_left",
                "right",
                "right_half",
                "snap_right",
                "tile_right",
                "top",
                "top_half",
                "snap_top",
                "bottom",
                "bottom_half",
                "snap_bottom",
                "top_left",
                "snap_top_left",
                "top_right",
                "snap_top_right",
                "bottom_left",
                "snap_bottom_left",
                "bottom_right",
                "snap_bottom_right",
                "maximize",
                "full",
                "fill",
                "zoom",
                "center",
                "centre",
                "move_resize",
                "tile_two_up",
                "three_up",
                "tile_three_up",
                "corners",
                "tile_corners",
                "minimize",
                "unminimize",
                "close",
                "toggle_fullscreen",
                "show_desktop",
                "mission_control",
                "app_expose",
                "stage_manager",
            }
        ),
        parameters={
            "type": "object",
            "properties": {
                "operation": {
                    "type": "string",
                    "description": (
                        "Window operation: list, focus, snap_left, snap_right, left_half, right_half, "
                        "top_half, bottom_half, top_left, top_right, bottom_left, bottom_right, "
                        "maximize, center, move_resize, tile_two_up, three_up, corners, "
                        "click_menu_bar_item (Safe for nav, Sensitive for destructive labels), minimize, "
                        "unminimize, close, toggle_fullscreen, show_desktop, mission_control, app_expose, "
                        "stage_manager, or send_keystroke (Sensitive)."
                    ),
                },
                "app_name": {
                    "type": "string",
                    "description": "Target application name if specified.",
                },
                "secondary_app_name": {"type": "string"},
                "tertiary_app_name": {"type": "string"},
                "quaternary_app_name": {"type": "string"},
                "apps": {"type": "array", "items": {"type": "string"}},
                "menu_path": {"type": "array", "items": {"type": "string"}},
                "window_title": {"type": "string"},
                "x": {"type": "number"},
                "y": {"type": "number"},
                "width": {"type": "number"},
                "height": {"type": "number"},
                "enabled": {"type": "boolean"},
                "key": {"type": "string"},
                "modifiers": {"type": "array", "items": {"type": "string"}},
                "text": {"type": "string"},
            },
            "required": ["operation"],
        },
    ),
    ToolDefinition(
        name="search_files",
        description="Search local files via Spotlight (mdfind) or reveal/open the matched file.",
        tier=1,
        domain="file_management",
        safe_rankable=True,
        parameters={
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Filename or Spotlight search query.",
                },
                "path": {
                    "type": "string",
                    "description": "Exact matched file path when targeting a specific disambiguated search result.",
                },
                "scope_dir": {"type": "string"},
                "file_type": {"type": "string"},
                "by_name": {"type": "boolean"},
                "limit": {"type": "integer"},
                "reveal": {"type": "boolean"},
                "open_after_find": {"type": "boolean"},
            },
            "required": ["query"],
        },
    ),
    ToolDefinition(
        name="manage_files",
        description=(
            "Inspect file metadata, open/reveal files, create folders, copy/compress/convert files "
            "(Safe unless overwriting), or move/rename/trash/empty Trash (Sensitive)."
        ),
        tier=1,
        domain="file_management",
        require_distinct_output_ops=frozenset({"convert_image"}),
        forbid_same_output_ops=frozenset({"convert_document"}),
        safe_operations=frozenset(
            {
                "metadata",
                "open",
                "reveal",
                "create_folder",
                "copy",
                "compress",
                "convert_image",
                "convert_document",
                "get_finder_selection",
                "list_disks",
            }
        ),
        parameters={
            "type": "object",
            "properties": {
                "operation": {
                    "type": "string",
                    "description": (
                        "Operation: metadata, open, reveal, get_finder_selection, list_disks, "
                        "mount_disk (Sensitive), eject_disk (Sensitive), create_folder, copy, "
                        "move, rename, trash, empty_trash, compress, convert_image, convert_document."
                    ),
                },
                "disk": {"type": "string"},
                "path": {"type": "string"},
                "source_path": {"type": "string"},
                "source_paths": {"type": "array", "items": {"type": "string"}},
                "dest_path": {"type": "string"},
                "parent_path": {"type": "string"},
                "folder_name": {"type": "string"},
                "app_name": {"type": "string"},
                "overwrite": {"type": "boolean"},
                "input_path": {"type": "string"},
                "output_path": {"type": "string"},
                "format": {"type": "string"},
                "max_dimension": {"type": "integer"},
                "width": {"type": "integer"},
                "height": {"type": "integer"},
            },
            "required": ["operation"],
        },
    ),
    ToolDefinition(
        name="trash_file",
        description="Move specified file(s) or folder(s) to the macOS Trash, or empty Trash (Sensitive).",
        tier=1,
        domain="file_management",
        parameters={
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Path of the file or folder to move to Trash.",
                },
                "paths": {"type": "array", "items": {"type": "string"}},
                "empty_trash": {"type": "boolean"},
            },
        },
    ),
    ToolDefinition(
        name="set_system_setting",
        description=(
            "Inspect or control macOS system settings and power: Lock Screen, display sleep, "
            "caffeinate, battery/Low Power Mode, Dark Mode, brightness, Night Shift, True Tone, "
            "wallpaper, Dock, screen saver, Focus/DND, System Settings panes, system info, "
            "Software Updates, Time Machine, or Sensitive power actions (sleep/restart/shutdown/logout)."
        ),
        tier=1,
        domain="system_settings",
        primary_op_keys=("setting", "operation", "action"),
        safe_operations=frozenset(
            {
                "lock_screen",
                "lock",
                "display_sleep",
                "sleep_display",
                "caffeinate",
                "caffeinate_start",
                "caffeinate_stop",
                "battery",
                "battery_status",
                "dark_mode",
                "brightness",
                "night_shift",
                "true_tone",
                "wallpaper",
                "dock",
                "screen_saver",
                "stop_screen_saver",
                "focus",
                "dnd",
                "do_not_disturb",
                "open_settings_pane",
                "system_info",
                "check_updates",
                "check_software_updates",
                "time_machine_status",
                "stop_backup",
                "wifi_status",
                "bluetooth_status",
                "list_vpn",
                "ip_info",
            }
        ),
        parameters={
            "type": "object",
            "properties": {
                "setting": {
                    "type": "string",
                    "description": (
                        "Setting or power action: lock_screen, display_sleep, sleep_computer, "
                        "restart, shutdown, logout, caffeinate_start, caffeinate_stop, battery, "
                        "low_power_mode, dark_mode, brightness, night_shift, true_tone, "
                        "wallpaper, dock, screen_saver, stop_screen_saver, focus, open_settings_pane, system_info, "
                        "check_updates, time_machine_status, start_backup, stop_backup."
                    ),
                },
                "value": {"type": "string"},
                "enabled": {"type": "boolean"},
                "level": {"type": "number"},
                "delta": {"type": "number"},
                "duration_seconds": {"type": "integer"},
                "pane": {"type": "string"},
                "path": {"type": "string"},
                "autohide": {"type": "boolean"},
                "position": {"type": "string"},
                "tile_size": {"type": "integer"},
                "mode": {"type": "string"},
            },
            "required": ["setting"],
        },
    ),
    ToolDefinition(
        name="manage_network",
        description=(
            "Inspect Wi-Fi/Bluetooth/VPN/IP/DNS/network services/speed (Safe) or toggle Wi-Fi, "
            "Bluetooth, VPN, DNS, Proxy, Network Location, or AirDrop (Sensitive)."
        ),
        tier=1,
        domain="networking",
        safe_operations=frozenset(
            {
                "wifi_status",
                "list_wifi",
                "bluetooth_status",
                "list_vpn",
                "ip_info",
                "list_network_services",
                "speed_test",
                "get_dns",
                "get_proxy",
                "get_location",
            }
        ),
        parameters={
            "type": "object",
            "properties": {
                "operation": {
                    "type": "string",
                    "description": (
                        "Operation: wifi_status, toggle_wifi, connect_wifi, bluetooth_status, "
                        "toggle_bluetooth, list_vpn, vpn_connect, vpn_disconnect, ip_info, "
                        "list_network_services, set_dns, set_proxy, switch_location, "
                        "set_airdrop, speed_test."
                    ),
                },
                "enabled": {"type": "boolean"},
                "ssid": {"type": "string"},
                "password": {"type": "string"},
                "vpn_name": {"type": "string"},
                "service": {"type": "string"},
                "servers": {"type": "array", "items": {"type": "string"}},
                "host": {"type": "string"},
                "port": {"type": "integer"},
                "location": {"type": "string"},
                "mode": {"type": "string"},
            },
            "required": ["operation"],
        },
    ),
    ToolDefinition(
        name="media_control",
        description=(
            "Control system/mic volume, mute, audio output/input devices, playback "
            "(Music/Spotify/TV), speech (say), sound playback, screenshots, or "
            "screen/audio/movie recording (Sensitive)."
        ),
        tier=1,
        domain="media_capture",
        primary_op_keys=("operation", "action", "setting"),
        safe_operations=frozenset(
            {
                "get_volume",
                "volume_set",
                "set_volume",
                "volume_up",
                "volume_down",
                "mute",
                "unmute",
                "toggle_mute",
                "mic_volume",
                "set_mic_volume",
                "list_audio_devices",
                "switch_audio_device",
                "play_pause",
                "play",
                "pause",
                "next",
                "next_track",
                "previous",
                "previous_track",
                "now_playing",
                "music",
                "spotify",
                "apple_tv",
                "tv",
                "say",
                "speak",
                "play_sound",
                "screenshot",
                "stop_recording",
            }
        ),
        parameters={
            "type": "object",
            "properties": {
                "operation": {
                    "type": "string",
                    "description": (
                        "Media operation: get_volume, set_volume, volume_up, volume_down, mute, unmute, "
                        "toggle_mute, mic_volume, list_audio_devices, switch_audio_device, "
                        "play_pause, play, pause, next_track, previous_track, now_playing, "
                        "music, spotify, apple_tv, say, play_sound, screenshot, "
                        "record_screen (Sensitive), record_audio (Sensitive), record_voice_memo (Sensitive), "
                        "record_movie (Sensitive), stop_recording."
                    ),
                },
                "subcommand": {
                    "type": "string",
                    "description": (
                        "Optional app subcommand (play, pause, next_track, previous_track, "
                        "now_playing, play_playlist [Music playlist name or Spotify URI]) "
                        "when operation is music, spotify, or apple_tv."
                    ),
                },
                "value": {"type": "string"},
                "level": {"type": "number"},
                "delta": {"type": "number"},
                "muted": {"type": "boolean"},
                "app": {"type": "string"},
                "query": {"type": "string"},
                "device_name": {"type": "string"},
                "is_input": {"type": "boolean"},
                "text": {"type": "string"},
                "voice": {"type": "string"},
                "rate": {"type": "integer"},
                "path": {"type": "string"},
                "output_path": {"type": "string"},
                "to_clipboard": {"type": "boolean"},
                "selection": {"type": "boolean"},
                "window_id": {"type": "integer"},
                "kind": {"type": "string"},
            },
            "required": ["operation"],
        },
    ),
    ToolDefinition(
        name="calendar_and_reminders",
        description=(
            "Query or manage macOS Calendar events, Reminders, Apple Notes, and Clock "
            "timers/alarms (deleting items or sending external event attendees are Sensitive)."
        ),
        tier=1,
        domain="calendar_notes_clock",
        sensitive_nonempty_keys=frozenset({"attendees", "invitees"}),
        safe_operations=frozenset(
            {
                "list",
                "query",
                "search",
                "get",
                "read",
                "show",
                "check",
                "list_calendars",
                "list_events",
                "create",
                "create_event",
                "add_event",
                "list_reminders",
                "create_reminder",
                "complete_reminder",
                "open_calendar_view",
                "list_notes",
                "search_notes",
                "get_note",
                "read_note",
                "create_note",
                "append_note",
                "set_timer",
                "start_timer",
                "pause_timer",
                "resume_timer",
                "cancel_timer",
                "cancel_timers",
                "stop_timer",
                "create_alarm",
                "add_alarm",
                "set_alarm",
                "update_alarm",
                "toggle_alarm",
                "snooze_alarm",
                "dismiss_alarm",
                "start_stopwatch",
                "stop_stopwatch",
                "lap_stopwatch",
                "reset_stopwatch",
            }
        ),
        parameters={
            "type": "object",
            "properties": {
                "operation": {
                    "type": "string",
                    "description": (
                        "Operation: list_calendars, list_events, create_event, delete_event, "
                        "list_reminders, create_reminder, complete_reminder, delete_reminder, "
                        "open_calendar_view, list_notes, search_notes, get_note, create_note, "
                        "append_note, delete_note, set_timer, pause_timer, resume_timer, "
                        "cancel_timer, create_alarm, update_alarm, delete_alarm (Sensitive), "
                        "snooze_alarm, dismiss_alarm, start_stopwatch, stop_stopwatch, "
                        "lap_stopwatch, reset_stopwatch."
                    ),
                },
                "title": {"type": "string"},
                "when": {"type": "string"},
                "alarm_id": {"type": "string"},
                "start": {"type": "string"},
                "end": {"type": "string"},
                "calendar_name": {"type": "string"},
                "list_name": {"type": "string"},
                "location": {"type": "string"},
                "notes": {"type": "string"},
                "body": {"type": "string"},
                "folder": {"type": "string"},
                "attendees": {"type": "array", "items": {"type": "string"}},
                "view": {"type": "string"},
                "duration_seconds": {"type": "integer"},
                "include_completed": {"type": "boolean"},
                "limit": {"type": "integer"},
                "query": {"type": "string"},
            },
            "required": ["operation"],
        },
    ),
    ToolDefinition(
        name="send_message",
        description=(
            "Search contacts, read/flag/draft emails or open chat compose (Safe), "
            "or send Messages/Emails or place Phone/FaceTime calls (Sensitive)."
        ),
        tier=2,
        domain="communication",
        safe_operations=frozenset(
            {
                "search",
                "search_contacts",
                "get_contact",
                "list",
                "read",
                "draft",
                "draft_email",
                "lookup",
                "check",
                "list_unread_emails",
                "search_emails",
                "open_chat",
                "open_mailto",
                "flag_email",
                "mark_read",
                "archive_email",
                "move_email",
            }
        ),
        parameters={
            "type": "object",
            "properties": {
                "operation": {
                    "type": "string",
                    "description": (
                        "Operation: search_contacts, send_imessage, send_sms, open_chat, "
                        "list_unread_emails, search_emails, draft_email, send_email, "
                        "flag_email, mark_read, archive_email, move_email, delete_email, "
                        "facetime_call, phone_call."
                    ),
                },
                "destination_mailbox": {"type": "string"},
                "mailbox": {"type": "string"},
                "channel": {"type": "string"},
                "recipient": {"type": "string"},
                "body": {"type": "string"},
                "subject": {"type": "string"},
                "cc": {"type": "string"},
                "bcc": {"type": "string"},
                "query": {"type": "string"},
                "message_id": {
                    "type": "string",
                    "description": "Unique Mail message ID when targeting a specific disambiguated email.",
                },
                "flag": {"type": "boolean"},
                "read": {"type": "boolean"},
                "limit": {"type": "integer"},
            },
            "required": ["operation"],
        },
    ),
    ToolDefinition(
        name="manage_contacts",
        description="Search, create, or update macOS Contacts (Safe reads/creates/updates; deleting contacts is Sensitive).",
        tier=2,
        domain="communication",
        safe_operations=frozenset(
            {
                "search",
                "search_contacts",
                "get",
                "get_contact",
                "list",
                "create_contact",
                "create",
                "update_contact",
                "update",
            }
        ),
        parameters={
            "type": "object",
            "properties": {
                "operation": {
                    "type": "string",
                    "description": "Operation: search_contacts, create_contact, update_contact, delete_contact.",
                },
                "query": {"type": "string"},
                "contact_id": {
                    "type": "string",
                    "description": "Unique contact identifier when updating or deleting a specific disambiguated contact.",
                },
                "given_name": {"type": "string"},
                "family_name": {"type": "string"},
                "phone": {"type": "string"},
                "email": {"type": "string"},
                "organization": {"type": "string"},
                "limit": {"type": "integer"},
            },
            "required": ["operation"],
        },
    ),
    ToolDefinition(
        name="open_url",
        description=(
            "Browse and automate Safari, Google Chrome, or Arc: open a validated http/https URL, "
            "run web searches, inspect the active tab URL and title, extract page text, save to "
            "Safari Reading List, or run JavaScript (read-only/scroll-only JS allowlist is Safe; "
            "mutating or arbitrary JS is Sensitive and gated by the Confirmation Gate)."
        ),
        tier=2,
        domain="web_browsing",
        primary_op_keys=("operation",),
        safe_operations=frozenset(
            {
                "open",
                "open_url",
                "web_search",
                "search",
                "get_active_tab",
                "active_tab",
                "extract_page_text",
                "get_page_text",
                "read_page",
                "add_to_reading_list",
                "reading_list",
            }
        ),
        parameters={
            "type": "object",
            "properties": {
                "operation": {
                    "type": "string",
                    "description": (
                        "Browser operation: open_url, web_search, get_active_tab, "
                        "extract_page_text, add_to_reading_list (Safari), or run_javascript "
                        "(Safe only for allowlisted read-only/scroll-only JS; otherwise Sensitive)."
                    ),
                },
                "browser": {
                    "type": "string",
                    "description": "Target browser: Safari, Google Chrome, or Arc.",
                },
                "url": {"type": "string"},
                "query": {"type": "string"},
                "engine": {
                    "type": "string",
                    "description": "Search engine: google, duckduckgo, or bing.",
                },
                "title": {"type": "string"},
                "js_code": {"type": "string"},
            },
        },
    ),
    ToolDefinition(
        name="list_shortcuts",
        description="List installed macOS Shortcuts via `shortcuts list` (optionally filtered by folder).",
        tier=3,
        domain="shortcuts_utilities",
        safe_rankable=True,
        primary_op_keys=("operation",),
        parameters={
            "type": "object",
            "properties": {
                "folder": {"type": "string"},
            },
        },
    ),
    ToolDefinition(
        name="run_shortcut",
        description="Invoke a named macOS Shortcut via `shortcuts run` (Sensitive; requires Confirmation Gate).",
        tier=3,
        domain="shortcuts_utilities",
        primary_op_keys=("operation",),
        parameters={
            "type": "object",
            "properties": {
                "shortcut_name": {"type": "string"},
                "input_text": {"type": "string"},
                "input_path": {"type": "string"},
                "output_path": {"type": "string"},
            },
            "required": ["shortcut_name"],
        },
    ),
    ToolDefinition(
        name="run_terminal_command",
        description="Run a shell command in Terminal.app via Terminal.sdef (Sensitive; requires Confirmation Gate).",
        tier=2,
        domain="shortcuts_utilities",
        primary_op_keys=("operation",),
        parameters={
            "type": "object",
            "properties": {
                "command": {"type": "string"},
                "terminal_app": {
                    "type": "string",
                    "description": "Terminal application (Terminal).",
                },
            },
            "required": ["command"],
        },
    ),
    ToolDefinition(
        name="connect_screen_sharing",
        description="Open macOS Screen Sharing to a validated vnc:// host (Sensitive; requires Confirmation Gate).",
        tier=1,
        domain="shortcuts_utilities",
        primary_op_keys=("operation",),
        parameters={
            "type": "object",
            "properties": {
                "host": {"type": "string"},
            },
            "required": ["host"],
        },
    ),
    ToolDefinition(
        name="show_native_prompt",
        description="Display a native macOS StandardAdditions alert, dialog, or choose-from-list prompt.",
        tier=2,
        domain="shortcuts_utilities",
        safe_rankable=True,
        primary_op_keys=("operation",),
        parameters={
            "type": "object",
            "properties": {
                "operation": {
                    "type": "string",
                    "description": "Prompt kind: alert, dialog, or choose.",
                },
                "title": {"type": "string"},
                "message": {"type": "string"},
                "buttons": {"type": "array", "items": {"type": "string"}},
                "items": {"type": "array", "items": {"type": "string"}},
                "default_answer": {"type": "string"},
            },
            "required": ["message"],
        },
    ),
    ToolDefinition(
        name="lookup_definition",
        description="Look up a word definition natively via macOS CoreServices DCSCopyTextDefinition (dict:// fallback).",
        tier=1,
        domain="weather_maps_media",
        safe_rankable=True,
        primary_op_keys=("operation",),
        parameters={
            "type": "object",
            "properties": {
                "word": {"type": "string"},
            },
            "required": ["word"],
        },
    ),
    ToolDefinition(
        name="open_maps",
        description="Open Apple Maps to search a place or show directions (driving, walking, or transit).",
        tier=1,
        domain="weather_maps_media",
        safe_rankable=True,
        primary_op_keys=("operation",),
        parameters={
            "type": "object",
            "properties": {
                "operation": {
                    "type": "string",
                    "description": "Maps operation: search or directions.",
                },
                "query": {"type": "string"},
                "destination": {"type": "string"},
                "source": {"type": "string"},
                "mode": {
                    "type": "string",
                    "description": "Travel mode: driving (d), walking (w), or transit (r).",
                },
            },
        },
    ),
    ToolDefinition(
        name="open_weather",
        description="Open Apple Weather or query current conditions, forecast, or air quality via the ULTRON Shortcuts Pack.",
        tier=3,
        domain="weather_maps_media",
        safe_rankable=True,
        primary_op_keys=("operation",),
        parameters={
            "type": "object",
            "properties": {
                "operation": {
                    "type": "string",
                    "description": "Weather operation: open, current, forecast, or air_quality.",
                },
                "location": {"type": "string"},
            },
        },
    ),
    ToolDefinition(
        name="open_find_my",
        description="Open Apple Find My focused on devices, items, or people.",
        tier=1,
        domain="weather_maps_media",
        safe_rankable=True,
        primary_op_keys=("operation",),
        parameters={
            "type": "object",
            "properties": {
                "target": {
                    "type": "string",
                    "description": "Target view: devices, items, or people.",
                },
            },
        },
    ),
    ToolDefinition(
        name="open_podcasts",
        description="Open Apple Podcasts via podcasts://.",
        tier=1,
        domain="weather_maps_media",
        safe_rankable=True,
        primary_op_keys=("operation",),
        parameters={
            "type": "object",
            "properties": {},
        },
    ),
    ToolDefinition(
        name="manage_photos",
        description=(
            "Search Apple Photos or start slideshows (Safe), or export photos / delete albums "
            "and folders via Photos.sdef (Sensitive; requires Confirmation Gate)."
        ),
        tier=2,
        domain="weather_maps_media",
        primary_op_keys=("operation",),
        safe_operations=frozenset(
            {"search", "search_photos", "slideshow", "start_slideshow"}
        ),
        parameters={
            "type": "object",
            "properties": {
                "operation": {
                    "type": "string",
                    "description": (
                        "Operation: search_photos, start_slideshow, export_photos (Sensitive), "
                        "or delete_photos (Sensitive; Photos.sdef deletes albums/folders)."
                    ),
                },
                "query": {"type": "string"},
                "album_name": {"type": "string"},
                "target_id": {"type": "string"},
                "target_type": {
                    "type": "string",
                    "description": "Container type for delete_photos: album or folder.",
                },
                "dest_dir": {"type": "string"},
                "originals": {"type": "boolean"},
                "limit": {"type": "integer"},
            },
            "required": ["operation"],
        },
    ),
    ToolDefinition(
        name="open_book",
        description="Open a book (or the most recent book) in Apple Books via the ULTRON Shortcuts Pack.",
        tier=3,
        domain="weather_maps_media",
        safe_rankable=True,
        primary_op_keys=("operation",),
        parameters={
            "type": "object",
            "properties": {
                "book_title": {"type": "string"},
            },
        },
    ),
    ToolDefinition(
        name="play_audiobook",
        description="Play an audiobook (or resume the most recent audiobook) in Apple Books via the ULTRON Shortcuts Pack.",
        tier=3,
        domain="weather_maps_media",
        safe_rankable=True,
        primary_op_keys=("operation",),
        parameters={
            "type": "object",
            "properties": {
                "book_title": {"type": "string"},
            },
        },
    ),
    ToolDefinition(
        name="play_podcast",
        description="Play a podcast or latest episode in Apple Podcasts via the ULTRON Shortcuts Pack.",
        tier=3,
        domain="weather_maps_media",
        safe_rankable=True,
        primary_op_keys=("operation",),
        parameters={
            "type": "object",
            "properties": {
                "podcast_name": {"type": "string"},
            },
            "required": ["podcast_name"],
        },
    ),
    ToolDefinition(
        name="control_home",
        description=(
            "Open or control an Apple HomeKit accessory or scene via the ULTRON Shortcuts Pack "
            "(Sensitive; requires Confirmation Gate)."
        ),
        tier=3,
        domain="weather_maps_media",
        primary_op_keys=("operation",),
        parameters={
            "type": "object",
            "properties": {
                "home_url": {"type": "string"},
                "target": {"type": "string"},
            },
        },
    ),
    ToolDefinition(
        name="clipboard_action",
        description="Read or write the macOS system clipboard (NSPasteboard) or show a native notification.",
        tier=1,
        domain="shortcuts_utilities",
        safe_operations=frozenset(
            {"read", "get", "write", "set", "copy", "notify", "notification", "show_notification"}
        ),
        parameters={
            "type": "object",
            "properties": {
                "operation": {
                    "type": "string",
                    "description": "Operation: read, write, or notify.",
                },
                "value": {"type": "string"},
                "title": {"type": "string"},
                "body": {"type": "string"},
                "subtitle": {"type": "string"},
            },
            "required": ["operation"],
        },
    ),
    ToolDefinition(
        name="computer_use",
        description=(
            "Operate the screen via GUI inspection (AX tree + Vision screenshot), "
            "clicking, and typing for unscripted workflows or apps without a deterministic Tool."
        ),
        tier=4,
        domain="computer_use",
        parameters={
            "type": "object",
            "properties": {
                "goal": {
                    "type": "string",
                    "description": "High-level GUI task goal to execute step-by-step.",
                },
                "app_name": {
                    "type": "string",
                    "description": "Target application name if relevant.",
                },
            },
            "required": ["goal"],
        },
    ),
)


class ToolRegistry:
    """Single registry of deterministic Tools (Tiers 1-3) and Tier 4 Computer Use."""

    def __init__(self, tools: tuple[ToolDefinition, ...] = DEFAULT_TOOLS) -> None:
        self._tools = tools
        self._by_name = {tool.name: tool for tool in tools}

    def get(self, name: str) -> ToolDefinition | None:
        return self._by_name.get(name)

    def is_safe_rankable(
        self, name: str, arguments: dict[str, object] | None = None
    ) -> bool:
        tool = self._by_name.get(name)
        return tool.is_safe_rankable(arguments) if tool is not None else False

    def to_openai_tools(self) -> list[dict[str, object]]:
        return [tool.to_openai_tool() for tool in self._tools]
