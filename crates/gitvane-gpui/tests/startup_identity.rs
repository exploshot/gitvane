use std::sync::Mutex;

use gitvane_gpui::startup_identity::startup_identity_failure;
use shared_errors::Result;
use team_docs::KeyVault;
use workspace_runtime::team_identity::existing_device_identity;

#[derive(Default)]
struct EmptyVault(Mutex<Option<Vec<u8>>>);

impl KeyVault for EmptyVault {
    fn read(&self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.lock().expect("vault lock").clone())
    }

    fn write(&self, secret: &[u8]) -> Result<()> {
        *self.0.lock().expect("vault lock") = Some(secret.to_vec());
        Ok(())
    }
}

#[test]
fn no_configured_team_is_unavailable_and_reports_no_failure() {
    let vault = EmptyVault::default();

    assert_eq!(existing_device_identity(&vault).expect("read"), None);
    assert_eq!(startup_identity_failure(&vault), None);
    assert_eq!(vault.read().expect("read"), None);
}
