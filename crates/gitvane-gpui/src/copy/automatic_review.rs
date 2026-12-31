use shared_types::automatic_review::{ReviewPass, ReviewSkip, ReviewStrictness};
use shared_types::text_safety::sanitize;

pub const REVIEW_SETTINGS_ABOUT: &[::texts::Text] = &[
    super::REVIEW_SETTINGS_ABOUT_0,
    super::REVIEW_SETTINGS_ABOUT_1,
    super::REVIEW_SETTINGS_ABOUT_2,
    super::REVIEW_SETTINGS_ABOUT_3,
];
pub fn review_cost_line(runs: u32, limits: &str) -> String {
    let most = super::review_daily_runs(runs);
    format!("{most} {limits}").trim_end().to_owned()
}

pub fn notes_older_commit(head_oid: &str) -> String {
    let short: String = head_oid.chars().take(crate::theme::SHORT_SHA_LEN).collect();
    super::notes_for_older(short)
}

pub fn notes_without_diff(paths: &[String]) -> String {
    super::notes_diff_missing(sanitize(&paths.join(", ")))
}

pub fn note_location(path: &str, line: u32) -> String {
    format!("{}:{line}", sanitize(path))
}

pub fn note_hint(title: &str, failure_case: &str) -> String {
    format!("{}: {title}\n{failure_case}", super::NOTES_PRIVATE)
}

pub fn notes_preparing(pass: ReviewPass) -> &'static str {
    match pass {
        ReviewPass::Find => super::NOTES_PREPARING_FIND.as_str(),
        ReviewPass::Disprove => super::NOTES_PREPARING_CHECK.as_str(),
    }
}

pub fn strictness_label(strictness: ReviewStrictness) -> &'static str {
    match strictness {
        ReviewStrictness::LikelyBugs => super::STRICTNESS_BUGS.as_str(),
        ReviewStrictness::Design => super::STRICTNESS_DESIGN.as_str(),
        ReviewStrictness::Style => super::STRICTNESS_STYLE.as_str(),
    }
}

pub fn review_skip_line(skip: ReviewSkip) -> &'static str {
    match skip {
        ReviewSkip::NoAgentChoice => super::REVIEW_SKIP_NO_CHOICE.as_str(),
        ReviewSkip::AgentsNotAllowed => super::REVIEW_SKIP_NOT_ALLOWED.as_str(),
        ReviewSkip::ForkNeedsIsolation => super::REVIEW_SKIP_FORK.as_str(),
        ReviewSkip::AgentNeedsIsolation => super::REVIEW_SKIP_ISOLATION.as_str(),
        ReviewSkip::AntigravityNeedsPerson => super::REVIEW_SKIP_ANTIGRAVITY.as_str(),
        ReviewSkip::IsolationUnavailable => super::REVIEW_SKIP_NO_VM.as_str(),
        ReviewSkip::NoAccount => super::REVIEW_SKIP_NO_ACCOUNT.as_str(),
        ReviewSkip::DailyLimitReached => super::REVIEW_SKIP_DAILY_LIMIT.as_str(),
        ReviewSkip::PullRequestClosed => super::REVIEW_SKIP_CLOSED.as_str(),
        ReviewSkip::ChangeTooLarge => super::REVIEW_SKIP_TOO_LARGE.as_str(),
        ReviewSkip::WaitedTooLong => super::REVIEW_SKIP_WAITED.as_str(),
        ReviewSkip::HeadMoved => super::REVIEW_SKIP_HEAD_MOVED.as_str(),
    }
}
