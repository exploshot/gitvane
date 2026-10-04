use shared_errors::microvm::{MicroVmSessionId, ResidueKind, TeardownResidue};
use shared_errors::{Error, ErrorClass, MicroVmRefusal, MicroVmStage};

const SESSION_ID: &str = "0123456789abcdef0123456789abcdef";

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
            Error::MicroVmFailed { stage: MicroVmStage::Boot, session_id: session_id() },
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
    assert!(errors.iter().any(|(_, code, _)| *code == "microvm_teardown"));
    for (error, code, class) in errors {
        assert_eq!(error.code(), code);
        assert_eq!(error.class(), class);
    }
}

#[test]
fn microvm_display_redacts_residue_and_invalid_input() {
    let teardown = Error::MicroVmTeardown {
        session_id: session_id(),
        residue: vec![TeardownResidue {
            kind: ResidueKind::Mount,
            identifier: "/private/secret/token".to_owned(),
        }],
    };
    assert!(!teardown.to_string().contains("/private/secret"));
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
