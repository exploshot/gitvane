use sha2::{Digest, Sha256};
use shared_errors::{Error, ProgrammeRejection, Result};
use shared_types::programme::{
    Programme, ProgrammeAnalysis, ProgrammeApproval, ProgrammeApprovedDecision, ProgrammeBucket,
    ProgrammeBuildWindow, ProgrammePr, ProgrammeQuestionState, ProgrammeRankedPr,
    ProgrammeReadMark, ProgrammeSnapshot,
};
use store::SqlStore;

use crate::programme::load_and_analyse_programme;
use crate::programme_imports::current_analysis;
use crate::programme_questions::LOCAL_DECISION_ACTOR;

pub const NEXT_LIMIT: usize = 5;
const ID_RANDOM_BYTES: usize = 16;
const INITIAL_REVISION: i64 = 1;

fn refused(reason: ProgrammeRejection) -> Error {
    Error::Programme { reason }
}

pub fn create(store: &SqlStore, title: String, now_ms: i64) -> Result<ProgrammeAnalysis> {
    let snapshot = new_snapshot(title, now_ms)?;
    save_new(store, snapshot)
}

pub(crate) fn new_snapshot(title: String, now_ms: i64) -> Result<ProgrammeSnapshot> {
    if now_ms < 0 {
        return Err(refused(ProgrammeRejection::InvalidClock));
    }
    let mut random = [0_u8; ID_RANDOM_BYTES];
    getrandom::fill(&mut random).map_err(|_| refused(ProgrammeRejection::RandomUnavailable))?;
    let mut snapshot = ProgrammeSnapshot {
        programme: Programme {
            id: format!("programme-{:x}", Sha256::digest(random)),
            title,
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
    store::refresh_programme_content_hashes(&mut snapshot)?;
    Ok(snapshot)
}

pub(crate) fn save_new(
    store: &SqlStore,
    mut snapshot: ProgrammeSnapshot,
) -> Result<ProgrammeAnalysis> {
    store::refresh_programme_content_hashes(&mut snapshot)?;
    let analysis = crate::programme::analyse_programme(&snapshot, None)?;
    if analysis.graph.blocking_cycle.is_some() {
        return Err(refused(ProgrammeRejection::DependencyCycle));
    }
    store::save_programme_at_revision(store, snapshot, None)?;
    Ok(analysis)
}

pub async fn list(store: &SqlStore, repository_id: Option<&str>) -> Result<Vec<Programme>> {
    let mut programmes = Vec::new();
    for saved in store::list_programmes(store)? {
        let programme = current_analysis(store, &saved.id, None).await?.snapshot.programme;
        if repository_id.is_none_or(|id| programme.repository_ids.iter().any(|repo| repo == id)) {
            programmes.push(programme);
        }
    }
    Ok(programmes)
}

pub async fn next(
    store: &SqlStore,
    programme_id: &str,
    current_pr_id: Option<&str>,
    limit: usize,
) -> Result<Vec<ProgrammeRankedPr>> {
    if limit == 0 || limit > NEXT_LIMIT {
        return Err(refused(ProgrammeRejection::InvalidState));
    }
    let mut analysis = current_analysis(store, programme_id, current_pr_id).await?;
    analysis.next.truncate(limit);
    Ok(analysis.next)
}

fn stale(snapshot: &ProgrammeSnapshot, expected_revision: i64) -> Error {
    Error::ProgrammeRevisionStale {
        programme_id: snapshot.programme.id.clone(),
        expected_revision: Some(expected_revision),
        actual_revision: Some(snapshot.programme.revision),
    }
}

pub(crate) async fn checked_analysis(
    store: &SqlStore,
    programme_id: &str,
    expected_revision: i64,
) -> Result<ProgrammeAnalysis> {
    let analysis = current_analysis(store, programme_id, None).await?;
    if analysis.snapshot.programme.revision != expected_revision {
        return Err(stale(&analysis.snapshot, expected_revision));
    }
    Ok(analysis)
}

fn checked_pr<'a>(
    snapshot: &'a ProgrammeSnapshot,
    pr_id: &str,
    expected_revision: i64,
    expected_content_hash: &str,
) -> Result<&'a ProgrammePr> {
    let pr = snapshot
        .prs
        .iter()
        .find(|pr| pr.id == pr_id)
        .ok_or_else(|| refused(ProgrammeRejection::PullRequestNotFound))?;
    if pr.content_hash != expected_content_hash {
        return Err(stale(snapshot, expected_revision));
    }
    Ok(pr)
}

pub(crate) fn commit(
    store: &SqlStore,
    mut snapshot: ProgrammeSnapshot,
    expected_revision: i64,
    now_ms: i64,
) -> Result<ProgrammeAnalysis> {
    if now_ms < 0 {
        return Err(refused(ProgrammeRejection::InvalidClock));
    }
    snapshot.programme.revision =
        expected_revision.checked_add(1).ok_or_else(|| stale(&snapshot, expected_revision))?;
    snapshot.programme.updated_at_ms = now_ms.max(snapshot.programme.updated_at_ms);
    store::refresh_programme_content_hashes(&mut snapshot)?;
    let analysis = crate::programme::analyse_programme(&snapshot, None)?;
    store::save_programme_at_revision(store, snapshot, expected_revision)?;
    Ok(analysis)
}

pub async fn approve(
    store: &SqlStore,
    programme_id: &str,
    pr_id: &str,
    expected_revision: i64,
    expected_content_hash: &str,
    now_ms: i64,
) -> Result<ProgrammeAnalysis> {
    let analysis = checked_analysis(store, programme_id, expected_revision).await?;
    checked_pr(&analysis.snapshot, pr_id, expected_revision, expected_content_hash)?;
    if analysis.graph.blocking_cycle.is_some() {
        return Err(refused(ProgrammeRejection::DependencyCycle));
    }
    if !analysis.board.iter().any(|group| {
        matches!(group.bucket, ProgrammeBucket::NeedsApproval | ProgrammeBucket::ReadyToBuild)
            && group.pr_ids.iter().any(|id| id == pr_id)
    }) {
        return Err(refused(ProgrammeRejection::InvalidState));
    }
    let mut snapshot = analysis.snapshot;
    let decisions = snapshot
        .questions
        .iter()
        .filter(|question| {
            question.pr_id.as_deref() == Some(pr_id)
                && question.state == ProgrammeQuestionState::Answered
        })
        .map(|question| {
            let decision = snapshot
                .decisions
                .iter()
                .find(|decision| {
                    decision.question_id == question.id
                        && decision.question_content_hash == question.content_hash
                        && question.options.iter().any(|option| option.id == decision.option_id)
                })
                .ok_or_else(|| refused(ProgrammeRejection::InvalidState))?;
            Ok(ProgrammeApprovedDecision {
                question_id: decision.question_id.clone(),
                option_id: decision.option_id.clone(),
                note: decision.note.clone(),
                question_content_hash: decision.question_content_hash.clone(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    snapshot.approvals.retain(|approval| approval.pr_id != pr_id);
    snapshot.approvals.push(ProgrammeApproval {
        pr_id: pr_id.to_owned(),
        approved_content_hash: expected_content_hash.to_owned(),
        approved_by: LOCAL_DECISION_ACTOR.to_owned(),
        approved_at_ms: now_ms,
        decisions,
    });
    commit(store, snapshot, expected_revision, now_ms)
}

pub async fn mark_read(
    store: &SqlStore,
    programme_id: &str,
    pr_id: &str,
    expected_revision: i64,
    expected_content_hash: &str,
    now_ms: i64,
) -> Result<ProgrammeAnalysis> {
    let mut snapshot = checked_analysis(store, programme_id, expected_revision).await?.snapshot;
    checked_pr(&snapshot, pr_id, expected_revision, expected_content_hash)?;
    snapshot.read_marks.retain(|mark| mark.pr_id != pr_id || mark.read_by != LOCAL_DECISION_ACTOR);
    snapshot.read_marks.push(ProgrammeReadMark {
        pr_id: pr_id.to_owned(),
        read_content_hash: expected_content_hash.to_owned(),
        read_by: LOCAL_DECISION_ACTOR.to_owned(),
        read_at_ms: now_ms,
    });
    commit(store, snapshot, expected_revision, now_ms)
}

pub fn window_get(store: &SqlStore, programme_id: &str) -> Result<Option<ProgrammeBuildWindow>> {
    Ok(load_and_analyse_programme(store, programme_id, None)?.snapshot.build_window)
}

pub async fn window_set(
    store: &SqlStore,
    programme_id: &str,
    window: ProgrammeBuildWindow,
    expected_revision: i64,
    now_ms: i64,
) -> Result<ProgrammeAnalysis> {
    if window.programme_id != programme_id {
        return Err(refused(ProgrammeRejection::InvalidState));
    }
    store::validate_programme_build_window(&window)?;
    let mut snapshot = checked_analysis(store, programme_id, expected_revision).await?.snapshot;
    snapshot.build_window = Some(window);
    commit(store, snapshot, expected_revision, now_ms)
}
