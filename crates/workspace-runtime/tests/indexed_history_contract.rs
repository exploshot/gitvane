use shared_types::provider::ProviderKind;
use shared_types::remote_protocol::{
    ClientHello, HandshakeNonce, JsonRpcVersion, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES,
    ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId, RemoteSessionId,
    RequestId, RpcMethod, RpcRequest, RpcResponse, RpcSuccess, ServerWelcome,
};
use shared_types::repository_insights::{
    ActivityDay, ActivityGrouping, ActivityPunch, ActivityQuery, ActivityVolume,
    OwnershipGapDirectory, OwnershipGapFile, OwnershipGaps, RepositoryActivity,
};
use shared_types::{
    CommitNode, CommitRange, ContextTargetState, HistoryIndexStatus, MessageAvailability,
    MessageWarning, Signature,
};
use workspace_runtime::branch_hygiene::{
    BranchCleanupPreparation, DEFAULT_FRESH_GRACE, DEFAULT_STALE_AFTER_DAYS, MAX_STALE_AFTER_DAYS,
    MIN_STALE_AFTER_DAYS,
};
use workspace_runtime::file_hotspots::{FileHotspot, FileHotspots};
use workspace_runtime::reads::{ReadOperation, ReadResult, RevealRead};

const CURRENT_HOTSPOT_SINCE: i64 = 42;
const MISMATCHED_HOTSPOT_SINCE: i64 = CURRENT_HOTSPOT_SINCE + 1;

#[test]
fn owner_gap_read_rejects_misleading_directories_and_duplicate_files() {
    let request = ReadOperation::CurrentOwnershipGaps {
        since: CURRENT_HOTSPOT_SINCE,
        provider_kind: Some(ProviderKind::GitHub),
    };
    let file = OwnershipGapFile {
        path: "src/hotspot.rs".to_owned(),
        commit_count: 2,
        insertions: 10,
        deletions: 0,
    };
    let directory = OwnershipGapDirectory { path: "src/".to_owned(), uncovered_hotspot_files: 1 };
    let valid = ReadResult::OwnershipGaps(OwnershipGaps::Available {
        since: CURRENT_HOTSPOT_SINCE,
        codeowners_path: Some("CODEOWNERS".to_owned()),
        files: vec![file.clone()],
        directories: vec![directory.clone()],
    });
    let ReadResult::OwnershipGaps(OwnershipGaps::Available { files, .. }) = &valid else {
        panic!("owner gaps fixture unavailable");
    };
    assert!(!files.is_empty());
    assert!(valid.validate_indexed_history(&request).is_ok());
    let unknown_provider =
        ReadOperation::CurrentOwnershipGaps { since: CURRENT_HOTSPOT_SINCE, provider_kind: None };
    assert!(valid.validate_indexed_history(&unknown_provider).is_err());
    let foreign_path = ReadResult::OwnershipGaps(OwnershipGaps::Available {
        since: CURRENT_HOTSPOT_SINCE,
        codeowners_path: Some(".gitlab/CODEOWNERS".to_owned()),
        files: vec![file.clone()],
        directories: vec![directory.clone()],
    });
    assert!(foreign_path.validate_indexed_history(&request).is_err());
    let misleading = ReadResult::OwnershipGaps(OwnershipGaps::Available {
        since: CURRENT_HOTSPOT_SINCE,
        codeowners_path: Some("CODEOWNERS".to_owned()),
        files: vec![file.clone()],
        directories: vec![OwnershipGapDirectory { path: "other/".to_owned(), ..directory }],
    });
    assert!(misleading.validate_indexed_history(&request).is_err());
    let duplicate = ReadResult::OwnershipGaps(OwnershipGaps::Available {
        since: CURRENT_HOTSPOT_SINCE,
        codeowners_path: None,
        files: vec![file.clone(), file],
        directories: vec![OwnershipGapDirectory {
            path: "src/".to_owned(),
            uncovered_hotspot_files: 2,
        }],
    });
    assert!(duplicate.validate_indexed_history(&request).is_err());
}

#[test]
fn owner_gap_read_accepts_typed_repository_loss_with_valid_reason() {
    let request = ReadOperation::CurrentOwnershipGaps {
        since: CURRENT_HOTSPOT_SINCE,
        provider_kind: Some(ProviderKind::GitHub),
    };
    let unavailable = ReadResult::OwnershipGaps(OwnershipGaps::RepositoryUnavailable {
        reason: "repository is unavailable".to_owned(),
    });
    assert!(unavailable.validate_indexed_history(&request).is_ok());
    let invalid =
        ReadResult::OwnershipGaps(OwnershipGaps::RepositoryUnavailable { reason: "".to_owned() });
    assert!(invalid.validate_indexed_history(&request).is_err());
}

#[test]
fn non_indexed_remote_reads_preserve_their_typed_results() {
    let report = shared_types::BranchHygieneReport {
        base_ref: "HEAD".to_owned(),
        base_ref_name: "refs/heads/main".to_owned(),
        base_tip_oid: "tip".to_owned(),
        entries: Vec::new(),
        health: None,
    };
    let cases = [
        (
            ReadOperation::BranchHygiene {
                base_ref: "HEAD".to_owned(),
                stale_after_days: DEFAULT_STALE_AFTER_DAYS,
            },
            ReadResult::BranchHygiene(report.clone()),
        ),
        (
            ReadOperation::PrepareBranchCleanup {
                base_ref: "HEAD".to_owned(),
                stale_after_days: DEFAULT_STALE_AFTER_DAYS,
                include_ignored: true,
                fresh_grace: DEFAULT_FRESH_GRACE,
                leased_paths: std::collections::HashSet::new(),
                dry_run: true,
            },
            ReadResult::PrepareBranchCleanup(BranchCleanupPreparation {
                report,
                decisions: Vec::new(),
                worktree_logical_bytes: std::collections::HashMap::new(),
                measurement_errors: std::collections::HashMap::new(),
            }),
        ),
        (
            ReadOperation::ConfiguredFetchRefspecs { remote_name: "origin".to_owned() },
            ReadResult::ConfiguredFetchRefspecs(Vec::new()),
        ),
        (ReadOperation::ConfiguredPullPolicy {}, ReadResult::ConfiguredPullPolicy(None)),
    ];
    let population = cases.iter().filter(|(request, response)| response.matches(request)).count();
    assert!(population > 0);
    assert_eq!(population, cases.len());
    for (request, response) in cases {
        assert!(response.validate_indexed_history(&request).is_ok());
        assert!(ReadResult::Tags(Vec::new()).validate_indexed_history(&request).is_err());
        let remote_request = request.remote_history_request().unwrap();
        assert_eq!(
            serde_json::to_value(&remote_request).unwrap(),
            serde_json::to_value(&request).unwrap()
        );
        let expected_response = serde_json::to_value(&response).unwrap();
        let settled = response.settle_remote_history(&request).unwrap();
        assert_eq!(serde_json::to_value(&settled).unwrap(), expected_response);
    }
}

#[test]
fn hotspot_read_rejects_mismatched_window_and_duplicate_paths() {
    let request = ReadOperation::FileHotspots { snapshot: "snapshot".to_owned(), since: 1 };
    let file = FileHotspot {
        path: "src/file.rs".to_owned(),
        insertions: 10,
        deletions: 0,
        commit_count: 2,
        last_touch: 2,
        hotspot: true,
    };
    let files = vec![file.clone()];
    assert!(!files.is_empty());
    let valid = ReadResult::FileHotspots(FileHotspots::Available { since: 1, files });
    assert!(valid.validate_indexed_history(&request).is_ok());
    let mismatch =
        ReadResult::FileHotspots(FileHotspots::Available { since: 2, files: vec![file.clone()] });
    assert!(mismatch.validate_indexed_history(&request).is_err());
    let duplicates = ReadResult::FileHotspots(FileHotspots::Available {
        since: 1,
        files: vec![file.clone(), file],
    });
    assert!(duplicates.validate_indexed_history(&request).is_err());
    let misleading = ReadResult::FileHotspots(FileHotspots::Available {
        since: 1,
        files: vec![FileHotspot {
            path: "src/other.rs".to_owned(),
            insertions: 10,
            deletions: 0,
            commit_count: 2,
            last_touch: 2,
            hotspot: false,
        }],
    });
    assert!(misleading.validate_indexed_history(&request).is_err());
    let control =
        ReadResult::FileHotspots(FileHotspots::Unavailable { reason: "\u{1b}[31m".to_owned() });
    assert!(control.validate_indexed_history(&request).is_err());
    let states = [
        (FileHotspots::IndexBuilding, "indexBuilding"),
        (FileHotspots::SnapshotReplaced, "snapshotReplaced"),
    ];
    assert!(!states.is_empty());
    for (state, wire_state) in states {
        let json = serde_json::to_value(&state).expect("transient state serializes");
        assert_eq!(json["state"], wire_state);
        let transient = ReadResult::FileHotspots(state);
        assert!(transient.validate_indexed_history(&request).is_ok());
    }
}

#[test]
fn current_hotspot_read_round_trips_and_validates_transient_states() {
    let operation = ReadOperation::CurrentFileHotspots { since: CURRENT_HOTSPOT_SINCE };
    let encoded = serde_json::to_value(&operation).expect("current hotspot request serializes");
    assert_eq!(encoded["operation"], "currentFileHotspots");
    assert_eq!(encoded["parameters"]["since"], CURRENT_HOTSPOT_SINCE);
    let decoded: ReadOperation =
        serde_json::from_value(encoded).expect("current hotspot request deserializes");
    assert!(matches!(
        &decoded,
        ReadOperation::CurrentFileHotspots { since: CURRENT_HOTSPOT_SINCE }
    ));
    assert!(
        ReadResult::FileHotspots(FileHotspots::SnapshotReplaced)
            .validate_indexed_history(&decoded)
            .is_ok()
    );
    assert!(
        ReadResult::FileHotspots(FileHotspots::IndexBuilding)
            .validate_indexed_history(&decoded)
            .is_ok()
    );
    assert!(
        ReadResult::FileHotspots(FileHotspots::Available {
            since: MISMATCHED_HOTSPOT_SINCE,
            files: Vec::new(),
        })
        .validate_indexed_history(&decoded)
        .is_err()
    );
}
use workspace_runtime::remote_codec::ProtocolBinding;
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

#[test]
fn remote_message_sample_matches_local_analysis_for_poisoned_input() {
    use shared_types::{RepositoryStatus, StatusEntry, WorkingTreeStatus};
    use workspace_runtime::message_insights::{MessageInsightsSample, SAMPLE_LIMIT, analyze};

    let request = ReadOperation::MessageInsights { message: Some("plain subject".to_owned()) };
    assert!(matches!(
        request.remote_history_request().unwrap(),
        ReadOperation::MessageInsightsSample {}
    ));
    let subjects = ["feat(editor): keep draft", "fix(api): repair call", "feat\nInjected: false"];
    let nodes: Vec<_> = subjects
        .iter()
        .enumerate()
        .map(|(index, subject)| {
            let mut value = node(index as u32);
            value.summary = (*subject).to_owned();
            value
        })
        .collect();
    assert!(!nodes.is_empty());
    assert_eq!(nodes.len(), subjects.len());
    let status = RepositoryStatus {
        head: None,
        head_sha: None,
        detached: false,
        merge_state: None,
        entries: vec![StatusEntry {
            path: "src/editor/composer.rs".to_owned(),
            orig_path: None,
            index_status: WorkingTreeStatus::Modified,
            worktree_status: WorkingTreeStatus::Unmodified,
        }],
    };
    let sample = MessageInsightsSample {
        bound: SAMPLE_LIMIT,
        history_complete: true,
        subjects: subjects.iter().map(|subject| (*subject).to_owned()).collect(),
        staged_paths: vec!["src/editor/composer.rs".to_owned()],
    };
    let wire = serde_json::to_value(ReadResult::MessageInsightsSample(sample)).unwrap();
    let decoded: ReadResult = serde_json::from_value(wire).unwrap();
    let settled = decoded.settle_remote_history(&request).unwrap().into_message_insights().unwrap();
    let mut expected = analyze(&nodes, &status, Some("plain subject"));
    expected.history_complete = true;
    assert_eq!(serde_json::to_value(&settled).unwrap(), serde_json::to_value(&expected).unwrap());
    assert_eq!(settled.scopes.len(), 2);
    assert_eq!(settled.suggested_scope.as_deref(), Some("editor"));
    assert_eq!(settled.warnings, vec![MessageWarning::ExpectedConventional]);
}

#[test]
fn remote_message_sample_wire_rejects_derived_fields() {
    use workspace_runtime::message_insights::{MessageInsightsSample, SAMPLE_LIMIT};

    let sample = MessageInsightsSample {
        bound: SAMPLE_LIMIT,
        history_complete: false,
        subjects: vec!["feat(editor): draft".to_owned()],
        staged_paths: vec!["src/editor/composer.rs".to_owned()],
    };
    let wire = serde_json::to_value(ReadResult::MessageInsightsSample(sample)).unwrap();
    let data = wire["data"].as_object().unwrap();
    let fields = [
        "availability",
        "unavailableReason",
        "sampledCommits",
        "conventionalPercent",
        "conventional",
        "scopes",
        "ticketKeys",
        "ticketPosition",
        "subjectLengths",
        "subjectLimit",
        "suggestedType",
        "suggestedScope",
        "warnings",
    ];
    let mut checked = 0;
    for field in fields {
        checked += 1;
        assert!(data.get(field).is_none(), "{field}");
        let mut forged = wire.clone();
        forged["data"][field] = serde_json::json!("poisoned");
        assert!(serde_json::from_value::<ReadResult>(forged).is_err(), "{field}");
    }
    assert!(checked > 0);
    assert_eq!(checked, fields.len());
}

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

#[test]
fn remote_empty_message_sample_derives_indexing_and_no_history() {
    use workspace_runtime::message_insights::{MessageInsightsSample, SAMPLE_LIMIT};

    let request = ReadOperation::MessageInsights { message: None };
    let states = [(false, MessageAvailability::Indexing), (true, MessageAvailability::NoHistory)];
    assert!(!states.is_empty());
    for (history_complete, expected) in states {
        let sample = MessageInsightsSample {
            bound: SAMPLE_LIMIT,
            history_complete,
            subjects: Vec::new(),
            staged_paths: Vec::new(),
        };
        let report = ReadResult::MessageInsightsSample(sample)
            .settle_remote_history(&request)
            .unwrap()
            .into_message_insights()
            .unwrap();
        assert_eq!(report.availability, expected);
        assert_eq!(report.sampled_commits, 0);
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

#[test]
fn repository_activity_groups_calendar_punch_volume_and_largest_without_contributors() {
    use shared_types::repository_insights::{
        ActivityCommit, ActivityGrouping, ActivityQuery, RepositoryActivity,
    };
    use store::ActivityCachedDay;

    let first = ActivityCommit {
        sha: node(1).sha,
        summary: "first".into(),
        author: "Author".into(),
        timestamp: 30 * 86_400 + 3_600,
        additions: 3,
        deletions: 2,
    };
    let second = ActivityCommit {
        sha: node(2).sha,
        summary: "second".into(),
        author: "Author".into(),
        timestamp: 31 * 86_400 + 7_200,
        additions: 9,
        deletions: 1,
    };
    let mut first_hours = [0; 24];
    first_hours[1] = 1;
    let mut second_hours = [0; 24];
    second_hours[2] = 1;
    let days = [
        ActivityCachedDay {
            day: 30,
            commits: 1,
            additions: 3,
            deletions: 2,
            hours: first_hours,
            largest: vec![first],
        },
        ActivityCachedDay {
            day: 31,
            commits: 1,
            additions: 9,
            deletions: 1,
            hours: second_hours,
            largest: vec![second.clone()],
        },
    ];
    assert_eq!(days.len(), 2);
    let query = ActivityQuery {
        from_day: 30,
        through_day: 31,
        grouping: ActivityGrouping::Month,
        selection: None,
    };
    let result = workspace_runtime::repository_insights::summarize(
        workspace_runtime::repository_insights::ActivityCoverage {
            snapshot: "snapshot".into(),
            indexed_count: 2,
            is_complete: true,
            counts_complete: true,
            line_indexed_count: 2,
            lines_complete: true,
        },
        &query,
        &days,
        None,
    )
    .expect("summary");
    let RepositoryActivity::Ready { calendar, punch_card, volume, largest, .. } = result else {
        panic!("expected activity");
    };
    assert_eq!(calendar.len(), 2);
    assert_eq!(punch_card.len(), 7 * 24);
    assert_eq!(punch_card[5 * 24 + 1].commits, 1);
    assert_eq!(punch_card[6 * 24 + 2].commits, 1);
    assert_eq!(volume.len(), 2);
    assert_eq!(volume[0].start_day, 0);
    assert_eq!(volume[1].start_day, 31);
    assert_eq!(largest.len(), 2);
    assert_eq!(largest[0].sha, second.sha);
    let wire = serde_json::to_string(&largest).expect("wire");
    assert!(wire.contains(r#""author":"Author""#));
    let week = ActivityQuery { grouping: ActivityGrouping::Week, ..query };
    let grouped = workspace_runtime::repository_insights::summarize(
        workspace_runtime::repository_insights::ActivityCoverage {
            snapshot: "snapshot".into(),
            indexed_count: 2,
            is_complete: true,
            counts_complete: true,
            line_indexed_count: 2,
            lines_complete: true,
        },
        &week,
        &days,
        None,
    )
    .expect("week");
    let RepositoryActivity::Ready { volume, .. } = grouped else {
        panic!("expected week");
    };
    assert_eq!(volume.len(), 1);
    assert_eq!(volume[0].commits, 2);
    assert_eq!(volume[0].additions, 12);
    assert_eq!(volume[0].deletions, 3);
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
fn building_activity_remains_a_valid_indexed_read_response() {
    let request = ReadOperation::RepositoryActivity {
        snapshot: "snapshot".into(),
        query: ActivityQuery {
            from_day: 0,
            through_day: 1,
            grouping: ActivityGrouping::Day,
            selection: None,
        },
    };
    let response = ReadResult::RepositoryActivity(RepositoryActivity::Building);
    response.validate_indexed_history(&request).expect("building response");
    let wire = serde_json::to_value(&response).expect("building wire");
    let decoded: ReadResult = serde_json::from_value(wire).expect("building decode");
    assert!(matches!(decoded, ReadResult::RepositoryActivity(RepositoryActivity::Building)));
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
fn changelog_is_not_an_indexed_history_read() {
    ReadOperation::Changelog { from_ref: "v1.0".into(), to_ref: "main".into() }
        .validate_indexed_history()
        .unwrap();
}
#[test]
fn context_target_request_and_response_pass_remote_read_validation() {
    let operation =
        ReadOperation::ContextTarget { commit_oid: node(1).sha, branch_name: Some("main".into()) };
    let result = ReadResult::ContextTarget(ContextTargetState {
        rewrite_reachable: true,
        interactive_rebase_range: false,
        replay_blocked: false,
        has_parent: false,
        has_older_neighbor: false,
        branch_merged: Some(true),
        branch_merge_target: Some("HEAD".into()),
        branch_checked_out: Some(false),
    });
    operation.validate_indexed_history().unwrap();
    result.validate_indexed_history(&operation).unwrap();
    assert!(result.validate_indexed_history(&ReadOperation::CommitIdentity {}).is_err());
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
fn result_invariants_refuse_mismatched_snapshot_empty_covered_range_and_false_completion() {
    let requests = cases();
    let bad = [
        (
            requests[0].0.clone(),
            ReadResult::CommitIndexStatus(HistoryIndexStatus {
                refs: Vec::new(),
                snapshot: "snapshot".into(),
                indexed_count: 2,
                is_complete: true,
                total_count: None,
            }),
        ),
        (
            requests[1].0.clone(),
            ReadResult::CommitIndexProgress(HistoryIndexStatus {
                refs: Vec::new(),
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
        refs: Vec::new(),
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
fn reveal_result_refuses_a_window_from_another_snapshot_or_with_duplicate_rows() {
    let (range_request, result) = cases()
        .into_iter()
        .find(|(operation, _)| matches!(operation, ReadOperation::CommitRange { .. }))
        .expect("range case");
    let ReadResult::CommitRange(range) = result else { panic!("range result") };
    assert!(!range.nodes.is_empty());
    let ReadOperation::CommitRange { snapshot, .. } = range_request else {
        panic!("range request")
    };
    let request = ReadOperation::RevealCommit { snapshot, revision: "HEAD".into() };
    let reveal = |range: CommitRange| {
        ReadResult::RevealCommit(RevealRead { sha: range.nodes[0].sha.clone(), range: Some(range) })
    };
    assert!(reveal(range.clone()).validate_indexed_history(&request).is_ok());
    let mut foreign = range.clone();
    foreign.snapshot = "other-snapshot".into();
    let mut duplicated = range.clone();
    duplicated.nodes.push(duplicated.nodes[0].clone());
    duplicated.layout.push(duplicated.layout[0].clone());
    let refused: Vec<_> = [foreign, duplicated]
        .into_iter()
        .map(|bad| reveal(bad).validate_indexed_history(&request))
        .collect();
    assert_eq!(refused.len(), 2);
    assert!(refused.iter().all(Result::is_err));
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
