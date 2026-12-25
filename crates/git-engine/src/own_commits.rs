use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;

use git2::{BranchType, Direction, Oid, ReferenceType, Remote, Repository};
use shared_errors::Error;

use crate::push_target::DEFAULT_REMOTE;
use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
use crate::repository::{git_err, open_repository, open_repository_from_worktree};

const OPERATION: &str = "is_own_commit";
const HEAD_REF: &str = "HEAD";
const MAX_UNPUBLISHED_COMMITS: usize = 10_000;
const AMEND_MESSAGE: &[u8] = b"commit (amend):";
const MADE_HERE_MESSAGES: [&[u8]; 4] =
    [b"commit:", AMEND_MESSAGE, b"commit (initial):", b"commit (merge):"];

type MadeHere = HashMap<Oid, HashSet<Oid>>;

pub fn amended_commits(repo_path: &str) -> Result<Vec<(String, String)>, Error> {
    let amended = commits_made_here(&open_repository(repo_path)?, &[AMEND_MESSAGE])?;
    Ok(amended
        .into_iter()
        .flat_map(|(new, replaced)| {
            replaced.into_iter().map(move |old| (old.to_string(), new.to_string()))
        })
        .collect())
}

pub fn is_own_commit(repo_path: &str, commit_oid: &str) -> Result<bool, Error> {
    let repo = open_repository(repo_path)?;
    let target = Oid::from_str(commit_oid).map_err(failed)?;
    repo.find_commit(target).map_err(failed)?;
    let mut settled = own_remote_tips(&repo)?;
    let mut starts = vec![target];
    let mut unpublished = commits_beyond(&repo, &starts, &settled)?;
    if unpublished.is_empty() {
        return Ok(true);
    }
    let made_here = commits_made_here(&repo, &MADE_HERE_MESSAGES)?;
    let objects = repo.odb().map_err(failed)?;
    let mut checked = 0;
    while !unpublished.is_empty() {
        checked += unpublished.len();
        if checked > MAX_UNPUBLISHED_COMMITS {
            return Ok(false);
        }
        let mut replaced = Vec::<Oid>::new();
        for oid in &unpublished {
            let Some(previous) = made_here.get(oid) else {
                return Ok(false);
            };
            replaced.extend(previous);
        }
        if replaced.iter().any(|oid| !objects.exists(*oid)) {
            return Ok(false);
        }
        settled.append(&mut starts);
        unpublished = commits_beyond(&repo, &replaced, &settled)?;
        starts = replaced;
    }
    Ok(true)
}

fn commits_beyond(repo: &Repository, starts: &[Oid], settled: &[Oid]) -> Result<Vec<Oid>, Error> {
    let mut walk = repo.revwalk().map_err(failed)?;
    for start in starts {
        walk.push(*start).map_err(failed)?;
    }
    for tip in settled {
        walk.hide(*tip).map_err(failed)?;
    }
    walk.take(MAX_UNPUBLISHED_COMMITS + 1).collect::<Result<_, _>>().map_err(failed)
}

fn commits_made_here(repo: &Repository, messages: &[&[u8]]) -> Result<MadeHere, Error> {
    let main = Repository::open(repo.commondir()).map_err(failed)?;
    let mut made_here = MadeHere::new();
    read_log(&main, HEAD_REF, messages, &mut made_here)?;
    for branch in main.branches(Some(BranchType::Local)).map_err(failed)? {
        let (branch, _) = branch.map_err(failed)?;
        read_log(&main, branch.get().name().map_err(failed)?, messages, &mut made_here)?;
    }
    for name in main.worktrees().map_err(failed)?.iter() {
        let worktree = main.find_worktree(name.map_err(failed)?).map_err(failed)?;
        match worktree.path().symlink_metadata() {
            Ok(_) => {
                let linked = open_repository_from_worktree(&worktree, OPERATION)?;
                read_log(&linked, HEAD_REF, messages, &mut made_here)?;
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                return Err(Error::Repo {
                    operation: OPERATION,
                    path: Some(worktree.path().to_path_buf()),
                    detail: error.to_string(),
                });
            }
        }
    }
    Ok(made_here)
}

fn read_log(
    repo: &Repository,
    reference: &str,
    messages: &[&[u8]],
    made_here: &mut MadeHere,
) -> Result<(), Error> {
    if !repo.reference_has_log(reference).map_err(failed)? {
        return Ok(());
    }
    for entry in repo.reflog(reference).map_err(failed)?.iter() {
        let Some(message) = entry.message_bytes() else {
            continue;
        };
        if messages.iter().any(|made| message.starts_with(made)) {
            let previous = made_here.entry(entry.id_new()).or_default();
            if !entry.id_old().is_zero() {
                previous.insert(entry.id_old());
            }
        }
    }
    Ok(())
}

fn own_remote_tips(repo: &Repository) -> Result<Vec<Oid>, Error> {
    let mut remotes = Vec::new();
    for name in repo.remotes().map_err(failed)?.iter() {
        remotes.push(repo.find_remote(name.map_err(failed)?).map_err(failed)?);
    }
    let own_remote = match remotes.as_slice() {
        [only] => only.name_bytes(),
        _ => Some(DEFAULT_REMOTE.as_bytes()),
    };
    let mut tips = Vec::new();
    for branch in repo.branches(Some(BranchType::Remote)).map_err(failed)? {
        let (branch, _) = branch.map_err(failed)?;
        let reference = branch.get();
        if reference.kind() == Some(ReferenceType::Direct)
            && is_own_remote_branch(&remotes, own_remote, reference.name().map_err(failed)?)?
        {
            tips.push(reference.peel_to_commit().map_err(failed)?.id());
        }
    }
    Ok(tips)
}

fn is_own_remote_branch(
    remotes: &[Remote<'_>],
    own_remote: Option<&[u8]>,
    tracking_ref: &str,
) -> Result<bool, Error> {
    let mut own = false;
    for remote in remotes {
        for spec in remote.refspecs() {
            if spec.direction() != Direction::Fetch || !spec.dst_matches(tracking_ref) {
                continue;
            }
            let source = spec.rtransform(tracking_ref).map_err(failed)?;
            if remote.name_bytes() != own_remote
                || !source.starts_with(LOCAL_BRANCH_REF_PREFIX.as_bytes())
            {
                return Ok(false);
            }
            own = true;
        }
    }
    Ok(own)
}

fn failed(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}
