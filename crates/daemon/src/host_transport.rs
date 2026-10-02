use crate::{config, owned_runtime};
use providers_remote::HostSshAgent;
use rustix::fs::{AtFlags, statat};
use serde::Deserialize;
use shared_errors::{DaemonBootstrapError, Error};
use std::path::PathBuf;

const CONFIG_FILE: &str = "transport-credentials.json";
const CONFIG_LIMIT: u64 = 4096;
const CONFIG_VERSION: u16 = 1;
const INVALID_CONFIG: &str = "host transport credential configuration is invalid";
const AGENT_VARIABLE: &str = "SSH_AUTH_SOCK";
const HOME_VARIABLE: &str = "HOME";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HostConfig {
    version: u16,
    ssh_agent_socket: PathBuf,
}

pub fn prepare() -> owned_runtime::Result<HostSshAgent> {
    prepare_with_home(std::env::var_os(HOME_VARIABLE))
}

fn prepare_with_home(home: Option<std::ffi::OsString>) -> owned_runtime::Result<HostSshAgent> {
    let Some(home) = home else {
        return Ok(HostSshAgent::disabled());
    };
    let home = PathBuf::from(home);
    if !home.is_absolute() {
        return Err(DaemonBootstrapError::InvalidPath);
    }
    let directory = match owned_runtime::private_parent(&home.join(".config/gitvane")) {
        Ok(directory) => directory,
        Err(DaemonBootstrapError::Io { source, .. })
            if source.kind() == std::io::ErrorKind::NotFound =>
        {
            return Ok(HostSshAgent::disabled());
        }
        Err(error) => return Err(error),
    };
    match statat(&directory, CONFIG_FILE, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => {}
        Err(error) if error == rustix::io::Errno::NOENT => return Ok(HostSshAgent::disabled()),
        Err(error) => return Err(owned_runtime::io("host_transport_config", error.into())),
    }
    let mut file =
        config::private_file(&directory, CONFIG_FILE).map_err(owned_runtime::lifecycle)?;
    let bytes = config::read_bounded(&mut file, CONFIG_LIMIT).map_err(owned_runtime::lifecycle)?;
    let config = parse(&bytes).map_err(owned_runtime::lifecycle)?;
    // NGG-241: validate the host agent before Tokio workers start.
    if std::env::var_os(AGENT_VARIABLE).as_deref() != Some(config.ssh_agent_socket.as_os_str()) {
        return Err(DaemonBootstrapError::HostAgentEnvironmentMismatch);
    }
    HostSshAgent::configured(config.ssh_agent_socket).map_err(owned_runtime::lifecycle)
}

fn parse(bytes: &[u8]) -> Result<HostConfig, Error> {
    let invalid = || Error::Validation { reason: INVALID_CONFIG.to_owned() };
    if bytes.len() > CONFIG_LIMIT as usize {
        return Err(invalid());
    }
    let config: HostConfig = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if config.version != CONFIG_VERSION
        || !config.ssh_agent_socket.is_absolute()
        || config
            .ssh_agent_socket
            .as_os_str()
            .as_encoded_bytes()
            .iter()
            .any(|byte| byte.is_ascii_control())
    {
        return Err(invalid());
    }
    Ok(config)
}
