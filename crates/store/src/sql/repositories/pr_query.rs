use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use shared_errors::{Error, Result};
use shared_types::{PR_QUERY_EMPTY_GROUP, PrQuery};

use crate::engine::Snapshot;
use crate::sql::db_models::PullRequestFilterView;
use crate::sql::filter::stored_pull_request_state;
use crate::sql::limits::PULL_REQUEST_LIST_LIMIT;
use crate::sql::presets::CURRENT_ACCOUNT_IDENTITY;
use crate::sql::provider_account_teams;
use crate::sql::records::{ProviderRepositoryRecord, PullRequestRecord, fold_login};
use crate::sql::repositories::{
    provider_account, provider_repository, pull_request, pull_request_reviewer, repository,
    repository_provider_link,
};
use crate::sql::stack_group;
use crate::sql::types::{
    PullRequestReviewerKind, PullRequestReviewerState, PullRequestState, RecordId,
};

const LABEL_ENCODE_FAILURE: &str = "pull request label filter could not be encoded";
const PAGE_LIMIT_UNREPRESENTABLE: &str = "pull request list limit is unrepresentable as usize";
const FULL_PATH_SEPARATOR: char = '/';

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

pub(crate) struct QueryEvaluator<'a> {
    snapshot: &'a Snapshot,
    local_branches: BTreeMap<RecordId, BTreeSet<String>>,
    siblings: RefCell<BTreeMap<RecordId, Rc<Vec<PullRequestFilterView>>>>,
    account_logins: BTreeMap<RecordId, Option<String>>,
}

impl<'a> QueryEvaluator<'a> {
    pub(crate) fn new(snapshot: &'a Snapshot) -> Result<Self> {
        Ok(Self {
            snapshot,
            local_branches: local_stack_branches(snapshot)?,
            siblings: RefCell::new(BTreeMap::new()),
            account_logins: provider_account::list(snapshot)?
                .into_iter()
                .map(|account| (account.id, account.login))
                .collect(),
        })
    }

    pub(crate) fn matches(
        &self,
        repository: &ProviderRepositoryRecord,
        pull_request: &PullRequestFilterView,
        query: &PrQuery,
    ) -> Result<bool> {
        self.evaluate(repository, pull_request, query, true)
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

    fn evaluate(
        &self,
        repository: &ProviderRepositoryRecord,
        pull_request: &PullRequestFilterView,
        query: &PrQuery,
        positive: bool,
    ) -> Result<bool> {
        match query {
            PrQuery::And(children) => {
                self.group(repository, pull_request, children, positive, positive)
            }
            PrQuery::Or(children) => {
                self.group(repository, pull_request, children, positive, !positive)
            }
            PrQuery::Not(inner) => self.evaluate(repository, pull_request, inner, !positive),
            PrQuery::Author(name) => {
                Ok(two_valued(pull_request.author.as_ref().map(|author| author == name), positive))
            }
            PrQuery::State(state) => {
                Ok(polarity(pull_request.state == stored_pull_request_state(state), positive))
            }
            PrQuery::Label(label) => {
                let needle = json_needle(label)?;
                Ok(two_valued(
                    pull_request.labels_json.as_ref().map(|labels| labels.contains(&needle)),
                    positive,
                ))
            }
            PrQuery::RepoPattern(text) => {
                Ok(polarity(repository.display_name.contains(text.as_str()), positive))
            }
            PrQuery::RepoIdEquals(text) => {
                Ok(polarity(repository.id.as_str() == text.as_str(), positive))
            }
            PrQuery::TitleContains(text) => {
                Ok(polarity(pull_request.title.contains(text.as_str()), positive))
            }
            PrQuery::HeadOidEquals(text) => {
                Ok(polarity(pull_request.head_oid.as_str() == text.as_str(), positive))
            }
            PrQuery::ReviewRequested(login) => {
                Ok(polarity(self.review_requested(repository, pull_request, login)?, positive))
            }
            PrQuery::Assignee(login) => {
                let Some(assignees) = pull_request.assignees_json.as_ref() else {
                    return Ok(false);
                };
                let matched = match self.target_login(repository, login) {
                    Some(target) => assignees.to_ascii_lowercase().contains(&json_needle(&target)?),
                    None => false,
                };
                Ok(polarity(matched, positive))
            }
            PrQuery::CiStatus(status) => Ok(pull_request
                .ci_status
                .as_ref()
                .is_some_and(|stored| polarity(*stored == status.to_ascii_lowercase(), positive))),
            PrQuery::HasConflict(value) => Ok(pull_request
                .has_conflict
                .is_some_and(|stored| polarity(stored == *value, positive))),
            PrQuery::IsStacked(value) => Ok(pull_request
                .is_stacked
                .is_some_and(|stored| polarity(stored == *value, positive))),
            PrQuery::StackedOnMyBranches(login) => {
                let Some(base) = pull_request.base_ref_name.as_deref() else {
                    return Ok(false);
                };
                let matched = self.stacked_on(repository, pull_request, login, base)?;
                Ok(polarity(matched, positive))
            }
        }
    }

    fn group(
        &self,
        repository: &ProviderRepositoryRecord,
        pull_request: &PullRequestFilterView,
        children: &[PrQuery],
        positive: bool,
        all: bool,
    ) -> Result<bool> {
        if children.is_empty() {
            return Err(Error::Validation { reason: PR_QUERY_EMPTY_GROUP.to_string() });
        }
        for child in children {
            if self.evaluate(repository, pull_request, child, positive)? != all {
                return Ok(!all);
            }
        }
        Ok(all)
    }

    fn account_login(&self, repository: &ProviderRepositoryRecord) -> Option<String> {
        self.account_logins.get(&repository.provider_account_id).cloned().flatten()
    }

    fn target_login(&self, repository: &ProviderRepositoryRecord, login: &str) -> Option<String> {
        if login == CURRENT_ACCOUNT_IDENTITY {
            self.account_login(repository)
        } else {
            Some(fold_login(login))
        }
    }

    fn review_requested(
        &self,
        repository: &ProviderRepositoryRecord,
        pull_request: &PullRequestFilterView,
        login: &str,
    ) -> Result<bool> {
        let current = login == CURRENT_ACCOUNT_IDENTITY;
        let target = self.target_login(repository, login);
        let mut outstanding =
            pull_request_reviewer::recorded_for_pull_request(self.snapshot, &pull_request.id)?;
        outstanding.retain(|reviewer| {
            matches!(
                reviewer.state,
                PullRequestReviewerState::Requested | PullRequestReviewerState::Pending
            )
        });
        let user_requested = outstanding.iter().any(|reviewer| {
            reviewer.kind == PullRequestReviewerKind::User
                && target.as_deref() == Some(reviewer.login.as_str())
        });
        if user_requested || (!current && self.account_login(repository) != target) {
            return Ok(user_requested);
        }
        let lowered_path = repository.full_path.to_ascii_lowercase();
        let organizations: Vec<&str> = lowered_path
            .match_indices(FULL_PATH_SEPARATOR)
            .map(|(position, _)| &lowered_path[..position])
            .collect();
        for reviewer in &outstanding {
            if reviewer.kind != PullRequestReviewerKind::Team {
                continue;
            }
            for organization in &organizations {
                if provider_account_teams::has_team(
                    self.snapshot,
                    &repository.provider_account_id,
                    organization,
                    &reviewer.login,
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
        if let Some(target) = self.target_login(repository, login) {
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
                .local_branches
                .get(&repository.id)
                .is_some_and(|branches| branches.contains(base)))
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

fn two_valued(matched: Option<bool>, positive: bool) -> bool {
    match matched {
        Some(matched) => polarity(matched, positive),
        None => !positive,
    }
}

fn polarity(matched: bool, positive: bool) -> bool {
    matched == positive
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
    let evaluator = QueryEvaluator::new(snapshot)?;
    let repositories: BTreeMap<RecordId, ProviderRepositoryRecord> =
        provider_repository::list_active(snapshot)?
            .into_iter()
            .filter(|repository| {
                scope.is_none_or(|accounts| accounts.contains(&repository.provider_account_id))
            })
            .map(|repository| (repository.id.clone(), repository))
            .collect();
    pull_request::visit_views(snapshot, |stored| {
        match repositories.get(&stored.provider_repository_id) {
            Some(repository) if evaluator.matches(repository, &stored, filter)? => {
                visit(&stored, repository)
            }
            Some(_) | None => Ok(()),
        }
    })
}
