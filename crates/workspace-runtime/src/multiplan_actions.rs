use sha2::{Digest, Sha256};
use shared_errors::{Error, MultiplanRejection, Result};
use shared_types::multiplan::{
    Multiplan, MultiplanAnalysis, MultiplanAnswerRequest, MultiplanBuildWindow,
    MultiplanDependencyKind, MultiplanPr, MultiplanPrSource, MultiplanPrStatus,
    MultiplanQuestionTransitionRequest, MultiplanRankedPr, MultiplanReadMark,
    MultiplanRepositoryState, MultiplanSnapshot, MultiplanSuggestionResolution,
    MultiplanSuggestionResolutionRequest, ProviderPrIdentity,
};
use shared_types::review_target::valid_branch_name;
use store::{PullRequestState, RecordId, SqlStore};

use crate::blocking::run_blocking;
use crate::multiplan::{LOCAL_BRANCH_PREFIX, load_and_analyse_multiplan, now_ms, repository_path};
use crate::multiplan_imports::current_analysis;
use crate::multiplan_questions::{
    LOCAL_DECISION_ACTOR, answer_question, reopen_question, resolve_pr_key, resolve_suggestion,
};

pub enum QuestionCommand {
    Answer { option_id: String, note: Option<String> },
    Reopen,
    Accept,
    Dismiss,
}

pub const NEXT_LIMIT: usize = 5;
const ID_RANDOM_BYTES: usize = 16;
const INITIAL_REVISION: i64 = 1;
const HEAD_OPERATION: &str = "multiplan_head_resolution";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenPullRequestTarget {
    pub repository_path: String,
    pub head_branch: String,
    pub head_oid: String,
    pub stack_parent_branch: Option<String>,
    pub title: String,
}

fn refused(reason: MultiplanRejection) -> Error {
    Error::Multiplan { reason }
}

pub fn create(store: &SqlStore, title: String, now_ms: i64) -> Result<MultiplanAnalysis> {
    let snapshot = new_snapshot(title, now_ms)?;
    save_new(store, snapshot)
}

pub(crate) fn new_snapshot(title: String, now_ms: i64) -> Result<MultiplanSnapshot> {
    if now_ms < 0 {
        return Err(refused(MultiplanRejection::InvalidClock));
    }
    let mut random = [0_u8; ID_RANDOM_BYTES];
    getrandom::fill(&mut random).map_err(|_| refused(MultiplanRejection::RandomUnavailable))?;
    let mut snapshot = MultiplanSnapshot {
        multiplan: Multiplan {
            id: format!("multiplan-{:x}", Sha256::digest(random)),
            title,
            goal: None,
            revision: INITIAL_REVISION,
            content_hash: String::new(),
            repository_ids: Vec::new(),
            agent_questions_enabled: false,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        },
        groups: Vec::new(),
        prs: Vec::new(),
        dependencies: Vec::new(),
        questions: Vec::new(),
        decisions: Vec::new(),
        approvals: Vec::new(),
        read_marks: Vec::new(),
        build_window: None,
    };
    store::refresh_multiplan_content_hashes(&mut snapshot)?;
    Ok(snapshot)
}

pub(crate) fn save_new(
    store: &SqlStore,
    mut snapshot: MultiplanSnapshot,
) -> Result<MultiplanAnalysis> {
    store::refresh_multiplan_content_hashes(&mut snapshot)?;
    let analysis = crate::multiplan::analyse_multiplan(&snapshot, None)?;
    if analysis.graph.blocking_cycle.is_some() {
        return Err(refused(MultiplanRejection::DependencyCycle));
    }
    store::save_multiplan_at_revision(store, snapshot, None)?;
    Ok(analysis)
}

pub async fn list(store: &SqlStore, repository_id: Option<&str>) -> Result<Vec<Multiplan>> {
    let mut multiplans = Vec::new();
    for saved in store::list_multiplans(store)? {
        let multiplan = current_analysis(store, &saved.id, None).await?.snapshot.multiplan;
        if repository_id.is_none_or(|id| multiplan.repository_ids.iter().any(|repo| repo == id)) {
            multiplans.push(multiplan);
        }
    }
    Ok(multiplans)
}

pub fn history(store: &SqlStore, multiplan_id: &str) -> Result<Vec<Multiplan>> {
    let revisions = store::list_multiplan_revisions(store, multiplan_id)?;
    if revisions.is_empty() {
        return Err(refused(MultiplanRejection::NotFound));
    }
    Ok(revisions)
}

pub fn at_revision(
    store: &SqlStore,
    multiplan_id: &str,
    revision: i64,
) -> Result<MultiplanSnapshot> {
    store::load_multiplan_at_revision(store, multiplan_id, revision)?
        .ok_or_else(|| refused(MultiplanRejection::NotFound))
}

pub async fn next(
    store: &SqlStore,
    multiplan_id: &str,
    current_pr_id: Option<&str>,
    limit: usize,
) -> Result<Vec<MultiplanRankedPr>> {
    if limit == 0 || limit > NEXT_LIMIT {
        return Err(refused(MultiplanRejection::InvalidState));
    }
    let mut analysis = current_analysis(store, multiplan_id, current_pr_id).await?;
    analysis.next.truncate(limit);
    Ok(analysis.next)
}

fn stale(snapshot: &MultiplanSnapshot, expected_revision: i64) -> Error {
    Error::MultiplanRevisionStale {
        multiplan_id: snapshot.multiplan.id.clone(),
        expected_revision: Some(expected_revision),
        actual_revision: Some(snapshot.multiplan.revision),
    }
}

pub(crate) async fn checked_analysis(
    store: &SqlStore,
    multiplan_id: &str,
    expected_revision: i64,
) -> Result<MultiplanAnalysis> {
    let analysis = current_analysis(store, multiplan_id, None).await?;
    if analysis.snapshot.multiplan.revision != expected_revision {
        return Err(stale(&analysis.snapshot, expected_revision));
    }
    Ok(analysis)
}

fn checked_pr<'a>(
    snapshot: &'a MultiplanSnapshot,
    pr_id: &str,
    expected_revision: i64,
    expected_content_hash: &str,
) -> Result<&'a MultiplanPr> {
    let pr = snapshot
        .prs
        .iter()
        .find(|pr| pr.id == pr_id)
        .ok_or_else(|| refused(MultiplanRejection::PullRequestNotFound))?;
    if pr.content_hash != expected_content_hash {
        return Err(stale(snapshot, expected_revision));
    }
    Ok(pr)
}

pub(crate) fn commit(
    store: &SqlStore,
    snapshot: MultiplanSnapshot,
    expected_revision: i64,
    now_ms: i64,
) -> Result<MultiplanAnalysis> {
    commit_observing_heads(store, snapshot, expected_revision, now_ms, Vec::new(), None)
}

pub(crate) fn commit_observing_heads(
    store: &SqlStore,
    mut snapshot: MultiplanSnapshot,
    expected_revision: i64,
    now_ms: i64,
    heads: Vec<(String, String)>,
    current_pr_id: Option<&str>,
) -> Result<MultiplanAnalysis> {
    if now_ms < 0 {
        return Err(refused(MultiplanRejection::InvalidClock));
    }
    snapshot.multiplan.revision =
        expected_revision.checked_add(1).ok_or_else(|| stale(&snapshot, expected_revision))?;
    snapshot.multiplan.updated_at_ms = now_ms.max(snapshot.multiplan.updated_at_ms);
    store::refresh_multiplan_content_hashes(&mut snapshot)?;
    let analysis = crate::multiplan::analyse_multiplan(&snapshot, current_pr_id)?;
    store::save_multiplan_observing_heads(store, snapshot, expected_revision, heads)?;
    Ok(analysis)
}

pub async fn mark_read(
    store: &SqlStore,
    multiplan_id: &str,
    pr_id: &str,
    expected_revision: i64,
    expected_content_hash: &str,
    now_ms: i64,
) -> Result<MultiplanAnalysis> {
    let mut snapshot = checked_analysis(store, multiplan_id, expected_revision).await?.snapshot;
    let pr_id = checked_pr(&snapshot, pr_id, expected_revision, expected_content_hash)?.id.clone();
    snapshot.read_marks.retain(|mark| mark.pr_id != pr_id || mark.read_by != LOCAL_DECISION_ACTOR);
    snapshot.read_marks.push(MultiplanReadMark {
        pr_id,
        read_content_hash: expected_content_hash.to_owned(),
        read_by: LOCAL_DECISION_ACTOR.to_owned(),
        read_at_ms: now_ms,
    });
    commit(store, snapshot, expected_revision, now_ms)
}

pub async fn apply_question_command(
    store: &SqlStore,
    transition: MultiplanQuestionTransitionRequest,
    command: QuestionCommand,
) -> Result<MultiplanAnalysis> {
    let multiplan_id = transition.multiplan_id.clone();
    let now = now_ms()?;
    match command {
        QuestionCommand::Answer { option_id, note } => {
            let request = MultiplanAnswerRequest {
                multiplan_id: transition.multiplan_id,
                pr_id: transition.pr_id,
                question_id: transition.question_id,
                option_id,
                note,
                expected_revision: transition.expected_revision,
                expected_question_hash: transition.expected_question_hash,
            };
            answer_question(store, request, LOCAL_DECISION_ACTOR, now)?;
        }
        QuestionCommand::Reopen => {
            reopen_question(store, transition, now)?;
        }
        QuestionCommand::Accept => {
            let request = MultiplanSuggestionResolutionRequest {
                transition,
                resolution: MultiplanSuggestionResolution::Accept,
            };
            resolve_suggestion(store, request, now)?;
        }
        QuestionCommand::Dismiss => {
            let request = MultiplanSuggestionResolutionRequest {
                transition,
                resolution: MultiplanSuggestionResolution::Dismiss,
            };
            resolve_suggestion(store, request, now)?;
        }
    }
    current_analysis(store, &multiplan_id, None).await
}

pub async fn mark_read_now(
    store: &SqlStore,
    multiplan_id: &str,
    pr_id: &str,
    expected_revision: i64,
    expected_content_hash: &str,
) -> Result<MultiplanAnalysis> {
    mark_read(store, multiplan_id, pr_id, expected_revision, expected_content_hash, now_ms()?).await
}

fn normalized_goal(raw: &str) -> Option<String> {
    Some(raw.trim()).filter(|goal| !goal.is_empty()).map(str::to_owned)
}

pub fn goal_get(store: &SqlStore, multiplan_id: &str) -> Result<Option<String>> {
    Ok(load_and_analyse_multiplan(store, multiplan_id, None)?.snapshot.multiplan.goal)
}

pub async fn goal_set(
    store: &SqlStore,
    multiplan_id: &str,
    goal: &str,
    expected_revision: i64,
    now_ms: i64,
) -> Result<MultiplanAnalysis> {
    let goal = normalized_goal(goal);
    let analysis = checked_analysis(store, multiplan_id, expected_revision).await?;
    if analysis.snapshot.multiplan.goal == goal {
        return Ok(analysis);
    }
    let mut snapshot = analysis.snapshot;
    snapshot.multiplan.goal = goal;
    commit(store, snapshot, expected_revision, now_ms)
}

pub fn window_get(store: &SqlStore, multiplan_id: &str) -> Result<Option<MultiplanBuildWindow>> {
    Ok(load_and_analyse_multiplan(store, multiplan_id, None)?.snapshot.build_window)
}

pub async fn window_set(
    store: &SqlStore,
    multiplan_id: &str,
    window: MultiplanBuildWindow,
    expected_revision: i64,
    now_ms: i64,
) -> Result<MultiplanAnalysis> {
    if window.multiplan_id != multiplan_id {
        return Err(refused(MultiplanRejection::InvalidState));
    }
    store::validate_multiplan_build_window(&window)?;
    let mut snapshot = checked_analysis(store, multiplan_id, expected_revision).await?.snapshot;
    snapshot.build_window = Some(window);
    commit(store, snapshot, expected_revision, now_ms)
}

pub async fn open_pull_request_target(
    store: &SqlStore,
    multiplan_id: &str,
    pr_key: &str,
    expected_revision: i64,
    expected_content_hash: &str,
) -> Result<OpenPullRequestTarget> {
    let pr_id = resolve_pr_key(store, multiplan_id, pr_key)?;
    let snapshot = checked_analysis(store, multiplan_id, expected_revision).await?.snapshot;
    let pr = checked_pr(&snapshot, &pr_id, expected_revision, expected_content_hash)?;
    if let Some(reason) = open_blocker(&snapshot, pr) {
        return Err(refused(reason));
    }
    let stack_parent_branch = match stack_parent(&snapshot, pr) {
        Some(parent) => match &parent.source {
            MultiplanPrSource::Provider { identity } => {
                Some(provider_head_branch(store, identity).await?)
            }
            MultiplanPrSource::Local { .. } => Some(local_branch(parent)?.1.to_owned()),
        },
        None => None,
    };
    let (branch_ref, head_branch) = local_branch(pr)?;
    let repository_path = repository_path(store, &pr.repository_id).await?;
    let (path, revision) = (repository_path.clone(), branch_ref.to_owned());
    let head_oid =
        run_blocking(HEAD_OPERATION, move || git_engine::resolve_revision(&path, &revision))
            .await?;
    Ok(OpenPullRequestTarget {
        repository_path,
        head_branch: head_branch.to_owned(),
        head_oid,
        stack_parent_branch,
        title: pr.title.clone(),
    })
}

fn local_branch(pr: &MultiplanPr) -> Result<(&str, &str)> {
    match &pr.source {
        MultiplanPrSource::Local { branch_ref } => branch_ref
            .strip_prefix(LOCAL_BRANCH_PREFIX)
            .filter(|name| valid_branch_name(name))
            .map(|name| (branch_ref.as_str(), name))
            .ok_or_else(|| refused(MultiplanRejection::InvalidState)),
        MultiplanPrSource::Provider { .. } => Err(refused(MultiplanRejection::InvalidState)),
    }
}

pub fn open_blocker(snapshot: &MultiplanSnapshot, pr: &MultiplanPr) -> Option<MultiplanRejection> {
    if pr.status == MultiplanPrStatus::Merged {
        return Some(MultiplanRejection::AlreadyMerged);
    }
    if pr.repository_state != MultiplanRepositoryState::Available {
        return Some(MultiplanRejection::RepositoryUnavailable);
    }
    let parent_blocks = stack_parent(snapshot, pr).is_some_and(|parent| {
        parent.status == MultiplanPrStatus::Merged
            || parent.repository_state != MultiplanRepositoryState::Available
            || matches!(parent.source, MultiplanPrSource::Local { .. })
                && local_branch(parent).is_err()
    });
    (parent_blocks || local_branch(pr).is_err()).then_some(MultiplanRejection::InvalidState)
}

pub fn link_pull_request(
    store: &SqlStore,
    multiplan_id: &str,
    pr_key: &str,
    identity: ProviderPrIdentity,
) -> Result<MultiplanAnalysis> {
    let mut snapshot = store::load_multiplan(store, multiplan_id)?
        .ok_or_else(|| refused(MultiplanRejection::NotFound))?;
    let revision = snapshot.multiplan.revision;
    let mut matches = snapshot.prs.iter_mut().filter(|pr| pr.key == pr_key);
    let pr = matches.next().ok_or_else(|| refused(MultiplanRejection::PullRequestNotFound))?;
    if matches.next().is_some() {
        return Err(refused(MultiplanRejection::AmbiguousPullRequestKey));
    }
    pr.source = MultiplanPrSource::Provider { identity };
    commit(store, snapshot, revision, now_ms()?)
}

async fn provider_head_branch(store: &SqlStore, identity: &ProviderPrIdentity) -> Result<String> {
    let unavailable = || refused(MultiplanRejection::InvalidState);
    let repository = store
        .find_provider_repository_by_remote_id(
            RecordId::parse(&identity.provider_account_id)?,
            identity.repository_remote_id.clone(),
        )
        .await?
        .ok_or_else(unavailable)?;
    let record = store
        .find_pull_request_by_provider_repository_and_remote_id(
            repository.id,
            identity.remote_pull_request_id.clone(),
        )
        .await?
        .filter(|record| record.state == PullRequestState::Open)
        .ok_or_else(unavailable)?;
    record.facts.head_ref_name.ok_or_else(unavailable)
}

fn stack_parent<'a>(snapshot: &'a MultiplanSnapshot, pr: &MultiplanPr) -> Option<&'a MultiplanPr> {
    let edge = snapshot
        .dependencies
        .iter()
        .find(|edge| edge.kind == MultiplanDependencyKind::Stack && edge.to_pr_id == pr.id)?;
    snapshot.prs.iter().find(|other| other.id == edge.from_pr_id)
}
