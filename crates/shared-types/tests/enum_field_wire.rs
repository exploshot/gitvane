use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use shared_types::multiplan::MultiplanBuildState;
use shared_types::repository_insights::CouplingReport;
use shared_types::repository_insights::RepositoryActivity;
use shared_types::{
    AnchorResolution, ConsequenceBlocker, DestructiveOperation, ForwardRepositoryLinkResolution,
    HistoryEdit, LinkedProviderRepository, RebaseAvailability,
};
use std::collections::BTreeSet;
use std::path::Path;
use syn::punctuated::Punctuated;
use syn::visit::Visit;
use syn::{Attribute, Expr, ItemEnum, Lit, Meta, Token};

fn round_trip<T: DeserializeOwned + Serialize>(value: Value) {
    let decoded: T = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), value);
}

#[test]
fn multiplan_build_queue_uses_camel_case_waiting_details() {
    round_trip::<MultiplanBuildState>(json!({
        "kind": "queued",
        "waitingOnPrIds": ["pr-1"],
        "waitingOnChecks": true
    }));
    assert!(
        serde_json::from_value::<MultiplanBuildState>(json!({
            "kind": "queued",
            "waiting_on_pr_ids": ["pr-1"],
            "waiting_on_checks": true
        }))
        .is_err()
    );
}

#[test]
fn repository_activity_ready_uses_camel_case_fields_and_repository_scope() {
    let wire = json!({
        "state": "ready", "snapshot": "snapshot", "indexedCount": 1,
        "isComplete": true, "countsComplete": true, "lineIndexedCount": 1,
        "linesComplete": true, "calendar": [], "punchCard": [], "volume": [],
        "largest": [], "matches": null
    });
    round_trip::<RepositoryActivity>(wire.clone());
    let fields = wire.as_object().unwrap();
    assert!(fields.len() >= 8);
    assert!(!fields.contains_key("contributors"));
    assert!(!fields.contains_key("indexed_count"));
}

#[test]
fn repository_activity_building_is_distinct_from_unavailable_and_ready() {
    let wires =
        [json!({ "state": "building" }), json!({ "state": "unavailable", "reason": "cache" })];
    assert_eq!(wires.len(), 2);
    for wire in wires {
        round_trip::<RepositoryActivity>(wire);
    }
}

#[test]
fn coupling_report_ready_uses_camel_case_field_names() {
    let value = json!({
        "status": "ready",
        "windowCommits": 3,
        "eligibleCommits": 2,
        "observedPaths": ["src/main.rs"],
        "unobservedPaths": ["src/lib.rs"],
        "relations": [],
        "missing": []
    });
    let report: CouplingReport = serde_json::from_value(value.clone()).expect("coupling report");
    let encoded = serde_json::to_value(report).expect("coupling report serialization");
    let fields = encoded.as_object().expect("coupling report object");
    assert!(fields.len() >= 7);
    round_trip::<CouplingReport>(value);
}

#[test]
fn history_edits_use_camel_case_commit_identity() {
    let values = [
        json!({"kind": "reword", "commitOid": "abc", "message": "Fix"}),
        json!({"kind": "drop", "commitOid": "abc"}),
        json!({"kind": "move", "commitOid": "abc", "direction": "older"}),
    ];
    assert_eq!(values.len(), 3);
    for value in values {
        round_trip::<HistoryEdit>(value);
    }
    assert!(
        serde_json::from_value::<HistoryEdit>(json!({"kind": "drop", "commit_oid": "abc"}))
            .is_err()
    );
}

#[test]
fn destructive_operations_use_camel_case_for_all_variant_fields() {
    let values = [
        json!({"kind": "resetHard", "branchName": "topic", "targetOid": "abc"}),
        json!({"kind": "dropCommit", "commitOid": "abc"}),
        json!({"kind": "revertCommit", "commitOid": "abc", "mainlineParentIndex": 1}),
        json!({"kind": "removeWorktreeWithBranch", "worktreePath": "/repo/work", "branchName": "topic"}),
    ];
    assert_eq!(values.len(), 4);
    for value in values {
        round_trip::<DestructiveOperation>(value);
    }
    assert!(
        serde_json::from_value::<DestructiveOperation>(
            json!({"kind": "resetHard", "branch_name": "topic", "target_oid": "abc"})
        )
        .is_err()
    );
}

#[test]
fn consequence_blockers_keep_camel_case_details() {
    let values = [
        json!({"kind": "branchCheckedOutElsewhere", "worktreePath": "/repo/work"}),
        json!({"kind": "branchUnmerged", "branchName": "topic", "checkedRef": "HEAD"}),
        json!({"kind": "commitOutsideRewritableRange", "commitOid": "abc"}),
        json!({"kind": "mergeCommitUnsupported", "commitOid": "abc"}),
    ];
    assert_eq!(values.len(), 4);
    for value in values {
        round_trip::<ConsequenceBlocker>(value);
    }
}

#[test]
fn relocated_anchor_uses_camel_case_line_shift() {
    round_trip::<AnchorResolution>(json!({
        "kind": "relocated",
        "anchor": {"filePath": "src/main.rs", "side": "new", "lineStart": 3, "lineEnd": 4,
            "baseOid": "abc", "headOid": "def", "contextHash": "context", "targetHash": "target"},
        "confidence": "contextExact", "lineShift": -2
    }));
}

#[test]
fn rebase_availability_exports_camel_case_merge_oid() {
    round_trip::<RebaseAvailability>(json!({
        "kind": "blockedByMergeCommit", "mergeOid": "abc"
    }));
    assert!(
        serde_json::from_value::<RebaseAvailability>(json!({
            "kind": "blockedByMergeCommit", "merge_oid": "abc"
        }))
        .is_err()
    );
}

#[test]
fn unverified_repository_link_exports_camel_case_remote_id() {
    let value = ForwardRepositoryLinkResolution::Unverified {
        repository: LinkedProviderRepository {
            provider_account_id: "account".into(),
            host: "git.example.test".into(),
            full_path: "group/project".into(),
        },
        linked_remote_id: Some("42".into()),
    };
    let wire = json!({
        "kind": "unverified",
        "repository": {
            "providerAccountId": "account",
            "host": "git.example.test",
            "fullPath": "group/project"
        },
        "linkedRemoteId": "42"
    });
    assert_eq!(serde_json::to_value(&value).unwrap(), wire);
    round_trip::<ForwardRepositoryLinkResolution>(wire);
}

#[derive(Default)]
struct EnumFields {
    population: usize,
    underscored_fields: usize,
    branch_fields: usize,
    families: BTreeSet<String>,
    offenders: Vec<String>,
}

fn serde_value(attributes: &[Attribute], key: &str) -> Option<String> {
    for attribute in attributes.iter().filter(|attribute| attribute.path().is_ident("serde")) {
        let args =
            attribute.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated).unwrap();
        for argument in args {
            if let Meta::NameValue(value) = argument
                && value.path.is_ident(key)
            {
                if let Expr::Lit(expression) = value.value
                    && let Lit::Str(value) = expression.lit
                {
                    return Some(value.value());
                }
                panic!("serde {key} must be a string");
            }
        }
    }
    None
}

fn camel_case(identifier: &str) -> String {
    let mut parts = identifier.split('_');
    let mut result = parts.next().unwrap().to_owned();
    for part in parts {
        let mut chars = part.chars();
        result.extend(chars.next().unwrap().to_uppercase());
        result.extend(chars);
    }
    result
}

fn derives_serde(attributes: &[Attribute]) -> bool {
    for attribute in attributes.iter().filter(|attribute| attribute.path().is_ident("derive")) {
        if let Ok(args) = attribute.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
        {
            for meta in args {
                if let Some(last_segment) = meta.path().segments.last()
                    && (last_segment.ident == "Serialize" || last_segment.ident == "Deserialize")
                {
                    return true;
                }
            }
        }
    }
    false
}

impl<'ast> Visit<'ast> for EnumFields {
    fn visit_item_enum(&mut self, item: &'ast ItemEnum) {
        let derives_serde = derives_serde(&item.attrs);
        let enum_rename = serde_value(&item.attrs, "rename_all_fields").is_some();

        if derives_serde && !enum_rename {
            for variant in &item.variants {
                if serde_value(&variant.attrs, "rename_all").is_some() {
                    continue;
                }
                if let syn::Fields::Named(fields) = &variant.fields {
                    for field in &fields.named {
                        let Some(identifier) = &field.ident else { continue };
                        let name = identifier.to_string();
                        if !name.contains('_') {
                            continue;
                        }
                        self.branch_fields += 1;
                        if serde_value(&field.attrs, "rename").is_none() {
                            self.offenders
                                .push(format!("{}::{}::{name}", item.ident, variant.ident));
                        }
                    }
                }
            }
        }

        if serde_value(&item.attrs, "rename_all_fields").as_deref() == Some("camelCase") {
            self.population += 1;
            for variant in &item.variants {
                for field in &variant.fields {
                    let Some(identifier) = &field.ident else { continue };
                    let name = identifier.to_string();
                    if !name.contains('_') {
                        continue;
                    }
                    self.underscored_fields += 1;
                    self.families.insert(item.ident.to_string());
                    if serde_value(&field.attrs, "rename").as_deref()
                        != Some(camel_case(&name).as_str())
                    {
                        self.offenders.push(format!("{}::{}::{name}", item.ident, variant.ident));
                    }
                }
            }
        }
        syn::visit::visit_item_enum(self, item);
    }
}

fn inspect_directory(directory: &Path, audit: &mut EnumFields) -> usize {
    let mut files = 0;
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files += inspect_directory(&path, audit);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let source = std::fs::read_to_string(&path).unwrap();
            audit.visit_file(&syn::parse_file(&source).unwrap());
            files += 1;
        }
    }
    files
}

#[test]
fn every_underscored_enum_field_has_an_explicit_exportable_wire_name() {
    let mut audit = EnumFields::default();
    let files = inspect_directory(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut audit);
    assert!(files >= 10, "source inventory unexpectedly small: {files}");
    assert!(audit.population >= 60, "enum inventory unexpectedly small: {}", audit.population);
    assert!(
        audit.underscored_fields >= 128,
        "field inventory unexpectedly small: {}",
        audit.underscored_fields
    );
    for family in [
        "HistoryEdit",
        "DestructiveOperation",
        "ConsequenceBlocker",
        "AnchorResolution",
        "BranchIntegrationBlockReason",
        "BranchIntegrationOutcome",
        "TrackerIssueOutcome",
        "TrackerIssueListOutcome",
    ] {
        assert!(audit.families.contains(family), "missing required family: {family}");
    }
    assert!(
        audit.branch_fields >= 9,
        "branch field inventory unexpectedly small: {}",
        audit.branch_fields
    );
    assert!(audit.offenders.is_empty(), "missing explicit wire names: {:?}", audit.offenders);
}

#[test]
fn structural_audit_detects_implicit_field_renames_without_matching_comment_text() {
    let mut audit = EnumFields::default();
    audit.visit_file(
        &syn::parse_file(
            r#"
        // #[serde(rename = "commitOid")]
        #[serde(rename_all_fields = "camelCase")]
        enum Example { Drop { commit_oid: String } }
    "#,
        )
        .unwrap(),
    );
    assert_eq!(audit.population, 1);
    assert_eq!(audit.underscored_fields, 1);
    assert_eq!(audit.offenders, ["Example::Drop::commit_oid"]);
}

#[test]
fn structural_audit_detects_struct_variant_enum_lacking_rename_all_fields() {
    let mut audit = EnumFields::default();
    audit.visit_file(
        &syn::parse_file(
            r#"
        #[derive(serde::Serialize)]
        enum Example { Drop { commit_oid: String } }
    "#,
        )
        .unwrap(),
    );
    assert_eq!(audit.offenders.len(), 1);
    assert_eq!(audit.offenders, ["Example::Drop::commit_oid"]);
}
