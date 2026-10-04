use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::io::Write;
use std::path::{Path, PathBuf};

use git2::{
    Config, ObjectType, Oid, Reference, Repository, RepositoryInitOptions, RepositoryOpenFlags,
};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::AgentRunId;

const SNAPSHOT_DIRECTORY: &str = "snapshot.git";
const GUEST_DIRECTORY: &str = "guest.git";
const OBJECTS_DIRECTORY: &str = "objects";
const ALTERNATES_FILE: &str = "objects/info/alternates";
const CONFIG_FILE: &str = "config";
const COMMONDIR_FILE: &str = "commondir";
const GITDIR_FILE: &str = "gitdir";
const HOOKS_DIRECTORY: &str = "hooks";
const AGENT_REF_PREFIX: &str = "refs/gitvane/agents/";
const NEUTRAL_CONFIG: &str = "[core]\n\trepositoryformatversion = 0\n\tbare = true\n";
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
