use super::plural;

pub const MULTIPLAN_TAB: &str = "Multiplan";
pub const MULTIPLAN_RETRY_ACTION: &str = "Retry";
pub const MULTIPLAN_GOAL_ADD: &str = "Add a goal";
pub const MULTIPLAN_ADD_PRS_ACTION: &str = "Add pull requests";
pub const JOB_LOADING_MULTIPLANS: &str = "Loading multiplans";
pub const JOB_LOADING_PROGRAMMES: &str = "Loading programme summaries";
pub const JOB_LOADING_MULTIPLAN: &str = "Loading multiplan";
pub const JOB_LOADING_MULTIPLAN_HISTORY: &str = "Loading multiplan history";
pub const MULTIPLAN_HISTORY_FAILED: &str = "Could not load the multiplan history";
pub const JOB_SYNCING_PROGRAMME: &str = "Syncing programme with collaborators";
pub const MULTIPLAN_SYNC_FAILED: &str = "Could not sync the programme with collaborators";
pub const MULTIPLAN_SYNC_SKIPPED: &str = "Some collaborator changes were skipped while syncing";
pub const MULTIPLAN_POINTER_TITLE: &str = "Show your pointer to other members?";
pub const MULTIPLAN_POINTER_DETAIL: &str = "Members of this programme's space would see where you point, what you select and when you type, and you would see theirs. Your devices then connect directly, so members can see each other's IP address. Nothing is sent or received until you answer. You can change the answer in the settings.";
pub const MULTIPLAN_POINTER_SHOW: &str = "Show my pointer";
pub const MULTIPLAN_POINTER_HIDE: &str = "Do not show it";
pub const MULTIPLAN_PRESENCE_FAILED: &str = "Could not reach programme collaborators";
pub const MULTIPLAN_LIST_FAILED: &str = "Could not load multiplans";
pub const MULTIPLAN_SHARED_CUT: &str =
    "A member shares more plans than can be shown; the rest is left out";
pub const MULTIPLAN_SHARED_FAILED: &str = "Could not load the multiplans of your spaces";
pub const MULTIPLAN_LOAD_FAILED: &str = "Could not load the multiplan";
pub const MULTIPLAN_CYCLE_FOUND: &str = "Multiplan has a blocking cycle";
pub const MULTIPLAN_MISSING_PR: &str = "Multiplan PR unavailable";
pub const MULTIPLAN_MISSING_EDGE: &str = "Multiplan dependency unavailable";
pub const MULTIPLAN_NO_PR_SELECTED: &str = "No multiplan PR is selected";
pub const MULTIPLAN_REPOSITORY_ACTION_FAILED: &str = "Could not open the PR repository";
pub const MULTIPLAN_EMPTY: &str = "No multiplans";
pub const MULTIPLAN_NEARBY_SEARCH_PLACEHOLDER: &str =
    "Search pull requests by key, title, or repository";
pub const MULTIPLAN_QUEUE_EMPTY: &str = "The work queue has no pull requests.";
pub const MULTIPLAN_MISSING_GROUP: &str = "Multiplan group unavailable";
pub const MULTIPLAN_NO_MATCH: &str = "No work queue PRs match this search.";
pub const MULTIPLAN_EMPTY_DETAIL: &str =
    "A multiplan groups open PRs, orders them by dependency and builds them overnight.";

pub const MULTIPLAN_PROGRAMME_EMPTY: &str = "No pull requests in this programme yet";
pub const MULTIPLAN_PROGRAMME_EMPTY_DETAIL: &str = "Add pull requests or start from a stack. GitVane orders them by dependency and builds them inside your build window.";

pub const MULTIPLAN_CYCLE: &str = "Blocking cycle";
pub const MULTIPLAN_STEP_DONE: &str = "Done";
pub const MULTIPLAN_GUIDE: [(&str, &str); 4] = [
    ("Add pull requests", "From any connected repository."),
    ("Check the order", "Dependencies show which pull request must merge first."),
    ("Approve each plan", "Builds start only after you approve."),
    ("Set a build window", "Builds run inside it, outside working hours."),
];

pub const MULTIPLAN_STATUS_WAITS_YOU: &str = "Needs your answer";
pub const MULTIPLAN_STATUS_NEEDS_FIX: &str = "Needs fix";
pub const MULTIPLAN_STATUS_READY_MERGE: &str = "Ready to merge";
pub const MULTIPLAN_STATUS_BUILDING: &str = "Building";
pub const MULTIPLAN_STATUS_BLOCKED: &str = "Blocked";
pub const MULTIPLAN_STATUS_NEEDS_APPROVAL: &str = "Needs approval";
pub const MULTIPLAN_FAILURE_CONFLICTS: &str = "Conflicts";
pub const MULTIPLAN_FAILURE_CHANGES_REQUESTED: &str = "Changes requested";
pub const MULTIPLAN_FAILURE_CHECKS: &str = "Checks failed";
pub const MULTIPLAN_STATUS_MERGED: &str = "Merged";
pub const MULTIPLAN_STATUS_CLOSED: &str = "Closed";

pub const MULTIPLAN_CI_GREEN: &str = "CI green";
pub const MULTIPLAN_CI_RED: &str = "CI red";
pub const MULTIPLAN_CI_RUNNING: &str = "CI running";
pub const MULTIPLAN_CI_FLAKY: &str = "CI flaky";

pub const JOB_MARKING_MULTIPLAN_READ: &str = "Marking multiplan PR read";
pub const MULTIPLAN_READ_FAILED: &str = "Could not mark the PR read";
pub const MULTIPLAN_READ_UNREAD: &str = "Unread";
pub const MULTIPLAN_READ_READ: &str = "Read";
pub const MULTIPLAN_READ_CHANGED: &str = "Changed";

pub fn multiplan_revision_position(revision: i64, position: usize, total: usize) -> String {
    format!("Revision {revision} · {position} of {total}")
}

pub fn multiplan_totals(prs: usize, repositories: usize, approved: usize) -> String {
    format!(
        "{} · {} · {approved} approved",
        plural(prs, "PR", "PRs"),
        plural(repositories, "repository", "repositories")
    )
}

pub fn multiplan_open_questions(count: usize) -> String {
    plural(count, "open question", "open questions")
}

pub fn multiplan_estimate(minutes: i64) -> String {
    format!("{minutes} min")
}

pub fn multiplan_card_key(key: &str, rank: Option<usize>, changed: bool) -> String {
    let rank = rank.map(|rank| format!("next {rank}"));
    let changed = changed.then(|| MULTIPLAN_CARD_CHANGED.to_owned());
    [Some(key.to_owned()), rank, changed]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(MULTIPLAN_META_SEPARATOR)
}

pub fn multiplan_waits_on(keys: &[&str], hidden: usize) -> String {
    let named = format!("{MULTIPLAN_FOCUS_WAITS_ON} {}", keys.join(", "));
    if hidden > 0 { format!("{named} {}", multiplan_more(hidden)) } else { named }
}

pub fn multiplan_more(hidden: usize) -> String {
    format!("+{hidden}")
}

const MULTIPLAN_CARD_CHANGED: &str = "changed";
pub const MULTIPLAN_FOCUS_TITLE: &str = "In focus";
pub const MULTIPLAN_FOCUS_WAITS_ON: &str = "Waits on";
pub const MULTIPLAN_FOCUS_OPEN: &str = "Open review";
pub const MULTIPLAN_FOCUS_DETAILS: &str = "Show plan";
pub const MULTIPLAN_FOCUS_CLEAR: &str = "Clear focus";
pub const MULTIPLAN_FOCUS_HINT: &str =
    "Arrow keys follow dependencies. Enter opens, Delete removes, Esc clears.";
pub const MULTIPLAN_FAILED_DETAIL: &str = "The message centre has the details.";

pub const MULTIPLAN_WANTS_MERGE: &str = "Wants to merge";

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
pub const MULTIPLAN_TARGET_FAILED: &str = "The target branch could not be resolved";
pub const MULTIPLAN_STEPS: &str = "Implementation steps";
pub const MULTIPLAN_VERIFICATION: &str = "Verify checks";
pub const MULTIPLAN_APPROVAL_PENDING: &str = "Pending approval";
pub const MULTIPLAN_APPROVAL_CHANGED: &str = "Changed — review and approve again";
pub const MULTIPLAN_APPROVAL_APPROVED: &str = "Approved";
pub const MULTIPLAN_APPROVE_BUSY: &str = "Another approval action is in progress";
pub const MULTIPLAN_APPROVE_NEEDS_PR: &str = "Select a PR to approve";
pub const MULTIPLAN_APPROVE_MERGED: &str = "This PR is already merged";
pub const MULTIPLAN_APPROVE_CLOSED: &str = "This PR is closed";
pub const MULTIPLAN_APPROVE_ALREADY: &str = "This PR is already approved";
pub const MULTIPLAN_APPROVE_UNAVAILABLE: &str = "The repository is unavailable";
pub const MULTIPLAN_APPROVE_NEEDS_CONFIRMATION: &str = "Tick the confirmation to approve";
pub const JOB_APPROVING_MULTIPLAN: &str = "Approving multiplan PR";
pub const JOB_STARTING_MULTIPLAN_BUILD: &str = "Starting multiplan build";
pub const JOB_OPENING_MULTIPLAN_PR: &str = "Opening multiplan pull request";
pub const JOB_OPENING_MULTIPLAN_REVIEW: &str = "Opening pull request review";
pub const JOB_DELETING_MULTIPLAN: &str = "Deleting programme";
pub const MULTIPLAN_DELETE_FAILED: &str = "Could not delete the programme";
pub const MULTIPLAN_DELETE_ACTION: &str = "Delete programme";
pub const MULTIPLAN_DELETE_TITLE: &str = "Delete programme";
pub const MULTIPLAN_DELETE_WARNING: &str =
    "The programme and its revisions are deleted. The pull requests are not touched.";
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

const PROGRAMME_AUTHOR_HEX_CHARS: usize = 8;

pub fn programme_author(label: Option<&str>, device_id: &str) -> String {
    match label {
        Some(label) => label.to_owned(),
        None => device_id.chars().take(PROGRAMME_AUTHOR_HEX_CHARS).collect(),
    }
}

pub fn multiplan_typing(names: &[String]) -> String {
    let verb = if names.len() == 1 { "is" } else { "are" };
    format!("{} {verb} typing", names.join(", "))
}

pub fn programme_shared_title(title: &str, authors: &[String]) -> String {
    multiplan_dotted(title, &authors.join(", "))
}

pub fn programme_reported_by(authors: &[String], goal: Option<&str>) -> String {
    let reported = format!("Reported by {}", authors.join(", "));
    match goal {
        Some(goal) => multiplan_dotted(&reported, goal),
        None => reported,
    }
}

pub fn programme_plan_report(author: &str, facts: Option<(&str, &str)>) -> String {
    match facts {
        Some((reporter, ago)) if reporter == author => format!("reported by {author} {ago}"),
        Some((reporter, ago)) => multiplan_dotted(author, &format!("reported by {reporter} {ago}")),
        None => author.to_owned(),
    }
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

pub fn multiplan_missing_group(id: &str) -> String {
    format!("{MULTIPLAN_MISSING_GROUP}: {id}")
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
pub const MULTIPLAN_AGENT_QUESTIONS_TOGGLE: &str = "Let agents ask questions";
pub const MULTIPLAN_AGENT_QUESTIONS_HINT: &str =
    "Agents may suggest questions here for you to accept or dismiss.";
pub const JOB_TOGGLING_MULTIPLAN_AGENT_QUESTIONS: &str = "Updating agent questions setting";
pub const MULTIPLAN_AGENT_QUESTIONS_FAILED: &str = "Could not update the agent questions setting";

pub fn multiplan_recommended_option(label: &str) -> String {
    format!("{label} (recommended)")
}

pub const MULTIPLAN_NEARBY_EMPTY: &str = "No other open pull requests";
pub const MULTIPLAN_WINDOW_START_PLACEHOLDER: &str = "Start HH:MM";
pub const MULTIPLAN_WINDOW_END_PLACEHOLDER: &str = "End HH:MM";
pub const MULTIPLAN_WINDOW_ZONE_PLACEHOLDER: &str = "Time zone";
pub const MULTIPLAN_WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
pub const MULTIPLAN_WINDOW_ENABLED: &str = "Enabled";
pub const MULTIPLAN_WINDOW_KEEP_OPEN: &str =
    "Keep GitVane open: approved builds start only while it runs";
pub const JOB_RUNNING_DUE_BUILDS: &str = "Running scheduled programme builds";
pub const MULTIPLAN_DUE_BUILDS_FAILED: &str = "Could not start a scheduled build";
pub const MULTIPLAN_STACK_ACTION: &str = "Create from stack";
pub const MULTIPLAN_NEW_PROGRAMME: &str = "New programme";
pub const MULTIPLAN_META_SEPARATOR: &str = " · ";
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
pub const OFFLINE_TAKE_ACTION: &str = "Take offline";
pub const OFFLINE_RELEASE_ACTION: &str = "Release offline copies";
pub const REVIEW_QUEUE_EMPTY: &str = "The review queue has no pull requests";
pub const MULTIPLAN_NO_PROVIDER_PRS: &str = "This multiplan has no provider pull requests";
pub const JOB_TAKING_OFFLINE: &str = "Taking pull requests offline";
pub const JOB_RELEASING_OFFLINE: &str = "Releasing offline copies";
pub const TAKE_OFFLINE_FAILED: &str = "Could not take pull requests offline";
pub const OFFLINE_PULL_REQUEST_FAILED: &str = "Could not take a pull request offline";
pub const OFFLINE_BUDGET_ENFORCEMENT_FAILED: &str = "Could not enforce the offline snapshot budget";
pub const OFFLINE_THREAD_MIRROR_FAILED: &str = "Could not mirror pull request threads";
pub const OFFLINE_SYNC_FELL_BACK: &str = "Pull request sync fell back to the direct provider";
pub const RELEASE_OFFLINE_FAILED: &str = "Could not release offline copies";
pub const MULTIPLAN_CREATE_FAILED: &str = "Could not create the multiplan";

pub const JOB_EDITING_MULTIPLAN: &str = "Changing the programme";
pub const MULTIPLAN_EDIT_FAILED: &str = "Could not change the programme";
pub const MULTIPLAN_EDIT_CONFLICT: &str = "Somebody changed the programme while you were editing. Your change is not saved; check it and save again";
pub const MULTIPLAN_BUILDING: &str =
    "This pull request is being built. Stop the build or wait until it has ended to change it";
pub const JOB_PLANNING_MULTIPLAN_PR: &str = "Planning a pull request";
pub const MULTIPLAN_PLAN_FAILED: &str = "Could not plan the pull request";
pub const JOB_UNDOING_MULTIPLAN: &str = "Undoing the last programme change";
pub const MULTIPLAN_UNDO_FAILED: &str = "Could not undo the last programme change";
pub const MULTIPLAN_UNDO_ACTION: &str = "Undo last change";
pub const MULTIPLAN_REMOVED: &str = "Pull request removed from the programme";
pub const MULTIPLAN_MISSING_STEP: &str = "Multiplan step unavailable";
pub const MULTIPLAN_ESTIMATE_INVALID: &str = "Enter the estimate as whole minutes";
pub const MULTIPLAN_TEXT_NEEDED: &str = "Enter a name first";
pub const MULTIPLAN_RENAME_PROGRAMME: &str = "Rename programme";
pub const MULTIPLAN_TITLE_PLACEHOLDER: &str = "Title";
pub const MULTIPLAN_RENAME_PR: &str = "Rename";
pub const MULTIPLAN_REMOVE_PR: &str = "Remove";
pub const MULTIPLAN_LINK_PR: &str = "Link pull request";
pub const MULTIPLAN_LINK_EMPTY: &str = "No open pull request in this repository";
pub const MULTIPLAN_ORDER_ADD: &str = "Wait for another";
pub const MULTIPLAN_ORDER_EMPTY: &str = "No other pull request can come first";
pub const MULTIPLAN_ORDER_REMOVE: &str = "Do not wait for this one";
pub const MULTIPLAN_GROUP: &str = "Group";
pub const MULTIPLAN_GROUP_NONE: &str = "No group";
pub const MULTIPLAN_GROUP_NEW: &str = "New group";
pub const MULTIPLAN_GROUP_LEAVE: &str = "Take out of group";
pub const MULTIPLAN_GROUP_RENAME: &str = "Rename group";
pub const MULTIPLAN_GROUP_REMOVE: &str = "Remove group";
pub const MULTIPLAN_GROUP_PLACEHOLDER: &str = "Group name";
pub const MULTIPLAN_SIZE: &str = "Size";
pub const MULTIPLAN_SIZE_S: &str = "S";
pub const MULTIPLAN_SIZE_M: &str = "M";
pub const MULTIPLAN_SIZE_L: &str = "L";
pub const MULTIPLAN_ESTIMATE_ADD: &str = "Add estimate";
pub const MULTIPLAN_ESTIMATE_PLACEHOLDER: &str = "Minutes";
pub const MULTIPLAN_STEP_ADD: &str = "Add step";
pub const MULTIPLAN_STEP_PLACEHOLDER: &str = "Step";
pub const MULTIPLAN_STEP_RENAME: &str = "Rename step";
pub const MULTIPLAN_STEP_UP: &str = "Move step up";
pub const MULTIPLAN_STEP_DOWN: &str = "Move step down";
pub const MULTIPLAN_STEP_REMOVE: &str = "Remove step";
pub const MULTIPLAN_NEW_PR: &str = "Plan a pull request";
pub const MULTIPLAN_NEW_PR_DETAIL: &str =
    "For work that has no pull request yet. Link the real one later.";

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

pub const MULTIPLAN_GRAPH_EMPTY: &str = "No pull requests match this lens";
pub const MULTIPLAN_LEGEND_MUST: &str = "Must merge first";
pub const MULTIPLAN_LEGEND_RELATED: &str = "Related";

pub const MULTIPLAN_EDGE_STACK: &str = "Stacked";
pub const MULTIPLAN_EDGE_PRODUCTION: &str = "Production dependency";
pub const MULTIPLAN_EDGE_RELATES: &str = "Related";
pub const MULTIPLAN_EDGE_MERGE_FIRST: &str = "Must merge first";
const MULTIPLAN_EDGE_BLOCKER_UNKNOWN: &str = "blocker unknown";

pub fn multiplan_edge_blocked(rationale: &str, blocker: &str) -> String {
    format!("{rationale}{MULTIPLAN_META_SEPARATOR}blocked by {blocker}")
}

pub fn multiplan_edge_blocker_unknown(rationale: &str) -> String {
    format!("{rationale}{MULTIPLAN_META_SEPARATOR}{MULTIPLAN_EDGE_BLOCKER_UNKNOWN}")
}

pub fn multiplan_critical_path(keys: &str, minutes: i64) -> String {
    format!("Critical path {keys} · {minutes} min")
}

pub fn multiplan_cycle(edges: &str) -> String {
    format!("{MULTIPLAN_CYCLE} {edges}")
}

pub const MULTIPLAN_LENS_ALL: &str = "All";
pub const MULTIPLAN_LENS_NEEDS_ME: &str = "Needs me";
pub const MULTIPLAN_LENS_BLOCKED: &str = "Blocked";
pub const MULTIPLAN_LENS_FAILING: &str = "Failing";
pub const MULTIPLAN_LENS_NEXT: &str = "Next";
pub const MULTIPLAN_LENS_RUNNING: &str = "Running";
pub const MULTIPLAN_LENS_CRITICAL_PATH: &str = "Critical path";
pub const MULTIPLAN_QUEUE_TITLE: &str = "Work queue";
pub const MULTIPLAN_QUEUE_SEARCH_PLACEHOLDER: &str = "Search the work queue";
pub const MULTIPLAN_QUEUE_HIDE: &str = "Hide work queue";
pub const MULTIPLAN_QUEUE_SHOW: &str = "Show work queue";
pub const MULTIPLAN_QUEUE_ANSWER: &str = "Answer a question";
pub const MULTIPLAN_QUEUE_APPROVE: &str = "Approve to build";
pub const MULTIPLAN_QUEUE_READY: &str = "Builds tonight";
pub const MULTIPLAN_QUEUE_WAITING: &str = "Waits on open PRs";
pub const MULTIPLAN_QUEUE_RUNNING: &str = "Running now";
pub const MULTIPLAN_QUEUE_APPROVE_ACTION: &str = "Approve";
pub const MULTIPLAN_QUEUE_VIEW_ACTION: &str = "View";

pub fn multiplan_queue_ready(window_start: Option<&str>) -> String {
    match window_start {
        Some(start) => format!("{MULTIPLAN_QUEUE_READY} {start}"),
        None => MULTIPLAN_QUEUE_READY.to_owned(),
    }
}

pub fn multiplan_queue_count(matching: usize, total: usize) -> String {
    format!("{matching} / {total}")
}
