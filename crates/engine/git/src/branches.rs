use std::collections::BTreeSet;

use git2::{Branch, Direction, ErrorCode, ObjectType, Oid, Repository};
use shared_errors::Error;
use shared_types::{BranchRef, RefKind};

use crate::ref_prefixes::{LOCAL_BRANCH_REF_PREFIX, REMOTE_BRANCH_REF_PREFIX};
use crate::repository::{git_err, open_repository};

const DEFAULT_BRANCH: &str = "default_branch";
const REMOTE_HEAD_GLOB: &str = "refs/remotes/*/HEAD";
const HEAD_SUFFIX: &str = "HEAD";
const CONVENTIONAL_DEFAULT_BRANCHES: [&str; 2] = ["main", "master"];
const LOCAL_REMOTE_MARKER: &str = ".";
const GLOB_SUFFIX: char = '*';
const TAG_REF_PREFIX: &str = "refs/tags/";
const BRANCH_CONFIG_SECTION: &str = "branch";
const BRANCH_REMOTE_KEY: &str = "remote";
const BRANCH_MERGE_KEY: &str = "merge";
const DIVERGENCE_OPERATION: &str = "branches_divergence";
const REFERENCE_COMMIT_OPERATION: &str = "reference_commit";

struct FetchMapping {
    source: String,
    destination: String,
}

struct RemoteMappings {
    name: String,
    fetch: Vec<FetchMapping>,
}

struct TrackingIndex {
    config: git2::Config,
    remotes: Vec<RemoteMappings>,
}

fn glob_prefix(pattern: &str) -> Option<&str> {
    pattern.strip_suffix(GLOB_SUFFIX)
}

fn mapped(mapping: &FetchMapping, reference: &str) -> Option<String> {
    match (glob_prefix(&mapping.source), glob_prefix(&mapping.destination)) {
        (Some(source), Some(destination)) => {
            reference.strip_prefix(source).map(|rest| format!("{destination}{rest}"))
        }
        _ => (mapping.source == reference).then(|| mapping.destination.clone()),
    }
}

fn tracks(mapping: &FetchMapping, tracking: &str) -> bool {
    match glob_prefix(&mapping.destination) {
        Some(destination) => tracking.starts_with(destination),
        None => mapping.destination == tracking,
    }
}

impl TrackingIndex {
    fn load(repo: &Repository) -> Result<Self, Error> {
        let config = repo.config().map_err(|err| git_err("branches_config", err))?;
        let names = repo.remotes().map_err(|err| git_err("branches_remotes", err))?;
        let mut remotes = Vec::new();
        for name in names.iter() {
            let invalid = || Error::Git {
                operation: "branches_remotes",
                detail: "remote name is not valid UTF-8".to_owned(),
            };
            let name = name.map_err(|_| invalid())?;
            let remote =
                repo.find_remote(name).map_err(|err| git_err("branches_find_remote", err))?;
            let fetch = remote
                .refspecs()
                .filter(|spec| spec.direction() == Direction::Fetch)
                .map(|spec| {
                    Ok(FetchMapping {
                        source: spec
                            .src()
                            .map_err(|err| git_err("branches_refspec", err))?
                            .to_owned(),
                        destination: spec
                            .dst()
                            .map_err(|err| git_err("branches_refspec", err))?
                            .to_owned(),
                    })
                })
                .collect::<Result<Vec<_>, Error>>()?;
            remotes.push(RemoteMappings { name: name.to_owned(), fetch });
        }
        Ok(Self { config, remotes })
    }

    fn remote_of(&self, tracking: &str) -> Option<&str> {
        self.remotes
            .iter()
            .find(|remote| remote.fetch.iter().any(|mapping| tracks(mapping, tracking)))
            .map(|remote| remote.name.as_str())
    }

    fn config_value(&self, branch: &str, key: &str) -> Result<Option<String>, Error> {
        let entry = format!("{BRANCH_CONFIG_SECTION}.{branch}.{key}");
        match self.config.get_string(&entry) {
            Ok(value) => Ok(Some(value)),
            Err(err) if err.code() == ErrorCode::NotFound => Ok(None),
            Err(err) => Err(git_err("branches_config_value", err)),
        }
    }

    fn upstream_reference(&self, branch: &str) -> Result<Option<String>, Error> {
        let (Some(remote), Some(merge)) = (
            self.config_value(branch, BRANCH_REMOTE_KEY)?,
            self.config_value(branch, BRANCH_MERGE_KEY)?,
        ) else {
            return Ok(None);
        };
        if remote == LOCAL_REMOTE_MARKER {
            return Ok(Some(merge));
        }
        Ok(self
            .remotes
            .iter()
            .filter(|candidate| candidate.name == remote)
            .flat_map(|candidate| candidate.fetch.iter())
            .find_map(|mapping| mapped(mapping, &merge)))
    }
}

type Checkpoint<'a> = &'a dyn Fn() -> Result<(), Error>;

#[derive(Clone, Copy)]
enum Listing<'a> {
    Bounded(usize),
    Complete { counting: Option<Checkpoint<'a>> },
}

impl Listing<'_> {
    fn limit(self) -> usize {
        match self {
            Self::Bounded(limit) => limit,
            Self::Complete { .. } => usize::MAX,
        }
    }
}

pub fn list_branches_with_checkpoint(
    repo_path: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<BranchRef>, Error> {
    list_refs(repo_path, Listing::Complete { counting: Some(checkpoint) })
}

pub fn list_branch_refs(repo_path: &str) -> Result<Vec<BranchRef>, Error> {
    list_refs(repo_path, Listing::Complete { counting: None })
}

pub fn list_branch_refs_bounded(repo_path: &str, limit: usize) -> Result<Vec<BranchRef>, Error> {
    list_refs(repo_path, Listing::Bounded(limit))
}

fn list_refs(repo_path: &str, listing: Listing) -> Result<Vec<BranchRef>, Error> {
    let repo = open_repository(repo_path)?;

    let tracking = TrackingIndex::load(&repo)?;
    let mut refs = Vec::new();
    collect_local_branches(&repo, &tracking, &mut refs, listing)?;
    collect_remote_branches(&repo, &tracking, &mut refs, listing.limit())?;
    if matches!(listing, Listing::Complete { .. }) {
        collect_tags(&repo, &mut refs)?;
    }
    refs.sort_by(BranchRef::listing_order);
    Ok(refs)
}

fn branches_under<'repo>(
    repo: &'repo Repository,
    prefix: &str,
) -> Result<impl Iterator<Item = Result<Branch<'repo>, git2::Error>>, git2::Error> {
    let references = repo.references_glob(&format!("{prefix}{GLOB_SUFFIX}"))?;
    Ok(references.map(|reference| reference.map(Branch::wrap)))
}

fn collect_local_branches(
    repo: &Repository,
    tracking: &TrackingIndex,
    out: &mut Vec<BranchRef>,
    listing: Listing,
) -> Result<(), Error> {
    let limit = listing.limit();
    let branches = branches_under(repo, LOCAL_BRANCH_REF_PREFIX)
        .map_err(|err| git_err("branches_local", err))?;
    let mut tracked = Vec::new();

    for entry in branches {
        if out.len() >= limit {
            break;
        }
        let branch = entry.map_err(|err| git_err("branches_local_next", err))?;
        let Some((name, full_name, target)) = branch_identity(&branch)? else {
            continue;
        };

        let (upstream, upstream_target, upstream_gone) = match listing {
            Listing::Complete { .. } => local_branch_upstream_info(repo, tracking, &name)?,
            Listing::Bounded(_) => (None, None, None),
        };
        if let Some(upstream_target) =
            upstream_target.filter(|_| matches!(listing, Listing::Complete { counting: Some(_) }))
        {
            tracked.push((out.len(), target, upstream_target));
        }

        out.push(BranchRef {
            name,
            full_name,
            kind: RefKind::LocalBranch,
            remote_name: None,
            target_sha: target.to_string(),
            is_head: crate::own_head::is_head(repo, &branch),
            upstream,
            upstream_gone,
            ahead: 0,
            behind: 0,
            conflicted: false,
        });
    }

    let Listing::Complete { counting: Some(checkpoint) } = listing else {
        return Ok(());
    };
    checkpoint()?;
    for (index, local, upstream) in tracked {
        checkpoint()?;
        let branch = out.get_mut(index).ok_or_else(|| Error::Git {
            operation: "branches_assign_counts",
            detail: format!("missing listed branch at index {index}"),
        })?;
        (branch.ahead, branch.behind) = divergence(repo, local, upstream)?;
    }
    checkpoint()?;
    Ok(())
}

fn divergence(repo: &Repository, local: Oid, upstream: Oid) -> Result<(u32, u32), Error> {
    let (ahead, behind) = repo
        .graph_ahead_behind(local, upstream)
        .map_err(|err| git_err(DIVERGENCE_OPERATION, err))?;
    let counted = |commits: usize| {
        u32::try_from(commits)
            .map_err(|err| Error::Git { operation: DIVERGENCE_OPERATION, detail: err.to_string() })
    };
    Ok((counted(ahead)?, counted(behind)?))
}

pub fn count_branch_divergence(
    repo_path: &str,
    branches: &mut [BranchRef],
    keep_counting: &dyn Fn() -> bool,
) -> Result<BTreeSet<String>, Error> {
    let mut uncounted = BTreeSet::new();
    let repo = open_repository(repo_path)?;
    let tracking = TrackingIndex::load(&repo)?;
    for branch in branches.iter_mut().filter(|held| matches!(held.kind, RefKind::LocalBranch)) {
        let (_, Some(upstream), _) = local_branch_upstream_info(&repo, &tracking, &branch.name)?
        else {
            continue;
        };
        if !keep_counting() {
            uncounted.insert(branch.full_name.clone());
            continue;
        }
        let local = crate::validation::parse_repository_oid(&repo, &branch.target_sha)
            .map_err(|err| git_err(DIVERGENCE_OPERATION, err))?;
        (branch.ahead, branch.behind) = divergence(&repo, local, upstream)?;
    }
    Ok(uncounted)
}

pub fn is_default_branch(repo_path: &str, name: &str) -> Result<bool, Error> {
    let names = default_branch_names(&open_repository(repo_path)?)?;
    Ok(names.iter().any(|default| default == name))
}

pub(crate) fn default_branch_names(repo: &Repository) -> Result<Vec<String>, Error> {
    let failed = |err| git_err(DEFAULT_BRANCH, err);
    let mut names = Vec::new();
    for head in repo.references_glob(REMOTE_HEAD_GLOB).map_err(failed)? {
        let head = head.map_err(failed)?;
        let remote = head.name().map_err(failed)?.strip_suffix(HEAD_SUFFIX);
        let target = head.symbolic_target().map_err(failed)?;
        if let (Some(remote), Some(target)) = (remote, target) {
            names.extend(target.strip_prefix(remote).map(str::to_owned));
        }
    }
    if names.is_empty() {
        names.extend(CONVENTIONAL_DEFAULT_BRANCHES.map(str::to_owned));
    }
    Ok(names)
}

pub fn reference_commit(repo_path: &str, full_name: &str) -> Result<Option<String>, Error> {
    let repo = open_repository(repo_path)?;
    let reference = match repo.find_reference(full_name) {
        Ok(found) => found,
        Err(err) if matches!(err.code(), ErrorCode::NotFound | ErrorCode::InvalidSpec) => {
            return Ok(None);
        }
        Err(err) => return Err(git_err(REFERENCE_COMMIT_OPERATION, err)),
    };
    match reference.peel(ObjectType::Commit) {
        Ok(commit) => Ok(Some(commit.id().to_string())),
        Err(err)
            if matches!(
                err.code(),
                ErrorCode::Peel | ErrorCode::InvalidSpec | ErrorCode::NotFound
            ) =>
        {
            Ok(None)
        }
        Err(err) => Err(git_err(REFERENCE_COMMIT_OPERATION, err)),
    }
}

fn collect_remote_branches(
    repo: &Repository,
    tracking: &TrackingIndex,
    out: &mut Vec<BranchRef>,
    limit: usize,
) -> Result<(), Error> {
    let branches = branches_under(repo, REMOTE_BRANCH_REF_PREFIX)
        .map_err(|err| git_err("branches_remote", err))?;

    for entry in branches {
        if out.len() >= limit {
            break;
        }
        let branch = entry.map_err(|err| git_err("branches_remote_next", err))?;
        let Some((name, full_name, target)) = branch_identity(&branch)? else {
            continue;
        };
        let remote_name = tracking.remote_of(&full_name).map(str::to_owned);

        out.push(BranchRef {
            name,
            full_name,
            kind: RefKind::RemoteBranch,
            remote_name,
            target_sha: target.to_string(),
            is_head: false,
            upstream: None,
            upstream_gone: None,
            ahead: 0,
            behind: 0,
            conflicted: false,
        });
    }
    Ok(())
}

fn collect_tags(repo: &Repository, out: &mut Vec<BranchRef>) -> Result<(), Error> {
    let references = repo
        .references_glob(&format!("{TAG_REF_PREFIX}{GLOB_SUFFIX}"))
        .map_err(|err| git_err("tag_names", err))?;

    for reference in references {
        let reference = reference.map_err(|err| git_err("find_tag_reference", err))?;
        let full_name = reference.name().map_err(|err| git_err("tag_name", err))?.to_owned();
        let Some(name) = full_name.strip_prefix(TAG_REF_PREFIX).map(str::to_owned) else {
            continue;
        };
        let object = reference.peel(ObjectType::Any).map_err(|err| git_err("tag_peel", err))?;
        let Some(commit) = object.as_commit() else {
            continue;
        };
        let target = commit.id();

        out.push(BranchRef {
            name,
            full_name,
            kind: RefKind::Tag,
            remote_name: None,
            target_sha: target.to_string(),
            is_head: false,
            upstream: None,
            upstream_gone: None,
            ahead: 0,
            behind: 0,
            conflicted: false,
        });
    }
    Ok(())
}

fn branch_identity(branch: &Branch) -> Result<Option<(String, String, Oid)>, Error> {
    let name_bytes = branch.name_bytes().map_err(|err| git_err("branch_name", err))?;
    let name = match std::str::from_utf8(name_bytes).ok() {
        Some(n) => n.to_string(),
        None => return Ok(None),
    };

    let reference = branch.get();
    let full_name = reference.name().map_err(|err| git_err("reference_name", err))?.to_string();

    let Some(target) = reference.target() else {
        return Ok(None);
    };

    Ok(Some((name, full_name, target)))
}

type UpstreamInfo = (Option<String>, Option<Oid>, Option<String>);

fn local_branch_upstream_info(
    repo: &Repository,
    tracking: &TrackingIndex,
    name: &str,
) -> Result<UpstreamInfo, Error> {
    let Some(reference) = tracking.upstream_reference(name)? else {
        return Ok((None, None, None));
    };
    let shown = reference
        .strip_prefix(REMOTE_BRANCH_REF_PREFIX)
        .or_else(|| reference.strip_prefix(LOCAL_BRANCH_REF_PREFIX))
        .map(str::to_owned);
    match repo.find_reference(&reference) {
        Ok(resolved) => Ok((shown, resolved.target(), None)),
        Err(err) if err.code() == ErrorCode::NotFound => Ok((None, None, shown)),
        Err(err) => Err(git_err("branch_upstream", err)),
    }
}
