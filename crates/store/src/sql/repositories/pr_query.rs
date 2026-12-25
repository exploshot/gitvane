use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use shared_errors::{Error, Result};
use shared_types::check_outcome::CheckOutcome;
use shared_types::pr_query::PrQueryRangeField;
use shared_types::pr_query::repository_matches_pattern;
use shared_types::{PR_QUERY_EMPTY_GROUP, PrQuery, PrQueryReview};

use crate::engine::Snapshot;
use crate::sql::db_models::{PullRequestFilterView, StoredPullRequest};
use crate::sql::filter::stored_pull_request_state;
use crate::sql::limits::PULL_REQUEST_LIST_LIMIT;
use crate::sql::presets::CURRENT_ACCOUNT_IDENTITY;
use crate::sql::provider_account_teams;
use crate::sql::pull_request_inbox::draft_states;
use crate::sql::records::{
    ProviderRepositoryRecord, PullRequestRecord, deserialize_labels,
    deserialize_pull_request_display, fold_login,
};
use crate::sql::repositories::{
    provider_account, provider_repository, pull_request, pull_request_reviewer, repository,
    repository_provider_link,
};
use crate::sql::stack_group;
use crate::sql::types::{
    PullRequestReviewDecision, PullRequestReviewerKind, PullRequestReviewerState, PullRequestState,
    RecordId,
};

const LABEL_ENCODE_FAILURE: &str = "pull request label filter could not be encoded";
const NOT_A_RANGE: &str = "pull request query clause is not a range";
const PAGE_LIMIT_UNREPRESENTABLE: &str = "pull request list limit is unrepresentable as usize";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedPrViewMatches {
    pub pull_requests: Vec<PullRequestRecord>,
    pub repositories: Vec<SavedPrViewRepository>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedPrViewRepository {
    pub remote_id: String,
    pub full_path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SavedPrViewMatchCount {
    pub matched: i64,
    pub truncated: bool,
}

const SUBMITTED_REVIEW_STATES: [PullRequestReviewerState; 3] = [
    PullRequestReviewerState::Commented,
    PullRequestReviewerState::Approved,
    PullRequestReviewerState::ChangesRequested,
];
const APPROVED_REVIEW_STATES: [PullRequestReviewerState; 1] = [PullRequestReviewerState::Approved];
const ANY_REVIEW_STATES: [PullRequestReviewerState; 6] = [
    PullRequestReviewerState::Requested,
    PullRequestReviewerState::Pending,
    PullRequestReviewerState::Commented,
    PullRequestReviewerState::Approved,
    PullRequestReviewerState::ChangesRequested,
    PullRequestReviewerState::Dismissed,
];
const OUTSTANDING_REVIEW_STATES: [PullRequestReviewerState; 2] =
    [PullRequestReviewerState::Requested, PullRequestReviewerState::Pending];

type LocalBranches = BTreeMap<RecordId, BTreeSet<String>>;

pub(crate) struct QueryEvaluator<'a> {
    snapshot: &'a Snapshot,
    local_branches: OnceCell<LocalBranches>,
    siblings: RefCell<BTreeMap<RecordId, Rc<Vec<PullRequestFilterView>>>>,
    account_logins: OnceCell<BTreeMap<RecordId, Option<String>>>,
    drafts: OnceCell<BTreeMap<RecordId, bool>>,
    stored: RefCell<Option<Rc<StoredPullRequest>>>,
}

fn loaded<T>(cell: &OnceCell<T>, load: impl FnOnce() -> Result<T>) -> Result<&T> {
    if let Some(value) = cell.get() {
        return Ok(value);
    }
    let value = load()?;
    Ok(cell.get_or_init(|| value))
}

impl<'a> QueryEvaluator<'a> {
    pub(crate) fn new(snapshot: &'a Snapshot) -> Self {
        Self {
            snapshot,
            local_branches: OnceCell::new(),
            siblings: RefCell::new(BTreeMap::new()),
            account_logins: OnceCell::new(),
            drafts: OnceCell::new(),
            stored: RefCell::new(None),
        }
    }

    pub(crate) fn matches(
        &self,
        repository: &ProviderRepositoryRecord,
        pull_request: &PullRequestFilterView,
        query: &PrQuery,
    ) -> Result<bool> {
        self.evaluate(repository, pull_request, query)
    }

    fn siblings_of(&self, repository_id: &RecordId) -> Result<Rc<Vec<PullRequestFilterView>>> {
        if let Some(cached) = self.siblings.borrow().get(repository_id) {
            return Ok(Rc::clone(cached));
        }
        let loaded = Rc::new(pull_request::filter_views_for_provider_repository(
            self.snapshot,
            repository_id,
        )?);
        self.siblings.borrow_mut().insert(repository_id.clone(), Rc::clone(&loaded));
        Ok(loaded)
    }

    fn stored_of(&self, pull_request: &PullRequestFilterView) -> Result<Rc<StoredPullRequest>> {
        if let Some(cached) =
            self.stored.borrow().as_ref().filter(|stored| stored.id == pull_request.id)
        {
            return Ok(Rc::clone(cached));
        }
        let loaded = Rc::new(pull_request::indexed(self.snapshot, &pull_request.id)?);
        *self.stored.borrow_mut() = Some(Rc::clone(&loaded));
        Ok(loaded)
    }

    fn evaluate(
        &self,
        repository: &ProviderRepositoryRecord,
        pull_request: &PullRequestFilterView,
        query: &PrQuery,
    ) -> Result<bool> {
        match query {
            PrQuery::And(children) => self.group(repository, pull_request, children, true),
            PrQuery::Or(children) => self.group(repository, pull_request, children, false),
            PrQuery::Not(inner) => Ok(!self.evaluate(repository, pull_request, inner)?),
            PrQuery::Anything => Ok(true),
            PrQuery::Author(login) => self.authored_by(repository, pull_request, login),
            PrQuery::State(state) => Ok(pull_request.state == stored_pull_request_state(state)),
            PrQuery::Label(label) => {
                let needle = json_needle(label)?.to_lowercase();
                Ok(pull_request
                    .labels_json
                    .as_ref()
                    .is_some_and(|labels| labels.to_lowercase().contains(&needle)))
            }
            PrQuery::RepoPattern(text) => {
                Ok(repository_matches_pattern(&repository.display_name, text))
            }
            PrQuery::RepoIdEquals(text) => Ok(repository.id.as_str().eq_ignore_ascii_case(text)),
            PrQuery::TitleContains(text) => {
                Ok(pull_request.title.to_lowercase().contains(&text.to_lowercase()))
            }
            PrQuery::HeadOidEquals(text) => {
                Ok(pull_request.head_oid.as_str().eq_ignore_ascii_case(text))
            }
            PrQuery::ReviewRequested(login) => {
                self.review_requested(repository, pull_request, login)
            }
            PrQuery::TeamReviewRequested(team) if team == CURRENT_ACCOUNT_IDENTITY => {
                self.viewer_team_requested(repository, pull_request)
            }
            PrQuery::TeamReviewRequested(team) => Ok(self
                .requested_teams(pull_request)?
                .iter()
                .any(|held| fold_login(held) == fold_login(team))),
            PrQuery::ReviewedBy(login) => {
                self.reviewer_in(repository, pull_request, login, &SUBMITTED_REVIEW_STATES)
            }
            PrQuery::ApprovedBy(login) => {
                self.reviewer_in(repository, pull_request, login, &APPROVED_REVIEW_STATES)
            }
            PrQuery::Assignee(login) => self.assigned_to(repository, pull_request, login),
            PrQuery::Involves(login) => Ok(self.authored_by(repository, pull_request, login)?
                || self.assigned_to(repository, pull_request, login)?
                || self.reviewer_in(repository, pull_request, login, &ANY_REVIEW_STATES)?),
            PrQuery::CiStatus(status) => {
                Ok(pull_request.ci_status.as_ref().is_some_and(|stored| {
                    *stored == status.to_ascii_lowercase()
                        || (CheckOutcome::of(status) == CheckOutcome::Failed
                            && CheckOutcome::of(stored) == CheckOutcome::Cancelled)
                }))
            }
            PrQuery::HasConflict(value) => Ok(pull_request.has_conflict == Some(*value)),
            PrQuery::IsStacked(value) => Ok(pull_request.is_stacked == Some(*value)),
            PrQuery::IsDraft(value) => {
                Ok(self.drafts()?.get(&pull_request.id).is_some_and(|stored| stored == value))
            }
            PrQuery::StackedOnMyBranches(login) => {
                let Some(base) = pull_request.base_ref_name.as_deref() else {
                    return Ok(false);
                };
                self.stacked_on(repository, pull_request, login, base)
            }
            PrQuery::HeadBranch(name) => Ok(pull_request
                .head_ref_name
                .as_deref()
                .is_some_and(|held| held.eq_ignore_ascii_case(name))),
            PrQuery::BaseBranch(name) => Ok(pull_request
                .base_ref_name
                .as_deref()
                .is_some_and(|held| held.eq_ignore_ascii_case(name))),
            PrQuery::Review(review) => Ok(review_matches(*review, pull_request.review_decision)),
            PrQuery::HasAssignee(value) => {
                has_entries(pull_request.assignees_json.as_deref(), *value)
            }
            PrQuery::HasLabel(value) => has_entries(pull_request.labels_json.as_deref(), *value),
            PrQuery::Created(_)
            | PrQuery::Updated(_)
            | PrQuery::Merged(_)
            | PrQuery::Closed(_)
            | PrQuery::Comments(_) => self.in_range(pull_request, query),
        }
    }

    fn in_range(&self, pull_request: &PullRequestFilterView, query: &PrQuery) -> Result<bool> {
        let (field, range) =
            query.ranged().ok_or_else(|| Error::Validation { reason: NOT_A_RANGE.to_string() })?;
        let value = match field {
            PrQueryRangeField::Created => self.stored_of(pull_request)?.created_at,
            PrQueryRangeField::Updated => pull_request.provider_updated_at,
            PrQueryRangeField::Merged if pull_request.state != PullRequestState::Merged => None,
            PrQueryRangeField::Merged | PrQueryRangeField::Closed => {
                self.stored_of(pull_request)?.closed_at
            }
            PrQueryRangeField::Comments => {
                match self.stored_of(pull_request)?.display_json.as_deref() {
                    Some(raw) => deserialize_pull_request_display(raw)?.comment_count,
                    None => None,
                }
            }
        };
        Ok(value.is_some_and(|value| range.contains(value)))
    }

    fn group(
        &self,
        repository: &ProviderRepositoryRecord,
        pull_request: &PullRequestFilterView,
        children: &[PrQuery],
        all: bool,
    ) -> Result<bool> {
        if children.is_empty() {
            return Err(Error::Validation { reason: PR_QUERY_EMPTY_GROUP.to_string() });
        }
        for child in children {
            if self.evaluate(repository, pull_request, child)? != all {
                return Ok(!all);
            }
        }
        Ok(all)
    }

    fn drafts(&self) -> Result<&BTreeMap<RecordId, bool>> {
        loaded(&self.drafts, || draft_states(self.snapshot))
    }

    fn local_branches(&self) -> Result<&LocalBranches> {
        loaded(&self.local_branches, || local_stack_branches(self.snapshot))
    }

    fn account_login(&self, repository: &ProviderRepositoryRecord) -> Result<Option<String>> {
        let logins = loaded(&self.account_logins, || {
            Ok(provider_account::list(self.snapshot)?
                .into_iter()
                .map(|account| (account.id, account.login))
                .collect())
        })?;
        Ok(logins.get(&repository.provider_account_id).cloned().flatten())
    }

    fn target_login(
        &self,
        repository: &ProviderRepositoryRecord,
        login: &str,
    ) -> Result<Option<String>> {
        if login == CURRENT_ACCOUNT_IDENTITY {
            self.account_login(repository)
        } else {
            Ok(Some(fold_login(login)))
        }
    }

    fn authored_by(
        &self,
        repository: &ProviderRepositoryRecord,
        pull_request: &PullRequestFilterView,
        login: &str,
    ) -> Result<bool> {
        let target = self.target_login(repository, login)?;
        Ok(match (pull_request.author.as_deref(), target) {
            (Some(author), Some(target)) => fold_login(author) == target,
            _ => false,
        })
    }

    fn assigned_to(
        &self,
        repository: &ProviderRepositoryRecord,
        pull_request: &PullRequestFilterView,
        login: &str,
    ) -> Result<bool> {
        let Some(assignees) = pull_request.assignees_json.as_deref() else {
            return Ok(false);
        };
        match self.target_login(repository, login)? {
            Some(target) => Ok(assignees.to_ascii_lowercase().contains(&json_needle(&target)?)),
            None => Ok(false),
        }
    }

    fn reviewer_in(
        &self,
        repository: &ProviderRepositoryRecord,
        pull_request: &PullRequestFilterView,
        login: &str,
        states: &[PullRequestReviewerState],
    ) -> Result<bool> {
        let Some(target) = self.target_login(repository, login)? else {
            return Ok(false);
        };
        Ok(pull_request_reviewer::recorded_for_pull_request(self.snapshot, &pull_request.id)?
            .iter()
            .any(|reviewer| {
                reviewer.kind == PullRequestReviewerKind::User
                    && states.contains(&reviewer.state)
                    && fold_login(&reviewer.login) == target
            }))
    }

    fn review_requested(
        &self,
        repository: &ProviderRepositoryRecord,
        pull_request: &PullRequestFilterView,
        login: &str,
    ) -> Result<bool> {
        let current = login == CURRENT_ACCOUNT_IDENTITY;
        let target = self.target_login(repository, login)?;
        if self.reviewer_in(repository, pull_request, login, &OUTSTANDING_REVIEW_STATES)? {
            return Ok(true);
        }
        if !current && self.account_login(repository)? != target {
            return Ok(false);
        }
        self.viewer_team_requested(repository, pull_request)
    }

    fn requested_teams(&self, pull_request: &PullRequestFilterView) -> Result<Vec<String>> {
        Ok(pull_request_reviewer::recorded_for_pull_request(self.snapshot, &pull_request.id)?
            .into_iter()
            .filter(|reviewer| {
                reviewer.kind == PullRequestReviewerKind::Team
                    && OUTSTANDING_REVIEW_STATES.contains(&reviewer.state)
            })
            .map(|reviewer| reviewer.login)
            .collect())
    }

    fn viewer_team_requested(
        &self,
        repository: &ProviderRepositoryRecord,
        pull_request: &PullRequestFilterView,
    ) -> Result<bool> {
        let organizations = provider_account_teams::team_organizations(&repository.full_path);
        for team in self.requested_teams(pull_request)? {
            for organization in &organizations {
                if provider_account_teams::has_team(
                    self.snapshot,
                    &repository.provider_account_id,
                    organization,
                    &team,
                )? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn stacked_on(
        &self,
        repository: &ProviderRepositoryRecord,
        pull_request: &PullRequestFilterView,
        login: &str,
        base: &str,
    ) -> Result<bool> {
        let current = login == CURRENT_ACCOUNT_IDENTITY;
        if let Some(target) = self.target_login(repository, login)? {
            let siblings = self.siblings_of(&repository.id)?;
            let on_open_parent = siblings.iter().any(|parent| {
                parent.id != pull_request.id
                    && parent.state == PullRequestState::Open
                    && parent.head_ref_name.as_deref() == Some(base)
                    && parent.author.as_ref().is_some_and(|author| fold_login(author) == target)
            });
            if on_open_parent {
                return Ok(true);
            }
        }
        Ok(current
            && self
                .local_branches()?
                .get(&repository.id)
                .is_some_and(|branches| branches.contains(base)))
    }
}

fn review_matches(review: PrQueryReview, decision: Option<PullRequestReviewDecision>) -> bool {
    match review {
        PrQueryReview::None => decision.is_none(),
        PrQueryReview::Required => decision == Some(PullRequestReviewDecision::ReviewRequired),
        PrQueryReview::Approved => decision == Some(PullRequestReviewDecision::Approved),
        PrQueryReview::ChangesRequested => {
            decision == Some(PullRequestReviewDecision::ChangesRequested)
        }
    }
}

fn has_entries(raw: Option<&str>, expected: bool) -> Result<bool> {
    match raw {
        Some(raw) => Ok(deserialize_labels(raw)?.is_empty() != expected),
        None => Ok(false),
    }
}

fn local_stack_branches(snapshot: &Snapshot) -> Result<BTreeMap<RecordId, BTreeSet<String>>> {
    let by_identity = stack_group::branches_by_repository_identity(snapshot)?;
    let mut branches: BTreeMap<RecordId, BTreeSet<String>> = BTreeMap::new();
    for local in repository::list(snapshot)? {
        let Some(stack_branches) = by_identity.get(local.canonical_git_dir.as_str()) else {
            continue;
        };
        if let Some(link) = repository_provider_link::find_by_local_repository(snapshot, &local.id)?
        {
            branches
                .entry(link.provider_repository_id)
                .or_default()
                .extend(stack_branches.iter().cloned());
        }
    }
    Ok(branches)
}

fn json_needle(value: &str) -> Result<String> {
    serde_json::to_string(value)
        .map_err(|error| Error::Validation { reason: format!("{LABEL_ENCODE_FAILURE}: {error}") })
}

pub(crate) fn list_matching_scoped(
    snapshot: &Snapshot,
    scope: Option<&[RecordId]>,
    filter: &PrQuery,
) -> Result<SavedPrViewMatches> {
    filter.validated()?;
    if scope.is_some_and(<[RecordId]>::is_empty) {
        return Ok(SavedPrViewMatches {
            pull_requests: Vec::new(),
            repositories: Vec::new(),
            truncated: false,
        });
    }
    let limit = list_limit()?;
    let mut matched: Vec<(PullRequestFilterView, ProviderRepositoryRecord)> = Vec::new();
    visit_matching(snapshot, scope, filter, |stored, repository| {
        matched.push((stored.clone(), repository.clone()));
        Ok(())
    })?;
    matched.sort_by(|(left, _), (right, _)| {
        right.number.cmp(&left.number).then_with(|| right.id.cmp(&left.id))
    });
    let truncated = matched.len() > limit;
    matched.truncate(limit);
    let mut pull_requests = Vec::with_capacity(matched.len());
    let mut repositories = Vec::with_capacity(matched.len());
    for (stored, repository) in matched {
        pull_requests.push(pull_request::indexed(snapshot, &stored.id)?.into_record()?);
        repositories.push(SavedPrViewRepository {
            remote_id: repository.remote_repository_id,
            full_path: repository.full_path,
        });
    }
    Ok(SavedPrViewMatches { pull_requests, repositories, truncated })
}

pub(crate) fn count_matching_scoped(
    snapshot: &Snapshot,
    scope: Option<&[RecordId]>,
    filter: &PrQuery,
) -> Result<SavedPrViewMatchCount> {
    filter.validated()?;
    let limit = list_limit()?;
    let mut counted: usize = 0;
    if !scope.is_some_and(<[RecordId]>::is_empty) {
        visit_matching(snapshot, scope, filter, |_, _| {
            counted += 1;
            Ok(())
        })?;
    }
    let matched = i64::try_from(counted.min(limit))
        .map_err(|_| Error::Validation { reason: PAGE_LIMIT_UNREPRESENTABLE.to_string() })?;
    Ok(SavedPrViewMatchCount { matched, truncated: counted > limit })
}

fn list_limit() -> Result<usize> {
    usize::try_from(PULL_REQUEST_LIST_LIMIT)
        .map_err(|_| Error::Validation { reason: PAGE_LIMIT_UNREPRESENTABLE.to_string() })
}

fn visit_matching(
    snapshot: &Snapshot,
    scope: Option<&[RecordId]>,
    filter: &PrQuery,
    mut visit: impl FnMut(&PullRequestFilterView, &ProviderRepositoryRecord) -> Result<()>,
) -> Result<()> {
    let evaluator = QueryEvaluator::new(snapshot);
    for repository in provider_repository::list_active(snapshot)? {
        if scope.is_some_and(|accounts| !accounts.contains(&repository.provider_account_id)) {
            continue;
        }
        for stored in pull_request::filter_views_for_provider_repository(snapshot, &repository.id)?
        {
            if evaluator.matches(&repository, &stored, filter)? {
                visit(&stored, &repository)?;
            }
        }
    }
    Ok(())
}
