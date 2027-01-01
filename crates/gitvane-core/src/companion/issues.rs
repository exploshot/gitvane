use std::cmp::Reverse;
use std::sync::Arc;
use std::time::Duration;

use providers::issue_tracker::{MAX_COMMENT_BYTES, STATE_NOT_ADMITTED, WRITE_REJECTED};

use shared_errors::{CompanionRejection, DispatchPhase, Error, Result};
use shared_types::companion::{
    CompanionCapability, CompanionIssue, CompanionIssueChange, CompanionIssueComment,
    CompanionIssueList, CompanionIssueMove, CompanionIssueQuery, CompanionIssueRow,
    CompanionIssueWrite, CompanionReply,
};
use shared_types::provider::{
    ProviderIssue, ProviderIssueCommentOutcome, ProviderIssueCommentRequest, ProviderIssueState,
    ProviderIssueTransition, ProviderRequestState,
};
use shared_types::{
    IssueComment, RepositoryTrackerBinding, TrackerConnection, TrackerIssueOutcome,
    TrackerIssuePreview, TrackerSource, TrackerStateCategory,
};
use team_docs::{DeviceId, encode_hex};
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::reads::{ReadOperation, ReadResult};

use super::refresh::{Claim, Refreshes};
use super::writing::required;
use super::{
    CompanionHost, MAX_DIFF_REPLY_BYTES, OpenRepository, Right, Work, description_passage, digest,
    rejected, sendable, text, within_budget,
};
use crate::issue_intake::{
    IssueCursor, IssueIntake, IssueScope, PROVIDER_ISSUE_PREFIX, cached_provider_issue_page,
    drop_cached_provider_issue, post_provider_issue_comment, read_tracker_bindings,
    refresh_provider_issue_page,
};
use crate::issue_trackers::{
    JiraIssueAction, TrackerService, TrackerWrite, issue_prefix, list_connections_impl,
    tracker_write_impl,
};
use crate::provider_commands::{get_provider_issue_impl, transition_provider_issue_impl};
use crate::provider_environment::ProviderEnvironment;
use crate::repository_pull_requests::{CachedRepository, RepositorySource, cached_repository};

const ISSUE_PAGE: usize = 50;
const LIST_PATIENCE: Duration = Duration::from_secs(20);
const MAX_ISSUE_COMMENTS: usize = 100;
const MAX_ISSUE_MOVES: usize = 30;
const MAX_ASSIGNEES: usize = 10;
const MORE_ASSIGNEES: &str = "more not shown";
const MILLISECONDS_PER_SECOND: i64 = 1_000;

struct IssueDesk {
    session: Arc<DashboardSession>,
    providers: Arc<ProviderEnvironment>,
    refreshes: Arc<Refreshes>,
}

struct Trackers {
    path: String,
    intake: IssueIntake,
    bindings: Vec<RepositoryTrackerBinding>,
}

enum Found {
    Forge {
        repository: Box<CachedRepository>,
        number: u64,
        issue: Box<ProviderIssue>,
    },
    Tracker {
        trackers: Box<Trackers>,
        service: Box<TrackerService>,
        connection: Box<TrackerConnection>,
        issue: Box<TrackerIssuePreview>,
    },
}

fn seconds(millis: i64) -> i64 {
    millis.div_euclid(MILLISECONDS_PER_SECOND)
}

fn opaque(connection_id: &str) -> String {
    encode_hex(&digest(connection_id.as_bytes()))
}

fn refresh_prefix(repository: &str) -> String {
    format!("issues/{repository}/")
}

fn forge_key(number: u64) -> String {
    format!("{PROVIDER_ISSUE_PREFIX}{number}")
}

fn forge_row(issue: &ProviderIssue) -> CompanionIssueRow {
    CompanionIssueRow {
        tracker: None,
        key: forge_key(issue.number),
        title: text(&issue.title),
        open: issue.state == ProviderRequestState::Open,
        state: None,
        assignees: issue
            .assignees
            .iter()
            .take(MAX_ASSIGNEES)
            .map(|name| text(name))
            .chain(issue.more_assignees.then(|| MORE_ASSIGNEES.to_owned()))
            .collect(),
        updated_at_seconds: issue.updated_at_millis.map(seconds),
    }
}

fn tracker_row(issue: &TrackerIssuePreview) -> CompanionIssueRow {
    CompanionIssueRow {
        tracker: Some(opaque(&issue.connection_id)),
        key: text(&issue.issue_id),
        title: text(&issue.summary),
        open: issue.state_category != TrackerStateCategory::Closed,
        state: issue.state.as_ref().map(|state| text(&state.name)),
        assignees: issue
            .assignees
            .iter()
            .take(MAX_ASSIGNEES)
            .map(|assignee| text(assignee.name.as_ref().map_or(&assignee.login, |name| name)))
            .chain(
                (issue.more_assignees || issue.assignees.len() > MAX_ASSIGNEES)
                    .then(|| MORE_ASSIGNEES.to_owned()),
            )
            .collect(),
        updated_at_seconds: issue.updated_at_millis.map(seconds),
    }
}

fn found_by(row: &CompanionIssueRow, search: &str) -> bool {
    search.is_empty()
        || row.title.to_lowercase().contains(search)
        || row.key.to_lowercase().contains(search)
}

fn shown_comments(comments: &[IssueComment]) -> Result<(Vec<CompanionIssueComment>, bool)> {
    let newest =
        comments.iter().rev().take(MAX_ISSUE_COMMENTS).map(|comment| CompanionIssueComment {
            author: comment.author.as_deref().map(text),
            body: description_passage(&comment.body),
            at_seconds: seconds(comment.created_at_millis),
        });
    let mut shown = within_budget(newest, MAX_DIFF_REPLY_BYTES)?;
    shown.reverse();
    let cut = shown.len() < comments.len();
    Ok((shown, cut))
}

fn refusal(error: &Error) -> Option<CompanionRejection> {
    match error {
        Error::TrackerCommentTooLarge { .. } => Some(CompanionRejection::IssueCommentTooLong),
        Error::RecordNotFound { .. } => Some(CompanionRejection::IssueUnknown),
        Error::YouTrackRateLimited { .. } | Error::RateLimited { .. } => {
            Some(CompanionRejection::IssueTrackerBusy)
        }
        Error::Validation { reason }
            if reason == WRITE_REJECTED || reason == STATE_NOT_ADMITTED =>
        {
            Some(CompanionRejection::IssueChangeRefused)
        }
        Error::Authentication { .. }
        | Error::ProviderRefused { .. }
        | Error::ProviderPermissionDenied { .. }
        | Error::ProviderAppBlocked { .. }
        | Error::ProviderSignOnRequired { .. }
        | Error::ProviderResponse { status_code: 400..=499, .. } => {
            Some(CompanionRejection::IssueChangeRefused)
        }
        _ => None,
    }
}

fn unconfirmed(error: Error) -> Error {
    let cause = match &error {
        Error::Dispatch { phase: DispatchPhase::PreSend, .. }
        | Error::MissingCredential { .. }
        | Error::Companion { .. } => return error,
        Error::Dispatch { source, .. } => source.as_ref(),
        other => other,
    };
    let reason = match refusal(cause) {
        Some(reason) => reason,
        None => CompanionRejection::OutcomeUnknown,
    };
    tracing::warn!(code = error.code(), "an issue change failed");
    rejected(reason)
}

fn forge_transitions(
    repository: &CachedRepository,
    issue: &ProviderIssue,
) -> Vec<CompanionIssueMove> {
    ProviderIssueTransition::offered(repository.kind)
        .iter()
        .filter(|transition| transition.resulting_state() != issue.state)
        .map(|transition| CompanionIssueMove {
            id: transition.id().to_owned(),
            name: transition.id().to_owned(),
        })
        .collect()
}

fn comment_of(body: &str) -> Result<String> {
    let body = required(body)?;
    if body.len() > MAX_COMMENT_BYTES {
        return Err(rejected(CompanionRejection::IssueCommentTooLong));
    }
    Ok(body)
}

impl CompanionHost {
    fn issue_desk(&self) -> IssueDesk {
        IssueDesk {
            session: Arc::clone(&self.session),
            providers: Arc::clone(&self.providers),
            refreshes: Arc::clone(&self.refreshes),
        }
    }

    pub(super) async fn issues(&self, query: CompanionIssueQuery) -> Result<CompanionReply> {
        let repository = self.repository(&query.repository)?;
        let desk = self.issue_desk();
        let forge = desk.forge(&repository).await?;
        let trackers = desk.trackers(&repository).await?;
        let tracked = !query.closed && !trackers.bindings.is_empty();
        let state =
            if query.closed { ProviderIssueState::Closed } else { ProviderIssueState::Open };
        let scope = if query.mine { IssueScope::Assigned } else { IssueScope::Open };
        let mut problem = false;
        let prefix = refresh_prefix(&repository.id);
        let forge_turn = format!("{prefix}forge/{}", query.closed);
        let tracker_turn = format!("{prefix}tracker/{}", query.mine);
        if query.refresh {
            if let Some(forge) = &forge {
                match self.refreshes.turn(&forge_turn).await {
                    Claim::Turn(turn) => {
                        let target = forge.repository.clone();
                        let refreshed =
                            refresh_provider_issue_page(&self.providers, target, None, state).await;
                        let failed = refreshed.is_err();
                        match refreshed {
                            Ok(refreshed) => {
                                if let Some(error) = refreshed.cache_fault {
                                    tracing::warn!(code = error.code(), "issues were not stored");
                                }
                            }
                            Err(error) => {
                                tracing::warn!(
                                    code = error.code(),
                                    "a phone could not refresh issues"
                                );
                            }
                        }
                        turn.finish(failed);
                    }
                    Claim::Spent => problem = true,
                    Claim::Recent => {}
                }
            }
            if tracked {
                match self.refreshes.turn(&tracker_turn).await {
                    Claim::Turn(turn) => {
                        let listed = trackers
                            .intake
                            .list(
                                &trackers.path,
                                scope,
                                &IssueCursor::new(),
                                trackers.bindings.clone(),
                            )
                            .await;
                        let failed = match listed {
                            Ok(listing) => !listing.failures.is_empty(),
                            Err(error) => {
                                tracing::warn!(
                                    code = error.code(),
                                    "a phone could not refresh a tracker"
                                );
                                true
                            }
                        };
                        turn.finish(failed);
                    }
                    Claim::Spent => problem = true,
                    Claim::Recent => {}
                }
            }
        }
        if forge.is_some() {
            problem |= self.refreshes.troubled(&forge_turn, LIST_PATIENCE, None).await;
        }
        if tracked {
            problem |= self.refreshes.troubled(&tracker_turn, LIST_PATIENCE, None).await;
        }
        let mut never_loaded = false;
        let mut rows = Vec::new();
        let mut more_at_source = false;
        if let Some(forge) = &forge {
            let path = repository.path.clone();
            match cached_provider_issue_page(&self.providers, path, None, state).await? {
                Some((_, page, _)) => {
                    let login = match query.mine {
                        true => Some(self.login_of(&forge.account).await?),
                        false => None,
                    };
                    let kept = page.items.iter().filter(|issue| {
                        login.as_ref().is_none_or(|login| {
                            issue.assignees.iter().any(|name| name.eq_ignore_ascii_case(login))
                        })
                    });
                    rows.extend(kept.map(forge_row));
                    more_at_source |= page.next_cursor.is_some();
                }
                None if self.refreshes.tried(&forge_turn).await => problem = true,
                None => never_loaded = true,
            }
        }
        if tracked {
            let listed = trackers
                .intake
                .cached_list(&trackers.path, scope, &IssueCursor::new(), trackers.bindings.clone())
                .await?;
            match listed {
                Some(listing) => {
                    rows.extend(listing.issues.iter().map(tracker_row));
                    more_at_source |= !listing.cursor.is_empty();
                }
                None if self.refreshes.tried(&tracker_turn).await => problem = true,
                None => never_loaded = true,
            }
        }
        let search = text(&query.search).to_lowercase();
        rows.retain(|row| found_by(row, &search));
        rows.sort_by_key(|row| Reverse(row.updated_at_seconds));
        let total = rows.len();
        let start = usize::try_from(query.from).map_or(total, |from| from.min(total));
        let end = total.min(start.saturating_add(ISSUE_PAGE));
        let issues = rows.into_iter().take(end).skip(start).collect();
        Ok(CompanionReply::Issues {
            issues: CompanionIssueList {
                issues,
                total,
                next: u32::try_from(end).ok().filter(|_| end < total),
                more_at_source,
                never_loaded,
                offers_closed: forge.is_some(),
                problem,
            },
        })
    }

    pub(super) async fn issue(
        &self,
        device: &DeviceId,
        repository: &str,
        tracker: Option<String>,
        key: &str,
    ) -> Result<CompanionReply> {
        let may_write =
            self.require(device)?.capabilities.contains(&CompanionCapability::WriteIssues);
        let repository = self.repository(repository)?;
        if !self.refreshes.admit().await {
            return Err(rejected(CompanionRejection::IssueTrackerBusy));
        }
        let issue = match self.issue_desk().found_issue(&repository, tracker, key).await? {
            Found::Forge { repository, issue, .. } => {
                let details = issue.details.as_ref();
                let held = details.and_then(|details| details.comments.as_deref());
                let (comments, cut) = match held {
                    Some(held) => shown_comments(held)?,
                    None => (Vec::new(), true),
                };
                let moves = match may_write {
                    true => forge_transitions(&repository, &issue),
                    false => Vec::new(),
                };
                CompanionIssue {
                    row: forge_row(&issue),
                    author: Some(text(&issue.author)),
                    description: issue.description.as_deref().map(description_passage),
                    comments,
                    missing_comments: cut || details.is_some_and(|details| details.partial),
                    can_comment: true,
                    move_count: moves.len(),
                    moves,
                }
            }
            Found::Tracker { service, connection, issue, .. } => {
                let details = issue.details.as_ref();
                let held = details.and_then(|details| details.comments.as_deref());
                let (comments, cut) = match held {
                    Some(held) => shown_comments(held)?,
                    None => (Vec::new(), true),
                };
                let (moves, move_count) = match may_write {
                    true => self.tracker_moves(&service, *connection, &issue.issue_id).await,
                    false => (Vec::new(), 0),
                };
                CompanionIssue {
                    row: tracker_row(&issue),
                    author: issue.reporter.as_ref().map(|reporter| {
                        text(reporter.name.as_ref().map_or(&reporter.login, |name| name))
                    }),
                    description: details
                        .and_then(|details| details.description.as_deref())
                        .or(issue.description_excerpt.as_deref())
                        .map(description_passage),
                    comments,
                    missing_comments: cut || details.is_some_and(|details| details.partial),
                    can_comment: true,
                    moves,
                    move_count,
                }
            }
        };
        Ok(CompanionReply::Issue { issue })
    }

    pub(super) async fn write_issue(
        &self,
        write: CompanionIssueWrite,
        right: Right,
    ) -> Result<Work> {
        let repository = self.repository(&write.repository)?;
        let change = match write.change {
            CompanionIssueChange::Comment { body } => {
                CompanionIssueChange::Comment { body: comment_of(&body)? }
            }
            change @ CompanionIssueChange::Move { .. } => change,
        };
        let desk = self.issue_desk();
        Ok(Box::pin(async move {
            let found = desk.found_issue(&repository, write.tracker, &write.key).await?;
            let moved = matches!(change, CompanionIssueChange::Move { .. });
            desk.change(found, change, right).await?;
            if moved {
                desk.refreshes.forget(&refresh_prefix(&repository.id)).await;
            }
            Ok(())
        }))
    }

    async fn tracker_moves(
        &self,
        service: &TrackerService,
        connection: TrackerConnection,
        key: &str,
    ) -> (Vec<CompanionIssueMove>, usize) {
        match service.issue_transitions(connection, key.to_owned()).await {
            Ok(offered) => {
                let count = offered.len();
                let moves = offered
                    .into_iter()
                    .take(MAX_ISSUE_MOVES)
                    .map(|transition| CompanionIssueMove {
                        name: text(&transition.name),
                        id: transition.id,
                    })
                    .collect();
                (moves, count)
            }
            Err(error) => {
                tracing::warn!(code = error.code(), "the states of an issue were not read");
                (Vec::new(), 0)
            }
        }
    }

    async fn login_of(&self, account: &str) -> Result<String> {
        self.providers
            .provider()
            .accounts()
            .await?
            .accounts
            .into_iter()
            .find(|view| view.provider_account_id == account)
            .map(|view| view.login)
            .ok_or_else(|| rejected(CompanionRejection::HostUnavailable))
    }
}

impl IssueDesk {
    async fn change(&self, found: Found, change: CompanionIssueChange, right: Right) -> Result<()> {
        match (found, change) {
            (Found::Forge { repository, number, .. }, CompanionIssueChange::Comment { body }) => {
                right.require()?;
                sendable(
                    &self.providers,
                    &repository.repository.connection_id,
                    &[&body],
                    CompanionRejection::IssueChangeRefused,
                )
                .await?;
                let request =
                    ProviderIssueCommentRequest { repository: repository.repository, number, body };
                let outcome = post_provider_issue_comment(&self.providers, request)
                    .await
                    .map_err(unconfirmed)?;
                match outcome {
                    ProviderIssueCommentOutcome::Posted { .. } => Ok(()),
                    ProviderIssueCommentOutcome::Uncertain { .. } => {
                        Err(rejected(CompanionRejection::OutcomeUnknown))
                    }
                }
            }
            (Found::Forge { repository, number, issue }, CompanionIssueChange::Move { id }) => {
                if !forge_transitions(&repository, &issue).iter().any(|offered| offered.id == id) {
                    return Err(rejected(CompanionRejection::StateChanged));
                }
                right.require()?;
                let provider = self.providers.provider().as_ref();
                let CachedRepository { repository: target, account, .. } = *repository;
                let remote_id = target.remote_id.clone();
                let listed = match issue.state {
                    ProviderRequestState::Open => ProviderIssueState::Open,
                    ProviderRequestState::Closed
                    | ProviderRequestState::Merged
                    | ProviderRequestState::Locked => ProviderIssueState::Closed,
                };
                transition_provider_issue_impl(provider, target, number, &id)
                    .await
                    .map_err(unconfirmed)?;
                let dropped = drop_cached_provider_issue(
                    &self.providers,
                    &account,
                    &remote_id,
                    listed,
                    number,
                )
                .await;
                if let Err(error) = dropped {
                    tracing::warn!(code = error.code(), "a stored issue list was kept");
                }
                Ok(())
            }
            (
                Found::Tracker { trackers, service, connection, issue },
                CompanionIssueChange::Comment { body },
            ) => {
                let key = issue.issue_id;
                right.require()?;
                let TrackerConnection { connection_id: id, source, .. } = *connection;
                let written = match source {
                    TrackerSource::Jira => trackers
                        .intake
                        .jira(
                            &trackers.path,
                            &id,
                            &key,
                            JiraIssueAction::Comment(body),
                            trackers.bindings,
                        )
                        .await
                        .map(drop),
                    TrackerSource::YouTrack => tracker_write_impl(
                        &service,
                        &id,
                        TrackerWrite::Comment { issue_id: key, body },
                    )
                    .await
                    .map(drop),
                };
                written.map_err(unconfirmed)
            }
            (
                Found::Tracker { trackers, service, connection, issue },
                CompanionIssueChange::Move { id },
            ) => {
                let key = issue.issue_id;
                let offered = service.issue_transitions((*connection).clone(), key.clone()).await?;
                if !offered.iter().any(|transition| transition.id == id) {
                    return Err(rejected(CompanionRejection::StateChanged));
                }
                let prefix = issue_prefix(&key)?.to_owned();
                let moved = key.clone();
                right.require()?;
                service
                    .issue_transition((*connection).clone(), key, id)
                    .await
                    .map_err(unconfirmed)?;
                let dropped = trackers
                    .intake
                    .drop_cached_tracker_issue(&trackers.path, &connection, &prefix, &moved)
                    .await;
                if let Err(error) = dropped {
                    tracing::warn!(code = error.code(), "a stored issue list was kept");
                }
                Ok(())
            }
        }
    }

    async fn found_issue(
        &self,
        repository: &OpenRepository,
        tracker: Option<String>,
        key: &str,
    ) -> Result<Found> {
        let unknown = || rejected(CompanionRejection::IssueUnknown);
        let Some(tracker_id) = tracker else {
            let number = key
                .strip_prefix(PROVIDER_ISSUE_PREFIX)
                .and_then(|number| number.parse::<u64>().ok())
                .ok_or_else(|| rejected(CompanionRejection::MalformedRequest))?;
            let linked = self.forge(repository).await?.ok_or_else(unknown)?;
            let provider = self.providers.provider().as_ref();
            let target = linked.repository.clone();
            let issue = get_provider_issue_impl(provider, target, number, &|_| Ok(())).await?;
            return Ok(Found::Forge {
                repository: Box::new(linked),
                number,
                issue: Box::new(issue),
            });
        };
        let trackers = self.trackers(repository).await?;
        let prefix = issue_prefix(key).map_err(|_| unknown())?;
        let connection_id = trackers
            .bindings
            .iter()
            .find(|binding| {
                opaque(&binding.connection_id) == tracker_id
                    && binding.prefixes.iter().any(|known| known == prefix)
            })
            .map(|binding| binding.connection_id.clone())
            .ok_or_else(unknown)?;
        let service = TrackerService::new(self.session.store());
        let connection = list_connections_impl(&service)
            .await?
            .into_iter()
            .find(|connection| connection.connection_id == connection_id)
            .ok_or_else(unknown)?;
        let outcome = trackers
            .intake
            .preview(&trackers.path, &connection_id, key, trackers.bindings.clone())
            .await?;
        match outcome {
            TrackerIssueOutcome::Found { issue } => Ok(Found::Tracker {
                trackers: Box::new(trackers),
                service: Box::new(service),
                connection: Box::new(connection),
                issue,
            }),
            TrackerIssueOutcome::NotFound { .. } => Err(unknown()),
            TrackerIssueOutcome::SignInRequired { .. }
            | TrackerIssueOutcome::Unavailable { .. } => {
                Err(rejected(CompanionRejection::IssueTrackerUnavailable))
            }
        }
    }

    async fn forge(&self, repository: &OpenRepository) -> Result<Option<CachedRepository>> {
        self.providers.provider().restore_once().await?;
        let source = RepositorySource::Local(repository.path.clone());
        cached_repository(&self.providers, &source).await
    }

    async fn trackers(&self, repository: &OpenRepository) -> Result<Trackers> {
        let path = repository
            .path
            .to_str()
            .ok_or_else(|| rejected(CompanionRejection::HostUnavailable))?
            .to_owned();
        let sources = self
            .session
            .read(repository.path.clone(), ReadOperation::IssuePrefixSources {})
            .await
            .and_then(ReadResult::into_issue_prefix_sources)?;
        let intake = IssueIntake::new(self.session.store());
        let bindings = read_tracker_bindings(&intake, &path, sources).await?;
        Ok(Trackers { path, intake, bindings })
    }
}
