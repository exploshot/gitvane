use shared_types::remote_protocol::{
    ClientHello, HandshakeNonce, JsonRpcVersion, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES,
    ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId, RemoteSessionId,
    RequestId, RpcMethod, RpcRequest, RpcResponse, RpcSuccess, ServerWelcome,
};
use shared_types::repository_insights::{
    ActivityDay, ActivityGrouping, ActivityPunch, ActivityQuery, ActivityVolume, RepositoryActivity,
};
use shared_types::{CommitNode, CommitRange, HistoryIndexStatus, Signature};
use workspace_runtime::branch_hygiene::{
    DEFAULT_FRESH_GRACE, DEFAULT_STALE_AFTER_DAYS, MAX_STALE_AFTER_DAYS, MIN_STALE_AFTER_DAYS,
};
use workspace_runtime::reads::{ReadOperation, ReadResult, RevealRead};
use workspace_runtime::remote_codec::ProtocolBinding;
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

#[test]
fn remote_message_sample_rejects_invalid_bounds() {
    use workspace_runtime::message_insights::{MessageInsightsSample, SAMPLE_LIMIT};

    const INVALID_SUBJECT_BYTES: usize = 16_385;
    const INVALID_STAGED_PATH_COUNT: usize = 10_001;
    const INVALID_STAGED_PATH_BYTES: usize = 4097;
    let request = ReadOperation::MessageInsightsSample {};
    let sample = MessageInsightsSample {
        bound: SAMPLE_LIMIT,
        history_complete: true,
        subjects: vec!["feat(editor): draft".to_owned()],
        staged_paths: vec!["src/editor/composer.rs".to_owned()],
    };
    assert!(
        ReadResult::MessageInsightsSample(sample.clone())
            .validate_indexed_history(&request)
            .is_ok()
    );
    let mut oversized = sample.clone();
    oversized.subjects = vec!["feat(editor): draft".to_owned(); SAMPLE_LIMIT as usize + 1];
    assert!(oversized.subjects.len() > SAMPLE_LIMIT as usize);
    assert!(
        ReadResult::MessageInsightsSample(oversized).validate_indexed_history(&request).is_err()
    );
    let mut false_bound = sample;
    false_bound.bound += 1;
    assert!(
        ReadResult::MessageInsightsSample(false_bound).validate_indexed_history(&request).is_err()
    );
    let invalid = [
        MessageInsightsSample {
            bound: SAMPLE_LIMIT,
            history_complete: true,
            subjects: vec!["x".repeat(INVALID_SUBJECT_BYTES)],
            staged_paths: Vec::new(),
        },
        MessageInsightsSample {
            bound: SAMPLE_LIMIT,
            history_complete: true,
            subjects: Vec::new(),
            staged_paths: vec!["x".to_owned(); INVALID_STAGED_PATH_COUNT],
        },
        MessageInsightsSample {
            bound: SAMPLE_LIMIT,
            history_complete: true,
            subjects: Vec::new(),
            staged_paths: vec!["x".repeat(INVALID_STAGED_PATH_BYTES)],
        },
    ];
    assert!(!invalid.is_empty());
    for sample in invalid {
        assert!(
            ReadResult::MessageInsightsSample(sample).validate_indexed_history(&request).is_err()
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
        refs: Vec::new(),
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
                layout: engine_shared::layout_commits(&[node(1), node(2)], None),
                indexed_count: 2,
                is_complete: true,
                layout_pending: false,
                marks: Default::default(),
            }),
        ),
        (
            ReadOperation::CommitPosition { snapshot: "snapshot".into(), sha: node(2).sha },
            ReadResult::CommitPosition(Some(1)),
        ),
        (
            ReadOperation::RepositoryActivity {
                snapshot: "snapshot".into(),
                query: ActivityQuery {
                    from_day: 0,
                    through_day: 1,
                    grouping: ActivityGrouping::Day,
                    selection: None,
                },
            },
            ReadResult::RepositoryActivity(RepositoryActivity::Ready {
                snapshot: "snapshot".into(),
                indexed_count: 2,
                is_complete: true,
                counts_complete: true,
                line_indexed_count: 2,
                lines_complete: true,
                calendar: vec![ActivityDay { day: 0, commits: 2, additions: 0, deletions: 0 }],
                punch_card: (0..7)
                    .flat_map(|weekday| {
                        (0..24).map(move |hour| ActivityPunch {
                            weekday,
                            hour,
                            commits: if weekday == 3 && hour == 0 { 2 } else { 0 },
                        })
                    })
                    .collect(),
                volume: vec![ActivityVolume {
                    start_day: 0,
                    commits: 2,
                    additions: 0,
                    deletions: 0,
                }],
                largest: Vec::new(),
                matches: None,
            }),
        ),
    ]
}
#[test]
fn five_index_operations_round_trip_with_real_populated_payloads_and_decimal_envelope_ids() {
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
            ReadResult::RepositoryActivity(RepositoryActivity::Ready { calendar, .. }) => {
                assert_eq!(calendar.len(), 1)
            }
            _ => panic!("unexpected operation"),
        }
        observed.push(decoded_operation.command_name());
    }
    assert_eq!(observed.len(), 5);
    assert_eq!(
        names,
        std::collections::BTreeSet::from([
            "get_commit_index_status",
            "get_commit_index_progress",
            "get_commit_range",
            "get_commit_position",
            "get_repository_activity"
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
    assert_eq!(mismatches.len(), 20);
    assert!(mismatches.iter().all(Result::is_err));
}
#[test]
fn indexed_request_limits_and_unknown_or_duplicate_fields_are_refused() {
    let thresholds = [
        (MIN_STALE_AFTER_DAYS - 1, false),
        (MIN_STALE_AFTER_DAYS, true),
        (DEFAULT_STALE_AFTER_DAYS, true),
        (MAX_STALE_AFTER_DAYS, true),
        (MAX_STALE_AFTER_DAYS + 1, false),
    ];
    let mut observed_thresholds = Vec::new();
    for (stale_after_days, valid) in thresholds {
        let operations = [
            ReadOperation::BranchHygiene { base_ref: "HEAD".to_owned(), stale_after_days },
            ReadOperation::PrepareBranchCleanup {
                base_ref: "HEAD".to_owned(),
                stale_after_days,
                include_ignored: true,
                fresh_grace: DEFAULT_FRESH_GRACE,
                leased_paths: std::collections::HashSet::new(),
                dry_run: true,
            },
        ];
        for operation in operations {
            assert_eq!(operation.validate_indexed_history().is_ok(), valid);
            assert_eq!(operation.remote_history_request().is_ok(), valid);
            observed_thresholds.push((operation.command_name(), stale_after_days));
        }
    }
    assert_eq!(observed_thresholds.len(), 10);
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
fn reveal_result_refuses_a_window_from_another_snapshot_or_with_duplicate_rows() {
    let window = |numbers: [u32; 3], snapshot: &str| {
        let nodes: Vec<_> = numbers.into_iter().map(node).collect();
        CommitRange {
            snapshot: snapshot.into(),
            start: 0,
            layout: engine_shared::layout_commits(&nodes, None),
            nodes,
            indexed_count: numbers.len() as u64,
            is_complete: true,
            layout_pending: false,
            marks: Default::default(),
        }
    };
    let request =
        ReadOperation::RevealCommit { snapshot: "snapshot".into(), revision: "HEAD".into() };
    let reveal = |range: CommitRange| {
        ReadResult::RevealCommit(RevealRead { sha: range.nodes[0].sha.clone(), range: Some(range) })
    };
    let accepted = reveal(window([1, 2, 3], "snapshot")).validate_indexed_history(&request);
    assert!(accepted.is_ok());
    let foreign = reveal(window([1, 2, 3], "other-snapshot")).validate_indexed_history(&request);
    let duplicated = reveal(window([1, 2, 1], "snapshot")).validate_indexed_history(&request);
    assert!(foreign.is_err());
    assert!(duplicated.is_err());
}
