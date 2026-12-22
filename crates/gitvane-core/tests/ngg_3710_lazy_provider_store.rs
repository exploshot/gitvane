use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use git_engine::{
    AllowedCredentialKinds, CredentialRequest, CredentialSource, MissingCredentialSource,
    RemoteIntent,
};
use gitvane_core::stack_submission_session::provider_first_source;
use shared_errors::Error;

#[test]
fn https_setup_opens_the_store_only_for_a_credential_request() {
    let opens = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&opens);
    let source = provider_first_source(
        Box::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            Err(Error::Validation { reason: "read-only data dir".to_owned() })
        }),
        Arc::new(MissingCredentialSource),
    );
    source.authenticated();
    assert!(source.take_warning().is_none());
    assert_eq!(opens.load(Ordering::SeqCst), 0);

    let request = CredentialRequest::for_remote_url(
        "https://example.invalid/project.git",
        None,
        AllowedCredentialKinds {
            default_helper: false,
            username: false,
            ssh_agent: false,
            user_pass_plaintext: true,
        },
        RemoteIntent::Fetch,
    )
    .unwrap();
    assert!(source.credential(&request).is_err());
    assert_eq!(opens.load(Ordering::SeqCst), 1);
}
