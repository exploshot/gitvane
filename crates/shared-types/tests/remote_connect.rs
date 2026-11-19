use shared_errors::{RemoteConnectError, RemoteConnectPhase, SshHostSpecsError};
use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
use shared_types::remote_connect::*;
use shared_types::remote_events::{InvalidationKind, InvalidationMethod, RepositoryInvalidation};
use shared_types::remote_host_specs::{BYTES_PER_KIBIBYTE, MIN_CPU_COUNT, RemoteHostSpecs};
use shared_types::remote_protocol::*;

const TIMEOUT_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);
#[test]
fn remote_host_specs_reject_bidi_controls_in_kernel_text() {
    let result =
        RemoteHostSpecs::new(MIN_CPU_COUNT, BYTES_PER_KIBIBYTE, "Linux \u{202e}6.8".to_string());
    assert!(matches!(result, Err(SshHostSpecsError::MalformedOutput)));
    assert!(
        RemoteHostSpecs::new(MIN_CPU_COUNT, BYTES_PER_KIBIBYTE, "Linux 6.8".to_string()).is_ok()
    );
}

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
fn missing_and_duplicate_actual_intent_fields_are_rejected() {
    let wire = intent();
    let object = wire.as_object().unwrap();
    assert_eq!(object.len(), 5);
    let mut duplicates = Vec::new();
    let mut missing = Vec::new();
    for (field, value) in object {
        let encoded = serde_json::to_string(&wire).unwrap();
        let duplicate =
            format!("{{{}:{},{}", serde_json::to_string(field).unwrap(), value, &encoded[1..]);
        duplicates.push(decode_remote_connect_intent(duplicate.as_bytes()));
        if field != "user" {
            let mut removed = wire.clone();
            removed.as_object_mut().unwrap().remove(field);
            missing.push(decode_remote_connect_intent(&serde_json::to_vec(&removed).unwrap()));
        }
    }
    assert_eq!(duplicates.len(), 5);
    assert_eq!(missing.len(), 4);
    for result in duplicates.into_iter().chain(missing) {
        assert!(result.is_err());
    }
    let nested = wire["repository"].as_object().unwrap();
    assert_eq!(nested.len(), 2);
    let mut nested_missing = Vec::new();
    let mut nested_duplicates = Vec::new();
    for field in nested.keys() {
        let mut removed = wire.clone();
        removed["repository"].as_object_mut().unwrap().remove(field);
        nested_missing.push(decode_remote_connect_intent(&serde_json::to_vec(&removed).unwrap()));
        let nested_json = serde_json::to_string(&wire["repository"]).unwrap();
        let duplicate = format!(
            "{{{}:{},{}",
            serde_json::to_string(field).unwrap(),
            nested[field],
            &nested_json[1..]
        );
        let message = serde_json::to_string(&wire).unwrap().replace(&nested_json, &duplicate);
        nested_duplicates.push(decode_remote_connect_intent(message.as_bytes()));
    }
    assert_eq!(nested_missing.len(), 2);
    assert_eq!(nested_duplicates.len(), 2);
    for result in nested_missing.into_iter().chain(nested_duplicates) {
        assert!(result.is_err());
    }
}

#[test]
fn intent_message_and_field_limits_have_inclusive_boundaries() {
    let mut boundary = intent();
    boundary["host"] = serde_json::json!("a".repeat(253));
    boundary["user"] = serde_json::json!("a".repeat(64));
    boundary["repository"]["path"] = serde_json::json!(format!("/{}", "a".repeat(4095)));
    let encoded = serde_json::to_vec(&boundary).unwrap();
    assert!(encoded.len() < MAX_REMOTE_CONNECT_BYTES);
    let mut exact = encoded.clone();
    exact.resize(MAX_REMOTE_CONNECT_BYTES, b' ');
    decode_remote_connect_intent(&exact).unwrap();
    exact.push(b' ');
    assert!(matches!(decode_remote_connect_intent(&exact), Err(RemoteConnectError::InputTooLarge)));
    let mut outcomes = Vec::new();
    for field in ["host", "user", "path"] {
        let mut wire = boundary.clone();
        if field == "path" {
            wire["repository"]["path"] = serde_json::json!(format!("/{}", "a".repeat(4096)));
        } else {
            wire[field] = serde_json::json!(format!("{}a", wire[field].as_str().unwrap()));
        }
        outcomes.push(decode_remote_connect_intent(&serde_json::to_vec(&wire).unwrap()));
    }
    assert_eq!(outcomes.len(), 3);
    for result in outcomes {
        assert!(result.is_err());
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
fn disconnected_state_notifies_only_the_bound_endpoint_without_retry_promises() {
    let (welcome, catalog) = catalog();
    let connected =
        RemoteConnectionCatalog::from_authenticated(&welcome, &catalog, &text("0.1.0")).unwrap();
    let mut outcomes = Vec::new();
    for reason in [RemoteDisconnectReason::Requested, RemoteDisconnectReason::TransportLost] {
        let events = connected.disconnected(reason, None);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].endpoint(), connected.repositories()[0].endpoint());
        assert!(
            matches!(events[0].event(), RemoteRepositoryEventKind::Disconnected { reason: actual, .. } if *actual == reason)
        );
        outcomes.extend(events);
    }
    assert_eq!(outcomes.len(), 2);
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
fn remote_connection_errors_preserve_primary_and_cleanup_phases() {
    let failure = RemoteConnectError::CleanupFailed {
        primary: Box::new(RemoteConnectError::VersionMismatch),
        cleanup: Box::new(RemoteConnectError::Timeout {
            phase: RemoteConnectPhase::Shutdown,
            budget: TIMEOUT_BUDGET,
        }),
    };
    match failure {
        RemoteConnectError::CleanupFailed { primary, cleanup } => {
            assert!(matches!(*primary, RemoteConnectError::VersionMismatch));
            assert!(matches!(
                *cleanup,
                RemoteConnectError::Timeout { phase: RemoteConnectPhase::Shutdown, .. }
            ));
        }
        other => panic!("unexpected error: {other}"),
    }
    fn exported<T: specta::Type>() {}
    exported::<RemoteConnectIntent>();
    exported::<RemoteConnectionCatalog>();
    exported::<RemoteRepositoryEvent>();
}

#[test]
fn mixed_case_authority_identifiers_are_refused_without_lowercasing_opaque_ids() {
    let mut outcomes = Vec::new();
    for field in ["session", "incarnation"] {
        let (mut welcome, mut catalog) = catalog();
        match field {
            "session" => {
                welcome.session_id =
                    RemoteSessionId::try_from("Fixture-Session-0001".to_owned()).unwrap();
                catalog.session_id = welcome.session_id.clone();
            }
            "incarnation" => {
                welcome.incarnation =
                    RemoteIncarnationId::try_from("Fixture-Incarnation-0001".to_owned()).unwrap();
                catalog.incarnation = welcome.incarnation.clone();
            }
            _ => unreachable!(),
        }
        catalog.validate().unwrap();
        assert_eq!(catalog.repositories.len(), 1);
        outcomes.push(RemoteConnectionCatalog::from_authenticated(
            &welcome,
            &catalog,
            &text("0.1.0"),
        ));
    }
    assert_eq!(outcomes.len(), 2);
    for outcome in outcomes {
        assert!(matches!(outcome, Err(RemoteConnectError::InvalidCatalog)));
    }
    let (welcome, mut catalog) = catalog();
    catalog.repositories[0].grant_id =
        RemoteGrantId::try_from("Fixture-Grant-0001".to_owned()).unwrap();
    let bound =
        RemoteConnectionCatalog::from_authenticated(&welcome, &catalog, &text("0.1.0")).unwrap();
    assert_eq!(bound.repositories().len(), 1);
    assert!(bound.repositories()[0].endpoint().ends_with("/Fixture-Grant-0001"));
}

#[test]
fn maximum_identifier_lengths_produce_bounded_catalog_and_endpoint_events() {
    let (mut welcome, mut catalog) = catalog();
    welcome.session_id = RemoteSessionId::try_from("s".repeat(128)).unwrap();
    welcome.incarnation = RemoteIncarnationId::try_from("i".repeat(128)).unwrap();
    catalog.session_id = welcome.session_id.clone();
    catalog.incarnation = welcome.incarnation.clone();
    catalog.repositories[0].grant_id = RemoteGrantId::try_from("g".repeat(128)).unwrap();
    let bound =
        RemoteConnectionCatalog::from_authenticated(&welcome, &catalog, &text("0.1.0")).unwrap();
    assert_eq!(bound.repositories().len(), 1);
    assert_eq!(bound.repositories()[0].endpoint().len(), 399);
    let event = bound.invalidation(&invalidation(&welcome, &catalog)).unwrap();
    assert_eq!(event.endpoint(), bound.repositories()[0].endpoint());
    let encodings = [serde_json::to_vec(&bound).unwrap(), serde_json::to_vec(&event).unwrap()];
    assert_eq!(encodings.len(), 2);
    for encoded in encodings {
        assert!(!encoded.is_empty());
        assert!(encoded.len() < 4096);
    }
    let oversized = [
        RemoteSessionId::try_from("s".repeat(129)).is_err(),
        RemoteIncarnationId::try_from("i".repeat(129)).is_err(),
        RemoteGrantId::try_from("g".repeat(129)).is_err(),
    ];
    assert_eq!(oversized.len(), 3);
    assert!(oversized.into_iter().all(|refused| refused));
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
            RemoteConnectError::AppArmorProfileUnavailable { profile: "gitvane" },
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
    fn exported<T: specta::Type>() {}
    exported::<RemoteConnectFailure>();
}

#[test]
fn every_cleanup_producer_preserves_the_primary_failure_in_the_public_payload() {
    use RemoteConnectFailureCode as Code;
    use RemoteConnectFailurePhase as PublicPhase;
    let cases = [
        (
            "ssh_connect",
            RemoteConnectError::HostKeyChanged { phase: RemoteConnectPhase::Capability },
            Code::HostKeyChanged,
            PublicPhase::Capability,
        ),
        (
            "ssh_staging",
            RemoteConnectError::AuthenticationRefused { phase: RemoteConnectPhase::Upload },
            Code::AuthenticationRefused,
            PublicPhase::Upload,
        ),
        (
            "ssh_launcher",
            RemoteConnectError::Exited { phase: RemoteConnectPhase::Launch, code: Some(255) },
            Code::ProcessExited,
            PublicPhase::Launch,
        ),
        (
            "ssh_bootstrap",
            RemoteConnectError::Timeout {
                phase: RemoteConnectPhase::Preparation,
                budget: TIMEOUT_BUDGET,
            },
            Code::TimedOut,
            PublicPhase::Preparation,
        ),
        (
            "ssh_tunnel",
            RemoteConnectError::HostKeyUnverified { phase: RemoteConnectPhase::Launch },
            Code::HostKeyUnverified,
            PublicPhase::Launch,
        ),
        (
            "remote_connections",
            RemoteConnectError::InvalidCatalog,
            Code::InvalidCatalog,
            PublicPhase::Catalog,
        ),
    ];
    assert_eq!(cases.len(), 6);
    for (producer, primary, expected_code, expected_phase) in cases {
        let error = RemoteConnectError::CleanupFailed {
            primary: Box::new(primary),
            cleanup: Box::new(RemoteConnectError::StagingCleanup {
                path: "/home/fixture/.gitvane-stage-abc".to_owned(),
                source: Box::new(RemoteConnectError::Timeout {
                    phase: RemoteConnectPhase::Shutdown,
                    budget: TIMEOUT_BUDGET,
                }),
            }),
        };
        let failure = RemoteConnectFailure::from_error(&error);
        assert_eq!(failure.code(), expected_code, "{producer}");
        assert_eq!(failure.phase(), Some(expected_phase), "{producer}");
        assert_eq!(failure.cleanup_code(), Some(Code::TimedOut), "{producer}");
        assert_eq!(failure.staging_path(), Some("/home/fixture/.gitvane-stage-abc"));
        let wire = serde_json::to_value(failure).unwrap();
        assert_eq!(wire["code"], serde_json::to_value(expected_code).unwrap());
        assert_eq!(wire["cleanupCode"], "timedOut");
        assert_eq!(wire["stagingPath"], "/home/fixture/.gitvane-stage-abc");
    }
}

#[test]
fn public_failure_phases_preserve_only_approved_enum_metadata() {
    let mut projected = Vec::new();
    for (internal, expected) in [
        (RemoteConnectPhase::Capability, RemoteConnectFailurePhase::Capability),
        (RemoteConnectPhase::Upload, RemoteConnectFailurePhase::Upload),
        (RemoteConnectPhase::Preparation, RemoteConnectFailurePhase::Preparation),
        (RemoteConnectPhase::Launch, RemoteConnectFailurePhase::Launch),
        (RemoteConnectPhase::Tunnel, RemoteConnectFailurePhase::Tunnel),
        (RemoteConnectPhase::Authentication, RemoteConnectFailurePhase::Authentication),
        (RemoteConnectPhase::Catalog, RemoteConnectFailurePhase::Catalog),
        (RemoteConnectPhase::Shutdown, RemoteConnectFailurePhase::Shutdown),
    ] {
        let error = RemoteConnectError::Timeout { phase: internal, budget: TIMEOUT_BUDGET };
        let public = RemoteConnectFailure::from_error(&error);
        assert_eq!(public.phase(), Some(expected));
        assert_eq!(public.code(), RemoteConnectFailureCode::TimedOut);
        projected.push(public);
    }
    assert!(!projected.is_empty());
}

#[test]
fn diagnosed_failures_carry_host_elapsed_and_budget_through_every_wrapper() {
    use RemoteConnectFailureCode as Code;
    use RemoteConnectFailurePhase as PublicPhase;
    const HOST: &str = "build-host";
    const ELAPSED_MS: u64 = 30_017;
    const BUDGET_MS: u64 = 30_000;
    let diagnostics =
        |budget: Option<std::time::Duration>| shared_errors::RemoteConnectDiagnostics {
            host: HOST.to_owned(),
            elapsed: std::time::Duration::from_millis(ELAPSED_MS),
            budget,
        };
    let budget = Some(std::time::Duration::from_millis(BUDGET_MS));
    let cases = [
        (
            RemoteConnectError::Timeout {
                phase: RemoteConnectPhase::Tunnel,
                budget: TIMEOUT_BUDGET,
            }
            .diagnosed(diagnostics(budget)),
            Code::TimedOut,
            PublicPhase::Tunnel,
            budget,
        ),
        (
            RemoteConnectError::Tunnel(shared_errors::SshTunnelError::StartTimeout)
                .diagnosed(diagnostics(budget)),
            Code::TimedOut,
            PublicPhase::Tunnel,
            budget,
        ),
        (
            RemoteConnectError::Timeout {
                phase: RemoteConnectPhase::Capability,
                budget: TIMEOUT_BUDGET,
            }
            .diagnosed(diagnostics(None)),
            Code::TimedOut,
            PublicPhase::Capability,
            None,
        ),
        (
            RemoteConnectError::CleanupFailed {
                primary: Box::new(
                    RemoteConnectError::Timeout {
                        phase: RemoteConnectPhase::Authentication,
                        budget: TIMEOUT_BUDGET,
                    }
                    .diagnosed(diagnostics(budget)),
                ),
                cleanup: Box::new(RemoteConnectError::StagingCleanup {
                    path: "/home/fixture/.gitvane-stage-abc".to_owned(),
                    source: Box::new(RemoteConnectError::Timeout {
                        phase: RemoteConnectPhase::Shutdown,
                        budget: TIMEOUT_BUDGET,
                    }),
                }),
            },
            Code::TimedOut,
            PublicPhase::Authentication,
            budget,
        ),
    ];
    assert_eq!(cases.len(), 4);
    for (error, code, phase, expected_budget) in cases {
        assert!(error.is_timeout());
        let failure = RemoteConnectFailure::from_error(&error);
        assert_eq!(failure.code(), code);
        assert_eq!(failure.phase(), Some(phase));
        assert_eq!(failure.host(), Some(HOST));
        assert_eq!(failure.elapsed_ms(), Some(ELAPSED_MS));
        assert_eq!(failure.budget_ms(), expected_budget.map(|_| BUDGET_MS));
        let wire = serde_json::to_value(&failure).unwrap();
        assert_eq!(wire["host"], HOST);
        assert_eq!(wire["elapsedMs"], ELAPSED_MS);
        assert_eq!(wire["schemaVersion"], REMOTE_CONNECT_FAILURE_SCHEMA_VERSION);
    }
}

#[test]
fn incompatible_artifact_failure_names_the_target_and_protocol_mismatch() {
    const TARGET: &str = "x86_64-unknown-linux-musl";
    let found = REMOTE_PROTOCOL_VERSION - 1;
    let with_mismatch = RemoteConnectFailure::from_error(&RemoteConnectError::Protocol(
        shared_errors::Error::RemoteDaemonArtifactIncompatible {
            target: TARGET.to_owned(),
            protocol_mismatch: Some(shared_errors::DaemonArtifactProtocolMismatch {
                found,
                expected: REMOTE_PROTOCOL_VERSION,
            }),
        },
    ));
    assert_eq!(with_mismatch.code(), RemoteConnectFailureCode::ArtifactIncompatible);
    assert_eq!(with_mismatch.artifact_target(), Some(TARGET));
    assert_eq!(with_mismatch.server_version(), Some(found));
    assert_eq!(with_mismatch.client_version(), Some(REMOTE_PROTOCOL_VERSION));
    let value = serde_json::to_value(&with_mismatch).unwrap();
    assert_eq!(value["code"], "artifactIncompatible");
    assert_eq!(value["artifactTarget"], TARGET);
    assert_eq!(value["serverVersion"], serde_json::json!(found));
    assert_eq!(value["clientVersion"], serde_json::json!(REMOTE_PROTOCOL_VERSION));

    let without_mismatch = RemoteConnectFailure::from_error(&RemoteConnectError::Protocol(
        shared_errors::Error::RemoteDaemonArtifactIncompatible {
            target: TARGET.to_owned(),
            protocol_mismatch: None,
        },
    ));
    assert_eq!(without_mismatch.code(), RemoteConnectFailureCode::ArtifactIncompatible);
    assert_eq!(without_mismatch.artifact_target(), Some(TARGET));
    assert_eq!(without_mismatch.server_version(), None);
    assert_eq!(without_mismatch.client_version(), None);
}

#[test]
fn missing_artifact_failure_stays_distinct_from_incompatible() {
    let missing = RemoteConnectFailure::from_error(&RemoteConnectError::Protocol(
        shared_errors::Error::RemoteDaemonArtifactUnavailable { search: Default::default() },
    ));
    assert_eq!(missing.code(), RemoteConnectFailureCode::ArtifactUnavailable);
    assert_ne!(missing.code(), RemoteConnectFailureCode::ArtifactIncompatible);
    assert_eq!(missing.artifact_target(), None);
    let value = serde_json::to_value(&missing).unwrap();
    assert!(value.get("artifactTarget").is_none());
}

#[test]
fn staging_job_registration_event_carries_the_live_job_for_the_bound_endpoint() {
    let (welcome, catalog) = catalog();
    let connected =
        RemoteConnectionCatalog::from_authenticated(&welcome, &catalog, &text("0.1.0")).unwrap();
    let live = shared_types::JobId {
        query_key: connected.resource_staging_job().query_key.clone(),
        sequence: connected.resource_staging_job().sequence + 1,
    };
    let event = connected.staging_job_registered(live.clone()).unwrap();
    assert_eq!(event.endpoint(), connected.repositories()[0].endpoint());
    assert!(matches!(
        event.event(),
        RemoteRepositoryEventKind::StagingJobRegistered { job } if *job == live
    ));
    let wire = serde_json::to_value(event).unwrap();
    assert_eq!(wire["event"]["type"], "stagingJobRegistered");
    assert_eq!(wire["event"]["job"]["sequence"], live.sequence);
    assert_ne!(live, *connected.resource_staging_job());
}

#[test]
fn duration_ms_reports_whole_milliseconds_and_saturates() {
    const SECONDS: u64 = 3;
    const SUBSECOND_MS: u32 = 456;
    let duration = std::time::Duration::new(SECONDS, SUBSECOND_MS * 1_000_000);
    assert_eq!(duration_ms(duration), SECONDS * 1_000 + u64::from(SUBSECOND_MS));
    assert_eq!(duration_ms(std::time::Duration::MAX), u64::MAX);
}
