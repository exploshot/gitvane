pub const DASHBOARD_FETCH_ALL: &str = "Fetch all";
pub const QUEUE_TITLE: &str = "For you";
pub const QUEUE_FILTER_ALL: &str = "All";
pub const QUEUE_FILTER_REVIEWS: &str = "Reviews";
pub const QUEUE_FILTER_PLANS: &str = "Plans and agents";
pub const QUEUE_FILTER_SYNC: &str = "Sync";
pub const QUEUE_LABEL_PLAN: &str = "Plan needs you";
pub const QUEUE_LABEL_REMOTE: &str = "Remote closed";
pub const QUEUE_LABEL_REVIEW: &str = "Review requested";
pub const QUEUE_LABEL_CHECKS: &str = "Checks failing";
pub const QUEUE_LABEL_CONFLICTS: &str = "Merge conflicts";
pub const QUEUE_LABEL_AGENT: &str = "Agent finished";
pub const QUEUE_LABEL_AGENT_ASKS: &str = "Agent asks";
pub const QUEUE_LABEL_BEHIND: &str = "Behind remote";
pub const QUEUE_LABEL_MISSING: &str = "Repository missing";
pub const RELOCATE_REPOSITORY: &str = "Locate";
pub const QUEUE_EMPTY: &str = "Nothing needs you right now.";
pub const QUEUE_EMPTY_GROUP: &str = "Nothing in this group.";
pub const QUEUE_LOADING: &str = "Checking repositories\u{2026}";
pub const QUEUE_SOURCE_PULL_REQUESTS: &str = "Pull requests";
pub const QUEUE_ACTION_INBOX: &str = "Open inbox";
pub const QUEUE_ACTION_FAILURE: &str = "View failure";
pub const QUEUE_ACTION_RECONNECT: &str = "Reconnect";
pub const QUEUE_ACTION_PLAN: &str = "Open plan";
pub const QUEUE_ACTION_RUNS: &str = "Open runs";
pub const QUEUE_ACTION_REPOSITORY: &str = "Open repository";
pub const QUEUE_FOOTER_LOADING: &str = "Pull request counts are loading";
pub const QUEUE_FOOTER_UNAVAILABLE: &str = "Pull request counts are unavailable";
pub const QUEUE_FOOTER_CONNECT: &str = "Connect an account to see pull requests";
pub const NO_REPOSITORY_REASON: &str = "Open or clone a repository first.";
pub const INBOX_EMPTY_REASON: &str = "Open a repository or connect an account first.";
pub const REMOVE_FROM_RECENTS: &str = "Remove";
pub const PIN_REPOSITORY: &str = "Pin repository";
pub const UNPIN_REPOSITORY: &str = "Unpin repository";
pub const PIN_FAILED: &str = "Could not change the repository pin.";
pub const PIN_DROPPED: &str = "Pin dropped: the recent list is full.";
pub const PINS_LOAD_FAILED: &str = "Could not load pinned repositories.";
pub const REPOSITORIES_TITLE: &str = "Repositories";
pub const SORT_ACTIVITY: &str = "Activity";
pub const SORT_NAME: &str = "Name";
pub const STATE_CLEAN: &str = "Clean";
pub const STATE_CHECKING: &str = "Checking";
pub const STATE_STALE: &str = "Stale";
pub const STATE_SESSION_CLOSED: &str = "Session closed";
pub const STATE_SESSION_LIVE: &str = "Session open";
pub const ACTIVITY_TITLE: &str = "Activity";
pub const ACTIVITY_PROGRAMMES: &str = "Programmes";
pub const ACTIVITY_RUNS: &str = "Agent runs";
pub const ACTIVITY_PROGRAMMES_LOADING: &str = "Loading programmes\u{2026}";
pub const ACTIVITY_PROGRAMMES_FAILED: &str = "Programmes could not be loaded.";
pub const ACTIVITY_RUNS_FAILED: &str = "Agent runs are unavailable.";
pub const ACTIVITY_PROGRAMMES_UNLOADED: &str = "Open the Programme tab to load programmes.";
pub const ACTIVITY_PROGRAMMES_EMPTY: &str = "No programmes yet.";
pub const ACTIVITY_RUNS_LOADING: &str = "Loading agent runs\u{2026}";
pub const ACTIVITY_RUNS_UNLOADED: &str = "Open a repository to see its agent runs.";
pub const ACTIVITY_RUNS_EMPTY: &str = "No agent runs.";
pub const ACTIVITY_ACTIVE: &str = "Active";

pub fn queue_stale_age(checked_at: &str) -> String {
    format!("Stale, checked {checked_at}")
}

pub fn pull_chip(count: u32) -> String {
    format!("Pull {count}")
}

pub fn state_changed(count: usize) -> String {
    format!("{count} changed")
}

pub fn queue_review_text(count: usize) -> String {
    format!(
        "{} waiting for your review",
        super::plural(count, "pull request is", "pull requests are")
    )
}

pub fn queue_behind_text(head: &str, count: u32) -> String {
    format!("{head} is {count} behind its upstream")
}

pub fn queue_checks_text(title: &str, failed: i64) -> String {
    format!("{title}: {}", super::plural(failed, "check failing", "checks failing"))
}

pub fn queue_plan_text(title: &str, needs_you: usize) -> String {
    format!("{title}: {}", super::plural(needs_you, "needs you", "need you"))
}

pub fn queue_agent_text(title: &str) -> String {
    format!("{title} finished")
}

pub fn queue_agent_asks_text(title: &str, calls: usize) -> String {
    match calls {
        1 => format!("{title} waits to use a tool"),
        _ => format!("{title} waits to use tools: {calls} calls"),
    }
}

pub fn queue_meta(source: &str, age: Option<&str>) -> String {
    match age {
        Some(age) => format!("{source} \u{b7} {age}"),
        None => source.to_owned(),
    }
}

pub fn queue_footer(review: usize, authored: usize) -> String {
    format!(
        "{} \u{b7} {}",
        super::plural(review, "pull request needs your review", "pull requests need your review"),
        super::plural(authored, "is yours", "are yours")
    )
}

pub fn plan_steps(done: usize, total: usize) -> String {
    format!("{done} of {total} steps")
}
