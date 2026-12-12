use shared_errors::Result;
use std::sync::{Arc, Mutex};
use team_docs::KeyVault;

#[derive(Default)]
struct MemoryKeyVault(Mutex<Option<Vec<u8>>>);

impl KeyVault for MemoryKeyVault {
    fn read(&self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn write(&self, secret: &[u8]) -> Result<()> {
        *self.0.lock().unwrap() = Some(secret.to_vec());
        Ok(())
    }
}

pub fn memory_vault() -> Arc<dyn KeyVault + Send + Sync> {
    Arc::new(MemoryKeyVault::default())
}
