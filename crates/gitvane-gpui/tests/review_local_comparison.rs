use gitvane_gpui::model::{ProviderReviewModel, ReviewRow};
use shared_errors::Error;
use shared_types::DiffFileStatus;
use shared_types::provider::ProviderChangedFile;
use workspace_runtime::review_inventory::LocalReviewFile;

use crate::review_verdict_before_status::{files_stage, target};

const BASE: &str = "base-tip";
const MERGE_BASE: &str = "merge-base";
const LISTED: &str = "src/listed.rs";
const LEFT_OUT: &str = "src/left_out.rs";

fn completed() -> ProviderReviewModel {
    let mut model = ProviderReviewModel::new(target());
    let generation = model.begin();
    let mut detail = files_stage();
    detail.request.base_oid = Some(BASE.to_owned());
    detail.files.items = vec![ProviderChangedFile {
        path: LISTED.to_owned(),
        previous_path: None,
        kind: DiffFileStatus::Modified,
        additions: Some(1),
        deletions: Some(0),
        patch: Some("@@ -0,0 +1 @@\n+line\n".to_owned()),
        mode_change: None,
        binary: None,
        blob_oid: None,
        patch_gap: None,
    }];
    assert!(model.apply(generation, detail).unwrap());
    let local = [LISTED, LEFT_OUT]
        .map(|path| LocalReviewFile {
            path: path.to_owned(),
            previous_path: None,
            status: DiffFileStatus::Modified,
            additions: 2,
            deletions: 1,
        })
        .to_vec();
    assert!(model.append_local_files(generation, MERGE_BASE.to_owned(), local).unwrap());
    model
}

#[test]
fn files_the_provider_leaves_out_are_marked_in_the_list() {
    let model = completed();
    let marks: Vec<(usize, bool)> = model
        .rows()
        .iter()
        .filter_map(|row| match row {
            ReviewRow::File { index, local, .. } => Some((*index, *local)),
            ReviewRow::Directory { .. } => None,
        })
        .collect();
    assert_eq!(marks.len(), 2);
    assert!(marks.contains(&(0, false)));
    assert!(marks.contains(&(1, true)));
}

#[test]
fn a_left_out_file_is_compared_from_the_merge_base() {
    let mut model = completed();
    model.select(1).unwrap();
    let (base, _, path, _) = model.local_diff_request().unwrap();
    assert_eq!((base.as_str(), path.as_str()), (MERGE_BASE, LEFT_OUT));
}

#[test]
fn a_refused_comment_on_a_left_out_file_is_explained() {
    let model = completed();
    let refused = Error::ProviderRefused {
        provider: "github".to_owned(),
        status_code: 422,
        detail: "unprocessable".to_owned(),
    };
    let line = model.local_comment_refusal(&refused, &[LISTED, LEFT_OUT]).unwrap();
    assert!(line.contains(LEFT_OUT));
    assert!(!line.contains(LISTED));
    assert_eq!(model.local_comment_refusal(&refused, &[LISTED]), None);
}

#[test]
fn a_revert_starts_from_the_base_the_file_is_shown_from() {
    let mut model = completed();
    model.select(0).unwrap();
    assert_eq!(model.shown_base(), Some(BASE));
    model.select(1).unwrap();
    assert_eq!(model.shown_base(), Some(MERGE_BASE));
    assert_eq!(model.merge_base_of(LISTED), None);
}
