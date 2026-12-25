use super::*;
use crate::open_change::OpenChange;

const RECOVERY_DIRECTORY: &str = "ngg-rebase-recoveries";
const RECOVERY_JOURNAL_VERSION: u32 = 3;
const MAX_RECOVERY_RECORD_BYTES: u64 = 16 * 1024;
const PUBLISHING_DETAIL: &str = "publication may have started; inspect recovery references before continuing; abort restores the source unless its branch already moved";
const INVALID_RECOVERY_DETAIL: &str = "invalid or unregistered rebase recovery journal entry";
const PAUSED_RECOVERY_DETAIL: &str =
    "retained rebase can be continued after resolving conflicts or completing edits";
const JOURNAL_TEMP_PREFIX: &str = ".pending-";
const RECOVERY_SCAN_LIMIT: usize = MAX_RECOVERY_SESSIONS + MAX_PENDING_RECOVERY_ENTRIES;
const REGISTRATION_EXTENSION: &str = "json";
const COMPLETED_REGISTRATION_EXTENSION: &str = "completed";
const COMPLETED_SESSION_DETAIL: &str =
    "rebase session completed; retained sequencer cleanup is pending";
const ABANDONED_SEQUENCER_DETAIL: &str = "sequencer creation was interrupted before its marker was written; explicit cleanup removes the registered incomplete directory";
const UNOWNED_ABANDONED_SEQUENCER_DETAIL: &str = "unregistered sequencer directory has no marker; GitVane cannot prove it created the directory and will not remove it";
const DAMAGED_SEQUENCER_DETAIL: &str =
    "registered sequencer marker is damaged; explicit cleanup removes the registered directory";
const UNOWNED_DAMAGED_SEQUENCER_DETAIL: &str = "unregistered sequencer marker is damaged; GitVane cannot prove it created the directory and will not remove it";

pub fn cleanup_rebase_session(
    repo_path: &str,
    pause: RebasePause,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let source = crate::caller_config::open(repo_path, environment)?;
    let change = OpenChange::begin(REBASE_EXECUTE_STEP)?;
    let registration_lock = lock_session(&source)?;
    let result = cleanup_registered(&source, &pause, environment);
    release_session(result, registration_lock)?;
    change.complete();
    Ok(())
}

fn cleanup_registered(
    source: &Repository,
    pause: &RebasePause,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let location = sequencer_location(source, &pause.sequencer_path)?;
    let directory = recovery_directory(source)?;
    let completed = directory.join(completed_registration_name(&location)?);
    if !path_is_missing(&completed)? {
        read_completed_registration(source, &completed)?;
        remove_recovery_refs(source, &location, environment)?;
        return finish_completed_session(source, &location, environment);
    }
    let registered = directory.join(registration_name(&location)?);
    if path_is_missing(&location)? {
        if path_is_missing(&registered)? {
            return Err(preserved_sequencer_error(invalid_sequencer_path(), &pause.sequencer_path));
        }
        read_recovery_registration(source, &registered)?;
        remove_recovery_refs(source, &location, environment)?;
        return remove_journal_entry(&directory, &registered);
    }
    if !path_is_missing(&registered)? && sequencer_marker(&location)? != SequencerMarker::Present {
        return cleanup_unusable_sequencer(
            source,
            &location,
            &registered,
            &pause.sequencer_path,
            environment,
        );
    }
    let path = validate_sequencer_path(source, &pause.sequencer_path)?;
    if path_is_missing(&directory.join(registration_name(&path)?))? {
        register_recovery(source, &path)?;
    }
    read_recovery_registration(source, &directory.join(registration_name(&path)?))?;
    let repository = open_sequencer_repository(&path, REBASE_EXECUTE_STEP)?;
    let operation_lock = lock_session(&repository)?;
    match read_rebase_session(&repository) {
        Ok(session) => validate_rebase_session(source, &repository, pause, &session)?,
        Err(error) => {
            if !matches!(&error, Error::Rebase { .. }) {
                return Err(error);
            }
            read_recovery_registration(source, &directory.join(registration_name(&path)?))?;
        }
    }
    validate_sequencer_path(source, &pause.sequencer_path)?;
    complete_recovery_registration(source, &path)?;
    remove_recovery_refs(source, &path, environment)?;
    drop(repository);
    let result = finish_completed_session(source, &path, environment);
    release_session(result, operation_lock)
}

fn cleanup_unusable_sequencer(
    source: &Repository,
    location: &Path,
    registered: &Path,
    value: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    read_recovery_registration(source, registered)
        .map_err(|error| preserved_sequencer_error(error, value))?;
    if !entry_metadata(location)?.is_some_and(|metadata| is_real_directory(&metadata)) {
        return Err(preserved_sequencer_error(invalid_sequencer_path(), value));
    }
    complete_recovery_registration(source, location)?;
    remove_recovery_refs(source, location, environment)?;
    finish_completed_session(source, location, environment)
}

fn unusable_sequencer_entry(
    registration_path: String,
    sequencer_path: &str,
    marker: SequencerMarker,
    ownership: SequencerOwnership,
) -> Option<RebaseRecoveryEntry> {
    let (reason, detail) = match (marker, ownership) {
        (SequencerMarker::Present, _) => return None,
        (SequencerMarker::Missing, SequencerOwnership::Registered) => {
            (RebaseRecoveryUnavailableReason::AbandonedIncomplete, ABANDONED_SEQUENCER_DETAIL)
        }
        (SequencerMarker::Missing, SequencerOwnership::Unproven) => (
            RebaseRecoveryUnavailableReason::AbandonedIncomplete,
            UNOWNED_ABANDONED_SEQUENCER_DETAIL,
        ),
        (SequencerMarker::Damaged, SequencerOwnership::Registered) => {
            (RebaseRecoveryUnavailableReason::SequencerDamaged, DAMAGED_SEQUENCER_DETAIL)
        }
        (SequencerMarker::Damaged, SequencerOwnership::Unproven) => {
            (RebaseRecoveryUnavailableReason::SequencerDamaged, UNOWNED_DAMAGED_SEQUENCER_DETAIL)
        }
    };
    Some(RebaseRecoveryEntry::Unavailable(RebaseRecoveryUnavailable {
        registration_path,
        sequencer_path: sequencer_path.to_owned(),
        reason,
        detail: detail.to_owned(),
    }))
}

pub fn list_rebase_recoveries(repo_path: &str) -> Result<RebaseRecoveryListing, Error> {
    let source = open_repository(repo_path)?;
    list_registered_recoveries(&source)
}

#[cfg(unix)]
pub fn verify_retained_rebase_sequencer_directory(directory: &fs::File) -> Result<(), Error> {
    let directory_flags = rustix::fs::OFlags::RDONLY
        | rustix::fs::OFlags::DIRECTORY
        | rustix::fs::OFlags::NOFOLLOW
        | rustix::fs::OFlags::CLOEXEC;
    let git_directory = rustix::fs::openat(
        directory,
        SEQUENCER_GIT_DIRECTORY,
        directory_flags,
        rustix::fs::Mode::empty(),
    )
    .map_err(|_| invalid_sequencer_path())?;
    let marker_flags =
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::CLOEXEC;
    let marker = rustix::fs::openat(
        &git_directory,
        Path::new(PRIVATE_SEQUENCER_MARKER_FILE).file_name().ok_or_else(invalid_sequencer_path)?,
        marker_flags,
        rustix::fs::Mode::empty(),
    )
    .map_err(|_| invalid_sequencer_path())?;
    let marker = fs::File::from(marker);
    let metadata = marker.metadata().map_err(|_| invalid_sequencer_path())?;
    if !metadata.is_file() || metadata.len() != SEQUENCER_MARKER_CONTENT.len() as u64 {
        return Err(invalid_sequencer_path());
    }
    let mut content = String::new();
    marker
        .take(SEQUENCER_MARKER_CONTENT.len() as u64 + 1)
        .read_to_string(&mut content)
        .map_err(|_| invalid_sequencer_path())?;
    if content != SEQUENCER_MARKER_CONTENT {
        return Err(invalid_sequencer_path());
    }
    Ok(())
}

fn list_registered_recoveries(source: &Repository) -> Result<RebaseRecoveryListing, Error> {
    let mut entries = Vec::new();
    for path in unjournaled_sequencers(source)? {
        let sequencer_path = path_to_string(&path)?;
        let marker = sequencer_marker(&path)?;
        if let Some(entry) = unusable_sequencer_entry(
            String::new(),
            &sequencer_path,
            marker,
            SequencerOwnership::Unproven,
        ) {
            entries.push(entry);
            continue;
        }
        let entry = match retained_recovery(source, &sequencer_path) {
            Ok(recovery) => RebaseRecoveryEntry::Available(recovery),
            Err((reason, error)) => RebaseRecoveryEntry::Unavailable(RebaseRecoveryUnavailable {
                registration_path: String::new(),
                sequencer_path,
                reason,
                detail: error.to_string(),
            }),
        };
        entries.push(entry);
    }
    for record in recovery_registrations(source)? {
        let (registration_path, registration) = match record {
            RecoveryRecord::Valid { path, registration } => (path, registration),
            RecoveryRecord::Completed { path, registration } => {
                entries.push(RebaseRecoveryEntry::Unavailable(RebaseRecoveryUnavailable {
                    registration_path: registration_display_path(&path),
                    sequencer_path: registration.sequencer_path,
                    reason: RebaseRecoveryUnavailableReason::SessionNotPaused,
                    detail: COMPLETED_SESSION_DETAIL.to_string(),
                }));
                continue;
            }
            RecoveryRecord::Invalid { path, error } => {
                entries.push(RebaseRecoveryEntry::Unavailable(RebaseRecoveryUnavailable {
                    registration_path: registration_display_path(&path),
                    sequencer_path: String::new(),
                    reason: RebaseRecoveryUnavailableReason::RegistrationInvalid,
                    detail: error.to_string(),
                }));
                continue;
            }
        };
        let unusable =
            registered_sequencer_marker(source, &registration.sequencer_path)?.and_then(|marker| {
                unusable_sequencer_entry(
                    registration_display_path(&registration_path),
                    &registration.sequencer_path,
                    marker,
                    SequencerOwnership::Registered,
                )
            });
        if let Some(entry) = unusable {
            entries.push(entry);
            continue;
        }
        let entry = match retained_recovery(source, &registration.sequencer_path) {
            Ok(recovery) => RebaseRecoveryEntry::Available(recovery),
            Err((reason, error)) => RebaseRecoveryEntry::Unavailable(RebaseRecoveryUnavailable {
                registration_path: registration_display_path(&registration_path),
                sequencer_path: registration.sequencer_path.clone(),
                reason,
                detail: error.to_string(),
            }),
        };
        entries.push(entry);
    }
    Ok(RebaseRecoveryListing { entries })
}

pub(super) fn ensure_no_active_rebase(repo_path: &str) -> Result<(), Error> {
    let source = open_repository(repo_path)?;
    for path in unjournaled_sequencers(&source)? {
        if sequencer_marker(&path)? == SequencerMarker::Missing {
            continue;
        }
        match retained_recovery(&source, path_to_str(&path)?) {
            Ok(recovery) if recovery.can_continue || recovery.can_abort => {
                return Err(Error::RebaseInProgress);
            }
            Ok(_) => {}
            Err((_, _)) => return Err(Error::RebaseInProgress),
        }
    }
    ensure_no_active_rebase_in(&source)
}

pub(crate) fn ensure_no_active_rebase_in(source: &Repository) -> Result<(), Error> {
    if native_rebase_state(source) {
        return Err(Error::RebaseInProgress);
    }
    let records = recovery_registrations(source)?;
    for record in records {
        match record {
            RecoveryRecord::Completed { .. } => {}
            RecoveryRecord::Valid { registration, .. }
                if registered_sequencer_is_missing(source, &registration.sequencer_path)?
                    || registered_sequencer_marker(source, &registration.sequencer_path)?
                        == Some(SequencerMarker::Missing) => {}
            RecoveryRecord::Valid { registration, .. } => {
                match retained_recovery(source, &registration.sequencer_path) {
                    Ok(recovery) if recovery.can_continue || recovery.can_abort => {
                        return Err(Error::RebaseInProgress);
                    }
                    Ok(_) => {}
                    Err((_, _)) => return Err(Error::RebaseInProgress),
                }
            }
            RecoveryRecord::Invalid { path, .. } if is_pending_registration(&path) => {}
            RecoveryRecord::Invalid { .. } => return Err(Error::RebaseInProgress),
        }
    }
    Ok(())
}

pub(super) fn is_pending_registration(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.as_encoded_bytes().starts_with(JOURNAL_TEMP_PREFIX.as_bytes()))
}

fn is_completed_registration(path: &Path) -> bool {
    !is_pending_registration(path)
        && path.extension() == Some(std::ffi::OsStr::new(COMPLETED_REGISTRATION_EXTENSION))
}

fn registered_sequencer_is_missing(source: &Repository, value: &str) -> Result<bool, Error> {
    let root = sequencer_root(source)?;
    let path = Path::new(value);
    match path.file_name() {
        Some(name) if path.parent() == Some(root.as_path()) => path_is_missing(&root.join(name)),
        _ => Ok(false),
    }
}

pub(super) fn path_is_missing(path: &Path) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(rebase_error(REBASE_EXECUTE_STEP, error.to_string())),
    }
}

fn registered_sequencer_marker(
    source: &Repository,
    value: &str,
) -> Result<Option<SequencerMarker>, Error> {
    let root = sequencer_root(source)?;
    let path = Path::new(value);
    match path.file_name() {
        Some(name) if path.parent() == Some(root.as_path()) => {
            let location = root.join(name);
            if path_is_missing(&location)? {
                return Ok(None);
            }
            sequencer_marker(&location).map(Some)
        }
        _ => Ok(None),
    }
}

fn entry_metadata(path: &Path) -> Result<Option<fs::Metadata>, Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(rebase_error(REBASE_EXECUTE_STEP, error.to_string())),
    }
}

fn is_real_directory(metadata: &fs::Metadata) -> bool {
    metadata.is_dir() && !metadata.file_type().is_symlink()
}

fn sequencer_marker(path: &Path) -> Result<SequencerMarker, Error> {
    if !entry_metadata(path)?.is_some_and(|metadata| is_real_directory(&metadata)) {
        return Ok(SequencerMarker::Damaged);
    }
    match entry_metadata(&path.join(SEQUENCER_GIT_DIRECTORY))? {
        None => return Ok(SequencerMarker::Missing),
        Some(metadata) if !is_real_directory(&metadata) => return Ok(SequencerMarker::Damaged),
        Some(_) => {}
    }
    let marker_path = path.join(PRIVATE_SEQUENCER_MARKER_FILE);
    match entry_metadata(&marker_path)? {
        None => return Ok(SequencerMarker::Missing),
        Some(metadata)
            if !metadata.is_file()
                || metadata.file_type().is_symlink()
                || metadata.len() != SEQUENCER_MARKER_CONTENT.len() as u64 =>
        {
            return Ok(SequencerMarker::Damaged);
        }
        Some(_) => {}
    }
    let marker = fs::read(&marker_path)
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    if marker == SEQUENCER_MARKER_CONTENT.as_bytes() {
        Ok(SequencerMarker::Present)
    } else {
        Ok(SequencerMarker::Damaged)
    }
}

fn sequencer_location(source: &Repository, value: &str) -> Result<PathBuf, Error> {
    let root = sequencer_root(source)?;
    let path = Path::new(value);
    if path.parent() != Some(root.as_path()) {
        return Err(rebase_error(
            REBASE_EXECUTE_STEP,
            format!("{EARLIER_LOCATION_DETAIL}: {value}"),
        ));
    }
    if !path_is_missing(&root)? {
        validate_recovery_directory(&root)?;
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| name.starts_with(SEQUENCER_DIRECTORY_PREFIX) && !name.contains('\0'))
        .ok_or_else(|| preserved_sequencer_error(invalid_sequencer_path(), value))?;
    Ok(root.join(name))
}

pub(super) fn preserved_sequencer_error(error: Error, value: &str) -> Error {
    rebase_error(
        REBASE_EXECUTE_STEP,
        format!("{error}; recovery journal preserved for retained sequencer: {value}"),
    )
}

pub(super) fn reclaim_recovery_journal(
    source: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let directory = recovery_directory(source)?;
    if !path_is_missing(&directory)? {
        validate_recovery_directory(&directory)?;
        let entries = fs::read_dir(&directory)
            .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?
            .take(RECOVERY_SCAN_LIMIT)
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
        for path in entries {
            if is_pending_registration(&path) {
                remove_journal_entry(&directory, &path)?;
            } else if is_completed_registration(&path) {
                let registration = read_completed_registration(source, &path)?;
                let sequencer = sequencer_location(source, &registration.sequencer_path)?;
                finish_completed_session(source, &sequencer, environment)?;
            }
        }
    }
    register_unjournaled_sequencers(source)
}

fn register_unjournaled_sequencers(source: &Repository) -> Result<(), Error> {
    for path in unjournaled_sequencers(source)? {
        if sequencer_marker(&path)? == SequencerMarker::Missing {
            continue;
        }
        let path = validate_sequencer_path(source, path_to_str(&path)?)?;
        register_recovery(source, &path)?;
    }
    Ok(())
}

fn unjournaled_sequencers(source: &Repository) -> Result<Vec<PathBuf>, Error> {
    let root = sequencer_root(source)?;
    if path_is_missing(&root)? {
        return Ok(Vec::new());
    }
    validate_recovery_directory(&root)?;
    let mut count = 0;
    let mut unjournaled = Vec::new();
    for entry in
        fs::read_dir(&root).map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?
    {
        let path =
            entry.map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?.path();
        if !path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(SEQUENCER_DIRECTORY_PREFIX))
        {
            continue;
        }
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            continue;
        }
        if count >= MAX_RECOVERY_SESSIONS {
            return Err(rebase_error(REBASE_EXECUTE_STEP, RECOVERY_LIMIT_DETAIL));
        }
        count += 1;
        let directory = recovery_directory(source)?;
        if !path_is_missing(&directory.join(registration_name(&path)?))?
            || !path_is_missing(&directory.join(completed_registration_name(&path)?))?
        {
            continue;
        }
        unjournaled.push(path);
    }
    unjournaled.sort();
    Ok(unjournaled)
}

pub(super) fn complete_recovery_registration(
    source: &Repository,
    path: &Path,
) -> Result<(), Error> {
    let directory = recovery_directory(source)?;
    validate_recovery_directory(&directory)?;
    fs::rename(
        directory.join(registration_name(path)?),
        directory.join(completed_registration_name(path)?),
    )
    .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    sync_recovery_directory(&directory)
}

pub(super) fn finish_completed_session(
    source: &Repository,
    path: &Path,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    remove_recovery_refs(source, path, environment)?;
    remove_sequencer_directory(path)?;
    let directory = recovery_directory(source)?;
    remove_journal_entry(&directory, &directory.join(completed_registration_name(path)?))
}

pub(super) fn remove_sequencer_directory(path: &Path) -> Result<(), Error> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            #[cfg(unix)]
            unregister_sequencer_identity(path)?;
            return Ok(());
        }
        Err(error) => return Err(rebase_error(REBASE_EXECUTE_STEP, error.to_string())),
        Ok(metadata) if !metadata.is_dir() || metadata.file_type().is_symlink() => {
            return Err(invalid_sequencer_path());
        }
        Ok(_) => {}
    }
    fs::remove_dir_all(path)
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    sync_recovery_directory(path.parent().ok_or_else(invalid_sequencer_path)?)?;
    #[cfg(unix)]
    unregister_sequencer_identity(path)?;
    Ok(())
}

pub(super) fn remove_journal_entry(directory: &Path, entry: &Path) -> Result<(), Error> {
    validate_recovery_directory(directory)?;
    match fs::remove_file(entry) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(rebase_error(REBASE_EXECUTE_STEP, error.to_string())),
    }
    sync_recovery_directory(directory)
}

fn registration_display_path(path: &Path) -> String {
    match path.to_str() {
        Some(path) => path.to_string(),
        None => {
            let mut encoded = String::from("encoded-path:");
            for byte in path.as_os_str().as_encoded_bytes() {
                encoded.push_str(&format!("{byte:02x}"));
            }
            encoded
        }
    }
}

type RecoveryFailure = (RebaseRecoveryUnavailableReason, Error);

pub(super) fn retained_recovery(
    source: &Repository,
    sequencer_path: &str,
) -> Result<RebaseRecovery, RecoveryFailure> {
    let unavailable = |reason: RebaseRecoveryUnavailableReason| move |error: Error| (reason, error);

    let path = validate_sequencer_path(source, sequencer_path)
        .map_err(unavailable(RebaseRecoveryUnavailableReason::RegistrationInvalid))?;
    let repository = open_sequencer_repository(&path, OPEN_SEQUENCER_OPERATION)
        .map_err(unavailable(RebaseRecoveryUnavailableReason::SessionUnreadable))?;
    let initial = read_rebase_session(&repository)
        .map_err(unavailable(RebaseRecoveryUnavailableReason::SessionUnreadable))?;
    let canonical_source = canonical_repository_path(source)
        .map_err(unavailable(RebaseRecoveryUnavailableReason::SessionForeign))?;
    if initial.source_git_dir != canonical_source {
        return Err((RebaseRecoveryUnavailableReason::SessionForeign, invalid_recovery()));
    }
    let execution = paused_execution(&repository, &path, &initial)
        .map_err(unavailable(RebaseRecoveryUnavailableReason::SessionNotPaused))?;
    let pause = execution
        .pause
        .as_ref()
        .ok_or_else(|| (RebaseRecoveryUnavailableReason::SessionNotPaused, invalid_recovery()))?;
    validate_rebase_session(source, &repository, pause, &initial)
        .map_err(unavailable(RebaseRecoveryUnavailableReason::SessionForeign))?;
    Ok(recovery_state(initial, execution))
}

pub fn abort_rebase(repo_path: &str, pause: RebasePause) -> Result<RebaseRecovery, Error> {
    let source = open_repository(repo_path)?;
    let change = OpenChange::begin(REBASE_EXECUTE_STEP)?;
    let registration_lock = lock_session(&source)?;
    let result = abort_registered(&source, pause);
    let recovery = release_session(result, registration_lock)?;
    change.complete();
    Ok(recovery)
}

fn abort_registered(source: &Repository, pause: RebasePause) -> Result<RebaseRecovery, Error> {
    let path = validate_sequencer_path(source, &pause.sequencer_path)?;
    let repository = open_sequencer_repository(&path, REBASE_EXECUTE_STEP)?;
    let initial = read_rebase_session(&repository)?;
    validate_rebase_session(source, &repository, &pause, &initial)?;
    let operation_lock = lock_session(&repository)?;
    let mut session = read_rebase_session(&repository)?;
    validate_rebase_session(source, &repository, &pause, &session)?;
    let registration = recovery_directory(source)?.join(registration_name(&path)?);
    if path_is_missing(&registration)? {
        register_recovery(source, &path)?;
    }
    read_recovery_registration(source, &registration)?;
    if let SessionPhase::Complete { head_oid } = &session.phase {
        restore_original_checkout(source, &session, validated_oid(head_oid)?)?;
    }
    session.aborted = true;
    write_rebase_session(&repository, &session)?;
    let execution = paused_execution(&repository, &path, &session)?;
    release_session(Ok(recovery_state(session, execution)), operation_lock)
}

fn recovery_state(session: RebaseSession, execution: RebaseExecution) -> RebaseRecovery {
    let (phase, can_continue, can_abort, detail) = if session.aborted {
        (RebaseRecoveryPhase::Aborted, false, false, ABORTED_DETAIL)
    } else {
        match session.phase {
            SessionPhase::Replay => {
                (RebaseRecoveryPhase::Replay, true, true, PAUSED_RECOVERY_DETAIL)
            }
            SessionPhase::Applying => {
                (RebaseRecoveryPhase::Applying, false, true, INTERRUPTED_PICK_DETAIL)
            }
            SessionPhase::Committing { .. } => {
                (RebaseRecoveryPhase::Committing, true, true, PAUSED_RECOVERY_DETAIL)
            }
            SessionPhase::Conflict => {
                (RebaseRecoveryPhase::Conflict, true, true, PAUSED_RECOVERY_DETAIL)
            }
            SessionPhase::Edit => (RebaseRecoveryPhase::Edit, true, true, PAUSED_RECOVERY_DETAIL),
            SessionPhase::Complete { .. } => {
                (RebaseRecoveryPhase::Publishing, true, true, PUBLISHING_DETAIL)
            }
        }
    };
    RebaseRecovery {
        plan: session.plan,
        execution,
        phase,
        can_continue,
        can_abort,
        detail: detail.to_string(),
    }
}

pub(super) fn invalid_recovery() -> Error {
    rebase_error(REBASE_EXECUTE_STEP, INVALID_RECOVERY_DETAIL)
}

pub(super) fn recovery_directory(source: &Repository) -> Result<PathBuf, Error> {
    Ok(canonical_repository_path(source)?.join(RECOVERY_DIRECTORY))
}

pub(crate) fn rebase_recovery_metadata_roots(
    source: &Repository,
) -> Result<(PathBuf, PathBuf), Error> {
    Ok((recovery_directory(source)?, sequencer_root(source)?))
}

pub(super) fn validate_recovery_directory(path: &Path) -> Result<(), Error> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(invalid_recovery());
    }
    Ok(())
}

fn journal_entry_name(path: &Path, extension: &str) -> Result<String, Error> {
    let id = Oid::hash_object(git2::ObjectType::Blob, path.as_os_str().as_encoded_bytes())
        .map_err(|error| rebase_git_error(REBASE_EXECUTE_STEP, error))?;
    Ok(format!("{id}.{extension}"))
}

pub(super) fn registration_name(path: &Path) -> Result<String, Error> {
    journal_entry_name(path, REGISTRATION_EXTENSION)
}

fn completed_registration_name(path: &Path) -> Result<String, Error> {
    journal_entry_name(path, COMPLETED_REGISTRATION_EXTENSION)
}

impl RecoveryRecord {
    pub(super) fn path(&self) -> &Path {
        match self {
            Self::Valid { path, .. }
            | Self::Completed { path, .. }
            | Self::Invalid { path, .. } => path,
        }
    }
}

pub(super) fn read_recovery_registration(
    source: &Repository,
    path: &Path,
) -> Result<RecoveryRegistration, Error> {
    read_journal_entry(source, path, REGISTRATION_EXTENSION)
}

fn read_completed_registration(
    source: &Repository,
    path: &Path,
) -> Result<RecoveryRegistration, Error> {
    read_journal_entry(source, path, COMPLETED_REGISTRATION_EXTENSION)
}

fn read_journal_entry(
    source: &Repository,
    path: &Path,
    extension: &str,
) -> Result<RecoveryRegistration, Error> {
    validate_recovery_directory(&recovery_directory(source)?)?;
    let bytes = read_bounded_regular_file(path, MAX_RECOVERY_RECORD_BYTES)?;
    let registration: RecoveryRegistration =
        serde_json::from_slice(&bytes).map_err(|_| invalid_recovery())?;
    if registration.version != RECOVERY_JOURNAL_VERSION
        || registration.sequencer_identity.is_empty()
        || registration.sequencer_token.is_empty()
        || registration.source_git_dir != canonical_repository_path(source)?
        || path.file_name()
            != Some(std::ffi::OsStr::new(&journal_entry_name(
                Path::new(&registration.sequencer_path),
                extension,
            )?))
    {
        return Err(invalid_recovery());
    }
    Ok(registration)
}

pub(super) fn journal_record(source: &Repository, path: PathBuf) -> RecoveryRecord {
    if is_completed_registration(&path) {
        return match read_completed_registration(source, &path) {
            Ok(registration) => RecoveryRecord::Completed { path, registration },
            Err(error) => RecoveryRecord::Invalid { path, error },
        };
    }
    match read_recovery_registration(source, &path) {
        Ok(registration) => RecoveryRecord::Valid { path, registration },
        Err(error) => RecoveryRecord::Invalid { path, error },
    }
}

pub(super) fn register_recovery(source: &Repository, path: &Path) -> Result<(), Error> {
    let existing = recovery_registrations(source)?;
    let registers = |record: &RecoveryRegistration| Path::new(&record.sequencer_path) == path;
    let completed = existing.iter().any(|record| match record {
        RecoveryRecord::Completed { registration, .. } => registers(registration),
        RecoveryRecord::Valid { .. } | RecoveryRecord::Invalid { .. } => false,
    });
    if completed {
        return Err(rebase_error(REBASE_EXECUTE_STEP, COMPLETED_SESSION_DETAIL));
    }
    let registered = existing.iter().any(|record| match record {
        RecoveryRecord::Valid { registration, .. } => registers(registration),
        RecoveryRecord::Completed { .. } | RecoveryRecord::Invalid { .. } => false,
    });
    if registered {
        return Ok(());
    }
    if existing.iter().filter(|record| !is_pending_registration(record.path())).count()
        >= MAX_RECOVERY_SESSIONS
    {
        return Err(rebase_error(REBASE_EXECUTE_STEP, RECOVERY_LIMIT_DETAIL));
    }
    let directory = recovery_directory(source)?;
    match fs::create_dir(&directory) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(rebase_error(REBASE_EXECUTE_STEP, error.to_string())),
    }
    validate_recovery_directory(&directory)?;
    #[cfg(unix)]
    let (sequencer_identity, sequencer_token) = {
        let identities = sequencer_identities()
            .lock()
            .map_err(|_| rebase_error(REBASE_EXECUTE_STEP, SEQUENCER_IDENTITY_REGISTRY_DETAIL))?;
        let (created, token) = identities.get(path).ok_or_else(invalid_recovery)?;
        (sequencer_identity(created)?, token.clone())
    };
    #[cfg(not(unix))]
    let sequencer_identity = path_to_string(path)?;
    #[cfg(not(unix))]
    let sequencer_token = path_to_string(path)?;
    let entry = RecoveryRegistration {
        version: RECOVERY_JOURNAL_VERSION,
        sequencer_path: path_to_string(path)?,
        source_git_dir: canonical_repository_path(source)?,
        sequencer_identity,
        sequencer_token,
    };
    let bytes = serde_json::to_vec(&entry)
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    if bytes.len() as u64 > MAX_RECOVERY_RECORD_BYTES {
        return Err(invalid_recovery());
    }
    let mut pending = tempfile::Builder::new()
        .prefix(JOURNAL_TEMP_PREFIX)
        .tempfile_in(&directory)
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    pending
        .write_all(&bytes)
        .and_then(|()| pending.as_file().sync_all())
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    pending
        .persist_noclobber(directory.join(registration_name(path)?))
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    sync_recovery_directory(&directory)
}

pub(super) fn sync_recovery_directory(directory: &Path) -> Result<(), Error> {
    #[cfg(unix)]
    fs::File::open(directory)
        .and_then(|file| file.sync_all())
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    #[cfg(not(unix))]
    validate_recovery_directory(directory)?;
    Ok(())
}

pub(super) fn read_bounded_regular_file(path: &Path, limit: u64) -> Result<Vec<u8>, Error> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > limit {
        return Err(invalid_recovery());
    }
    let file = fs::File::open(path)
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    if bytes.len() as u64 > limit {
        return Err(invalid_recovery());
    }
    Ok(bytes)
}

impl SessionOperationLock {
    fn release(mut self) -> Result<(), Error> {
        self.file.unlock().map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
        self.released = true;
        Ok(())
    }
}

impl Drop for SessionOperationLock {
    fn drop(&mut self) {
        if self.released {
            return;
        }
        if let Err(error) = self.file.unlock() {
            eprintln!("{}", rebase_error(REBASE_EXECUTE_STEP, error.to_string()));
        }
    }
}

pub(super) fn release_session<T>(
    result: Result<T, Error>,
    lock: SessionOperationLock,
) -> Result<T, Error> {
    match (result, lock.release()) {
        (Err(error), Err(unlock_error)) => {
            eprintln!("{unlock_error}");
            Err(error)
        }
        (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
        (Ok(value), Ok(())) => Ok(value),
    }
}

pub(super) fn lock_session(repository: &Repository) -> Result<SessionOperationLock, Error> {
    let path = repository.path().join(SESSION_OPERATION_LOCK);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if !metadata.is_file() || metadata.file_type().is_symlink() => {
            return Err(invalid_recovery());
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(rebase_error(REBASE_EXECUTE_STEP, error.to_string())),
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|error| rebase_error(REBASE_EXECUTE_STEP, error.to_string()))?;
    file.try_lock().map_err(|error| match error {
        fs::TryLockError::WouldBlock => Error::RebaseInProgress,
        fs::TryLockError::Error(error) => rebase_error(REBASE_EXECUTE_STEP, error.to_string()),
    })?;
    Ok(SessionOperationLock { file, released: false })
}
