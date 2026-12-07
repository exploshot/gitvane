use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use git_engine::RepositoryWatchSnapshotReader;
use providers_remote::{Cancellation, InvalidationDiscontinuitySource, PendingInvalidation};
use shared_errors::{Error, Result};
use shared_types::remote_events::{
    InvalidationKind, InvalidationMethod, MAX_CHANGED_REFS, MAX_REF_BYTES, MAX_REF_PAYLOAD_BYTES,
    RepositoryInvalidation,
};
use shared_types::remote_protocol::{JsonRpcVersion, REMOTE_PROTOCOL_VERSION, RequestId};
use tokio::sync::oneshot;
use workspace_runtime::jobs::{GitOperationKind, GitScheduler};
use workspace_runtime::remote_watch::{
    RemoteInvalidation, RemoteWatchBinding, RemoteWatchOwner, RemoteWatchQueue,
};
use workspace_runtime::repository_scope::RepositoryScope;
use workspace_runtime::repository_watch::{RepositoryWatchService, WatchProfile};

use crate::BoundRepository;

type Routes = Arc<Mutex<BTreeMap<u32, Arc<RemoteWatchQueue>>>>;
const REMOTE_WATCH_FAILED: &str = "remote watcher failed";
const BEFORE_FIRST_INVALIDATION_SEQUENCE: u64 = 0;

#[derive(Clone)]
pub struct DaemonWatchHub {
    scope: Arc<RepositoryScope>,
    scheduler: GitScheduler,
    routes: Routes,
    native: Arc<RepositoryWatchService>,
}

pub struct WatchLease {
    stop: CancelOnDrop,
    worker: tokio::task::JoinHandle<Result<()>>,
}
impl WatchLease {
    pub async fn wait_until_revoked(mut self, repository: &BoundRepository) -> Result<()> {
        tokio::select! {
            result = &mut self.worker => {
                self.stop.release();
                result.map_err(|_| invalid("remote watcher worker failed"))?
            },
            _ = repository.revoked() => {
                self.stop.request();
                (&mut self.worker).await.map_err(|_| invalid("remote watcher worker failed"))?
            },
        }
    }
    pub async fn stop(mut self) -> Result<()> {
        self.stop.request();
        (&mut self.worker).await.map_err(|_| invalid("remote watcher worker failed"))?
    }
}
struct CancelOnDrop(Option<Cancellation>);
impl CancelOnDrop {
    fn request(&self) {
        if let Some(stop) = &self.0 {
            stop.request();
        }
    }
    fn release(&mut self) {
        self.0 = None;
    }
}
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(stop) = self.0.take() {
            stop.request();
        }
    }
}

impl DaemonWatchHub {
    pub fn new(scope: Arc<RepositoryScope>, scheduler: GitScheduler) -> Self {
        let routes: Routes = Arc::new(Mutex::new(BTreeMap::new()));
        let callbacks = Arc::clone(&routes);
        let native = RepositoryWatchService::with_profile(WatchProfile::Remote, move |event| {
            let queue = callbacks
                .lock()
                .map_err(|_| invalid("remote watch route state unavailable"))?
                .get(&event.generation)
                .cloned()
                .ok_or_else(|| invalid("remote watch owner closed"))?;
            if event.error.is_some() {
                return queue.require_resync(queue.binding());
            }
            queue.publish_changes(queue.binding(), event.ref_changes)
        });
        Self { scope, scheduler, routes, native: Arc::new(native) }
    }

    pub async fn start(
        &self,
        repository: BoundRepository,
        owner: RemoteWatchOwner,
    ) -> Result<Option<WatchLease>> {
        if repository.checkpoint().is_err() {
            return Ok(None);
        }
        let stop = Cancellation::default();
        let starting = CancelOnDrop(Some(stop.clone()));
        let worker_stop = stop.clone();
        let hub = self.clone();
        let authority = repository.clone();
        let (ready, started) = oneshot::channel();
        let worker =
            tokio::spawn(async move { hub.run(repository, owner, worker_stop, ready).await });
        let readiness = started
            .await
            .map_err(|_| invalid("remote watcher initialization ended"))
            .and_then(|ready| ready);
        if let Err(error) = readiness {
            stop.request();
            worker.await.map_err(|_| invalid("remote watcher cleanup failed"))??;
            if authority.checkpoint().is_err() {
                return Ok(None);
            }
            return Err(error);
        }
        Ok(Some(WatchLease { stop: starting, worker }))
    }

    async fn run(
        &self,
        repository: BoundRepository,
        owner: RemoteWatchOwner,
        stop: Cancellation,
        ready: oneshot::Sender<Result<()>>,
    ) -> Result<()> {
        let cancelled = Arc::new(AtomicBool::new(false));
        let sink = match repository.invalidations() {
            Ok(sink) => sink,
            Err(error) => {
                if repository.checkpoint().is_err() {
                    return Ok(());
                }
                return Err(error);
            }
        };
        let scope = Arc::clone(&self.scope);
        let admission = repository.admission();
        let queue =
            tokio::task::spawn_blocking(move || RemoteWatchQueue::new(scope, admission, owner))
                .await
                .map_err(|_| invalid("remote watcher admission worker failed"))??;
        let queue = Arc::new(queue);
        let epoch = queue.binding().epoch;
        let generation = u32::try_from(epoch)
            .map_err(|_| invalid("native remote watcher generations exhausted"))?;
        let owner_id = format!("remote-watch-{epoch}");
        self.register_route(generation, &queue)?;
        let mut ready = Some(ready);
        let result = async {
            self.bootstrap_native_watch(&repository, &owner_id, generation, Arc::clone(&cancelled))
                .await?;
            if stop.requested() {
                return Ok(());
            }
            check_active(&repository, &cancelled)?;
            let (snapshot_reader, initial) =
                self.open_snapshot(&repository, Arc::clone(&cancelled)).await?;
            let mut previous = Arc::new(initial);
            if let Some(ready) = ready.take() {
                ready.send(Ok(())).map_err(|_| invalid("remote watcher caller closed"))?;
            }
            let initial_queue = Arc::clone(&queue);
            tokio::task::spawn_blocking(move || initial_queue.publish(initial_queue.binding()))
                .await
                .map_err(|_| invalid("initial invalidation worker failed"))??;
            let mut previous_sequence = BEFORE_FIRST_INVALIDATION_SEQUENCE;
            loop {
                let event = tokio::select! {
                    _ = stop.cancelled() => return Ok(()),
                    _ = repository.revoked() => return Ok(()),
                    event = queue.next_coalesced_after(queue.binding(), previous_sequence) => event?,
                };
                check_active(&repository, &cancelled)?;
                let ref_changes = match &event {
                    RemoteInvalidation::Changed { ref_changes, .. } => ref_changes.clone(),
                    RemoteInvalidation::ResyncRequired { .. } => None,
                };
                let current = self
                    .snapshot_after_changes(
                        &repository,
                        Arc::clone(&cancelled),
                        Arc::clone(&snapshot_reader),
                        Arc::clone(&previous),
                        ref_changes,
                    )
                    .await?;
                let (event, kind) =
                    build_invalidation(&previous, &current, event, queue.binding(), epoch)?;
                let sequence = event.sequence.value();
                let scope = Arc::clone(&self.scope);
                let admission = repository.admission();
                let authority = repository.clone();
                let final_stop = stop.clone();
                let validate = async move {
                    tokio::task::spawn_blocking(move || {
                        scope.validate_repository_admission(&admission)
                    })
                    .await
                    .map_err(|_| invalid("remote event admission worker failed"))?
                };
                let event_cancelled = Arc::new(AtomicBool::new(false));
                let enqueue_cancelled = Arc::clone(&event_cancelled);
                let enqueued = PendingInvalidation::new(event, validate, move || {
                    if final_stop.requested() {
                        enqueue_cancelled.store(true, Ordering::Release);
                        return Err(invalid("remote watcher was replaced or closed"));
                    }
                    check_active(&authority, &enqueue_cancelled)
                })
                .and_then(|pending| sink.publish(pending));
                if enqueued.is_err()
                    && (event_cancelled.load(Ordering::Acquire) || sink.closure_requested()?)
                {
                    cancelled.store(true, Ordering::Release);
                }
                enqueued?;
                previous_sequence = sequence;
                previous = Arc::new(current);
                if kind == InvalidationKind::ResyncRequired {
                    return Ok(());
                }
            }
        }
        .await;
        if let Some(ready) = ready.take() {
            let _closed = ready.send(Err(invalid("remote watcher could not start")));
        }
        let queue_closed = queue.close(queue.binding());
        let route_removed = self
            .routes
            .lock()
            .map(|mut routes| {
                routes.remove(&generation);
            })
            .map_err(|_| invalid("remote watch route state unavailable"));
        let native = Arc::clone(&self.native);
        let cleanup = tokio::task::spawn_blocking(move || native.release_window(&owner_id))
            .await
            .map_err(|_| invalid("remote watcher cleanup failed"))
            .and_then(|result| result);
        let inactive = repository.checkpoint().is_err();
        let watch_failed = result.is_err() && !inactive;
        let cleanup_failed = cleanup.is_err() || queue_closed.is_err() || route_removed.is_err();
        if cleanup_failed {
            eprintln!(
                "remote invalidation discontinuity source={} grant={}",
                InvalidationDiscontinuitySource::WatchCleanupFailure,
                queue.binding().owner.grant.as_str()
            );
        }
        if let (true, Err(error)) = (watch_failed, &result) {
            eprintln!("{REMOTE_WATCH_FAILED}: {error}");
        }
        if watch_failed || cleanup_failed {
            sink.close()?;
        }
        cleanup?;
        route_removed?;
        queue_closed?;
        if cancelled.load(Ordering::Acquire) || inactive {
            return Ok(());
        }
        result
    }

    fn register_route(&self, generation: u32, queue: &Arc<RemoteWatchQueue>) -> Result<()> {
        let mut routes =
            self.routes.lock().map_err(|_| invalid("remote watch route state unavailable"))?;
        if routes.values().any(|active| active.binding().owner == queue.binding().owner) {
            return Err(invalid("remote repository already has an active watcher"));
        }
        if routes.len() >= workspace_runtime::repository_watch::MAX_SUBSCRIPTIONS {
            return Err(invalid("remote watcher capacity exhausted"));
        }
        routes.insert(generation, Arc::clone(queue));
        Ok(())
    }

    async fn bootstrap_native_watch(
        &self,
        repository: &BoundRepository,
        owner_id: &str,
        generation: u32,
        cancelled: Arc<AtomicBool>,
    ) -> Result<()> {
        let native = Arc::clone(&self.native);
        let scope = Arc::clone(&self.scope);
        let authority = repository.clone();
        let admission = repository.admission();
        let native_owner = owner_id.to_owned();
        tokio::task::spawn_blocking(move || {
            check_active(&authority, &cancelled)?;
            scope.validate_repository_admission(&admission)?;
            native.reset_owner(&native_owner, &native_owner)?;
            let request = native
                .begin_subscription(&native_owner, &native_owner)?
                .ok_or_else(|| invalid("remote watcher owner closed"))?;
            let path = admission
                .local()
                .to_str()
                .ok_or_else(|| invalid("repository path is not UTF-8"))?;
            native.subscribe(&native_owner, request, path, generation)
        })
        .await
        .map_err(|_| invalid("native remote watcher initialization failed"))??;
        Ok(())
    }

    async fn open_snapshot(
        &self,
        repository: &BoundRepository,
        cancelled: Arc<AtomicBool>,
    ) -> Result<(Arc<Mutex<RepositoryWatchSnapshotReader>>, git_engine::RepositoryWatchSnapshot)>
    {
        let scope = Arc::clone(&self.scope);
        let admission = repository.admission();
        let authority = repository.clone();
        let opening_cancelled = Arc::clone(&cancelled);
        let reader = tokio::task::spawn_blocking(move || {
            check_active(&authority, &opening_cancelled)?;
            scope.validate_repository_admission(&admission)?;
            let path = admission
                .local()
                .to_str()
                .ok_or_else(|| invalid("repository path is not UTF-8"))?;
            RepositoryWatchSnapshotReader::open(path).map(|reader| Arc::new(Mutex::new(reader)))
        })
        .await
        .map_err(|_| invalid("remote snapshot reader initialization failed"))??;
        let scope = Arc::clone(&self.scope);
        let admission = repository.admission();
        let authority = repository.clone();
        let snapshot_reader = Arc::clone(&reader);
        let snapshot = self
            .scheduler
            .run(
                GitOperationKind::BackgroundRead,
                Some(admission.common().to_path_buf()),
                Some(workspace_runtime::jobs::named_job_for_scope(
                    "remote-watch-snapshot",
                    admission.common(),
                )?),
                move |job| {
                    job.checkpoint()?;
                    check_active(&authority, &cancelled)?;
                    scope.validate_repository_admission(&admission)?;
                    snapshot_reader
                        .lock()
                        .map_err(|_| invalid("remote snapshot reader unavailable"))?
                        .snapshot()
                },
            )
            .await?;
        Ok((reader, snapshot))
    }

    async fn snapshot_after_changes(
        &self,
        repository: &BoundRepository,
        cancelled: Arc<AtomicBool>,
        reader: Arc<Mutex<RepositoryWatchSnapshotReader>>,
        previous: Arc<git_engine::RepositoryWatchSnapshot>,
        ref_changes: Option<Vec<String>>,
    ) -> Result<git_engine::RepositoryWatchSnapshot> {
        let scope = Arc::clone(&self.scope);
        let admission = repository.admission();
        let authority = repository.clone();
        self.scheduler
            .run(
                GitOperationKind::BackgroundRead,
                Some(admission.common().to_path_buf()),
                Some(workspace_runtime::jobs::named_job_for_scope(
                    "remote-watch-update",
                    admission.common(),
                )?),
                move |job| {
                    job.checkpoint()?;
                    check_active(&authority, &cancelled)?;
                    scope.validate_repository_admission(&admission)?;
                    reader
                        .lock()
                        .map_err(|_| invalid("remote snapshot reader unavailable"))?
                        .snapshot_after_changes(&previous, ref_changes.as_deref())
                },
            )
            .await
    }
}
pub(crate) fn build_invalidation(
    previous: &git_engine::RepositoryWatchSnapshot,
    current: &git_engine::RepositoryWatchSnapshot,
    event: RemoteInvalidation,
    binding: &RemoteWatchBinding,
    epoch: u64,
) -> Result<(RepositoryInvalidation, InvalidationKind)> {
    let (sequence, mut kind) = match event {
        RemoteInvalidation::Changed { sequence, .. } => (sequence, InvalidationKind::Changed),
        RemoteInvalidation::ResyncRequired { sequence } => {
            (sequence, InvalidationKind::ResyncRequired)
        }
    };
    let changed: BTreeSet<_> = previous
        .refs
        .keys()
        .chain(current.refs.keys())
        .filter(|name| previous.refs.get(*name) != current.refs.get(*name))
        .cloned()
        .collect();
    let changed_bytes: usize = changed.iter().map(String::len).sum();
    let updated_refs = if previous.truncated
        || current.truncated
        || changed.len() > MAX_CHANGED_REFS
        || changed_bytes > MAX_REF_PAYLOAD_BYTES
        || changed.iter().any(|name| {
            name.is_empty()
                || name.len() > MAX_REF_BYTES
                || !name.starts_with("refs/")
                || name.chars().any(char::is_control)
        }) {
        kind = InvalidationKind::ResyncRequired;
        Vec::new()
    } else {
        changed.into_iter().collect()
    };

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| invalid("system time precedes protocol epoch"))?
        .as_millis();
    let timestamp =
        u64::try_from(timestamp).map_err(|_| invalid("remote event timestamp overflow"))?;
    let event = RepositoryInvalidation {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        method: InvalidationMethod::RepositoryInvalidated,
        session_id: binding.owner.session.clone(),
        incarnation: binding.owner.incarnation.clone(),
        grant_id: binding.owner.grant.clone(),
        epoch: RequestId::new(epoch)?,
        sequence: RequestId::new(sequence)?,
        generation: RequestId::new(sequence)?,
        kind: kind.clone(),
        head_oid: current.head_oid.clone(),
        updated_refs,
        dirty_worktrees: vec![binding.owner.grant.clone()],
        timestamp: RequestId::new(timestamp)?,
    };
    Ok((event, kind))
}

fn check_active(repository: &BoundRepository, cancelled: &AtomicBool) -> Result<()> {
    repository.checkpoint().inspect_err(|_| {
        cancelled.store(true, Ordering::Release);
    })
}
fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}
