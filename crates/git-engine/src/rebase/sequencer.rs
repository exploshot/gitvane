use super::*;

const INVALID_SEQUENCER_DIRECTORY_DETAIL: &str = "the retained sequencer directory is invalid";
#[cfg(unix)]
const SEQUENCER_TOKEN_BYTES: usize = SEQUENCER_RANDOM_BYTES * 2;
#[cfg(unix)]
const SEQUENCER_STAGING_PREFIX: &str = ".pending-";
#[cfg(unix)]
const SEQUENCER_CREATE_ATTEMPTS: usize = 16;
#[cfg(unix)]
const SEQUENCER_DIRECTORY_MODE: rustix::fs::Mode = rustix::fs::Mode::RWXU;
#[cfg(unix)]
const SEQUENCER_CREATE_EXHAUSTED_DETAIL: &str = "could not reserve a unique sequencer directory";
#[cfg(unix)]
static SEQUENCER_IDENTITIES: OnceLock<Mutex<HashMap<PathBuf, (fs::File, String)>>> =
    OnceLock::new();

#[cfg(unix)]
pub(super) fn sequencer_identities() -> &'static Mutex<HashMap<PathBuf, (fs::File, String)>> {
    SEQUENCER_IDENTITIES.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(unix)]
pub fn verify_retained_rebase_sequencer_identity(
    source_git_directory: &Path,
    path: &Path,
    directory: &fs::File,
) -> Result<bool, Error> {
    let source =
        crate::repository::open_repository_directory(source_git_directory, REBASE_EXECUTE_STEP)?;
    let registration = read_recovery_registration(
        &source,
        &recovery_directory(&source)?.join(registration_name(path)?),
    )?;
    let identity = sequencer_identity(directory)?;
    let identity_matches = registration.sequencer_identity == identity;
    if !identity_matches {
        return Ok(false);
    }
    let disk_token = read_sequencer_token(directory)?;
    let token_matches = disk_token == registration.sequencer_token;
    if !token_matches {
        return Err(invalid_recovery());
    }
    let identities = sequencer_identities()
        .lock()
        .map_err(|_| rebase_error(REBASE_EXECUTE_STEP, SEQUENCER_IDENTITY_REGISTRY_DETAIL))?;
    match identities.get(path) {
        Some((created, token)) => {
            if disk_token != *token || registration.sequencer_token != *token {
                return Err(invalid_recovery());
            }
            Ok(sequencer_identity(created)? == identity)
        }
        None => Ok(identity_matches && token_matches),
    }
}

#[cfg(unix)]
pub(super) fn sequencer_identity(directory: &fs::File) -> Result<String, Error> {
    let metadata = directory.metadata().map_err(|_| invalid_sequencer_path())?;
    if !metadata.is_dir() {
        return Err(invalid_sequencer_path());
    }
    Ok(format!("{}:{}", metadata.dev(), metadata.ino()))
}

#[cfg(unix)]
fn read_sequencer_token(directory: &fs::File) -> Result<String, Error> {
    let bytes = read_sequencer_file(directory, SEQUENCER_TOKEN_FILE, SEQUENCER_TOKEN_BYTES as u64)?;
    if bytes.len() != SEQUENCER_TOKEN_BYTES || !bytes.iter().all(u8::is_ascii_hexdigit) {
        return Err(invalid_recovery());
    }
    String::from_utf8(bytes).map_err(|_| invalid_recovery())
}

#[cfg(unix)]
fn read_sequencer_file(directory: &fs::File, name: &str, limit: u64) -> Result<Vec<u8>, Error> {
    let git_directory = rustix::fs::openat(
        directory,
        SEQUENCER_GIT_DIRECTORY,
        rustix::fs::OFlags::RDONLY
            | rustix::fs::OFlags::DIRECTORY
            | rustix::fs::OFlags::NOFOLLOW
            | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
    .map_err(|_| invalid_recovery())?;
    let descriptor = rustix::fs::openat(
        &git_directory,
        name,
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
    .map_err(|_| invalid_recovery())?;
    let file = fs::File::from(descriptor);
    let metadata = file.metadata().map_err(|_| invalid_recovery())?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(invalid_recovery());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).map_err(|_| invalid_recovery())?;
    if bytes.len() as u64 > limit {
        return Err(invalid_recovery());
    }
    Ok(bytes)
}

#[cfg(unix)]
pub(super) fn unregister_sequencer_identity(path: &Path) -> Result<(), Error> {
    let mut identities = sequencer_identities()
        .lock()
        .map_err(|_| rebase_error(REBASE_EXECUTE_STEP, SEQUENCER_IDENTITY_REGISTRY_DETAIL))?;
    identities.remove(path);
    Ok(())
}

#[cfg(unix)]
fn create_sequencer_directory(
    source: &Repository,
    root: &Path,
    upstream: Oid,
    session: &RebaseSession,
) -> Result<(PathBuf, fs::File, String, Repository), Error> {
    let flags = rustix::fs::OFlags::RDONLY
        | rustix::fs::OFlags::DIRECTORY
        | rustix::fs::OFlags::NOFOLLOW
        | rustix::fs::OFlags::CLOEXEC;
    let parent = rustix::fs::open(root, flags, rustix::fs::Mode::empty())
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    for _ in 0..SEQUENCER_CREATE_ATTEMPTS {
        let mut random = [0; SEQUENCER_RANDOM_BYTES];
        getrandom::fill(&mut random)
            .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
        let suffix = random.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        let name = format!("{SEQUENCER_DIRECTORY_PREFIX}{suffix}");
        let staging = format!("{SEQUENCER_STAGING_PREFIX}{name}");
        match rustix::fs::mkdirat(&parent, staging.as_str(), SEQUENCER_DIRECTORY_MODE) {
            Ok(()) => {
                let path = root.join(&name);
                let directory = fs::File::from(
                    rustix::fs::openat(&parent, staging.as_str(), flags, rustix::fs::Mode::empty())
                        .map_err(|_| invalid_sequencer_path())?,
                );
                let mut token_bytes = [0; SEQUENCER_RANDOM_BYTES];
                getrandom::fill(&mut token_bytes)
                    .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
                let token: String = token_bytes.iter().map(|byte| format!("{byte:02x}")).collect();
                let staged_path = root.join(&staging);
                let populated =
                    populate_sequencer(source, &staged_path, upstream, session, &directory, &token);
                let repository = match populated {
                    Ok(repository) => repository,
                    Err(error) => {
                        fs::remove_dir_all(&staged_path).map_err(|cleanup| {
                            rebase_error(REBASE_EXECUTE_STEP, format!("{error}; {cleanup}"))
                        })?;
                        return Err(error);
                    }
                };
                drop(repository);
                if read_sequencer_token(&directory)? != token {
                    return Err(invalid_recovery());
                }
                verify_retained_rebase_sequencer_directory(&directory)?;
                let session_bytes = encode_rebase_session(session)?;
                if read_sequencer_file(&directory, REBASE_SESSION_FILE, MAX_SESSION_BYTES)?
                    != session_bytes
                {
                    return Err(invalid_recovery());
                }
                directory
                    .sync_all()
                    .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
                publish_sequencer_directory(&parent, &staging, &name, &directory)?;
                fs::File::from(
                    parent
                        .try_clone()
                        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?,
                )
                .sync_all()
                .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
                let repository = open_sequencer_repository(&path, REBASE_EXECUTE_STEP)?;
                return Ok((path, directory, token, repository));
            }
            Err(rustix::io::Errno::EXIST) => {}
            Err(error) => return Err(rebase_error(REBASE_EXECUTE_STEP, error.to_string())),
        }
    }
    Err(rebase_error(REBASE_EXECUTE_STEP, SEQUENCER_CREATE_EXHAUSTED_DETAIL))
}

impl SequencerRepository {
    pub(super) fn new(
        source_repository: &Repository,
        upstream: Oid,
        session: &RebaseSession,
    ) -> Result<Self, Error> {
        let root = sequencer_root(source_repository)?;
        match fs::create_dir(&root) {
            Ok(()) => sync_recovery_directory(source_repository.path())?,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(rebase_error(REBASE_EXECUTE_STEP, error.to_string())),
        }
        validate_recovery_directory(&root)?;
        #[cfg(unix)]
        let (directory, descriptor, token, repository) =
            create_sequencer_directory(source_repository, &root, upstream, session)?;
        #[cfg(not(unix))]
        let directory = tempfile::Builder::new()
            .prefix(SEQUENCER_DIRECTORY_PREFIX)
            .tempdir_in(&root)
            .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?
            .keep();
        #[cfg(unix)]
        if let Err(error) = register_sequencer_identity(&directory, descriptor, token) {
            return Err(discard_sequencer(source_repository, &directory, error));
        }
        if let Err(error) = register_recovery(source_repository, &directory) {
            return Err(discard_sequencer(source_repository, &directory, error));
        }
        #[cfg(not(unix))]
        let repository = match populate_sequencer(source_repository, &directory, upstream, session)
        {
            Ok(repository) => repository,
            Err(error) => return Err(discard_sequencer(source_repository, &directory, error)),
        };
        Ok(Self { repository, directory })
    }

    pub(super) fn retain_for_pause(self, source: &Repository) -> Result<PathBuf, Error> {
        let Self { repository, directory } = self;
        drop(repository);
        let path = directory;
        sync_recovery_directory(&sequencer_root(source)?)?;
        validate_sequencer_path(source, path_to_str(&path)?)
    }
}

fn populate_sequencer(
    source_repository: &Repository,
    directory: &Path,
    upstream: Oid,
    session: &RebaseSession,
    #[cfg(unix)] directory_descriptor: &fs::File,
    #[cfg(unix)] token: &str,
) -> Result<Repository, Error> {
    let source_path = source_repository.path();
    let source_path = source_path
        .to_str()
        .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, NON_UTF8_PATH_DETAIL))?;
    let repository = Repository::clone(source_path, directory)
        .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    #[cfg(unix)]
    write_initial_sequencer_file(directory_descriptor, SEQUENCER_TOKEN_FILE, token.as_bytes())?;
    repository
        .set_head_detached(upstream)
        .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    {
        let upstream_commit = repository
            .find_commit(upstream)
            .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
        let upstream_tree =
            upstream_commit.tree().map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
        let mut checkout = git2::build::CheckoutBuilder::new();
        checkout.force();
        crate::checkout::require_no_folded_names_replaced(
            &repository,
            Some(upstream_tree.as_object()),
            None,
            Some(&checkout),
        )?;
        repository
            .checkout_tree(upstream_tree.as_object(), Some(&mut checkout))
            .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    }
    inherit_filters(source_repository, &repository)?;
    #[cfg(unix)]
    {
        write_initial_sequencer_file(
            directory_descriptor,
            Path::new(PRIVATE_SEQUENCER_MARKER_FILE)
                .file_name()
                .ok_or_else(invalid_sequencer_path)?
                .to_str()
                .ok_or_else(invalid_sequencer_path)?,
            SEQUENCER_MARKER_CONTENT.as_bytes(),
        )?;
        write_initial_sequencer_file(
            directory_descriptor,
            REBASE_SESSION_FILE,
            &encode_rebase_session(session)?,
        )?;
    }
    #[cfg(not(unix))]
    {
        write_sequencer_marker(directory)?;
        write_rebase_session(&repository, session)?;
    }
    Ok(repository)
}

// The clone's files stay as stored, its settings clean what the person
// resolves there. NGG-4444.
fn inherit_filters(source: &Repository, clone: &Repository) -> Result<(), Error> {
    let failed = |err| rebase_git_error(REBASE_EXECUTE_STEP, err);
    let settings = source.config().map_err(failed)?;
    let mut local = clone
        .config()
        .and_then(|config| config.open_level(git2::ConfigLevel::Local))
        .map_err(failed)?;
    let mut entries = settings.entries(Some(INHERITED_SETTINGS)).map_err(failed)?;
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(failed)?;
        let name = entry.name().map_err(failed)?;
        if entry.has_value() {
            local.set_str(name, entry.value().map_err(failed)?)
        } else {
            local.set_bool(name, true)
        }
        .map_err(failed)?;
    }
    let storage = crate::lfs_pointer::lfs_storage_root(source)?;
    local
        .set_str(crate::lfs_pointer::LFS_STORAGE_CONFIG_KEY, path_to_str(&storage)?)
        .map_err(failed)?;
    let file_failed = |err: std::io::Error| rebase_error(REBASE_EXECUTE_STEP, err.to_string());
    match fs::read(source.commondir().join(INFO_ATTRIBUTES_FILE)) {
        Ok(attributes) => {
            let target = clone.path().join(INFO_ATTRIBUTES_FILE);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(file_failed)?;
            }
            fs::write(target, attributes).map_err(file_failed)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(file_failed(error)),
    }
}

pub(crate) fn private_clone_source(clone: &Repository) -> Result<Option<Repository>, Error> {
    let private = clone
        .workdir()
        .is_some_and(|workdir| workdir.join(PRIVATE_SEQUENCER_MARKER_FILE).is_file());
    if !private {
        return Ok(None);
    }
    let failed = |err| rebase_git_error(REBASE_EXECUTE_STEP, err);
    let origin = clone.find_remote(ORIGIN_REMOTE).map_err(failed)?;
    let path = Path::new(origin.url().map_err(failed)?);
    crate::repository::open_repository_path(path).map(Some)
}

pub(crate) fn source_cleans(clone: &Repository, driver: &str) -> Result<bool, Error> {
    let Some(source) = private_clone_source(clone)? else {
        return Ok(false);
    };
    let failed = |err| rebase_git_error(REBASE_EXECUTE_STEP, err);
    let config = source.config().map_err(failed)?;
    crate::external_filter::configures_clean(&config, driver).map_err(failed)
}

pub(super) fn discard_sequencer(source: &Repository, path: &Path, error: Error) -> Error {
    let discarded = remove_sequencer_directory(path).and_then(|()| {
        let journal = recovery_directory(source)?;
        remove_journal_entry(&journal, &journal.join(registration_name(path)?))
    });
    match discarded {
        Ok(()) => error,
        Err(discard_error) => rebase_error(
            REBASE_EXECUTE_STEP,
            format!("{error}; {discard_error}; {RETAINED_SEQUENCER_HINT}: {}", path.display()),
        ),
    }
}

#[cfg(not(unix))]
fn write_sequencer_marker(directory: &Path) -> Result<(), Error> {
    fs::write(directory.join(PRIVATE_SEQUENCER_MARKER_FILE), SEQUENCER_MARKER_CONTENT)
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))
}

pub(super) fn validate_sequencer_in_root(
    sequencer_path: &Path,
    root: &Path,
) -> Result<PathBuf, Error> {
    if !sequencer_path.is_absolute()
        || sequencer_path.components().any(|component| matches!(component, Component::ParentDir))
    {
        return Err(invalid_sequencer_path());
    }
    let sequencer_metadata =
        fs::symlink_metadata(sequencer_path).map_err(|_| invalid_sequencer_path())?;
    if !sequencer_metadata.is_dir() || sequencer_metadata.file_type().is_symlink() {
        return Err(invalid_sequencer_path());
    }
    let sequencer_path = sequencer_path.canonicalize().map_err(|_| invalid_sequencer_path())?;
    let parent = sequencer_path.parent().ok_or_else(invalid_sequencer_path)?;
    if parent != root {
        return Err(invalid_sequencer_path());
    }
    let name = sequencer_path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(invalid_sequencer_path)?;
    if !name.starts_with(SEQUENCER_DIRECTORY_PREFIX) {
        return Err(invalid_sequencer_path());
    }
    let git_directory = sequencer_path.join(SEQUENCER_GIT_DIRECTORY);
    let git_metadata =
        fs::symlink_metadata(&git_directory).map_err(|_| invalid_sequencer_path())?;
    if !git_metadata.is_dir() || git_metadata.file_type().is_symlink() {
        return Err(invalid_sequencer_path());
    }
    let marker_path = sequencer_path.join(PRIVATE_SEQUENCER_MARKER_FILE);
    let marker_metadata =
        fs::symlink_metadata(&marker_path).map_err(|_| invalid_sequencer_path())?;
    if !marker_metadata.is_file()
        || marker_metadata.file_type().is_symlink()
        || marker_metadata.len() != SEQUENCER_MARKER_CONTENT.len() as u64
    {
        return Err(invalid_sequencer_path());
    }
    let marker = fs::read_to_string(marker_path).map_err(|_| invalid_sequencer_path())?;
    if marker != SEQUENCER_MARKER_CONTENT {
        return Err(invalid_sequencer_path());
    }
    open_sequencer_repository(&sequencer_path, OPEN_SEQUENCER_OPERATION)
        .map_err(|_| invalid_sequencer_path())?;
    Ok(sequencer_path)
}

pub(crate) fn open_sequencer_repository(
    path: &Path,
    operation: &'static str,
) -> Result<Repository, Error> {
    let repository =
        Repository::open(path).map_err(|error| crate::repository::git_err(operation, error))?;
    if canonical_repository_path(&repository)? != path.join(SEQUENCER_GIT_DIRECTORY) {
        return Err(invalid_sequencer_path());
    }
    let workdir = repository.workdir().ok_or_else(invalid_sequencer_path)?;
    if workdir.canonicalize().map_err(|_| invalid_sequencer_path())? != path {
        return Err(invalid_sequencer_path());
    }
    Ok(repository)
}

pub(super) fn invalid_sequencer_path() -> Error {
    Error::Validation { reason: INVALID_SEQUENCER_DIRECTORY_DETAIL.to_string() }
}

pub(super) fn canonical_repository_path(repository: &Repository) -> Result<PathBuf, Error> {
    repository
        .path()
        .canonicalize()
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))
}

pub(super) fn sequencer_root(source: &Repository) -> Result<PathBuf, Error> {
    Ok(canonical_repository_path(source)?.join(SEQUENCER_ROOT_DIRECTORY))
}

pub fn is_retained_rebase_sequencer_path(source_git_directory: &Path, path: &Path) -> bool {
    path.parent() == Some(source_git_directory.join(SEQUENCER_ROOT_DIRECTORY).as_path())
}
