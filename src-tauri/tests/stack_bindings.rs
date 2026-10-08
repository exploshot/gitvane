const STACK_CONTRACT_TYPES: [&str; 48] = [
    "Stack",
    "StackListing",
    "StackDiscoveryCandidate",
    "StackDiscoveryRejection",
    "IpcStackRefusal",
    "StackId",
    "StackForeignSnapshot",
    "StackMergedParent",
    "StackNativeChainOverride",
    "StackStepAction",
    "StackEdge",
    "StackNode",
    "StackProvenance",
    "StackProviderBinding",
    "StackImportPreview",
    "StackImportOutcome",
    "StackImportVerificationIssue",
    "StackImportVerificationReason",
    "StackImportRecord",
    "StackNodeOutcome",
    "StackOperation",
    "StackOperationState",
    "StackPause",
    "StackPauseReason",
    "StackPreview",
    "StackProviderProjection",
    "StackBackupRestore",
    "StackRestoredRef",
    "StackRestorePoint",
    "StackRestorePointBranch",
    "StackRestorePointRefusal",
    "StackRestorePointStatus",
    "StackCheckoutRefresh",
    "StackRefreshedCheckout",
    "StackNavigationView",
    "StackNavigationJoin",
    "StackNavigationLink",
    "StackNavigationPosition",
    "StackSubmissionPreviewRequest",
    "StackSubmissionPreview",
    "ConfirmStackSubmissionRequest",
    "StackSubmissionReceipt",
    "StackSubmissionOutcome",
    "StackSubmissionRejection",
    "StackSubmissionAction",
    "StackSubmissionLayer",
    "StackSubmissionRemoteTip",
    "StackSubmissionUncertainDelivery",
];

#[test]
fn stack_contract_exports_camel_case_dag_types_once() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("bindings.ts");
    ngg::specta_builder().export(ngg::specta_typescript_config(), &output).unwrap();
    let bindings = std::fs::read_to_string(output).unwrap();
    let declarations: Vec<&str> =
        bindings.lines().filter(|line| line.starts_with("export type ")).collect();
    assert!(declarations.len() > STACK_CONTRACT_TYPES.len());
    for name in STACK_CONTRACT_TYPES {
        assert_eq!(
            declarations
                .iter()
                .filter(|line| line.starts_with(&format!("export type {name} =")))
                .count(),
            1,
            "{name}"
        );
    }
    let edge =
        declarations.iter().find(|line| line.starts_with("export type StackEdge =")).unwrap();
    for field in
        ["childBranch: string", "parentBranch: string", "forkOid: string", "primary: boolean"]
    {
        assert!(edge.contains(field), "{field}");
    }
    let binding = declarations
        .iter()
        .find(|line| line.starts_with("export type StackProviderBinding ="))
        .unwrap();
    assert!(binding.contains("sourceRepositoryId: string | null"));
    let outcome = declarations
        .iter()
        .find(|line| line.starts_with("export type StackNodeOutcome ="))
        .unwrap();
    for kind in ["inSync", "parentMerged", "orphaned", "joinBlocked"] {
        assert!(outcome.contains(&format!("kind: \"{kind}\"")), "{kind}");
    }
    assert!(outcome.contains("unmergedSecondaryParents: string[]"));
    assert!(outcome.contains("mergedParents: StackMergedParent[]"));
    assert!(outcome.contains("movedParents: string[]"));
    for snake_case in ["unmerged_secondary_parents", "moved_parents", "merged_parents"] {
        assert!(!outcome.contains(snake_case), "{snake_case}");
    }

    let declaration = |name: &str| {
        declarations
            .iter()
            .find(|line| line.starts_with(&format!("export type {name} =")))
            .unwrap()
            .to_string()
    };
    let expectations: [(&str, &[&str], &[&str]); 17] = [
        (
            "IpcStackRefusal",
            &["\"reparentEdgeMismatch\"", "\"restackCarriedBranchAdvanced\""],
            &["\"RestackCarriedBranchAdvanced\""],
        ),
        (
            "StackStepAction",
            &[
                "kind: \"refUpdate\"",
                "expectedOid: string",
                "backupRef: string",
                "kind: \"push\"",
                "expectedRemoteOid: string | null",
                "kind: \"retargetBase\"",
                "changeRequestNumber: number",
                "targetBranch: string",
                "refName: string",
                "newOid: string",
                "remoteName: string",
                "kind: \"recordImport\"",
                "importedStackId: StackId",
                "kind: \"leasePush\"",
                "leaseFence: StackSubmissionRemoteTip",
                "kind: \"submissionRetargetBase\"",
                "projectedBase: StackProjectedBase",
                "kind: \"unstackPullRequest\"",
                "kind: \"addToNativeStack\"",
                "kind: \"createNativeStack\"",
                "projectedChain: StackProjectedChain",
                "bindings: StackProviderBinding[]",
            ],
            &[
                "ref_name",
                "expected_oid",
                "new_oid",
                "backup_ref",
                "remote_name",
                "expected_remote_oid",
                "change_request_number",
                "target_branch",
                "imported_stack_id",
            ],
        ),
        (
            "StackOperationState",
            &["kind: \"paused\"", "pauses: StackPause[]", "kind: \"failed\"", "detail: string"],
            &[],
        ),
        (
            "StackPause",
            &[
                "branchName: string",
                "worktreePath: string",
                "conflictedPaths: string[]",
                "divergedPaths: string[]",
                "blockedDescendants: string[]",
                "reason: StackPauseReason",
            ],
            &["pauseReason"],
        ),
        (
            "StackPauseReason",
            &["\"conflict\"", "\"joinTreeDiverged\"", "\"cancelled\""],
            &["\"Conflict\""],
        ),
        (
            "StackProvenance",
            &[
                "kind: \"native\"",
                "kind: \"imported\"",
                "record: StackImportRecord",
                "kind: \"discoveredFromProvider\"",
            ],
            &["tool:"],
        ),
        (
            "StackImportRecord",
            &["snapshot: StackForeignSnapshot", "importedAtUnixMs: number"],
            &["tool:", "importedAt:"],
        ),
        (
            "StackImportPreview",
            &[
                "snapshot: StackForeignSnapshot",
                "membershipChoices: StackMembershipChoice[]",
                "bindingHints: StackImportBindingHint[]",
                "frozenBranches: string[]",
            ],
            &["tool:", "snapshotDigest"],
        ),
        (
            "StackImportOutcome",
            &[
                "record: StackImportRecord",
                "importedStacks: Stack[]",
                "rewrittenStacks: Stack[]",
                "removedStackIds: StackId[]",
                "verificationIssues: StackImportVerificationIssue[]",
            ],
            &[
                "imported_stacks",
                "rewritten_stacks",
                "removed_stack_ids",
                "unverifiedBindingHints",
                "verification_issues",
            ],
        ),
        (
            "StackImportVerificationIssue",
            &["hint: StackImportBindingHint", "reason: StackImportVerificationReason"],
            &["change_request_number"],
        ),
        (
            "StackImportVerificationReason",
            &["\"rateLimited\"", "\"unauthorized\"", "\"ambiguous\""],
            &["\"RateLimited\""],
        ),
        (
            "Stack",
            &["id: StackId", "nativeChainOverrides: StackNativeChainOverride[]"],
            &["importRecord"],
        ),
        (
            "StackOperation",
            &["createdAtUnixMs: number", "updatedAtUnixMs: number", "stackId: StackId"],
            &["createdAt:", "updatedAt:"],
        ),
        (
            "StackRestorePointRefusal",
            &[
                "\"invalidRef\"",
                "\"operationInFlight\"",
                "\"checkoutStale\"",
                "\"checkoutStaleUnrefreshable\"",
                "\"checkoutMissing\"",
                "\"alreadyApplied\"",
            ],
            &[
                "\"InvalidRef\"",
                "\"OperationInFlight\"",
                "\"CheckoutStale\"",
                "\"CheckoutStaleUnrefreshable\"",
                "\"CheckoutMissing\"",
                "\"AlreadyApplied\"",
            ],
        ),
        // see NGG-453: the navigation view crosses IPC, so its join gate has
        // to reach the frontend under its camelCase wire name.
        (
            "StackNavigationJoin",
            &["secondaryParents: StackNavigationLink[]", "gateOpen: boolean"],
            &["secondary_parents", "gate_open"],
        ),
        (
            "StackNavigationView",
            &[
                "stackId: StackId",
                "branchName: string",
                "position: StackNavigationPosition",
                "parents: StackNavigationLink[]",
                "children: StackNavigationLink[]",
                "join: StackNavigationJoin | null",
            ],
            &["stack_id", "branch_name"],
        ),
        (
            "StackNavigationLink",
            &["branchName: string", "changeRequestNumber: number | null"],
            &["change_request_number"],
        ),
    ];
    let mut checked_fragments = 0;
    for (name, present, absent) in expectations {
        let exported = declaration(name);
        for fragment in present {
            assert!(exported.contains(fragment), "{name} lacks {fragment}: {exported}");
            checked_fragments += 1;
        }
        for fragment in absent {
            assert!(!exported.contains(fragment), "{name} still has {fragment}: {exported}");
            checked_fragments += 1;
        }
    }
    assert!(checked_fragments > expectations.len(), "{checked_fragments}");
}
