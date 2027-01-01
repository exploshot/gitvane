use gitvane_core::ci_finished::CiFinished;
use gitvane_core::pull_request_deferrals::PullRequestDeferral;
use gitvane_core::repository_provider_links::LocalRepositoryIdResolution;
use shared_errors::Error;
use shared_types::check_outcome::{CheckOutcome, FORK_PIPELINE_NOT_COUNTED};
use shared_types::provider::{
    ProviderMergeMethod, ProviderMergeMode, ProviderMergeOptions, ProviderPullRequestEventKind,
    ProviderPullRequestTimeline, ProviderReviewDetail,
};
use shared_types::pull_request_inbox::{PrInboxBucket, PrInboxPage, SavedPrInboxFilterPage};
use shared_types::pull_request_ipc::{NormalizedPullRequest, PrPageResponse, PrReviewDecision};
use shared_types::saved_pr_view_ipc::{SavedPrViewPage, SavedPrViewResults};
use shared_types::{
    ForwardRepositoryLinkOutcome, ForwardRepositoryLinkResolution, PullRequestReviewerDisplayKind,
    ResolveRemoteBranchReviewResolution, ReverseRepositoryLinkResolution, StaleRemoteUrl,
};
use texts::Text;
use texts::errors::shown;

use crate::copy;
use crate::views::{provider_comment_lines, render_table, sanitize};

pub use crate::copy::PR_PIPELINE_IN_FORK as PIPELINE_IN_FORK;

const SHOW_FIELDS: [Text; 13] = [
    copy::COMMON_ID_3,
    copy::COMMON_REPOSITORY,
    copy::PR_FIELD_REMOTE_ID,
    copy::PR_FIELD_NUMBER,
    copy::COMMON_TITLE,
    copy::COMMON_STATE,
    copy::COMMON_AUTHOR,
    copy::PR_FIELD_BASE_OID,
    copy::PR_FIELD_HEAD_OID,
    copy::PR_FIELD_REVIEW_DECISION,
    copy::COMMON_LABELS,
    copy::PR_FIELD_FETCHED_AT,
    copy::PR_FIELD_UPDATED_AT,
];
const DISPLAY_FIELDS: [Text; 17] = [
    copy::COMMON_DRAFT,
    copy::COMMON_HEAD_BRANCH,
    copy::COMMON_BASE_BRANCH,
    copy::PR_FIELD_CI_ROLLUP,
    copy::PR_FIELD_CI_SUCCESS,
    copy::PR_FIELD_CI_FAILURE,
    copy::PR_FIELD_CI_CANCELLED,
    copy::PR_FIELD_CI_PENDING,
    copy::COMMON_REVIEWERS,
    copy::COMMON_COMMENTS,
    copy::COMMON_ADDITIONS,
    copy::COMMON_DELETIONS,
    copy::COMMON_CHANGED_FILES,
    copy::PR_FIELD_LABEL_COLORS,
    copy::COMMON_DESCRIPTION,
    copy::COMMON_ASSIGNEES,
    copy::COMMON_STACK,
];
const MERGE_STATE_LABEL: &str = "state";
const MERGE_METHODS_LABEL: &str = "methods";
const MERGE_ADMIN_DIRECT_LABEL: &str = "admin-direct";
const MERGE_FAST_FORWARD_LABEL: &str = "fast-forward";
const MERGE_READ_ONLY_LABEL: &str = "read-only";
const MERGE_METHOD_SEPARATOR: &str = ",";
const REVIEW_FILES_LABEL: &str = "files";
const REVIEW_COMMENTS_LABEL: &str = "comments";
const REVIEW_CHECKS_LABEL: &str = "checks";
const REVIEW_STATUSES_LABEL: &str = "statuses";
const REVIEW_MORE_LABEL: &str = "more";
const REVIEW_WARNING_LABEL: &str = "warning";
const TIMELINE_COMMITS_LABEL: &str = "commits";
const TIMELINE_CI_LABEL: &str = "ci-finished";
const TIMELINE_CI_ERROR_LABEL: &str = "ci-finished-error";
const TIMELINE_CI_FAILED: &str = "failed";
const TIMELINE_CI_CANCELLED: &str = "cancelled";
const TIMELINE_CI_PASSED: &str = "passed";
const TIMELINE_CI_NEUTRAL: &str = "neutral";
const TIMELINE_CI_RUNNING: &str = "running";
const TIMELINE_CI_UNKNOWN: &str = "unknown";
const REVIEW_TAB_PATH_LABEL: &str = "Repository";
const REVIEW_TAB_ID_LABEL: &str = "Local id";
const REVIEW_TAB_RECOVERIES_LABEL: &str = "Grant recoveries";

pub fn review_tab(result: &shared_types::ReviewTabRepositoryResolution) -> String {
    format!(
        "{REVIEW_TAB_PATH_LABEL}\t{}\n{REVIEW_TAB_ID_LABEL}\t{}\n{REVIEW_TAB_RECOVERIES_LABEL}\t{}\n",
        sanitize(&result.repo_path),
        sanitize(&result.local_repository_id),
        result.grant_recovery_count,
    )
}

pub fn provider_review(detail: &ProviderReviewDetail) -> Result<String, Error> {
    let mut lines = vec![
        format!("#{}\t{}", detail.request.number, sanitize(&detail.request.title)),
        format!("{REVIEW_FILES_LABEL}\t{}", detail.files.items.len()),
        format!("{REVIEW_CHECKS_LABEL}\t{}", detail.checks.items.len()),
        format!("{REVIEW_STATUSES_LABEL}\t{}", detail.statuses.items.len()),
    ];
    lines.extend(provider_comment_lines(&detail.comments.items)?);
    for (label, has_more) in [
        (REVIEW_FILES_LABEL, detail.files.next_cursor.is_some()),
        (REVIEW_COMMENTS_LABEL, detail.comments.next_cursor.is_some()),
        (REVIEW_CHECKS_LABEL, detail.checks.next_cursor.is_some()),
        (REVIEW_STATUSES_LABEL, detail.statuses.next_cursor.is_some()),
    ] {
        if has_more {
            lines.push(format!("{REVIEW_MORE_LABEL}\t{label}"));
        }
    }
    if detail.checks.only_in_fork() {
        lines.push(format!("{REVIEW_WARNING_LABEL}\t{PIPELINE_IN_FORK}"));
    }
    for diagnostic in &detail.diagnostics {
        lines.push(format!("{REVIEW_WARNING_LABEL}\t{}", sanitize(shown(&diagnostic.message))));
    }
    Ok(format!("{}\n", lines.join("\n")))
}

pub fn merge_state(mode: ProviderMergeMode) -> &'static str {
    match mode {
        ProviderMergeMode::Direct => "direct",
        ProviderMergeMode::EnableAuto => "auto-merge-available",
        ProviderMergeMode::EnableAutoQueue => "auto-merge-queue-available",
        ProviderMergeMode::DisableAuto => "auto-merge-enabled",
        ProviderMergeMode::Enqueue => "merge-queue-available",
        ProviderMergeMode::Dequeue => "merge-queue-queued",
        ProviderMergeMode::Blocked => "blocked",
    }
}

pub fn merge_method(method: ProviderMergeMethod) -> &'static str {
    match method {
        ProviderMergeMethod::Merge => "merge",
        ProviderMergeMethod::Squash => "squash",
        ProviderMergeMethod::Rebase => "rebase",
    }
}

pub fn merge_options(options: &ProviderMergeOptions) -> String {
    let methods = if options.methods.is_empty() {
        copy::COMMON_NONE_KEINE.to_owned()
    } else {
        options
            .methods
            .iter()
            .copied()
            .map(merge_method)
            .collect::<Vec<_>>()
            .join(MERGE_METHOD_SEPARATOR)
    };
    format!(
        "{MERGE_STATE_LABEL}\t{}\n{MERGE_METHODS_LABEL}\t{methods}\n{MERGE_ADMIN_DIRECT_LABEL}\t{}\n\
         {MERGE_FAST_FORWARD_LABEL}\t{}\n{MERGE_READ_ONLY_LABEL}\t{}\n",
        merge_state(options.mode),
        options.admin_direct,
        options.fast_forward,
        options.read_only
    )
}

pub fn provider_timeline(
    timeline: &ProviderPullRequestTimeline,
    ci_finished: Option<&CiFinished>,
    ci_error: Option<&str>,
) -> String {
    let mut lines = Vec::new();
    if let Some(count) = timeline.commit_count {
        lines.push(format!("{TIMELINE_COMMITS_LABEL}\t{count}"));
    }
    for event in &timeline.events {
        let kind = match event.kind {
            ProviderPullRequestEventKind::Opened => "opened",
            ProviderPullRequestEventKind::CommitsPushed => "commits-pushed",
            ProviderPullRequestEventKind::ReviewRequested => "review-requested",
            ProviderPullRequestEventKind::Reviewed => "reviewed",
            ProviderPullRequestEventKind::Labeled => "labeled",
        };
        lines.push(format!("{}\t{kind}\t{}", sanitize(&event.at), sanitize(&event.actor.login)));
    }
    if let Some(finished) = ci_finished {
        let outcome = match finished.outcome {
            CheckOutcome::Failed => TIMELINE_CI_FAILED,
            CheckOutcome::Cancelled => TIMELINE_CI_CANCELLED,
            CheckOutcome::Passed => TIMELINE_CI_PASSED,
            CheckOutcome::Neutral => TIMELINE_CI_NEUTRAL,
            CheckOutcome::Running | CheckOutcome::Pending => TIMELINE_CI_RUNNING,
            CheckOutcome::Unknown => TIMELINE_CI_UNKNOWN,
        };
        lines.push(format!("{TIMELINE_CI_LABEL}\t{}\t{outcome}", sanitize(&finished.at)));
    }
    if let Some(error) = ci_error {
        lines.push(format!("{TIMELINE_CI_ERROR_LABEL}\t{}", sanitize(error)));
    }
    format!("{}\n", lines.join("\n"))
}

pub fn inbox(page: &PrInboxPage) -> String {
    let total = match page.bucket {
        PrInboxBucket::Authored => page.authored_count,
        PrInboxBucket::ReviewRequested => page.review_requested_count,
    };
    let title = copy::pr_inbox_title(page.items.len(), total);
    let rows = page
        .items
        .iter()
        .map(|row| {
            [
                row.pull_request.number.to_string(),
                sanitize(&row.pull_request.title),
                sanitize(&row.repository_full_path),
                sanitize(&row.connection_id),
                state(&row.pull_request.state),
            ]
        })
        .collect();
    render_table(
        &title,
        [
            copy::PR_HEADER_NUMBER.as_str(),
            copy::STACK_HEADER_TITLE.as_str(),
            copy::PR_HEADER_REPOSITORY.as_str(),
            copy::PR_HEADER_ACCOUNT.as_str(),
            copy::COMMON_STATE_HEADER.as_str(),
        ],
        rows,
    )
}

pub fn inbox_filters(page: &SavedPrInboxFilterPage) -> String {
    let rows = page
        .filters
        .iter()
        .map(|filter| [filter.sort_order.to_string(), sanitize(&filter.name), sanitize(&filter.id)])
        .collect();
    render_table(
        &copy::PR_FILTER_TITLE,
        [
            copy::STACK_HEADER_ORDER.as_str(),
            copy::COMMON_NAME_HEADER.as_str(),
            copy::COMMON_ID_2.as_str(),
        ],
        rows,
    )
}

pub fn saved_views(page: &SavedPrViewPage) -> String {
    let rows = page
        .views
        .iter()
        .map(|view| {
            [
                view.sort_order.to_string(),
                sanitize(&view.name),
                sanitize(&view.id),
                texts::words(&view.origin),
            ]
        })
        .collect();
    render_table(
        &copy::PR_VIEWS_TITLE,
        [
            copy::STACK_HEADER_ORDER.as_str(),
            copy::COMMON_NAME_HEADER.as_str(),
            copy::COMMON_ID_2.as_str(),
            copy::PR_HEADER_ORIGIN.as_str(),
        ],
        rows,
    )
}

pub fn saved_view_matches(matches: &SavedPrViewResults) -> String {
    let rows = matches
        .rows
        .iter()
        .map(|row| {
            [
                row.pull_request.number.to_string(),
                sanitize(&row.pull_request.title),
                sanitize(&row.repository_full_path),
            ]
        })
        .collect();
    render_table(
        &copy::PR_MATCHES_TITLE,
        [
            copy::PR_HEADER_NUMBER.as_str(),
            copy::STACK_HEADER_TITLE.as_str(),
            copy::PR_HEADER_REPOSITORY.as_str(),
        ],
        rows,
    )
}

pub fn link(outcome: &ForwardRepositoryLinkOutcome) -> String {
    let verdict = match &outcome.resolution {
        ForwardRepositoryLinkResolution::Unavailable => {
            copy::COMMON_REPOSITORY_UNAVAILABLE_LINE.to_owned()
        }
        ForwardRepositoryLinkResolution::Superseded { replacement_remote_id, .. } => {
            match replacement_remote_id {
                Some(remote_id) => copy::pr_superseded_by(sanitize(remote_id)),
                None => copy::PR_SUPERSEDED.to_owned(),
            }
        }
        ForwardRepositoryLinkResolution::NoRemote => copy::PR_NO_REMOTES.to_owned(),
        ForwardRepositoryLinkResolution::UnrecognizedRemotes => {
            copy::PR_REMOTES_UNRECOGNIZED.to_owned()
        }
        ForwardRepositoryLinkResolution::UnconnectedHost => copy::PR_HOST_UNCONNECTED.to_owned(),
        ForwardRepositoryLinkResolution::Ambiguous { candidates } => {
            copy::pr_ambiguous(candidates.len())
        }
        ForwardRepositoryLinkResolution::Resolved { repository } => {
            copy::pr_linked(sanitize(&repository.full_path))
        }
        ForwardRepositoryLinkResolution::AlreadyLinkedElsewhere { repository } => {
            copy::pr_linked_elsewhere(sanitize(&repository.full_path))
        }
        ForwardRepositoryLinkResolution::ProviderRepositoryAlreadyLinked { repository } => {
            copy::pr_provider_linked_elsewhere(sanitize(&repository.full_path))
        }
        ForwardRepositoryLinkResolution::Unverified { repository, .. } => {
            copy::pr_unverified(sanitize(&repository.full_path))
        }
    };
    format!("{verdict}\n")
}

pub fn sync_skipped(count: usize) -> String {
    format!("{}\n", copy::pr_sync_skipped(count))
}

pub fn stale_remote_url(stale: &StaleRemoteUrl) -> String {
    let hint = copy::pr_stale_remote(
        sanitize(&stale.remote_full_path),
        sanitize(&stale.current_full_path),
    );
    format!("{hint}\n")
}

pub fn reverse_link(resolution: &ReverseRepositoryLinkResolution) -> String {
    let verdict = match resolution {
        ReverseRepositoryLinkResolution::UnconnectedHost { host } => {
            copy::pr_host_unconnected_named(sanitize(host))
        }
        ReverseRepositoryLinkResolution::Ambiguous { candidates } => {
            copy::pr_ambiguous(candidates.len())
        }
        ReverseRepositoryLinkResolution::Resolved { local_repository_id } => {
            copy::pr_local_repository(sanitize(local_repository_id))
        }
        ReverseRepositoryLinkResolution::NotLocal => copy::PR_NO_LOCAL_REPOSITORY.to_owned(),
    };
    format!("{verdict}\n")
}

pub fn local_repository(resolution: &LocalRepositoryIdResolution) -> String {
    let verdict = match resolution {
        LocalRepositoryIdResolution::Resolved { repo_path } => {
            copy::pr_local_repository(sanitize(repo_path))
        }
        LocalRepositoryIdResolution::Unavailable { reason } => {
            copy::pr_repository_unavailable_reason(sanitize(reason))
        }
        LocalRepositoryIdResolution::NotAdmitted => copy::pr_repository_unavailable_reason(
            gitvane_core::repository_provider_links::LOCAL_REPOSITORY_NOT_ADMITTED,
        ),
    };
    format!("{verdict}\n")
}

pub fn branch_review(resolution: &ResolveRemoteBranchReviewResolution) -> String {
    let verdict = match resolution {
        ResolveRemoteBranchReviewResolution::Resolved { review } => {
            copy::pr_branch_review(review.number, sanitize(&review.full_path))
        }
        ResolveRemoteBranchReviewResolution::Unavailable { reason } => {
            copy::pr_review_unavailable(texts::words(&reason))
        }
    };
    format!("{verdict}\n")
}

pub fn pull_request_list(result: &PrPageResponse) -> String {
    let rows = result
        .items
        .iter()
        .map(|item| {
            [
                item.number.to_string(),
                sanitize(&item.title),
                state(&item.state),
                optional_value(item.display.draft),
                optional(item.author.as_deref()),
                labels(item.labels.as_deref()),
                optional(item.display.base_branch.as_deref().or(item.base_oid.as_deref())),
                optional(item.display.head_branch.as_deref().or(Some(item.head_oid.as_str()))),
                review_decision(item.review_decision),
                optional_value(item.display.comment_count),
                match item.provider_updated_at {
                    Some(value) => value.to_string(),
                    None => String::new(),
                },
            ]
        })
        .collect();
    render_table(
        &copy::COMMON_PULL_REQUESTS,
        [
            copy::PR_HEADER_NUMBER.as_str(),
            copy::STACK_HEADER_TITLE.as_str(),
            copy::COMMON_STATE_HEADER.as_str(),
            copy::PR_HEADER_DRAFT.as_str(),
            copy::PR_HEADER_AUTHOR.as_str(),
            copy::PR_HEADER_LABELS.as_str(),
            copy::STACK_HEADER_BASE.as_str(),
            copy::COMMON_HEAD_2.as_str(),
            copy::PR_HEADER_REVIEW.as_str(),
            copy::PR_HEADER_COMMENTS.as_str(),
            copy::PR_HEADER_UPDATED.as_str(),
        ],
        rows,
    )
}

pub fn pull_request_show(result: &NormalizedPullRequest) -> String {
    let values = [
        sanitize(&result.id),
        sanitize(&result.provider_repository_id),
        sanitize(&result.remote_pull_request_id),
        result.number.to_string(),
        sanitize(&result.title),
        state(&result.state),
        optional(result.author.as_deref()),
        optional(result.base_oid.as_deref()),
        sanitize(&result.head_oid),
        review_decision(result.review_decision),
        labels(result.labels.as_deref()),
        result.fetched_at.to_string(),
        match result.provider_updated_at {
            Some(value) => value.to_string(),
            None => String::new(),
        },
    ];
    let display = &result.display;
    let display_values = [
        optional_value(display.draft),
        available(display.head_branch.as_deref()),
        available(display.base_branch.as_deref()),
        ci_state(display.ci_rollup.as_deref()),
        optional_value(display.ci_success_count),
        optional_value(display.ci_failure_count),
        optional_value(display.ci_cancelled_count),
        optional_value(display.ci_pending_count),
        listed(display.reviewers.as_deref(), |reviewer| {
            let kind = match reviewer.kind {
                Some(PullRequestReviewerDisplayKind::User) => copy::PR_REVIEWER_USER,
                Some(PullRequestReviewerDisplayKind::Team) => copy::PR_REVIEWER_TEAM,
                None => copy::COMMON_UNAVAILABLE_2,
            };
            with_detail(
                format!("{kind}: {}", sanitize(&reviewer.login)),
                reviewer.avatar_url.as_deref(),
            )
        }),
        optional_value(display.comment_count),
        optional_value(display.additions),
        optional_value(display.deletions),
        optional_value(display.changed_file_count),
        listed(display.labels.as_deref(), |label| {
            with_detail(sanitize(&label.name), label.color.as_deref())
        }),
        available(display.description.as_deref()),
        listed(display.assignees.as_deref(), |assignee| {
            with_detail(sanitize(&assignee.login), assignee.avatar_url.as_deref())
        }),
        available(
            gitvane_core::pull_requests::stack_designation(
                display.stack_name.as_deref(),
                display.stack_position,
                display.stack_size,
            )
            .as_deref(),
        ),
    ];
    SHOW_FIELDS
        .iter()
        .zip(values)
        .chain(DISPLAY_FIELDS.iter().zip(display_values))
        .map(|(field, value)| format!("{field}: {value}\n"))
        .collect()
}

fn with_detail(name: String, detail: Option<&str>) -> String {
    match detail {
        Some(detail) => format!("{name} ({})", sanitize(detail)),
        None => name,
    }
}

fn listed<T>(items: Option<&[T]>, render: impl Fn(&T) -> String) -> String {
    match items {
        Some([]) => copy::COMMON_NONE_KEINE.to_owned(),
        Some(items) => items.iter().map(render).collect::<Vec<_>>().join(", "),
        None => copy::COMMON_UNAVAILABLE_2.to_owned(),
    }
}

fn ci_state(rollup: Option<&str>) -> String {
    match rollup {
        Some(FORK_PIPELINE_NOT_COUNTED) => PIPELINE_IN_FORK.to_owned(),
        _ => available(rollup),
    }
}

fn available(value: Option<&str>) -> String {
    match value {
        Some(value) => sanitize(value),
        None => copy::COMMON_UNAVAILABLE_2.to_owned(),
    }
}

fn optional_value(value: Option<impl ToString>) -> String {
    match value {
        Some(value) => value.to_string(),
        None => copy::COMMON_UNAVAILABLE_2.to_owned(),
    }
}

fn state(value: &shared_types::pr_query::PrQueryState) -> String {
    match value {
        shared_types::pr_query::PrQueryState::Open => "open",
        shared_types::pr_query::PrQueryState::Merged => "merged",
        shared_types::pr_query::PrQueryState::Closed => "closed",
        shared_types::pr_query::PrQueryState::Locked => "locked",
    }
    .to_owned()
}

fn review_decision(value: Option<PrReviewDecision>) -> String {
    match value {
        Some(PrReviewDecision::Approved) => "approved",
        Some(PrReviewDecision::ChangesRequested) => "changes requested",
        Some(PrReviewDecision::ReviewRequired) => "review required",
        None => "",
    }
    .to_owned()
}

fn optional(value: Option<&str>) -> String {
    match value {
        Some(value) => sanitize(value),
        None => String::new(),
    }
}

fn labels(value: Option<&[String]>) -> String {
    match value {
        Some(values) => values.iter().map(|label| sanitize(label)).collect::<Vec<_>>().join(", "),
        None => String::new(),
    }
}

pub fn deferred(deferrals: &[PullRequestDeferral]) -> String {
    let rows = deferrals
        .iter()
        .map(|deferral| {
            [
                sanitize(&deferral.pull_request_key),
                deferral.deferred_at_ms.to_string(),
                deferral.until_ms.to_string(),
            ]
        })
        .collect();
    render_table(
        &copy::PR_DEFERRED_TITLE,
        [
            copy::PR_HEADER_KEY.as_str(),
            copy::PR_HEADER_DEFERRED_AT.as_str(),
            copy::PR_HEADER_UNTIL.as_str(),
        ],
        rows,
    )
}
