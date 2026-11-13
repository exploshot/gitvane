use std::path::PathBuf;
use std::sync::Arc;

use shared_types::flow::FlowRecord;
use store::SqlStore;
use tokio::runtime::Handle;
use workspace_runtime::flow_library;

use crate::model::FlowListing;
use crate::runtime::{RuntimeFuture, run_on};

#[derive(Clone)]
pub struct FlowBackend {
    handle: Handle,
    store: Arc<SqlStore>,
}

async fn listing(
    store: &SqlStore,
    created: Option<FlowRecord>,
) -> shared_errors::Result<FlowListing> {
    Ok(FlowListing {
        opened: created.map(|record| record.summary.id),
        summaries: flow_library::list(store).await?,
    })
}

impl FlowBackend {
    pub fn new(handle: Handle, store: Arc<SqlStore>) -> Self {
        Self { handle, store }
    }

    pub fn load(&self) -> RuntimeFuture<FlowListing> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move { listing(&store, None).await })
    }

    pub fn create(&self, name: String) -> RuntimeFuture<FlowListing> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move {
            let created = flow_library::create_from_builtin(&store, name).await?;
            listing(&store, Some(created)).await
        })
    }

    pub fn import(&self, path: PathBuf) -> RuntimeFuture<FlowListing> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move {
            let created = flow_library::import_file(&store, path).await?;
            listing(&store, Some(created)).await
        })
    }

    pub fn duplicate(&self, id: String, name: String) -> RuntimeFuture<FlowListing> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move {
            let created = flow_library::duplicate_as_new(&store, id, name).await?;
            listing(&store, Some(created)).await
        })
    }

    pub fn set_archived(&self, id: String, archived: bool) -> RuntimeFuture<FlowListing> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move {
            flow_library::set_archived(&store, id, archived).await?;
            listing(&store, None).await
        })
    }
}
