use std::sync::Arc;

use providers::credential_store;
use shared_errors::Result;
use workspace_runtime::preview_setup::PreviewValueStore;

const PREVIEW_VALUES_SERVICE: &str = "gitvane-preview-values";

struct KeychainPreviewValues;

impl PreviewValueStore for KeychainPreviewValues {
    fn read(&self, repository_identity: &str) -> Result<Option<Vec<u8>>> {
        credential_store::read(PREVIEW_VALUES_SERVICE, repository_identity)
    }

    fn write(&self, repository_identity: &str, values: &[u8]) -> Result<()> {
        credential_store::write(PREVIEW_VALUES_SERVICE, repository_identity, values)
    }

    fn remove(&self, repository_identity: &str) -> Result<()> {
        credential_store::delete(PREVIEW_VALUES_SERVICE, repository_identity)
    }
}

pub fn preview_values() -> Arc<dyn PreviewValueStore> {
    Arc::new(KeychainPreviewValues)
}
