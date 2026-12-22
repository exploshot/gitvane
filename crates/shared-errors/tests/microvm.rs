use shared_errors::microvm::{MicroVmSessionId, ResidueKind, TeardownResidue};
use shared_errors::{
    Error, ErrorClass, GuestBootEvent, GuestBootStage, GuestFetchFailure, GuestImageProbeFailure,
    HostFailureCause, HostOperation, HostPredicate, MicroVmFailureCause, MicroVmRefusal,
    MicroVmStage, VzErrorDomain, VzOperation,
};

const SESSION_ID: &str = "0123456789abcdef0123456789abcdef";

#[test]
fn task_protocol_field_survives_display_serialization_and_host_cause()
-> Result<(), Box<dyn std::error::Error>> {
    use shared_errors::microvm::GuestTaskProtocolViolation;

    const INVALID_RESIDUE: u8 = 2;
    let reason = MicroVmRefusal::GuestTaskProtocol(GuestTaskProtocolViolation::ExitResidue {
        observed: INVALID_RESIDUE,
    });
    let serialized = serde_json::to_string(&reason)?;
    assert_eq!(serde_json::from_str::<MicroVmRefusal>(&serialized)?, reason);
    let error = Error::MicroVmRefused { stage: MicroVmStage::Stream, reason };
    assert_eq!(
        error.to_string(),
        format!(
            "microVM refused at stream: invalid guest task protocol: ExitResidue {{ observed: {INVALID_RESIDUE} }}"
        )
    );
    let cause = HostFailureCause::from_error(&error, MicroVmStage::Stream);
    assert_eq!(cause.source, shared_errors::HostFailureSource::Refused(reason));
    Ok(())
}

#[test]
fn protocol_version_skew_is_named_and_retained_in_host_cause() {
    const EXPECTED_VERSION: u8 = 1;
    const OBSERVED_VERSION: u8 = EXPECTED_VERSION + 1;
    let reason = MicroVmRefusal::GuestProtocolVersionSkew {
        expected: EXPECTED_VERSION,
        observed: OBSERVED_VERSION,
    };
    let error = Error::MicroVmRefused { stage: MicroVmStage::Handshake, reason };
    assert_eq!(error.class(), ErrorClass::Refused);
    assert_eq!(
        error.to_string(),
        format!(
            "microVM refused at handshake: guest protocol version skew: expected {EXPECTED_VERSION}, observed {OBSERVED_VERSION}"
        )
    );
    let cause = HostFailureCause::from_error(&error, MicroVmStage::Stream);
    assert_eq!(cause.phase, MicroVmStage::Handshake);
    assert_eq!(cause.source, shared_errors::HostFailureSource::Refused(reason));
}

fn session_id() -> MicroVmSessionId {
    MicroVmSessionId::try_from(SESSION_ID.to_owned()).unwrap()
}

#[test]
fn microvm_errors_have_stable_codes_and_classes() {
    let errors = [
        (
            Error::MicroVmRefused {
                stage: MicroVmStage::Preflight,
                reason: MicroVmRefusal::InsufficientIsolation,
            },
            "microvm_refused",
            ErrorClass::Refused,
        ),
        (
            Error::MicroVmHostRejected {
                cause: Box::new(HostFailureCause::new(
                    HostOperation::Scan,
                    MicroVmStage::ShareRevalidation,
                    HostPredicate::SameIdentity,
                )),
            },
            "microvm_host_rejected",
            ErrorClass::Refused,
        ),
        (
            Error::MicroVmFailed {
                stage: MicroVmStage::Boot,
                session_id: session_id(),
                cause: None,
            },
            "microvm_failed",
            ErrorClass::Internal,
        ),
        (
            Error::MicroVmTeardown {
                session_id: session_id(),
                residue: vec![TeardownResidue {
                    kind: ResidueKind::Socket,
                    identifier: "/private/secret/socket".to_owned(),
                }],
            },
            "microvm_teardown",
            ErrorClass::Internal,
        ),
    ];
    assert!(errors.iter().any(|(_, code, _)| *code == "microvm_refused"));
    assert!(errors.iter().any(|(_, code, _)| *code == "microvm_host_rejected"));
    assert!(errors.iter().any(|(_, code, _)| *code == "microvm_teardown"));
    for (error, code, class) in errors {
        assert_eq!(error.code(), code);
        assert_eq!(error.class(), class);
        assert_eq!(shared_errors::canonical_error_code(code), Some(code));
        assert_eq!(shared_errors::error_class_for_code(code), Some(class));
    }
}

#[test]
fn microvm_display_names_residue_kind_and_identifier() {
    let teardown = Error::MicroVmTeardown {
        session_id: session_id(),
        residue: vec![TeardownResidue {
            kind: ResidueKind::Mount,
            identifier: "/private/secret/token".to_owned(),
        }],
    };
    assert!(teardown.to_string().contains("Mount"));
    assert!(teardown.to_string().contains("/private/secret/token"));
    let settings_file = Error::SettingsFile {
        path: "/private/secret/settings.toml".into(),
        line: Some(3),
        reason: "expected a table".to_owned(),
    };
    let local = settings_file.user_message(shared_errors::MessageAudience::Local);
    assert!(local.contains("/private/secret/settings.toml"), "{local}");
    let wire = [
        teardown,
        Error::RepositoryPathUnavailable { path: "/private/secret/token".into() },
        settings_file,
        Error::TagTargetInvalid {
            tag_name: "v1".to_owned(),
            target_oid: "0".repeat(40),
            detail: "/private/secret".to_owned(),
        },
    ];
    for error in &wire {
        let message = error.user_message(shared_errors::MessageAudience::Remote);
        assert!(!message.contains("/private/secret"), "{message}");
        assert!(message.contains(error.code()) || message.contains(SESSION_ID), "{message}");
    }
    assert!(MicroVmSessionId::try_from("/private/secret".to_owned()).is_err());
    let refusal = MicroVmSessionId::try_from("/private/secret".to_owned()).unwrap_err();
    assert!(!refusal.to_string().contains("/private/secret"));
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
        "microVM refused at preflight: virtualization entitlement unavailable"
    );
    assert!(!refusal.to_string().contains("/private/"));
}

#[test]
fn guest_image_probe_failure_carries_the_io_error_kind() {
    let cases = [
        (std::io::ErrorKind::PermissionDenied, GuestImageProbeFailure::PermissionDenied),
        (std::io::ErrorKind::NotADirectory, GuestImageProbeFailure::NotADirectory),
        (std::io::ErrorKind::InvalidInput, GuestImageProbeFailure::InvalidInput),
        (std::io::ErrorKind::Interrupted, GuestImageProbeFailure::Interrupted),
        (std::io::ErrorKind::TimedOut, GuestImageProbeFailure::TimedOut),
        (std::io::ErrorKind::Unsupported, GuestImageProbeFailure::Unsupported),
        (std::io::ErrorKind::OutOfMemory, GuestImageProbeFailure::OutOfMemory),
        (std::io::ErrorKind::BrokenPipe, GuestImageProbeFailure::Other),
    ];
    assert_eq!(cases.len(), 8);
    for (kind, failure) in cases {
        assert_eq!(GuestImageProbeFailure::from(kind), failure);
        let refusal = Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::GuestImageUnreadable(failure),
        };
        assert_eq!(refusal.code(), "microvm_refused");
        assert_eq!(refusal.class(), ErrorClass::Refused);
        assert_eq!(
            refusal.to_string(),
            format!("microVM refused at artifact: guest image unreadable: {failure}")
        );
    }
    assert_ne!(
        MicroVmRefusal::GuestImageUnreadable(GuestImageProbeFailure::PermissionDenied),
        MicroVmRefusal::GuestImageUnreadable(GuestImageProbeFailure::NotADirectory)
    );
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
        "validation rejected input: invalid remote input"
    );
}

#[test]
fn invalid_revision_keeps_the_validation_source() {
    let error = shared_errors::Error::RevisionInvalid { revision: "HEAD^{bogus}".into() };
    assert_eq!(error.validation_reason(), Some(shared_errors::REVISION_INVALID_REASON));
    let cause = HostFailureCause::from_error(&error, MicroVmStage::Stream);
    assert_eq!(cause.source, shared_errors::HostFailureSource::Validation);
}

#[test]
fn missing_guest_image_names_the_account_access_case() {
    const NOT_FOUND: u16 = 404;
    const SERVER_ERROR: u16 = 500;
    const HIDDEN_IMAGE: &str = "missing or this GitHub account cannot see it";
    let failure = GuestFetchFailure::ManifestRefused { status: NOT_FOUND };
    let other = GuestFetchFailure::ManifestRefused { status: SERVER_ERROR };

    assert!(failure.to_string().contains(HIDDEN_IMAGE));
    assert!(!other.to_string().contains(HIDDEN_IMAGE));
}
