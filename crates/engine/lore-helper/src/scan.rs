use std::path::{Path, PathBuf};
use std::sync::Arc;

use lore::interface::{LoreEventCallback, LoreGlobalArgs};
use lore_base::error::LoreErrorCode;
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

const REFUSED_TOKEN: i32 = LoreErrorCode::NotAuthenticated as i32;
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
    looked(root, globals, callback, StatusOptions { scan, ..MARKED_CHANGES }).await
}

pub(crate) async fn located(mut globals: LoreGlobalArgs, callback: LoreEventCallback) -> i32 {
    let root = PathBuf::from(globals.repository_path());
    if let Err(error) = globals.validate() {
        eprintln!("{error}");
        return REFUSED_TOKEN;
    }
    let options = StatusOptions { staged: false, revision_only: true, ..MARKED_CHANGES };
    looked(&root, globals, callback, options).await
}

async fn looked(
    root: &Path,
    globals: LoreGlobalArgs,
    callback: LoreEventCallback,
    options: StatusOptions,
) -> i32 {
    let execution = ExecutionContext::new_client(globals, EventDispatcher::new(callback));
    LORE_CONTEXT
        .scope(Arc::new(execution), async move {
            let detail = match opened_for_reading(root, options).await {
                Ok(()) => LoreErrorDetail::default(),
                Err(detail) => detail,
            };
            execution_context().dispatcher.complete(detail).await
        })
        .await
}

async fn opened_for_reading(root: &Path, options: StatusOptions) -> Result<(), LoreErrorDetail> {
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
    status_boxed(repository, None, options)
        .await
        .map_err(|error| LoreErrorDetail::from_error(&error))
}
