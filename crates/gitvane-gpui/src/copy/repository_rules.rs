pub const RULES_GROUP: &str = "Rules";
pub const RULES_LINE: &str = "Sentences every agent run of this repository gets.";
pub const RULES_EMPTY: &str = "No rules yet. Add a sentence that every agent run should follow.";
pub const RULES_ABOUT: &[&str] = &[
    "Rules that are on are added to new runs that write, review or resolve conflicts, here or in a microVM, with every agent program.",
    "You see them in the run's instructions. Runs that already exist do not change.",
    "GitVane keeps them for this repository, not in a file. Do not put passwords or tokens into them.",
];
pub const RULE_ADD: &str = "Add rule";
pub const RULE_EDIT: &str = "Edit";
pub const RULE_REMOVE: &str = "Remove";
pub const RULE_SOURCE: &str = "This repository's settings";
pub const RULE_SWITCH_ABOUT: &[&str] =
    &["Off keeps the sentence here but leaves it out of new runs."];
pub const RULE_NEW_TITLE: &str = "New rule";
pub const RULE_EDIT_TITLE: &str = "Edit rule";
pub const RULE_FIELD: &str = "Rule";
pub const RULE_FIELD_ABOUT: &[&str] = &[
    "One sentence in your own words, for example: Run the tests before you finish.",
    "Do not enter secrets. Name the variable that holds them instead.",
];
pub const RULE_PLACEHOLDER: &str = "Run the tests before you finish.";
pub const RULE_SAVE: &str = "Save rule";
pub const SKILLS_GROUP: &str = "Skills";
pub const SKILLS_LINE: &str = "Instruction files of this repository, off until you switch them on.";
pub const SKILLS_EMPTY: &str = "This repository has no skill files.";
pub const SKILLS_ABOUT: &[&str] = &[
    "A skill is a SKILL.md file in .gitvane/skills/<name>/ or .claude/skills/<name>/. Add, change or delete it in the repository.",
    "A skill that is on is added to the instructions of new agent runs.",
    "Anyone who can change the repository can change the file, so a skill goes off when its text changes.",
];
pub const SKILL_SWITCH_ABOUT: &[&str] =
    &["On adds the text shown under View to new runs, for as long as the file stays unchanged."];
pub const SKILL_VIEW: &str = "View";
pub const SKILL_CLOSE: &str = "Close";
pub const SKILL_SWITCH_ON: &str = "Switch on";
pub const SKILL_SWITCH_OFF: &str = "Switch off";
pub const SKILL_CHANGED: &str = "The file changed since you switched it on, so it is off.";
pub const SKILL_MISSING: &str = "The file is gone. Switch it off to remove it from this list.";
pub const SKILL_REFUSED: &str =
    "Not usable: a link, too many, hidden characters, not plain text or over 12 KiB.";
pub const MCP_GROUP: &str = "MCP servers";
pub const MCP_UNAVAILABLE: &str = "GitVane cannot start other MCP servers in agent runs yet.";
pub const MCP_ABOUT: &[&str] = &[
    "Agent runs get GitVane's own tools. What they may do with them is set on the Agents page.",
    "There is nothing to add here until a run can use another server.",
];
pub const RULES_LOAD_FAILED: &str = "Could not load rules and skills";
pub const RULES_SAVE_FAILED: &str = "Could not save the change";
pub const JOB_SAVING_RULES: &str = "Saving rules and skills";
