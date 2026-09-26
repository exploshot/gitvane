use super::*;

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
