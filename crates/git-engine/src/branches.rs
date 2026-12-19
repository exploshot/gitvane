
use git2::{Branch, BranchType, Direction, ErrorCode, ObjectType, Oid, Repository};
use shared_errors::Error;
use shared_types::{BranchRef, RefKind};

use crate::ref_prefixes::{LOCAL_BRANCH_REF_PREFIX, REMOTE_BRANCH_REF_PREFIX};
use crate::repository::{git_err, open_repository};

const LOCAL_REMOTE_MARKER: &str = ".";
const GLOB_SUFFIX: char = '*';
const BRANCH_CONFIG_SECTION: &str = "branch";
const BRANCH_REMOTE_KEY: &str = "remote";
const BRANCH_MERGE_KEY: &str = "merge";
const DIVERGENCE_OPERATION: &str = "branches_divergence";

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
            let name = name.map_err(|_| invalid())?.ok_or_else(invalid)?;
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
    Ok(refs)
}

fn collect_local_branches(
    repo: &Repository,
    tracking: &TrackingIndex,
    out: &mut Vec<BranchRef>,
    listing: Listing,
) -> Result<(), Error> {
    let limit = listing.limit();
    let branches =
        repo.branches(Some(BranchType::Local)).map_err(|err| git_err("branches_local", err))?;
    let mut tracked = Vec::new();

    for entry in branches {
        if out.len() >= limit {
            break;
        }
        let (branch, _) = entry.map_err(|err| git_err("branches_local_next", err))?;
        let Some((name, full_name, target)) = branch_identity(&branch)? else {
            continue;
        };

        let (upstream, upstream_target) = match listing {
            Listing::Complete { .. } => local_branch_upstream_info(repo, tracking, &name)?,
            Listing::Bounded(_) => (None, None),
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
            is_head: branch.is_head(),
            upstream,
            ahead: 0,
            behind: 0,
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
        let (ahead, behind) = repo
            .graph_ahead_behind(local, upstream)
            .map_err(|err| git_err(DIVERGENCE_OPERATION, err))?;
        branch.ahead = u32::try_from(ahead).map_err(|err| Error::Git {
            operation: DIVERGENCE_OPERATION,
            detail: err.to_string(),
        })?;
        branch.behind = u32::try_from(behind).map_err(|err| Error::Git {
            operation: DIVERGENCE_OPERATION,
            detail: err.to_string(),
        })?;
    }
    checkpoint()?;
    Ok(())
}

fn collect_remote_branches(
    repo: &Repository,
    tracking: &TrackingIndex,
    out: &mut Vec<BranchRef>,
    limit: usize,
) -> Result<(), Error> {
    let branches =
        repo.branches(Some(BranchType::Remote)).map_err(|err| git_err("branches_remote", err))?;

    for entry in branches {
        if out.len() >= limit {
            break;
        }
        let (branch, _) = entry.map_err(|err| git_err("branches_remote_next", err))?;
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
            ahead: 0,
            behind: 0,
        });
    }
    Ok(())
}

fn collect_tags(repo: &Repository, out: &mut Vec<BranchRef>) -> Result<(), Error> {
    let tag_names = repo.tag_names(None).map_err(|err| git_err("tag_names", err))?;

    for name in tag_names.iter() {
        let name = name.map_err(|err| git_err("tag_name", err))?.ok_or_else(|| Error::Git {
            operation: "tag_name",
            detail: "tag name is missing".to_string(),
        })?;
        let full_name = format!("refs/tags/{name}");
        let reference =
            repo.find_reference(&full_name).map_err(|err| git_err("find_tag_reference", err))?;
        let object = reference.peel(ObjectType::Any).map_err(|err| git_err("tag_peel", err))?;
        let Some(commit) = object.as_commit() else {
            continue;
        };
        let target = commit.id();

        out.push(BranchRef {
            name: name.to_string(),
            full_name,
            kind: RefKind::Tag,
            remote_name: None,
            target_sha: target.to_string(),
            is_head: false,
            upstream: None,
            ahead: 0,
            behind: 0,
        });
    }
    Ok(())
}

fn branch_identity(branch: &Branch) -> Result<Option<(String, String, Oid)>, Error> {
    let name = match branch.name() {
        Ok(Some(n)) => n.to_string(),
        Ok(None) => return Ok(None),
        Err(err) => return Err(git_err("branch_name", err)),
    };

    let reference = branch.get();
    let full_name = reference.name().map_err(|err| git_err("reference_name", err))?.to_string();

    let Some(target) = reference.target() else {
        return Ok(None);
    };

    Ok(Some((name, full_name, target)))
}

fn local_branch_upstream_info(
    repo: &Repository,
    tracking: &TrackingIndex,
    name: &str,
) -> Result<(Option<String>, Option<Oid>), Error> {
    let Some(reference) = tracking.upstream_reference(name)? else {
        return Ok((None, None));
    };
    let resolved = match repo.find_reference(&reference) {
        Ok(found) => found,
        Err(err) if err.code() == ErrorCode::NotFound => return Ok((None, None)),
        Err(err) => return Err(git_err("branch_upstream", err)),
    };
    let shown = reference
        .strip_prefix(REMOTE_BRANCH_REF_PREFIX)
        .or_else(|| reference.strip_prefix(LOCAL_BRANCH_REF_PREFIX))
        .map(str::to_owned);
    Ok((shown, resolved.target()))
}
