use shared_types::host_platform::HostPlatform;

use crate::error::IpcError;

const UNSUPPORTED_HOST_PLATFORM: &str = "unsupported host platform";

#[tauri::command]
#[specta::specta]
pub fn get_host_platform() -> Result<HostPlatform, IpcError> {
    match std::env::consts::OS {
        "macos" => Ok(HostPlatform::Macos),
        "linux" => Ok(HostPlatform::Linux),
        "windows" => Ok(HostPlatform::Windows),
        _ => Err(shared_errors::Error::Validation { reason: UNSUPPORTED_HOST_PLATFORM.to_owned() }
            .into()),
    }
}
