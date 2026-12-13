from dataclasses import dataclass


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
    require_distinct_output_ops: frozenset[str] = frozenset()
    forbid_same_output_ops: frozenset[str] = frozenset()

    def is_safe_rankable(
        self, arguments: dict[str, object] | None = None
    ) -> bool:
        op = ""
        if isinstance(arguments, dict):
            if any(arguments.get(k) is True for k in self.sensitive_flag_keys):
                return False
            if any(arguments.get(k) is not None for k in self.sensitive_presence_keys):
                return False
            op = str(
                arguments.get("operation") or arguments.get("action") or ""
            ).strip().lower()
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
                "action": {
                    "type": "string",
                    "description": (
                        "Window action: list, focus, snap_left, snap_right, left_half, right_half, "
                        "top_half, bottom_half, top_left, top_right, bottom_left, bottom_right, "
                        "maximize, center, move_resize, tile_two_up, minimize, unminimize, close, "
                        "toggle_fullscreen, show_desktop, mission_control, app_expose, stage_manager, "
                        "or send_keystroke (Sensitive)."
                    ),
                },
                "app_name": {
                    "type": "string",
                    "description": "Target application name if specified.",
                },
                "secondary_app_name": {"type": "string"},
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
            "required": ["action"],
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
            }
        ),
        parameters={
            "type": "object",
            "properties": {
                "operation": {
                    "type": "string",
                    "description": (
                        "Operation: metadata, open, reveal, create_folder, copy, move, rename, "
                        "trash, empty_trash, compress, convert_image, convert_document."
                    ),
                },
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
        description="Inspect or toggle macOS system settings such as Dark Mode, Wi-Fi, Bluetooth, Focus/DND, Night Shift, or brightness.",
        tier=1,
        domain="system_settings",
        parameters={
            "type": "object",
            "properties": {
                "setting": {"type": "string"},
                "value": {"type": "string"},
            },
            "required": ["setting"],
        },
    ),
    ToolDefinition(
        name="media_control",
        description="Control system volume, mute state, media playback, or take a screenshot.",
        tier=1,
        domain="media_capture",
        safe_rankable=True,
        parameters={
            "type": "object",
            "properties": {
                "action": {"type": "string"},
                "value": {"type": "string"},
            },
            "required": ["action"],
        },
    ),
    ToolDefinition(
        name="calendar_and_reminders",
        description="Query or create macOS Calendar events, Reminders, Notes, or Clock timers/alarms.",
        tier=1,
        domain="calendar_notes_clock",
        safe_operations=frozenset(
            {"list", "query", "search", "get", "read", "show", "check"}
        ),
        parameters={
            "type": "object",
            "properties": {
                "operation": {"type": "string"},
                "title": {"type": "string"},
                "when": {"type": "string"},
            },
            "required": ["operation"],
        },
    ),
    ToolDefinition(
        name="send_message",
        description="Search contacts, draft or send a message/email, or place a call.",
        tier=2,
        domain="communication",
        parameters={
            "type": "object",
            "properties": {
                "channel": {"type": "string"},
                "recipient": {"type": "string"},
                "body": {"type": "string"},
            },
            "required": ["channel", "recipient"],
        },
    ),
    ToolDefinition(
        name="open_url",
        description="Open a URL or web search in the default browser or inspect the active tab.",
        tier=2,
        domain="web_browsing",
        safe_rankable=True,
        parameters={
            "type": "object",
            "properties": {
                "url": {"type": "string"},
                "query": {"type": "string"},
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
