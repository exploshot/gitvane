use shared_types::remote_protocol::{
    ClientHello, HandshakeNonce, JsonRpcVersion, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES,
    ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId, RemoteSessionId,
    RequestId, RpcMethod, RpcRequest, RpcResponse, RpcSuccess, ServerWelcome,
};
use shared_types::{
    CommitNode, CommitRange, HistoryIndexStatus, MessageAvailability, MessageInsights,
    MessageUnavailableReason, MessageWarning, Signature, TicketPosition,
};
use workspace_runtime::reads::{ReadOperation, ReadResult};
use workspace_runtime::remote_codec::ProtocolBinding;
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

#[test]
fn message_insights_contract_rejects_unavailable_with_a_sample() {
    let request = ReadOperation::MessageInsights { message: None };
    let report = MessageInsights::unavailable(MessageUnavailableReason::Repository);
    assert!(ReadResult::MessageInsights(report.clone()).validate_indexed_history(&request).is_ok());
    let mut invalid = report;
    invalid.sampled_commits = 1;
    assert!(ReadResult::MessageInsights(invalid).validate_indexed_history(&request).is_err());
}

#[test]
fn message_insights_contract_rejects_no_history_with_convention_statistics() {
    let request = ReadOperation::MessageInsights { message: None };
    let mut report = MessageInsights::unavailable(MessageUnavailableReason::Repository);
    report.availability = MessageAvailability::NoHistory;
    report.unavailable_reason = None;
    report.history_complete = true;
    assert!(ReadResult::MessageInsights(report.clone()).validate_indexed_history(&request).is_ok());
    let mut invalid_percent = report.clone();
    invalid_percent.conventional_percent = 100;
    assert!(
        ReadResult::MessageInsights(invalid_percent).validate_indexed_history(&request).is_err()
    );
    report.conventional = true;
    assert!(ReadResult::MessageInsights(report).validate_indexed_history(&request).is_err());
}

#[test]
fn message_insights_contract_rejects_indexing_with_convention_statistics() {
    let request = ReadOperation::MessageInsights { message: None };
    let mut report = MessageInsights::unavailable(MessageUnavailableReason::Repository);
    report.availability = MessageAvailability::Indexing;
    report.unavailable_reason = None;
    assert!(ReadResult::MessageInsights(report.clone()).validate_indexed_history(&request).is_ok());
    let mut invalid_percent = report.clone();
    invalid_percent.conventional_percent = 100;
    assert!(
        ReadResult::MessageInsights(invalid_percent).validate_indexed_history(&request).is_err()
    );
    report.conventional = true;
    assert!(ReadResult::MessageInsights(report).validate_indexed_history(&request).is_err());
}

#[test]
fn message_insights_contract_rejects_malformed_remote_suggestions() {
    let request = ReadOperation::MessageInsights { message: None };
    let mut report = MessageInsights::unavailable(MessageUnavailableReason::Repository);
    report.availability = shared_types::MessageAvailability::Available;
    report.unavailable_reason = None;
    report.history_complete = true;
    report.sampled_commits = 1;
    report.conventional_percent = 100;
    report.conventional = true;
    report.scopes = vec!["editor".to_owned()];
    report.subject_lengths = vec![20];
    report.subject_limit = Some(50);
    let malformed = [
        (Some("feat\nInjected"), None),
        (Some("feat"), Some("editor\nInjected")),
        (Some("feat: evil"), None),
    ];
    assert!(!malformed.is_empty());
    for (suggested_type, suggested_scope) in malformed {
        let mut invalid = report.clone();
        invalid.suggested_type = suggested_type.map(str::to_owned);
        invalid.suggested_scope = suggested_scope.map(str::to_owned);
        assert!(ReadResult::MessageInsights(invalid).validate_indexed_history(&request).is_err());
    }
    report.suggested_type = Some("feat".to_owned());
    report.suggested_scope = Some("editor".to_owned());
    assert!(ReadResult::MessageInsights(report).validate_indexed_history(&request).is_ok());
}

#[test]
fn message_insights_remote_request_rejects_remote_warnings_and_derives_local_guidance() {
    let request =
        ReadOperation::MessageInsights { message: Some("[NGG-1693] plain subject".to_owned()) };
    let remote_request = request.remote_history_request().unwrap();
    assert!(matches!(remote_request, ReadOperation::MessageInsights { message: None }));
    let mut report = MessageInsights::unavailable(MessageUnavailableReason::Repository);
    report.availability = MessageAvailability::Available;
    report.unavailable_reason = None;
    report.history_complete = true;
    report.sampled_commits = 1;
    report.conventional_percent = 100;
    report.conventional = true;
    report.ticket_keys = vec!["NGG".to_owned()];
    report.ticket_position = Some(TicketPosition::Prefix);
    report.subject_lengths = vec![20];
    report.subject_limit = Some(50);
    report.suggested_type = Some("feat".to_owned());
    let mut poisoned = report.clone();
    poisoned.warnings.push(MessageWarning::ExpectedTicketSuffix);
    assert!(
        ReadResult::MessageInsights(poisoned.clone())
            .validate_indexed_history(&remote_request)
            .is_err()
    );
    assert!(ReadResult::MessageInsights(poisoned).settle_remote_history(&request).is_err());
    let settled = ReadResult::MessageInsights(report.clone())
        .settle_remote_history(&request)
        .unwrap()
        .into_message_insights()
        .unwrap();
    assert!(settled.warnings.len() > 0);
    assert_eq!(settled.warnings, vec![MessageWarning::ExpectedConventional]);
    assert_eq!(settled.suggested_type.as_deref(), Some("feat"));
    let typed = ReadOperation::MessageInsights {
        message: Some("[NGG-1693]: fix(editor): keep draft".to_owned()),
    };
    let settled = ReadResult::MessageInsights(report)
        .settle_remote_history(&typed)
        .unwrap()
        .into_message_insights()
        .unwrap();
    assert!(settled.sampled_commits > 0);
    assert!(settled.warnings.is_empty());
    assert_eq!(settled.suggested_type, None);
}

#[test]
fn remote_message_insights_wire_derives_sample_fields_and_local_warning() {
    const DERIVED_FIELDS: [&str; 5] =
        ["availability", "sampledCommits", "conventional", "subjectLimit", "warnings"];
    const WIRE_FIELDS: usize = 9;
    let mut report = MessageInsights::unavailable(MessageUnavailableReason::Repository);
    report.availability = MessageAvailability::Available;
    report.unavailable_reason = None;
    report.history_complete = true;
    report.sampled_commits = 1;
    report.conventional_percent = 100;
    report.conventional = true;
    report.subject_lengths = vec![20];
    report.subject_limit = Some(50);
    let wire = serde_json::to_value(ReadResult::MessageInsights(report)).unwrap();
    let data = wire["data"].as_object().unwrap();
    assert_eq!(data.len(), WIRE_FIELDS);
    assert!(!DERIVED_FIELDS.is_empty());
    for field in DERIVED_FIELDS {
        assert!(data.get(field).is_none(), "{field}");
        let mut forged = wire.clone();
        forged["data"][field] = serde_json::json!(usize::MAX);
        assert!(serde_json::from_value::<ReadResult>(forged).is_err(), "{field}");
    }
    let decoded: ReadResult = serde_json::from_value(wire).unwrap();
    let request = ReadOperation::MessageInsights { message: Some("x".repeat(51)) };
    let settled = decoded.settle_remote_history(&request).unwrap().into_message_insights().unwrap();
    assert_eq!(settled.availability, MessageAvailability::Available);
    assert_eq!(settled.sampled_commits, 1);
    assert_eq!(settled.subject_limit, Some(50));
    assert!(settled.conventional);
    assert!(!settled.warnings.is_empty());
    assert!(settled.warnings.contains(&MessageWarning::SubjectTooLong));
}

#[test]
fn remote_message_insights_wire_derives_empty_availability() {
    let mut reports = Vec::new();
    let unavailable = MessageInsights::unavailable(MessageUnavailableReason::Repository);
    reports.push((unavailable.clone(), MessageAvailability::Unavailable));
    let mut indexing = unavailable;
    indexing.unavailable_reason = None;
    indexing.availability = MessageAvailability::Indexing;
    reports.push((indexing.clone(), MessageAvailability::Indexing));
    let mut no_history = indexing;
    no_history.history_complete = true;
    no_history.availability = MessageAvailability::NoHistory;
    reports.push((no_history, MessageAvailability::NoHistory));
    assert_eq!(reports.len(), 3);
    for (report, expected) in reports {
        let wire = serde_json::to_value(ReadResult::MessageInsights(report)).unwrap();
        let decoded: ReadResult = serde_json::from_value(wire).unwrap();
        let settled = decoded
            .settle_remote_history(&ReadOperation::MessageInsights { message: None })
            .unwrap()
            .into_message_insights()
            .unwrap();
        assert_eq!(settled.availability, expected);
        assert_eq!(settled.subject_limit, None);
        assert_eq!(settled.sampled_commits, 0);
    }
}

#[test]
fn message_insights_contract_rejects_malformed_sample_labels() {
    let mut report = MessageInsights::unavailable(MessageUnavailableReason::Repository);
    report.availability = MessageAvailability::Available;
    report.unavailable_reason = None;
    report.history_complete = true;
    report.sampled_commits = 1;
    report.subject_lengths = vec![20];
    report.subject_limit = Some(50);
    let request = ReadOperation::MessageInsights { message: None };
    let labels: [(&str, fn(&mut MessageInsights)); 6] = [
        ("scope_control", |value| value.scopes.push("editor\nInjected".to_owned())),
        ("scope_duplicate", |value| value.scopes = vec!["editor".to_owned(); 2]),
        ("scope_unsorted", |value| value.scopes = vec!["z".to_owned(), "a".to_owned()]),
        ("ticket_control", |value| value.ticket_keys.push("NGG\nInjected".to_owned())),
        ("ticket_duplicate", |value| value.ticket_keys = vec!["NGG".to_owned(); 2]),
        ("ticket_unsorted", |value| value.ticket_keys = vec!["ZZ".to_owned(), "AA".to_owned()]),
    ];
    assert!(!labels.is_empty());
    for (name, mutate) in labels {
        let mut invalid = report.clone();
        mutate(&mut invalid);
        assert!(
            ReadResult::MessageInsights(invalid).validate_indexed_history(&request).is_err(),
            "{name}"
        );
    }
}

#[test]
fn message_insights_contract_rejects_inconsistent_report_relationships() {
    const EXPECTED_BASELINES: usize = 5;
    const EXPECTED_EMPTY_STATES: usize = 3;
    const EXPECTED_EMPTY_MUTATIONS: usize = 11;
    const EXPECTED_SPECIAL_CASES: usize = 16;
    let request = ReadOperation::MessageInsights { message: None };
    let unavailable = MessageInsights::unavailable(MessageUnavailableReason::Repository);
    let mut no_history = unavailable.clone();
    no_history.availability = MessageAvailability::NoHistory;
    no_history.unavailable_reason = None;
    no_history.history_complete = true;
    let mut indexing = no_history.clone();
    indexing.availability = MessageAvailability::Indexing;
    indexing.history_complete = false;
    let mut conventional = no_history.clone();
    conventional.availability = MessageAvailability::Available;
    conventional.sampled_commits = 1;
    conventional.conventional_percent = 100;
    conventional.conventional = true;
    conventional.scopes = vec!["editor".to_owned()];
    conventional.ticket_keys = vec!["NGG".to_owned()];
    conventional.ticket_position = Some(TicketPosition::Prefix);
    conventional.subject_lengths = vec![20];
    conventional.subject_limit = Some(50);
    conventional.suggested_type = Some("feat".to_owned());
    conventional.suggested_scope = Some("editor".to_owned());
    let mut free_form = conventional.clone();
    free_form.conventional_percent = 0;
    free_form.conventional = false;
    free_form.scopes.clear();
    free_form.suggested_type = None;
    free_form.suggested_scope = None;
    let baselines = [&unavailable, &no_history, &indexing, &conventional, &free_form];
    assert_eq!(baselines.len(), EXPECTED_BASELINES);
    for report in baselines {
        assert!(
            ReadResult::MessageInsights((*report).clone())
                .validate_indexed_history(&request)
                .is_ok(),
            "baseline {:?}",
            report.availability
        );
    }
    let empty_states =
        [(&unavailable, "unavailable"), (&no_history, "no_history"), (&indexing, "indexing")];
    assert_eq!(empty_states.len(), EXPECTED_EMPTY_STATES);
    let empty_mutations: &[(&str, fn(&mut MessageInsights))] = &[
        ("scopes", |report| report.scopes.push("editor".to_owned())),
        ("ticket_keys", |report| report.ticket_keys.push("NGG".to_owned())),
        ("ticket_position", |report| report.ticket_position = Some(TicketPosition::Prefix)),
        ("subject_limit", |report| report.subject_limit = Some(50)),
        ("suggested_type", |report| report.suggested_type = Some("feat".to_owned())),
        ("suggested_scope", |report| report.suggested_scope = Some("editor".to_owned())),
        ("warnings", |report| report.warnings.push(MessageWarning::ExpectedConventional)),
        ("conventional_percent", |report| report.conventional_percent = 100),
        ("conventional", |report| report.conventional = true),
        ("sampled_commits", |report| {
            report.sampled_commits = 1;
            report.subject_lengths.push(20);
        }),
        ("subject_lengths", |report| report.subject_lengths.push(20)),
    ];
    assert_eq!(empty_mutations.len(), EXPECTED_EMPTY_MUTATIONS);
    let mut invalid: Vec<(String, MessageInsights)> = Vec::new();
    for (baseline, state) in empty_states {
        for (field, mutate) in empty_mutations {
            let mut report = (*baseline).clone();
            mutate(&mut report);
            invalid.push((format!("{state}/{field}"), report));
        }
    }
    let changed = |baseline: &MessageInsights, mutate: fn(&mut MessageInsights)| {
        let mut report = (*baseline).clone();
        mutate(&mut report);
        report
    };
    let special = [
        (
            "free_form/type",
            changed(&free_form, |report| report.suggested_type = Some("feat".to_owned())),
        ),
        (
            "free_form/scope",
            changed(&free_form, |report| {
                report.scopes.push("editor".to_owned());
                report.suggested_scope = Some("editor".to_owned());
            }),
        ),
        ("free_form/percent", changed(&free_form, |report| report.conventional_percent = 100)),
        (
            "conventional/percent",
            changed(&conventional, |report| {
                report.conventional_percent = 0;
                report.suggested_type = None;
                report.suggested_scope = None;
            }),
        ),
        (
            "conventional/unknown_scope",
            changed(&conventional, |report| report.suggested_scope = Some("other".to_owned())),
        ),
        (
            "conventional/ticket_position",
            changed(&conventional, |report| report.ticket_keys.clear()),
        ),
        (
            "available/reason",
            changed(&conventional, |report| {
                report.unavailable_reason = Some(MessageUnavailableReason::Repository)
            }),
        ),
        ("available/subject_limit", changed(&conventional, |report| report.subject_limit = None)),
        (
            "available/oversized_subject_limit",
            changed(&conventional, |report| report.subject_limit = Some(usize::MAX)),
        ),
        (
            "available/empty",
            changed(&conventional, |report| {
                report.sampled_commits = 0;
                report.subject_lengths.clear();
            }),
        ),
        ("indexing/complete", changed(&indexing, |report| report.history_complete = true)),
        (
            "indexing/reason",
            changed(&indexing, |report| {
                report.unavailable_reason = Some(MessageUnavailableReason::Repository)
            }),
        ),
        ("no_history/incomplete", changed(&no_history, |report| report.history_complete = false)),
        (
            "no_history/reason",
            changed(&no_history, |report| {
                report.unavailable_reason = Some(MessageUnavailableReason::Repository)
            }),
        ),
        ("unavailable/complete", changed(&unavailable, |report| report.history_complete = true)),
        ("unavailable/reason", changed(&unavailable, |report| report.unavailable_reason = None)),
    ];
    assert_eq!(special.len(), EXPECTED_SPECIAL_CASES);
    let expected_invalid = empty_states.len() * empty_mutations.len() + special.len();
    invalid.extend(special.into_iter().map(|(name, report)| (name.to_owned(), report)));
    assert_eq!(invalid.len(), expected_invalid);
    for (name, report) in invalid {
        assert!(
            ReadResult::MessageInsights(report).validate_indexed_history(&request).is_err(),
            "{name}"
        );
    }
}

fn welcome() -> (ClientHello, ServerWelcome) {
    let nonce = HandshakeNonce::try_from("history-nonce-fixture".to_owned()).unwrap();
    (
        ClientHello {
            protocol_version: REMOTE_PROTOCOL_VERSION,
            client_nonce: nonce.clone(),
            client_version: ProtocolText::try_from("fixture".to_owned()).unwrap(),
        },
        ServerWelcome {
            protocol_version: REMOTE_PROTOCOL_VERSION,
            client_nonce: nonce,
            session_id: RemoteSessionId::try_from("history-session-fixture".to_owned()).unwrap(),
            incarnation: RemoteIncarnationId::try_from("history-incarnation-fixture".to_owned())
                .unwrap(),
            daemon_version: ProtocolText::try_from("fixture".to_owned()).unwrap(),
            request_bytes: MAX_REQUEST_BYTES,
            response_bytes: MAX_RESPONSE_BYTES,
        },
    )
}
fn request(operation: ReadOperation) -> RpcRequest<RepositoryOperation> {
    let (_, welcome) = welcome();
    RpcRequest {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: welcome.session_id,
        incarnation: welcome.incarnation,
        id: RequestId::new(u64::MAX).unwrap(),
        grant_id: RemoteGrantId::try_from("history-grant-fixture".to_owned()).unwrap(),
        method: RpcMethod::RepositoryRead,
        params: RepositoryOperation::Read(operation),
    }
}
fn node(number: u32) -> CommitNode {
    let signature = Signature {
        name: "Fixture".into(),
        email: "fixture@example.test".into(),
        timestamp: 1,
        offset_minutes: 0,
    };
    CommitNode {
        sha: format!("{number:040x}"),
        parents: vec![],
        author: signature.clone(),
        committer: signature,
        summary: format!("commit {number}"),
        body: None,
    }
}
fn cases() -> Vec<(ReadOperation, ReadResult)> {
    let status = HistoryIndexStatus {
        snapshot: "snapshot".into(),
        indexed_count: 2,
        is_complete: true,
        total_count: Some(2),
    };
    vec![
        (
            ReadOperation::CommitIndexStatus { seed_filter: None, retry_failed: false },
            ReadResult::CommitIndexStatus(status.clone()),
        ),
        (
            ReadOperation::CommitIndexProgress { snapshot: "snapshot".into() },
            ReadResult::CommitIndexProgress(status),
        ),
        (
            ReadOperation::CommitRange {
                snapshot: "snapshot".into(),
                start: 0,
                count: 2,
                pinned_sha: None,
            },
            ReadResult::CommitRange(CommitRange {
                snapshot: "snapshot".into(),
                start: 0,
                nodes: vec![node(1), node(2)],
                layout: git_engine::layout_commits(&[node(1), node(2)], None),
                indexed_count: 2,
                is_complete: true,
                layout_pending: false,
            }),
        ),
        (
            ReadOperation::CommitPosition { snapshot: "snapshot".into(), sha: node(2).sha },
            ReadResult::CommitPosition(Some(1)),
        ),
    ]
}

#[test]
fn commit_index_status_accepts_canonical_commit_seed() {
    let oid = node(2).sha;
    let request = ReadOperation::CommitIndexStatus {
        seed_filter: Some(shared_types::GraphSeedFilter {
            hidden_refs: Vec::new(),
            solo_ref: Some(oid.clone()),
        }),
        retry_failed: false,
    };
    assert_eq!(oid.len(), 40);
    request.validate_indexed_history().unwrap();
    let short = ReadOperation::CommitIndexStatus {
        seed_filter: Some(shared_types::GraphSeedFilter {
            hidden_refs: Vec::new(),
            solo_ref: Some(oid[..8].to_owned()),
        }),
        retry_failed: false,
    };
    assert!(short.validate_indexed_history().is_err());
}
#[test]
fn four_index_operations_round_trip_with_real_populated_payloads_and_decimal_envelope_ids() {
    let (hello, welcome) = welcome();
    let codec = ProtocolBinding::from_welcome(&hello, &welcome).unwrap();
    let mut names = std::collections::BTreeSet::new();
    let mut observed = Vec::new();
    for (operation, result) in cases() {
        operation.validate_indexed_history().unwrap();
        assert_eq!(
            shared_types::remote_protocol::RpcOperation::method(&operation),
            RpcMethod::RepositoryRead
        );
        result.validate_indexed_history(&operation).unwrap();
        names.insert(operation.command_name());
        let request = request(operation);
        let bytes = codec.encode_request(&request).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["id"], u64::MAX.to_string());
        assert!(json["params"]["request"]["parameters"].get("repoPath").is_none());
        let decoded = codec.decode_request::<RepositoryOperation>(&bytes).unwrap();
        let RepositoryOperation::Read(decoded_operation) = decoded.params else {
            panic!("expected read")
        };
        decoded_operation.validate_indexed_history().unwrap();
        let response = RpcResponse::Success(RpcSuccess {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            session_id: request.session_id.clone(),
            incarnation: request.incarnation.clone(),
            id: request.id,
            grant_id: request.grant_id.clone(),
            result: RepositoryResult::Read(result),
        });
        let encoded = codec.encode_response(&response, &request).unwrap();
        let RpcResponse::Success(decoded_response) =
            codec.decode_response::<RepositoryResult, _>(&encoded, &request).unwrap()
        else {
            panic!("expected success")
        };
        let RepositoryResult::Read(decoded_result) = decoded_response.result else {
            panic!("expected read result")
        };
        decoded_result.validate_indexed_history(&decoded_operation).unwrap();
        match decoded_result {
            ReadResult::CommitRange(range) => assert_eq!(
                range.nodes.iter().map(|node| node.sha.clone()).collect::<Vec<_>>(),
                vec![node(1).sha, node(2).sha]
            ),
            ReadResult::CommitIndexStatus(status) | ReadResult::CommitIndexProgress(status) => {
                assert_eq!(status.total_count, Some(2))
            }
            ReadResult::CommitPosition(position) => assert_eq!(position, Some(1)),
            _ => panic!("unexpected operation"),
        }
        observed.push(decoded_operation.command_name());
    }
    assert_eq!(observed.len(), 4);
    assert_eq!(
        names,
        std::collections::BTreeSet::from([
            "get_commit_index_status",
            "get_commit_index_progress",
            "get_commit_range",
            "get_commit_position"
        ])
    );
    let pairs = cases();
    let mismatches: Vec<_> = pairs
        .iter()
        .enumerate()
        .flat_map(|(i, (operation, _))| {
            pairs
                .iter()
                .enumerate()
                .filter(move |(j, _)| *j != i)
                .map(move |(_, (_, result))| result.validate_indexed_history(operation))
        })
        .collect();
    assert_eq!(mismatches.len(), 12);
    assert!(mismatches.iter().all(Result::is_err));
}
#[test]
fn indexed_request_limits_and_unknown_or_duplicate_fields_are_refused() {
    let raw = [
        r#"{"operation":"commitRange","parameters":{"snapshot":"snapshot","start":0,"count":0}}"#,
        r#"{"operation":"commitRange","parameters":{"snapshot":"snapshot","start":0,"count":5001}}"#,
        r#"{"operation":"commitRange","parameters":{"snapshot":"snapshot","start":18446744073709551615,"count":1}}"#,
        r#"{"operation":"commitIndexProgress","parameters":{"snapshot":""}}"#,
        r#"{"operation":"commitPosition","parameters":{"snapshot":"snapshot","sha":"nope"}}"#,
        r#"{"operation":"commitRange","parameters":{"snapshot":"snapshot","start":0,"count":1,"repoPath":"/private/repo"}}"#,
        r#"{"operation":"commitRange","parameters":{"snapshot":"snapshot","start":0,"count":1,"count":2}}"#,
    ];
    let observed: Vec<_> = raw
        .iter()
        .map(|json| match serde_json::from_str::<ReadOperation>(json) {
            Ok(operation) => operation.validate_indexed_history().is_err(),
            Err(_) => true,
        })
        .collect();
    assert_eq!(observed.len(), 7);
    assert!(observed.iter().all(|refused| *refused));
    for snapshot in ["x".repeat(1024), "é".repeat(512)] {
        ReadOperation::CommitRange {
            snapshot,
            start: u64::MAX - 5000,
            count: 5000,
            pinned_sha: None,
        }
        .validate_indexed_history()
        .unwrap();
    }
    assert!(
        ReadOperation::CommitIndexProgress { snapshot: "é".repeat(513) }
            .validate_indexed_history()
            .is_err()
    );
    let filter = shared_types::GraphSeedFilter {
        hidden_refs: vec!["refs/heads/main".into(); 10_001],
        solo_ref: None,
    };
    assert!(
        ReadOperation::CommitIndexStatus { seed_filter: Some(filter), retry_failed: false }
            .validate_indexed_history()
            .is_err()
    );
}
#[test]
fn result_invariants_refuse_mismatched_snapshot_empty_covered_range_and_false_completion() {
    let requests = cases();
    let bad = [
        (
            requests[0].0.clone(),
            ReadResult::CommitIndexStatus(HistoryIndexStatus {
                snapshot: "snapshot".into(),
                indexed_count: 2,
                is_complete: true,
                total_count: None,
            }),
        ),
        (
            requests[1].0.clone(),
            ReadResult::CommitIndexProgress(HistoryIndexStatus {
                snapshot: "different".into(),
                indexed_count: 2,
                is_complete: false,
                total_count: Some(1),
            }),
        ),
        (
            requests[2].0.clone(),
            ReadResult::CommitRange(CommitRange {
                snapshot: "snapshot".into(),
                start: 0,
                nodes: vec![],
                layout: vec![],
                indexed_count: 2,
                is_complete: true,
                layout_pending: false,
            }),
        ),
        (
            requests[2].0.clone(),
            ReadResult::CommitRange(CommitRange {
                snapshot: "snapshot".into(),
                start: 0,
                nodes: vec![node(1), node(1)],
                layout: vec![],
                indexed_count: 2,
                is_complete: true,
                layout_pending: false,
            }),
        ),
    ];
    let observed: Vec<_> =
        bad.iter().map(|(request, result)| result.validate_indexed_history(request)).collect();
    assert_eq!(observed.len(), 4);
    assert!(observed.iter().all(Result::is_err));
    let pending = ReadResult::CommitRange(CommitRange {
        snapshot: "snapshot".into(),
        start: 0,
        nodes: vec![],
        layout: vec![],
        indexed_count: 2,
        is_complete: false,
        layout_pending: true,
    });
    pending
        .validate_indexed_history(&ReadOperation::CommitRange {
            snapshot: "snapshot".into(),
            start: 0,
            count: 2,
            pinned_sha: Some(node(1).sha),
        })
        .expect("pending is a valid range state");
    let provisional = ReadResult::CommitRange(CommitRange {
        snapshot: "snapshot".into(),
        start: 0,
        nodes: vec![node(1), node(2)],
        layout: git_engine::layout_commits(&[node(1), node(2)], None),
        indexed_count: 2,
        is_complete: false,
        layout_pending: true,
    });
    provisional
        .validate_indexed_history(&ReadOperation::CommitRange {
            snapshot: "snapshot".into(),
            start: 0,
            count: 2,
            pinned_sha: Some(node(1).sha),
        })
        .expect("covered rows can still have provisional edges");
    let partial = ReadResult::CommitIndexStatus(HistoryIndexStatus {
        snapshot: "snapshot".into(),
        indexed_count: 1,
        is_complete: false,
        total_count: None,
    });
    partial.validate_indexed_history(&requests[0].0).unwrap();
    ReadResult::CommitPosition(None).validate_indexed_history(&requests[3].0).unwrap();
    let empty = ReadResult::CommitRange(CommitRange {
        snapshot: "snapshot".into(),
        start: 5,
        nodes: vec![],
        layout: vec![],
        indexed_count: 2,
        is_complete: false,
        layout_pending: false,
    });
    empty
        .validate_indexed_history(&ReadOperation::CommitRange {
            snapshot: "snapshot".into(),
            start: 5,
            count: 1,
            pinned_sha: None,
        })
        .unwrap();
    let (hello, mut welcome) = welcome();
    welcome.response_bytes = shared_types::remote_protocol::MIN_FRAME_BYTES;
    let codec = ProtocolBinding::from_welcome(&hello, &welcome).unwrap();
    let request = request(requests[2].0.clone());
    let mut large = node(1);
    large.body = Some("x".repeat(welcome.response_bytes));
    let response = RpcResponse::Success(RpcSuccess {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: request.session_id.clone(),
        incarnation: request.incarnation.clone(),
        id: request.id,
        grant_id: request.grant_id.clone(),
        result: ReadResult::CommitRange(CommitRange {
            snapshot: "snapshot".into(),
            start: 0,
            nodes: vec![large, node(2)],
            layout: vec![],
            indexed_count: 2,
            is_complete: true,
            layout_pending: false,
        }),
    });
    assert!(matches!(
        codec.encode_response(&response, &request),
        Err(shared_errors::Error::RemoteProtocol {
            reason: shared_errors::RemoteProtocolRefusal::FrameTooLarge
        })
    ));
}

#[test]
fn remote_range_rejects_forged_parent_rows_and_unrelated_edges() {
    let (request, result) = cases()
        .into_iter()
        .find(|(operation, _)| matches!(operation, ReadOperation::CommitRange { .. }))
        .expect("range case");
    let ReadResult::CommitRange(mut range) = result else { panic!("range result") };
    assert!(range.nodes.len() >= 2);
    let parent_sha = range.nodes[1].sha.clone();
    range.nodes[0].parents.push(parent_sha.clone());
    range.layout[0].edges.push(shared_types::GraphLayoutEdge {
        parent_sha,
        parent_lane: 0,
        parent_row: 99,
    });
    assert!(ReadResult::CommitRange(range.clone()).validate_indexed_history(&request).is_err());
    range.layout[0].edges[0].parent_row = 1;
    range.layout[0].edges[0].parent_sha = node(99).sha;
    assert!(ReadResult::CommitRange(range).validate_indexed_history(&request).is_err());
}

#[test]
fn indexed_range_accepts_canonical_sha256_pin_and_refuses_invalid_pin() {
    let valid = ReadOperation::CommitRange {
        snapshot: "snapshot".into(),
        start: 0,
        count: 1,
        pinned_sha: Some("a".repeat(64)),
    };
    valid.validate_indexed_history().expect("SHA-256 pin");
    let invalid = ReadOperation::CommitRange {
        snapshot: "snapshot".into(),
        start: 0,
        count: 1,
        pinned_sha: Some("g".repeat(64)),
    };
    assert!(invalid.validate_indexed_history().is_err());
}

#[test]
fn store_byte_limited_prefixes_validate_and_resume_without_losing_indexed_rows() {
    const POPULATION: u32 = 32;
    const RANGE_BYTES: usize = 16 * 1024 * 1024;
    let directory = tempfile::tempdir().unwrap();
    let database = store::open_or_create(&directory.path().join("index.redb")).unwrap();
    store::begin_commit_index(&database, "large", "snapshot").unwrap();
    let nodes: Vec<_> = (0..POPULATION)
        .map(|index| {
            let mut value = node(index + 1);
            value.body = Some("\"\\\n".repeat(100_000));
            value
        })
        .collect();
    let layout = git_engine::layout_commits(&nodes, None);
    store::append_indexed_commits(&database, "large", "snapshot", 0, &nodes, &layout, &[]).unwrap();
    store::finish_commit_index(&database, "large", "snapshot").unwrap();
    assert_eq!(layout.len(), nodes.len());
    let first = store::get_commit_range(&database, "large", "snapshot", 0, POPULATION).unwrap();
    assert!(!first.nodes.is_empty());
    assert!(first.nodes.len() < nodes.len());
    assert!(serde_json::to_vec(&first).unwrap().len() <= RANGE_BYTES);
    assert_eq!(first.indexed_count, u64::from(POPULATION));
    assert!(first.is_complete);
    let next = first.nodes.len() as u64;
    let first = ReadResult::CommitRange(first);
    first
        .validate_indexed_history(&ReadOperation::CommitRange {
            snapshot: "snapshot".into(),
            start: 0,
            count: POPULATION,
            pinned_sha: None,
        })
        .unwrap();
    let second = store::get_commit_range(&database, "large", "snapshot", next, POPULATION).unwrap();
    assert_eq!(second.start, next);
    assert_eq!(second.indexed_count, u64::from(POPULATION));
    assert!(second.is_complete);
    assert!(serde_json::to_vec(&second).unwrap().len() <= RANGE_BYTES);
    let second = ReadResult::CommitRange(second);
    second
        .validate_indexed_history(&ReadOperation::CommitRange {
            snapshot: "snapshot".into(),
            start: next,
            count: POPULATION,
            pinned_sha: None,
        })
        .unwrap();
    let actual: Vec<_> = first
        .into_commit_range()
        .unwrap()
        .nodes
        .into_iter()
        .chain(second.into_commit_range().unwrap().nodes)
        .collect();
    assert_eq!(actual.len(), POPULATION as usize);
    assert_eq!(
        actual.iter().map(|value| &value.sha).collect::<Vec<_>>(),
        nodes.iter().map(|value| &value.sha).collect::<Vec<_>>()
    );
    for (actual, expected) in actual.iter().zip(&nodes) {
        assert_eq!(actual.body, expected.body);
        assert_eq!(actual.summary, expected.summary);
    }
}
