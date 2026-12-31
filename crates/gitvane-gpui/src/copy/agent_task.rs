use super::about::About;

pub const AGENT_TASK_TITLE: &str = "Start an agent";
pub const AGENT_TASK_RUNNER_LABEL: &str = "Run with";
pub const AGENT_TASK_ONE_AGENT: &str = "One agent";
pub const AGENT_TASK_LOADING_DESCRIPTION: &str = "Loading the description\u{2026}";
pub const AGENT_TASK_TITLE_LABEL: &str = "Title";
pub const AGENT_TASK_TITLE_PLACEHOLDER: &str = "Short name for the change";
pub const AGENT_TASK_INSTRUCTIONS_LABEL: &str = "Task";
pub const AGENT_TASK_INSTRUCTIONS_PLACEHOLDER: &str = "What should it do?";
pub const AGENT_TASK_START: &str = "Start agent";
pub const AGENT_TASK_NEEDS_TITLE: &str = "Enter a title first";
pub const AGENT_TASK_NEEDS_INSTRUCTIONS: &str = "Enter a task first";
pub const AGENT_TASK_TARGET_LABEL: &str = "Review target";
pub const AGENT_TASK_TARGET_BRANCH: &str = "Local branch";
pub const AGENT_TASK_TARGET_RANGE: &str = "Commit range";
pub const AGENT_TASK_BRANCH_LABEL: &str = "Branch";
pub const AGENT_TASK_BASE_WORKTREE_LABEL: &str = "Base worktree";
pub const AGENT_TASK_BASE_CLEAR: &str = "Clear";
pub const AGENT_TASK_BASE_BRANCH_DETACHED: &str = "detached HEAD";
pub const AGENT_TASK_BASE_BRANCH_LABEL: &str = "Base branch";
pub const AGENT_TASK_BASE_LABEL: &str = "From";
pub const AGENT_TASK_HEAD_LABEL: &str = "To";
pub const AGENT_TASK_REVISION_PLACEHOLDER: &str = "Branch, tag or commit";
pub const AGENT_TASK_NEEDS_TARGET: &str = "Enter a valid review target first";
pub const AGENT_TASK_ROLE_LABEL: &str = "Role";
pub const AGENT_TASK_ROLE_ABOUT: About = [
    "Author implements a change.",
    "Reviewer reviews a local branch or commit range.",
    "Either agent works in its own worktree. Author is the default.",
];
