pub const AGENT_SETUP_TITLE: &str = "Set up agents";
pub const AGENT_SETUP_REOPEN: &str = "Setup guide";
pub const AGENT_SETUP_AGENTS: &str = "Agents";
pub const AGENT_SETUP_NOT_ALLOWED_LINE: &str =
    "Agents are not allowed in this repository. Change this in Repository settings > Agents.";
pub const AGENT_SETUP_NOT_ALLOWED: &str = "Not allowed";
pub const AGENT_SETUP_CHECK_AGAIN: &str = "Check again";
pub const AGENT_SETUP_CHECKING: &str = "Checking what is ready";
pub const AGENT_SETUP_OPEN_PROVIDERS: &str = "Open model providers";
pub const AGENT_SETUP_OPEN_IMAGE: &str = "Open guest image";
pub const AGENT_SETUP_OPEN_LAYERS: &str = "Open guest layers";

pub const AGENT_SETUP_STEP_PROVIDER: &str = "Connect a model provider";
pub const AGENT_SETUP_STEP_IMAGE: &str = "Select or create a guest image";
pub const AGENT_SETUP_STEP_HOST_CLI: &str = "Install Codex or Claude Code";
pub const AGENT_SETUP_INSTALL_CODEX: &str = "Install Codex";
pub const AGENT_SETUP_INSTALL_CLAUDE: &str = "Install Claude Code";
pub const AGENT_SETUP_INSTALL_PAGE_FAILED: &str = "Could not open the install page";

pub const AGENT_SETUP_PENDING_ABOUT: &[&str] =
    &["GitVane asks where agents for this repository may run the first time you start one."];
pub const AGENT_SETUP_GUEST_ABOUT: &[&str] = &[
    "The guest image is the base system every agent microVM boots from. GitVane downloads it once and keeps it unchanged.",
    "A guest layer adds tools such as Codex, Claude Code or Rust to the guest image. The image itself never changes.",
];

pub const AGENT_SETUP_STEP_DONE: &str = "Done";
pub const AGENT_SETUP_STEP_TODO: &str = "To do";
pub const AGENT_SETUP_STEP_CHECKING: &str = "Checking";
pub const AGENT_SETUP_STEP_UNKNOWN: &str = "Not checked";

pub const JOB_CHECKING_AGENT_SETUP: &str = "Checking agent setup";
pub const AGENT_SETUP_LOAD_FAILED: &str = "The agent setup could not be checked";
pub const AGENT_SETUP_LOAD_GROUP: &str = "agent-setup-load";
