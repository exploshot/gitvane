use shared_errors::{AppArmorCause, RemoteConnectError, RemoteConnectPhase};
use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
use shared_types::remote_connect::*;
use shared_types::remote_events::{InvalidationKind, InvalidationMethod, RepositoryInvalidation};
use shared_types::remote_protocol::*;

const TIMEOUT_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);
fn intent() -> serde_json::Value {
    serde_json::json!({"schemaVersion":1,"host":"fixture.example.test","user":"fixture-user","port":2222,"repository":{"label":"Fixture repository","path":"/srv/fixture-repo"}})
}
fn text(value: &str) -> ProtocolText {
    ProtocolText::try_from(value.to_owned()).unwrap()
}
fn catalog() -> (ServerWelcome, RepositoryGrants) {
    let welcome = ServerWelcome {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from("fixture-nonce-0001".to_owned()).unwrap(),
        session_id: RemoteSessionId::try_from("fixture-session-0001".to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from("fixture-incarnation-0001".to_owned()).unwrap(),
        daemon_version: text("0.1.0"),
        request_bytes: 4096,
        response_bytes: 4096,
    };
    let catalog = RepositoryGrants {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        method: CatalogMethod::RepositoryGrants,
        session_id: welcome.session_id.clone(),
        incarnation: welcome.incarnation.clone(),
        host_grant_id: RemoteGrantId::try_from("fixture-host-grant-0001".to_owned()).unwrap(),
        repositories: vec![GrantedRepository {
            grant_id: RemoteGrantId::try_from("fixture-grant-0001".to_owned()).unwrap(),
            label: text("Fixture repository"),
            repository_path: "/fixture/repository".to_owned(),
        }],
    };
    assert_eq!(catalog.repositories.len(), 1);
    (welcome, catalog)
}
fn invalidation(welcome: &ServerWelcome, catalog: &RepositoryGrants) -> RepositoryInvalidation {
    RepositoryInvalidation {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        method: InvalidationMethod::RepositoryInvalidated,
        session_id: welcome.session_id.clone(),
        incarnation: welcome.incarnation.clone(),
        grant_id: catalog.repositories[0].grant_id.clone(),
        epoch: RequestId::new(u64::MAX).unwrap(),
        sequence: RequestId::new(9_007_199_254_740_993).unwrap(),
        generation: RequestId::new(u64::MAX).unwrap(),
        kind: InvalidationKind::ResyncRequired,
        head_oid: Some("a".repeat(40)),
        updated_refs: vec!["refs/heads/main".to_owned()],
        dirty_worktrees: vec![catalog.repositories[0].grant_id.clone()],
        timestamp: RequestId::new(1).unwrap(),
    }
}

#[test]
fn strict_intent_roundtrips_only_nonsecret_connection_intent() {
    let mut populated = Vec::new();
    for port in [SSH_CONFIG_PORT, 1, 2222, u16::MAX] {
        let mut wire = intent();
        wire["port"] = serde_json::json!(port);
        let decoded = decode_remote_connect_intent(&serde_json::to_vec(&wire).unwrap()).unwrap();
        assert_eq!(decoded.port(), port);
        assert_eq!(decoded.host(), "fixture.example.test");
        assert_eq!(decoded.user(), Some("fixture-user"));
        assert_eq!(decoded.repository().path(), "/srv/fixture-repo");
        assert_eq!(decoded.repository().label().as_str(), "Fixture repository");
        let encoded = serde_json::to_value(&decoded).unwrap();
        assert_eq!(encoded.as_object().unwrap().len(), 5);
        assert_eq!(encoded, wire);
        populated.push(decoded);
    }
    assert_eq!(populated.len(), 4);
    let mut omitted_user = intent();
    omitted_user.as_object_mut().unwrap().remove("user");
    assert_eq!(
        decode_remote_connect_intent(&serde_json::to_vec(&omitted_user).unwrap()).unwrap().user(),
        None
    );
}

#[test]
fn invalid_host_user_port_path_schema_and_secret_extensions_are_refused() {
    let mut cases = Vec::new();
    for host in ["", "-oProxyCommand=evil", "user@host", "host:22", "bad host", "host;id"] {
        let mut wire = intent();
        wire["host"] = serde_json::json!(host);
        cases.push(wire);
    }
    for path in [
        "relative",
        "/",
        "/srv/../repo",
        "/srv/./repo",
        "/srv//repo",
        "/srv/repo/",
        "/srv/repo name",
        "/srv/$(id)",
    ] {
        let mut wire = intent();
        wire["repository"]["path"] = serde_json::json!(path);
        cases.push(wire);
    }
    for (field, value) in [
        ("user", serde_json::json!("-root")),
        ("schemaVersion", serde_json::json!(2)),
        ("token", serde_json::json!("forbidden")),
        ("sshBinary", serde_json::json!("/bin/ssh")),
        ("knownHosts", serde_json::json!("/tmp/trust")),
    ] {
        let mut wire = intent();
        wire[field] = value;
        cases.push(wire);
    }
    assert_eq!(cases.len(), 19);
    let outcomes: Vec<_> = cases
        .into_iter()
        .map(|wire| {
            assert!(serde_json::from_value::<RemoteConnectIntent>(wire.clone()).is_err());
            decode_remote_connect_intent(&serde_json::to_vec(&wire).unwrap())
        })
        .collect();
    assert_eq!(outcomes.len(), 19);
    for outcome in outcomes {
        assert!(outcome.is_err());
    }
}

#[test]
fn authenticated_catalog_binds_only_one_actual_grant_to_existing_endpoint_convention() {
    let (welcome, catalog) = catalog();
    let connected =
        RemoteConnectionCatalog::from_authenticated(&welcome, &catalog, &text("0.1.0")).unwrap();
    assert_eq!(connected.repositories().len(), 1);
    let binding = &connected.repositories()[0];
    assert_eq!(binding.grant_id(), &catalog.repositories[0].grant_id);
    assert_eq!(
        binding.endpoint(),
        format!(
            "remote://{}-{}-{}/{}",
            welcome.session_id.as_str().len(),
            welcome.session_id.as_str(),
            welcome.incarnation.as_str(),
            binding.grant_id().as_str()
        )
    );
    assert!(matches!(
        shared_types::parse_repository_endpoint(binding.endpoint()).unwrap(),
        shared_types::RepositoryEndpoint::Remote { .. }
    ));
    let mut outcomes = Vec::new();
    for kind in ["empty", "multiple", "session", "incarnation", "protocol"] {
        let mut wrong = catalog.clone();
        match kind {
            "empty" => wrong.repositories.clear(),
            "multiple" => wrong.repositories.push(GrantedRepository {
                grant_id: RemoteGrantId::try_from("fixture-grant-0002".to_owned()).unwrap(),
                label: text("Other repository"),
                repository_path: "/other/repository".to_owned(),
            }),
            "session" => {
                wrong.session_id =
                    RemoteSessionId::try_from("fixture-session-0002".to_owned()).unwrap()
            }
            "incarnation" => {
                wrong.incarnation =
                    RemoteIncarnationId::try_from("fixture-incarnation-0002".to_owned()).unwrap()
            }
            "protocol" => wrong.protocol_version += 1,
            _ => unreachable!(),
        }
        outcomes.push(RemoteConnectionCatalog::from_authenticated(
            &welcome,
            &wrong,
            &text("0.1.0"),
        ));
    }
    assert_eq!(outcomes.len(), 5);
    for result in outcomes {
        assert!(result.is_err());
    }
    assert!(matches!(
        RemoteConnectionCatalog::from_authenticated(&welcome, &catalog, &text("0.2.0")),
        Err(RemoteConnectError::VersionMismatch)
    ));
}

#[test]
fn remote_event_is_endpoint_bound_and_preserves_decimal_u64_values() {
    let (welcome, catalog) = catalog();
    let connected =
        RemoteConnectionCatalog::from_authenticated(&welcome, &catalog, &text("0.1.0")).unwrap();
    let event = invalidation(&welcome, &catalog);
    assert_eq!(event.updated_refs.len(), 1);
    let bound = connected.invalidation(&event).unwrap();
    assert_eq!(bound.endpoint(), connected.repositories()[0].endpoint());
    let wire = serde_json::to_value(&bound).unwrap();
    assert_eq!(wire["event"]["epoch"], u64::MAX.to_string());
    assert_eq!(wire["event"]["sequence"], "9007199254740993");
    assert_eq!(wire["event"]["kind"], "resyncRequired");
    let mut refused = Vec::new();
    for kind in ["session", "incarnation", "grant"] {
        let mut wrong = event.clone();
        match kind {
            "session" => {
                wrong.session_id =
                    RemoteSessionId::try_from("fixture-session-0002".to_owned()).unwrap()
            }
            "incarnation" => {
                wrong.incarnation =
                    RemoteIncarnationId::try_from("fixture-incarnation-0002".to_owned()).unwrap()
            }
            "grant" => {
                wrong.grant_id = RemoteGrantId::try_from("fixture-grant-0002".to_owned()).unwrap();
                wrong.dirty_worktrees = vec![wrong.grant_id.clone()];
            }
            _ => unreachable!(),
        }
        refused.push(connected.invalidation(&wrong));
    }
    assert_eq!(refused.len(), 3);
    for result in refused {
        assert!(matches!(result, Err(RemoteConnectError::InvalidEvent)));
    }
}

#[test]
fn reconnect_events_keep_the_old_route_until_a_new_catalog_is_verified() {
    let (welcome, catalog) = catalog();
    let connected =
        RemoteConnectionCatalog::from_authenticated(&welcome, &catalog, &text("0.1.0")).unwrap();
    let events = connected.disconnected(RemoteDisconnectReason::TransportLost, None);
    assert_eq!(events.len(), 1);
    let old = events[0].clone();
    let reconnecting = old.clone().reconnecting();
    assert_eq!(reconnecting.endpoint(), old.endpoint());
    assert!(matches!(reconnecting.event(), RemoteRepositoryEventKind::Reconnecting));
    let reconnected = old.reconnected(connected);
    assert!(matches!(reconnected.event(), RemoteRepositoryEventKind::Reconnected { .. }));
    assert_eq!(serde_json::to_value(reconnecting).unwrap()["event"]["type"], "reconnecting");
    assert_eq!(serde_json::to_value(reconnected).unwrap()["event"]["type"], "reconnected");
}

#[test]
fn public_failure_projection_never_copies_internal_source_field_or_nested_cleanup_text() {
    use RemoteConnectFailureCode as Code;
    const SENTINEL: &str = "SECRET-SENTINEL-provider-output-and-token";
    const BASE_FAILURE_FIELDS: usize = 9;
    const PROTOCOL_VERSION_FIELDS: usize = 2;
    fn source() -> std::io::Error {
        std::io::Error::other(SENTINEL)
    }
    let cases = [
        (RemoteConnectError::InvalidIntent { field: SENTINEL }, Code::InvalidIntent),
        (RemoteConnectError::InputTooLarge, Code::InputTooLarge),
        (RemoteConnectError::UnsupportedHost, Code::UnsupportedHost),
        (
            RemoteConnectError::AppArmorProfileUnavailable {
                profile: "gitvane",
                cause: AppArmorCause::ProfileNotLoaded,
            },
            Code::AppArmorProfileUnavailable,
        ),
        (
            RemoteConnectError::ResourceDirectoryUnavailable { path: "/usr/lib/GitVane" },
            Code::ResourceDirectoryUnavailable,
        ),
        (
            RemoteConnectError::ResourceStagingFailed {
                host: SENTINEL.to_owned(),
                phase: shared_errors::RemoteConnectPhase::Upload,
                source: std::sync::Arc::new(RemoteConnectError::ResourceBundleUnavailable),
            },
            Code::ResourceBundleUnavailable,
        ),
        (RemoteConnectError::ConsentMissing, Code::ConsentMissing),
        (RemoteConnectError::ConsentArtifactUnapproved, Code::ConsentArtifactUnapproved),
        (RemoteConnectError::ConsentUnreadable, Code::ConsentUnreadable),
        (RemoteConnectError::ResourceBundleUnavailable, Code::ResourceBundleUnavailable),
        (
            RemoteConnectError::ResourceBundleFailedVerification,
            Code::ResourceBundleFailedVerification,
        ),
        (
            RemoteConnectError::InvalidSshPort { source: "invalid".parse::<u16>().unwrap_err() },
            Code::InvalidSshPort,
        ),
        (
            RemoteConnectError::Artifact(shared_errors::DaemonArtifactError::Io {
                operation: SENTINEL,
                source: source(),
            }),
            Code::ArtifactRejected,
        ),
        (
            RemoteConnectError::Preparation(shared_errors::DaemonBootstrapError::Io {
                operation: SENTINEL,
                source: source(),
            }),
            Code::PreparationFailed,
        ),
        (
            RemoteConnectError::Tunnel(shared_errors::SshTunnelError::Io {
                operation: SENTINEL,
                source: source(),
            }),
            Code::TunnelFailed,
        ),
        (
            RemoteConnectError::Protocol(shared_errors::Error::Validation {
                reason: SENTINEL.to_owned(),
            }),
            Code::ProtocolFailed,
        ),
        (
            RemoteConnectError::Protocol(shared_errors::Error::RemoteDaemonArtifactUnavailable {
                search: Default::default(),
            }),
            Code::ArtifactUnavailable,
        ),
        (
            RemoteConnectError::Protocol(shared_errors::Error::RemoteProtocolVersionMismatch {
                server_version: REMOTE_PROTOCOL_VERSION,
                client_version: REMOTE_PROTOCOL_VERSION - 1,
            }),
            Code::ProtocolVersionMismatch,
        ),
        (RemoteConnectError::VersionMismatch, Code::VersionMismatch),
        (RemoteConnectError::InvalidCatalog, Code::InvalidCatalog),
        (RemoteConnectError::InvalidEvent, Code::InvalidEvent),
        (
            RemoteConnectError::Io {
                phase: RemoteConnectPhase::Upload,
                operation: SENTINEL,
                source: source(),
            },
            Code::IoFailed,
        ),
        (
            RemoteConnectError::Timeout {
                phase: RemoteConnectPhase::Launch,
                budget: TIMEOUT_BUDGET,
            },
            Code::TimedOut,
        ),
        (
            RemoteConnectError::OutputTooLarge { phase: RemoteConnectPhase::Capability },
            Code::OutputTooLarge,
        ),
        (
            RemoteConnectError::Exited { phase: RemoteConnectPhase::Preparation, code: Some(255) },
            Code::ProcessExited,
        ),
        (
            RemoteConnectError::HostKeyChanged { phase: RemoteConnectPhase::Upload },
            Code::HostKeyChanged,
        ),
        (
            RemoteConnectError::HostKeyUnverified { phase: RemoteConnectPhase::Launch },
            Code::HostKeyUnverified,
        ),
        (
            RemoteConnectError::AuthenticationRefused { phase: RemoteConnectPhase::Upload },
            Code::AuthenticationRefused,
        ),
        (
            RemoteConnectError::HostUnreachable { phase: RemoteConnectPhase::Capability },
            Code::HostUnreachable,
        ),
        (RemoteConnectError::Cancelled, Code::Cancelled),
        (RemoteConnectError::SupervisorStopped, Code::SupervisorStopped),
        (RemoteConnectError::CleanupRetentionLimitReached, Code::CleanupRetentionLimitReached),
        (
            RemoteConnectError::CleanupFailed {
                primary: Box::new(RemoteConnectError::Protocol(shared_errors::Error::Validation {
                    reason: SENTINEL.to_owned(),
                })),
                cleanup: Box::new(RemoteConnectError::Io {
                    phase: RemoteConnectPhase::Shutdown,
                    operation: SENTINEL,
                    source: source(),
                }),
            },
            Code::ProtocolFailed,
        ),
    ];
    assert_eq!(cases.iter().filter(|(error, _)| error.to_string().contains(SENTINEL)).count(), 8);
    let mut public_values = Vec::new();
    let mut process_exited_count = 0;
    for (internal, expected) in cases {
        let public = RemoteConnectFailure::from_error(&internal);
        assert_eq!(public.code(), expected);
        let value = serde_json::to_value(&public).unwrap();
        assert_eq!(
            value.as_object().unwrap().len(),
            BASE_FAILURE_FIELDS
                + if expected == Code::ProtocolVersionMismatch {
                    PROTOCOL_VERSION_FIELDS
                } else {
                    0
                }
        );
        assert_eq!(value["schemaVersion"], REMOTE_CONNECT_FAILURE_SCHEMA_VERSION);
        if expected == Code::ProtocolVersionMismatch {
            assert_eq!(public.server_version(), Some(REMOTE_PROTOCOL_VERSION));
            assert_eq!(public.client_version(), Some(REMOTE_PROTOCOL_VERSION - 1));
            assert_eq!(value["serverVersion"], serde_json::json!(REMOTE_PROTOCOL_VERSION));
            assert_eq!(value["clientVersion"], serde_json::json!(REMOTE_PROTOCOL_VERSION - 1));
        } else {
            assert_eq!(public.server_version(), None);
            assert_eq!(public.client_version(), None);
            assert!(value.get("serverVersion").is_none());
            assert!(value.get("clientVersion").is_none());
        }
        if expected == Code::ProcessExited {
            process_exited_count += 1;
            assert_eq!(public.exit_code(), Some(255));
            assert_eq!(value["exitCode"], 255);
        } else {
            assert_eq!(public.exit_code(), None);
            assert!(value["exitCode"].is_null());
        }
        if internal.to_string().contains("cleanup also failed") {
            assert_eq!(public.cleanup_code(), Some(Code::IoFailed));
            assert_eq!(value["cleanupCode"], "ioFailed");
        } else {
            assert_eq!(public.cleanup_code(), None);
            assert!(value["cleanupCode"].is_null());
        }
        assert!(value["stagingPath"].is_null());
        assert!(value["host"].is_null());
        assert!(value["elapsedMs"].is_null());
        assert!(value["budgetMs"].is_null());
        public_values.push(value);
        assert!(!format!("{public:?}").contains(SENTINEL));
    }
    assert!(process_exited_count > 0);
    assert!(!public_values.is_empty());
    for value in public_values {
        let encoded = serde_json::to_string(&value).unwrap();
        assert!(encoded.len() <= 256);
        assert!(!encoded.contains(SENTINEL));
    }
}
