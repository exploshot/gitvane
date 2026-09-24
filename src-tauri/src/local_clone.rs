use std::path::{Path, PathBuf};
use std::sync::Arc;

use shared_errors::{Error, RemoteCloneRefusal};
use shared_types::remote_clone::{
    consent_declined, unknown_clone_job, CloneCancelOutcome, CloneCompletion, CloneDestination,
    CloneJobUpdate, CloneStartOutcome, LocalCloneProgressEvent, RemoteCloneRequest,
    LOCAL_CLONE_PROGRESS_EVENT,
};
use shared_types::remote_protocol::RemoteCloneJobId;
use tauri::{Emitter, State};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use workspace_runtime::clone_operation::{CloneJobRegistry, CloneProgressPublisher};

use crate::error::IpcError;

const LOCAL_CLONE_JOB_ID_PREFIX: &str = "local-clone-";
const LOCAL_CLONE_JOB_ID_RANDOM_BYTES: usize = 16;
const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";
const LOCAL_CLONE_JOB_ID_RANDOM_FAILED: &str = "local clone job id generation failed";
const LOCAL_CLONE_CONSENT_TITLE: &str = "Confirm local clone";
const LOCAL_CLONE_CONSENT_CHANNEL_CLOSED: &str = "local clone consent dialog closed before a reply";

// see NGG-346: a random id, not a sequential counter, so a job id cannot be
// guessed by another session sharing the same trust domain.
fn next_local_clone_job_id() -> shared_errors::Result<RemoteCloneJobId> {
    let mut bytes = [0u8; LOCAL_CLONE_JOB_ID_RANDOM_BYTES];
    getrandom::fill(&mut bytes)
        .map_err(|_| Error::Validation { reason: LOCAL_CLONE_JOB_ID_RANDOM_FAILED.to_owned() })?;
    let mut suffix = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        suffix.push(HEX_DIGITS[(byte >> 4) as usize] as char);
        suffix.push(HEX_DIGITS[(byte & 15) as usize] as char);
    }
    RemoteCloneJobId::try_from(format!("{LOCAL_CLONE_JOB_ID_PREFIX}{suffix}"))
}

// see NGG-346: resolves symlinks and `..` on the parent chain so this agrees
// with what crate::clone_process actually opens; the final segment is not
// resolved because ensure_destination_absent requires it not to exist yet.
fn canonicalize_destination(destination: &CloneDestination) -> shared_errors::Result<PathBuf> {
    let canonical_parent = Path::new(destination.parent())
        .canonicalize()
        .map_err(|_| Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination })?;
    Ok(canonical_parent.join(destination.final_segment()))
}

// see NGG-346: refuse a destination nested under, or an ancestor of, a
// granted checkout; both sides are canonicalized before comparison.
fn destination_overlaps_granted_checkout(
    destination: &CloneDestination,
) -> shared_errors::Result<bool> {
    let entries = crate::ipc::dispatch::repository_scope().list()?;
    let canonical_destination = canonicalize_destination(destination)?;
    Ok(entries.iter().any(|(_, entry)| {
        canonical_destination.starts_with(&entry.canonical)
            || entry.canonical.starts_with(&canonical_destination)
    }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalCloneConsent {
    Granted,
    Declined,
}

struct WindowProgressPublisher {
    publish: LocalCloneProgressPublish,
}

impl CloneProgressPublisher for WindowProgressPublisher {
    fn publish(
        &self,
        job_id: RemoteCloneJobId,
        update: CloneJobUpdate,
    ) -> shared_errors::Result<()> {
        (self.publish)(LocalCloneProgressEvent { job_id, update })
    }
}

#[derive(Default)]
pub struct LocalCloneRegistry {
    jobs: Arc<CloneJobRegistry>,
}

pub type LocalCloneProgressPublish =
    Arc<dyn Fn(LocalCloneProgressEvent) -> shared_errors::Result<()> + Send + Sync>;

impl LocalCloneRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    // see NGG-346 (G1): the consent decision is the chokepoint — a caller
    // cannot reach the spawn below without an explicit Granted decision,
    // and start_local_clone can only produce one via the OS-native dialog.
    pub fn start(
        &self,
        request: RemoteCloneRequest,
        publish: LocalCloneProgressPublish,
        consent: LocalCloneConsent,
    ) -> shared_errors::Result<CloneStartOutcome> {
        self.start_inner(request, publish, consent, None)
    }

    pub fn start_with_store(
        &self,
        request: RemoteCloneRequest,
        publish: LocalCloneProgressPublish,
        consent: LocalCloneConsent,
        sql_store: Arc<store::SqlStore>,
    ) -> shared_errors::Result<CloneStartOutcome> {
        self.start_inner(request, publish, consent, Some(sql_store))
    }

    fn start_inner(
        &self,
        request: RemoteCloneRequest,
        publish: LocalCloneProgressPublish,
        consent: LocalCloneConsent,
        sql_store: Option<Arc<store::SqlStore>>,
    ) -> shared_errors::Result<CloneStartOutcome> {
        if consent != LocalCloneConsent::Granted {
            return Err(consent_declined());
        }
        if destination_overlaps_granted_checkout(request.destination())? {
            return Err(Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination });
        }
        let job_id = next_local_clone_job_id()?;
        let publisher: Arc<dyn CloneProgressPublisher> =
            Arc::new(WindowProgressPublisher { publish });
        self.jobs.start_with_run(job_id, request, publisher, move |process, progress| {
            let completion = process.run_with_parent_guard(progress, |destination, parent| {
                crate::ipc::dispatch::repository_scope()
                    .guard_clone_destination(Path::new(destination.as_str()), parent)
            })?;
            if let (CloneCompletion::Succeeded { destination, .. }, Some(sql_store)) =
                (&completion, sql_store.as_ref())
            {
                grant_cloned_repository(sql_store.as_ref(), destination)?;
            }
            Ok(completion)
        })
    }

    // see NGG-346: the shared registry reports an unknown job as
    // accepted=false; preserve the local command's typed-error contract.
    pub fn cancel(&self, job_id: &RemoteCloneJobId) -> shared_errors::Result<CloneCancelOutcome> {
        let outcome = self.jobs.cancel(job_id)?;
        if outcome.accepted {
            Ok(outcome)
        } else {
            Err(unknown_clone_job())
        }
    }

    pub fn active_job_count(&self) -> usize {
        self.jobs.active_job_count()
    }

    pub fn cancel_all_and_join(&self) {
        self.jobs.cancel_all_and_join();
    }
}

fn grant_cloned_repository(
    sql_store: &store::SqlStore,
    destination: &CloneDestination,
) -> shared_errors::Result<()> {
    let canonical = Path::new(destination.as_str())
        .canonicalize()
        .map_err(|_| Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination })?;
    let canonical_text = canonical
        .to_str()
        .ok_or_else(|| Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination })?;
    let identity = crate::ipc::dispatch::repository_identity_from_directory(&canonical)?;
    store::record_authorized_repository(
        sql_store,
        store::DurableGrantee::Gui,
        identity.as_str(),
        canonical_text,
    )?;
    crate::ipc::dispatch::grant_repository_identity(
        identity,
        &canonical,
        crate::ipc::dispatch::GrantSource::UserDialog,
    )
}

fn window_publisher(window: tauri::Window) -> LocalCloneProgressPublish {
    Arc::new(move |event| window.emit(LOCAL_CLONE_PROGRESS_EVENT, event).map_err(emit_refusal))
}

fn emit_refusal(error: tauri::Error) -> Error {
    Error::Ipc { detail: format!("local clone progress emit failed: {error}") }
}

// see NGG-346 (G1): routes through the same OS-native dialog chokepoint
// ipc::open_repository uses for local filesystem trust; an OS-drawn dialog
// cannot be forged by a compromised webview, unlike a value in the IPC
// payload.
async fn confirm_local_clone_destination(
    window: &tauri::Window,
    destination: &CloneDestination,
) -> shared_errors::Result<LocalCloneConsent> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    window
        .dialog()
        .message(format!("Clone into {}?", destination.as_str()))
        .title(LOCAL_CLONE_CONSENT_TITLE)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::YesNo)
        .show(move |confirmed| {
            let _ = sender.send(confirmed);
        });
    let confirmed = receiver
        .await
        .map_err(|_| Error::Validation { reason: LOCAL_CLONE_CONSENT_CHANNEL_CLOSED.to_owned() })?;
    Ok(if confirmed { LocalCloneConsent::Granted } else { LocalCloneConsent::Declined })
}

#[tauri::command]
#[specta::specta]
pub async fn start_local_clone(
    window: tauri::Window,
    request: RemoteCloneRequest,
    registry: State<'_, Arc<LocalCloneRegistry>>,
    sql_store: State<'_, Arc<store::SqlStore>>,
) -> Result<CloneStartOutcome, IpcError> {
    let consent = confirm_local_clone_destination(&window, request.destination())
        .await
        .map_err(IpcError::from)?;
    let publish = window_publisher(window);
    registry
        .inner()
        .start_with_store(request, publish, consent, Arc::clone(sql_store.inner()))
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_local_clone(
    job_id: String,
    registry: State<'_, Arc<LocalCloneRegistry>>,
) -> Result<CloneCancelOutcome, IpcError> {
    let job_id = RemoteCloneJobId::try_from(job_id).map_err(IpcError::from)?;
    registry.inner().cancel(&job_id).map_err(IpcError::from)
}
