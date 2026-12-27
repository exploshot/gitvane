pub const MCP_GROUP: &str = "MCP servers";
pub const MCP_LINE: &str = "Only for runs on this computer.";
pub const MCP_EMPTY: &str = "No servers yet. Add one to give agent runs more tools.";
pub const MCP_ABOUT: &[&str] = &[
    "Runs on this computer with Claude Code or Codex get the servers that are on. Antigravity runs only in a microVM.",
    "Only writing runs you start get them: no microVM, review or conflict runs.",
    "Servers from .mcp.json in the repository are listed here and stay off until you switch them on.",
];
pub const SERVER_ADD: &str = "Add server";
pub const SERVER_EDIT: &str = "Edit";
pub const SERVER_REMOVE: &str = "Remove";
pub const SERVER_VIEW: &str = "View";
pub const SERVER_SWITCH_ABOUT: &[&str] = &[
    "Switching on shows the exact command or address and asks. Any change switches the server off again.",
];
pub const SERVER_SOURCE_SETTINGS: &str = "This repository's settings";
pub const SERVER_SOURCE_FILE: &str = ".mcp.json in the repository";
pub const SERVER_CHANGED: &str = "Changed since you switched it on, so it is off.";
pub const SERVER_MISSING: &str = "No longer in .mcp.json.";
pub const SERVER_REFUSED: &str =
    "Not usable: the name, command, arguments, address or variables are not allowed.";
pub const SERVER_CONFIRM_TITLE: &str = "MCP server";
pub const SERVER_WARNING: &str =
    "The program runs on this computer with your rights and starts in an empty folder.";
pub const SERVER_ADDRESS_WARNING: &str = "Agent runs send data to this address.";
pub const SERVER_VARIABLES: &str = "Passes on: ";
pub const SERVER_SWITCH_ON: &str = "Switch on";
pub const SERVER_SWITCH_OFF: &str = "Switch off";
pub const SERVER_NEW_TITLE: &str = "New MCP server";
pub const SERVER_EDIT_TITLE: &str = "Edit MCP server";
pub const SERVER_SAVE: &str = "Save server";
pub const SERVER_NAME: &str = "Name";
pub const SERVER_NAME_ABOUT: &[&str] =
    &["Letters, digits, - and _, up to 40. Not claude, codex, gitvane..., __ or a trailing _."];
pub const SERVER_TARGET: &str = "Command or address";
pub const SERVER_TARGET_ABOUT: &[&str] =
    &["A program name such as npx, a full path, or an https:// address."];
pub const SERVER_ARGUMENTS: &str = "Arguments";
pub const SERVER_ARGUMENTS_ABOUT: &[&str] = &[
    "One argument per line. Leave empty for an address. Never enter passwords or tokens here.",
    "No relative paths, no paths inside the repository and no ${: the server starts in an empty folder.",
];
pub const SERVER_VARIABLES_FIELD: &str = "Environment variables";
pub const SERVER_VARIABLES_ABOUT: &[&str] = &[
    "Names only, separated by spaces. The values are read from GitVane's environment when a run starts.",
    "For an address, one name: Codex sends its value as the bearer token, Claude Code runs send none.",
];
pub const RULE_REMOVE_TITLE: &str = "Remove rule?";
pub const SERVER_REMOVE_TITLE: &str = "Remove server?";
pub const REMOVE_WARNING: &str = "It is removed from this repository's settings.";
pub const REMOVE_CONFIRM: &str = "Remove";
