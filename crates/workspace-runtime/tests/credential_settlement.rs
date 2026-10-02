use std::sync::atomic::{AtomicUsize, Ordering};

use git_engine::{CredentialRequest, CredentialSource, GitCredential};
use shared_errors::{DispatchPhase, Error, TransportCause};
use workspace_runtime::credential_settlement::settle_credentials;

#[derive(Default)]
struct Credentials {
    rejected: AtomicUsize,
}

impl CredentialSource for Credentials {
    fn credential(&self, _request: &CredentialRequest) -> shared_errors::Result<GitCredential> {
        unreachable!()
    }

    fn rejected(&self) {
        self.rejected.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn settlement_rejects_phase_wrapped_authentication_only() {
    let credentials = Credentials::default();
    let cases = [
        (Error::Authentication { host: "example.test".into(), username: None }, true),
        (
            Error::Authentication { host: "example.test".into(), username: None }
                .with_dispatch_phase(DispatchPhase::PreSend),
            true,
        ),
        (
            Error::Transport {
                host: "example.test".into(),
                username: None,
                cause: TransportCause::Other,
            }
            .with_dispatch_phase(DispatchPhase::PostSend),
            false,
        ),
    ];
    for (error, reject) in cases {
        let before = credentials.rejected.load(Ordering::SeqCst);
        let settlement = settle_credentials::<()>(&credentials, Err(error));
        assert!(settlement.result.is_err());
        assert_eq!(credentials.rejected.load(Ordering::SeqCst), before + usize::from(reject));
    }
    assert_eq!(credentials.rejected.load(Ordering::SeqCst), 2);
}
