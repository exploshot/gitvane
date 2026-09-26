use ngg::error::IpcError;
use ngg::local_merge_commands::completed_merge;
use shared_errors::Error;
use shared_types::{LocalCommitOid, LocalMergeProjection, MergeLocalPullRequestOutcome};

const MERGE_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TARGET_BRANCH: &str = "refs/heads/main";

fn merged() -> MergeLocalPullRequestOutcome {
    MergeLocalPullRequestOutcome::Merged {
        merge_oid: LocalCommitOid::new(MERGE_OID),
        target_branch: TARGET_BRANCH.to_owned(),
        projection: LocalMergeProjection::RebuildPending,
    }
}

#[test]
fn committed_merge_survives_projection_failure() {
    let failure = Error::Store {
        operation: "fixture_projection_write",
        table: "local_pull_request_projection".to_owned(),
        detail: "forced after authoritative git update".to_owned(),
    };
    assert_eq!(completed_merge(merged(), Err(IpcError::from(failure))), merged());
}

#[test]
fn committed_merge_reports_current_projection_after_success() {
    assert_eq!(
        completed_merge(merged(), Ok(())),
        MergeLocalPullRequestOutcome::Merged {
            merge_oid: LocalCommitOid::new(MERGE_OID),
            target_branch: TARGET_BRANCH.to_owned(),
            projection: LocalMergeProjection::Current,
        }
    );
}

#[test]
fn merge_command_has_no_inline_test_module() {
    let syntax = syn::parse_file(include_str!("../src/local_merge_commands.rs"))
        .expect("merge command source parses");
    let inline_test_modules = syntax
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Mod(module) => Some(module),
            _ => None,
        })
        .filter(|module| {
            module.attrs.iter().any(|attribute| {
                attribute.path().is_ident("cfg")
                    && matches!(&attribute.meta, syn::Meta::List(list) if list.tokens.to_string() == "test")
            })
        })
        .count();
    assert_eq!(inline_test_modules, 0);
}
