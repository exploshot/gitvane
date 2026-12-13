use team_docs::KeyVault;
use workspace_runtime::team_identity::existing_device_identity;

pub fn startup_identity_failure(vault: &dyn KeyVault) -> Option<String> {
    existing_device_identity(vault).err().map(|error| error.to_string())
}
