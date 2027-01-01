use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;
use std::path::Path;
use std::time::{Duration, SystemTime};

use git2::{Branch, BranchType, Config, ErrorCode, Oid, Reference, Repository};
use shared_errors::{BranchHygieneRejection, Error, StackRejection};
use shared_types::{
    BranchClassification, BranchCommitSummary, BranchContentEquivalence, BranchContentVerdict,
    BranchDivergedEvidence, BranchGoneUniqueContentEvidence, BranchHygieneEntry,
    BranchHygieneReport, BranchHygieneVerdict, BranchLandedEvidence, BranchScanLimitEvidence,
    BranchSupersededEvidence, BranchTipUnresolvedCause, BranchUnclassifiedReason,
    BranchWorktreeBinding, BranchWorktreeCleanliness, LandedBranch, StackMergeDetection,
    StackMergeKind, StackMergeProviderHint, compare_names,
};

use crate::checkout::reason_text;
use crate::external_filter::reporting_failed_filters;
use crate::git_environment::GitEnvironmentPolicy;
use crate::merge_cleanup::{CleanupWorktreeBlocker, SubmoduleStatus, cleanup_worktree_blocker};
use crate::ref_prefixes::{LOCAL_BRANCH_REF_PREFIX, REMOTE_BRANCH_REF_PREFIX};
use crate::repository::{git_err, open_admitted_linked_worktree, open_repository};
#[cfg(unix)]
use crate::repository::{open_worktree_admin_repository, repository_directory_error};
use crate::stack_merge_detection::{
    BoundedCommitWalk, PreparedUpstreamHistory, StackMergeDetector, UpstreamContentContainment,
    UpstreamHistory, WalkedCommit,
};
use crate::validation::validated_oid;
use crate::worktrees::{current_worktree_path, directory_missing, list_worktrees};

pub const BRANCH_HYGIENE_MAX_BRANCHES: usize = 5_000;
pub const BRANCH_HYGIENE_MAX_WORKTREES: usize = 512;
pub const BRANCH_HYGIENE_MAX_WALK_COMMITS: usize = 5_000;
pub const BRANCH_REMOVAL_BACKUP_REF_PREFIX: &str = "refs/ngg/branch-removal/";

const OPERATION: &str = "branch_hygiene";
const SHORT_OID_LENGTH: usize = 7;
const CLASSIFIER_REVISION: u32 = 2;
const GRAFTS_PATH: &str = "info/grafts";
const WORKTREE_ADMIN_TIME_OPERATION: &str = "worktree_admin_time";
const BRANCH_BOUND_RANGE: RangeInclusive<usize> = 1..=BRANCH_HYGIENE_MAX_BRANCHES;
const WORKTREE_BOUND_RANGE: RangeInclusive<usize> = 1..=BRANCH_HYGIENE_MAX_WORKTREES;
const WALK_BOUND_RANGE: RangeInclusive<usize> = 1..=BRANCH_HYGIENE_MAX_WALK_COMMITS;
const BRANCH_REMOTE_KEY: &str = "remote";
const BRANCH_MERGE_KEY: &str = "merge";
#[cfg(unix)]
const WORKTREE_ADMIN_DIRECTORY: &str = "worktrees";
const WORKTREE_REGISTRATION_MISSING: &str = "dependent worktree registration disappeared";
const WORKTREE_CONFIG_UNVERIFIED: &str = "dependent worktree metadata could not be verified";
const LOCAL_REPOSITORY_REMOTE: &str = ".";
const REMOTE_URL_SEPARATOR: char = ':';
const REMOTE_PATH_SEPARATOR: char = '/';
const UNRESOLVED_TIP_NEITHER_DIRECT_NOR_SYMBOLIC: &str =
    "branch ref has neither a direct nor a symbolic target";

pub fn protected_worktree_base_branches(repo_path: &str) -> Result<BTreeSet<String>, Error> {
    let repository = open_repository(repo_path)?;
    let mut protected = BTreeSet::new();
    for worktree in list_worktrees(repo_path)? {
        let Some(branch_name) = worktree.branch_name.as_deref() else {
            continue;
        };
        let config = dependent_worktree_config(&repository, &worktree)?;
        let Some(merge_ref) = configured_branch_value(&config, branch_name, BRANCH_MERGE_KEY)?
        else {
            continue;
        };
        if let Some(base_branch) = merge_ref.strip_prefix(LOCAL_BRANCH_REF_PREFIX)
            && base_branch != branch_name
        {
            match repository.find_branch(base_branch, BranchType::Local) {
                Ok(_) => {
                    protected.insert(base_branch.to_owned());
                }
                Err(error) if error.code() == ErrorCode::NotFound => {}
                Err(error) => return Err(git_err(OPERATION, error)),
            }
        }
    }
    Ok(protected)
}

fn dependent_worktree_config(
    repository: &Repository,
    worktree: &shared_types::Worktree,
) -> Result<Config, Error> {
    if worktree.unavailable_reason == Some(shared_types::WorktreeUnavailableReason::Missing) {
        let names = repository.worktrees().map_err(|error| git_err(OPERATION, error))?;
        let mut registered = None;
        for name in names.iter() {
            let name = name.map_err(|error| git_err(OPERATION, error))?;
            let candidate =
                repository.find_worktree(name).map_err(|error| git_err(OPERATION, error))?;
            if candidate.path() == Path::new(&worktree.path) {
                if registered.is_some() {
                    return Err(unverified_worktree_config());
                }
                registered = Some(missing_worktree_config(repository, name)?);
            }
        }
        return registered.ok_or_else(|| Error::Worktree {
            operation: OPERATION,
            detail: WORKTREE_REGISTRATION_MISSING.to_owned(),
        });
    }
    let dependent = open_admitted_linked_worktree(Path::new(&worktree.path), OPERATION)?;
    dependent.config().map_err(|error| git_err(OPERATION, error))
}

fn unverified_worktree_config() -> Error {
    Error::Worktree { operation: OPERATION, detail: WORKTREE_CONFIG_UNVERIFIED.to_owned() }
}

#[cfg(unix)]
fn missing_worktree_config(repository: &Repository, name: &str) -> Result<Config, Error> {
    use std::os::unix::fs::MetadataExt;

    let mut components = Path::new(name).components();
    if !matches!(components.next(), Some(std::path::Component::Normal(_)))
        || components.next().is_some()
    {
        return Err(unverified_worktree_config());
    }
    let common = repository
        .commondir()
        .canonicalize()
        .map_err(|error| repository_directory_error(repository.commondir(), error))?;
    let parent = common.join(WORKTREE_ADMIN_DIRECTORY);
    let admin = parent.join(name);
    let directories = [&common, &parent, &admin];
    let mut identities = Vec::with_capacity(directories.len());
    for directory in directories {
        let metadata = directory
            .symlink_metadata()
            .map_err(|error| repository_directory_error(directory, error))?;
        if !metadata.is_dir() {
            return Err(unverified_worktree_config());
        }
        identities.push((metadata.dev(), metadata.ino()));
    }
    let dependent = open_worktree_admin_repository(&admin, OPERATION)?;
    for (opened, expected) in [(dependent.path(), &admin), (dependent.commondir(), &common)] {
        let canonical =
            opened.canonicalize().map_err(|error| repository_directory_error(opened, error))?;
        if &canonical != expected {
            return Err(unverified_worktree_config());
        }
    }
    let config = dependent
        .config()
        .and_then(|mut config| config.snapshot())
        .map_err(|error| git_err(OPERATION, error))?;
    for (directory, identity) in directories.into_iter().zip(identities) {
        let metadata = directory
            .symlink_metadata()
            .map_err(|error| repository_directory_error(directory, error))?;
        if !metadata.is_dir() || (metadata.dev(), metadata.ino()) != identity {
            return Err(unverified_worktree_config());
        }
    }
    Ok(config)
}

#[cfg(not(unix))]
fn missing_worktree_config(_repository: &Repository, _name: &str) -> Result<Config, Error> {
    Err(unverified_worktree_config())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BranchHygieneLimits {
    max_branches: usize,
    max_worktrees: usize,
    max_walk_commits: usize,
}

impl BranchHygieneLimits {
    pub fn standard() -> Self {
        Self {
            max_branches: BRANCH_HYGIENE_MAX_BRANCHES,
            max_worktrees: BRANCH_HYGIENE_MAX_WORKTREES,
            max_walk_commits: BRANCH_HYGIENE_MAX_WALK_COMMITS,
        }
    }

    pub fn bounded(
        max_branches: usize,
        max_worktrees: usize,
        max_walk_commits: usize,
    ) -> Result<Self, Error> {
        check_bound(&BRANCH_BOUND_RANGE, max_branches)?;
        check_bound(&WORKTREE_BOUND_RANGE, max_worktrees)?;
        check_bound(&WALK_BOUND_RANGE, max_walk_commits)?;
        Ok(Self { max_branches, max_worktrees, max_walk_commits })
    }

    pub fn max_branches(&self) -> usize {
        self.max_branches
    }

    pub fn max_worktrees(&self) -> usize {
        self.max_worktrees
    }

    pub fn max_walk_commits(&self) -> usize {
        self.max_walk_commits
    }
}

struct ListedBranch {
    full_ref: String,
    branch_name: String,
    tip: Oid,
    is_head: bool,
    tip_commit: TipCommit,
}

struct UnresolvedBranch {
    branch_name: String,
    is_head: bool,
    cause: BranchTipUnresolvedCause,
}

enum TipCommit {
    Readable { last_activity_unix_seconds: i64 },
    Unreadable { message: String },
}

enum BoundedWalk {
    Commits(Vec<WalkedCommit>),
    Exceeded(BranchScanLimitEvidence),
}

enum DetectionOutcome {
    Detected(StackMergeDetection),
    Exceeded(BranchScanLimitEvidence),
}

#[derive(PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
struct ReferenceTarget {
    name: Vec<u8>,
    target: Option<String>,
}

struct ScannedBranch {
    branch: ListedBranch,
    upstream: Result<Option<UpstreamBinding>, Error>,
    linked_at_base: bool,
}

pub struct LocalBranchScan {
    repo_path: String,
    repository: Repository,
    base_ref: String,
    base_ref_name: String,
    base_tip: Oid,
    branches: Vec<ScannedBranch>,
    unresolved: Vec<UnresolvedBranch>,
    bindings: BTreeMap<String, Vec<BranchWorktreeBinding>>,
    limits: BranchHygieneLimits,
}

pub(crate) fn landed_note(
    repository: &Repository,
    branch_name: &str,
) -> Result<Option<LandedBranch>, Error> {
    let failed = |err| git_err(OPERATION, err);
    let Some(path) = repository.workdir().and_then(Path::to_str) else {
        return Ok(None);
    };
    let defaults = crate::branches::default_branch_names(repository)?;
    let mut bases = Vec::new();
    match repository.head() {
        _ if crate::own_head::is_borrowed(repository) => bases.extend(
            crate::own_head::own_branch(repository)?
                .map(|branch| format!("{LOCAL_BRANCH_REF_PREFIX}{branch}")),
        ),
        Ok(head) => bases.push(head.name().map_err(failed)?.to_owned()),
        Err(err) if matches!(err.code(), ErrorCode::NotFound | ErrorCode::UnbornBranch) => {}
        Err(err) => return Err(failed(err)),
    }
    for remote in repository.branches(Some(BranchType::Remote)).map_err(failed)? {
        let (remote, _) = remote.map_err(failed)?;
        let name = remote.get().name().map_err(failed)?;
        let short = name
            .strip_prefix(REMOTE_BRANCH_REF_PREFIX)
            .and_then(|tail| tail.split_once(REMOTE_PATH_SEPARATOR));
        if short.is_some_and(|(_, short)| defaults.iter().any(|default| default == short)) {
            bases.push(name.to_owned());
        }
    }
    for base in bases {
        let evidence =
            match classify_local_branch(path, &base, branch_name, BranchHygieneLimits::standard())?
            {
                BranchHygieneVerdict::Landed { evidence }
                | BranchHygieneVerdict::Gone {
                    content: BranchContentVerdict::Landed { evidence },
                    ..
                } => evidence,
                _ => continue,
            };
        let Some(landing) = evidence.matched.last() else {
            continue;
        };
        let oid = &landing.upstream_commit_oid;
        let commit = repository.find_commit(validated_oid(oid)?).map_err(failed)?;
        let message = String::from_utf8_lossy(commit.message_bytes());
        let subject: String = message.lines().take(1).collect();
        let target = base
            .trim_start_matches(LOCAL_BRANCH_REF_PREFIX)
            .trim_start_matches(REMOTE_BRANCH_REF_PREFIX);
        return Ok(Some(LandedBranch {
            branch: branch_name.to_owned(),
            commit: oid.chars().take(SHORT_OID_LENGTH).collect(),
            target: target.to_owned(),
            subject,
        }));
    }
    Ok(None)
}

pub fn scan_local_branches(
    repo_path: &str,
    base_ref: &str,
    limits: BranchHygieneLimits,
) -> Result<LocalBranchScan, Error> {
    validate_base_ref(base_ref)?;
    let repository = open_repository(repo_path)?;
    let base_reference = resolve_base_reference(&repository, base_ref)?;
    let base_ref_name = reference_name(&base_reference)?;
    let base_tip = base_reference.peel_to_commit().map_err(|err| git_err(OPERATION, err))?.id();
    drop(base_reference);

    let (listed, unresolved) = listed_branches(&repository, &base_ref_name, &limits)?;
    let bindings = worktree_bindings(repo_path, &limits)?;
    let branches = listed
        .into_iter()
        .map(|branch| {
            let linked_at_base = branch.tip == base_tip
                && bindings
                    .get(&branch.branch_name)
                    .is_some_and(|worktrees| worktrees.iter().any(|worktree| !worktree.is_main));
            let upstream = upstream_binding(&repository, &branch);
            ScannedBranch { branch, upstream, linked_at_base }
        })
        .collect();

    Ok(LocalBranchScan {
        repo_path: repo_path.to_owned(),
        repository,
        base_ref: base_ref.to_owned(),
        base_ref_name,
        base_tip,
        branches,
        unresolved,
        bindings,
        limits,
    })
}

impl LocalBranchScan {
    pub fn cache_material(&self) -> Result<Option<BTreeMap<String, Vec<u8>>>, Error> {
        let grafted =
            self.repository.commondir().join(GRAFTS_PATH).try_exists().map_err(|error| {
                Error::Repo { operation: OPERATION, path: None, detail: error.to_string() }
            })?;
        if grafted || self.repository.is_shallow() {
            return Ok(None);
        }
        let mut all_refs = None;
        let mut material = BTreeMap::new();
        for ScannedBranch { branch, upstream, linked_at_base } in &self.branches {
            let gone = matches!(upstream, Ok(Some(binding)) if !binding.present);
            if gone && all_refs.is_none() {
                all_refs = Some(self.reference_targets()?);
            }
            let upstream = upstream
                .as_ref()
                .map(|binding| binding.as_ref().map(|binding| (&binding.ref_name, binding.present)))
                .map_err(ToString::to_string);
            let creation = branch_creation(&self.repository, &branch.full_ref)
                .map(|creation| creation.map(|oid| oid.to_string()))
                .map_err(|error| error.to_string());
            let bytes = serde_json::to_vec(&(
                CLASSIFIER_REVISION,
                &branch.branch_name,
                branch.tip.to_string(),
                self.base_tip.to_string(),
                self.limits.max_walk_commits,
                upstream,
                linked_at_base,
                creation,
                all_refs.as_ref().filter(|_| gone),
            ))
            .map_err(|error| Error::Validation { reason: error.to_string() })?;
            material.insert(branch.branch_name.clone(), bytes);
        }
        Ok(Some(material))
    }

    fn reference_targets(&self) -> Result<Vec<ReferenceTarget>, Error> {
        let mut targets = Vec::new();
        for reference in self.repository.references().map_err(|err| git_err(OPERATION, err))? {
            let reference = reference.map_err(|err| git_err(OPERATION, err))?;
            let name = reference.name_bytes();
            if crate::ref_ledger::is_recovery_ref_bytes(name) {
                continue;
            }
            targets.push(ReferenceTarget {
                name: name.to_vec(),
                target: reference.target().map(|target| target.to_string()),
            });
        }
        targets.sort();
        Ok(targets)
    }

    pub fn classify(
        self,
        mut known: BTreeMap<String, BranchClassification>,
    ) -> Result<(BranchHygieneReport, Vec<BranchClassification>), Error> {
        let mut detector = None;
        let mut computed = Vec::new();
        let mut entries = Vec::with_capacity(self.branches.len() + self.unresolved.len());
        for branch in self.unresolved {
            entries.push(unresolved_hygiene_entry(branch, &self.bindings));
        }
        for ScannedBranch { branch, upstream, linked_at_base } in self.branches {
            let upstream_ref = match &upstream {
                Ok(Some(binding)) if !linked_at_base => Some(binding.ref_name.clone()),
                _ => None,
            };
            let classification = match known.remove(&branch.branch_name) {
                Some(classification) => classification,
                None => {
                    let open = match detector.take() {
                        Some(open) => open,
                        None => {
                            StackMergeDetector::open(&self.repo_path, self.limits.max_walk_commits)?
                        }
                    };
                    let verdict = if linked_at_base {
                        BranchHygieneVerdict::Fresh
                    } else {
                        classify_listed_branch(
                            &self.repository,
                            &open,
                            &branch,
                            upstream,
                            self.base_tip,
                        )
                    };
                    detector = Some(open);
                    let commits_since_fork = since_fork_count(
                        &self.repository,
                        self.base_tip,
                        &branch.full_ref,
                        branch.tip,
                        &verdict,
                        self.limits.max_walk_commits,
                    )?;
                    let classification = BranchClassification {
                        branch_name: branch.branch_name.clone(),
                        verdict,
                        commits_since_fork,
                    };
                    if !is_refused(&classification.verdict) {
                        computed.push(classification.clone());
                    }
                    classification
                }
            };
            entries.push(hygiene_entry(branch, upstream_ref, classification, &self.bindings));
        }
        entries.sort_by(|left, right| compare_names(&left.branch_name, &right.branch_name));

        let report = BranchHygieneReport {
            base_ref: self.base_ref,
            base_ref_name: self.base_ref_name,
            base_tip_oid: self.base_tip.to_string(),
            entries,
            health: None,
        };
        Ok((report, computed))
    }
}

fn is_refused(verdict: &BranchHygieneVerdict) -> bool {
    matches!(
        verdict,
        BranchHygieneVerdict::Unclassified {
            reason: BranchUnclassifiedReason::ClassificationRefused { .. }
        } | BranchHygieneVerdict::Gone {
            content: BranchContentVerdict::Unclassified {
                reason: BranchUnclassifiedReason::ClassificationRefused { .. }
            },
            ..
        }
    )
}

pub fn branch_divergences(
    repo_path: &str,
    base_tip_oid: &str,
    tip_oids: &[String],
) -> Result<Vec<Option<(usize, usize)>>, Error> {
    let repository = open_repository(repo_path)?;
    let base = crate::validation::parse_repository_oid(&repository, base_tip_oid)
        .map_err(|error| git_err(OPERATION, error))?;
    Ok(tip_oids
        .iter()
        .map(|tip_oid| {
            let tip = crate::validation::parse_repository_oid(&repository, tip_oid).ok()?;
            repository.graph_ahead_behind(tip, base).ok()
        })
        .collect())
}

pub fn branch_tip_activity(repo_path: &str, tip_oid: &str) -> Result<i64, Error> {
    let repository = open_repository(repo_path)?;
    let tip = crate::validation::parse_repository_oid(&repository, tip_oid)
        .map_err(|error| git_err(OPERATION, error))?;
    let commit = repository.find_commit(tip).map_err(|error| git_err(OPERATION, error))?;
    Ok(commit.time().seconds())
}

pub fn classify_local_branch(
    repo_path: &str,
    base_ref: &str,
    branch_name: &str,
    limits: BranchHygieneLimits,
) -> Result<BranchHygieneVerdict, Error> {
    validate_base_ref(base_ref)?;
    let repository = open_repository(repo_path)?;
    let base_reference = resolve_base_reference(&repository, base_ref)?;
    let base_tip = base_reference.peel_to_commit().map_err(|err| git_err(OPERATION, err))?.id();

    let repository_branch = match repository.find_branch(branch_name, BranchType::Local) {
        Ok(branch) => branch,
        Err(err) if err.code() == ErrorCode::NotFound => {
            return Err(Error::GitRefNotFound {
                operation: OPERATION,
                git_ref: format!("{LOCAL_BRANCH_REF_PREFIX}{branch_name}"),
            });
        }
        Err(err) => return Err(git_err(OPERATION, err)),
    };
    match branch_listing(&repository, &repository_branch)? {
        BranchListing::Unresolved(unresolved) => Ok(BranchHygieneVerdict::Unclassified {
            reason: BranchUnclassifiedReason::TipUnresolved { cause: unresolved.cause },
        }),
        BranchListing::Listed(current_branch) => {
            if current_branch.tip == base_tip {
                for worktree in list_worktrees(repo_path)? {
                    if worktree.prunable
                        || worktree.unavailable_reason.is_some()
                        || worktree.branch_name.as_deref() != Some(branch_name)
                    {
                        continue;
                    }
                    if open_repository(&worktree.path)?.is_worktree() {
                        return Ok(BranchHygieneVerdict::Fresh);
                    }
                }
            }
            let detector = StackMergeDetector::open(repo_path, limits.max_walk_commits)?;
            let upstream = upstream_binding(&repository, &current_branch);
            Ok(classify_listed_branch(&repository, &detector, &current_branch, upstream, base_tip))
        }
    }
}

pub fn linked_worktree_admin_is_fresh(path: &str, grace: Duration) -> Result<bool, Error> {
    let repository = open_repository(path)?;
    if !repository.is_worktree() {
        return Ok(false);
    }
    let metadata = std::fs::metadata(repository.path()).map_err(|error| Error::Worktree {
        operation: WORKTREE_ADMIN_TIME_OPERATION,
        detail: error.to_string(),
    })?;
    let created = metadata.created().map_err(|error| Error::Worktree {
        operation: WORKTREE_ADMIN_TIME_OPERATION,
        detail: error.to_string(),
    })?;
    let age = SystemTime::now().duration_since(created).map_err(|error| Error::Worktree {
        operation: WORKTREE_ADMIN_TIME_OPERATION,
        detail: error.to_string(),
    })?;
    Ok(age < grace)
}

fn classify_listed_branch(
    repository: &Repository,
    detector: &StackMergeDetector,
    branch: &ListedBranch,
    upstream: Result<Option<UpstreamBinding>, Error>,
    base_tip: Oid,
) -> BranchHygieneVerdict {
    let upstream = match upstream {
        Ok(upstream) => upstream,
        Err(error) => return refused(&error),
    };
    let content = match branch_content(repository, detector, branch, base_tip) {
        Ok(content) => content,
        Err(error) => return refused(&error),
    };
    match upstream {
        Some(binding) if !binding.present => {
            let unique_content = match gone_unique_content(repository, branch, &content) {
                Ok(evidence) => evidence,
                Err(error) => return refused(&error),
            };
            BranchHygieneVerdict::Gone { upstream_ref: binding.ref_name, content, unique_content }
        }
        _ => present_verdict(content),
    }
}

fn is_contained_in_base(content: &BranchContentVerdict) -> bool {
    matches!(content, BranchContentVerdict::Landed { .. } | BranchContentVerdict::Superseded { .. })
}

fn gone_unique_content(
    repository: &Repository,
    branch: &ListedBranch,
    content: &BranchContentVerdict,
) -> Result<Option<BranchGoneUniqueContentEvidence>, Error> {
    if is_contained_in_base(content) {
        return Ok(None);
    }
    if branch_tip_reachable_from_other_ref(repository, branch)? {
        return Ok(None);
    }
    Ok(Some(BranchGoneUniqueContentEvidence { unreachable_commit_oid: branch.tip.to_string() }))
}

fn is_branch_own_ref(name: &str, branch: &ListedBranch) -> bool {
    name == branch.full_ref
}

fn is_removal_backup_ref(name: &str) -> bool {
    name.starts_with(BRANCH_REMOVAL_BACKUP_REF_PREFIX)
}

fn branch_tip_reachable_from_other_ref(
    repository: &Repository,
    branch: &ListedBranch,
) -> Result<bool, Error> {
    let references = repository.references().map_err(|err| git_err(OPERATION, err))?;
    for reference in references {
        let reference = reference.map_err(|err| git_err(OPERATION, err))?;
        let name = reference.name().map_err(|err| git_err(OPERATION, err))?;
        if is_branch_own_ref(name, branch)
            || is_removal_backup_ref(name)
            || crate::ref_ledger::is_recovery_ref(name)
        {
            continue;
        }
        let Some(target) = reference.target() else { continue };
        if target == branch.tip {
            return Ok(true);
        }
        if repository
            .graph_descendant_of(target, branch.tip)
            .map_err(|err| git_err(OPERATION, err))?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn validate_base_ref(base_ref: &str) -> Result<(), Error> {
    if base_ref.is_empty() || base_ref.chars().any(char::is_control) {
        return Err(Error::BranchHygiene { reason: BranchHygieneRejection::BaseRefMalformed });
    }
    Ok(())
}

fn resolve_base_reference<'repository>(
    repository: &'repository Repository,
    base_ref: &str,
) -> Result<Reference<'repository>, Error> {
    match repository.resolve_reference_from_short_name(base_ref) {
        Ok(reference) => Ok(reference),
        Err(err) if err.code() == ErrorCode::NotFound || err.code() == ErrorCode::InvalidSpec => {
            Err(Error::BranchHygiene {
                reason: BranchHygieneRejection::BaseRefUnresolved {
                    base_ref: base_ref.to_string(),
                },
            })
        }
        Err(err) => Err(git_err(OPERATION, err)),
    }
}

fn listed_branches(
    repository: &Repository,
    base_ref_name: &str,
    limits: &BranchHygieneLimits,
) -> Result<(Vec<ListedBranch>, Vec<UnresolvedBranch>), Error> {
    let branches =
        repository.branches(Some(BranchType::Local)).map_err(|err| git_err(OPERATION, err))?;
    let mut listed = Vec::new();
    let mut unresolved = Vec::new();
    let mut count = 0usize;
    for entry in branches {
        let (branch, _) = entry.map_err(|err| git_err(OPERATION, err))?;
        count += 1;
        if count > limits.max_branches {
            continue;
        }
        let full_ref = reference_name(branch.get())?;
        if full_ref == base_ref_name {
            continue;
        }
        match branch_listing(repository, &branch)? {
            BranchListing::Listed(branch) => listed.push(branch),
            BranchListing::Unresolved(branch) => unresolved.push(branch),
        }
    }
    if count > limits.max_branches {
        return Err(Error::BranchHygiene {
            reason: BranchHygieneRejection::TooManyLocalBranches {
                count,
                max: limits.max_branches,
            },
        });
    }
    Ok((listed, unresolved))
}

enum BranchListing {
    Listed(ListedBranch),
    Unresolved(UnresolvedBranch),
}

fn branch_listing(repository: &Repository, branch: &Branch<'_>) -> Result<BranchListing, Error> {
    let full_ref = reference_name(branch.get())?;
    let branch_name = branch_short_name(branch)?;
    let is_head = crate::own_head::is_head(repository, branch);
    let Some(tip) = branch.get().target() else {
        return Ok(BranchListing::Unresolved(UnresolvedBranch {
            branch_name,
            is_head,
            cause: branch_tip_unresolved_cause(branch.get()),
        }));
    };
    let tip_commit = match repository.find_commit(tip) {
        Ok(commit) => TipCommit::Readable { last_activity_unix_seconds: commit.time().seconds() },
        Err(err) => TipCommit::Unreadable { message: git_err(OPERATION, err).to_string() },
    };
    Ok(BranchListing::Listed(ListedBranch { full_ref, branch_name, tip, is_head, tip_commit }))
}

fn branch_tip_unresolved_cause(reference: &Reference<'_>) -> BranchTipUnresolvedCause {
    match reference.symbolic_target() {
        Ok(Some(_)) => BranchTipUnresolvedCause::Symbolic,
        Ok(None) => BranchTipUnresolvedCause::Other {
            message: UNRESOLVED_TIP_NEITHER_DIRECT_NOR_SYMBOLIC.to_string(),
        },
        Err(err) => {
            BranchTipUnresolvedCause::Other { message: git_err(OPERATION, err).to_string() }
        }
    }
}

fn unresolved_hygiene_entry(
    branch: UnresolvedBranch,
    bindings: &BTreeMap<String, Vec<BranchWorktreeBinding>>,
) -> BranchHygieneEntry {
    let worktrees = branch_worktrees(bindings, &branch.branch_name);
    let (worktree, worktree_path, worktree_paths, worktree_dirty) = binding_summary(&worktrees);
    BranchHygieneEntry {
        worktree,
        worktrees,
        branch_name: branch.branch_name,
        tip_oid: None,
        is_head: branch.is_head,
        upstream_ref: None,
        last_activity_unix_seconds: None,
        verdict: BranchHygieneVerdict::Unclassified {
            reason: BranchUnclassifiedReason::TipUnresolved { cause: branch.cause },
        },
        worktree_path,
        worktree_paths,
        worktree_dirty,
        commits_since_fork: None,
    }
}

fn hygiene_entry(
    branch: ListedBranch,
    upstream_ref: Option<String>,
    classification: BranchClassification,
    bindings: &BTreeMap<String, Vec<BranchWorktreeBinding>>,
) -> BranchHygieneEntry {
    let worktrees = branch_worktrees(bindings, &branch.branch_name);
    let (worktree, worktree_path, worktree_paths, worktree_dirty) = binding_summary(&worktrees);
    let last_activity_unix_seconds = match branch.tip_commit {
        TipCommit::Readable { last_activity_unix_seconds } => Some(last_activity_unix_seconds),
        TipCommit::Unreadable { .. } => None,
    };
    BranchHygieneEntry {
        worktree,
        worktrees,
        branch_name: branch.branch_name,
        tip_oid: Some(branch.tip.to_string()),
        is_head: branch.is_head,
        upstream_ref,
        last_activity_unix_seconds,
        verdict: classification.verdict,
        worktree_path,
        worktree_paths,
        worktree_dirty,
        commits_since_fork: classification.commits_since_fork,
    }
}

fn branch_worktrees(
    bindings: &BTreeMap<String, Vec<BranchWorktreeBinding>>,
    branch_name: &str,
) -> Vec<BranchWorktreeBinding> {
    match bindings.get(branch_name) {
        Some(worktrees) => worktrees.clone(),
        None => Vec::new(),
    }
}

fn binding_summary(
    worktrees: &[BranchWorktreeBinding],
) -> (Option<BranchWorktreeBinding>, Option<String>, Vec<String>, Option<bool>) {
    let paths = worktrees.iter().map(|worktree| worktree.path.clone()).collect::<Vec<_>>();
    let dirty = if worktrees
        .iter()
        .any(|worktree| worktree.cleanliness == BranchWorktreeCleanliness::Dirty)
    {
        Some(true)
    } else if worktrees.is_empty()
        || worktrees
            .iter()
            .any(|worktree| worktree.cleanliness == BranchWorktreeCleanliness::Unavailable)
    {
        None
    } else {
        Some(false)
    };
    (worktrees.first().cloned(), paths.first().cloned(), paths, dirty)
}

fn since_fork_count(
    repository: &Repository,
    base_tip: Oid,
    branch_ref: &str,
    branch_tip: Oid,
    verdict: &BranchHygieneVerdict,
    max_walk_commits: usize,
) -> Result<Option<usize>, Error> {
    match verdict {
        BranchHygieneVerdict::Landed { evidence }
            if evidence.equivalence == BranchContentEquivalence::Reachable =>
        {
            reachable_since_fork_count(
                repository,
                base_tip,
                branch_ref,
                branch_tip,
                max_walk_commits,
            )
        }
        BranchHygieneVerdict::Gone { content, .. } => match content {
            BranchContentVerdict::Landed { evidence }
                if evidence.equivalence == BranchContentEquivalence::Reachable =>
            {
                reachable_since_fork_count(
                    repository,
                    base_tip,
                    branch_ref,
                    branch_tip,
                    max_walk_commits,
                )
            }
            BranchContentVerdict::Unclassified { .. } => Ok(None),
            _ => since_fork_from_merge_base(repository, base_tip, branch_tip),
        },
        BranchHygieneVerdict::Unclassified { .. } => Ok(None),
        _ => since_fork_from_merge_base(repository, base_tip, branch_tip),
    }
}

fn since_fork_from_merge_base(
    repository: &Repository,
    base_tip: Oid,
    branch_tip: Oid,
) -> Result<Option<usize>, Error> {
    let fork = match repository.merge_base(base_tip, branch_tip) {
        Ok(fork) => fork,
        Err(error) if error.code() == ErrorCode::NotFound => {
            let (ahead, _) = repository
                .graph_ahead_behind(branch_tip, base_tip)
                .map_err(|error| git_err(OPERATION, error))?;
            return Ok(Some(ahead));
        }
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    let (ahead, _) = repository
        .graph_ahead_behind(branch_tip, fork)
        .map_err(|error| git_err(OPERATION, error))?;
    Ok(Some(ahead))
}

fn reachable_since_fork_count(
    repository: &Repository,
    base_tip: Oid,
    branch_ref: &str,
    branch_tip: Oid,
    max_walk_commits: usize,
) -> Result<Option<usize>, Error> {
    if base_tip == branch_tip {
        return since_branch_creation_count(repository, branch_ref, branch_tip);
    }
    let DescendantScan::Complete(descendants) =
        descendants_of_tip(repository, base_tip, branch_tip, max_walk_commits)?
    else {
        return Ok(None);
    };
    let mut current =
        repository.find_commit(base_tip).map_err(|error| git_err(OPERATION, error))?;
    for _ in 0..max_walk_commits {
        for index in 1..current.parent_count() {
            let side = current.parent_id(index).map_err(|error| git_err(OPERATION, error))?;
            if descendants.contains(&side) {
                let first = current.parent_id(0).map_err(|error| git_err(OPERATION, error))?;
                let fork = repository
                    .merge_base(first, branch_tip)
                    .map_err(|error| git_err(OPERATION, error))?;
                let (ahead, _) = repository
                    .graph_ahead_behind(branch_tip, fork)
                    .map_err(|error| git_err(OPERATION, error))?;
                return Ok(Some(ahead));
            }
        }
        if current.parent_count() == 0 {
            return since_branch_creation_count(repository, branch_ref, branch_tip);
        }
        current = current.parent(0).map_err(|error| git_err(OPERATION, error))?;
    }
    Ok(None)
}

enum DescendantScan {
    Complete(BTreeSet<Oid>),
    Exceeded,
}

fn descendants_of_tip(
    repository: &Repository,
    base_tip: Oid,
    branch_tip: Oid,
    max_walk_commits: usize,
) -> Result<DescendantScan, Error> {
    let mut walk = repository.revwalk().map_err(|error| git_err(OPERATION, error))?;
    walk.push(base_tip).map_err(|error| git_err(OPERATION, error))?;
    let tip = repository.find_commit(branch_tip).map_err(|error| git_err(OPERATION, error))?;
    for parent in tip.parent_ids() {
        walk.hide(parent).map_err(|error| git_err(OPERATION, error))?;
    }
    let mut children: BTreeMap<Oid, Vec<Oid>> = BTreeMap::new();
    for (walked, oid) in walk.enumerate() {
        if walked >= max_walk_commits {
            return Ok(DescendantScan::Exceeded);
        }
        let oid = oid.map_err(|error| git_err(OPERATION, error))?;
        let commit = repository.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
        for parent in commit.parent_ids() {
            children.entry(parent).or_default().push(oid);
        }
    }
    let mut descendants = BTreeSet::from([branch_tip]);
    let mut pending = vec![branch_tip];
    while let Some(oid) = pending.pop() {
        for child in children.get(&oid).into_iter().flatten() {
            if descendants.insert(*child) {
                pending.push(*child);
            }
        }
    }
    Ok(DescendantScan::Complete(descendants))
}

fn branch_creation(repository: &Repository, branch_ref: &str) -> Result<Option<Oid>, Error> {
    let reflog = match repository.reflog(branch_ref) {
        Ok(reflog) => reflog,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    let Some(created) = reflog.len().checked_sub(1).and_then(|index| reflog.get(index)) else {
        return Ok(None);
    };
    Ok(created.id_old().is_zero().then(|| created.id_new()))
}

fn since_branch_creation_count(
    repository: &Repository,
    branch_ref: &str,
    branch_tip: Oid,
) -> Result<Option<usize>, Error> {
    let Some(creation) = branch_creation(repository, branch_ref)? else {
        return Ok(None);
    };
    if creation == branch_tip {
        return Ok(None);
    }
    match repository.find_commit(creation) {
        Ok(_) => {}
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(git_err(OPERATION, error)),
    }
    let descended = repository
        .graph_descendant_of(branch_tip, creation)
        .map_err(|error| git_err(OPERATION, error))?;
    if !descended {
        return Ok(None);
    }
    let (count, _) = repository
        .graph_ahead_behind(branch_tip, creation)
        .map_err(|error| git_err(OPERATION, error))?;
    Ok(Some(count))
}

fn refused(error: &Error) -> BranchHygieneVerdict {
    BranchHygieneVerdict::Unclassified {
        reason: BranchUnclassifiedReason::ClassificationRefused { message: error.to_string() },
    }
}

fn scan_limited(evidence: BranchScanLimitEvidence) -> BranchContentVerdict {
    BranchContentVerdict::Unclassified {
        reason: BranchUnclassifiedReason::ScanLimitExceeded { evidence },
    }
}

fn branch_content(
    repository: &Repository,
    detector: &StackMergeDetector,
    branch: &ListedBranch,
    base_tip: Oid,
) -> Result<BranchContentVerdict, Error> {
    if let TipCommit::Unreadable { message } = &branch.tip_commit {
        return Ok(BranchContentVerdict::Unclassified {
            reason: BranchUnclassifiedReason::ClassificationRefused { message: message.clone() },
        });
    }
    classify_content(repository, detector, branch, base_tip)
}

fn classify_content(
    repository: &Repository,
    detector: &StackMergeDetector,
    branch: &ListedBranch,
    base_tip: Oid,
) -> Result<BranchContentVerdict, Error> {
    let tip_oid = branch.tip.to_string();
    let base_oid = base_tip.to_string();

    if branch.tip == base_tip
        || repository
            .graph_descendant_of(base_tip, branch.tip)
            .map_err(|err| git_err(OPERATION, err))?
    {
        return Ok(BranchContentVerdict::Landed {
            evidence: BranchLandedEvidence {
                equivalence: BranchContentEquivalence::Reachable,
                base_tip_oid: base_oid,
                matched: Vec::new(),
            },
        });
    }

    let fork = match repository.merge_base(branch.tip, base_tip) {
        Ok(fork) => fork,
        Err(err) if err.code() == ErrorCode::NotFound => {
            let commits = match bounded_walk(detector, &tip_oid, &[])? {
                BoundedWalk::Commits(commits) => commits,
                BoundedWalk::Exceeded(evidence) => return Ok(scan_limited(evidence)),
            };
            let branch_paths = union_paths(&commits);
            return Ok(BranchContentVerdict::Diverged {
                evidence: BranchDivergedEvidence {
                    fork_oid: None,
                    branch_commits_since_fork: summaries(commits),
                    unmerged_paths: branch_paths.clone(),
                    branch_paths_since_fork: branch_paths,
                    conflicting_paths: Vec::new(),
                },
            });
        }
        Err(err) => return Err(git_err(OPERATION, err)),
    };
    let fork_oid = fork.to_string();
    let excluded = [fork_oid.clone(), base_oid.clone()];

    let containment = detector.upstream_content_containment(&tip_oid, &fork_oid, &base_oid)?;
    let (unmerged_paths, conflicting_paths) = match containment {
        UpstreamContentContainment::NoContribution => {
            return Ok(BranchContentVerdict::Landed {
                evidence: BranchLandedEvidence {
                    equivalence: BranchContentEquivalence::TreeEquivalence,
                    base_tip_oid: base_oid,
                    matched: Vec::new(),
                },
            });
        }
        UpstreamContentContainment::Contained { branch_paths } => {
            return superseded_or_landed(detector, branch, &fork_oid, &base_oid, branch_paths);
        }
        UpstreamContentContainment::Divergent { unmerged_paths } => {
            (Some(unmerged_paths), Vec::new())
        }
        UpstreamContentContainment::Conflicted { conflicting_paths } => (None, conflicting_paths),
    };

    let commits = match bounded_walk(detector, &tip_oid, &excluded)? {
        BoundedWalk::Commits(commits) => commits,
        BoundedWalk::Exceeded(evidence) => return Ok(scan_limited(evidence)),
    };
    let branch_paths = union_paths(&commits);
    Ok(BranchContentVerdict::Diverged {
        evidence: BranchDivergedEvidence {
            fork_oid: Some(fork_oid),
            branch_commits_since_fork: summaries(commits),
            unmerged_paths: match unmerged_paths {
                Some(paths) => paths,
                None => branch_paths.clone(),
            },
            branch_paths_since_fork: branch_paths,
            conflicting_paths,
        },
    })
}

fn superseded_or_landed(
    detector: &StackMergeDetector,
    branch: &ListedBranch,
    fork_oid: &str,
    base_oid: &str,
    superseded_paths: Vec<String>,
) -> Result<BranchContentVerdict, Error> {
    let tip_oid = branch.tip.to_string();
    let history = match detector.upstream_history(base_oid, fork_oid)? {
        PreparedUpstreamHistory::Complete(history) => history,
        PreparedUpstreamHistory::BoundExceeded { max_commits } => {
            return Ok(scan_limited(BranchScanLimitEvidence {
                walked_from_oid: base_oid.to_string(),
                max_commits,
            }));
        }
    };
    let detection = match branch_detection(detector, branch, &tip_oid, &history)? {
        DetectionOutcome::Detected(detection) => detection,
        DetectionOutcome::Exceeded(evidence) => return Ok(scan_limited(evidence)),
    };
    let landed =
        |equivalence: BranchContentEquivalence, matched: Vec<_>| BranchContentVerdict::Landed {
            evidence: BranchLandedEvidence {
                equivalence,
                base_tip_oid: base_oid.to_string(),
                matched,
            },
        };
    let matched = match detection {
        StackMergeDetection::Merged { merge_kind, matched } => {
            return Ok(landed(equivalence_of(merge_kind), matched));
        }
        StackMergeDetection::PartiallyMerged { matched, .. } => matched,
        StackMergeDetection::NotMerged => Vec::new(),
    };

    let excluded = [fork_oid.to_string(), base_oid.to_string()];
    let branch_commits = match bounded_walk(detector, &tip_oid, &excluded)? {
        BoundedWalk::Commits(commits) => commits,
        BoundedWalk::Exceeded(evidence) => return Ok(scan_limited(evidence)),
    };
    let matched_oids = matched
        .iter()
        .map(|pairing| pairing.branch_commit_oid.as_str())
        .collect::<BTreeSet<&str>>();
    let unmatched_branch_commits = branch_commits
        .iter()
        .filter(|commit| !matched_oids.contains(commit.oid.as_str()))
        .map(|commit| commit.oid.clone())
        .collect::<Vec<String>>();
    let superseding_base_commits = summaries(history.commits_touching_paths(&superseded_paths)?);
    if matched.is_empty() && superseding_base_commits.is_empty() {
        return Ok(landed(BranchContentEquivalence::TreeEquivalence, Vec::new()));
    }

    Ok(BranchContentVerdict::Superseded {
        evidence: BranchSupersededEvidence {
            base_tip_oid: base_oid.to_string(),
            fork_oid: fork_oid.to_string(),
            matched,
            unmatched_branch_commits,
            superseded_paths,
            superseding_base_commits,
        },
    })
}

fn branch_detection(
    detector: &StackMergeDetector,
    branch: &ListedBranch,
    tip_oid: &str,
    history: &UpstreamHistory,
) -> Result<DetectionOutcome, Error> {
    match detector.detect_with_history(tip_oid, history, StackMergeProviderHint::Unknown) {
        Ok(detection) => Ok(DetectionOutcome::Detected(detection)),
        Err(Error::Stack {
            reason: StackRejection::AncestryWalkBoundExceeded { descendant_oid, max_commits },
        }) => Ok(DetectionOutcome::Exceeded(BranchScanLimitEvidence {
            walked_from_oid: descendant_oid,
            max_commits,
        })),
        Err(Error::Stack { reason }) => Err(Error::BranchHygiene {
            reason: BranchHygieneRejection::BranchDetectionRefused {
                branch_name: branch.branch_name.clone(),
                tip_oid: tip_oid.to_string(),
                reason: Box::new(reason),
            },
        }),
        Err(error) => Err(error),
    }
}

fn bounded_walk(
    detector: &StackMergeDetector,
    walk_from_oid: &str,
    excluded_oids: &[String],
) -> Result<BoundedWalk, Error> {
    match detector.bounded_commits_between(walk_from_oid, excluded_oids)? {
        BoundedCommitWalk::Complete { commits } => Ok(BoundedWalk::Commits(commits)),
        BoundedCommitWalk::BoundExceeded { max_commits } => {
            Ok(BoundedWalk::Exceeded(BranchScanLimitEvidence {
                walked_from_oid: walk_from_oid.to_string(),
                max_commits,
            }))
        }
    }
}

fn present_verdict(content: BranchContentVerdict) -> BranchHygieneVerdict {
    match content {
        BranchContentVerdict::Landed { evidence } => BranchHygieneVerdict::Landed { evidence },
        BranchContentVerdict::Superseded { evidence } => {
            BranchHygieneVerdict::Superseded { evidence }
        }
        BranchContentVerdict::Diverged { evidence } => BranchHygieneVerdict::Diverged { evidence },
        BranchContentVerdict::Unclassified { reason } => {
            BranchHygieneVerdict::Unclassified { reason }
        }
    }
}

fn equivalence_of(merge_kind: StackMergeKind) -> BranchContentEquivalence {
    match merge_kind {
        StackMergeKind::MergeCommit => BranchContentEquivalence::Reachable,
        StackMergeKind::Rebase => BranchContentEquivalence::PatchIdentity,
        StackMergeKind::Squash => BranchContentEquivalence::TreeEquivalence,
    }
}

fn summaries(commits: Vec<WalkedCommit>) -> Vec<BranchCommitSummary> {
    commits
        .into_iter()
        .map(|commit| BranchCommitSummary {
            commit_oid: commit.oid,
            subject: commit.subject,
            paths: commit.paths,
        })
        .collect()
}

fn union_paths(commits: &[WalkedCommit]) -> Vec<String> {
    let mut paths = BTreeSet::new();
    for commit in commits {
        for path in &commit.paths {
            paths.insert(path.clone());
        }
    }
    paths.into_iter().collect()
}

struct UpstreamBinding {
    ref_name: String,
    present: bool,
}

fn upstream_binding(
    repository: &Repository,
    branch: &ListedBranch,
) -> Result<Option<UpstreamBinding>, Error> {
    let upstream_name = match repository.branch_upstream_name(&branch.full_ref) {
        Ok(name) => name,
        Err(err) if err.code() == ErrorCode::NotFound => {
            return configured_upstream(repository, &branch.branch_name);
        }
        Err(err) => return Err(git_err(OPERATION, err)),
    };
    let ref_name = match upstream_name.as_str() {
        Ok(name) => name.to_string(),
        Err(_) => {
            return Err(Error::BranchHygiene {
                reason: BranchHygieneRejection::RefNameNotUtf8 {
                    ref_name: String::from_utf8_lossy(&upstream_name).into_owned(),
                },
            });
        }
    };
    Ok(Some(upstream_presence(repository, ref_name)?))
}

fn configured_upstream(
    repository: &Repository,
    branch_name: &str,
) -> Result<Option<UpstreamBinding>, Error> {
    let config = repository.config().map_err(|err| git_err(OPERATION, err))?;
    let Some(remote) = configured_branch_value(&config, branch_name, BRANCH_REMOTE_KEY)? else {
        return Ok(None);
    };
    let Some(merge_ref) = configured_branch_value(&config, branch_name, BRANCH_MERGE_KEY)? else {
        return Ok(None);
    };
    Ok(Some(upstream_presence(repository, tracking_ref_name(&remote, &merge_ref))?))
}

fn configured_branch_value(
    config: &Config,
    branch_name: &str,
    key: &str,
) -> Result<Option<String>, Error> {
    match config.get_string(&format!("branch.{branch_name}.{key}")) {
        Ok(value) if value.is_empty() => Ok(None),
        Ok(value) => Ok(Some(value)),
        Err(err) if err.code() == ErrorCode::NotFound => Ok(None),
        Err(err) => Err(git_err(OPERATION, err)),
    }
}

fn tracking_ref_name(remote: &str, merge_ref: &str) -> String {
    if remote == LOCAL_REPOSITORY_REMOTE
        || remote.contains(REMOTE_URL_SEPARATOR)
        || remote.contains(REMOTE_PATH_SEPARATOR)
    {
        return merge_ref.to_string();
    }
    match merge_ref.strip_prefix(LOCAL_BRANCH_REF_PREFIX) {
        Some(short) => {
            format!("{REMOTE_BRANCH_REF_PREFIX}{remote}{REMOTE_PATH_SEPARATOR}{short}")
        }
        None => merge_ref.to_string(),
    }
}

fn upstream_presence(repository: &Repository, ref_name: String) -> Result<UpstreamBinding, Error> {
    match repository.find_reference(&ref_name) {
        Ok(_) => Ok(UpstreamBinding { ref_name, present: true }),
        Err(err) if err.code() == ErrorCode::NotFound => {
            Ok(UpstreamBinding { ref_name, present: false })
        }
        Err(err) => Err(git_err(OPERATION, err)),
    }
}

fn worktree_bindings(
    repo_path: &str,
    limits: &BranchHygieneLimits,
) -> Result<BTreeMap<String, Vec<BranchWorktreeBinding>>, Error> {
    let worktrees = list_worktrees(repo_path)?;
    if worktrees.len() > limits.max_worktrees {
        return Err(Error::BranchHygiene {
            reason: BranchHygieneRejection::TooManyWorktrees {
                count: worktrees.len(),
                max: limits.max_worktrees,
            },
        });
    }
    let current = current_worktree_path(repo_path)?;
    let mut bindings = BTreeMap::new();
    for worktree in worktrees {
        let Some(branch_name) = worktree.branch_name.clone() else {
            continue;
        };
        let outcome =
            worktree_cleanliness(&worktree.path, worktree.prunable, worktree.unavailable_reason);
        let is_main = if outcome.cleanliness == BranchWorktreeCleanliness::Unavailable {
            false
        } else {
            !open_repository(&worktree.path)?.is_worktree()
        };
        let prunable = worktree.prunable
            && directory_missing(std::path::Path::new(&worktree.path), OPERATION)?;
        let binding = BranchWorktreeBinding {
            is_current: current.as_deref() == Some(worktree.path.as_str()),
            is_main,
            path: worktree.path,
            cleanliness: outcome.cleanliness,
            unavailable_reason: outcome.unavailable_reason,
            locked: worktree.locked,
            prunable,
        };
        bindings.entry(branch_name).or_insert_with(Vec::new).push(binding);
    }
    for worktrees in bindings.values_mut() {
        worktrees.sort_by(|left, right| left.path.cmp(&right.path));
    }
    Ok(bindings)
}

struct WorktreeCleanlinessOutcome {
    cleanliness: BranchWorktreeCleanliness,
    unavailable_reason: Option<String>,
}

fn worktree_cleanliness(
    worktree_path: &str,
    prunable: bool,
    unavailable_reason: Option<shared_types::WorktreeUnavailableReason>,
) -> WorktreeCleanlinessOutcome {
    if prunable || unavailable_reason.is_some() {
        return WorktreeCleanlinessOutcome {
            cleanliness: BranchWorktreeCleanliness::Unavailable,
            unavailable_reason: unavailable_reason.map(|reason| reason_text(reason).to_owned()),
        };
    }
    // stock status cannot read such a checkout either.
    let result = reporting_failed_filters(|| {
        cleanup_worktree_blocker(
            &open_repository(worktree_path)?,
            GitEnvironmentPolicy::HonourCaller,
            SubmoduleStatus::Include,
        )
    });
    match result {
        Ok(Some(CleanupWorktreeBlocker::Dirty)) => WorktreeCleanlinessOutcome {
            cleanliness: BranchWorktreeCleanliness::Dirty,
            unavailable_reason: None,
        },
        Ok(Some(CleanupWorktreeBlocker::Ignored { .. })) => WorktreeCleanlinessOutcome {
            cleanliness: BranchWorktreeCleanliness::Ignored,
            unavailable_reason: None,
        },
        Ok(None) => WorktreeCleanlinessOutcome {
            cleanliness: BranchWorktreeCleanliness::Clean,
            unavailable_reason: None,
        },
        Err(error) => WorktreeCleanlinessOutcome {
            cleanliness: BranchWorktreeCleanliness::Unavailable,
            unavailable_reason: Some(error.to_string()),
        },
    }
}

fn check_bound(range: &RangeInclusive<usize>, bound: usize) -> Result<(), Error> {
    if range.contains(&bound) {
        return Ok(());
    }
    Err(Error::BranchHygiene {
        reason: BranchHygieneRejection::ScanBoundOutOfRange {
            bound,
            min: *range.start(),
            max: *range.end(),
        },
    })
}

fn reference_name(reference: &Reference<'_>) -> Result<String, Error> {
    match reference.name() {
        Ok(name) => Ok(name.to_string()),
        Err(_) => Err(Error::BranchHygiene {
            reason: BranchHygieneRejection::RefNameNotUtf8 {
                ref_name: String::from_utf8_lossy(reference.name_bytes()).into_owned(),
            },
        }),
    }
}

fn branch_short_name(branch: &Branch<'_>) -> Result<String, Error> {
    let raw = branch.name_bytes().map_err(|err| git_err(OPERATION, err))?;
    std::str::from_utf8(raw).map(str::to_string).map_err(|_| Error::BranchHygiene {
        reason: BranchHygieneRejection::RefNameNotUtf8 {
            ref_name: String::from_utf8_lossy(raw).into_owned(),
        },
    })
}
