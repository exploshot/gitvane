use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use git2::{
    Config, Index, ObjectType, Oid, Reference, Repository, RepositoryInitOptions,
    RepositoryOpenFlags,
};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::AgentRunId;

use crate::repository::{open_admitted_linked_worktree, open_admitted_linked_worktree_for_write};

const SNAPSHOT_DIRECTORY: &str = "snapshot.git";
const GUEST_DIRECTORY: &str = "guest.git";
pub const MICROVM_WORKTREE_GIT_DIRECTORY: &str = ".gitvane-guest-git";
const MICROVM_WORKTREE_PATH: &str = "/worktree";
const MICROVM_WORKTREE_GIT_FILE: &str = ".git";
const MICROVM_WORKTREE_EXCLUDE: &str = ".gitvane-guest-git/\n";
const OBJECTS_DIRECTORY: &str = "objects";
const ALTERNATES_FILE: &str = "objects/info/alternates";
const CONFIG_FILE: &str = "config";
const HEAD_FILE: &str = "HEAD";
const INDEX_FILE: &str = "index";
const COMMONDIR_FILE: &str = "commondir";
const GITDIR_FILE: &str = "gitdir";
const HOOKS_DIRECTORY: &str = "hooks";
const AGENT_REF_PREFIX: &str = "refs/gitvane/agents/";
const NEUTRAL_CONFIG: &str = "[core]\n\trepositoryformatversion = 0\n\tbare = true\n";
const MICROVM_WORKTREE_CONFIG: &str = "[core]\n\trepositoryformatversion = 0\n\tbare = false\n\tworktree = /worktree\n[user]\n\tname = GitVane Agent\n\temail = gitvane-agent@localhost\n";
const STAGE_WORKTREE_OPERATION: &str = "stage_microvm_worktree_gitdir";
const RECONCILE_WORKTREE_OPERATION: &str = "reconcile_microvm_worktree_gitdir";
const GITLINK_FILEMODE: i32 = 0o160000;
const MAX_GUEST_ENTRIES: usize = 1_000_000;
const MAX_ALTERNATE_BYTES: u64 = 4_096;

#[derive(Debug, Clone)]
pub struct AgentSnapshotSession {
    directory: PathBuf,
    run_id: AgentRunId,
    base_commit: Oid,
}

impl AgentSnapshotSession {
    pub fn new(directory: PathBuf, run_id: AgentRunId, base_commit: Oid) -> Self {
        Self { directory, run_id, base_commit }
    }
}

#[derive(Debug, Clone)]
pub struct ObjectSnapshot {
    session: AgentSnapshotSession,
    host_gitdir: PathBuf,
    fence: u64,
    object_count: usize,
}

impl ObjectSnapshot {
    pub fn objects_path(&self) -> PathBuf {
        self.session.directory.join(SNAPSHOT_DIRECTORY).join(OBJECTS_DIRECTORY)
    }

    pub fn guest_gitdir_path(&self) -> PathBuf {
        self.session.directory.join(GUEST_DIRECTORY)
    }

    pub fn object_count(&self) -> usize {
        self.object_count
    }
}

pub fn stage_microvm_worktree_gitdir(worktree: &Path) -> Result<PathBuf> {
    let guest_path = PathBuf::from(MICROVM_WORKTREE_PATH).join(MICROVM_WORKTREE_GIT_DIRECTORY);
    let source = open_admitted_linked_worktree(worktree, STAGE_WORKTREE_OPERATION)
        .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree))?;
    let head = source
        .head()
        .and_then(|reference| reference.peel_to_commit())
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    let directory = worktree.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    match fs::symlink_metadata(&directory) {
        Ok(metadata) => {
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::UnsafeWorktree));
            }
            inspect_guest_tree(&directory)
                .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::UnsafeWorktree))?;
            reject_guest_repository_redirects(&directory)
                .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::UnsafeWorktree))?;
            if fs::read(directory.join(CONFIG_FILE))
                .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::UnsafeWorktree))?
                != MICROVM_WORKTREE_CONFIG.as_bytes()
            {
                return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::UnsafeWorktree));
            }
            if fs::read(directory.join(HEAD_FILE))
                .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::UnsafeWorktree))?
                != format!("{}\n", head.id()).as_bytes()
            {
                return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::UnsafeWorktree));
            }
            let host_index = source
                .index()
                .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::UnsafeWorktree))?;
            let guest_index = Index::open(&directory.join(INDEX_FILE))
                .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::UnsafeWorktree))?;
            if !indexes_match(&host_index, &guest_index) {
                return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::UnsafeWorktree));
            }
            return Ok(guest_path);
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::UnsafeWorktree)),
    }
    let pending = tempfile::tempdir_in(worktree)
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    let staged_path = pending.path().join(MICROVM_WORKTREE_GIT_DIRECTORY);
    let mut options = RepositoryInitOptions::new();
    options.bare(true).no_reinit(true).external_template(false);
    let guest = Repository::init_opts(&staged_path, &options)
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    fs::write(staged_path.join(CONFIG_FILE), NEUTRAL_CONFIG)
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    match fs::remove_dir_all(staged_path.join(HOOKS_DIRECTORY)) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused)),
    }
    copy_graph(&source, &guest, head.id(), MicroVmStage::Artifact)?;
    guest
        .set_head_detached(head.id())
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    copy_index(&source, &guest, MicroVmStage::Artifact)?;
    fs::write(staged_path.join("info/exclude"), MICROVM_WORKTREE_EXCLUDE)
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    fs::write(staged_path.join(CONFIG_FILE), MICROVM_WORKTREE_CONFIG)
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    fs::rename(&staged_path, &directory)
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    Ok(guest_path)
}

pub fn reconcile_microvm_worktree_gitdir(worktree: &Path) -> Result<()> {
    let (host, _guard) =
        open_admitted_linked_worktree_for_write(worktree, RECONCILE_WORKTREE_OPERATION)
            .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    let directory = worktree.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    inspect_guest_tree(&directory)?;
    reject_guest_repository_redirects(&directory)?;
    let alternate = directory.join(ALTERNATES_FILE);
    match fs::symlink_metadata(&alternate) {
        Ok(_) => return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused)),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused)),
    }
    let config_path = directory.join(CONFIG_FILE);
    fs::write(&config_path, NEUTRAL_CONFIG)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    let imported = (|| {
        let guest = Repository::open_bare(&directory)
            .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
        let guest_head = guest
            .head()
            .and_then(|reference| reference.peel_to_commit())
            .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
        let host_head_reference = host
            .find_reference(HEAD_FILE)
            .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
        let original_symbolic_head = host_head_reference
            .symbolic_target()
            .map(|target| target.map(str::to_owned))
            .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
        let host_head = host_head_reference
            .peel_to_commit()
            .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
        if guest_head.id() != host_head.id()
            && !guest
                .graph_descendant_of(guest_head.id(), host_head.id())
                .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?
        {
            return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused));
        }
        copy_graph(&guest, &host, guest_head.id(), MicroVmStage::Reconcile)?;
        let mut imported_index = prepare_index(&guest, &host, MicroVmStage::Reconcile)?;
        host.set_head_detached(guest_head.id())
            .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
        if imported_index.write().is_err() {
            match original_symbolic_head {
                Some(ref name) => host.set_head(name),
                None => host.set_head_detached(host_head.id()),
            }
            .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
            return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused));
        }
        Ok(())
    })();
    fs::write(&config_path, MICROVM_WORKTREE_CONFIG)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    imported?;
    fs::remove_dir_all(&directory)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))
}

fn copy_index(source: &Repository, destination: &Repository, stage: MicroVmStage) -> Result<()> {
    prepare_index(source, destination, stage)?
        .write()
        .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))
}

fn prepare_index(
    source: &Repository,
    destination: &Repository,
    stage: MicroVmStage,
) -> Result<Index> {
    let index = source.index().map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    let mut imported =
        destination.index().map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    let source_objects =
        source.odb().map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    let destination_objects =
        destination.odb().map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    imported.clear().map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    for entry in index.iter() {
        let path = Path::new(
            std::str::from_utf8(&entry.path)
                .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?,
        );
        if path.components().next().is_none()
            || path.components().any(|part| !matches!(part, std::path::Component::Normal(_)))
            || path.starts_with(MICROVM_WORKTREE_GIT_FILE)
            || path.starts_with(MICROVM_WORKTREE_GIT_DIRECTORY)
        {
            return Err(refused(stage, MicroVmRefusal::HarvestRefused));
        }
        if entry.mode != GITLINK_FILEMODE as u32 {
            let object = source_objects
                .read(entry.id)
                .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
            if object.kind() != ObjectType::Blob
                || destination_objects
                    .write(object.kind(), object.data())
                    .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?
                    != entry.id
            {
                return Err(refused(stage, MicroVmRefusal::HarvestRefused));
            }
        }
        imported.add(&entry).map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    }
    Ok(imported)
}

fn indexes_match(host: &Index, guest: &Index) -> bool {
    host.len() == guest.len()
        && host.iter().zip(guest.iter()).all(|(host_entry, guest_entry)| {
            host_entry.path == guest_entry.path
                && host_entry.id == guest_entry.id
                && host_entry.mode == guest_entry.mode
                && host_entry.flags == guest_entry.flags
                && host_entry.flags_extended == guest_entry.flags_extended
        })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarvestedRef {
    pub ref_name: String,
    pub target: Oid,
    pub object_count: usize,
}

pub fn create_agent_object_snapshot(
    repo: &Repository,
    session: &AgentSnapshotSession,
    fence: u64,
) -> Result<ObjectSnapshot> {
    if fence == 0 {
        return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::StaleFence));
    }
    let root = canonical_session_root(&session.directory, repo.commondir(), repo.workdir())?;
    repo.find_commit(session.base_commit)
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    let snapshot_path = root.join(SNAPSHOT_DIRECTORY);
    match fs::symlink_metadata(&snapshot_path) {
        Ok(_) => return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused)),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused)),
    }
    let mut options = RepositoryInitOptions::new();
    options.bare(true).no_reinit(true).external_template(false);
    let snapshot = Repository::init_opts(&snapshot_path, &options)
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    fs::write(snapshot_path.join(CONFIG_FILE), NEUTRAL_CONFIG)
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    match fs::remove_dir_all(snapshot_path.join(HOOKS_DIRECTORY)) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused)),
    }
    let object_count = copy_graph(repo, &snapshot, session.base_commit, MicroVmStage::Artifact)?;
    let host_gitdir = repo
        .commondir()
        .canonicalize()
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::HarvestRefused))?;
    Ok(ObjectSnapshot {
        session: AgentSnapshotSession { directory: root, ..session.clone() },
        host_gitdir,
        fence,
        object_count,
    })
}

pub fn harvest_microvm_ref(
    session: &ObjectSnapshot,
    fence: u64,
    namespace: &str,
) -> Result<HarvestedRef> {
    if fence == 0 || fence != session.fence {
        return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::StaleFence));
    }
    let prefix = format!("{AGENT_REF_PREFIX}{}/", session.session.run_id);
    if !namespace.starts_with(&prefix)
        || namespace.len() == prefix.len()
        || !Reference::is_valid_name(namespace)
    {
        return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused));
    }
    let root = session
        .session
        .directory
        .canonicalize()
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    if root != session.session.directory {
        return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused));
    }
    let guest_path = root.join(GUEST_DIRECTORY);
    inspect_guest_tree(&guest_path)?;
    reject_guest_repository_redirects(&guest_path)?;
    let snapshot_path = root.join(SNAPSHOT_DIRECTORY);
    inspect_guest_tree(&snapshot_path)?;
    neutralize_guest_gitdir(&guest_path, &session.objects_path())?;
    let guest = Repository::open_bare(&guest_path)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    let guest_commondir = guest
        .commondir()
        .canonicalize()
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    if guest_commondir != guest_path {
        return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused));
    }
    neutralize(&guest)?;
    let reference = guest
        .find_reference(namespace)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    let target = reference
        .target()
        .ok_or_else(|| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    guest
        .find_commit(target)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    let quarantine = tempfile::tempdir_in(&root)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    let mut options = RepositoryInitOptions::new();
    options.bare(true).no_reinit(true).external_template(false);
    let staged = Repository::init_opts(quarantine.path(), &options)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    neutralize(&staged)?;
    let object_count = copy_graph(&guest, &staged, target, MicroVmStage::Reconcile)?;
    let host = Repository::open_ext(
        &session.host_gitdir,
        RepositoryOpenFlags::NO_SEARCH | RepositoryOpenFlags::NO_DOTGIT,
        &[] as &[&std::ffi::OsStr],
    )
    .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    let host_gitdir = host
        .commondir()
        .canonicalize()
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    if host_gitdir != session.host_gitdir {
        return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused));
    }
    neutralize(&host)?;
    let copied = copy_graph(&staged, &host, target, MicroVmStage::Reconcile)?;
    if copied != object_count {
        return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused));
    }
    host.reference(namespace, target, false, "gitvane agent harvest")
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    Ok(HarvestedRef { ref_name: namespace.to_owned(), target, object_count })
}

fn canonical_session_root(
    directory: &Path,
    common_dir: &Path,
    workdir: Option<&Path>,
) -> Result<PathBuf> {
    let metadata = fs::symlink_metadata(directory)
        .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree));
    }
    let root = directory
        .canonicalize()
        .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree))?;
    let common = common_dir
        .canonicalize()
        .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree))?;
    if root.starts_with(&common) || common.starts_with(&root) {
        return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree));
    }
    if let Some(workdir) = workdir {
        let checkout = workdir
            .canonicalize()
            .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree))?;
        if root.starts_with(&checkout) || checkout.starts_with(&root) {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree));
        }
    }
    Ok(root)
}

fn copy_graph(
    source: &Repository,
    destination: &Repository,
    root: Oid,
    stage: MicroVmStage,
) -> Result<usize> {
    let source_odb = source.odb().map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    let destination_odb =
        destination.odb().map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
    let mut pending = vec![root];
    let mut visited = HashSet::new();
    while let Some(oid) = pending.pop() {
        if !visited.insert(oid) {
            continue;
        }
        let data =
            source_odb.read(oid).map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
        let written = destination_odb
            .write(data.kind(), data.data())
            .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
        if written != oid {
            return Err(refused(stage, MicroVmRefusal::HarvestRefused));
        }
        let object = destination
            .find_object(oid, None)
            .map_err(|_| refused(stage, MicroVmRefusal::HarvestRefused))?;
        match data.kind() {
            ObjectType::Commit => {
                let commit = object
                    .as_commit()
                    .ok_or_else(|| refused(stage, MicroVmRefusal::HarvestRefused))?;
                pending.push(commit.tree_id());
                pending.extend(commit.parent_ids());
            }
            ObjectType::Tree => {
                let tree = object
                    .as_tree()
                    .ok_or_else(|| refused(stage, MicroVmRefusal::HarvestRefused))?;
                pending.extend(
                    tree.iter()
                        .filter(|entry| entry.filemode() != GITLINK_FILEMODE)
                        .map(|entry| entry.id()),
                );
            }
            ObjectType::Tag => {
                let tag = object
                    .as_tag()
                    .ok_or_else(|| refused(stage, MicroVmRefusal::HarvestRefused))?;
                pending.push(tag.target_id());
            }
            ObjectType::Blob => {}
            _ => return Err(refused(stage, MicroVmRefusal::HarvestRefused)),
        }
    }
    Ok(visited.len())
}

fn inspect_guest_tree(root: &Path) -> Result<()> {
    let mut pending = vec![root.to_path_buf()];
    let mut seen = 1usize;
    while let Some(path) = pending.pop() {
        let metadata = fs::symlink_metadata(&path)
            .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
        if metadata.file_type().is_symlink() || (!metadata.is_file() && !metadata.is_dir()) {
            return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused));
        }
        #[cfg(unix)]
        if metadata.is_file() && metadata.nlink() != 1 {
            return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused));
        }
        if metadata.is_dir() {
            let entries = fs::read_dir(&path)
                .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
            for entry in entries {
                let entry = entry.map_err(|_| {
                    refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused)
                })?;
                seen = seen.checked_add(1).filter(|count| *count <= MAX_GUEST_ENTRIES).ok_or_else(
                    || refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused),
                )?;
                pending.push(entry.path());
            }
        }
    }
    Ok(())
}

fn neutralize_guest_gitdir(guest_gitdir: &Path, snapshot_objects: &Path) -> Result<()> {
    let alternate_path = guest_gitdir.join(ALTERNATES_FILE);
    let size = fs::metadata(&alternate_path)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?
        .len();
    if size > MAX_ALTERNATE_BYTES {
        return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused));
    }
    let expected = snapshot_objects
        .canonicalize()
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    replace_guest_file(&alternate_path, format!("{}\n", expected.display()).as_bytes())?;
    replace_guest_file(&guest_gitdir.join(CONFIG_FILE), NEUTRAL_CONFIG.as_bytes())?;
    Ok(())
}

fn reject_guest_repository_redirects(guest_gitdir: &Path) -> Result<()> {
    for file in [COMMONDIR_FILE, GITDIR_FILE] {
        match fs::symlink_metadata(guest_gitdir.join(file)) {
            Ok(_) => return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused)),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused)),
        }
    }
    Ok(())
}

fn replace_guest_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    temporary
        .write_all(bytes)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    temporary
        .persist(path)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    Ok(())
}

fn neutralize(repo: &Repository) -> Result<()> {
    let config = Config::new()
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))?;
    repo.set_config(&config)
        .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::HarvestRefused))
}

fn refused(stage: MicroVmStage, reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage, reason }
}
