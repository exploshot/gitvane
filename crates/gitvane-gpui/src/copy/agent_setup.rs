pub const AGENT_SETUP_TITLE: &str = "Set up agents";
pub const AGENT_SETUP_INTRO_MICROVM: &str = "Agents for this repository run in an isolated guest and use your model accounts. Two things must be ready before the first run.";
pub const AGENT_SETUP_INTRO_HOST: &str = "Agents for this repository run on this computer, as you, and use your model accounts. Two things must be ready before the first run.";
pub const AGENT_SETUP_INTRO_UNSET: &str = "Connect a model provider before the first run.";
pub const AGENT_SETUP_CHOICE_PENDING_NOTE: &str =
    "GitVane asks where agents for this repository may run the first time you start one.";
pub const AGENT_SETUP_NOT_ALLOWED_LINE: &str =
    "Agents are not allowed in this repository. Change this in Repository settings > Agents.";
pub const AGENT_SETUP_REOPEN: &str = "Setup guide";
pub const AGENT_SETUP_CLOSE: &str = "Close guide";
pub const AGENT_SETUP_CHECK_AGAIN: &str = "Check again";
pub const AGENT_SETUP_CHECKING: &str = "Checking what is ready";
pub const AGENT_SETUP_OPEN_PROVIDERS: &str = "Open model providers";
pub const AGENT_SETUP_OPEN_IMAGE: &str = "Open guest image";
pub const AGENT_SETUP_OPEN_LAYERS: &str = "Open guest layers";

pub const AGENT_SETUP_STEP_PROVIDER: &str = "Connect a model provider";
pub const AGENT_SETUP_STEP_PROVIDER_DETAIL: &str =
    "Agents need at least one enabled Codex or Claude Code account to talk to a model.";
pub const AGENT_SETUP_STEP_IMAGE: &str = "Select or create a guest image";
pub const AGENT_SETUP_IMAGE_DETAIL: &str = "Pick the guest image agents boot from, then add the Codex or Claude Code layer. Image and layer are explained below.";
pub const AGENT_SETUP_STEP_HOST_CLI: &str = "Install Codex or Claude Code";
pub const AGENT_SETUP_HOST_CLI_DETAIL: &str = "Agents on this computer run as the Codex or Claude Code command line tool. Install at least one of them so GitVane can find it.";
pub const AGENT_SETUP_INSTALL_CODEX: &str = "Install Codex";
pub const AGENT_SETUP_INSTALL_CLAUDE: &str = "Install Claude Code";
pub const AGENT_SETUP_INSTALL_PAGE_FAILED: &str = "Could not open the install page";
pub const AGENT_SETUP_STEP_READY: &str = "Check readiness";
pub const AGENT_SETUP_READY: &str = "Everything is ready. Start a run from the Runs tab.";

pub const GUEST_IMAGE_EXPLANATION: &str = "The guest image is the base system every agent microVM boots from. GitVane downloads it once and keeps it unchanged.";
pub const GUEST_LAYER_EXPLANATION: &str = "A guest layer adds tools such as Codex, Claude Code or a Rust toolchain on top of the guest image. Layers are optional extras; the image itself never changes.";

pub const AGENT_SETUP_GAP_PROVIDER: &str = "No model provider is connected and enabled.";
pub const AGENT_SETUP_GAP_IMAGE: &str = "The guest image is not installed or cannot boot.";
pub const AGENT_SETUP_GAP_LAYER: &str = "No guest layer provides Codex or Claude Code.";
pub const AGENT_SETUP_GAP_HOST_CLI: &str =
    "The command line tool for your connected account is not installed on this computer.";

pub const AGENT_SETUP_STEP_DONE: &str = "Done";
pub const AGENT_SETUP_STEP_TODO: &str = "To do";
pub const AGENT_SETUP_STEP_CHECKING: &str = "Checking";
pub const AGENT_SETUP_STEP_UNKNOWN: &str = "Not checked";
pub const AGENT_SETUP_NOT_CHECKED: &str =
    "This could not be checked. The message center shows the reason. Use Check again to retry.";

pub const JOB_CHECKING_AGENT_SETUP: &str = "Checking agent setup";
pub const AGENT_SETUP_LOAD_FAILED: &str = "The agent setup could not be checked";
pub const AGENT_SETUP_LOAD_GROUP: &str = "agent-setup-load";
