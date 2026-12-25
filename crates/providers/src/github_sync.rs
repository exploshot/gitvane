use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use shared_errors::{Error, Result};
use shared_types::check_outcome::CheckOutcome;
use shared_types::{
    PullRequestDisplay, PullRequestLabelDisplay, PullRequestMergeability,
    PullRequestReviewerDisplay, PullRequestReviewerDisplayKind,
    pull_request_fact_presence::PullRequestFactPresence,
};

use crate::contract::{
    capability::{Capability, CapabilityOutcome},
    identity::{AccountScope, RemoteRepositoryId, RepositoryIdentity},
    sync::{
        FullDatabaseId, HISTORY_PASS_CHECKPOINT_PREFIX, MAX_PULL_REQUESTS_PER_PAGE,
        MAX_SYNC_LABELS, MAX_SYNC_REVIEWERS, ParseFailure, ParsedPullRequest, ParsedSyncPage,
        PullRequestLabel, PullRequestReviewDecision, PullRequestReviewer, PullRequestReviewerKind,
        PullRequestReviewerState, PullRequestSyncCursor, PullRequestSyncFacts, PullRequestSyncItem,
        PullRequestSyncPage, PullRequestSyncPass, PullRequestSyncState, SkipReason,
        SkippedPullRequest, SyncPageBudget, bounded_title, checked_labels, checked_pr_number,
        checked_reviewers, resolve_parsed, skippable, split_parsed,
    },
    time::{MIN_EPOCH_SECONDS, Timestamp},
};
use crate::github::{GHOST_LOGIN, GithubAdapter};
use crate::github_graphql::{
    PullRequestHoverReview, PullRequestSyncProbe, pull_request_hover_review, pull_request_sync_page,
};
use crate::probe_cache::change_marker;
use crate::transport::{GitHubHoverReviewRequest, GitHubSyncRequest};
use crate::wire;

use pull_request_sync_page::{
    PullRequestSyncPageRepositoryPullRequestsNodes as SyncNode,
    PullRequestSyncPageRepositoryPullRequestsNodesAuthorOn as SyncAuthorKind,
    PullRequestSyncPageRepositoryPullRequestsNodesReviewRequestsNodesRequestedReviewer as SyncReviewer,
};

const REPOSITORY_IDENTITY_CHANGED: &str = "pull request sync repository identity changed";
const UNSUPPORTED_CLOUD_ORIGIN: &str = "custom GitHub origin is not supported for cloud sync";
const MAX_SYNC_DESCRIPTION_BYTES: usize = 65_536;
const CI_COUNT_FIELD: &str = "count";
pub(crate) const ROLLUP_FAILURE: &str = "failure";
pub(crate) const ROLLUP_SUCCESS: &str = "success";
const ROLLUP_CANCELLED: &str = "cancelled";
pub(crate) const ROLLUP_PENDING: &str = "pending";
pub(crate) const ROLLUP_EXPECTED: &str = "expected";
pub(crate) const REVIEWER_KIND_FIELD: &str = "reviewRequests.requestedReviewer.__typename";

const KNOWN_REVIEWER_KINDS: [&str; 4] = ["User", "Bot", "Mannequin", "Team"];
const UNSELECTED_REVIEWER_KIND: &str = "EnterpriseTeam";
const SYNC_PULL_REQUESTS: &str = "/data/repository/pullRequests/nodes";
const SYNC_CONNECTION: &str = "/data/repository/pullRequests";
const REVIEW_REQUESTS_NODES: &str = "/reviewRequests/nodes";
const REQUESTED_REVIEWER_KIND: &str = "/requestedReviewer/__typename";
const SYNC_FACT_PRESENCE: PullRequestFactPresence = PullRequestFactPresence {
    assignees: true,
    ci_status: true,
    has_conflict: true,
    is_stacked: true,
    additions: true,
    deletions: true,
    changes_count: false,
    head_ref_name: true,
    base_ref_name: true,
};

macro_rules! scalar_conversions {
    ($name:ident, $module:ident) => {
        pub(crate) mod $name {
            use shared_errors::Result;
            use shared_types::check_outcome::CheckOutcome;

            use crate::contract::sync::{
                PullRequestReviewDecision, PullRequestReviewerState, PullRequestSyncState,
            };
            use crate::github_graphql::$module as generated;
            use crate::github_sync::{
                ROLLUP_EXPECTED, ROLLUP_FAILURE, ROLLUP_PENDING, ROLLUP_SUCCESS,
            };
            use crate::wire;

            pub(crate) fn state(raw: generated::PullRequestState) -> Result<PullRequestSyncState> {
                match raw {
                    generated::PullRequestState::OPEN => Ok(PullRequestSyncState::Open),
                    generated::PullRequestState::MERGED => Ok(PullRequestSyncState::Merged),
                    generated::PullRequestState::CLOSED => Ok(PullRequestSyncState::Closed),
                    generated::PullRequestState::Other(_) => Err(wire::rejected("state")),
                }
            }

            pub(crate) fn has_conflict(raw: generated::MergeableState) -> Result<Option<bool>> {
                match raw {
                    generated::MergeableState::CONFLICTING => Ok(Some(true)),
                    generated::MergeableState::MERGEABLE => Ok(Some(false)),
                    generated::MergeableState::UNKNOWN => Ok(None),
                    generated::MergeableState::Other(_) => Err(wire::rejected("mergeable")),
                }
            }

            pub(crate) fn review_decision(
                raw: generated::PullRequestReviewDecision,
            ) -> Result<PullRequestReviewDecision> {
                match raw {
                    generated::PullRequestReviewDecision::APPROVED => {
                        Ok(PullRequestReviewDecision::Approved)
                    }
                    generated::PullRequestReviewDecision::CHANGES_REQUESTED => {
                        Ok(PullRequestReviewDecision::ChangesRequested)
                    }
                    generated::PullRequestReviewDecision::REVIEW_REQUIRED => {
                        Ok(PullRequestReviewDecision::ReviewRequired)
                    }
                    generated::PullRequestReviewDecision::Other(_) => {
                        Err(wire::rejected("reviewDecision"))
                    }
                }
            }

            pub(crate) fn review_state(
                raw: generated::PullRequestReviewState,
            ) -> Result<PullRequestReviewerState> {
                match raw {
                    generated::PullRequestReviewState::PENDING => {
                        Ok(PullRequestReviewerState::Pending)
                    }
                    generated::PullRequestReviewState::COMMENTED => {
                        Ok(PullRequestReviewerState::Commented)
                    }
                    generated::PullRequestReviewState::APPROVED => {
                        Ok(PullRequestReviewerState::Approved)
                    }
                    generated::PullRequestReviewState::CHANGES_REQUESTED => {
                        Ok(PullRequestReviewerState::ChangesRequested)
                    }
                    generated::PullRequestReviewState::DISMISSED => {
                        Ok(PullRequestReviewerState::Dismissed)
                    }
                    generated::PullRequestReviewState::Other(_) => {
                        Err(wire::rejected("latestReviews.state"))
                    }
                }
            }

            pub(crate) fn rollup(raw: generated::StatusState) -> Result<&'static str> {
                match raw {
                    generated::StatusState::ERROR | generated::StatusState::FAILURE => {
                        Ok(ROLLUP_FAILURE)
                    }
                    generated::StatusState::SUCCESS => Ok(ROLLUP_SUCCESS),
                    generated::StatusState::PENDING => Ok(ROLLUP_PENDING),
                    generated::StatusState::EXPECTED => Ok(ROLLUP_EXPECTED),
                    generated::StatusState::Other(_) => {
                        Err(wire::rejected("statusCheckRollup.state"))
                    }
                }
            }

            pub(crate) fn commit_status(raw: generated::StatusState) -> Result<CheckOutcome> {
                match rollup(raw)? {
                    ROLLUP_EXPECTED | ROLLUP_PENDING => Ok(CheckOutcome::Pending),
                    settled => Ok(CheckOutcome::of(settled)),
                }
            }

            pub(crate) fn check_run(raw: generated::CheckRunState) -> Result<CheckOutcome> {
                use generated::CheckRunState as State;
                match raw {
                    State::SUCCESS => Ok(CheckOutcome::Passed),
                    State::FAILURE
                    | State::ACTION_REQUIRED
                    | State::STARTUP_FAILURE
                    | State::TIMED_OUT => Ok(CheckOutcome::Failed),
                    State::CANCELLED => Ok(CheckOutcome::Cancelled),
                    State::PENDING
                    | State::IN_PROGRESS
                    | State::QUEUED
                    | State::WAITING
                    | State::STALE => Ok(CheckOutcome::Pending),
                    State::COMPLETED | State::NEUTRAL | State::SKIPPED => Ok(CheckOutcome::Neutral),
                    State::Other(_) => Err(wire::rejected("statusCheckRollup.contexts.state")),
                }
            }
        }
    };
}

macro_rules! checks_rollup {
    ($scalars:ident, $rollup:expr) => {{
        let rollup = $rollup;
        let runs = rollup.contexts.check_run_counts_by_state;
        let statuses = rollup.contexts.status_context_counts_by_state;
        runs.zip(statuses)
            .map(|(runs, statuses)| {
                $crate::github_sync::CiCounts::of(
                    runs.into_iter().map(|row| ($scalars::check_run(row.state), row.count)).chain(
                        statuses
                            .into_iter()
                            .map(|row| ($scalars::commit_status(row.state), row.count)),
                    ),
                )
            })
            .transpose()
            .and_then(|counts| {
                Ok($crate::github_sync::Ci::new($scalars::rollup(rollup.state)?, counts))
            })
    }};
}
pub(crate) use checks_rollup;

scalar_conversions!(sync_scalars, pull_request_sync_page);
scalar_conversions!(inbox_scalars, pull_request_inbox_page);

pub(crate) struct Page<T> {
    has_next: bool,
    nodes: Option<Vec<Option<T>>>,
}

impl<T> Page<T> {
    pub(crate) fn new<N>(
        has_next: bool,
        nodes: Option<Vec<Option<N>>>,
        convert: impl Fn(N) -> Option<T>,
    ) -> Self {
        Self {
            has_next,
            nodes: nodes
                .map(|nodes| nodes.into_iter().map(|node| node.and_then(&convert)).collect()),
        }
    }

    fn bounded(page: Option<Self>, field: &str, limit: usize) -> Result<Vec<T>> {
        let page = page.ok_or_else(|| wire::rejected(field))?;
        let nodes = page.nodes.ok_or_else(|| wire::rejected(field))?;
        if page.has_next || nodes.len() > limit {
            return Err(wire::rejected(field));
        }
        nodes.into_iter().map(|node| node.ok_or_else(|| wire::rejected(field))).collect()
    }
}

pub(crate) struct Person {
    pub login: String,
    pub avatar_url: Option<String>,
}

pub(crate) struct Label {
    pub name: String,
    pub color: Option<String>,
}

pub(crate) enum RequestedKind {
    Known(PullRequestReviewerKind),
    Unknown,
}

pub(crate) struct Requested {
    pub kind: RequestedKind,
    pub login: String,
    pub avatar_url: Option<String>,
}

pub(crate) struct Latest {
    pub state: Result<PullRequestReviewerState>,
    pub author: Option<Person>,
}

pub(crate) struct Stack {
    pub position: Option<i64>,
    pub number: Option<i64>,
    pub size: Option<i64>,
}

pub(crate) struct Reviews {
    pub rounds: i64,
    pub submitted: Option<Vec<Option<String>>>,
}

#[derive(Default)]
pub(crate) struct CiCounts {
    success: i64,
    failure: i64,
    cancelled: i64,
    pending: i64,
}

impl CiCounts {
    pub(crate) fn of(rows: impl Iterator<Item = (Result<CheckOutcome>, i64)>) -> Result<Self> {
        let mut counts = Self::default();
        for (outcome, count) in rows {
            counts.add(outcome?, count)?;
        }
        Ok(counts)
    }

    fn add(&mut self, outcome: CheckOutcome, count: i64) -> Result<()> {
        let total = match outcome {
            CheckOutcome::Passed => &mut self.success,
            CheckOutcome::Failed => &mut self.failure,
            CheckOutcome::Cancelled => &mut self.cancelled,
            CheckOutcome::Running | CheckOutcome::Pending => &mut self.pending,
            CheckOutcome::Neutral | CheckOutcome::Unknown => {
                return non_negative(count, CI_COUNT_FIELD).map(drop);
            }
        };
        *total = total
            .checked_add(non_negative(count, CI_COUNT_FIELD)?)
            .ok_or_else(|| wire::rejected(CI_COUNT_FIELD))?;
        Ok(())
    }
}

pub(crate) struct Ci {
    rollup: &'static str,
    counts: Option<CiCounts>,
}

impl Ci {
    pub(crate) fn new(rollup: &'static str, counts: Option<CiCounts>) -> Self {
        let cancelled = rollup == ROLLUP_FAILURE
            && counts.as_ref().is_some_and(|counts| counts.failure == 0 && counts.cancelled > 0);
        Self { rollup: if cancelled { ROLLUP_CANCELLED } else { rollup }, counts }
    }
}

pub(crate) struct PullRequestFields {
    pub full_database_id: Option<String>,
    pub number: i64,
    pub title: String,
    pub state: PullRequestSyncState,
    pub is_draft: bool,
    pub head_oid: String,
    pub base_oid: String,
    pub head_ref_name: String,
    pub is_cross_repository: bool,
    pub base_ref_name: String,
    pub author: Option<Person>,
    pub author_is_bot: bool,
    pub assignees: Option<Page<Person>>,
    pub additions: i64,
    pub deletions: i64,
    pub has_conflict: Option<bool>,
    pub ci: Option<Ci>,
    pub stack: Option<Stack>,
    pub review_decision: Option<PullRequestReviewDecision>,
    pub updated_at: String,
    pub created_at: Option<String>,
    pub closed_at: Option<String>,
    pub merged_at: Option<String>,
    pub reviews: Option<Reviews>,
    pub labels: Option<Page<Label>>,
    pub review_requests: Option<Page<Requested>>,
    pub latest_reviews: Option<Page<Latest>>,
    pub body: Option<String>,
    pub changed_files: Option<i64>,
    pub comment_count: Option<i64>,
}

impl GithubAdapter {
    pub async fn hover_review_decision(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<Option<shared_types::PrReviewDecision>> {
        if !self.cloud_change_request_sync_available(UNSUPPORTED_CLOUD_ORIGIN)? {
            return Err(wire::rejected("reviewDecision unavailable for this GitHub origin"));
        }
        if repository.scope() != self.scope() {
            return Err(wire::rejected("repository account scope"));
        }
        let (owner, name) = repository.locator().require_flat()?;
        let request = GitHubHoverReviewRequest::new(owner, name, number)?;
        let data = self
            .client()
            .execute_github_query::<PullRequestHoverReview>(request.hover_review_variables())
            .await?;
        let remote = data.repository.ok_or_else(|| wire::rejected("repository"))?;
        let database_id = remote.database_id.ok_or_else(|| wire::rejected("databaseId"))?;
        let database_id = u64::try_from(database_id).map_err(|_| wire::rejected("databaseId"))?;
        if RemoteRepositoryId::from_number(database_id) != *repository.remote_id() {
            return Err(Error::Validation { reason: REPOSITORY_IDENTITY_CHANGED.to_owned() });
        }
        let pull_request = remote.pull_request.ok_or_else(|| wire::rejected("pullRequest"))?;
        let pull_request_number =
            u64::try_from(pull_request.number).map_err(|_| wire::rejected("pullRequest.number"))?;
        if u64::from(checked_pr_number(pull_request_number)?) != number {
            return Err(wire::rejected("pullRequest.number"));
        }
        pull_request
            .review_decision
            .map(|decision| match decision {
                pull_request_hover_review::PullRequestReviewDecision::APPROVED => {
                    Ok(shared_types::PrReviewDecision::Approved)
                }
                pull_request_hover_review::PullRequestReviewDecision::CHANGES_REQUESTED => {
                    Ok(shared_types::PrReviewDecision::ChangesRequested)
                }
                pull_request_hover_review::PullRequestReviewDecision::REVIEW_REQUIRED => {
                    Ok(shared_types::PrReviewDecision::ReviewRequired)
                }
                pull_request_hover_review::PullRequestReviewDecision::Other(_) => {
                    Err(wire::rejected("reviewDecision"))
                }
            })
            .transpose()
    }

    // cloud-only pull request sync page via fixed GraphQL query.
    pub async fn sync_pull_requests(
        &self,
        repository: &RepositoryIdentity,
        cursor: PullRequestSyncCursor,
    ) -> Result<CapabilityOutcome<PullRequestSyncPage>> {
        self.sync_pull_requests_budgeted(repository, cursor, &SyncPageBudget::unbounded()).await
    }

    pub async fn sync_pull_requests_budgeted(
        &self,
        repository: &RepositoryIdentity,
        cursor: PullRequestSyncCursor,
        budget: &SyncPageBudget,
    ) -> Result<CapabilityOutcome<PullRequestSyncPage>> {
        if !self.cloud_change_request_sync_available(UNSUPPORTED_CLOUD_ORIGIN)? {
            return Ok(CapabilityOutcome::unavailable(Capability::ChangeRequestSync));
        }
        cursor.verify(self.scope(), repository.remote_id())?;
        let (owner, name) = repository.locator().require_flat()?;
        let (pass, remote_cursor) = PullRequestSyncPass::from_checkpoint(cursor.end_cursor());
        let request = GitHubSyncRequest::new(owner, name, remote_cursor, pass)?;
        let key = (owner.to_owned(), name.to_owned(), cursor.end_cursor().map(str::to_owned));
        let probe_request = request.capped_to(budget.cap());
        let probe = async {
            self.client()
                .execute_github_response::<PullRequestSyncProbe>(probe_request.probe_variables()?)
                .await
        };
        let unchanged = self
            .sync_pages
            .unchanged_or_refetch(&key, SYNC_CONNECTION, probe, |mut page, response| {
                page.rate_limit = response.rate_limit;
                Ok(page)
            })
            .await?;
        if let Some(unchanged) = unchanged {
            return Ok(CapabilityOutcome::Available(unchanged));
        }
        let mut response = self.client().execute_github_sync(&request, budget).await?;
        fold_unknown_reviewer_kinds(response.value.pointer_mut(SYNC_PULL_REQUESTS));
        let marker = change_marker(&response.value, SYNC_CONNECTION);
        let bytes = response.value.to_string().len();
        let (data, rate_limit) = response.into_data::<pull_request_sync_page::ResponseData>()?;
        let (items, skipped, next) =
            parse_sync_page(data, self.scope(), repository, &cursor, pass)?;
        let page = PullRequestSyncPage { items, skipped, next, rate_limit };
        self.sync_pages.store(key, marker, bytes, page.clone()).await?;
        Ok(CapabilityOutcome::Available(page))
    }

    pub async fn forget_cached_pages(&self, repository: &RepositoryIdentity) -> Result<()> {
        let (owner, name) = repository.locator().require_flat()?;
        self.sync_pages.forget_where(|cached| cached.0 == owner && cached.1 == name).await;
        Ok(())
    }
}

pub(crate) fn non_negative(raw: i64, field: &str) -> Result<i64> {
    if raw < 0 { Err(wire::rejected(field)) } else { Ok(raw) }
}

pub(crate) fn fold_unknown_reviewer_kinds(pull_requests: Option<&mut Value>) {
    let Some(Value::Array(nodes)) = pull_requests else {
        return;
    };
    for node in nodes {
        let Some(Value::Array(requests)) = node.pointer_mut(REVIEW_REQUESTS_NODES) else {
            continue;
        };
        for request in requests {
            let unknown = request.pointer_mut(REQUESTED_REVIEWER_KIND).filter(|kind| {
                kind.as_str().is_some_and(|name| !KNOWN_REVIEWER_KINDS.contains(&name))
            });
            if let Some(kind) = unknown {
                *kind = Value::String(UNSELECTED_REVIEWER_KIND.to_owned());
            }
        }
    }
}

fn user_reviewer(login: String, avatar_url: String) -> Option<Requested> {
    Some(Requested {
        kind: RequestedKind::Known(PullRequestReviewerKind::User),
        login,
        avatar_url: Some(avatar_url),
    })
}

pub(crate) fn unknown_reviewer() -> Option<Requested> {
    Some(Requested { kind: RequestedKind::Unknown, login: String::new(), avatar_url: None })
}

fn sync_requested(reviewer: Option<SyncReviewer>) -> Option<Requested> {
    match reviewer? {
        SyncReviewer::User(user) => user_reviewer(user.login, user.avatar_url),
        SyncReviewer::Bot(bot) => user_reviewer(bot.login, bot.avatar_url),
        SyncReviewer::Mannequin(mannequin) => user_reviewer(mannequin.login, mannequin.avatar_url),
        SyncReviewer::Team(team) => Some(Requested {
            kind: RequestedKind::Known(PullRequestReviewerKind::Team),
            login: team.slug,
            avatar_url: None,
        }),
        SyncReviewer::EnterpriseTeam => unknown_reviewer(),
    }
}

fn sync_fields(node: SyncNode) -> Result<PullRequestFields> {
    let ci =
        node.status_check_rollup.map(|rollup| checks_rollup!(sync_scalars, rollup)).transpose()?;
    let latest_reviews = node.latest_reviews.map(|page| {
        Page::new(page.page_info.has_next_page, page.nodes, |review| {
            Some(Latest {
                state: sync_scalars::review_state(review.state),
                author: review.author.map(|author| Person {
                    login: author.login,
                    avatar_url: Some(author.avatar_url),
                }),
            })
        })
    });
    Ok(PullRequestFields {
        full_database_id: node.full_database_id,
        number: node.number,
        title: node.title,
        state: sync_scalars::state(node.state)?,
        is_draft: node.is_draft,
        head_oid: node.head_ref_oid,
        base_oid: node.base_ref_oid,
        head_ref_name: node.head_ref_name,
        is_cross_repository: node.is_cross_repository,
        base_ref_name: node.base_ref_name,
        author_is_bot: node
            .author
            .as_ref()
            .is_some_and(|author| matches!(author.on, SyncAuthorKind::Bot)),
        author: node
            .author
            .map(|author| Person { login: author.login, avatar_url: Some(author.avatar_url) }),
        assignees: Some(Page::new(
            node.assignees.page_info.has_next_page,
            node.assignees.nodes,
            |assignee| {
                Some(Person { login: assignee.login, avatar_url: Some(assignee.avatar_url) })
            },
        )),
        additions: node.additions,
        deletions: node.deletions,
        has_conflict: sync_scalars::has_conflict(node.mergeable)?,
        ci,
        stack: node.stack_entry.map(|entry| Stack {
            position: Some(entry.position),
            number: entry.stack.as_ref().map(|stack| stack.number),
            size: entry.stack.map(|stack| stack.size),
        }),
        review_decision: node.review_decision.map(sync_scalars::review_decision).transpose()?,
        updated_at: node.updated_at,
        created_at: Some(node.created_at),
        closed_at: node.closed_at,
        merged_at: node.merged_at,
        reviews: node.reviews.map(|reviews| Reviews {
            rounds: reviews.total_count,
            submitted: reviews.nodes.map(|nodes| {
                nodes
                    .into_iter()
                    .map(|review| review.and_then(|review| review.submitted_at))
                    .collect()
            }),
        }),
        labels: node.labels.map(|page| {
            Page::new(page.page_info.has_next_page, page.nodes, |label| {
                Some(Label { name: label.name, color: Some(label.color) })
            })
        }),
        review_requests: node.review_requests.map(|page| {
            Page::new(page.page_info.has_next_page, page.nodes, |request| {
                sync_requested(request.requested_reviewer)
            })
        }),
        latest_reviews,
        body: Some(node.body),
        changed_files: Some(node.changed_files),
        comment_count: node.total_comments_count,
    })
}

// reviewRequests wins over latestReviews, so a re-request after a
// submitted review reads as outstanding rather than as the stale verdict.
fn collect_reviewers(
    latest: Option<Page<Latest>>,
    requested: Option<Page<Requested>>,
) -> Result<(Vec<PullRequestReviewer>, Vec<PullRequestReviewerDisplay>)> {
    let mut merged: BTreeMap<
        (PullRequestReviewerKind, String),
        (Option<String>, PullRequestReviewerState),
    > = BTreeMap::new();
    let mut latest_authors = BTreeSet::new();
    for review in Page::bounded(latest, "latestReviews", MAX_SYNC_REVIEWERS)? {
        let state = review.state?;
        let (login, avatar_url) = match review.author {
            Some(author) => {
                let login = wire::bounded_text(&author.login, "login")?;
                if !latest_authors.insert(login.clone()) {
                    return Err(wire::rejected("latestReviews.author"));
                }
                (login, bounded_avatar(author.avatar_url)?)
            }
            None => (GHOST_LOGIN.to_owned(), None),
        };
        merged.insert((PullRequestReviewerKind::User, login), (avatar_url, state));
    }
    for request in Page::bounded(requested, "reviewRequests", MAX_SYNC_REVIEWERS)? {
        let RequestedKind::Known(kind) = request.kind else {
            return Err(wire::rejected(REVIEWER_KIND_FIELD));
        };
        let login = wire::bounded_text(&request.login, "login")?;
        merged.insert(
            (kind, login),
            (bounded_avatar(request.avatar_url)?, PullRequestReviewerState::Requested),
        );
    }
    let reviewers = merged
        .iter()
        .map(|((kind, login), (_, state))| PullRequestReviewer::new(*kind, login, *state))
        .collect::<Result<Vec<_>>>()?;
    let display = merged
        .into_iter()
        .map(|((kind, login), (avatar_url, state))| {
            let display_kind = match kind {
                PullRequestReviewerKind::User => PullRequestReviewerDisplayKind::User,
                PullRequestReviewerKind::Team => PullRequestReviewerDisplayKind::Team,
            };
            actor_display(display_kind, login, avatar_url, Some(state))
        })
        .collect();
    Ok((checked_reviewers(reviewers)?, display))
}

fn bounded_avatar(raw: Option<String>) -> Result<Option<String>> {
    raw.map(|url| wire::bounded_text(&url, "avatarUrl")).transpose()
}

fn actor_display(
    kind: PullRequestReviewerDisplayKind,
    login: String,
    avatar_url: Option<String>,
    state: Option<PullRequestReviewerState>,
) -> PullRequestReviewerDisplay {
    PullRequestReviewerDisplay { kind: Some(kind), login, avatar_url, state: state.map(Into::into) }
}

fn collect_assignees(page: Option<Page<Person>>) -> Result<Vec<PullRequestReviewerDisplay>> {
    Page::bounded(page, "assignees", MAX_SYNC_REVIEWERS)?
        .into_iter()
        .map(|person| {
            Ok(actor_display(
                PullRequestReviewerDisplayKind::User,
                wire::bounded_text(&person.login, "login")?,
                bounded_avatar(person.avatar_url)?,
                None,
            ))
        })
        .collect()
}

fn collect_labels(
    nodes: Vec<Option<Label>>,
    has_next: bool,
) -> Result<(Vec<PullRequestLabel>, Vec<PullRequestLabelDisplay>)> {
    if has_next || nodes.len() > MAX_SYNC_LABELS {
        return Err(wire::rejected("labels"));
    }
    let nodes = nodes
        .into_iter()
        .map(|label| label.ok_or_else(|| wire::rejected("labels")))
        .collect::<Result<Vec<_>>>()?;
    let labels = nodes
        .iter()
        .map(|label| PullRequestLabel::new(&wire::bounded_text(&label.name, "name")?))
        .collect::<Result<Vec<_>>>()?;
    let display = nodes
        .into_iter()
        .map(|label| {
            let color = label.color.as_deref().and_then(wire::label_color);
            Ok(PullRequestLabelDisplay { name: wire::bounded_text(&label.name, "name")?, color })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((checked_labels(labels)?, display))
}

fn review_flow(reviews: Option<Reviews>) -> Result<(Option<i64>, Option<i64>)> {
    let Some(reviews) = reviews else {
        return Ok((None, None));
    };
    let rounds = non_negative(reviews.rounds, "reviews.totalCount")?;
    let submitted = reviews.submitted.ok_or_else(|| wire::rejected("reviews.nodes"))?;
    if submitted.len() > 1 || (rounds == 0 && !submitted.is_empty()) {
        return Err(wire::rejected("reviews.nodes"));
    }
    let first = submitted
        .into_iter()
        .next()
        .flatten()
        .map(|raw| Timestamp::parse(&raw, "submittedAt"))
        .transpose()?
        .map(|time| time.epoch_seconds());
    Ok((first, Some(rounds)))
}

fn optional_timestamp(raw: Option<String>, field: &str) -> Result<Option<Timestamp>> {
    raw.map(|raw| Timestamp::parse(&raw, field)).transpose()
}

pub(crate) fn parse_item(fields: PullRequestFields) -> Result<PullRequestSyncItem> {
    match resolve_parsed(parse_record(fields))? {
        ParsedPullRequest::Synced(item) => Ok(*item),
        ParsedPullRequest::Skipped(_) => Err(wire::rejected("title")),
    }
}

fn parse_record(
    fields: PullRequestFields,
) -> std::result::Result<PullRequestSyncItem, ParseFailure> {
    let number = skippable(
        u64::try_from(fields.number)
            .map_err(|_| wire::rejected("number"))
            .and_then(checked_pr_number),
        None,
        SkipReason::Number,
    )?;
    let known = Some(number);
    let full_database_id = skippable(
        fields
            .full_database_id
            .ok_or_else(|| wire::rejected("fullDatabaseId"))
            .and_then(|raw| FullDatabaseId::parse_decimal(&raw)),
        known,
        SkipReason::DatabaseId,
    )?;
    let title = bounded_title(&fields.title)
        .map_err(|reason| ParseFailure::Skip(SkippedPullRequest { number: known, reason }))?;
    let head_oid = wire::commit_oid(&fields.head_oid, "headRefOid")?;
    let base_oid = Some(wire::commit_oid(&fields.base_oid, "baseRefOid")?);
    let (login, avatar_url) = match fields.author {
        Some(author) => (Some(author.login), author.avatar_url),
        None => (None, None),
    };
    let author_avatar_url = skippable(bounded_avatar(avatar_url), known, SkipReason::Text)?;
    let author = skippable(
        match login {
            Some(login) => wire::bounded_text(&login, "login"),
            None => Ok(GHOST_LOGIN.to_owned()),
        }
        .map(Some),
        known,
        SkipReason::Text,
    )?;
    let labels_page = fields.labels.ok_or_else(|| wire::rejected("labels"))?;
    let label_nodes = labels_page.nodes.ok_or_else(|| wire::rejected("labels.nodes"))?;
    let (labels, label_display) =
        skippable(collect_labels(label_nodes, labels_page.has_next), known, SkipReason::Label)?;
    let (reviewers, reviewer_display) = skippable(
        collect_reviewers(fields.latest_reviews, fields.review_requests),
        known,
        SkipReason::Reviewer,
    )?;
    let assignee_display =
        skippable(collect_assignees(fields.assignees), known, SkipReason::Reviewer)?;
    let assignees: Vec<String> =
        assignee_display.iter().map(|assignee| assignee.login.clone()).collect();
    let (ci_status, ci_counts) = match fields.ci {
        Some(ci) => (Some(ci.rollup.to_owned()), ci.counts),
        None => (None, None),
    };
    let ci_counts = ci_counts.as_ref();
    let additions = non_negative(fields.additions, "additions")?;
    let deletions = non_negative(fields.deletions, "deletions")?;
    let (first_review_at, review_rounds) = review_flow(fields.reviews)?;
    let head_branch = skippable(
        wire::bounded_text(&fields.head_ref_name, "headRefName"),
        known,
        SkipReason::Text,
    )?;
    let base_branch = skippable(
        wire::bounded_text(&fields.base_ref_name, "baseRefName"),
        known,
        SkipReason::Text,
    )?;
    let created_at = optional_timestamp(fields.created_at, "createdAt")?;
    let merged_at = optional_timestamp(fields.merged_at, "mergedAt")?;
    let closed_at = optional_timestamp(fields.closed_at, "closedAt")?;
    let facts = PullRequestSyncFacts {
        created_at: created_at.map(|time| time.epoch_seconds()),
        closed_at: merged_at.or(closed_at).map(|time| time.epoch_seconds()),
        first_review_at,
        review_rounds,
        presence: SYNC_FACT_PRESENCE,
        assignees: Some(assignees),
        ci_status: ci_status.clone(),
        has_conflict: fields.has_conflict,
        conflict_target_oid: None,
        conflict_attempt_head_oid: None,
        conflict_retry_after: None,
        conflict_attempts: 0,
        is_stacked: fields.stack.as_ref().map(|_| true),
        additions: Some(additions),
        deletions: Some(deletions),
        change_size_head_oid: None,
        change_size_base_oid: None,
        change_size_status: None,
        changes_count: None,
        changes_count_capped: false,
        head_ref_name: (!fields.is_cross_repository).then(|| head_branch.clone()),
        base_ref_name: Some(base_branch.clone()),
    };
    let updated_at = Timestamp::parse(&fields.updated_at, "updatedAt")?;
    if updated_at.epoch_seconds() < MIN_EPOCH_SECONDS {
        return Err(wire::rejected("updatedAt").into());
    }
    let mergeability = PullRequestMergeability::from_conflict(facts.has_conflict);
    let stack_position = fields
        .stack
        .as_ref()
        .and_then(|stack| stack.position)
        .map(|position| non_negative(position, "position"))
        .transpose()?;
    let stack_size = fields
        .stack
        .as_ref()
        .and_then(|stack| stack.size)
        .map(|size| non_negative(size, "size"))
        .transpose()?;
    let stack_name = fields
        .stack
        .and_then(|stack| stack.number)
        .map(|number| non_negative(number, "number").map(|number| number.to_string()))
        .transpose()?;
    Ok(PullRequestSyncItem {
        full_database_id,
        number,
        title,
        state: fields.state,
        head_oid,
        base_oid,
        author,
        review_decision: fields.review_decision,
        labels,
        reviewers: Some(reviewers),
        updated_at,
        display: PullRequestDisplay {
            draft: Some(fields.is_draft),
            author_avatar_url,
            author_is_bot: fields.author_is_bot,
            head_branch: (!fields.is_cross_repository).then_some(head_branch),
            base_branch: Some(base_branch),
            ci_rollup: ci_status,
            ci_success_count: ci_counts.map(|counts| counts.success),
            ci_failure_count: ci_counts.map(|counts| counts.failure),
            ci_cancelled_count: ci_counts
                .map(|counts| counts.cancelled)
                .filter(|cancelled| *cancelled > 0),
            ci_pending_count: ci_counts.map(|counts| counts.pending),
            reviewers: Some(reviewer_display),
            assignees: Some(assignee_display),
            comment_count: fields
                .comment_count
                .map(|count| non_negative(count, "totalCommentsCount"))
                .transpose()?,
            additions: Some(additions),
            deletions: Some(deletions),
            changed_file_count: fields
                .changed_files
                .map(|count| non_negative(count, "changedFiles"))
                .transpose()?,
            labels: Some(label_display),
            description: fields
                .body
                .map(|body| wire::bounded_prose(&body, "body", MAX_SYNC_DESCRIPTION_BYTES))
                .transpose()?,
            stack_position,
            stack_size,
            stack_name,
            created_at: facts.created_at,
            closed_at: None,
            mergeability,
        },
        facts,
    })
}

fn parse_sync_page(
    data: pull_request_sync_page::ResponseData,
    scope: &AccountScope,
    repository: &RepositoryIdentity,
    cursor: &PullRequestSyncCursor,
    pass: PullRequestSyncPass,
) -> Result<ParsedSyncPage> {
    let remote = data.repository.ok_or_else(|| wire::rejected("repository"))?;
    let repository_id = remote
        .database_id
        .ok_or_else(|| wire::rejected("databaseId"))
        .and_then(|id| u64::try_from(id).map_err(|_| wire::rejected("databaseId")))?;
    if RemoteRepositoryId::from_number(repository_id) != *repository.remote_id() {
        return Err(Error::Validation { reason: REPOSITORY_IDENTITY_CHANGED.to_owned() });
    }
    let pull_requests = remote.pull_requests;
    let nodes = pull_requests.nodes.ok_or_else(|| wire::rejected("pullRequests.nodes"))?;
    if nodes.len() > MAX_PULL_REQUESTS_PER_PAGE {
        return Err(wire::rejected("pullRequests.nodes"));
    }
    let parsed = nodes
        .into_iter()
        .map(|node| {
            let node = node.ok_or_else(|| wire::rejected("pullRequests.nodes.item"))?;
            resolve_parsed(parse_record(sync_fields(node)?))
        })
        .collect::<Result<Vec<_>>>()?;
    let (items, skipped) = split_parsed(parsed);
    let has_next = pull_requests.page_info.has_next_page;
    let parsed_cursor = pull_requests
        .page_info
        .end_cursor
        .map(|end_cursor| {
            let checkpoint = match pass.checkpoint_prefix() {
                Some(prefix) => format!("{prefix}{end_cursor}"),
                None => end_cursor,
            };
            if has_next {
                cursor.next_page(scope, repository.remote_id(), &checkpoint)
            } else {
                PullRequestSyncCursor::next(scope, repository.remote_id(), &checkpoint)
            }
        })
        .transpose()?;
    let next = if has_next {
        Some(parsed_cursor.ok_or_else(|| wire::rejected("pullRequests.pageInfo.endCursor"))?)
    } else if pass == PullRequestSyncPass::Open {
        Some(cursor.next_page(scope, repository.remote_id(), HISTORY_PASS_CHECKPOINT_PREFIX)?)
    } else {
        None
    };
    Ok((items, skipped, next))
}
