use std::collections::HashMap;
use std::process::Command;

use git2::{Branch, BranchType, Direction, ErrorCode, ObjectType, Oid, Repository};
use shared_errors::Error;
use shared_types::{BranchRef, RefKind};

use crate::git_environment::{
    GitEnvironmentPolicy, capture_capped_output, select_repository_location_with_optional_worktree,
};
use crate::repository::{git_err, open_repository};

const GIT_PROGRAM: &str = "git";
const FOR_EACH_REF: &str = "for-each-ref";
const FORMAT_ARGUMENT: &str = "--format=%(refname)%09%(upstream:track,nobracket)";
const LOCAL_BRANCH_NAMESPACE: &str = "refs/heads";
const LOCAL_BRANCH_PREFIX: &str = "refs/heads/";
const REMOTE_BRANCH_NAMESPACE: &str = "refs/remotes/";
const LOCAL_REMOTE_MARKER: &str = ".";
const GLOB_SUFFIX: char = '*';
const BRANCH_CONFIG_SECTION: &str = "branch";
const BRANCH_REMOTE_KEY: &str = "remote";
const BRANCH_MERGE_KEY: &str = "merge";
const LOCALE_OVERRIDE: &str = "LC_ALL";
const LANGUAGE_OVERRIDE: &str = "LANGUAGE";
const C_LOCALE: &str = "C";
const FIELD_SEPARATOR: char = '\t';
const TRACK_SEPARATOR: &str = ", ";
const AHEAD_LABEL: &str = "ahead";
const BEHIND_LABEL: &str = "behind";
const GONE_LABEL: &str = "gone";
const DIVERGENCE_OPERATION: &str = "branches_divergence";
const MAX_DIVERGENCE_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
const MAX_DIVERGENCE_ERROR_BYTES: usize = 16 * 1024;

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

        let (upstream, upstream_resolves) = match listing {
            Listing::Complete { .. } => local_branch_upstream_info(repo, tracking, &name)?,
            Listing::Bounded(_) => (None, false),
        };
        if upstream_resolves && matches!(listing, Listing::Complete { counting: Some(_) }) {
            tracked.push(out.len());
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
    let divergence = upstream_divergence(repo)?;
    checkpoint()?;
    for index in tracked {
        let branch = out.get_mut(index).ok_or_else(|| Error::Git {
            operation: "branches_assign_counts",
            detail: format!("missing listed branch at index {index}"),
        })?;
        let (ahead, behind) =
            divergence.get(&branch.full_name).copied().flatten().ok_or_else(|| Error::Git {
                operation: DIVERGENCE_OPERATION,
                detail: format!("no divergence for tracked branch {}", branch.full_name),
            })?;
        branch.ahead = ahead;
        branch.behind = behind;
    }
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
) -> Result<(Option<String>, bool), Error> {
    let Some(reference) = tracking.upstream_reference(name)? else {
        return Ok((None, false));
    };
    let resolved = match repo.find_reference(&reference) {
        Ok(found) => found,
        Err(err) if err.code() == ErrorCode::NotFound => return Ok((None, false)),
        Err(err) => return Err(git_err("branch_upstream", err)),
    };
    let shown = reference
        .strip_prefix(REMOTE_BRANCH_NAMESPACE)
        .or_else(|| reference.strip_prefix(LOCAL_BRANCH_PREFIX))
        .map(str::to_owned);
    Ok((shown, resolved.target().is_some()))
}

fn upstream_divergence(repo: &Repository) -> Result<HashMap<String, Option<(u32, u32)>>, Error> {
    let mut command = Command::new(GIT_PROGRAM);
    command.args([FOR_EACH_REF, FORMAT_ARGUMENT, LOCAL_BRANCH_NAMESPACE]);
    command.env(LOCALE_OVERRIDE, C_LOCALE).env_remove(LANGUAGE_OVERRIDE);
    select_repository_location_with_optional_worktree(
        &mut command,
        repo,
        GitEnvironmentPolicy::ScrubInherited,
    )?;
    let output = capture_capped_output(
        &mut command,
        DIVERGENCE_OPERATION,
        MAX_DIVERGENCE_OUTPUT_BYTES,
        MAX_DIVERGENCE_ERROR_BYTES,
    )?;
    if !output.status.success() {
        return Err(Error::Git {
            operation: DIVERGENCE_OPERATION,
            detail: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    let text = String::from_utf8(output.stdout)
        .map_err(|err| Error::Git { operation: DIVERGENCE_OPERATION, detail: err.to_string() })?;
    text.lines()
        .map(|line| {
            let (name, track) = line.split_once(FIELD_SEPARATOR).ok_or_else(|| Error::Git {
                operation: DIVERGENCE_OPERATION,
                detail: format!("malformed divergence line {line}"),
            })?;
            Ok((name.to_owned(), parse_track(track)?))
        })
        .collect()
}

fn parse_track(track: &str) -> Result<Option<(u32, u32)>, Error> {
    let mut counts = (0, 0);
    if track.is_empty() {
        return Ok(Some(counts));
    }
    if track == GONE_LABEL {
        return Ok(None);
    }
    for part in track.split(TRACK_SEPARATOR) {
        let (label, number) = part.split_once(' ').ok_or_else(|| malformed_track(track))?;
        let number = number.parse().map_err(|_| malformed_track(track))?;
        match label {
            AHEAD_LABEL => counts.0 = number,
            BEHIND_LABEL => counts.1 = number,
            _ => return Err(malformed_track(track)),
        }
    }
    Ok(Some(counts))
}

fn malformed_track(track: &str) -> Error {
    Error::Git {
        operation: DIVERGENCE_OPERATION,
        detail: format!("unexpected tracking state {track}"),
    }
}
