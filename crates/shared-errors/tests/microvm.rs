use shared_errors::microvm::MicroVmSessionId;
use shared_errors::{
    Error, ErrorClass, GuestBootEvent, GuestBootStage, HostFailureCause, HostFileType,
    HostMetadata, HostOperation, HostPredicate, MicroVmFailureCause, MicroVmRefusal, MicroVmStage,
    VzErrorDomain, VzOperation,
};

const SESSION_ID: &str = "0123456789abcdef0123456789abcdef";

fn session_id() -> MicroVmSessionId {
    MicroVmSessionId::try_from(SESSION_ID.to_owned()).unwrap()
}

#[test]
fn missing_virtualization_entitlement_is_a_typed_redacted_refusal() {
    let refusal = Error::MicroVmRefused {
        stage: MicroVmStage::Preflight,
        reason: MicroVmRefusal::MissingEntitlement,
    };
    assert_eq!(refusal.code(), "microvm_refused");
    assert_eq!(refusal.class(), ErrorClass::Refused);
    assert_eq!(
        refusal.to_string(),
        "the virtual machine could not be used: virtualization entitlement unavailable"
    );
    assert!(!refusal.to_string().contains("/private/"));
}

#[test]
fn microvm_boot_failure_keeps_typed_cause_without_guest_text() {
    let expected_tail =
        [GuestBootEvent::Init(GuestBootStage::WorktreeVirtiofs), GuestBootEvent::TaskFailed];
    let error = Error::MicroVmFailed {
        stage: MicroVmStage::Boot,
        session_id: session_id(),
        cause: Some(MicroVmFailureCause::VzError {
            operation: VzOperation::Start,
            domain: VzErrorDomain::Virtualization,
            code: 42,
            detail: Some("invalid device configuration".to_owned()),
            console_tail: expected_tail.to_vec(),
        }),
    };
    assert_eq!(error.code(), "microvm_failed");
    assert!(matches!(
        &error,
        Error::MicroVmFailed {
            cause: Some(MicroVmFailureCause::VzError {
                operation: VzOperation::Start,
                domain: VzErrorDomain::Virtualization,
                code: 42,
                detail: Some(detail),
                console_tail,
            }),
            ..
        } if console_tail.as_slice() == expected_tail && detail == "invalid device configuration"
    ));
    assert!(error.to_string().contains("code: 42"));
    assert!(error.to_string().contains("TaskFailed"));
}

#[test]
fn remote_wire_withholds_host_derived_detail_and_keeps_static_reasons() {
    const SECRET: &str = "/private/secret/token";
    let redacted = [
        Error::Validation { reason: format!("path {SECRET} is not valid UTF-8") },
        Error::Validation { reason: "Corrupt(Detail { path: \"x\" })".to_owned() },
    ];
    for error in &redacted {
        let message = error.user_message(shared_errors::MessageAudience::Remote);
        assert!(!message.contains("private"), "{message}");
        assert!(!message.contains("Corrupt"), "{message}");
        assert!(message.contains(error.code()), "{message}");
    }
    let static_reason = Error::Validation { reason: "invalid remote input".to_owned() };
    assert_eq!(
        static_reason.user_message(shared_errors::MessageAudience::Remote),
        "invalid remote input"
    );
}

#[test]
fn host_rejection_names_the_file_and_the_reason() {
    let mut cause = HostFailureCause::new(
        HostOperation::Scan,
        MicroVmStage::Mount,
        HostPredicate::SupportedType,
    )
    .at_path("docs/a\u{202e}b".as_bytes());
    cause.observed =
        Some(HostMetadata { file_type: Some(HostFileType::Symlink), ..HostMetadata::default() });
    assert_eq!(
        Error::MicroVmHostRejected { cause: Box::new(cause.clone()) }.to_string(),
        "GitVane did not start the agent: the link `docs/a\\u{202e}b` points outside the repository"
    );
    cause.phase = MicroVmStage::ShareRevalidation;
    cause.predicate = HostPredicate::SingleLink;
    assert_eq!(
        cause.to_string(),
        "GitVane stopped the agent: the file `docs/a\\u{202e}b` is shared with another place (hard link)"
    );
}
