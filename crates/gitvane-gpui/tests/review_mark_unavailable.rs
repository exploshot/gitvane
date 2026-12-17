use std::collections::HashMap;

use gitvane_gpui::model::{ReviewMarks, ReviewMarksSnapshot};
use shared_types::provider::ProviderKind;
use shared_types::review_marks::{ReviewMark, ReviewMarkSet};
use shared_types::{ReviewAnalysisScope, ReviewNodeId};

const PATH: &str = "src/lib.rs";
const ANALYSIS_ID: &str = "file-0000";

fn snapshot(paths: HashMap<String, String>, marks: ReviewMarkSet) -> ReviewMarksSnapshot {
    ReviewMarksSnapshot {
        scope: ReviewAnalysisScope {
            provider_kind: ProviderKind::GitHub,
            provider_account_id: "account".to_owned(),
            provider_repository_id: "repository".to_owned(),
            pull_request_id: "pull-request".to_owned(),
            base_oid: "base".to_owned(),
            head_oid: "head".to_owned(),
        },
        paths,
        marks,
    }
}

fn file_mark(file_id: &str) -> ReviewMark {
    ReviewMark {
        head_oid: "head".to_owned(),
        node_id: ReviewNodeId::File { file_id: file_id.to_owned() },
        content_anchor: None,
    }
}

#[test]
fn a_file_is_markable_and_unmarkable_without_the_review_analysis() {
    let mut marks = ReviewMarks::default();
    marks.apply_snapshot(snapshot(
        HashMap::new(),
        ReviewMarkSet { current: Vec::new(), older_head: Vec::new() },
    ));
    assert!(marks.available());
    let mark = ReviewNodeId::File { file_id: PATH.to_owned() };
    assert_eq!(marks.file_changes(PATH), vec![(mark.clone(), true)]);

    marks.apply_set(&ReviewMarkSet { current: vec![file_mark(PATH)], older_head: Vec::new() });
    assert!(marks.is_reviewed(PATH));
    assert_eq!(marks.file_changes(PATH), vec![(mark.clone(), false)]);

    let paths = HashMap::from([(ANALYSIS_ID.to_owned(), PATH.to_owned())]);
    marks.apply_snapshot(snapshot(
        paths,
        ReviewMarkSet { current: vec![file_mark(PATH)], older_head: Vec::new() },
    ));
    let analysed = [ReviewNodeId::File { file_id: ANALYSIS_ID.to_owned() }];
    assert!(marks.progress(&analysed).complete());
    assert_eq!(analysed.len(), marks.progress(&analysed).total);
}
