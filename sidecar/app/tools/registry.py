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

    def is_safe_rankable(
        self, arguments: dict[str, object] | None = None
    ) -> bool:
        if self.safe_rankable:
            return True
        if self.safe_operations and isinstance(arguments, dict):
            op = str(arguments.get("operation") or "").strip().lower()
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
        description="Launch or focus a macOS application by name.",
        tier=1,
        domain="app_management",
        safe_rankable=True,
        parameters={
            "type": "object",
            "properties": {
                "app_name": {
                    "type": "string",
                    "description": "Name of the application to open or focus.",
                }
            },
            "required": ["app_name"],
        },
    ),
    ToolDefinition(
        name="quit_application",
        description="Quit a running macOS application gracefully.",
        tier=1,
        domain="app_management",
        parameters={
            "type": "object",
            "properties": {
                "app_name": {
                    "type": "string",
                    "description": "Name of the application to quit.",
                }
            },
            "required": ["app_name"],
        },
    ),
    ToolDefinition(
        name="manage_window",
        description="Resize, snap, tile, minimize, or focus an application window.",
        tier=1,
        domain="window_management",
        safe_rankable=True,
        parameters={
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "description": "Window action such as snap_left, snap_right, maximize, minimize, focus.",
                },
                "app_name": {
                    "type": "string",
                    "description": "Target application name if specified.",
                },
            },
            "required": ["action"],
        },
    ),
    ToolDefinition(
        name="search_files",
        description="Search local files via Spotlight or reveal a file in Finder.",
        tier=1,
        domain="file_management",
        safe_rankable=True,
        parameters={
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Filename or Spotlight search query.",
                }
            },
            "required": ["query"],
        },
    ),
    ToolDefinition(
        name="trash_file",
        description="Move a specified file or folder to the macOS Trash (Sensitive).",
        tier=1,
        domain="file_management",
        parameters={
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Path of the file or folder to move to Trash.",
                }
            },
            "required": ["path"],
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
        description="Read or write the system clipboard, show a notification, or run a named Shortcut.",
        tier=3,
        domain="shortcuts_utilities",
        parameters={
            "type": "object",
            "properties": {
                "operation": {"type": "string"},
                "value": {"type": "string"},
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

    def all_tools(self) -> tuple[ToolDefinition, ...]:
        return self._tools

    def is_safe_rankable(
        self, name: str, arguments: dict[str, object] | None = None
    ) -> bool:
        tool = self._by_name.get(name)
        return tool.is_safe_rankable(arguments) if tool is not None else False

    def to_openai_tools(self) -> list[dict[str, object]]:
        return [tool.to_openai_tool() for tool in self._tools]
