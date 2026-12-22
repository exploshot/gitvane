use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use git_engine::{
    AllowedCredentialKinds, CredentialRequest, CredentialSource, MissingCredentialSource,
    RemoteIntent,
};
use gitvane_core::stack_submission_session::linked_repository_source;
use shared_errors::Error;

const UNUSABLE: &str = "unusable data directory";

#[test]
fn a_public_fetch_never_opens_an_unusable_store() {
    let opens = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&opens);
    let source = linked_repository_source(
        Box::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            Err(Error::Validation { reason: UNUSABLE.to_owned() })
        }),
        std::env::temp_dir(),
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
    assert!(matches!(
        source.credential(&request),
        Err(Error::Validation { reason }) if reason == UNUSABLE
    ));
    assert_eq!(opens.load(Ordering::SeqCst), 1);
}
