use shared_errors::{
    AppArmorCause, DaemonArtifactError, DaemonBootstrapError, Error, RemoteConnectDiagnostics,
    RemoteConnectError, RemoteConnectPhase, SshTunnelError,
};
use std::collections::BTreeSet;
use std::time::Duration;

const TIMEOUT_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);
const ALL_PHASES: [(RemoteConnectPhase, &str); 8] = [
    (RemoteConnectPhase::Capability, "capability"),
    (RemoteConnectPhase::Upload, "upload"),
    (RemoteConnectPhase::Preparation, "preparation"),
    (RemoteConnectPhase::Launch, "launch"),
    (RemoteConnectPhase::Tunnel, "tunnel"),
    (RemoteConnectPhase::Authentication, "authentication"),
    (RemoteConnectPhase::Catalog, "catalog"),
    (RemoteConnectPhase::Shutdown, "shutdown"),
];
const ERROR_SOURCE: &str = include_str!("../src/remote_connect.rs");
const ERROR_ENUM_HEADER: &str = "pub enum RemoteConnectError {";
const ENUM_FOOTER: &str = "\n}\n";
const VARIANT_INDENT: &str = "    ";
const HOST: &str = "fixture.example.test";
const EXIT_CODE: i32 = 255;
const PROFILE: &str = "fixture-profile";
const RESOURCE_PATH: &str = "fixture-resources";
const FIELD: &str = "fixture-field";
const OPERATION: &str = "fixture-operation";
const STAGING_PATH: &str = "/srv/fixture-staging";
const INVALID_PORT: &str = "not-a-port";
const REASON: &str = "fixture refusal";
const ELAPSED_MILLIS: u64 = 1500;

fn variant_name(error: &RemoteConnectError) -> &'static str {
    match error {
        RemoteConnectError::InvalidIntent { .. } => "InvalidIntent",
        RemoteConnectError::InputTooLarge => "InputTooLarge",
        RemoteConnectError::UnsupportedHost => "UnsupportedHost",
        RemoteConnectError::AppArmorProfileUnavailable { .. } => "AppArmorProfileUnavailable",
        RemoteConnectError::ResourceDirectoryUnavailable { .. } => "ResourceDirectoryUnavailable",
        RemoteConnectError::ResourceStagingFailed { .. } => "ResourceStagingFailed",
        RemoteConnectError::ConsentMissing => "ConsentMissing",
        RemoteConnectError::ConsentArtifactUnapproved => "ConsentArtifactUnapproved",
        RemoteConnectError::ConsentUnreadable => "ConsentUnreadable",
        RemoteConnectError::ResourceBundleUnavailable => "ResourceBundleUnavailable",
        RemoteConnectError::ResourceBundleFailedVerification => "ResourceBundleFailedVerification",
        RemoteConnectError::InvalidSshPort { .. } => "InvalidSshPort",
        RemoteConnectError::Artifact(_) => "Artifact",
        RemoteConnectError::Preparation(_) => "Preparation",
        RemoteConnectError::Tunnel(_) => "Tunnel",
        RemoteConnectError::Protocol(_) => "Protocol",
        RemoteConnectError::VersionMismatch => "VersionMismatch",
        RemoteConnectError::InvalidCatalog => "InvalidCatalog",
        RemoteConnectError::InvalidEvent => "InvalidEvent",
        RemoteConnectError::Io { .. } => "Io",
        RemoteConnectError::Timeout { .. } => "Timeout",
        RemoteConnectError::OutputTooLarge { .. } => "OutputTooLarge",
        RemoteConnectError::Exited { .. } => "Exited",
        RemoteConnectError::LauncherExited => "LauncherExited",
        RemoteConnectError::HostKeyChanged { .. } => "HostKeyChanged",
        RemoteConnectError::HostKeyUnverified { .. } => "HostKeyUnverified",
        RemoteConnectError::AuthenticationRefused { .. } => "AuthenticationRefused",
        RemoteConnectError::HostUnreachable { .. } => "HostUnreachable",
        RemoteConnectError::SessionFailed { .. } => "SessionFailed",
        RemoteConnectError::Cancelled => "Cancelled",
        RemoteConnectError::SupervisorStopped => "SupervisorStopped",
        RemoteConnectError::CleanupRetentionLimitReached => "CleanupRetentionLimitReached",
        RemoteConnectError::CleanupFailed { .. } => "CleanupFailed",
        RemoteConnectError::StagingCleanup { .. } => "StagingCleanup",
        RemoteConnectError::Diagnosed { .. } => "Diagnosed",
    }
}

fn io_error() -> std::io::Error {
    std::io::Error::other(REASON)
}

fn diagnostics() -> RemoteConnectDiagnostics {
    RemoteConnectDiagnostics {
        host: HOST.to_owned(),
        elapsed: Duration::from_millis(ELAPSED_MILLIS),
        budget: None,
    }
}

fn leaf_cases() -> Vec<(RemoteConnectError, RemoteConnectPhase)> {
    use RemoteConnectPhase as Phase;
    vec![
        (RemoteConnectError::InvalidIntent { field: FIELD }, Phase::Upload),
        (RemoteConnectError::InputTooLarge, Phase::Upload),
        (RemoteConnectError::UnsupportedHost, Phase::Upload),
        (
            RemoteConnectError::AppArmorProfileUnavailable {
                profile: PROFILE,
                cause: AppArmorCause::ProfileNotLoaded,
            },
            Phase::Upload,
        ),
        (RemoteConnectError::ResourceDirectoryUnavailable { path: RESOURCE_PATH }, Phase::Upload),
        (RemoteConnectError::ConsentMissing, Phase::Upload),
        (RemoteConnectError::ConsentArtifactUnapproved, Phase::Upload),
        (RemoteConnectError::ConsentUnreadable, Phase::Upload),
        (RemoteConnectError::ResourceBundleUnavailable, Phase::Upload),
        (RemoteConnectError::ResourceBundleFailedVerification, Phase::Upload),
        (
            RemoteConnectError::InvalidSshPort {
                source: INVALID_PORT.parse::<u16>().expect_err("port text is not numeric"),
            },
            Phase::Upload,
        ),
        (RemoteConnectError::Artifact(DaemonArtifactError::UnsafeResource), Phase::Upload),
        (RemoteConnectError::Preparation(DaemonBootstrapError::InputTooLarge), Phase::Preparation),
        (RemoteConnectError::Tunnel(SshTunnelError::NoRuntime), Phase::Tunnel),
        (
            RemoteConnectError::Tunnel(SshTunnelError::Exited { code: Some(EXIT_CODE) }),
            Phase::Tunnel,
        ),
        (
            RemoteConnectError::Protocol(Error::Validation { reason: REASON.to_owned() }),
            Phase::Upload,
        ),
        (RemoteConnectError::VersionMismatch, Phase::Upload),
        (RemoteConnectError::InvalidCatalog, Phase::Upload),
        (RemoteConnectError::InvalidEvent, Phase::Upload),
        (RemoteConnectError::LauncherExited, Phase::Upload),
        (RemoteConnectError::Cancelled, Phase::Upload),
        (RemoteConnectError::SupervisorStopped, Phase::Upload),
        (RemoteConnectError::CleanupRetentionLimitReached, Phase::Upload),
        (
            RemoteConnectError::Io {
                phase: Phase::Capability,
                operation: OPERATION,
                source: io_error(),
            },
            Phase::Capability,
        ),
        (
            RemoteConnectError::Timeout { phase: Phase::Launch, budget: TIMEOUT_BUDGET },
            Phase::Launch,
        ),
        (RemoteConnectError::OutputTooLarge { phase: Phase::Catalog }, Phase::Catalog),
        (
            RemoteConnectError::Exited { phase: Phase::Shutdown, code: Some(EXIT_CODE) },
            Phase::Shutdown,
        ),
        (RemoteConnectError::HostKeyChanged { phase: Phase::Upload }, Phase::Upload),
        (RemoteConnectError::HostKeyUnverified { phase: Phase::Tunnel }, Phase::Tunnel),
        (
            RemoteConnectError::AuthenticationRefused { phase: Phase::Authentication },
            Phase::Authentication,
        ),
        (RemoteConnectError::HostUnreachable { phase: Phase::Preparation }, Phase::Preparation),
        (
            RemoteConnectError::SessionFailed {
                phase: Phase::Launch,
                tail: shared_errors::StderrTail::from_stderr(b"failure"),
            },
            Phase::Launch,
        ),
    ]
}

fn wrapped_cases() -> Vec<(RemoteConnectError, RemoteConnectPhase)> {
    use RemoteConnectPhase as Phase;
    vec![
        (
            RemoteConnectError::ResourceStagingFailed {
                host: HOST.to_owned(),
                phase: Phase::Tunnel,
                source: std::sync::Arc::new(RemoteConnectError::Cancelled),
            },
            Phase::Tunnel,
        ),
        (
            RemoteConnectError::CleanupFailed {
                primary: Box::new(RemoteConnectError::Tunnel(SshTunnelError::NoRuntime)),
                cleanup: Box::new(RemoteConnectError::Timeout {
                    phase: Phase::Shutdown,
                    budget: TIMEOUT_BUDGET,
                }),
            },
            Phase::Tunnel,
        ),
        (
            RemoteConnectError::StagingCleanup {
                path: STAGING_PATH.to_owned(),
                source: Box::new(RemoteConnectError::Preparation(
                    DaemonBootstrapError::InputTooLarge,
                )),
            },
            Phase::Preparation,
        ),
        (
            RemoteConnectError::Tunnel(SshTunnelError::NoRuntime).diagnosed(diagnostics()),
            Phase::Tunnel,
        ),
        (
            RemoteConnectError::Preparation(DaemonBootstrapError::InputTooLarge)
                .diagnosed(diagnostics()),
            Phase::Preparation,
        ),
    ]
}

#[test]
fn every_phase_displays_its_stable_name() {
    let names: BTreeSet<String> = ALL_PHASES.iter().map(|(phase, _)| phase.to_string()).collect();
    assert_eq!(names.len(), ALL_PHASES.len());
    for (phase, expected) in ALL_PHASES {
        assert_eq!(phase.to_string(), expected);
    }
}

fn declared_variants() -> BTreeSet<String> {
    let body = ERROR_SOURCE
        .split(ERROR_ENUM_HEADER)
        .nth(1)
        .and_then(|rest| rest.split(ENUM_FOOTER).next())
        .expect("error enum is present in its source");
    body.lines()
        .filter_map(|line| line.strip_prefix(VARIANT_INDENT))
        .filter(|rest| rest.starts_with(|first: char| first.is_ascii_uppercase()))
        .map(|rest| rest.chars().take_while(|c| c.is_ascii_alphanumeric()).collect())
        .collect()
}

#[test]
fn phase_maps_every_error_variant() {
    let cases: Vec<_> = leaf_cases().into_iter().chain(wrapped_cases()).collect();
    let covered: BTreeSet<String> =
        cases.iter().map(|(error, _)| variant_name(error).to_owned()).collect();
    let declared = declared_variants();
    assert!(declared.len() > ALL_PHASES.len());
    assert_eq!(covered, declared);
    for (error, expected) in cases {
        let variant = variant_name(&error);
        assert_eq!(error.phase(), expected, "{variant}");
    }
}

#[test]
fn every_phase_is_the_outcome_of_some_variant() {
    let produced: BTreeSet<String> = leaf_cases()
        .iter()
        .chain(wrapped_cases().iter())
        .map(|(error, _)| error.phase().to_string())
        .collect();
    assert_eq!(produced.len(), ALL_PHASES.len());
}

#[test]
fn tunnel_and_preparation_failures_keep_their_own_phases() {
    let tunnel = RemoteConnectError::Tunnel(SshTunnelError::NoRuntime);
    let preparation = RemoteConnectError::Preparation(DaemonBootstrapError::InputTooLarge);
    assert_eq!(tunnel.phase(), RemoteConnectPhase::Tunnel);
    assert_eq!(preparation.phase(), RemoteConnectPhase::Preparation);
}

#[test]
fn staging_failure_display_renders_its_own_phase_field() {
    let wrapped = RemoteConnectError::ResourceStagingFailed {
        host: HOST.to_owned(),
        phase: RemoteConnectPhase::Tunnel,
        source: std::sync::Arc::new(RemoteConnectError::Cancelled),
    };
    assert_ne!(RemoteConnectError::Cancelled.phase(), RemoteConnectPhase::Tunnel);
    assert_eq!(
        wrapped.to_string(),
        format!(
            "resource staging on {HOST} failed in the tunnel phase: {}",
            RemoteConnectError::Cancelled
        )
    );
}

#[test]
fn cancellation_is_recognised_through_every_wrapper() {
    let cancelled = || Box::new(RemoteConnectError::Cancelled);
    let wrapped = [
        RemoteConnectError::Cancelled,
        RemoteConnectError::StagingCleanup { path: STAGING_PATH.to_owned(), source: cancelled() },
        RemoteConnectError::CleanupFailed {
            primary: cancelled(),
            cleanup: Box::new(RemoteConnectError::LauncherExited),
        },
        RemoteConnectError::Cancelled.diagnosed(diagnostics()),
    ];
    assert_eq!(wrapped.len(), 4);
    assert!(wrapped.iter().all(RemoteConnectError::is_cancelled));
    assert!(!RemoteConnectError::LauncherExited.is_cancelled());
}
