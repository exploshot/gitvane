use crate::mutations::MutationOperation;
use git_engine::{BranchCleanupCondition, MergeCleanupCandidate};
use shared_errors::Error;
use shared_errors::Result as SharedResult;
use shared_types::{
    BranchHealthReason, BranchHealthReport, BranchHealthRow, BranchHygieneEntry,
    BranchHygieneReport, BranchHygieneVerdict, BranchRemovalOutcome, BranchRemovalRequest,
    BranchRemovalUndo, BranchWorktreeCleanliness, MergeCleanup, MergeCleanupRecoveryOutcome,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::future::Future;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const LOCAL_BRANCH_REF_PREFIX: &str = "refs/heads/";
const MEASURE_OPERATION: &str = "measure_worktree_bytes";
const WORKTREE_SIZE_OVERFLOW: &str = "worktree byte count exceeds u64";
pub const DEFAULT_STALE_AFTER_DAYS: u32 = 30;
pub const DEFAULT_FRESH_GRACE: Duration = Duration::from_secs(600);
pub const MIN_STALE_AFTER_DAYS: u32 = 1;
pub const MAX_STALE_AFTER_DAYS: u32 = 3_650;
const INVALID_STALE_THRESHOLD: &str = "stale threshold is outside the supported range";
const SECONDS_PER_DAY: u64 = 86_400;
const PREFLIGHT_OPERATION: &str = "branch_cleanup_preflight";
const CLOCK_OPERATION: &str = "branch_health_clock";
pub const MAX_INDEXED_HEALTH_NODES: u64 = 50_000;
const MAX_INDEXED_HEALTH_BRANCHES: usize = 128;

pub fn worktree_logical_bytes(path: &Path) -> SharedResult<u64> {
    let mut pending = vec![path.to_path_buf()];
    let mut bytes = 0_u64;
    while let Some(current) = pending.pop() {
        let metadata = match std::fs::symlink_metadata(&current) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(Error::Worktree {
                    operation: MEASURE_OPERATION,
                    detail: format!("{}: {error}", current.display()),
                });
            }
            Err(error) => {
                return Err(Error::Worktree {
                    operation: MEASURE_OPERATION,
                    detail: format!("{}: {error}", current.display()),
                });
            }
        };
        if metadata.is_dir() {
            for entry in std::fs::read_dir(&current).map_err(|error| Error::Worktree {
                operation: MEASURE_OPERATION,
                detail: format!("{}: {error}", current.display()),
            })? {
                let entry = entry.map_err(|error| Error::Worktree {
                    operation: MEASURE_OPERATION,
                    detail: format!("{}: {error}", current.display()),
                })?;
                pending.push(entry.path());
            }
        } else {
            bytes = bytes.checked_add(metadata.len()).ok_or_else(|| Error::Worktree {
                operation: MEASURE_OPERATION,
                detail: WORKTREE_SIZE_OVERFLOW.to_owned(),
            })?;
        }
    }
    Ok(bytes)
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BranchCleanupSkipReason {
    Fresh,
    InUse,
    Busy,
    Head,
    Base,
    DependentWorktree,
    NotLanded,
    MainWorktree,
    CurrentWorktree,
    Locked,
    Dirty,
    Ignored(Vec<String>),
    StatusUnavailable,
    MultipleWorktrees,
    TipUnavailable,
    Refused(String),
}

impl fmt::Display for BranchCleanupSkipReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reason = match self {
            Self::Fresh => "fresh",
            Self::InUse => "in use",
            Self::Busy => "busy",
            Self::Head => "HEAD",
            Self::Base => "base",
            Self::DependentWorktree => "base of another worktree",
            Self::NotLanded => "not landed",
            Self::MainWorktree => "main worktree",
            Self::CurrentWorktree => "current worktree",
            Self::Locked => "locked",
            Self::Dirty => "dirty",
            Self::Ignored(_) => "ignored",
            Self::StatusUnavailable => "status unavailable",
            Self::MultipleWorktrees => "multiple worktrees",
            Self::TipUnavailable => "tip unavailable",
            Self::Refused(reason) => reason,
        };
        formatter.write_str(reason)
    }
}

impl BranchCleanupSkipReason {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Fresh => "fresh",
            Self::InUse => "inUse",
            Self::Busy => "busy",
            Self::Head => "head",
            Self::Base => "base",
            Self::DependentWorktree => "dependentWorktree",
            Self::NotLanded => "notLanded",
            Self::MainWorktree => "mainWorktree",
            Self::CurrentWorktree => "currentWorktree",
            Self::Locked => "locked",
            Self::Dirty => "dirty",
            Self::Ignored(_) => "ignoredContent",
            Self::StatusUnavailable => "statusUnavailable",
            Self::MultipleWorktrees => "multipleWorktrees",
            Self::TipUnavailable => "tipUnavailable",
            Self::Refused(_) => "refused",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BranchCleanupDecision {
    Remove {
        branch_name: String,
        tip_oid: String,
        verdict: Box<BranchHygieneVerdict>,
        worktree_path: Option<String>,
    },
    Skip {
        branch_name: String,
        reason: BranchCleanupSkipReason,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchCleanupAction {
    Skip { branch_name: String, reason: BranchCleanupSkipReason },
    WouldRemoveWorktree { worktree_path: String },
    WouldRemoveBranch { branch_name: String },
    RemovedWorktree { worktree_path: String },
    RemovedBranch { branch_name: String },
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BranchCleanupFailure<E> {
    pub branch_name: String,
    pub worktree_path: Option<String>,
    pub error: E,
}

pub struct BranchCleanupRun<E> {
    pub actions: Vec<BranchCleanupAction>,
    pub worktree_logical_bytes: HashMap<String, u64>,
    pub cleanup_recovery: Vec<MergeCleanupRecoveryOutcome>,
    pub failures: Vec<BranchCleanupFailure<E>>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BranchCleanupPreparation {
    pub report: BranchHygieneReport,
    pub decisions: Vec<BranchCleanupDecision>,
    pub preflight_failures: Vec<BranchCleanupFailure<String>>,
    pub worktree_logical_bytes: HashMap<String, u64>,
    pub measurement_errors: HashMap<String, String>,
    pub cleanup_recovery: Vec<MergeCleanupRecoveryOutcome>,
}

pub fn classify(repo_path: &str, base_ref: &str) -> SharedResult<BranchHygieneReport> {
    classify_with_threshold(repo_path, base_ref, DEFAULT_STALE_AFTER_DAYS)
}

pub fn classify_with_threshold(
    repo_path: &str,
    base_ref: &str,
    stale_after_days: u32,
) -> SharedResult<BranchHygieneReport> {
    classify_with_cache(repo_path, base_ref, stale_after_days, None, || Ok(None))
}

pub fn classify_with_cache(
    repo_path: &str,
    base_ref: &str,
    stale_after_days: u32,
    cache: Option<&store::StoreHandle>,
    indexed_nodes: impl FnOnce() -> SharedResult<Option<Vec<shared_types::CommitNode>>>,
) -> SharedResult<BranchHygieneReport> {
    validate_stale_after_days(stale_after_days)?;
    let scan = git_engine::scan_local_branches(
        repo_path,
        base_ref,
        git_engine::BranchHygieneLimits::standard(),
    )?;
    let cache = match cache {
        Some(database) => scan.cache_material()?.map(|materials| (database, materials)),
        None => None,
    };
    let rows = match &cache {
        Some((database, materials)) => {
            store::get_branch_classification_cache(database, repo_path, materials)?
        }
        None => BTreeMap::new(),
    };
    let known = rows.iter().map(|(name, row)| (name.clone(), row.classification.clone())).collect();
    let (mut report, computed) = scan.classify(known)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| Error::Validation { reason: format!("{CLOCK_OPERATION}: {error}") })?
        .as_secs();
    let missing: Vec<String> = report
        .entries
        .iter()
        .filter(|entry| !rows.contains_key(&entry.branch_name))
        .filter_map(|entry| entry.tip_oid.clone())
        .collect();
    let nodes = if !missing.is_empty() && missing.len() <= MAX_INDEXED_HEALTH_BRANCHES {
        indexed_nodes()?
    } else {
        None
    };
    let counted =
        match nodes.and_then(|nodes| indexed_divergences(&nodes, &report.base_tip_oid, &missing)) {
            Some(counts) => counts.into_iter().map(Some).collect(),
            None if missing.is_empty() => Vec::new(),
            None => git_engine::branch_divergences(repo_path, &report.base_tip_oid, &missing)?,
        };
    let mut counted = counted.into_iter();
    let divergences: Vec<Option<(usize, usize)>> = report
        .entries
        .iter()
        .filter(|entry| entry.tip_oid.is_some())
        .map(|entry| match rows.get(&entry.branch_name) {
            Some(row) => row.divergence,
            None => counted.next().flatten(),
        })
        .collect();
    if let Some((database, materials)) = &cache
        && !computed.is_empty()
    {
        let by_branch: HashMap<&str, Option<(usize, usize)>> = report
            .entries
            .iter()
            .filter(|entry| entry.tip_oid.is_some())
            .map(|entry| entry.branch_name.as_str())
            .zip(divergences.iter().copied())
            .collect();
        let fresh: Vec<_> = computed
            .into_iter()
            .filter_map(|classification| {
                let name = classification.branch_name.as_str();
                let material = materials.get(name)?.as_slice();
                let divergence = by_branch.get(name).copied().flatten();
                Some((material, store::CachedBranch { classification, divergence }))
            })
            .collect();
        store::put_branch_classification_cache(database, repo_path, &fresh)?;
    }
    let mut health = health_report(&report, stale_after_days, now, &divergences);
    if let Some(base_branch) = report.base_ref_name.strip_prefix(LOCAL_BRANCH_REF_PREFIX) {
        let activity = git_engine::branch_tip_activity(repo_path, &report.base_tip_oid)?;
        add_base_branch(&mut health, base_branch, &report.base_tip_oid, activity, now);
    }
    report.health = Some(health);
    Ok(report)
}

pub fn validate_stale_after_days(stale_after_days: u32) -> SharedResult<()> {
    if !(MIN_STALE_AFTER_DAYS..=MAX_STALE_AFTER_DAYS).contains(&stale_after_days) {
        return Err(Error::Validation { reason: INVALID_STALE_THRESHOLD.to_owned() });
    }
    Ok(())
}

pub fn indexed_divergences(
    nodes: &[shared_types::CommitNode],
    base_tip_oid: &str,
    tip_oids: &[String],
) -> Option<Vec<(usize, usize)>> {
    let parents: HashMap<&str, &[String]> =
        nodes.iter().map(|node| (node.sha.as_str(), node.parents.as_slice())).collect();
    let base = reachable_indexed_commits(&parents, base_tip_oid)?;
    tip_oids
        .iter()
        .map(|tip| {
            let branch = reachable_indexed_commits(&parents, tip)?;
            Some((branch.difference(&base).count(), base.difference(&branch).count()))
        })
        .collect()
}

fn reachable_indexed_commits<'a>(
    parents: &HashMap<&'a str, &'a [String]>,
    tip: &'a str,
) -> Option<HashSet<&'a str>> {
    let mut visited = HashSet::new();
    let mut pending = vec![tip];
    while let Some(oid) = pending.pop() {
        if !visited.insert(oid) {
            continue;
        }
        let ancestors = parents.get(oid)?;
        pending.extend(ancestors.iter().map(String::as_str));
    }
    Some(visited)
}

pub fn health_report(
    report: &BranchHygieneReport,
    stale_after_days: u32,
    now_unix_seconds: u64,
    divergences: &[Option<(usize, usize)>],
) -> BranchHealthReport {
    let mut known = divergences.iter();
    let mut rows: Vec<_> = report
        .entries
        .iter()
        .map(|entry| {
            let divergence = entry.tip_oid.as_ref().and_then(|_| known.next().copied().flatten());
            let age_days = entry
                .last_activity_unix_seconds
                .and_then(|seconds| u64::try_from(seconds).ok())
                .map(|seconds| now_unix_seconds.saturating_sub(seconds) / SECONDS_PER_DAY);
            let stale = age_days.is_some_and(|age| age >= u64::from(stale_after_days));
            let merged = matches!(entry.verdict, BranchHygieneVerdict::Landed { .. });
            let (ahead, behind) = match divergence {
                Some((ahead, behind)) => (Some(ahead), Some(behind)),
                None => (None, None),
            };
            let debt = age_days.and_then(|age| {
                let (ahead, behind) = divergence?;
                Some(age.saturating_add(ahead as u64).saturating_add(behind as u64))
            });
            let reason = if entry.tip_oid.is_none() || age_days.is_none() {
                BranchHealthReason::Unknown
            } else if merged {
                BranchHealthReason::Merged
            } else if stale {
                BranchHealthReason::Stale
            } else if divergence.is_some_and(|(ahead, behind)| ahead > 0 && behind > 0) {
                BranchHealthReason::Diverged
            } else {
                BranchHealthReason::Current
            };
            BranchHealthRow {
                branch_name: entry.branch_name.clone(),
                tip_oid: entry.tip_oid.clone(),
                age_days,
                ahead,
                behind,
                stale,
                merged,
                debt,
                reason,
                protected: entry.is_head
                    || !entry.worktrees.is_empty()
                    || entry.worktree.is_some()
                    || !entry.worktree_paths.is_empty()
                    || format!("{LOCAL_BRANCH_REF_PREFIX}{}", entry.branch_name)
                        == report.base_ref_name,
            }
        })
        .collect();
    rank_health_rows(&mut rows);
    BranchHealthReport { stale_after_days, rows }
}

fn add_base_branch(
    health: &mut BranchHealthReport,
    branch_name: &str,
    tip_oid: &str,
    last_activity_unix_seconds: i64,
    now_unix_seconds: u64,
) {
    let age_days = u64::try_from(last_activity_unix_seconds)
        .ok()
        .map(|seconds| now_unix_seconds.saturating_sub(seconds) / SECONDS_PER_DAY);
    let stale = age_days.is_some_and(|age| age >= u64::from(health.stale_after_days));
    health.rows.push(BranchHealthRow {
        branch_name: branch_name.to_owned(),
        tip_oid: Some(tip_oid.to_owned()),
        age_days,
        ahead: Some(0),
        behind: Some(0),
        stale,
        merged: false,
        debt: age_days,
        reason: if age_days.is_none() {
            BranchHealthReason::Unknown
        } else if stale {
            BranchHealthReason::Stale
        } else {
            BranchHealthReason::Current
        },
        protected: true,
    });
    rank_health_rows(&mut health.rows);
}

fn rank_health_rows(rows: &mut [BranchHealthRow]) {
    rows.sort_by(|left, right| {
        right.debt.cmp(&left.debt).then_with(|| left.branch_name.cmp(&right.branch_name))
    });
}

pub fn remove(
    repo_path: &str,
    base_ref: &str,
    request: &BranchRemovalRequest,
    environment: git_engine::GitEnvironmentPolicy,
) -> SharedResult<BranchRemovalOutcome> {
    git_engine::remove_branch_and_worktree(repo_path, base_ref, request, environment)
}

pub fn undo(repo_path: &str, branch_name: &str) -> SharedResult<BranchRemovalUndo> {
    git_engine::undo_branch_removal(repo_path, branch_name)
}

pub fn protected_worktree_bases(repo_path: &str) -> SharedResult<HashSet<String>> {
    Ok(git_engine::protected_worktree_base_branches(repo_path)?.into_iter().collect())
}

pub fn prepare_cleanup(
    repo_path: &str,
    base_ref: &str,
    stale_after_days: u32,
    include_ignored: bool,
    fresh_grace: Duration,
    leased_paths: &HashSet<String>,
    dry_run: bool,
) -> SharedResult<BranchCleanupPreparation> {
    let mut report = classify_with_threshold(repo_path, base_ref, stale_after_days)?;
    let protected_branches = protected_worktree_bases(repo_path)?;
    let planned = cleanup_plan_with_protected(
        &report,
        include_ignored,
        fresh_grace,
        Some(leased_paths),
        &protected_branches,
    );
    let preflight = git_engine::BranchCleanupPreflight::prepare(repo_path)?;
    let mut decisions = Vec::new();
    let mut preflight_failures = Vec::new();
    for decision in planned {
        match preflight_decision(&preflight, &mut report, include_ignored, decision) {
            Ok(decision) => decisions.push(decision),
            Err(failure) => preflight_failures.push(failure),
        }
    }
    let cleanup_recovery = preflight.into_cleanup_recovery();
    let mut worktree_logical_bytes = HashMap::new();
    let mut measurement_errors = HashMap::new();
    for decision in &decisions {
        if !dry_run
            && let BranchCleanupDecision::Remove { worktree_path: Some(path), .. } = decision
        {
            match self::worktree_logical_bytes(Path::new(path)) {
                Ok(bytes) => {
                    worktree_logical_bytes.insert(path.clone(), bytes);
                }
                Err(error) => {
                    measurement_errors.insert(path.clone(), error.to_string());
                }
            }
        }
    }
    Ok(BranchCleanupPreparation {
        report,
        decisions,
        preflight_failures,
        worktree_logical_bytes,
        measurement_errors,
        cleanup_recovery,
    })
}

fn preflight_decision(
    preflight: &git_engine::BranchCleanupPreflight,
    report: &mut BranchHygieneReport,
    include_ignored: bool,
    decision: BranchCleanupDecision,
) -> std::result::Result<BranchCleanupDecision, BranchCleanupFailure<String>> {
    let BranchCleanupDecision::Remove { branch_name, tip_oid, verdict, worktree_path } = decision
    else {
        return Ok(decision);
    };
    let failure = |error: Error, worktree_path| BranchCleanupFailure {
        branch_name: branch_name.clone(),
        worktree_path,
        error: error.to_string(),
    };
    Ok(match preflight.check(&branch_name, include_ignored) {
        Ok(resolved) => BranchCleanupDecision::Remove {
            branch_name,
            tip_oid,
            verdict,
            worktree_path: worktree_path.or(resolved),
        },
        Err(Error::WorktreeRemoveIgnored { worktree_path: path, .. }) => {
            if let Some(entry) =
                report.entries.iter_mut().find(|entry| entry.branch_name == branch_name)
            {
                entry.worktree_path = Some(path.clone());
            }
            let paths = git_engine::ignored_worktree_top_level_paths(&path)
                .map_err(|error| failure(error, Some(path)))?;
            BranchCleanupDecision::Skip {
                branch_name,
                reason: BranchCleanupSkipReason::Ignored(paths),
            }
        }
        Err(error) if preflight_refused(&error) => BranchCleanupDecision::Skip {
            branch_name,
            reason: BranchCleanupSkipReason::Refused(error.to_string()),
        },
        Err(error) => return Err(failure(error, worktree_path)),
    })
}

fn preflight_refused(error: &Error) -> bool {
    use std::error::Error as _;
    match error {
        Error::MergeCleanupRecovery { source, .. } => {
            let mut cause = source.source();
            while let Some(source) = cause {
                if let Some(error) = source.downcast_ref::<Error>() {
                    return preflight_refused(error);
                }
                cause = source.source();
            }
            false
        }
        Error::MergeCleanupValidation {
            check: shared_errors::MergeCleanupCheck::JsonDecode,
            ..
        }
        | Error::MergeCleanupDiscovery { .. } => false,
        _ => error.class() == shared_errors::ErrorClass::Refused,
    }
}

pub async fn execute_prepared_cleanup<F, Fut, E>(
    preparation: &BranchCleanupPreparation,
    dry_run: bool,
    include_ignored: bool,
    mutate: F,
) -> BranchCleanupRun<E>
where
    E: From<Error>,
    F: FnMut(MutationOperation) -> Fut,
    Fut: Future<Output = std::result::Result<MergeCleanup, E>>,
{
    let mut run = execute_cleanup_decisions(
        &preparation.report,
        preparation.decisions.clone(),
        preparation.cleanup_recovery.clone(),
        dry_run,
        include_ignored,
        |path| preparation.worktree_logical_bytes.get(path.to_str()?).copied(),
        mutate,
    )
    .await;
    run.failures.extend(preparation.preflight_failures.iter().map(|failure| {
        BranchCleanupFailure {
            branch_name: failure.branch_name.clone(),
            worktree_path: failure.worktree_path.clone(),
            error: Error::Git { operation: PREFLIGHT_OPERATION, detail: failure.error.clone() }
                .into(),
        }
    }));
    run
}

pub fn cleanup_plan(
    report: &BranchHygieneReport,
    include_ignored: bool,
) -> Vec<BranchCleanupDecision> {
    let no_leases = HashSet::new();
    cleanup_plan_guarded(report, include_ignored, Duration::ZERO, Some(&no_leases))
}

pub fn cleanup_plan_guarded(
    report: &BranchHygieneReport,
    include_ignored: bool,
    fresh_grace: Duration,
    leased_paths: Option<&HashSet<String>>,
) -> Vec<BranchCleanupDecision> {
    let no_protected = HashSet::new();
    cleanup_plan_with_protected(report, include_ignored, fresh_grace, leased_paths, &no_protected)
}

fn cleanup_plan_with_protected(
    report: &BranchHygieneReport,
    include_ignored: bool,
    fresh_grace: Duration,
    leased_paths: Option<&HashSet<String>>,
    protected_branches: &HashSet<String>,
) -> Vec<BranchCleanupDecision> {
    let mut decisions: Vec<_> = report
        .entries
        .iter()
        .map(|entry| {
            cleanup_decision(
                entry,
                &report.base_ref_name,
                include_ignored,
                fresh_grace,
                leased_paths,
                protected_branches,
            )
        })
        .collect();
    if let Some(base_branch) = report.base_ref_name.strip_prefix(LOCAL_BRANCH_REF_PREFIX)
        && !report.entries.iter().any(|entry| entry.branch_name == base_branch)
    {
        decisions.push(BranchCleanupDecision::Skip {
            branch_name: base_branch.to_owned(),
            reason: BranchCleanupSkipReason::Base,
        });
    }
    decisions
}

pub async fn execute_cleanup<F, Fut, E, M>(
    report: &BranchHygieneReport,
    dry_run: bool,
    include_ignored: bool,
    measure: M,
    mutate: F,
) -> BranchCleanupRun<E>
where
    F: FnMut(MutationOperation) -> Fut,
    Fut: Future<Output = std::result::Result<MergeCleanup, E>>,
    M: FnMut(&Path) -> SharedResult<u64>,
{
    let no_leases = HashSet::new();
    let no_protected = HashSet::new();
    execute_cleanup_guarded(
        report,
        dry_run,
        include_ignored,
        CleanupGuard {
            fresh_grace: Duration::ZERO,
            leased_paths: Some(&no_leases),
            protected_branches: &no_protected,
        },
        measure,
        mutate,
    )
    .await
}

#[derive(Clone, Copy)]
pub struct CleanupGuard<'a> {
    pub fresh_grace: Duration,
    pub leased_paths: Option<&'a HashSet<String>>,
    pub protected_branches: &'a HashSet<String>,
}

pub async fn execute_cleanup_guarded<F, Fut, E, M>(
    report: &BranchHygieneReport,
    dry_run: bool,
    include_ignored: bool,
    guard: CleanupGuard<'_>,
    mut measure: M,
    mutate: F,
) -> BranchCleanupRun<E>
where
    F: FnMut(MutationOperation) -> Fut,
    Fut: Future<Output = std::result::Result<MergeCleanup, E>>,
    M: FnMut(&Path) -> SharedResult<u64>,
{
    let decisions = cleanup_plan_with_protected(
        report,
        include_ignored,
        guard.fresh_grace,
        guard.leased_paths,
        guard.protected_branches,
    );
    execute_cleanup_decisions(
        report,
        decisions,
        Vec::new(),
        dry_run,
        include_ignored,
        |path| measure(path).ok(),
        mutate,
    )
    .await
}

async fn execute_cleanup_decisions<F, Fut, E, M>(
    report: &BranchHygieneReport,
    decisions: Vec<BranchCleanupDecision>,
    cleanup_recovery: Vec<MergeCleanupRecoveryOutcome>,
    dry_run: bool,
    include_ignored: bool,
    mut measure: M,
    mut mutate: F,
) -> BranchCleanupRun<E>
where
    F: FnMut(MutationOperation) -> Fut,
    Fut: Future<Output = std::result::Result<MergeCleanup, E>>,
    M: FnMut(&Path) -> Option<u64>,
{
    let mut actions = Vec::new();
    let mut worktree_logical_bytes = HashMap::new();
    let mut cleanup_recovery = cleanup_recovery
        .into_iter()
        .map(|outcome| (outcome.path.clone(), outcome))
        .collect::<BTreeMap<_, _>>();
    let mut failures = Vec::new();
    for decision in decisions {
        match decision {
            BranchCleanupDecision::Skip { branch_name, reason } => {
                actions.push(BranchCleanupAction::Skip { branch_name, reason });
            }
            BranchCleanupDecision::Remove { branch_name, tip_oid, verdict, worktree_path } => {
                if dry_run {
                    if let Some(path) = worktree_path {
                        actions
                            .push(BranchCleanupAction::WouldRemoveWorktree { worktree_path: path });
                    }
                    actions.push(BranchCleanupAction::WouldRemoveBranch { branch_name });
                    continue;
                }
                let measured_bytes =
                    worktree_path.as_deref().and_then(|path| measure(Path::new(path)));
                let operation = MutationOperation::CleanupBranch {
                    candidate: MergeCleanupCandidate { branch_name: branch_name.clone(), tip_oid },
                    condition: BranchCleanupCondition::Hygiene {
                        base_ref: report.base_ref.clone(),
                        base_tip_oid: report.base_tip_oid.clone(),
                        verdict,
                        include_ignored,
                    },
                };
                match mutate(operation).await {
                    Ok(outcome) => {
                        for recovery in outcome.cleanup_recovery {
                            cleanup_recovery.insert(recovery.path.clone(), recovery);
                        }
                        if let Some(reason) = outcome.skipped_reason {
                            actions.push(BranchCleanupAction::Skip {
                                branch_name: branch_name.clone(),
                                reason: BranchCleanupSkipReason::Refused(reason),
                            });
                        }
                        if let Some(path) = outcome.worktree_removed {
                            if worktree_path.as_deref() == Some(path.as_str())
                                && let Some(bytes) = measured_bytes
                            {
                                worktree_logical_bytes.insert(path.clone(), bytes);
                            }
                            actions
                                .push(BranchCleanupAction::RemovedWorktree { worktree_path: path });
                        }
                        if outcome.branch_deleted {
                            actions.push(BranchCleanupAction::RemovedBranch { branch_name });
                        }
                    }
                    Err(error) => {
                        failures.push(BranchCleanupFailure { branch_name, worktree_path, error });
                    }
                }
            }
        }
    }
    BranchCleanupRun {
        actions,
        worktree_logical_bytes,
        cleanup_recovery: cleanup_recovery.into_values().collect(),
        failures,
    }
}

fn cleanup_decision(
    entry: &BranchHygieneEntry,
    base_ref_name: &str,
    include_ignored: bool,
    fresh_grace: Duration,
    leased_paths: Option<&HashSet<String>>,
    protected_branches: &HashSet<String>,
) -> BranchCleanupDecision {
    let ignored_worktree = entry.worktrees.iter().find(|worktree| {
        !include_ignored && worktree.cleanliness == BranchWorktreeCleanliness::Ignored
    });
    let reason = if entry.is_head {
        Some(BranchCleanupSkipReason::Head)
    } else if format!("{LOCAL_BRANCH_REF_PREFIX}{}", entry.branch_name) == base_ref_name {
        Some(BranchCleanupSkipReason::Base)
    } else if protected_branches.contains(&entry.branch_name) {
        Some(BranchCleanupSkipReason::DependentWorktree)
    } else if entry
        .worktrees
        .iter()
        .any(|worktree| leased_paths.is_some_and(|paths| paths.contains(&worktree.path)))
    {
        Some(BranchCleanupSkipReason::InUse)
    } else if matches!(entry.verdict, BranchHygieneVerdict::Fresh) {
        Some(BranchCleanupSkipReason::Fresh)
    } else if !is_removable_verdict(&entry.verdict) {
        Some(BranchCleanupSkipReason::NotLanded)
    } else if entry.worktrees.iter().any(|worktree| worktree.is_main) {
        Some(BranchCleanupSkipReason::MainWorktree)
    } else if entry.worktrees.iter().any(|worktree| worktree.is_current) {
        Some(BranchCleanupSkipReason::CurrentWorktree)
    } else if entry.worktrees.iter().any(|worktree| worktree.locked) {
        Some(BranchCleanupSkipReason::Locked)
    } else if entry
        .worktrees
        .iter()
        .any(|worktree| worktree.cleanliness == BranchWorktreeCleanliness::Dirty)
    {
        Some(BranchCleanupSkipReason::Dirty)
    } else if let Some(worktree) = ignored_worktree {
        Some(match git_engine::ignored_worktree_top_level_paths(&worktree.path) {
            Ok(paths) => BranchCleanupSkipReason::Ignored(paths),
            Err(_) => BranchCleanupSkipReason::StatusUnavailable,
        })
    } else if entry.worktrees.iter().any(|worktree| {
        worktree.cleanliness == BranchWorktreeCleanliness::Unavailable && !worktree.prunable
    }) {
        Some(BranchCleanupSkipReason::StatusUnavailable)
    } else if let Some(reason) = fresh_worktree_skip_reason(entry, fresh_grace) {
        Some(reason)
    } else if entry.worktrees.len() > 1 {
        Some(BranchCleanupSkipReason::MultipleWorktrees)
    } else if entry.tip_oid.is_none() {
        Some(BranchCleanupSkipReason::TipUnavailable)
    } else {
        None
    };
    if let Some(reason) = reason {
        return BranchCleanupDecision::Skip { branch_name: entry.branch_name.clone(), reason };
    }
    match &entry.tip_oid {
        Some(tip_oid) => BranchCleanupDecision::Remove {
            branch_name: entry.branch_name.clone(),
            tip_oid: tip_oid.clone(),
            verdict: Box::new(entry.verdict.clone()),
            worktree_path: entry.worktrees.first().map(|worktree| worktree.path.clone()),
        },
        None => BranchCleanupDecision::Skip {
            branch_name: entry.branch_name.clone(),
            reason: BranchCleanupSkipReason::TipUnavailable,
        },
    }
}

fn fresh_worktree_skip_reason(
    entry: &BranchHygieneEntry,
    grace: Duration,
) -> Option<BranchCleanupSkipReason> {
    if grace.is_zero() {
        return None;
    }
    entry.worktrees.iter().filter(|worktree| !worktree.prunable).find_map(|worktree| {
        match git_engine::linked_worktree_admin_is_fresh(&worktree.path, grace) {
            Ok(true) => Some(BranchCleanupSkipReason::Fresh),
            Ok(false) => None,
            Err(_) => Some(BranchCleanupSkipReason::StatusUnavailable),
        }
    })
}

fn is_removable_verdict(verdict: &BranchHygieneVerdict) -> bool {
    matches!(verdict, BranchHygieneVerdict::Landed { .. } | BranchHygieneVerdict::Superseded { .. })
}
