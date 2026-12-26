use std::sync::Arc;

use git_engine::CredentialSource;
use shared_errors::{Error, Result};

const CREDENTIAL_REJECT_OPERATION: &str = "git_credential_reject";

pub struct CredentialSettlement<T> {
    pub result: Result<T>,
    pub warning: Option<String>,
}

pub fn settle_credentials<T>(
    credentials: &dyn CredentialSource,
    result: Result<T>,
) -> CredentialSettlement<T> {
    if rejects(&result) {
        credentials.rejected();
    }
    CredentialSettlement { result, warning: credentials.take_warning() }
}

pub async fn settle_credentials_off_runtime<T>(
    credentials: Arc<dyn CredentialSource>,
    result: Result<T>,
) -> CredentialSettlement<T> {
    if !rejects(&result) {
        return CredentialSettlement { result, warning: credentials.take_warning() };
    }
    let rejecting = Arc::clone(&credentials);
    let warning = match tokio::task::spawn_blocking(move || rejecting.rejected()).await {
        Ok(()) => credentials.take_warning(),
        Err(error) => Some(
            Error::Repo {
                operation: CREDENTIAL_REJECT_OPERATION,
                path: None,
                detail: error.to_string(),
            }
            .to_string(),
        ),
    };
    CredentialSettlement { result, warning }
}

fn rejects<T>(result: &Result<T>) -> bool {
    result.as_ref().err().is_some_and(is_authentication)
}

fn is_authentication(error: &Error) -> bool {
    match error {
        Error::Authentication { .. } | Error::SshKeyRejected { .. } => true,
        Error::Dispatch { source, .. } => is_authentication(source),
        _ => false,
    }
}
