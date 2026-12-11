use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use sha2::{Digest, Sha256};
use shared_errors::{Error, MultiplanRejection, Result};
use shared_types::multiplan::{
    MultiplanAnalysis, MultiplanApproval, MultiplanCiStatus, MultiplanDependency,
    MultiplanDependencyKind, MultiplanGroup, MultiplanPr, MultiplanPrLiveState, MultiplanPrSource,
    MultiplanPrStatus, MultiplanRepository, MultiplanRepositoryState, MultiplanSize,
    MultiplanSnapshot, MultiplanVerifyOutcome, ProviderPrIdentity,
};
use store::{
    LocalDirectoryPath, PullRequestRecord, PullRequestState, PullRequestSyncScope,
    PullRequestSyncStatus, RecordId, SqlStore,
};

use crate::multiplan_actions::{
    checked_analysis, commit, commit_observing_heads, new_snapshot, save_new,
};
use crate::multiplan_questions::{add_scope_question, sync_closed_question};

const MAX_CANDIDATES: usize = 4_096;
const GROUP_LABEL: &str = "Pull requests";
const GROUP_ORDER: i64 = 0;
const INITIAL_STACK_POSITION: i64 = 0;
const PROVIDER_PR_UNAVAILABLE: MultiplanRepositoryState =
    MultiplanRepositoryState::NotOpenedLocally;

fn refused(reason: MultiplanRejection) -> Error {
    Error::Multiplan { reason }
}

fn provider_ci_status(status: Option<&str>) -> Result<MultiplanCiStatus> {
    match status {
        Some("success") => Ok(MultiplanCiStatus::Green),
        Some("failure" | "canceled") => Ok(MultiplanCiStatus::Red),
        Some(
            "created"
            | "waiting_for_resource"
            | "preparing"
            | "pending"
            | "running"
            | "expected"
            | "manual"
            | "scheduled",
        ) => Ok(MultiplanCiStatus::Running),
        None | Some("skipped") => Ok(MultiplanCiStatus::Unknown),
        Some(_) => Err(refused(MultiplanRejection::InvalidState)),
    }
}

pub(crate) fn stable_id(parts: &[&str]) -> String {
    let mut digest = Sha256::new();
    for part in parts {
        digest.update(part.len().to_be_bytes());
        digest.update(part.as_bytes());
    }
    format!("{:x}", digest.finalize())
}

pub(crate) fn group_id(snapshot: &MultiplanSnapshot) -> String {
    stable_id(&[&snapshot.multiplan.id, GROUP_LABEL])
}

pub(crate) fn ensure_group(snapshot: &mut MultiplanSnapshot) {
    let id = group_id(snapshot);
    if !snapshot.groups.iter().any(|group| group.id == id) {
        snapshot.groups.push(MultiplanGroup {
            id,
            multiplan_id: snapshot.multiplan.id.clone(),
            label: GROUP_LABEL.to_owned(),
            order: GROUP_ORDER,
        });
    }
}

pub(crate) fn included(snapshot: &MultiplanSnapshot, identity: &ProviderPrIdentity) -> bool {
    snapshot.prs.iter().any(|pr| matches!(&pr.source, MultiplanPrSource::Provider { identity: existing } if existing == identity))
}

async fn linked_full_path(store: &SqlStore, local_id: &RecordId) -> Result<Option<String>> {
    let Some(link) =
        store.find_repository_provider_link_by_local_repository(local_id.clone()).await?
    else {
        return Ok(None);
    };
    Ok(store
        .find_provider_repository(link.provider_repository_id)
        .await?
        .map(|provider_repository| provider_repository.full_path))
}

pub(crate) async fn repository_binding(
    store: &SqlStore,
    id: &RecordId,
    provider_full_path: Option<&str>,
) -> Result<(MultiplanRepository, MultiplanRepositoryState)> {
    let record = store.find_repository(id.clone()).await?;
    let git_directory = record.as_ref().map(|record| record.canonical_git_dir.as_str());
    let linked = match (provider_full_path, git_directory) {
        (None, Some(_)) => linked_full_path(store, id).await?,
        _ => None,
    };
    let repository = match (provider_full_path.or(linked.as_deref()), git_directory) {
        (Some(full_path), git_directory) => {
            MultiplanRepository::from_full_path(full_path, git_directory)?
        }
        (None, Some(git_directory)) => MultiplanRepository::from_git_directory(git_directory)?,
        (None, None) => return Err(refused(MultiplanRejection::RepositoryUnavailable)),
    };
    let state = match git_directory {
        None => MultiplanRepositoryState::NotOpenedLocally,
        Some(git_directory) => {
            match git_engine::git_directory_unavailable_reason(Path::new(git_directory)) {
                Some(reason) => MultiplanRepositoryState::Unavailable { reason },
                None => MultiplanRepositoryState::Available,
            }
        }
    };
    Ok((repository, state))
}

async fn provider_candidate(
    store: &SqlStore,
    snapshot: &MultiplanSnapshot,
    repository: &store::ProviderRepositoryRecord,
    pr: &store::PullRequestRecord,
) -> Result<MultiplanPr> {
    let repository_id = match store
        .find_repository_provider_link_by_provider_repository(repository.id.clone())
        .await?
    {
        Some(link) => link.local_repository_id,
        None => repository.id.clone(),
    };
    let identity = provider_identity(repository, pr);
    let (multiplan_repository, repository_state) =
        repository_binding(store, &repository_id, Some(&repository.full_path)).await?;
    Ok(MultiplanPr {
        id: stable_id(&[
            &snapshot.multiplan.id,
            &identity.provider_account_id,
            &identity.repository_remote_id,
            &identity.remote_pull_request_id,
        ]),
        multiplan_id: snapshot.multiplan.id.clone(),
        key: format!("{}#{}", repository.full_path, pr.number),
        source: MultiplanPrSource::Provider { identity },
        repository: multiplan_repository,
        repository_state,
        repository_id: repository_id.as_str().to_owned(),
        group_id: group_id(snapshot),
        title: pr.title.clone(),
        stack_id: None,
        stack_position: None,
        status: MultiplanPrStatus::WaitsYou,
        ci: provider_ci_status(pr.facts.ci_status.as_deref())?,
        live_state: None,
        content_hash: String::new(),
        steps: Vec::new(),
        verify_checks: Vec::new(),
        size: MultiplanSize::M,
        estimated_minutes: None,
        updated_at_ms: snapshot.multiplan.updated_at_ms,
    })
}

async fn rebind_linked_repository(
    store: &SqlStore,
    repository: &store::ProviderRepositoryRecord,
    pr: &mut MultiplanPr,
    repository_ids: &mut Vec<String>,
) -> Result<Option<String>> {
    if pr.repository_id != repository.id.as_str() {
        return Ok(None);
    }
    match store.find_repository_provider_link_by_provider_repository(repository.id.clone()).await? {
        Some(link) => {
            (pr.repository, pr.repository_state) =
                repository_binding(store, &link.local_repository_id, Some(&repository.full_path))
                    .await?;
            let linked = link.local_repository_id.as_str().to_owned();
            if !repository_ids.contains(&linked) {
                repository_ids.push(linked.clone());
            }
            Ok(Some(std::mem::replace(&mut pr.repository_id, linked)))
        }
        None => {
            pr.repository = MultiplanRepository::from_full_path(&repository.full_path, None)?;
            pr.repository_state = PROVIDER_PR_UNAVAILABLE;
            Ok(None)
        }
    }
}

fn live_state(record: &store::PullRequestRecord) -> MultiplanPrLiveState {
    MultiplanPrLiveState {
        review_decision: record.shared_review_decision(),
        mergeable: record.mergeability(),
    }
}

fn invalidate_head_evidence(pr: &mut MultiplanPr, approvals: &mut [MultiplanApproval]) {
    pr.ci = MultiplanCiStatus::Unknown;
    for check in &mut pr.verify_checks {
        if check.outcome != MultiplanVerifyOutcome::Planned {
            check.outcome = MultiplanVerifyOutcome::Planned;
            check.evidence = None;
            check.observed_at_ms = None;
        }
    }
    if pr.status == MultiplanPrStatus::ReadyMerge {
        pr.status = MultiplanPrStatus::NotStarted;
    }
    for approval in approvals.iter_mut().filter(|approval| approval.pr_id == pr.id) {
        if !approval.approved_content_hash.starts_with(store::INVALIDATED_APPROVAL_PREFIX) {
            approval.approved_content_hash =
                format!("{}{}", store::INVALIDATED_APPROVAL_PREFIX, approval.approved_content_hash);
        }
    }
}

pub(crate) struct ObservedHeads {
    pub(crate) heads: Vec<(String, String)>,
    pub(crate) changed: bool,
}

impl ObservedHeads {
    pub(crate) fn differ_from(&self, recorded: &HashMap<String, String>) -> bool {
        self.heads.iter().any(|(pr_id, head)| recorded.get(pr_id) != Some(head))
    }
}

pub(crate) async fn refresh_provider_facts(
    store: &SqlStore,
    snapshot: &mut MultiplanSnapshot,
    recorded_heads: &HashMap<String, String>,
) -> Result<ObservedHeads> {
    let mut released = Vec::new();
    let mut observed_heads = Vec::new();
    let mut changed = false;
    let mut closed_states = Vec::new();
    for pr in &mut snapshot.prs {
        let MultiplanPrSource::Provider { identity } = &pr.source else {
            continue;
        };
        let identity = identity.clone();
        let Some(repository) = store
            .find_provider_repository_by_remote_id(
                RecordId::parse(&identity.provider_account_id)?,
                identity.repository_remote_id.clone(),
            )
            .await?
        else {
            pr.repository_state = PROVIDER_PR_UNAVAILABLE;
            continue;
        };
        released.extend(
            rebind_linked_repository(
                store,
                &repository,
                pr,
                &mut snapshot.multiplan.repository_ids,
            )
            .await?,
        );
        let Some(record) = store
            .find_pull_request_by_provider_repository_and_remote_id(
                repository.id,
                identity.remote_pull_request_id,
            )
            .await?
        else {
            pr.repository_state = PROVIDER_PR_UNAVAILABLE;
            continue;
        };
        let head = record.head_oid.as_str();
        let head_changed = recorded_heads.get(&pr.id).is_some_and(|recorded| recorded != head);
        observed_heads.push((pr.id.clone(), head.to_owned()));
        if head_changed {
            changed = true;
            invalidate_head_evidence(pr, &mut snapshot.approvals);
        }
        let provider_ci = if head_changed {
            MultiplanCiStatus::Unknown
        } else {
            provider_ci_status(record.facts.ci_status.as_deref())?
        };
        closed_states.push((pr.id.clone(), record.state == PullRequestState::Closed));
        match record.state {
            PullRequestState::Open => {
                pr.ci = provider_ci;
                pr.live_state = Some(live_state(&record));
                if pr.status == MultiplanPrStatus::Closed {
                    pr.status = MultiplanPrStatus::NotStarted;
                }
            }
            PullRequestState::Merged => {
                pr.ci = provider_ci;
                pr.live_state = Some(live_state(&record));
                pr.status = MultiplanPrStatus::Merged;
            }
            PullRequestState::Closed => {
                pr.live_state = Some(live_state(&record));
                pr.status = MultiplanPrStatus::Closed;
            }
            PullRequestState::Locked => {
                pr.repository_state = PROVIDER_PR_UNAVAILABLE;
            }
        }
    }
    for (pr_id, closed) in closed_states {
        sync_closed_question(snapshot, &pr_id, closed)?;
    }
    let prs = &snapshot.prs;
    snapshot
        .multiplan
        .repository_ids
        .retain(|id| !released.contains(id) || prs.iter().any(|pr| &pr.repository_id == id));
    Ok(ObservedHeads { heads: observed_heads, changed })
}

pub async fn current_analysis(
    store: &SqlStore,
    multiplan_id: &str,
    current_pr_id: Option<&str>,
) -> Result<MultiplanAnalysis> {
    let mut snapshot = store::load_multiplan(store, multiplan_id)?
        .ok_or_else(|| refused(MultiplanRejection::NotFound))?;
    let recorded_heads = store::load_multiplan_pr_heads(store, multiplan_id)?;
    let observed = refresh_provider_facts(store, &mut snapshot, &recorded_heads).await?;
    let revision = snapshot.multiplan.revision;
    if observed.changed {
        let at_ms = snapshot.multiplan.updated_at_ms;
        match commit_observing_heads(
            store,
            snapshot.clone(),
            revision,
            at_ms,
            observed.heads,
            current_pr_id,
        ) {
            Err(Error::MultiplanRevisionStale { .. }) => {}
            committed => return committed,
        }
    } else if observed.differ_from(&recorded_heads) {
        match store::record_multiplan_pr_heads(store, multiplan_id, revision, observed.heads) {
            Err(Error::MultiplanRevisionStale { .. }) | Ok(()) => {}
            Err(error) => return Err(error),
        }
    }
    crate::multiplan::analyse_multiplan(&snapshot, current_pr_id)
}

pub(crate) fn provider_identity(
    repository: &store::ProviderRepositoryRecord,
    record: &PullRequestRecord,
) -> ProviderPrIdentity {
    ProviderPrIdentity {
        provider_account_id: repository.provider_account_id.as_str().to_owned(),
        repository_remote_id: repository.remote_repository_id.clone(),
        remote_pull_request_id: record.remote_pull_request_id.clone(),
    }
}

pub(crate) struct OpenPullRequestScan {
    pub open: Vec<(store::ProviderRepositoryRecord, PullRequestRecord)>,
    pub unusable: BTreeSet<String>,
}

pub(crate) async fn open_provider_pull_requests(
    store: &SqlStore,
    snapshot: &MultiplanSnapshot,
) -> Result<OpenPullRequestScan> {
    let mut open = Vec::new();
    let mut unusable = BTreeSet::new();
    for account in store.list_provider_accounts().await? {
        let repositories = store.list_provider_repositories(account.id).await?;
        if repositories.has_more {
            return Err(refused(MultiplanRejection::InvalidState));
        }
        for repository in repositories.repositories {
            let scope = PullRequestSyncScope {
                provider_account_id: repository.provider_account_id.clone(),
                provider_repository_id: repository.id.clone(),
            };
            let mut cursor = None;
            loop {
                let cache = store
                    .read_pull_request_cache_filtered(
                        scope.clone(),
                        Some(PullRequestState::Open),
                        cursor,
                    )
                    .await?;
                let complete = cache.state.as_ref().is_some_and(|state| {
                    state.status == PullRequestSyncStatus::Complete
                        && state.last_complete_at.is_some()
                });
                if !complete || cache.needs_fact_refresh {
                    unusable.insert(repository.full_path.clone());
                    break;
                }
                for pr in cache.items {
                    if included(snapshot, &provider_identity(&repository, &pr)) {
                        continue;
                    }
                    open.push((repository.clone(), pr));
                    if open.len() > MAX_CANDIDATES {
                        return Err(refused(MultiplanRejection::InvalidState));
                    }
                }
                match cache.next_cursor {
                    Some(next) => cursor = Some(next),
                    None => break,
                }
            }
        }
    }
    Ok(OpenPullRequestScan { open, unusable })
}

pub async fn nearby(store: &SqlStore, multiplan_id: &str) -> Result<Vec<MultiplanPr>> {
    let snapshot =
        crate::multiplan::load_and_analyse_multiplan(store, multiplan_id, None)?.snapshot;
    let mut candidates = Vec::new();
    for (repository, pr) in open_provider_pull_requests(store, &snapshot).await?.open {
        candidates.push(provider_candidate(store, &snapshot, &repository, &pr).await?);
    }
    candidates.sort_by(|left, right| left.key.cmp(&right.key).then_with(|| left.id.cmp(&right.id)));
    Ok(candidates)
}

pub async fn add_provider(
    store: &SqlStore,
    multiplan_id: &str,
    identity: ProviderPrIdentity,
    expected_revision: i64,
    now_ms: i64,
) -> Result<MultiplanAnalysis> {
    add_providers(store, multiplan_id, vec![identity], expected_revision, now_ms).await
}

pub async fn add_providers(
    store: &SqlStore,
    multiplan_id: &str,
    identities: Vec<ProviderPrIdentity>,
    expected_revision: i64,
    now_ms: i64,
) -> Result<MultiplanAnalysis> {
    if identities.is_empty() {
        return Err(refused(MultiplanRejection::InvalidState));
    }
    let mut snapshot = checked_analysis(store, multiplan_id, expected_revision).await?.snapshot;
    let duplicate = identities.iter().enumerate().find(|(index, identity)| {
        included(&snapshot, identity) || identities[..*index].contains(identity)
    });
    if let Some((_, identity)) = duplicate {
        return Err(refused(MultiplanRejection::DuplicatePr {
            pr_id: identity.remote_pull_request_id.clone(),
        }));
    }
    let mut candidates = nearby(store, multiplan_id).await?;
    ensure_group(&mut snapshot);
    for identity in identities {
        let position = candidates
            .iter()
            .position(|pr| matches!(&pr.source, MultiplanPrSource::Provider { identity: candidate } if candidate == &identity))
            .ok_or_else(|| refused(MultiplanRejection::PullRequestNotFound))?;
        let candidate = candidates.swap_remove(position);
        if !snapshot.multiplan.repository_ids.contains(&candidate.repository_id) {
            snapshot.multiplan.repository_ids.push(candidate.repository_id.clone());
        }
        add_scope_question(&mut snapshot, &candidate.id)?;
        snapshot.prs.push(candidate);
    }
    commit(store, snapshot, expected_revision, now_ms)
}

pub async fn create_from_stack(
    store: &SqlStore,
    title: String,
    repository_path: &str,
    stack_id: &str,
    now_ms: i64,
) -> Result<MultiplanAnalysis> {
    let identity = git_engine::repository_identity(repository_path)?;
    create_from_stack_at_identity(store, title, &identity, stack_id, now_ms).await
}

pub async fn create_from_stack_at_identity(
    store: &SqlStore,
    title: String,
    repository_identity: &Path,
    stack_id: &str,
    now_ms: i64,
) -> Result<MultiplanAnalysis> {
    let path =
        repository_identity.to_str().ok_or_else(|| refused(MultiplanRejection::InvalidState))?;
    let repository = store
        .find_repository_by_canonical_git_dir(LocalDirectoryPath::parse(path)?)
        .await?
        .ok_or_else(|| refused(MultiplanRejection::NotFound))?;
    let stack = store
        .load_stack(stack_id.to_owned(), path.to_owned())
        .await?
        .ok_or_else(|| refused(MultiplanRejection::NotFound))?;
    stack.validated()?;
    let (multiplan_repository, _) = repository_binding(store, &repository.id, None).await?;
    let mut snapshot = new_snapshot(title, now_ms)?;
    snapshot.multiplan.repository_ids.push(repository.id.as_str().to_owned());
    ensure_group(&mut snapshot);
    let mut positions = BTreeMap::new();
    while positions.len() < stack.nodes.len() {
        let before = positions.len();
        for node in &stack.nodes {
            if positions.contains_key(&node.branch_name) {
                continue;
            }
            let mut position = INITIAL_STACK_POSITION;
            let mut pending = false;
            for edge in stack.edges.iter().filter(|edge| edge.child_branch == node.branch_name) {
                if edge.parent_branch == stack.trunk_branch {
                    continue;
                }
                if !stack.nodes.iter().any(|parent| parent.branch_name == edge.parent_branch) {
                    return Err(refused(MultiplanRejection::UnknownEndpoint {
                        pr_id: edge.parent_branch.clone(),
                    }));
                }
                match positions.get(&edge.parent_branch) {
                    Some(parent) => position = position.max(parent + 1),
                    None => pending = true,
                }
            }
            if !pending {
                positions.insert(node.branch_name.clone(), position);
            }
        }
        if positions.len() == before {
            return Err(refused(MultiplanRejection::DependencyCycle));
        }
    }
    for node in &stack.nodes {
        let id = stable_id(&[&snapshot.multiplan.id, stack_id, &node.branch_name]);
        let position = *positions
            .get(&node.branch_name)
            .ok_or_else(|| refused(MultiplanRejection::InvalidState))?;
        let (source, status, ci) = match &node.provider_binding {
            None => (
                MultiplanPrSource::Local { branch_ref: format!("refs/heads/{}", node.branch_name) },
                MultiplanPrStatus::WaitsYou,
                MultiplanCiStatus::Unknown,
            ),
            Some(binding) => {
                let account_id = RecordId::parse(&binding.account_id)?;
                let account = store
                    .find_provider_account(account_id.clone())
                    .await?
                    .ok_or_else(|| refused(MultiplanRejection::NotFound))?;
                if account.provider_kind != binding.provider {
                    return Err(refused(MultiplanRejection::InvalidState));
                }
                let provider_repository = store
                    .find_provider_repository_by_remote_id(
                        account_id,
                        binding.remote_repository_id.clone(),
                    )
                    .await?
                    .ok_or_else(|| refused(MultiplanRejection::NotFound))?;
                let number = i32::try_from(binding.change_request_number)
                    .map_err(|_| refused(MultiplanRejection::InvalidState))?;
                let pr = store
                    .find_pull_request_by_provider_repository_and_number(
                        provider_repository.id,
                        number,
                    )
                    .await?
                    .ok_or_else(|| refused(MultiplanRejection::PullRequestNotFound))?;
                if pr.head_oid != binding.last_seen_head_oid {
                    return Err(refused(MultiplanRejection::InvalidState));
                }
                let status = match pr.state {
                    PullRequestState::Open => MultiplanPrStatus::WaitsYou,
                    PullRequestState::Merged => MultiplanPrStatus::Merged,
                    PullRequestState::Closed | PullRequestState::Locked => {
                        return Err(refused(MultiplanRejection::InvalidState));
                    }
                };
                (
                    MultiplanPrSource::Provider {
                        identity: ProviderPrIdentity {
                            provider_account_id: binding.account_id.clone(),
                            repository_remote_id: binding.remote_repository_id.clone(),
                            remote_pull_request_id: pr.remote_pull_request_id,
                        },
                    },
                    status,
                    provider_ci_status(pr.facts.ci_status.as_deref())?,
                )
            }
        };
        snapshot.prs.push(MultiplanPr {
            id: id.clone(),
            multiplan_id: snapshot.multiplan.id.clone(),
            key: node.branch_name.clone(),
            source,
            repository_id: repository.id.as_str().to_owned(),
            repository: multiplan_repository.clone(),
            repository_state: MultiplanRepositoryState::Available,
            group_id: group_id(&snapshot),
            title: node.branch_name.clone(),
            stack_id: Some(stack_id.to_owned()),
            stack_position: Some(position),
            status,
            ci,
            live_state: None,
            content_hash: String::new(),
            steps: Vec::new(),
            verify_checks: Vec::new(),
            size: MultiplanSize::M,
            estimated_minutes: None,
            updated_at_ms: now_ms,
        });
        if status != MultiplanPrStatus::Merged {
            add_scope_question(&mut snapshot, &id)?;
        }
    }
    for edge in &stack.edges {
        if edge.parent_branch == stack.trunk_branch {
            continue;
        }
        let from = stable_id(&[&snapshot.multiplan.id, stack_id, &edge.parent_branch]);
        let to = stable_id(&[&snapshot.multiplan.id, stack_id, &edge.child_branch]);
        snapshot.dependencies.push(MultiplanDependency {
            id: stable_id(&[&from, &to]),
            multiplan_id: snapshot.multiplan.id.clone(),
            from_pr_id: from,
            to_pr_id: to,
            kind: MultiplanDependencyKind::Stack,
            evidence: None,
        });
    }
    save_new(store, snapshot)
}
