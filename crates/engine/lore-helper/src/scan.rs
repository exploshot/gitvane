use std::path::Path;
use std::sync::Arc;

use lore::interface::{LoreEventCallback, LoreGlobalArgs};
use lore_base::runtime::LORE_CONTEXT;
use lore_revision::event::LoreErrorDetail;
use lore_revision::interface::ExecutionContext;
use lore_revision::relay::EventDispatcher;
use lore_revision::repository::status::{StatusOptions, status_boxed};
use lore_revision::repository::{
    ImmutableStoreHold, RepositoryAccess, prepare_open, try_hold_immutable_store,
};
use lore_revision::runtime::execution_context;

use crate::calls::BUSY;

const MARKED_CHANGES: StatusOptions = StatusOptions {
    staged: true,
    scan: false,
    check_dirty: false,
    reset: false,
    sync_point: false,
    revision_only: false,
    count: false,
};

pub(crate) async fn scanned(
    root: &Path,
    globals: LoreGlobalArgs,
    callback: LoreEventCallback,
    scan: bool,
) -> i32 {
    let execution = ExecutionContext::new_client(globals, EventDispatcher::new(callback));
    LORE_CONTEXT
        .scope(Arc::new(execution), async move {
            let detail = match opened_for_reading(root, scan).await {
                Ok(()) => LoreErrorDetail::default(),
                Err(detail) => detail,
            };
            execution_context().dispatcher.complete(detail).await
        })
        .await
}

async fn opened_for_reading(root: &Path, scan: bool) -> Result<(), LoreErrorDetail> {
    let prepared = prepare_open(root, RepositoryAccess::ReadOnly, None)
        .await
        .map_err(|error| LoreErrorDetail::from_error(&error))?;
    let hold = match prepared.immutable_store_directory() {
        Some(directory) => try_hold_immutable_store(directory).await,
        None => ImmutableStoreHold::Nothing,
    };
    if matches!(hold, ImmutableStoreHold::Busy) {
        return Err(LoreErrorDetail { error_code: BUSY, ..Default::default() });
    }
    let repository =
        prepared.finish().await.map_err(|error| LoreErrorDetail::from_error(&error))?;
    drop(hold);
    status_boxed(repository, None, StatusOptions { scan, ..MARKED_CHANGES })
        .await
        .map_err(|error| LoreErrorDetail::from_error(&error))
}
