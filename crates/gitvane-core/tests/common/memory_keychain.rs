use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use providers::credential_store::Keychain;

#[derive(Default)]
pub struct MemoryKeychain {
    pub records: Mutex<HashMap<(String, String), Vec<u8>>>,
    pub reads: AtomicUsize,
}

impl Keychain for MemoryKeychain {
    fn read(
        &self,
        service: &str,
        account: &str,
    ) -> std::result::Result<Option<Vec<u8>>, keyring::Error> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        Ok(self.records.lock().unwrap().get(&(service.to_owned(), account.to_owned())).cloned())
    }

    fn write(
        &self,
        service: &str,
        account: &str,
        bytes: &[u8],
    ) -> std::result::Result<(), keyring::Error> {
        self.records
            .lock()
            .unwrap()
            .insert((service.to_owned(), account.to_owned()), bytes.to_vec());
        Ok(())
    }

    fn delete(&self, service: &str, account: &str) -> std::result::Result<(), keyring::Error> {
        self.records.lock().unwrap().remove(&(service.to_owned(), account.to_owned()));
        Ok(())
    }
}
