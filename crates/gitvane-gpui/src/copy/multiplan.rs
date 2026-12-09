use super::plural;

pub const MULTIPLAN_TAB: &str = "Multiplan";
pub const MULTIPLAN_RETRY_ACTION: &str = "Retry";
pub const MULTIPLAN_GOAL_ADD: &str = "Add a goal";
pub const MULTIPLAN_REPOSITORIES: &str = "Repositories";
pub const MULTIPLAN_CRITICAL_PATH: &str = "Critical path";
pub const MULTIPLAN_SHOW_DEPENDENCIES: &str = "Show in Dependencies";
pub const MULTIPLAN_ADD_PRS_ACTION: &str = "Add pull requests";
pub const JOB_LOADING_MULTIPLANS: &str = "Loading multiplans";
pub const JOB_LOADING_PROGRAMMES: &str = "Loading programme summaries";
pub const JOB_LOADING_MULTIPLAN: &str = "Loading multiplan";
pub const MULTIPLAN_LIST_FAILED: &str = "Could not load multiplans";
pub const MULTIPLAN_LOAD_FAILED: &str = "Could not load the multiplan";
pub const MULTIPLAN_MISSING_PR: &str = "Multiplan PR unavailable";
pub const MULTIPLAN_MISSING_EDGE: &str = "Multiplan dependency unavailable";
pub const MULTIPLAN_NO_PR_SELECTED: &str = "No multiplan PR is selected";
pub const MULTIPLAN_REPOSITORY_ACTION_FAILED: &str = "Could not open the PR repository";
pub const MULTIPLAN_MISSING_GROUP: &str = "Multiplan group unavailable";
pub const MULTIPLAN_EMPTY: &str = "No multiplans";
pub const MULTIPLAN_QUEUE: &str = "Work queue";
pub const MULTIPLAN_ACTION_APPROVE: &str = "Approve";
pub const MULTIPLAN_ACTION_VIEW: &str = "View";
pub const MULTIPLAN_NEARBY_SEARCH_PLACEHOLDER: &str =
    "Search pull requests by key, title, or repository";
pub const MULTIPLAN_SEARCH_PLACEHOLDER: &str = "Search work queue by key, title, or repository";
pub const MULTIPLAN_NO_MATCH: &str = "No work queue PRs match this search.";
pub const MULTIPLAN_NEXT: &str = "Do next";
pub const MULTIPLAN_NOTHING_NEXT: &str = "Nothing needs you. Queued builds run in the window.";
pub const MULTIPLAN_THEN: &str = "Then";
pub const MULTIPLAN_WHY_PAUSED: &str = "Approved. Builds are paused.";
pub const MULTIPLAN_EMPTY_DETAIL: &str =
    "A multiplan groups open PRs, orders them by dependency and builds them overnight.";

pub const MULTIPLAN_PROGRAMME_EMPTY: &str = "No pull requests in this programme yet";
pub const MULTIPLAN_PROGRAMME_EMPTY_DETAIL: &str = "Add pull requests or start from a stack. GitVane orders them by dependency and builds them inside your build window.";

pub const MULTIPLAN_GUIDE: [(&str, &str); 4] = [
    ("Add pull requests", "From any connected repository."),
    ("Check the order", "Dependencies show which pull request must merge first."),
    ("Approve each plan", "Builds start only after you approve."),
    ("Set a build window", "Builds run inside it, outside working hours."),
];

pub const MULTIPLAN_BUCKET_NEEDS_ANSWER: &str = "Answer a question";
pub const MULTIPLAN_BUCKET_NEEDS_APPROVAL: &str = "Approve to build";
pub const MULTIPLAN_BUCKET_READY: &str = "Ready to build";
pub const MULTIPLAN_BUCKET_WAITING: &str = "Waits on open PRs";
pub const MULTIPLAN_BUCKET_IN_PROGRESS: &str = "Running now";

pub const MULTIPLAN_STATUS_NOT_STARTED: &str = "Not started";
pub const MULTIPLAN_STATUS_WAITS_YOU: &str = "Needs your answer";
pub const MULTIPLAN_STATUS_NEEDS_FIX: &str = "Needs fix";
pub const MULTIPLAN_STATUS_READY_MERGE: &str = "Ready to merge";
pub const MULTIPLAN_STATUS_IN_PROGRESS: &str = "In progress";
pub const MULTIPLAN_STATUS_MERGED: &str = "Merged";

pub const MULTIPLAN_CI_GREEN: &str = "CI green";
pub const MULTIPLAN_CI_RED: &str = "CI red";
pub const MULTIPLAN_CI_RUNNING: &str = "CI running";
pub const MULTIPLAN_CI_FLAKY: &str = "CI flaky";
pub const MULTIPLAN_CI_UNKNOWN: &str = "CI unknown";

pub const JOB_MARKING_MULTIPLAN_READ: &str = "Marking multiplan PR read";
pub const MULTIPLAN_READ_FAILED: &str = "Could not mark the PR read";
pub const MULTIPLAN_READ_UNREAD: &str = "Unread";
pub const MULTIPLAN_READ_READ: &str = "Read";
pub const MULTIPLAN_READ_CHANGED: &str = "Changed";

pub fn multiplan_totals(prs: usize, repositories: usize, approved: usize) -> String {
    format!(
        "{} · {} · {approved} approved",
        plural(prs, "PR", "PRs"),
        plural(repositories, "repository", "repositories")
    )
}

pub fn multiplan_open_questions(count: usize) -> String {
    format!("{count} open questions")
}

pub fn multiplan_builds(start: &str) -> String {
    format!("Builds tonight {start}")
}

pub fn multiplan_why_answer(dependents: usize) -> String {
    match dependents {
        0 => "A planner question holds this build.".to_owned(),
        _ => format!(
            "A planner question holds this build and {}.",
            plural(dependents, "dependent item", "dependent items")
        ),
    }
}

pub fn multiplan_why_approve(revision: i64) -> String {
    format!("Revision {revision} of the plan waits for your approval.")
}

pub fn multiplan_why_window(start: &str) -> String {
    format!("Approved. Builds when the window opens at {start}.")
}

pub const MULTIPLAN_WANTS_MERGE: &str = "Wants to merge";

pub fn multiplan_matching(matching: usize, total: usize) -> String {
    format!("{matching} of {}", plural(total, "PR", "PRs"))
}

pub const MULTIPLAN_BUILD_UNAVAILABLE: &str = "Starting builds is unavailable here";
pub const MULTIPLAN_OPEN_PR_UNAVAILABLE: &str = "Opening pull requests is unavailable here";
pub const MULTIPLAN_PANEL_CLOSE: &str = "Close";
pub const MULTIPLAN_PANEL_PREVIOUS: &str = "Previous";
pub const MULTIPLAN_PANEL_NEXT: &str = "Next";
pub const MULTIPLAN_APPROVAL_CONFIRM: &str =
    "I approve this plan, verification checks, and the decisions shown above.";
pub const MULTIPLAN_APPROVE_ACTION: &str = "Approve PR";
pub const MULTIPLAN_START_ACTION: &str = "Start approved build";
pub const MULTIPLAN_OPEN_PR_ACTION: &str = "Open pull request";
pub const MULTIPLAN_OPEN_PR_CONFIRM_ACTION: &str = "Confirm: create pull request on the provider";
pub const MULTIPLAN_RERUN_ACTION: &str = "Re-run";
pub const MULTIPLAN_REFRESH_ACTION: &str = "Refresh queued builds";
pub const MULTIPLAN_REVISION: &str = "Multiplan revision";
pub const MULTIPLAN_CONTENT_HASH: &str = "Content being approved";
pub const MULTIPLAN_CONTENT_HASH_COPY: &str = "Copy content hash";
pub const MULTIPLAN_DECISION_SUMMARY: &str = "Decision summary";
pub const MULTIPLAN_NO_DECISIONS: &str = "No decisions recorded";
pub const MULTIPLAN_UNANSWERED: &str = "No current answer";
pub const MULTIPLAN_STEPS: &str = "Implementation steps";
pub const MULTIPLAN_VERIFICATION: &str = "Verify checks";
pub const MULTIPLAN_APPROVAL_PENDING: &str = "Pending approval";
pub const MULTIPLAN_APPROVAL_CHANGED: &str = "Changed — review and approve again";
pub const MULTIPLAN_APPROVAL_APPROVED: &str = "Approved";
pub const MULTIPLAN_APPROVE_BUSY: &str = "Another approval action is in progress";
pub const MULTIPLAN_APPROVE_NEEDS_PR: &str = "Select a PR to approve";
pub const MULTIPLAN_APPROVE_MERGED: &str = "This PR is already merged";
pub const MULTIPLAN_APPROVE_ALREADY: &str = "This PR is already approved";
pub const MULTIPLAN_APPROVE_UNAVAILABLE: &str = "The repository is unavailable";
pub const MULTIPLAN_APPROVE_NEEDS_CONFIRMATION: &str = "Tick the confirmation to approve";
pub const JOB_APPROVING_MULTIPLAN: &str = "Approving multiplan PR";
pub const JOB_STARTING_MULTIPLAN_BUILD: &str = "Starting multiplan build";
pub const JOB_OPENING_MULTIPLAN_PR: &str = "Opening multiplan pull request";
pub const JOB_REFRESHING_MULTIPLAN_BUILDS: &str = "Refreshing queued builds";
pub const MULTIPLAN_APPROVE_FAILED: &str = "Could not approve the PR";
pub const MULTIPLAN_OPEN_PR_FAILED: &str = "Could not open the pull request";
pub const MULTIPLAN_START_FAILED: &str = "Could not start the build";
pub const MULTIPLAN_REFRESH_FAILED: &str = "Could not refresh queued builds";
pub const MULTIPLAN_BUILD_FAILED: &str = "Multiplan build failed";
pub const MULTIPLAN_VERIFY_UNIT: &str = "unit";
pub const MULTIPLAN_VERIFY_SANDBOX: &str = "sandbox";
pub const MULTIPLAN_VERIFY_PR_CI: &str = "PR CI";
pub const MULTIPLAN_VERIFY_REVIEW_ENV: &str = "review env";
pub const MULTIPLAN_VERIFY_HARDWARE: &str = "hardware";
pub const MULTIPLAN_VERIFY_UPSTREAM_CI: &str = "upstream CI";

pub fn multiplan_approve_branch(prefix: &str) -> String {
    format!("Target branch must start with {prefix}")
}

pub fn multiplan_dotted(head: &str, tail: &str) -> String {
    format!("{head}{MULTIPLAN_META_SEPARATOR}{tail}")
}

pub fn multiplan_minutes(minutes: i64) -> String {
    format!("{minutes} min")
}

pub fn programme_nav_label(title: &str, needs_you: Option<usize>) -> String {
    match needs_you {
        Some(count) if count > 0 => {
            multiplan_dotted(title, &format!("{} you", plural(count, "item needs", "items need")))
        }
        _ => title.to_owned(),
    }
}

pub fn multiplan_missing_edge(id: &str) -> String {
    format!("{MULTIPLAN_MISSING_EDGE}: {id}")
}

pub fn multiplan_missing_pr(id: &str) -> String {
    format!("{MULTIPLAN_MISSING_PR}: {id}")
}

pub const MULTIPLAN_REPOSITORY_NOT_OPENED: &str = "Not open locally";
pub const MULTIPLAN_REPOSITORY_MISSING: &str = "Path missing";
pub const MULTIPLAN_REPOSITORY_INVALID: &str = "Not a repository";
pub const MULTIPLAN_REPOSITORY_DENIED: &str = "Path not readable";
pub const MULTIPLAN_REPOSITORY_OPEN_ACTION: &str = "Open repository";
pub const MULTIPLAN_REPOSITORY_CLONE_ACTION: &str = "Clone repository";
pub const MULTIPLAN_OUTCOME_PLANNED: &str = "Planned";
pub const MULTIPLAN_OUTCOME_RUNNING: &str = "Running";
pub const MULTIPLAN_OUTCOME_PASSED: &str = "Passed";
pub const MULTIPLAN_OUTCOME_FAILED: &str = "Failed";
pub const MULTIPLAN_PANEL_ANSWERED: &str = "Answered questions";
pub const MULTIPLAN_PANEL_SUGGESTIONS: &str = "Suggestions";
pub const MULTIPLAN_DEPENDS_ON: &str = "Depends on";
pub const MULTIPLAN_UNBLOCKS: &str = "Unblocks";
pub const MULTIPLAN_RUNNING: &str = "Building in a sandbox. Progress is in Background jobs.";
pub const MULTIPLAN_NOTE_PLACEHOLDER: &str = "Optional note for the answer";
pub const MULTIPLAN_ANSWER_ACTION: &str = "Answer";
pub const MULTIPLAN_REOPEN_ACTION: &str = "Reopen";
pub const MULTIPLAN_ACCEPT_ACTION: &str = "Accept";
pub const MULTIPLAN_DISMISS_ACTION: &str = "Dismiss";
pub const MULTIPLAN_QUESTION_OPEN: &str = "Open";
pub const MULTIPLAN_QUESTION_SUGGESTED: &str = "Suggested";
pub const MULTIPLAN_QUESTION_ANSWERED: &str = "Answered";
pub const MULTIPLAN_QUESTION_MISSING: &str = "Multiplan question unavailable";
pub const MULTIPLAN_NEEDS_OPTION: &str = "Choose an option first";
pub const MULTIPLAN_ASK_ACTION: &str = "Ask a question";
pub const MULTIPLAN_ASK_SUBMIT_ACTION: &str = "Ask";
pub const MULTIPLAN_ASK_PROMPT_PLACEHOLDER: &str = "Question";
pub const MULTIPLAN_ASK_OPTIONS_PLACEHOLDER: &str = "Options, one per line";
pub const JOB_ASKING_MULTIPLAN: &str = "Asking multiplan question";
pub const MULTIPLAN_ASK_FAILED: &str = "Could not ask the question";
pub const JOB_ANSWERING_MULTIPLAN: &str = "Answering multiplan question";
pub const JOB_REOPENING_MULTIPLAN: &str = "Reopening multiplan question";
pub const JOB_RESOLVING_MULTIPLAN: &str = "Resolving multiplan suggestion";
pub const MULTIPLAN_ANSWER_FAILED: &str = "Could not answer the question";
pub const MULTIPLAN_REOPEN_FAILED: &str = "Could not reopen the question";
pub const MULTIPLAN_SUGGESTION_FAILED: &str = "Could not resolve the suggestion";

pub fn multiplan_recommended_option(label: &str) -> String {
    format!("{label} (recommended)")
}

pub const MULTIPLAN_NEARBY_EMPTY: &str = "No other open pull requests";
pub const MULTIPLAN_WINDOW_START_PLACEHOLDER: &str = "Start HH:MM";
pub const MULTIPLAN_WINDOW_END_PLACEHOLDER: &str = "End HH:MM";
pub const MULTIPLAN_WINDOW_ZONE_PLACEHOLDER: &str = "Time zone";
pub const MULTIPLAN_WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
pub const MULTIPLAN_WINDOW_ENABLED: &str = "Enabled";
pub const MULTIPLAN_STACK_ACTION: &str = "Create from stack";
pub const MULTIPLAN_NEW_PROGRAMME: &str = "New programme";
pub const MULTIPLAN_META_SEPARATOR: &str = " · ";
pub const MULTIPLAN_SIZE_S: &str = "Size S";
pub const MULTIPLAN_SIZE_M: &str = "Size M";
pub const MULTIPLAN_SIZE_L: &str = "Size L";
pub const MULTIPLAN_STACK_NO_REPOSITORIES: &str = "No recent repositories";
pub const MULTIPLAN_STACKS_UNAVAILABLE: &str = "Repository is unavailable";
pub const MULTIPLAN_STACK_NO_STACKS: &str = "No stacks in this repository";
pub const JOB_LOADING_MULTIPLAN_STACKS: &str = "Loading stacks";
pub const JOB_CREATING_MULTIPLAN_FROM_STACK: &str = "Creating multiplan from stack";
pub const MULTIPLAN_STACKS_FAILED: &str = "Could not load the stacks";
pub const MULTIPLAN_STACK_CREATE_FAILED: &str = "Could not create the multiplan from the stack";
pub const MULTIPLAN_WINDOW_ACTION: &str = "Change window";
pub const JOB_CHANGING_MULTIPLAN_WINDOW: &str = "Changing build window";
pub const MULTIPLAN_WINDOW_FAILED: &str = "Could not change the build window";
pub const MULTIPLAN_ADD_SELECTED_ACTION: &str = "Add selected";
pub const MULTIPLAN_NEEDS_SELECTION: &str = "Select at least one pull request";
pub const MULTIPLAN_NAME_PLACEHOLDER: &str = "Multiplan name";
pub const MULTIPLAN_SET_WINDOW: &str = "Set build window";
pub const MULTIPLAN_GOAL_PLACEHOLDER: &str = "Programme goal";
pub const MULTIPLAN_GOAL_ACTION: &str = "Save goal";
pub const JOB_CHANGING_MULTIPLAN_GOAL: &str = "Changing goal";
pub const MULTIPLAN_GOAL_FAILED: &str = "Could not change the goal";
pub const JOB_LOADING_MULTIPLAN_NEARBY: &str = "Loading nearby pull requests";
pub const JOB_ADDING_MULTIPLAN_PR: &str = "Adding pull requests to multiplan";
pub const JOB_CREATING_MULTIPLAN: &str = "Creating multiplan";
pub const MULTIPLAN_NEARBY_FAILED: &str = "Could not load nearby pull requests";
pub const MULTIPLAN_ADD_FAILED: &str = "Could not add the selected pull requests";
pub const MULTIPLAN_CREATE_FAILED: &str = "Could not create the multiplan";

pub fn multiplan_window(start: &str, end: Option<&str>, days: &[i32], enabled: bool) -> String {
    let span = end.map_or_else(|| start.to_owned(), |finish| format!("{start}–{finish}"));
    let picked: Vec<(i32, &str)> =
        (0_i32..).zip(MULTIPLAN_WEEKDAYS).filter(|(day, _)| days.contains(day)).collect();
    let run = picked.len() > 2
        && picked.windows(2).all(|pair| matches!(pair, [(a, _), (b, _)] if *b == a + 1));
    let names = match (picked.first(), picked.last()) {
        (Some((_, first)), Some((_, last))) if run => format!("{first}–{last}"),
        _ => picked.iter().map(|(_, name)| *name).collect::<Vec<_>>().join(", "),
    };
    let state = if enabled { "" } else { " · off" };
    format!("Builds {span} · {names}{state}")
}

pub const MULTIPLAN_SECTION_OVERVIEW: &str = "Overview";
pub const MULTIPLAN_SECTION_DEPENDENCIES: &str = "Dependencies";
pub const MULTIPLAN_GRAPH_EMPTY: &str = "No dependencies yet";
pub const MULTIPLAN_LEGEND_MUST: &str = "Must merge first";
pub const MULTIPLAN_LEGEND_RELATED: &str = "Related";

pub fn multiplan_critical_path(keys: &str, minutes: i64) -> String {
    format!("Critical path {keys} · {minutes} min")
}

pub fn multiplan_cycle(edges: &str) -> String {
    format!("Blocking cycle {edges}")
}

pub fn multiplan_column_title(step: usize, count: usize) -> String {
    format!("Build step {step} · {}", plural(count, "item", "items")).to_uppercase()
}
