pub type About = [&str; 3];

pub const ABOUT_AGENT_ON_THIS_COMPUTER: About = [
    "It can read and change your files, use your keys and your network, change GitVane's \
     settings and approve its own requests.",
    "A separate worktree only avoids mix-ups; a program it leaves in the background can keep \
     running after Stop.",
    "Nothing is chosen until you choose; your approvals protect you reliably only in a microVM.",
];
pub const ABOUT_AGENT_IN_MICRO_VM: About = [
    "The agent runs in a small virtual machine on a copy of this repository's files.",
    "Choosing it needs virtualization on this computer and a download.",
    "Nothing is chosen until you choose.",
];
pub const ABOUT_AGENT_NOT_ALLOWED: About = [
    "No agent starts in this repository.",
    "If agents are running, GitVane asks before it stops them.",
    "Nothing is chosen until you choose.",
];
pub const ABOUT_REPOSITORY_ACCESS: About = [
    "GitVane may only open folders you chose in the system folder picker.",
    "Revoke takes access back. Choose the folder again, then retry from its tab.",
    "Access never expires by itself.",
];
