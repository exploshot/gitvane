use std::fmt::Display;
use std::path::Path;
use std::sync::Arc;

use lore_base::runtime::{LORE_CONTEXT, runtime};
use lore_revision::interface::{ExecutionContext, LoreGlobalArgs};
use lore_revision::relay::EventDispatcher;
use lore_revision::repository::{RepositoryAccess, RepositoryContext, prepare_open};
use shared_errors::{Error, LoreRefusal};

const IMMUTABLE_STORE_DIRECTORY: &str = "immutable";
const ON: u8 = 1;

pub(crate) fn read<T>(
    root: &Path,
    operation: impl AsyncFnOnce(Arc<RepositoryContext>) -> Result<T, Error>,
) -> Result<T, Error> {
    let globals = LoreGlobalArgs {
        offline: ON,
        local: ON,
        dry_run: ON,
        no_gc: ON,
        no_background_flush: ON,
        ..LoreGlobalArgs::default()
    };
    let execution = Arc::new(ExecutionContext::new_client(globals, EventDispatcher::no_dispatch()));
    runtime().block_on(LORE_CONTEXT.scope(execution, async {
        let prepared =
            prepare_open(root, RepositoryAccess::ReadOnly, None).await.map_err(|error| {
                let missing = error.is_address_not_found()
                    || error.is_payload_not_found()
                    || error.is_no_remote();
                failure(missing, error.is_oversized(), &error)
            })?;
        let stored = prepared
            .immutable_store_directory()
            .is_some_and(|directory| directory.join(IMMUTABLE_STORE_DIRECTORY).is_dir());
        if !stored {
            return Err(Error::Lore {
                refusal: LoreRefusal::NotOnThisComputer,
                detail: "its local store is missing".to_owned(),
            });
        }
        let repository = prepared.finish().await.map_err(|error| {
            let missing = error.is_address_not_found()
                || error.is_payload_not_found()
                || error.is_no_remote();
            failure(missing, error.is_oversized(), &error)
        })?;
        operation(repository).await
    }))
}

pub(crate) fn failure(missing: bool, oversized: bool, error: &impl Display) -> Error {
    let refusal = if missing {
        LoreRefusal::NotOnThisComputer
    } else if oversized {
        LoreRefusal::TooLarge
    } else {
        LoreRefusal::Unreadable
    };
    Error::Lore { refusal, detail: error.to_string() }
}

pub(crate) fn unreadable(error: &impl Display) -> Error {
    failure(false, false, error)
}
