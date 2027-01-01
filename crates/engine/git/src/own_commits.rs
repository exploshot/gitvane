use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::ErrorKind;
use std::path::Path;

use git2::{BranchType, Direction, Oid, ReferenceType, Remote, Repository, Sort};
use shared_errors::Error;

use crate::agent_snapshot::GUEST_AGENT_EMAIL;
use crate::agent_worktrees::AgentWorktreeIdentity;
use crate::commit_writer::{RawIdentity, identity, is_signed, rewrite_commits};
use crate::git_environment::GitEnvironmentPolicy;
use crate::programs::signer::{SignedObject, signing_wanted};
use crate::push_target::DEFAULT_REMOTE;
use crate::remotes::effective_remotes;
use crate::repository::{
    git_err, open_admitted_linked_worktree, open_admitted_linked_worktree_for_write,
    open_repository, open_repository_from_worktree,
};
use crate::{
    ref_prefixes::LOCAL_BRANCH_REF_PREFIX,
    review_branches::{remote_of_review_branch, review_branches_glob},
};

const OPERATION: &str = "is_own_commit";
const ADOPT_OPERATION: &str = "adopt_agent_commits";
const HEAD_REF: &str = "HEAD";
const MAX_UNPUBLISHED_COMMITS: usize = 10_000;
const AMEND_MESSAGE: &[u8] = b"commit (amend):";
const MADE_HERE_MESSAGES: [&[u8]; 4] =
    [b"commit:", AMEND_MESSAGE, b"commit (initial):", b"commit (merge):"];

const SANDBOX_MESSAGE: &str = "sandbox commit: carried";
const ADOPTED_MESSAGE: &str = "sandbox commit: adopted";
const CREATING_MESSAGES: [&[u8]; 17] = [
    b"am:",
    b"pull --rebase (pick):",
    b"commit:",
    AMEND_MESSAGE,
    b"commit (initial):",
    b"commit (merge):",
    b"commit (cherry-pick):",
    b"cherry-pick:",
    b"revert:",
    b"rebase (pick):",
    b"rebase (reword):",
    b"rebase (edit):",
    b"rebase (squash):",
    b"rebase (fixup):",
    b"rebase (continue):",
    SANDBOX_MESSAGE.as_bytes(),
    ADOPTED_MESSAGE.as_bytes(),
];
const FAST_FORWARD_SUFFIX: &[u8] = b": fast-forward";
const MERGE_PREFIXES: [&[u8]; 2] = [b"merge ", b"pull"];
const CARRIED_HEAD_MESSAGE: &str = "sandbox: head";
const MAX_GUEST_REFLOG_BYTES: u64 = 4 * 1024 * 1024;
const MAX_GUEST_REFLOG_ENTRIES: usize = 10_000;
const MERGE_COMMIT_MARK: &[u8] = b": Merge made by ";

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

fn creates_commit(message: &[u8]) -> bool {
    let message = message.trim_ascii_end();
    let merged = MERGE_PREFIXES.iter().any(|prefix| message.starts_with(prefix))
        && message.windows(MERGE_COMMIT_MARK.len()).any(|part| part == MERGE_COMMIT_MARK);
    !message.ends_with(FAST_FORWARD_SUFFIX)
        && (merged || CREATING_MESSAGES.iter().any(|created| message.starts_with(created)))
}

pub fn worktree_created_commits(
    worktree: &Path,
    base_oid: &str,
    head_oid: &str,
    since_seconds: i64,
    sandboxed: bool,
) -> Result<Vec<String>, Error> {
    let repo = open_admitted_linked_worktree(worktree, OPERATION)?;
    let base = Oid::from_str(base_oid).map_err(failed)?;
    let head = Oid::from_str(head_oid).map_err(failed)?;
    let range: HashSet<Oid> = commits_beyond(&repo, &[head], &[base])?.into_iter().collect();
    let log = repo.reflog(HEAD_REF).map_err(failed)?;
    let mut created = BTreeSet::new();
    for entry in log.iter().filter(|entry| entry.message_bytes().is_some_and(creates_commit)) {
        if !range.contains(&entry.id_new()) {
            continue;
        }
        let commit = repo.find_commit(entry.id_new()).map_err(failed)?;
        let (author, committer) = (commit.author(), commit.committer());
        let identity = committer.email_bytes();
        let adopted = entry.message_bytes() == Some(ADOPTED_MESSAGE.as_bytes());
        if commit.time().seconds() >= since_seconds
            && (adopted
                || author.email_bytes() == identity
                    && (!sandboxed || identity == GUEST_AGENT_EMAIL.as_bytes()))
        {
            created.insert(commit.id().to_string());
        }
    }
    Ok(created.into_iter().collect())
}

pub fn adopt_agent_commits(
    repo_path: &str,
    agent: &AgentWorktreeIdentity,
    base_oid: &str,
    since_seconds: i64,
    policy: GitEnvironmentPolicy,
) -> Result<String, Error> {
    let change = crate::open_change::OpenChange::begin(ADOPT_OPERATION)?;
    let (worktree, _guard) =
        open_admitted_linked_worktree_for_write(&agent.canonical_path, ADOPT_OPERATION)?;
    let repo = crate::caller_config::open(repo_path, policy)?;
    let head = worktree.head().and_then(|head| head.peel_to_commit()).map_err(failed)?.id();
    let mut walk = repo.revwalk().map_err(failed)?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE).map_err(failed)?;
    walk.push(head).map_err(failed)?;
    walk.hide(Oid::from_str(base_oid).map_err(failed)?).map_err(failed)?;
    let config = repo.config().map_err(failed)?;
    let mut adopted = Vec::new();
    let mut resigning = None;
    let moved = rewrite_commits(&repo, policy, walk, |original, remapped, mut draft| {
        resigning = None;
        let recent = original.time().seconds() >= since_seconds;
        let [wrote, committed] = [original.author(), original.committer()]
            .map(|who| recent && who.email_bytes() == GUEST_AGENT_EMAIL.as_bytes());
        if wrote {
            let person = identity(&repo, policy, true, None)?;
            let (seconds, offset) = (draft.author.seconds, draft.author.offset);
            draft.author = RawIdentity { seconds, offset, ..person };
        }
        if committed {
            let person = identity(&repo, policy, false, None)?;
            let (seconds, offset) = (draft.committer.seconds, draft.committer.offset);
            draft.committer = RawIdentity { seconds, offset, ..person };
            draft.sign = signing_wanted(&config, SignedObject::Commit)?;
        } else if (wrote || remapped) && is_signed(original) {
            let commit = original.id().to_string();
            if draft.committer.email != identity(&repo, policy, false, None)?.email {
                return Err(Error::AgentCommitSignatureRefused { commit });
            }
            draft.sign = true;
            resigning = Some(commit);
        }
        if wrote || committed {
            adopted.push(original.id());
        }
        Ok((wrote || committed || remapped).then_some(draft))
    })
    .map_err(|error| match (error, resigning) {
        (Error::Commit { .. } | Error::Signing { .. }, Some(commit)) => {
            Error::AgentCommitSignatureRefused { commit }
        }
        (error, _) => error,
    })?;
    let tip = match moved.get(&head) {
        Some(tip) => *tip,
        None => head,
    };
    if tip != head {
        let mut log = worktree.reflog(HEAD_REF).map_err(failed)?;
        for new in adopted.iter().filter_map(|old| moved.get(old)) {
            let commit = repo.find_commit(*new).map_err(failed)?;
            log.append(*new, &commit.committer(), Some(ADOPTED_MESSAGE)).map_err(failed)?;
        }
        log.write().map_err(failed)?;
        worktree.set_head_detached(tip).map_err(failed)?;
    }
    change.complete();
    Ok(tip.to_string())
}

pub fn is_earlier_agent_version(
    repo_path: &str,
    base_oid: &str,
    earlier_oid: &str,
    head_oid: &str,
) -> Result<bool, Error> {
    let repo = open_repository(repo_path)?;
    let base = Oid::from_str(base_oid).map_err(failed)?;
    let since_base = |tip: &str| -> Result<Vec<Oid>, Error> {
        commits_beyond(&repo, &[Oid::from_str(tip).map_err(failed)?], &[base])
    };
    let (earlier, head) = (since_base(earlier_oid)?, since_base(head_oid)?);
    if earlier_oid == head_oid || earlier.len() != head.len() {
        return Ok(false);
    }
    for (old, new) in earlier.into_iter().zip(head) {
        let old = repo.find_commit(old).map_err(failed)?;
        let new = repo.find_commit(new).map_err(failed)?;
        let replaces = |was: git2::Signature<'_>, is: git2::Signature<'_>| {
            was.email_bytes() == GUEST_AGENT_EMAIL.as_bytes()
                || (was.name_bytes(), was.email_bytes()) == (is.name_bytes(), is.email_bytes())
        };
        if old.tree_id() != new.tree_id()
            || old.message_raw_bytes() != new.message_raw_bytes()
            || !replaces(old.author(), new.author())
            || !replaces(old.committer(), new.committer())
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn refuse_oversized_log(repo: &Repository) -> Result<(), Error> {
    let path = repo.path().join("logs").join(HEAD_REF);
    let refused =
        |detail: String| Error::Repo { operation: OPERATION, path: Some(path.clone()), detail };
    let size = match path.symlink_metadata() {
        Ok(metadata) => metadata.len(),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(refused(error.to_string())),
    };
    if size > MAX_GUEST_REFLOG_BYTES {
        return Err(refused(format!("reflog has {size} bytes")));
    }
    let log = std::fs::read(&path).map_err(|error| refused(error.to_string()))?;
    let entries = log.iter().filter(|byte| **byte == b'\n').count();
    if entries > MAX_GUEST_REFLOG_ENTRIES {
        return Err(refused(format!("reflog has {entries} entries")));
    }
    Ok(())
}

pub(crate) fn carry_created_commits(
    guest: &Repository,
    host: &Repository,
    head: Oid,
) -> Result<(), Error> {
    refuse_oversized_log(guest)?;
    let source = guest.reflog(HEAD_REF).map_err(failed)?;
    let mut target = host.reflog(HEAD_REF).map_err(failed)?;
    let objects = host.odb().map_err(failed)?;
    let mut last = None;
    let created = source.iter().rev();
    for entry in created.filter(|entry| entry.message_bytes().is_some_and(creates_commit)) {
        if objects.exists(entry.id_new()) {
            target
                .append(entry.id_new(), &entry.committer(), Some(SANDBOX_MESSAGE))
                .map_err(failed)?;
            last = Some((entry.id_new(), entry.committer().to_owned()));
        }
    }
    if let Some((carried, committer)) = last
        && carried != head
    {
        target.append(head, &committer, Some(CARRIED_HEAD_MESSAGE)).map_err(failed)?;
    }
    target.write().map_err(failed)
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
    let listed = effective_remotes(repo)?;
    let own: Vec<_> = listed.iter().filter(|remote| !remote.for_pull_request).collect();
    let own_remote = match own.as_slice() {
        [only] => Some(only.name.as_bytes()),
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
    for reference in repo.references_glob(&review_branches_glob()).map_err(failed)? {
        let reference = reference.map_err(failed)?;
        let remote = remote_of_review_branch(reference.name().map_err(failed)?);
        if remote.is_some() && remote.map(str::as_bytes) == own_remote {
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
