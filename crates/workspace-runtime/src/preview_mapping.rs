use std::collections::BTreeSet;
use std::path::Path;

use shared_errors::{Error, Result};
use shared_types::RepositoryIdentity;
use shared_types::preview::{
    MAX_PREVIEW_ADAPTER_INSTANCES, MAX_PREVIEW_PATH_BYTES, PreviewAdapterSnapshot,
    PreviewAdapterStatus, PreviewFileMapping, PreviewFileMappingStatus, PreviewIdentity,
    PreviewMappingOutcome, PreviewMappingSession, PreviewMappingSessionResult,
    PreviewMappingUnavailable, PreviewPhase, validate_preview_path,
};
use store::{SqlStore, StoredPreviewMapping};

const MAX_CHANGED_PATHS: usize = 4096;
const INVALID_MAPPING_PATHS: &str = "invalid preview changed paths";
const REACT_ADAPTER: &str = "react";
const VUE_ADAPTER: &str = "vue";
const SVELTE_ADAPTER: &str = "svelte";
const REACT_EXTENSIONS: [&str; 4] = [".tsx", ".jsx", ".ts", ".js"];
const VUE_EXTENSION: &str = ".vue";
const SVELTE_EXTENSION: &str = ".svelte";

pub fn publish(
    store: &SqlStore,
    identity: PreviewIdentity,
    generation: u64,
    source_prefix: String,
    adapter: PreviewAdapterSnapshot,
    changed_paths: Option<Vec<String>>,
) -> Result<bool> {
    if (!source_prefix.is_empty()
        && source_prefix.strip_suffix('/').is_none_or(|root| validate_preview_path(root).is_err()))
        || adapter.instances.len() > MAX_PREVIEW_ADAPTER_INSTANCES
        || changed_paths.as_ref().is_some_and(|paths| {
            paths.len() > MAX_CHANGED_PATHS || paths.iter().any(|path| !valid_repository_path(path))
        })
    {
        return Err(Error::Validation { reason: INVALID_MAPPING_PATHS.to_owned() });
    }
    store.write_preview_mapping(identity, generation, source_prefix, adapter, changed_paths)
}

pub(crate) fn valid_repository_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PREVIEW_PATH_BYTES
        && !path.chars().any(char::is_control)
        && !Path::new(path).is_absolute()
        && path
            .split('/')
            .all(|component| !component.is_empty() && component != "." && component != "..")
}

pub fn invalidate(store: &SqlStore, identity: PreviewIdentity, generation: u64) -> Result<()> {
    store.clear_preview_mapping(identity, generation)
}

pub fn read_session_adapter(
    store: &SqlStore,
    identity: &PreviewIdentity,
    generation: u64,
) -> Result<Option<PreviewAdapterSnapshot>> {
    let sessions = store.read_preview_mapping(identity.repository_identity.clone())?;
    Ok(sessions
        .into_iter()
        .find(|session| {
            session.identity == *identity
                && session.generation == generation
                && matches!(session.phase, PreviewPhase::Running | PreviewPhase::Ready)
        })
        .and_then(|session| session.adapter))
}

pub fn read_repository(store: &SqlStore, repository_path: &Path) -> PreviewMappingOutcome {
    let common = match repository_path
        .to_str()
        .and_then(|path| git_engine::repository_identity(path).ok())
    {
        Some(common) => common,
        None => return PreviewMappingOutcome::Unavailable(PreviewMappingUnavailable::Repository),
    };
    let identity = match RepositoryIdentity::from_directory(&common) {
        Ok(identity) => identity,
        Err(_) => return PreviewMappingOutcome::Unavailable(PreviewMappingUnavailable::Repository),
    };
    read_identity(store, identity.as_str())
}

pub fn read_identity(store: &SqlStore, repository_identity: &str) -> PreviewMappingOutcome {
    let sessions = match store.read_preview_mapping(repository_identity.to_owned()) {
        Ok(sessions) => sessions,
        Err(_) => return PreviewMappingOutcome::Unavailable(PreviewMappingUnavailable::Storage),
    };
    let stopped = !sessions.is_empty()
        && sessions.iter().all(|session| session.phase == PreviewPhase::Stopped);
    let active: Vec<_> = sessions
        .into_iter()
        .filter(|session| matches!(session.phase, PreviewPhase::Running | PreviewPhase::Ready))
        .collect();
    if active.is_empty() {
        return PreviewMappingOutcome::Unavailable(if stopped {
            PreviewMappingUnavailable::StoppedPreview
        } else {
            PreviewMappingUnavailable::Session
        });
    }
    let sessions: Vec<_> = active.into_iter().map(mapping_session).collect();
    if sessions
        .iter()
        .any(|session| matches!(&session.result, PreviewMappingSessionResult::Available { .. }))
    {
        return PreviewMappingOutcome::Available(sessions);
    }
    let reason = if sessions.iter().any(|session| {
        session.result
            == PreviewMappingSessionResult::Unavailable(PreviewMappingUnavailable::Worktree)
    }) {
        PreviewMappingUnavailable::Worktree
    } else {
        PreviewMappingUnavailable::Session
    };
    PreviewMappingOutcome::Unavailable(reason)
}

fn mapping_session(session: StoredPreviewMapping) -> PreviewMappingSession {
    let worktree_available = worktree_matches(&session);
    let identity = session.identity;
    let generation = session.generation;
    let result = if !worktree_available {
        PreviewMappingSessionResult::Unavailable(PreviewMappingUnavailable::Worktree)
    } else if let (Some(adapter), Some(paths), Some(prefix)) =
        (session.adapter, session.changed_paths, session.source_prefix)
    {
        let files = BTreeSet::from_iter(paths)
            .into_iter()
            .map(|path| {
                let count = adapter
                    .instances
                    .iter()
                    .filter(|instance| {
                        if prefix.is_empty() {
                            instance.source.path == path
                        } else {
                            path.strip_prefix(prefix.as_str())
                                == Some(instance.source.path.as_str())
                        }
                    })
                    .count();
                let status = match adapter.status {
                    PreviewAdapterStatus::Available if count > 0 => {
                        PreviewFileMappingStatus::Mapped
                    }
                    PreviewAdapterStatus::Available
                        if supported(adapter.adapter_name.as_deref(), &path) =>
                    {
                        PreviewFileMappingStatus::Unmapped
                    }
                    PreviewAdapterStatus::Available | PreviewAdapterStatus::Unsupported => {
                        PreviewFileMappingStatus::Unsupported
                    }
                    PreviewAdapterStatus::Absent
                    | PreviewAdapterStatus::Error
                    | PreviewAdapterStatus::Unavailable => PreviewFileMappingStatus::Unavailable,
                };
                let Ok(rendered_instances) = u32::try_from(count) else {
                    return None;
                };
                Some(PreviewFileMapping { path, status, rendered_instances })
            })
            .collect::<Option<Vec<_>>>();
        match files {
            Some(files) => {
                PreviewMappingSessionResult::Available { adapter_status: adapter.status, files }
            }
            None => PreviewMappingSessionResult::Unavailable(PreviewMappingUnavailable::Session),
        }
    } else {
        PreviewMappingSessionResult::Unavailable(PreviewMappingUnavailable::Session)
    };
    PreviewMappingSession { identity, generation, result }
}

fn supported(adapter_name: Option<&str>, path: &str) -> bool {
    match adapter_name {
        Some(REACT_ADAPTER) => REACT_EXTENSIONS.iter().any(|extension| path.ends_with(extension)),
        Some(VUE_ADAPTER) => path.ends_with(VUE_EXTENSION),
        Some(SVELTE_ADAPTER) => path.ends_with(SVELTE_EXTENSION),
        _ => false,
    }
}

fn worktree_matches(session: &StoredPreviewMapping) -> bool {
    let Some(path) = session.worktree_path.as_deref() else {
        return false;
    };
    let Ok(common) = git_engine::repository_identity(path) else {
        return false;
    };
    let Ok(identity) = RepositoryIdentity::from_directory(&common) else {
        return false;
    };
    identity.as_str() == session.identity.repository_identity
}
