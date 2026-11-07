use ngg::error::{IpcError, IpcErrorCode};
use serde_json::json;
use shared_errors::{
    AgentRunError, BranchIntegrationRejection, Error, JobCancellationCause, MicroVmRefusal,
    MicroVmSessionId, MicroVmStage, StashMutationRefusal,
};
use specta_typescript::{BigIntExportBehavior, Typescript};

const MIN_DEPENDENCY_REFUSAL_VARIANTS: usize = 29;
const STACK_REFUSAL_VARIANTS: usize = 103;
const STACK_SUBMISSION_REFUSAL_VARIANTS: usize = 6;

#[test]
fn ipc_job_cancellation_uses_distinct_typed_codes() {
    let causes = [
        (
            JobCancellationCause::SupersededByNewerRequest,
            IpcErrorCode::JobSuperseded,
            "job_superseded",
        ),
        (JobCancellationCause::RequestedByUser, IpcErrorCode::JobCancelled, "job_cancelled"),
        (JobCancellationCause::SchedulerShutdown, IpcErrorCode::JobCancelled, "job_cancelled"),
    ];
    assert_eq!(causes.len(), 3);
    for (cause, code, wire_code) in causes {
        let error = IpcError::from(Error::JobCancelled {
            query_key: "test".to_owned(),
            sequence: 1,
            reason: "cancelled".to_owned(),
            cause,
        });
        assert_eq!(error.code, code);
        assert_eq!(serde_json::to_value(&error).unwrap()["code"], wire_code);
    }
}

fn assert_mapping(error: Error, code: IpcErrorCode, family: &str, reason: &str) {
    let message = error.to_string();
    let ipc = IpcError::from(error);
    assert_eq!(ipc.code, code);
    assert_eq!(
        serde_json::to_value(ipc).unwrap(),
        json!({
            "code": code,
            "message": message,
            "refusal": { "kind": family, "reason": reason },
        })
    );
}

#[test]
fn busy_refusals_keep_the_busy_code_and_name_their_cause() {
    let cases = [
        (Error::RepositoryLeaseBusy, "repositoryLease"),
        (Error::OwnedRemoteDataBusy, "ownedRemoteData"),
    ];
    let busy_codes: std::collections::HashSet<_> =
        cases.iter().map(|(error, _)| IpcError::from(error).code).collect();
    assert_eq!(busy_codes.len(), 1);
    for (error, reason) in cases {
        assert_mapping(error, IpcErrorCode::Busy, "busy", reason);
    }
    let unnamed = IpcError::from(Error::HistoryIndexRetry {
        reason: shared_errors::HistoryIndexRetry::WorkersBusy,
    });
    assert_eq!(unnamed.code, IpcErrorCode::Busy);
    assert!(unnamed.refusal.is_none());
}

#[test]
fn microvm_errors_have_distinct_ipc_codes_and_redacted_messages() {
    let session_id =
        MicroVmSessionId::try_from("0123456789abcdef0123456789abcdef".to_owned()).unwrap();
    let refused = IpcError::from(Error::MicroVmRefused {
        stage: MicroVmStage::Preflight,
        reason: MicroVmRefusal::InsufficientIsolation,
    });
    assert_eq!(refused.code, IpcErrorCode::MicroVmRefused);
    assert_eq!(serde_json::to_value(&refused).unwrap()["code"], "microvm_refused");
    let failed = IpcError::from(Error::MicroVmFailed {
        stage: MicroVmStage::Boot,
        session_id: session_id.clone(),
        cause: None,
    });
    assert_eq!(failed.code, IpcErrorCode::MicroVmFailed);
    assert_eq!(serde_json::to_value(&failed).unwrap()["code"], "microvm_failed");
    let teardown = IpcError::from(Error::MicroVmTeardown {
        session_id,
        residue: vec![shared_errors::TeardownResidue {
            kind: shared_errors::microvm::ResidueKind::Mount,
            identifier: "/private/secret/mount".to_owned(),
        }],
    });
    assert_eq!(teardown.code, IpcErrorCode::MicroVmTeardown);
    let wire = serde_json::to_string(&teardown).unwrap();
    assert!(wire.contains("microvm_teardown"));
    assert!(!wire.contains("/private/secret"));
}

#[test]
fn uninstalled_guest_layer_has_unavailable_error_class_and_ipc_refusal() {
    let error = Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::GuestLayerUnavailable,
    };
    assert_eq!(error.code(), "microvm_guest_layer_unavailable");
    assert_eq!(error.class(), shared_errors::ErrorClass::Unavailable);
    let ipc = IpcError::from(error);
    assert_eq!(ipc.code, IpcErrorCode::MicroVmGuestLayerUnavailable);
    assert_eq!(serde_json::to_value(&ipc).unwrap()["code"], "microvm_guest_layer_unavailable");
    assert!(ipc.message.contains("guest layer unavailable"));
}

#[test]
fn missing_guest_image_has_distinct_unavailable_error_class_and_ipc_refusal() {
    let error = Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::MissingGuestImage,
    };
    assert_eq!(error.code(), "microvm_guest_image_missing");
    assert_eq!(error.class(), shared_errors::ErrorClass::Unavailable);
    let ipc = IpcError::from(error);
    assert_eq!(ipc.code, IpcErrorCode::MicroVmGuestImageMissing);
    assert_eq!(serde_json::to_value(&ipc).unwrap()["code"], "microvm_guest_image_missing");
}

#[test]
fn incompatible_user_layer_has_distinct_conflict_code_and_ipc_refusal() {
    let error = Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::UserLayerBaseIncompatible,
    };
    assert_eq!(error.code(), "microvm_user_layer_base_incompatible");
    assert_eq!(error.class(), shared_errors::ErrorClass::Conflict);
    let ipc = IpcError::from(error);
    assert_eq!(ipc.code, IpcErrorCode::MicroVmUserLayerBaseIncompatible);
    assert_eq!(serde_json::to_value(&ipc).unwrap()["code"], "microvm_user_layer_base_incompatible");
}

#[test]
fn in_use_guest_layer_has_busy_error_class_and_ipc_refusal() {
    let error = Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::GuestLayerInUse,
    };
    assert_eq!(error.code(), "microvm_guest_layer_in_use");
    assert_eq!(error.class(), shared_errors::ErrorClass::Busy);
    let ipc = IpcError::from(error);
    assert_eq!(ipc.code, IpcErrorCode::MicroVmGuestLayerInUse);
    assert_eq!(serde_json::to_value(&ipc).unwrap()["code"], "microvm_guest_layer_in_use");
    assert!(ipc.message.contains("guest layer in use"));
}

#[test]
fn in_use_guest_base_view_has_busy_error_class_and_ipc_refusal() {
    let error = Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::GuestBaseViewInUse,
    };
    assert_eq!(error.code(), "microvm_guest_base_view_in_use");
    assert_eq!(error.class(), shared_errors::ErrorClass::Busy);
    let ipc = IpcError::from(error);
    assert_eq!(ipc.code, IpcErrorCode::MicroVmGuestBaseViewInUse);
    assert_eq!(serde_json::to_value(&ipc).unwrap()["code"], "microvm_guest_base_view_in_use");
    assert!(ipc.message.contains("guest base image in use"));
}

#[test]
fn environment_refusals_have_distinct_ipc_codes() {
    let cases = [
        (
            AgentRunError::EnvironmentConfigurationInvalid,
            IpcErrorCode::AgentEnvironmentConfigurationInvalid,
            "environmentConfigurationInvalid",
        ),
        (
            AgentRunError::EnvironmentConfigurationVersion,
            IpcErrorCode::AgentEnvironmentConfigurationVersion,
            "environmentConfigurationVersion",
        ),
        (
            AgentRunError::EnvironmentRepositoryUnavailable,
            IpcErrorCode::AgentEnvironmentRepositoryUnavailable,
            "environmentRepositoryUnavailable",
        ),
        (
            AgentRunError::EnvironmentSetupUnsupported,
            IpcErrorCode::AgentEnvironmentSetupUnsupported,
            "environmentSetupUnsupported",
        ),
        (
            AgentRunError::EnvironmentSetupFailed,
            IpcErrorCode::AgentEnvironmentSetupFailed,
            "environmentSetupFailed",
        ),
        (
            AgentRunError::EnvironmentSetupTimedOut,
            IpcErrorCode::AgentEnvironmentSetupTimedOut,
            "environmentSetupTimedOut",
        ),
        (
            AgentRunError::EnvironmentNetworkUnavailable,
            IpcErrorCode::AgentEnvironmentNetworkUnavailable,
            "environmentNetworkUnavailable",
        ),
        (
            AgentRunError::EnvironmentNetworkApprovalMismatch,
            IpcErrorCode::AgentEnvironmentNetworkApprovalMismatch,
            "environmentNetworkApprovalMismatch",
        ),
        (
            AgentRunError::EnvironmentLayerUnavailable,
            IpcErrorCode::AgentEnvironmentLayerUnavailable,
            "environmentLayerUnavailable",
        ),
        (
            AgentRunError::EnvironmentRestoreUnavailable,
            IpcErrorCode::AgentEnvironmentRestoreUnavailable,
            "environmentRestoreUnavailable",
        ),
        (
            AgentRunError::EnvironmentOverlayUnavailable,
            IpcErrorCode::AgentEnvironmentOverlayUnavailable,
            "environmentOverlayUnavailable",
        ),
    ];
    for (reason, code, wire_reason) in cases {
        assert_mapping(Error::AgentRun { reason }, code, "agentRun", wire_reason);
    }
}

#[test]
fn start_pull_request_refusals_preserve_typed_wire_shape() {
    use shared_errors::PullRequestStartRejection as Reason;
    let cases = [
        (Reason::DisconnectedAccount, "disconnectedAccount"),
        (Reason::RemoteNotLinked, "remoteNotLinked"),
        (Reason::UnsupportedHost, "unsupportedHost"),
        (Reason::MissingDefaultBranch, "missingDefaultBranch"),
        (Reason::DefaultBranch, "defaultBranch"),
        (Reason::StaleRemoteBranch, "staleRemoteBranch"),
    ];
    let parsed =
        syn::parse_file(include_str!("../../crates/shared-errors/src/pull_request_start.rs"))
            .expect("valid refusal source");
    let population = parsed
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == "PullRequestStartRejection" => {
                Some(item.variants.len())
            }
            _ => None,
        })
        .expect("refusal enum exists");
    assert!(population >= 5);
    assert_eq!(cases.len(), population);
    for (reason, wire_reason) in cases {
        assert_mapping(
            Error::PullRequestStart { reason },
            IpcErrorCode::PullRequestStartRefused,
            "pullRequestStart",
            wire_reason,
        );
    }
}

fn source_variant_count(source: &str, name: &str) -> usize {
    if name == "StackRejection" {
        let count = stack_rejection_variants(source).len();
        assert!(count > 0, "empty refusal enum: {name}");
        return count;
    }
    let parsed = syn::parse_file(source).expect("valid shared-errors source");
    let refusal = parsed
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == name => Some(item),
            _ => None,
        })
        .expect("requested refusal enum exists");
    let count = refusal.variants.len();
    assert!(count > 0, "empty refusal enum: {name}");
    count
}

#[test]
fn branch_integration_rejections_preserve_typed_refusals() {
    let cases = [
        (BranchIntegrationRejection::InvalidPair, "invalidPair"),
        (BranchIntegrationRejection::Stale { branch_ref: "topic".into() }, "stale"),
        (
            BranchIntegrationRejection::NonFastForward {
                source_ref: "topic".into(),
                target_ref: "main".into(),
            },
            "nonFastForward",
        ),
        (
            BranchIntegrationRejection::CheckedOutElsewhere {
                branch_ref: "main".into(),
                path: "/private/worktree".into(),
            },
            "checkedOutElsewhere",
        ),
        (
            BranchIntegrationRejection::DirtyTarget {
                paths: vec!["src/lib.rs".into()],
                omitted: 0,
            },
            "dirtyTarget",
        ),
        (
            BranchIntegrationRejection::DirtySource {
                paths: vec!["src/lib.rs".into()],
                omitted: 0,
            },
            "dirtySource",
        ),
        (BranchIntegrationRejection::Locked { branch_ref: "main".into() }, "locked"),
        (BranchIntegrationRejection::MergeCommitReplay, "mergeCommitReplay"),
        (BranchIntegrationRejection::Empty, "empty"),
    ];
    let variant_count = source_variant_count(
        include_str!("../../crates/shared-errors/src/branch_integration.rs"),
        "BranchIntegrationRejection",
    );
    assert_eq!(cases.len(), variant_count);
    for (reason, wire) in cases {
        assert_mapping(
            Error::BranchIntegration { reason },
            IpcErrorCode::BranchIntegration,
            "branchIntegration",
            wire,
        );
    }
}

fn stack_rejection_variants(source: &str) -> Vec<syn::Variant> {
    let parsed = syn::parse_file(source).expect("valid shared-errors source");
    parsed
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == "StackRejection" => {
                Some(item.variants.iter().cloned().collect())
            }
            _ => None,
        })
        .expect("StackRejection enum exists")
}

#[test]
fn stash_refusals_preserve_codes_and_serialize_only_discriminants() {
    use shared_errors::StashMutationRefusal as Reason;
    let cases = [
        (Reason::NoLocalChanges, "noLocalChanges"),
        (Reason::IndexOutOfRange { index: 2, count: 1 }, "indexOutOfRange"),
        (Reason::ConflictsOnApply { paths: vec!["private/path".into()] }, "conflictsOnApply"),
        (
            Reason::LocalChangesWouldBeOverwritten { paths: vec!["private/path".into()] },
            "localChangesWouldBeOverwritten",
        ),
        (Reason::MissingIdentity, "missingIdentity"),
        (
            Reason::EntryMoved {
                index: 0,
                expected_oid: "private-old-oid".into(),
                actual_oid: "private-new-oid".into(),
            },
            "entryMoved",
        ),
    ];
    assert_eq!(
        cases.len(),
        source_variant_count(
            include_str!("../../crates/shared-errors/src/stash.rs"),
            "StashMutationRefusal"
        )
    );
    for (reason, wire_reason) in cases {
        assert_mapping(
            Error::StashMutationRefused { operation: "apply_stash", reason },
            IpcErrorCode::StashMutationRefused,
            "stash",
            wire_reason,
        );
    }
}

#[test]
fn submodule_url_refusals_preserve_codes_and_serialize_only_discriminants() {
    use shared_errors::SubmoduleUrlRefusal as Reason;
    let cases = [
        (Reason::Missing, "missing"),
        (Reason::Rejected, "rejected"),
        (Reason::UnsupportedForm, "unsupportedForm"),
    ];
    assert_eq!(
        cases.len(),
        source_variant_count(
            include_str!("../../crates/shared-errors/src/submodule.rs"),
            "SubmoduleUrlRefusal"
        )
    );
    for (reason, wire_reason) in cases {
        assert_mapping(
            Error::SubmoduleUrlUnusable {
                operation: "init_submodule",
                path: "private/path".into(),
                reason,
            },
            IpcErrorCode::SubmoduleUrlUnusable,
            "submoduleUrl",
            wire_reason,
        );
    }
}

#[test]
fn submodule_removal_refusals_preserve_codes_and_serialize_only_discriminants() {
    use shared_errors::SubmoduleRemovalRefusal as Reason;
    let cases = [(Reason::GitmodulesSectionMissing, "gitmodulesSectionMissing")];
    assert_eq!(
        cases.len(),
        source_variant_count(
            include_str!("../../crates/shared-errors/src/submodule.rs"),
            "SubmoduleRemovalRefusal"
        )
    );
    for (reason, wire_reason) in cases {
        assert_mapping(
            Error::SubmoduleRemovalRefused { path: "private/path".into(), reason },
            IpcErrorCode::SubmoduleRemovalRefused,
            "submoduleRemoval",
            wire_reason,
        );
    }
}

#[test]
fn subtree_mutation_refusals_preserve_codes_and_serialize_only_discriminants() {
    use shared_errors::SubtreeMutationRefusal as Reason;
    let cases = [
        (Reason::PrefixAbsolute, "prefixAbsolute"),
        (Reason::PrefixEscapesRoot, "prefixEscapesRoot"),
        (Reason::PrefixAlreadyExists, "prefixAlreadyExists"),
        (Reason::PrefixIsSubmodule, "prefixIsSubmodule"),
        (Reason::PrefixTrailingSlash, "prefixTrailingSlash"),
        (Reason::PrefixContainsBackslash, "prefixContainsBackslash"),
        (Reason::PrefixNegatesPathspec, "prefixNegatesPathspec"),
        (Reason::PrefixComponentIsSymlink, "prefixComponentIsSymlink"),
        (Reason::WorkingTreeUnavailable, "workingTreeUnavailable"),
        (Reason::UrlRejected, "urlRejected"),
        (Reason::UrlUnsupportedForm, "urlUnsupportedForm"),
        (Reason::RefInvalid, "refInvalid"),
        (Reason::UnbornHead, "unbornHead"),
        (Reason::OperationInProgress, "operationInProgress"),
        (Reason::DirtyWorktree, "dirtyWorktree"),
        (Reason::NoPriorSubtree, "noPriorSubtree"),
        (Reason::HistoryIncomplete, "historyIncomplete"),
        (Reason::MissingIdentity, "missingIdentity"),
        (Reason::SplitCommitMissing, "splitCommitMissing"),
        (Reason::GitmodulesUnreadable, "gitmodulesUnreadable"),
    ];
    assert_eq!(
        cases.len(),
        source_variant_count(
            include_str!("../../crates/shared-errors/src/subtree.rs"),
            "SubtreeMutationRefusal"
        )
    );
    for (reason, wire_reason) in cases {
        assert_mapping(
            Error::SubtreeMutationRefused {
                operation: "add_subtree",
                prefix: "vendor/lib".into(),
                reason,
            },
            IpcErrorCode::SubtreeMutationRefused,
            "subtreeMutation",
            wire_reason,
        );
    }
}

#[test]
fn subtree_trailer_refusals_preserve_codes_and_serialize_only_discriminants() {
    use shared_errors::SubtreeTrailerRejection as Reason;
    let cases = [
        (Reason::PrefixEmpty, "prefixEmpty"),
        (Reason::PrefixAbsolute, "prefixAbsolute"),
        (Reason::PrefixEscapesRoot, "prefixEscapesRoot"),
        (Reason::SplitCommitInvalid, "splitCommitInvalid"),
        (Reason::MainlineCommitInvalid, "mainlineCommitInvalid"),
        (Reason::DirNotUtf8, "dirNotUtf8"),
        (Reason::RemoteInvalid, "remoteInvalid"),
    ];
    assert_eq!(
        cases.len(),
        source_variant_count(
            include_str!("../../crates/shared-errors/src/subtree.rs"),
            "SubtreeTrailerRejection"
        )
    );
    for (reason, wire_reason) in cases {
        assert_mapping(
            Error::SubtreeTrailerMalformed { commit_oid: "private-oid".into(), reason },
            IpcErrorCode::SubtreeTrailerMalformed,
            "subtreeTrailer",
            wire_reason,
        );
    }
}

#[test]
fn worktree_refusals_preserve_existing_codes_without_serializing_owner_details() {
    assert_mapping(
        Error::WorktreeLockRefused {
            worktree_path: "private/path".into(),
            detail: "private detail".into(),
        },
        IpcErrorCode::WorktreeLockRefused,
        "worktree",
        "lockRefused",
    );
    assert_mapping(
        Error::WorktreeLockedByAgent { worktree_path: "private/path".into() },
        IpcErrorCode::WorktreeLockedByAgent,
        "worktree",
        "lockedByAgent",
    );
    assert_mapping(
        Error::WorktreeOccupiedByAgent {
            worktree_path: "private/path".into(),
            owner: "private owner".into(),
            task_id: "private task".into(),
        },
        IpcErrorCode::WorktreeOccupiedByAgent,
        "worktree",
        "occupiedByAgent",
    );
}

#[test]
fn unrelated_errors_and_rollback_wrappers_do_not_claim_a_direct_refusal() {
    let ordinary = IpcError::from(Error::Validation { reason: "invalid fixture".into() });
    assert_eq!(
        serde_json::to_value(ordinary).unwrap(),
        json!({
            "code": "validation", "message": "validation rejected input: invalid fixture"
        })
    );
    let wrapped = Error::SubtreeRollbackFailed {
        operation: "add_subtree",
        prefix: "vendor/lib".into(),
        original: Box::new(Error::SubtreeMutationRefused {
            operation: "add_subtree",
            prefix: "vendor/lib".into(),
            reason: shared_errors::SubtreeMutationRefusal::DirtyWorktree,
        }),
        rollback_detail: "rollback fixture failure".into(),
    };
    let message = wrapped.to_string();
    assert_eq!(
        serde_json::to_value(IpcError::from(wrapped)).unwrap(),
        json!({
            "code": "subtree_rollback_failed", "message": message
        })
    );
}

#[test]
fn entry_moved_wire_shape_is_stable_when_diagnostic_details_change() {
    for index in [0, 7] {
        let error = Error::StashMutationRefused {
            operation: "pop_stash",
            reason: StashMutationRefusal::EntryMoved {
                index,
                expected_oid: format!("old-{index}"),
                actual_oid: format!("new-{index}"),
            },
        };
        let refusal = serde_json::to_value(IpcError::from(error)).unwrap()["refusal"].clone();
        assert_eq!(refusal, json!({ "kind": "stash", "reason": "entryMoved" }));
    }
}

#[test]
fn generated_ipc_error_exposes_optional_typed_refusal() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("bindings.ts");
    ngg::specta_builder()
        .export(Typescript::default().bigint(BigIntExportBehavior::Number), &output)
        .unwrap();
    let bindings = std::fs::read_to_string(output).unwrap();
    let declaration =
        bindings.lines().find(|line| line.starts_with("export type IpcError = ")).unwrap();
    assert!(declaration.contains("refusal?: IpcRefusal | null"), "{declaration}");
    let codes =
        bindings.lines().find(|line| line.starts_with("export type IpcErrorCode = ")).unwrap();
    assert!(codes.contains("\"job_superseded\""), "{codes}");
    let refusal =
        bindings.lines().find(|line| line.starts_with("export type IpcRefusal = ")).unwrap();
    assert!(refusal.contains("kind: \"stash\"; reason: IpcStashRefusal"), "{refusal}");
    let stash =
        bindings.lines().find(|line| line.starts_with("export type IpcStashRefusal = ")).unwrap();
    assert!(stash.contains("\"entryMoved\""), "{stash}");
}

#[test]
fn borrowed_errors_preserve_the_owned_wire_contract() {
    let error = Error::StashMutationRefused {
        operation: "apply_stash",
        reason: StashMutationRefusal::EntryMoved {
            index: 0,
            expected_oid: "old".into(),
            actual_oid: "new".into(),
        },
    };
    let borrowed = serde_json::to_value(IpcError::from(&error)).unwrap();
    let owned = serde_json::to_value(IpcError::from(error)).unwrap();
    assert_eq!(borrowed, owned);
    assert_eq!(borrowed["refusal"]["reason"], "entryMoved");
}

#[test]
fn provider_rate_limit_status_error_maps_to_provider_ipc_error() {
    let error = Error::RateLimited {
        provider: "gitlab".to_owned(),
        detail: "rate limited".to_owned(),
        reset_at: None,
    };
    let ipc = IpcError::from(&error);
    assert_eq!(ipc.code, IpcErrorCode::Provider);
    assert_eq!(serde_json::to_value(&ipc).unwrap()["code"], "provider");
    let ipc_owned = IpcError::from(error);
    assert_eq!(ipc_owned.code, IpcErrorCode::Provider);
}

#[test]
fn youtrack_rate_limit_exposes_a_distinct_ipc_code() {
    let error = Error::YouTrackRateLimited { retry_after_seconds: 23 };
    let ipc = IpcError::from(error);
    assert_eq!(ipc.code, IpcErrorCode::YouTrackRateLimited);
    assert_eq!(serde_json::to_value(&ipc).unwrap()["code"], "youtrack_rate_limited");
}

#[test]
fn stack_navigation_refusals_preserve_codes_and_serialize_only_discriminants() {
    use shared_errors::StackRejection as Reason;
    let cases = [
        (
            Reason::StackNavigationMarkersCorrupted { branch_name: "private/branch".into() },
            "stackNavigationMarkersCorrupted",
        ),
        (
            Reason::StackNavigationBodyTooLarge {
                branch_name: "private/branch".into(),
                size: 42,
                max: 40,
            },
            "stackNavigationBodyTooLarge",
        ),
        (
            Reason::StackNavigationBranchNameUnrenderable { branch_name: "private/branch".into() },
            "stackNavigationBranchNameUnrenderable",
        ),
        (
            Reason::StackNavigationPositionOutOfRange {
                branch_name: "private/branch".into(),
                index: 3,
                count: 2,
            },
            "stackNavigationPositionOutOfRange",
        ),
        (
            Reason::StackNavigationJoinWithoutSecondaryParents {
                branch_name: "private/branch".into(),
            },
            "stackNavigationJoinWithoutSecondaryParents",
        ),
    ];
    let source = include_str!("../../crates/shared-errors/src/stack.rs");
    let variants = stack_rejection_variants(source);
    let navigation_count = variants
        .iter()
        .filter(|variant| variant.ident.to_string().starts_with("StackNavigation"))
        .count();
    assert!(navigation_count > 0);
    assert_eq!(cases.len(), navigation_count);
    assert_eq!(
        source_variant_count(source, "StackRejection"),
        source_variant_count(
            include_str!("../../crates/shared-types/src/ipc_refusal.rs"),
            "IpcStackRefusal"
        )
    );
    assert_eq!(source_variant_count(source, "StackRejection"), STACK_REFUSAL_VARIANTS);
    for (reason, wire_reason) in cases {
        assert_mapping(Error::Stack { reason }, IpcErrorCode::Stack, "stack", wire_reason);
    }
    let land_cases = [
        (Reason::LandEmpty { stack_id: "private-stack".into() }, "landEmpty"),
        (
            Reason::LandTrunkUnavailable {
                remote: "private-remote".into(),
                trunk_branch: "private-trunk".into(),
            },
            "landTrunkUnavailable",
        ),
        (
            Reason::LandHeadsOutsideTrunk {
                remote: "private-remote".into(),
                trunk_branch: "private-trunk".into(),
                branches: vec!["private-branch".into()],
            },
            "landHeadsOutsideTrunk",
        ),
        (Reason::LandBindingMissing { branch_name: "private-branch".into() }, "landBindingMissing"),
        (
            Reason::LandProviderUnsupported { provider: "private-provider".into() },
            "landProviderUnsupported",
        ),
        (Reason::LandPreviewStale { stack_id: "private-stack".into() }, "landPreviewStale"),
        (
            Reason::LandSourceRepositoryMismatch {
                branch_name: "private-branch".into(),
                number: 42,
            },
            "landSourceRepositoryMismatch",
        ),
    ];
    let land_count =
        variants.iter().filter(|variant| variant.ident.to_string().starts_with("Land")).count();
    assert!(land_count > 0);
    assert_eq!(land_cases.len(), land_count);
    for (reason, wire_reason) in land_cases {
        assert_mapping(Error::Stack { reason }, IpcErrorCode::Stack, "stack", wire_reason);
    }
    assert_mapping(
        Error::Stack {
            reason: Reason::ProviderBindingAmbiguous { branch_name: "private-branch".into() },
        },
        IpcErrorCode::Stack,
        "stack",
        "providerBindingAmbiguous",
    );
    assert_mapping(
        Error::Stack {
            reason: Reason::ProviderBindingBaseMismatch {
                branch_name: "private-branch".into(),
                expected_base: "private-parent".into(),
                observed_base: "private-observed".into(),
            },
        },
        IpcErrorCode::Stack,
        "stack",
        "providerBindingBaseMismatch",
    );
    assert_mapping(
        Error::Stack { reason: Reason::StackSyncStale { stack_id: "private-stack".into() } },
        IpcErrorCode::Stack,
        "stack",
        "stackSyncStale",
    );
}

#[test]
fn missing_stack_view_repository_has_a_typed_unavailable_code() {
    let error = IpcError::from(Error::RepositoryPathUnavailable {
        path: "/private/missing-stack-worktree".into(),
    });
    assert_eq!(error.code, IpcErrorCode::RepositoryPathUnavailable);
    assert_eq!(serde_json::to_value(error).unwrap()["code"], "repository_path_unavailable");
}

#[test]
fn stack_submission_refusals_preserve_codes_and_serialize_only_discriminants() {
    use shared_errors::StackRejection as Reason;
    let cases = [
        (
            Reason::StackSubmissionBaseUnavailable { branch_name: "private-branch".into() },
            "stackSubmissionBaseUnavailable",
        ),
        (
            Reason::StackSubmissionNothingToSubmit { stack_id: "private-stack".into() },
            "stackSubmissionNothingToSubmit",
        ),
        (
            Reason::StackSubmissionPreviewStale { stack_id: "private-stack".into() },
            "stackSubmissionPreviewStale",
        ),
        (
            Reason::StackSubmissionInterrupted { operation_id: "private-operation".into() },
            "stackSubmissionInterrupted",
        ),
        (
            Reason::StackSubmissionProviderAccountUnavailable {
                account_id: "private-account".into(),
            },
            "stackSubmissionProviderAccountUnavailable",
        ),
        (
            Reason::StackSubmissionUnboundChangeRequest { change_request_number: 42 },
            "stackSubmissionUnboundChangeRequest",
        ),
    ];
    let source = include_str!("../../crates/shared-errors/src/stack.rs");
    let variants = stack_rejection_variants(source);
    let submission_count = variants
        .iter()
        .filter(|variant| variant.ident.to_string().starts_with("StackSubmission"))
        .count();
    assert!(submission_count > 0);
    assert_eq!(submission_count, STACK_SUBMISSION_REFUSAL_VARIANTS);
    assert_eq!(cases.len(), submission_count);
    assert_eq!(
        source_variant_count(source, "StackRejection"),
        source_variant_count(
            include_str!("../../crates/shared-types/src/ipc_refusal.rs"),
            "IpcStackRefusal"
        )
    );
    for (reason, wire_reason) in cases {
        assert_mapping(Error::Stack { reason }, IpcErrorCode::Stack, "stack", wire_reason);
    }
    assert_mapping(
        Error::Stack {
            reason: Reason::StackProviderBindingPreviewStale { stack_id: "private-stack".into() },
        },
        IpcErrorCode::Stack,
        "stack",
        "stackProviderBindingPreviewStale",
    );
}

#[test]
fn untracked_checkout_collision_preserves_a_typed_stack_refusal() {
    let reason = shared_errors::StackRejection::StackCheckoutRefreshUntrackedCollision {
        branch_name: "stack/c".into(),
        worktree_path: "/worktrees/c".into(),
        untracked_path: "a/b/notes.txt".into(),
    };
    assert_mapping(
        Error::Stack { reason },
        IpcErrorCode::Stack,
        "stack",
        "stackCheckoutRefreshUntrackedCollision",
    );
}

#[test]
fn partial_stack_refresh_serializes_typed_outcomes_and_stack_code() {
    let error = Error::StackCheckoutRefreshFailed {
        branch: "stack/c".into(),
        path: "/worktrees/c".into(),
        completed_paths: vec!["/worktrees/b".into()],
        untouched_paths: vec!["/worktrees/d".into()],
        source: Box::new(Error::Git { operation: "checkout", detail: "index locked".into() }),
    };
    let ipc = IpcError::from(error);
    assert_eq!(ipc.code, IpcErrorCode::Stack);
    assert_eq!(
        serde_json::to_value(ipc).unwrap()["refusal"],
        json!({
            "kind": "stackCheckoutRefreshFailed",
            "completedPaths": ["/worktrees/b"],
            "failedPath": "/worktrees/c",
            "untouchedPaths": ["/worktrees/d"],
        })
    );
}

#[test]
fn stack_import_membership_refusals_preserve_codes_and_serialize_only_discriminants() {
    use shared_errors::StackRejection as Reason;
    let cases = [
        (
            Reason::ForeignMembershipChoiceUnoffered {
                tool: "gh-stack".into(),
                branch_name: "private/branch".into(),
            },
            "foreignMembershipChoiceUnoffered",
        ),
        (
            Reason::ForeignMembershipChoiceDuplicated {
                tool: "gh-stack".into(),
                branch_name: "private/branch".into(),
            },
            "foreignMembershipChoiceDuplicated",
        ),
        (
            Reason::ForeignMembershipChoiceUnanswered {
                tool: "gh-stack".into(),
                branch_name: "private/branch".into(),
            },
            "foreignMembershipChoiceUnanswered",
        ),
    ];
    let source = include_str!("../../crates/shared-errors/src/stack.rs");
    let variants = stack_rejection_variants(source);
    let membership_count = variants
        .iter()
        .filter(|variant| variant.ident.to_string().starts_with("ForeignMembershipChoice"))
        .count();
    assert!(membership_count > 0);
    assert_eq!(cases.len(), membership_count);
    for (reason, wire_reason) in cases {
        assert_mapping(Error::Stack { reason }, IpcErrorCode::Stack, "stack", wire_reason);
    }
}

#[test]
fn branch_hygiene_refusals_preserve_codes_and_serialize_only_discriminants() {
    use shared_errors::BranchHygieneRejection as Reason;
    let cases = [
        (Reason::BaseRefMalformed, "baseRefMalformed"),
        (Reason::BaseRefUnresolved { base_ref: "origin/main".into() }, "baseRefUnresolved"),
        (Reason::TooManyLocalBranches { count: 6, max: 5 }, "tooManyLocalBranches"),
        (Reason::TooManyWorktrees { count: 4, max: 3 }, "tooManyWorktrees"),
        (Reason::ScanBoundOutOfRange { bound: 0, min: 1, max: 5 }, "scanBoundOutOfRange"),
        (
            Reason::BranchDetectionRefused {
                branch_name: "wip/amended".into(),
                tip_oid: "0".repeat(40),
                reason: Box::new(shared_errors::StackRejection::AncestryWalkBoundExceeded {
                    descendant_oid: "0".repeat(40),
                    max_commits: 7,
                }),
            },
            "branchDetectionRefused",
        ),
        (Reason::RefNameNotUtf8 { ref_name: "refs/heads/broken".into() }, "refNameNotUtf8"),
    ];
    let source = include_str!("../../crates/shared-errors/src/branch_hygiene.rs");
    let rejection_count = source_variant_count(source, "BranchHygieneRejection");
    assert!(rejection_count > 0);
    assert_eq!(cases.len(), rejection_count);
    assert_eq!(
        rejection_count,
        source_variant_count(
            include_str!("../../crates/shared-types/src/ipc_refusal.rs"),
            "IpcBranchHygieneRefusal"
        )
    );
    for (reason, wire_reason) in cases {
        assert_mapping(
            Error::BranchHygiene { reason },
            IpcErrorCode::BranchHygiene,
            "branchHygiene",
            wire_reason,
        );
    }
}

#[test]
fn review_capture_refusals_preserve_codes_and_serialize_only_discriminants() {
    use shared_errors::ReviewCaptureRejection as Reason;
    let cases = [
        (Reason::ConnectionAccountChanged, "connectionAccountChanged"),
        (Reason::ProviderKindMismatch, "providerKindMismatch"),
        (Reason::AccountScopeMismatch, "accountScopeMismatch"),
        (Reason::RepositoryMismatch, "repositoryMismatch"),
        (Reason::ChangeRequestMismatch, "changeRequestMismatch"),
        (Reason::NumberMismatch, "numberMismatch"),
        (Reason::NumberOutOfRange, "numberOutOfRange"),
        (Reason::BeforeFenceRepositoryMismatch, "beforeFenceRepositoryMismatch"),
        (Reason::AfterFenceRepositoryMismatch, "afterFenceRepositoryMismatch"),
        (Reason::FenceChangedDuringCapture, "fenceChangedDuringCapture"),
        (Reason::HeadMoved, "headMoved"),
        (Reason::CandidateBaseUnavailable, "candidateBaseUnavailable"),
        (Reason::GitlabDiffBaseUnavailable, "gitlabDiffBaseUnavailable"),
        (Reason::DuplicatePath, "duplicatePath"),
        (Reason::LocalRepositoryRequired, "localRepositoryRequired"),
        (Reason::LocalComparisonUnavailable, "localComparisonUnavailable"),
        (Reason::InventoryProtocolBytesExceeded, "inventoryProtocolBytesExceeded"),
        (Reason::InventoryProviderTruncated, "inventoryProviderTruncated"),
        (Reason::InventoryCursorRepeated, "inventoryCursorRepeated"),
        (Reason::InventoryCountMismatch, "inventoryCountMismatch"),
    ];
    let rejection_count = source_variant_count(
        include_str!("../../crates/shared-errors/src/review_capture.rs"),
        "ReviewCaptureRejection",
    );
    assert!(rejection_count > 1, "a single-clause capture rejection cannot diagnose a refusal");
    assert_eq!(cases.len(), rejection_count);
    assert_eq!(
        rejection_count,
        source_variant_count(
            include_str!("../../crates/shared-types/src/ipc_refusal.rs"),
            "IpcReviewCaptureRefusal"
        )
    );
    for (reason, wire_reason) in cases {
        assert_mapping(
            Error::ReviewCapture { reason },
            IpcErrorCode::ReviewCaptureRejected,
            "reviewCapture",
            wire_reason,
        );
    }
}

#[test]
fn review_order_rule_refusals_preserve_codes_and_name_the_table_they_came_from() {
    use shared_errors::{ReviewOrderRuleSource as Source, ReviewOrderRulesRejection as Reason};
    let cases = [
        (Reason::UnsupportedVersion { version: 2 }, "unsupportedVersion"),
        (Reason::RelationWeightsNotCanonical, "relationWeightsNotCanonical"),
        (Reason::SignalWeightsNotCanonical, "signalWeightsNotCanonical"),
        (
            Reason::RelationWeightOutOfRange { relation_kind: "sameSymbol".to_owned(), weight: 0 },
            "relationWeightOutOfRange",
        ),
        (
            Reason::SignalWeightOutOfRange { signal: "churn".to_owned(), weight: 0 },
            "signalWeightOutOfRange",
        ),
        (
            Reason::SignalWeightSignReversed { signal: "churn".to_owned(), weight: -1 },
            "signalWeightSignReversed",
        ),
        (Reason::ScoreFloorsNotOrdered { primary: 1, secondary: 2 }, "scoreFloorsNotOrdered"),
        (Reason::StackSizeBoundsInvalid { minimum: 9, maximum: 2 }, "stackSizeBoundsInvalid"),
        (Reason::SymbolFanoutOutOfRange { maximum: 0 }, "symbolFanoutOutOfRange"),
        (Reason::DerivationRuleCountExceeded { count: 2, limit: 1 }, "derivationRuleCountExceeded"),
        (Reason::DerivationGlobRejected { glob: "../escape".to_owned() }, "derivationGlobRejected"),
        (Reason::OverrideCountExceeded { count: 2, limit: 1 }, "overrideCountExceeded"),
        (
            Reason::OverrideRepositoryRepeated { repository_remote_id: "42".to_owned() },
            "overrideRepositoryRepeated",
        ),
        (
            Reason::OverrideRepositoryInvalid { repository_remote_id: String::new() },
            "overrideRepositoryInvalid",
        ),
    ];
    let rejection_count = source_variant_count(
        include_str!("../../crates/shared-errors/src/review_order_rules.rs"),
        "ReviewOrderRulesRejection",
    );
    assert!(rejection_count > 1, "a single-clause rule rejection cannot diagnose a refusal");
    assert_eq!(cases.len(), rejection_count);
    assert_eq!(
        rejection_count,
        source_variant_count(
            include_str!("../../crates/shared-types/src/ipc_refusal.rs"),
            "IpcReviewOrderRulesRefusal"
        )
    );
    let sources = [
        (Source::Global, "global"),
        (
            Source::RepositoryOverride { repository_remote_id: "42".to_owned() },
            "repositoryOverride",
        ),
    ];
    assert_eq!(
        sources.len(),
        source_variant_count(
            include_str!("../../crates/shared-errors/src/review_order_rules.rs"),
            "ReviewOrderRuleSource"
        )
    );
    assert_eq!(
        sources.len(),
        source_variant_count(
            include_str!("../../crates/shared-types/src/ipc_refusal.rs"),
            "IpcReviewOrderRuleSource"
        )
    );
    for (table_source, wire_source) in sources {
        for (reason, wire_reason) in cases.clone() {
            let error = Error::ReviewOrderRules { table_source: table_source.clone(), reason };
            let message = error.to_string();
            let ipc = IpcError::from(error);
            assert_eq!(ipc.code, IpcErrorCode::ReviewOrderRulesRejected);
            assert_eq!(
                serde_json::to_value(ipc).unwrap(),
                json!({
                    "code": IpcErrorCode::ReviewOrderRulesRejected,
                    "message": message,
                    "refusal": {
                        "kind": "reviewOrderRules",
                        "tableSource": wire_source,
                        "reason": wire_reason,
                    },
                })
            );
        }
    }
}

#[test]
fn ipc_refusal_mirrors_every_domain_rejection_variant() {
    use shared_errors::DependencyInsightsRejection as Reason;
    let cases = [
        (Reason::BundleOverBudget { bytes: 3, limit: 2 }, "bundleOverBudget"),
        (
            Reason::BundleOriginRejected { origin: "https://registry.npmjs.org".to_owned() },
            "bundleOriginRejected",
        ),
        (
            Reason::BundleDigestMismatch { expected: "a".repeat(64), observed: "b".repeat(64) },
            "bundleDigestMismatch",
        ),
        (
            Reason::ArchiveEntryPathRejected { entry: "../escape/all.json".to_owned() },
            "archiveEntryPathRejected",
        ),
        (
            Reason::ArchiveEntryOverCap { entry: "npm/GHSA.json".to_owned(), bytes: 3, limit: 2 },
            "archiveEntryOverCap",
        ),
        (
            Reason::AdvisoryRecordInvalid {
                identifier: "GHSA-aaaa".to_owned(),
                detail: "no affected ranges".to_owned(),
            },
            "advisoryRecordInvalid",
        ),
        (
            Reason::ManifestParseFailed {
                manifest: "package.json".to_owned(),
                detail: "unexpected token".to_owned(),
            },
            "manifestParseFailed",
        ),
        (
            Reason::LockfileParseFailed {
                lockfile: "Cargo.lock".to_owned(),
                detail: "unexpected table".to_owned(),
            },
            "lockfileParseFailed",
        ),
        (
            Reason::WorkspaceRootNotResolvable { manifest: "packages/app/package.json".to_owned() },
            "workspaceRootNotResolvable",
        ),
        (Reason::OnlineScanDisabled, "onlineScanDisabled"),
        (Reason::CorpusAbsent, "corpusAbsent"),
        (
            Reason::CorpusStaleBeyondHorizon { age_hours: 200, horizon_hours: 168 },
            "corpusStaleBeyondHorizon",
        ),
        (
            Reason::CorpusSyncFailed { failures: "npm: archive rejected".to_owned() },
            "corpusSyncFailed",
        ),
        (Reason::TokenRequiredButAbsent { ecosystem: "npm".to_owned() }, "tokenRequiredButAbsent"),
        (
            Reason::RequestSuperseded { request: "private-request-id".to_owned() },
            "requestSuperseded",
        ),
        (
            Reason::AdvisorySourceUnconfigured { advisory_source: "osvBulkExport".to_owned() },
            "advisorySourceUnconfigured",
        ),
        (Reason::EcosystemDisabled { ecosystem: "cratesIo".to_owned() }, "ecosystemDisabled"),
        (Reason::EnabledEcosystemsNotCanonical, "enabledEcosystemsNotCanonical"),
        (
            Reason::CorpusBudgetOutOfRange { bytes: 1, minimum: 2, maximum: 3 },
            "corpusBudgetOutOfRange",
        ),
        (
            Reason::SyncCadenceOutOfRange { hours: 0, minimum: 1, maximum: 720 },
            "syncCadenceOutOfRange",
        ),
        (Reason::UnsupportedSchemaVersion { version: 2 }, "unsupportedSchemaVersion"),
        (
            Reason::PrivateSourceNotTransmittable { package_source: "git".to_owned() },
            "privateSourceNotTransmittable",
        ),
        (Reason::DependencyNameTooLong { length: 600, limit: 512 }, "dependencyNameTooLong"),
        (
            Reason::ReleasePackageNameInvalid { ecosystem: "npm".into() },
            "releasePackageNameInvalid",
        ),
        (
            Reason::ReleaseOriginRejected { origin: "http://invalid.test".into() },
            "releaseOriginRejected",
        ),
        (Reason::ReleaseResponseOverCap { bytes: 3, limit: 2 }, "releaseResponseOverCap"),
        (
            Reason::ReleasePayloadInvalid { ecosystem: "npm".into(), detail: "invalid".into() },
            "releasePayloadInvalid",
        ),
        (
            Reason::ReleaseRequestFailed { ecosystem: "npm".into(), detail: "failed".into() },
            "releaseRequestFailed",
        ),
        (
            Reason::ReleaseHttpStatusRejected { ecosystem: "npm".into(), status: 503 },
            "releaseHttpStatusRejected",
        ),
        (
            Reason::ReleaseRateLimited { ecosystem: "npm".into(), retry_after_seconds: Some(60) },
            "releaseRateLimited",
        ),
    ];
    let rejection_count = source_variant_count(
        include_str!("../../crates/shared-errors/src/dependency_insights_rules.rs"),
        "DependencyInsightsRejection",
    );
    assert!(
        rejection_count >= MIN_DEPENDENCY_REFUSAL_VARIANTS,
        "release and advisory refusals must remain distinct"
    );
    assert_eq!(cases.len(), rejection_count);
    assert_eq!(
        rejection_count,
        source_variant_count(
            include_str!("../../crates/shared-types/src/ipc_refusal.rs"),
            "IpcDependencyInsightsRefusal"
        )
    );
    for (reason, wire_reason) in cases {
        assert_mapping(
            Error::DependencyInsights { reason },
            IpcErrorCode::DependencyInsightsRejected,
            "dependencyInsights",
            wire_reason,
        );
    }
}

#[test]
fn carried_branch_refusal_names_the_branch_and_serializes_only_its_discriminant() {
    let branch_name = "private/carried";
    let new_commit = "c".repeat(40);
    let reason = shared_errors::StackRejection::RestackCarriedBranchAdvanced {
        branch_name: branch_name.into(),
        expected_oid: "e".repeat(40),
        new_commits: vec![new_commit.clone()],
    };
    let message = reason.to_string();
    assert!(message.contains(branch_name));
    assert!(message.contains(&new_commit));
    assert_mapping(
        Error::Stack { reason },
        IpcErrorCode::Stack,
        "stack",
        "restackCarriedBranchAdvanced",
    );
}
