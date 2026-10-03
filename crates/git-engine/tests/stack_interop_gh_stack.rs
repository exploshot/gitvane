use crate::common;
use crate::stack_interop_support;

use std::collections::BTreeSet;
use std::path::PathBuf;

use common::bare_remote::{BareRemoteFixture, MAIN_BRANCH};
use git_engine::{
    FOREIGN_STACK_JSON_MAX_BYTES, confirm_foreign_stack_import, detect_foreign_stack,
    preview_foreign_stack_import,
};
use git2::Oid;
use serde_json::{Value, json};
use shared_errors::StackRejection;
use shared_types::{
    ForeignStackTool, StackId, StackImportBindingHint, StackMembershipChoice, StackMembershipKeep,
    StackProvenance, StackUnimportableItem, StackUnimportableReason,
};
use stack_interop_support::{
    IMPORTED_AT_UNIX_MS, PREVIEWED_AT_UNIX_MS, assert_files_unchanged, assert_validation,
    branch_commit, commit_on, edge_triples, file_states, git_dir, install_capture, main_tip,
    native_stack, node_names, ref_snapshot, repo_path, request, set_branch, stack_rejection,
};

const TOOL: ForeignStackTool = ForeignStackTool::GhStack;
const TOOL_LABEL: &str = "gh-stack";
const METADATA_FILE: &str = "gh-stack";
const BUSY_STATE_FILES: [&str; 2] = ["gh-stack-rebase-state", "gh-stack-modify-state"];
const UPSTREAM_SCHEMA: &str = include_str!("fixtures/stack_interop/gh_stack/schema.json");
const CAPTURED_DOCUMENT: &str = include_str!("fixtures/stack_interop/gh_stack/captured.json");
const EXPECTED_SCHEMA_PROPERTIES: usize = 15;
const CAPTURED_REFS: &str = include_str!("fixtures/stack_interop/gh_stack/captured_refs.txt");
const CAPTURED_BRANCH_ONE: &str = "layer-one";
const CAPTURED_BRANCH_TWO: &str = "layer-two";
const CAPTURED_MAIN_OID: &str = "05a4dc7fe74b6b7f7e95749243b013fb64d13640";
const CAPTURED_BRANCH_ONE_OID: &str = "80318d9a2373e323585985a18e9a02e176505634";
const EXPECTED_CAPTURED_REFS: usize = 3;
const EXPECTED_CAPTURED_BRANCHES: usize = 2;
const PULL_REQUEST_NUMBER: u64 = 7;
const BRANCH_A: &str = "stack/a";
const BRANCH_B: &str = "stack/b";
const BRANCH_C: &str = "stack/c";
const BRANCH_D: &str = "stack/d";
const INVALID_BRANCH: &str = "stack/bad..name";
const MISSING_BRANCH: &str = "stack/missing";
const EXISTING_STACK_ID: &str = "native-existing";
const REPOSITORY: &str = "octo/fixture";
const UNSUPPORTED_VERSION: u64 = 2;
const EXPECTED_LINEAR_NODES: usize = 3;
const EXPECTED_UNIMPORTABLE: usize = 4;
#[cfg(unix)]
const SYMLINK_SWAP_READ_ATTEMPTS: usize = 10_000;
#[cfg(unix)]
const SYMLINK_SWAP_PARTICIPANTS: usize = 2;
#[cfg(unix)]
const INVALID_SWAP_METADATA: &[u8] = b"{ invalid";

type PropertySets<'a> = Vec<BTreeSet<&'a str>>;

struct Linear {
    a: Oid,
    b: Oid,
    c: Oid,
}

fn linear(fixture: &BareRemoteFixture) -> Linear {
    let repo = &fixture.local;
    let a = branch_commit(repo, BRANCH_A, main_tip(repo));
    let b = branch_commit(repo, BRANCH_B, a);
    let c = branch_commit(repo, BRANCH_C, b);
    Linear { a, b, c }
}

fn metadata_path(fixture: &BareRemoteFixture) -> PathBuf {
    git_dir(fixture).join(METADATA_FILE)
}

fn branch_ref(name: &str, base: Option<Oid>) -> Value {
    match base {
        Some(base) => json!({ "branch": name, "base": base.to_string() }),
        None => json!({ "branch": name }),
    }
}

fn document(stacks: Vec<Value>) -> Value {
    json!({ "schemaVersion": 1, "repository": REPOSITORY, "stacks": stacks })
}

fn stack(branches: Vec<Value>) -> Value {
    json!({ "id": "stack-1", "trunk": { "branch": MAIN_BRANCH }, "branches": branches })
}

fn write_metadata(fixture: &BareRemoteFixture, value: &Value) {
    std::fs::write(metadata_path(fixture), serde_json::to_vec(value).unwrap()).unwrap();
}

fn write_linear_metadata(fixture: &BareRemoteFixture, linear: &Linear) {
    let main = main_tip(&fixture.local);
    write_metadata(
        fixture,
        &document(vec![stack(vec![
            json!({
                "branch": BRANCH_A,
                "head": linear.a.to_string(),
                "base": main.to_string(),
                "pullRequest": {
                    "number": PULL_REQUEST_NUMBER,
                    "url": "https://example.test/7",
                    "merged": false
                }
            }),
            branch_ref(BRANCH_B, Some(linear.a)),
            branch_ref(BRANCH_C, None),
        ])]),
    );
}

#[test]
fn linear_stack_is_detected_previewed_and_confirmed_without_writes() {
    let fixture = BareRemoteFixture::new("interop-gh-linear");
    let linear = linear(&fixture);
    write_linear_metadata(&fixture, &linear);
    let files = file_states(&[metadata_path(&fixture)]);
    let refs = ref_snapshot(&fixture.local);
    let main = main_tip(&fixture.local);

    let detection = detect_foreign_stack(repo_path(&fixture), TOOL).unwrap().unwrap();
    assert_eq!(detection.format, "gh-stack-json");
    assert_eq!(detection.version, "1");
    assert_eq!(detection.location, METADATA_FILE);

    let request = request(&fixture, TOOL);
    let preview = preview_foreign_stack_import(&request, &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert_eq!(preview.stacks.len(), 1);
    assert!(preview.unimportable.is_empty());
    assert!(preview.membership_choices.is_empty());
    assert_eq!(
        preview.binding_hints,
        [StackImportBindingHint {
            branch_name: BRANCH_A.to_string(),
            change_request_number: PULL_REQUEST_NUMBER,
        }]
    );
    assert!(preview.frozen_branches.is_empty());
    assert_eq!(preview.snapshot.detected_version, "1");
    assert_eq!(preview.snapshot.digest.len(), 64);
    let imported = &preview.stacks[0];
    assert!(imported.id.as_str().starts_with("imported-"));
    assert_eq!(node_names(imported), [BRANCH_A, BRANCH_B, BRANCH_C]);
    assert_eq!(imported.nodes.len(), EXPECTED_LINEAR_NODES);
    assert_eq!(
        edge_triples(imported),
        [
            (BRANCH_A.to_string(), MAIN_BRANCH.to_string(), main.to_string()),
            (BRANCH_B.to_string(), BRANCH_A.to_string(), linear.a.to_string()),
            (BRANCH_C.to_string(), BRANCH_B.to_string(), linear.b.to_string()),
        ]
    );
    assert_eq!(imported.nodes[2].tip_oid, linear.c.to_string());

    let plan =
        confirm_foreign_stack_import(&request, &[], &preview, &[], IMPORTED_AT_UNIX_MS).unwrap();
    assert_eq!(plan.record.snapshot, preview.snapshot);
    assert_eq!(plan.record.imported_at_unix_ms, IMPORTED_AT_UNIX_MS);
    assert_eq!(plan.imported_stacks.len(), 1);
    assert!(plan.rewritten_existing_stacks.is_empty());
    assert!(plan.emptied_existing_stack_ids.is_empty());
    let planned = &plan.imported_stacks[0];
    assert_eq!(planned.nodes, imported.nodes);
    assert_eq!(planned.edges, imported.edges);
    assert_eq!(planned.provenance, StackProvenance::Imported { record: plan.record.clone() });

    assert_files_unchanged(&files);
    assert_eq!(ref_snapshot(&fixture.local), refs);
}

#[test]
fn absent_metadata_is_not_detected_and_cannot_be_previewed() {
    let fixture = BareRemoteFixture::new("interop-gh-absent");
    assert_eq!(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap(), None);
    let error = preview_foreign_stack_import(&request(&fixture, TOOL), &[], PREVIEWED_AT_UNIX_MS)
        .unwrap_err();
    assert_validation(error);
}

#[test]
fn unsupported_schema_versions_are_rejected_with_the_found_version() {
    let fixture = BareRemoteFixture::new("interop-gh-unsupported");
    let cases = [
        (
            json!({ "schemaVersion": UNSUPPORTED_VERSION, "repository": REPOSITORY, "stacks": [] }),
            "2",
        ),
        (json!({ "repository": REPOSITORY, "stacks": [] }), "none"),
        (
            json!({ "schemaVersion": 1, "repository": REPOSITORY, "stacks": [], "future": true }),
            "1 with unknown fields",
        ),
    ];
    assert_eq!(cases.len(), 3);
    for (value, expected_found) in cases {
        write_metadata(&fixture, &value);
        let rejection =
            stack_rejection(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());
        assert_eq!(
            rejection,
            StackRejection::ForeignSchemaUnsupported {
                tool: TOOL_LABEL.to_string(),
                found: expected_found.to_string(),
            }
        );
    }
}

#[test]
fn rebase_and_modify_state_files_report_the_tool_busy() {
    let fixture = BareRemoteFixture::new("interop-gh-busy");
    let linear = linear(&fixture);
    write_linear_metadata(&fixture, &linear);
    assert!(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap().is_some());
    let mut checked = 0_usize;
    for state_file in BUSY_STATE_FILES {
        let path = git_dir(&fixture).join(state_file);
        std::fs::write(&path, b"{}").unwrap();
        let rejection =
            stack_rejection(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());
        assert_eq!(rejection, StackRejection::ForeignToolBusy { tool: TOOL_LABEL.to_string() });
        std::fs::remove_file(&path).unwrap();
        checked += 1;
    }
    assert_eq!(checked, BUSY_STATE_FILES.len());
}

#[test]
fn malformed_and_oversized_metadata_is_rejected() {
    let fixture = BareRemoteFixture::new("interop-gh-malformed");
    let path = metadata_path(&fixture);

    std::fs::write(&path, b"{ not json").unwrap();
    assert_validation(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());

    write_metadata(&fixture, &json!({ "schemaVersion": 1, "repository": 5, "stacks": [] }));
    assert_validation(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());

    let oversized = vec![b' '; usize::try_from(FOREIGN_STACK_JSON_MAX_BYTES).unwrap() + 1];
    std::fs::write(&path, oversized).unwrap();
    assert_validation(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());
}

#[cfg(unix)]
#[test]
fn symlinked_metadata_is_rejected() {
    let fixture = BareRemoteFixture::new("interop-gh-symlink");
    let target = fixture.root().join("outside-metadata.json");
    std::fs::write(&target, serde_json::to_vec(&document(Vec::new())).unwrap()).unwrap();
    std::os::unix::fs::symlink(&target, metadata_path(&fixture)).unwrap();
    assert_validation(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap_err());
}

#[cfg(unix)]
#[test]
fn swapped_metadata_symlink_never_imports_target() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Barrier};

    let fixture = BareRemoteFixture::new("interop-gh-swapped-symlink");
    let path = metadata_path(&fixture);
    let target = fixture.root().join("outside-metadata.json");
    let staged = fixture.root().join("staged-metadata.json");
    let valid = serde_json::to_vec(&document(Vec::new())).unwrap();
    std::fs::write(&path, &valid).unwrap();
    assert!(detect_foreign_stack(repo_path(&fixture), TOOL).unwrap().is_some());
    std::fs::write(&path, INVALID_SWAP_METADATA).unwrap();
    std::fs::write(&target, valid).unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let barrier = Arc::new(Barrier::new(SYMLINK_SWAP_PARTICIPANTS));
    let worker_stop = Arc::clone(&stop);
    let worker_barrier = Arc::clone(&barrier);
    let worker = std::thread::spawn(move || -> usize {
        worker_barrier.wait();
        let mut swaps = 0_usize;
        while !worker_stop.load(Ordering::Relaxed) {
            std::fs::rename(&path, &staged).unwrap();
            std::os::unix::fs::symlink(&target, &path).unwrap();
            std::fs::remove_file(&path).unwrap();
            std::fs::rename(&staged, &path).unwrap();
            swaps += 1;
        }
        swaps
    });

    barrier.wait();
    let mut imported_targets = 0_usize;
    for _ in 0..SYMLINK_SWAP_READ_ATTEMPTS {
        if matches!(detect_foreign_stack(repo_path(&fixture), TOOL), Ok(Some(_))) {
            imported_targets += 1;
        }
    }
    stop.store(true, Ordering::Relaxed);
    let swaps = worker.join().unwrap();
    assert!(swaps > 0);
    assert_eq!(imported_targets, 0);
}

#[test]
fn unimportable_branches_are_listed_with_their_reasons() {
    let fixture = BareRemoteFixture::new("interop-gh-unimportable");
    let repo = &fixture.local;
    let linear = linear(&fixture);
    let unrelated = commit_on(repo, &[main_tip(repo)], "unrelated");
    set_branch(repo, BRANCH_D, commit_on(repo, &[main_tip(repo)], BRANCH_D));
    write_metadata(
        &fixture,
        &document(vec![
            stack(vec![
                branch_ref(BRANCH_A, None),
                branch_ref(INVALID_BRANCH, None),
                branch_ref(BRANCH_B, None),
                branch_ref(MISSING_BRANCH, None),
            ]),
            stack(vec![branch_ref(BRANCH_D, Some(unrelated))]),
            stack(vec![branch_ref(BRANCH_C, Some(linear.b))]),
        ]),
    );

    let preview =
        preview_foreign_stack_import(&request(&fixture, TOOL), &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert!(preview.unimportable.len() >= EXPECTED_UNIMPORTABLE);
    assert_eq!(
        preview.unimportable,
        [
            StackUnimportableItem {
                branch_name: INVALID_BRANCH.to_string(),
                parent_branch: Some(BRANCH_A.to_string()),
                reason: StackUnimportableReason::BranchNameInvalid,
            },
            StackUnimportableItem {
                branch_name: BRANCH_B.to_string(),
                parent_branch: Some(INVALID_BRANCH.to_string()),
                reason: StackUnimportableReason::ParentMissing,
            },
            StackUnimportableItem {
                branch_name: MISSING_BRANCH.to_string(),
                parent_branch: Some(BRANCH_B.to_string()),
                reason: StackUnimportableReason::BranchMissing,
            },
            StackUnimportableItem {
                branch_name: BRANCH_D.to_string(),
                parent_branch: Some(MAIN_BRANCH.to_string()),
                reason: StackUnimportableReason::ForkNotAncestor,
            },
        ]
    );
    assert_eq!(preview.stacks.len(), 2);
    assert_eq!(node_names(&preview.stacks[0]), [BRANCH_A]);
    assert_eq!(node_names(&preview.stacks[1]), [BRANCH_C]);
    assert_eq!(
        edge_triples(&preview.stacks[1]),
        [(BRANCH_C.to_string(), MAIN_BRANCH.to_string(), linear.b.to_string())]
    );
}

#[test]
fn duplicate_branch_in_one_stack_is_rejected() {
    let fixture = BareRemoteFixture::new("interop-gh-duplicate");
    let _ = linear(&fixture);
    write_metadata(
        &fixture,
        &document(vec![stack(vec![branch_ref(BRANCH_A, None), branch_ref(BRANCH_A, None)])]),
    );
    let error = preview_foreign_stack_import(&request(&fixture, TOOL), &[], PREVIEWED_AT_UNIX_MS)
        .unwrap_err();
    assert_validation(error);
}

#[test]
fn branch_moved_between_preview_and_confirm_reports_state_changed() {
    let fixture = BareRemoteFixture::new("interop-gh-state-changed");
    let linear = linear(&fixture);
    write_linear_metadata(&fixture, &linear);
    let request = request(&fixture, TOOL);
    let preview = preview_foreign_stack_import(&request, &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert_eq!(preview.stacks.len(), 1);

    branch_commit(&fixture.local, BRANCH_C, linear.c);

    let rejection = stack_rejection(
        confirm_foreign_stack_import(&request, &[], &preview, &[], IMPORTED_AT_UNIX_MS)
            .unwrap_err(),
    );
    assert_eq!(rejection, StackRejection::ForeignStateChanged { tool: TOOL_LABEL.to_string() });

    std::fs::remove_file(metadata_path(&fixture)).unwrap();
    let rejection = stack_rejection(
        confirm_foreign_stack_import(&request, &[], &preview, &[], IMPORTED_AT_UNIX_MS)
            .unwrap_err(),
    );
    assert_eq!(rejection, StackRejection::ForeignStateChanged { tool: TOOL_LABEL.to_string() });
}

#[test]
fn branch_already_in_a_stack_offers_a_choice_and_honours_both_answers() {
    let fixture = BareRemoteFixture::new("interop-gh-membership");
    let linear = linear(&fixture);
    write_linear_metadata(&fixture, &linear);
    let main = main_tip(&fixture.local);
    let existing = vec![native_stack(&fixture.local, EXISTING_STACK_ID, BRANCH_A, main)];
    let request = request(&fixture, TOOL);

    let preview = preview_foreign_stack_import(&request, &existing, PREVIEWED_AT_UNIX_MS).unwrap();
    assert_eq!(preview.membership_choices.len(), 1);
    let offered = preview.membership_choices[0].clone();
    assert_eq!(offered.branch_name, BRANCH_A);
    assert_eq!(offered.existing_stack_id.as_str(), EXISTING_STACK_ID);
    assert_eq!(offered.imported_stack_id, preview.stacks[0].id);
    assert_eq!(offered.keep, StackMembershipKeep::Existing);

    let keep_existing =
        StackMembershipChoice { keep: StackMembershipKeep::Existing, ..offered.clone() };
    let plan = confirm_foreign_stack_import(
        &request,
        &existing,
        &preview,
        &[keep_existing],
        IMPORTED_AT_UNIX_MS,
    )
    .unwrap();
    assert_eq!(plan.imported_stacks.len(), 1);
    assert_eq!(node_names(&plan.imported_stacks[0]), [BRANCH_B, BRANCH_C]);
    assert_eq!(
        edge_triples(&plan.imported_stacks[0]),
        [
            (BRANCH_B.to_string(), MAIN_BRANCH.to_string(), linear.a.to_string()),
            (BRANCH_C.to_string(), BRANCH_B.to_string(), linear.b.to_string()),
        ]
    );
    assert!(plan.rewritten_existing_stacks.is_empty());
    assert!(plan.emptied_existing_stack_ids.is_empty());

    let keep_imported =
        StackMembershipChoice { keep: StackMembershipKeep::Imported, ..offered.clone() };
    let plan = confirm_foreign_stack_import(
        &request,
        &existing,
        &preview,
        &[keep_imported],
        IMPORTED_AT_UNIX_MS,
    )
    .unwrap();
    assert_eq!(plan.imported_stacks.len(), 1);
    assert_eq!(plan.imported_stacks[0].nodes.len(), EXPECTED_LINEAR_NODES);
    assert!(plan.rewritten_existing_stacks.is_empty());
    assert_eq!(plan.emptied_existing_stack_ids.len(), 1);
    assert_eq!(plan.emptied_existing_stack_ids[0].as_str(), EXISTING_STACK_ID);

    let unanswered = stack_rejection(
        confirm_foreign_stack_import(&request, &existing, &preview, &[], IMPORTED_AT_UNIX_MS)
            .unwrap_err(),
    );
    assert_eq!(
        unanswered,
        StackRejection::ForeignMembershipChoiceUnanswered {
            tool: TOOL_LABEL.to_string(),
            branch_name: BRANCH_A.to_string(),
        }
    );

    let doubled = stack_rejection(
        confirm_foreign_stack_import(
            &request,
            &existing,
            &preview,
            &[offered.clone(), offered.clone()],
            IMPORTED_AT_UNIX_MS,
        )
        .unwrap_err(),
    );
    assert_eq!(
        doubled,
        StackRejection::ForeignMembershipChoiceDuplicated {
            tool: TOOL_LABEL.to_string(),
            branch_name: BRANCH_A.to_string(),
        }
    );

    let moved_branch = format!("{BRANCH_A}-moved");
    let stale = StackMembershipChoice { branch_name: moved_branch.clone(), ..offered.clone() };
    assert!(preview.membership_choices.iter().all(|choice| choice.branch_name != moved_branch));
    let unoffered = stack_rejection(
        confirm_foreign_stack_import(&request, &existing, &preview, &[stale], IMPORTED_AT_UNIX_MS)
            .unwrap_err(),
    );
    assert_eq!(
        unoffered,
        StackRejection::ForeignMembershipChoiceUnoffered {
            tool: TOOL_LABEL.to_string(),
            branch_name: moved_branch,
        }
    );

    let vanished_stack = StackMembershipChoice {
        imported_stack_id: StackId::new(format!("{}-gone", offered.imported_stack_id.as_str())),
        ..offered
    };
    let rebound = stack_rejection(
        confirm_foreign_stack_import(
            &request,
            &existing,
            &preview,
            &[vanished_stack],
            IMPORTED_AT_UNIX_MS,
        )
        .unwrap_err(),
    );
    assert_eq!(
        rebound,
        StackRejection::ForeignMembershipChoiceUnoffered {
            tool: TOOL_LABEL.to_string(),
            branch_name: BRANCH_A.to_string(),
        }
    );
}

#[test]
fn committing_on_an_imported_branch_keeps_the_foreign_digest_but_fails_confirm() {
    let fixture = BareRemoteFixture::new("interop-gh-digest-foreign-only");
    let linear = linear(&fixture);
    write_linear_metadata(&fixture, &linear);
    let request = request(&fixture, TOOL);
    let preview = preview_foreign_stack_import(&request, &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert_eq!(preview.stacks.len(), 1);

    let moved = branch_commit(&fixture.local, BRANCH_C, linear.c);
    let repreviewed = preview_foreign_stack_import(&request, &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert_eq!(repreviewed.snapshot.digest, preview.snapshot.digest);
    assert_eq!(repreviewed.stacks[0].nodes[2].tip_oid, moved.to_string());
    assert_ne!(preview.stacks[0].nodes[2].tip_oid, moved.to_string());

    let rejection = stack_rejection(
        confirm_foreign_stack_import(&request, &[], &preview, &[], IMPORTED_AT_UNIX_MS)
            .unwrap_err(),
    );
    assert_eq!(rejection, StackRejection::ForeignStateChanged { tool: TOOL_LABEL.to_string() });

    write_metadata(
        &fixture,
        &document(vec![stack(vec![branch_ref(BRANCH_A, None), branch_ref(BRANCH_B, None)])]),
    );
    let changed = preview_foreign_stack_import(&request, &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert_ne!(changed.snapshot.digest, preview.snapshot.digest);
}

#[test]
fn reimport_over_an_edited_imported_stack_offers_a_choice_per_diverging_node() {
    let fixture = BareRemoteFixture::new("interop-gh-reimport-divergence");
    let linear = linear(&fixture);
    write_linear_metadata(&fixture, &linear);
    let main = main_tip(&fixture.local);
    let request = request(&fixture, TOOL);
    let first = preview_foreign_stack_import(&request, &[], PREVIEWED_AT_UNIX_MS).unwrap();
    let mut edited =
        confirm_foreign_stack_import(&request, &[], &first, &[], IMPORTED_AT_UNIX_MS).unwrap();
    assert_eq!(edited.imported_stacks.len(), 1);
    let mut existing = edited.imported_stacks.remove(0);
    let mut reparented = 0_usize;
    for edge in existing.edges.iter_mut().filter(|edge| edge.child_branch == BRANCH_C) {
        edge.parent_branch = BRANCH_A.to_string();
        edge.fork_oid = linear.a.to_string();
        reparented += 1;
    }
    assert_eq!(reparented, 1);
    let existing = vec![existing];

    let preview = preview_foreign_stack_import(&request, &existing, PREVIEWED_AT_UNIX_MS).unwrap();
    assert_eq!(preview.stacks.len(), 1);
    assert_eq!(preview.stacks[0].id, existing[0].id);
    assert_eq!(preview.membership_choices.len(), 1);
    let offered = preview.membership_choices[0].clone();
    assert_eq!(offered.branch_name, BRANCH_C);
    assert_eq!(offered.existing_stack_id, existing[0].id);
    assert_eq!(offered.imported_stack_id, existing[0].id);
    assert_eq!(offered.keep, StackMembershipKeep::Existing);

    let unanswered = stack_rejection(
        confirm_foreign_stack_import(&request, &existing, &preview, &[], IMPORTED_AT_UNIX_MS)
            .unwrap_err(),
    );
    assert_eq!(
        unanswered,
        StackRejection::ForeignMembershipChoiceUnanswered {
            tool: TOOL_LABEL.to_string(),
            branch_name: BRANCH_C.to_string(),
        }
    );

    let keep_existing =
        StackMembershipChoice { keep: StackMembershipKeep::Existing, ..offered.clone() };
    let plan = confirm_foreign_stack_import(
        &request,
        &existing,
        &preview,
        &[keep_existing],
        IMPORTED_AT_UNIX_MS,
    )
    .unwrap();
    assert_eq!(plan.imported_stacks.len(), 1);
    assert!(plan.rewritten_existing_stacks.is_empty());
    assert!(plan.emptied_existing_stack_ids.is_empty());
    assert_eq!(
        edge_triples(&plan.imported_stacks[0]),
        [
            (BRANCH_A.to_string(), MAIN_BRANCH.to_string(), main.to_string()),
            (BRANCH_B.to_string(), BRANCH_A.to_string(), linear.a.to_string()),
            (BRANCH_C.to_string(), BRANCH_A.to_string(), linear.a.to_string()),
        ]
    );
    assert_eq!(
        plan.imported_stacks[0].provenance,
        StackProvenance::Imported { record: plan.record.clone() }
    );

    let keep_imported = StackMembershipChoice { keep: StackMembershipKeep::Imported, ..offered };
    let plan = confirm_foreign_stack_import(
        &request,
        &existing,
        &preview,
        &[keep_imported],
        IMPORTED_AT_UNIX_MS,
    )
    .unwrap();
    assert_eq!(plan.imported_stacks.len(), 1);
    assert_eq!(node_names(&plan.imported_stacks[0]), [BRANCH_A, BRANCH_B, BRANCH_C]);
    assert_eq!(
        edge_triples(&plan.imported_stacks[0]),
        [
            (BRANCH_A.to_string(), MAIN_BRANCH.to_string(), main.to_string()),
            (BRANCH_B.to_string(), BRANCH_A.to_string(), linear.a.to_string()),
            (BRANCH_C.to_string(), BRANCH_B.to_string(), linear.b.to_string()),
        ]
    );
}

#[test]
fn branch_listed_in_two_foreign_stacks_is_unimportable_and_confirm_succeeds() {
    let fixture = BareRemoteFixture::new("interop-gh-shared-branch");
    let repo = &fixture.local;
    let linear = linear(&fixture);
    let d = branch_commit(repo, BRANCH_D, main_tip(repo));
    write_metadata(
        &fixture,
        &document(vec![
            stack(vec![
                branch_ref(BRANCH_A, None),
                branch_ref(BRANCH_B, None),
                branch_ref(BRANCH_C, None),
            ]),
            stack(vec![branch_ref(BRANCH_D, None), branch_ref(BRANCH_B, Some(linear.a))]),
        ]),
    );
    let request = request(&fixture, TOOL);

    let preview = preview_foreign_stack_import(&request, &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert_eq!(
        preview.unimportable,
        [
            StackUnimportableItem {
                branch_name: BRANCH_B.to_string(),
                parent_branch: None,
                reason: StackUnimportableReason::BranchInSeveralStacks,
            },
            StackUnimportableItem {
                branch_name: BRANCH_C.to_string(),
                parent_branch: Some(BRANCH_B.to_string()),
                reason: StackUnimportableReason::ParentMissing,
            },
        ]
    );
    assert_eq!(preview.stacks.len(), 2);
    assert_eq!(node_names(&preview.stacks[0]), [BRANCH_A]);
    assert_eq!(node_names(&preview.stacks[1]), [BRANCH_D]);
    assert_eq!(preview.stacks[1].nodes[0].tip_oid, d.to_string());

    let plan =
        confirm_foreign_stack_import(&request, &[], &preview, &[], IMPORTED_AT_UNIX_MS).unwrap();
    assert_eq!(plan.imported_stacks.len(), 2);
    let planned: BTreeSet<String> = plan.imported_stacks.iter().flat_map(node_names).collect();
    assert_eq!(planned, BTreeSet::from([BRANCH_A.to_string(), BRANCH_D.to_string()]));
}

fn schema_properties<'a>(schema: &'a Value, pointer: &str) -> BTreeSet<&'a str> {
    schema.pointer(pointer).unwrap().as_object().unwrap().keys().map(String::as_str).collect()
}

fn document_keys(value: &Value) -> BTreeSet<&str> {
    value.as_object().unwrap().keys().map(String::as_str).collect()
}

#[test]
fn every_upstream_schema_property_and_the_required_minimum_are_accepted() {
    let fixture = BareRemoteFixture::new("interop-gh-upstream-schema");
    let linear = linear(&fixture);
    let main = main_tip(&fixture.local);
    let schema: Value = serde_json::from_str(UPSTREAM_SCHEMA).unwrap();
    let pointers = [
        "/properties",
        "/$defs/stack/properties",
        "/$defs/branchRef/properties",
        "/$defs/pullRequestRef/properties",
    ];
    let property_sets: PropertySets<'_> =
        pointers.iter().map(|pointer| schema_properties(&schema, pointer)).collect();
    let property_count: usize = property_sets.iter().map(BTreeSet::len).sum();
    assert_eq!(property_count, EXPECTED_SCHEMA_PROPERTIES);

    let pull_request = json!({
        "number": PULL_REQUEST_NUMBER,
        "id": "PR_node",
        "url": "https://example.test/7",
        "merged": false
    });
    let full_branch = json!({
        "branch": BRANCH_A,
        "head": linear.a.to_string(),
        "base": main.to_string(),
        "pullRequest": pull_request
    });
    let full_stack = json!({
        "id": "stack-1",
        "number": 1,
        "trunk": { "branch": MAIN_BRANCH, "head": main.to_string() },
        "branches": [full_branch]
    });
    let full = json!({ "schemaVersion": 1, "repository": REPOSITORY, "stacks": [full_stack] });
    assert_eq!(document_keys(&full), property_sets[0]);
    assert_eq!(document_keys(&full["stacks"][0]), property_sets[1]);
    assert_eq!(document_keys(&full["stacks"][0]["branches"][0]), property_sets[2]);
    assert_eq!(document_keys(&full["stacks"][0]["branches"][0]["pullRequest"]), property_sets[3]);

    write_metadata(&fixture, &full);
    let preview =
        preview_foreign_stack_import(&request(&fixture, TOOL), &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert_eq!(preview.stacks.len(), 1);
    assert_eq!(node_names(&preview.stacks[0]), [BRANCH_A]);
    assert_eq!(preview.binding_hints.len(), 1);

    let required: PropertySets<'_> = ["", "/$defs/stack", "/$defs/branchRef"]
        .iter()
        .map(|pointer| {
            schema
                .pointer(&format!("{pointer}/required"))
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .map(|key| key.as_str().unwrap())
                .collect()
        })
        .collect();
    let minimal = json!({
        "schemaVersion": 1,
        "stacks": [{ "trunk": { "branch": MAIN_BRANCH }, "branches": [{ "branch": BRANCH_A }] }]
    });
    assert_eq!(document_keys(&minimal), required[0]);
    assert_eq!(document_keys(&minimal["stacks"][0]), required[1]);
    assert_eq!(document_keys(&minimal["stacks"][0]["branches"][0]), required[2]);
    write_metadata(&fixture, &minimal);
    let preview =
        preview_foreign_stack_import(&request(&fixture, TOOL), &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert_eq!(node_names(&preview.stacks[0]), [BRANCH_A]);
}

fn write_captured_metadata(fixture: &BareRemoteFixture) -> (Oid, Oid, Oid) {
    let objects = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/stack_interop/gh_stack/objects");
    install_capture(fixture, &objects, CAPTURED_REFS, EXPECTED_CAPTURED_REFS);
    let repo = &fixture.local;
    let main = main_tip(repo);
    let branch_one = repo.refname_to_id(&format!("refs/heads/{CAPTURED_BRANCH_ONE}")).unwrap();
    let branch_two = repo.refname_to_id(&format!("refs/heads/{CAPTURED_BRANCH_TWO}")).unwrap();
    assert_eq!(main.to_string(), CAPTURED_MAIN_OID);
    assert_eq!(branch_one.to_string(), CAPTURED_BRANCH_ONE_OID);
    std::fs::write(metadata_path(fixture), CAPTURED_DOCUMENT).unwrap();
    (main, branch_one, branch_two)
}

#[test]
fn gh_stack_v011_local_capture_imports_without_optional_ids_or_heads() {
    let fixture = BareRemoteFixture::new("interop-gh-captured");
    let (main, branch_one, branch_two) = write_captured_metadata(&fixture);
    let captured: Value = serde_json::from_str(CAPTURED_DOCUMENT).unwrap();
    let stacks = captured["stacks"].as_array().unwrap();
    assert_eq!(stacks.len(), 1);
    assert!(stacks[0].get("id").is_none());
    assert!(stacks[0].get("number").is_none());
    let captured_branches = stacks[0]["branches"].as_array().unwrap();
    assert_eq!(captured_branches.len(), EXPECTED_CAPTURED_BRANCHES);
    assert!(captured_branches.iter().all(|branch| branch.get("head").is_none()));
    assert_eq!(CAPTURED_REFS.lines().count(), EXPECTED_CAPTURED_REFS);
    let files = file_states(&[metadata_path(&fixture)]);
    let refs = ref_snapshot(&fixture.local);
    assert!(refs.len() >= EXPECTED_CAPTURED_REFS);

    let detection = detect_foreign_stack(repo_path(&fixture), TOOL).unwrap().unwrap();
    assert_eq!(detection.format, "gh-stack-json");
    assert_eq!(detection.version, "1");
    let request = request(&fixture, TOOL);
    let preview = preview_foreign_stack_import(&request, &[], PREVIEWED_AT_UNIX_MS).unwrap();
    assert_eq!(preview.stacks.len(), 1);
    assert!(preview.unimportable.is_empty());
    assert!(preview.binding_hints.is_empty());
    assert!(preview.frozen_branches.is_empty());
    let imported = &preview.stacks[0];
    assert_eq!(imported.nodes.len(), EXPECTED_CAPTURED_BRANCHES);
    assert_eq!(node_names(imported), [CAPTURED_BRANCH_ONE, CAPTURED_BRANCH_TWO]);
    assert_eq!(
        edge_triples(imported),
        [
            (CAPTURED_BRANCH_ONE.to_string(), MAIN_BRANCH.to_string(), main.to_string()),
            (
                CAPTURED_BRANCH_TWO.to_string(),
                CAPTURED_BRANCH_ONE.to_string(),
                branch_one.to_string()
            ),
        ]
    );
    assert_eq!(imported.nodes[1].tip_oid, branch_two.to_string());
    let plan =
        confirm_foreign_stack_import(&request, &[], &preview, &[], IMPORTED_AT_UNIX_MS).unwrap();
    assert_eq!(plan.imported_stacks.len(), 1);
    assert_eq!(plan.imported_stacks[0].nodes, imported.nodes);
    assert_eq!(plan.imported_stacks[0].edges, imported.edges);
    assert_files_unchanged(&files);
    assert_eq!(ref_snapshot(&fixture.local), refs);
}
