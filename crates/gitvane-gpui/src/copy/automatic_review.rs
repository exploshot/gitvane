use shared_types::automatic_review::{ReviewPass, ReviewSkip, ReviewStrictness};
use shared_types::text_safety::sanitize;

pub const REVIEW_SETTINGS_GROUP: &str = "Automatic reviews";
pub const REVIEW_SETTINGS_SHARED: &str = "The agent can read every file of the repository. What the agent reads goes to the service of the chosen account.";
pub const REVIEW_SETTINGS_ABOUT: &[&str] = &[
    "Notes are prepared with your own model account, with up to two agent runs per review.",
    "Without asking, the agent may read the changes and list, read and search every file of the repository.",
    "It can change nothing and post nothing.",
    "Each switch covers only its own kind of review. These settings apply to this computer only.",
];
pub const REVIEW_USE_DEFAULT: &str = "Use the default";
pub const REVIEW_USE_DEFAULT_HELP: &str = "Follow the settings of the application.";
pub const REVIEW_PREPARE_REQUESTED: &str = "Prepare my reviews";
pub const REVIEW_PREPARE_REQUESTED_HELP: &str =
    "When your review is requested, private notes are prepared in advance. Drafts are left out.";
pub const REVIEW_CHECK_OWN: &str = "Check my own pull requests";
pub const REVIEW_CHECK_OWN_HELP: &str =
    "After opening and after each push, drafts included, private notes are prepared.";
pub fn review_cost_line(runs: u32, limits: &str) -> String {
    let most = format!("At most {runs} agent runs a day for each repository.");
    format!("{most} {limits}").trim_end().to_owned()
}

pub const REVIEW_STRICTNESS: &str = "How strict";
pub const REVIEW_STRICTNESS_HELP: &str = "What is worth a note.";
pub const REVIEW_ACCOUNT: &str = "Account";
pub const REVIEW_ACCOUNT_HELP: &str = "Only the chosen account is used and pays, also at its limit. Automatic picks one and switches after a limit.";
pub const REVIEW_MODEL: &str = "Model";
pub const REVIEW_MODEL_HELP: &str = "Empty uses the model of the account. Press Return to save.";
pub const REVIEW_MODEL_PLACEHOLDER: &str = "Model of the account";
pub const REVIEW_DAILY_LIMIT: &str = "Reviews per day";
pub const REVIEW_DAILY_LIMIT_HELP: &str = "For each repository.";
pub const REVIEW_FORGET: &str = "Hidden kinds";
pub const REVIEW_FORGET_HELP: &str = "Kinds of notes you marked as not useful are not shown again.";
pub const REVIEW_FORGET_ACTION: &str = "Forget hidden kinds";
pub const REVIEW_CHOICE_MISSING: &str =
    "Nothing is prepared until you choose above where agents may run for this repository.";
pub const REVIEW_CHOICE_NOT_ALLOWED: &str = "Agents are not allowed for this repository, so nothing is prepared. You can change that above.";

pub const REVIEW_SETTINGS_LOAD_FAILED: &str = "Automatic review settings could not be loaded";
pub const REVIEW_SETTINGS_SAVE_FAILED: &str = "Automatic review settings could not be saved";
pub const JOB_LOADING_REVIEW_SETTINGS: &str = "Loading automatic review settings";
pub const JOB_SAVING_REVIEW_SETTINGS: &str = "Saving automatic review settings";
pub const JOB_LOADING_NOTES: &str = "Loading review notes";
pub const JOB_HIDING_NOTE: &str = "Hiding the note";
pub const NOTES_LOAD_FAILED: &str = "Review notes could not be loaded";
pub const NOTE_HIDE_FAILED: &str = "The note could not be hidden";
pub const AUTOMATIC_REVIEW_FAILED: &str = "An automatic review did not finish";
pub const AUTOMATIC_REVIEW_UNAVAILABLE: &str = "Automatic reviews could not run";
pub const AUTOMATIC_REVIEW_CANCEL_FAILED: &str = "The automatic review could not be cancelled";

pub const NOTES_TITLE: &str = "Notes";
pub const NOTES_PRIVATE: &str = "Only you see this";
pub const NOTES_NONE_YET: &str = "No notes for this pull request yet.";
pub const NOTES_NONE_FOUND: &str = "Nothing found.";
pub const NOTES_FAILED: &str = "The review did not finish.";
pub const NOTES_SOLVED: &str = "Solved since";
pub const NOTE_GO_TO_LINE: &str = "Go to line";
pub const NOTE_NOT_USEFUL: &str = "Not useful";
pub const NOTES_REVIEW_AGAIN: &str = "Review again";
pub const JOB_REOPENING_REVIEW: &str = "Opening the review again";
pub const REVIEW_AGAIN_FAILED: &str = "The review could not be opened again";
const NOTES_WITHOUT_DIFF: &str =
    "The diff of these files was missing or cut, so they may not have been looked at in full:";

pub fn review_job_label(number: u64) -> String {
    format!("Preparing the review of #{number}")
}

pub fn notes_older_commit(head_oid: &str) -> String {
    let short: String = head_oid.chars().take(crate::theme::SHORT_SHA_LEN).collect();
    format!("These notes are for an older commit, {short}.")
}

pub fn notes_without_diff(paths: &[String]) -> String {
    format!("{NOTES_WITHOUT_DIFF} {}", sanitize(&paths.join(", ")))
}

pub fn note_location(path: &str, line: u32) -> String {
    format!("{}:{line}", sanitize(path))
}

pub fn note_hint(title: &str, failure_case: &str) -> String {
    format!("{NOTES_PRIVATE}: {title}\n{failure_case}")
}

pub const fn notes_preparing(pass: ReviewPass) -> &'static str {
    match pass {
        ReviewPass::Find => "Preparing notes: looking for problems.",
        ReviewPass::Disprove => "Preparing notes: checking what was found.",
    }
}

pub const fn strictness_label(strictness: ReviewStrictness) -> &'static str {
    match strictness {
        ReviewStrictness::LikelyBugs => "Likely bugs",
        ReviewStrictness::Design => "Also design",
        ReviewStrictness::Style => "Also style",
    }
}

pub const fn review_skip_line(skip: ReviewSkip) -> &'static str {
    match skip {
        ReviewSkip::NoAgentChoice => {
            "Not prepared: you have not chosen where agents may run for this repository."
        }
        ReviewSkip::AgentsNotAllowed => "Not prepared: agents are not allowed for this repository.",
        ReviewSkip::ForkNeedsIsolation => {
            "Not prepared: code from a fork or from someone else is only reviewed in a microVM."
        }
        ReviewSkip::AgentNeedsIsolation => "Not prepared: this agent only runs in a microVM.",
        ReviewSkip::IsolationUnavailable => "Not prepared: no microVM is available here.",
        ReviewSkip::NoAccount => "Not prepared: no model account is connected.",
        ReviewSkip::DailyLimitReached => "Not prepared: today's limit of reviews is reached.",
        ReviewSkip::PullRequestClosed => "Not prepared: the pull request is closed.",
        ReviewSkip::ChangeTooLarge => "Not prepared: the change is too large.",
        ReviewSkip::WaitedTooLong => "Not finished: the review waited too long for its turn.",
        ReviewSkip::HeadMoved => "Not finished: a newer commit was pushed.",
    }
}
