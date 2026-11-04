use shared_errors::{Error, Result};
use shared_types::remote_protocol::{ProtocolText, RpcResponse};

const MAX_BINARY_VERSION_CHARACTERS: usize = 24;
const PEER_DATABASE_NEWER_CODE: &str = "peer_database_newer";
const DAEMON_REDEPLOY_REMEDY: &str = "Drain active work; deploy compatible gv + gitvane-daemon; restart daemon. Do not downgrade DB.";

pub fn daemon_database_error(
    error: Error,
    client_version: &ProtocolText,
    daemon_version: &ProtocolText,
) -> Error {
    match error {
        Error::PeerDatabaseNewer { version_found, version_expected } => {
            Error::DaemonDatabaseNewer {
                client_version: diagnostic_version(client_version),
                daemon_version: diagnostic_version(daemon_version),
                version_found,
                version_expected,
            }
        }
        other => other,
    }
}

pub fn contextualize_database_response<T>(
    mut response: RpcResponse<T>,
    client_version: &ProtocolText,
    daemon_version: &ProtocolText,
) -> Result<RpcResponse<T>> {
    if let RpcResponse::Failure(failure) = &mut response
        && let Some(typed) = &failure.error.typed
        && typed.code()? == PEER_DATABASE_NEWER_CODE
    {
        let identities = format!(
            "gv/client {}; daemon {};",
            diagnostic_version(client_version),
            diagnostic_version(daemon_version),
        );
        let message = failure.error.message.as_str();
        if !message.starts_with(&identities) || !message.contains(DAEMON_REDEPLOY_REMEDY) {
            failure.error.message = ProtocolText::from_diagnostic(&format!(
                "{identities} {DAEMON_REDEPLOY_REMEDY} {message}",
            ))?;
        }
    }
    Ok(response)
}

fn diagnostic_version(version: &ProtocolText) -> String {
    let mut characters = version.as_str().chars();
    let mut rendered: String = characters.by_ref().take(MAX_BINARY_VERSION_CHARACTERS).collect();
    if characters.next().is_some() {
        rendered.push('…');
    }
    rendered
}
