use std::sync::Arc;

use shared_errors::Error;
use shared_types::remote_clone::{
    CloneCancelOutcome, CloneDestination, CloneJobUpdate, CloneStartOutcome,
    LOCAL_CLONE_PROGRESS_EVENT, LocalCloneProgressEvent, RemoteCloneRequest,
};
use shared_types::remote_protocol::RemoteCloneJobId;
use tauri::{Emitter, State};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use workspace_runtime::clone_operation::CloneProgressPublisher;
pub use workspace_runtime::local_clone::LocalCloneConsent;

use crate::error::IpcError;

const LOCAL_CLONE_CONSENT_TITLE: &str = "Confirm local clone";
const LOCAL_CLONE_CONSENT_CHANNEL_CLOSED: &str = "local clone consent dialog closed before a reply";
const LOCAL_CLONE_CONSENT_REPLY_AFTER_CANCELLATION: &str =
    "local clone consent reply arrived after command cancellation";

pub type LocalCloneProgressPublish =
    Arc<dyn Fn(LocalCloneProgressEvent) -> shared_errors::Result<()> + Send + Sync>;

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

pub struct LocalCloneRegistry {
    inner: workspace_runtime::local_clone::LocalCloneRegistry,
}

impl Default for LocalCloneRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalCloneRegistry {
    pub fn new() -> Self {
        Self {
            inner: workspace_runtime::local_clone::LocalCloneRegistry::new(
                crate::ipc::dispatch::repository_scope_handle(),
            ),
        }
    }

    pub fn start(
        &self,
        request: RemoteCloneRequest,
        publish: LocalCloneProgressPublish,
        consent: LocalCloneConsent,
    ) -> shared_errors::Result<CloneStartOutcome> {
        self.inner.start(request, Arc::new(WindowProgressPublisher { publish }), consent)
    }

    pub fn start_with_store(
        &self,
        request: RemoteCloneRequest,
        publish: LocalCloneProgressPublish,
        consent: LocalCloneConsent,
        sql_store: Arc<store::SqlStore>,
    ) -> shared_errors::Result<CloneStartOutcome> {
        self.inner.start_with_store(
            request,
            Arc::new(WindowProgressPublisher { publish }),
            consent,
            sql_store,
            store::DurableGrantee::Gui,
        )
    }

    pub fn cancel(&self, job_id: &RemoteCloneJobId) -> shared_errors::Result<CloneCancelOutcome> {
        self.inner.cancel(job_id)
    }

    pub fn active_job_count(&self) -> shared_errors::Result<usize> {
        self.inner.active_job_count()
    }

    pub fn cancel_all_and_join(&self) -> shared_errors::Result<()> {
        self.inner.cancel_all_and_join()
    }
}

fn window_publisher(window: tauri::Window) -> LocalCloneProgressPublish {
    Arc::new(move |event| window.emit(LOCAL_CLONE_PROGRESS_EVENT, event).map_err(emit_refusal))
}

fn emit_refusal(error: tauri::Error) -> Error {
    Error::Ipc { detail: format!("local clone progress emit failed: {error}") }
}

// see NGG-346 (G1): OS-native dialog shared with ipc::open_repository.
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
            if sender.send(confirmed).is_err() {
                eprintln!("{LOCAL_CLONE_CONSENT_REPLY_AFTER_CANCELLATION}");
            }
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
    let registry = Arc::clone(registry.inner());
    let sql_store = Arc::clone(sql_store.inner());
    crate::ipc::blocking_ipc(move || {
        registry.start_with_store(request, publish, consent, sql_store)
    })
    .await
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
