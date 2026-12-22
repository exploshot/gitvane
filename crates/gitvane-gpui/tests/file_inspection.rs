use std::path::PathBuf;

use gitvane_gpui::model::{
    CommitHeader, DetailEffect, DetailModel, InspectionEffect, InspectionStatus, Unavailable,
};
use shared_errors::Error;
use shared_types::{
    CommitNode, DiffFileStatus, DiffFileSummary, FileHistoryEntry, RepositoryUnavailableReason,
    Signature,
};

const AUTHOR: &str = "Ada";
const PATH: &str = "src/lib.rs";
const REVISION: &str = "abc123";
const HISTORY_ENTRIES: usize = 3;
const TIMESTAMP: i64 = 1_700_000_000;
const OFFSET_MINUTES: i32 = 330;

fn history(count: usize) -> Vec<FileHistoryEntry> {
    (0..count)
        .map(|index| FileHistoryEntry {
            sha: format!("{:x}{:039}", index + 1, 0),
            path: PATH.to_owned(),
            previous_path: None,
            parent_sha: None,
            summary: format!("change {index}"),
            author: AUTHOR.to_owned(),
            timestamp: TIMESTAMP,
            offset_minutes: if index == 0 { 0 } else { OFFSET_MINUTES },
        })
        .collect()
}

fn node() -> CommitNode {
    let signature = Signature {
        name: "Ada".to_owned(),
        email: "ada@example.com".to_owned(),
        timestamp: TIMESTAMP,
        offset_minutes: 0,
    };
    CommitNode {
        sha: REVISION.to_owned(),
        parents: Vec::new(),
        author: signature.clone(),
        committer: signature,
        summary: "commit".to_owned(),
        body: None,
    }
}

fn ready_detail(paths: &[&str]) -> (DetailModel, u64) {
    let mut detail = DetailModel::default();
    let generation = detail.begin(CommitHeader::new(&node(), TIMESTAMP));
    let files = paths
        .iter()
        .map(|path| DiffFileSummary {
            old_path: Some((*path).to_owned()),
            new_path: Some((*path).to_owned()),
            status: DiffFileStatus::Modified,
            similarity: None,
            identity: None,
        })
        .collect();
    assert_eq!(detail.apply(generation, Ok(files)), DetailEffect::Applied);
    (detail, generation)
}

#[test]
fn a_stale_inspection_is_discarded_and_close_resets() {
    let mut detail = ready_detail(&[PATH]).0;
    let first = detail.inspection_mut().begin(PATH.to_owned(), REVISION.to_owned());
    let second = detail.inspection_mut().begin(PATH.to_owned(), REVISION.to_owned());
    assert_ne!(first.generation, second.generation);
    let stale = detail.inspection_mut().apply(first.generation, Ok(history(HISTORY_ENTRIES)));
    assert_eq!(stale, InspectionEffect::Stale);
    assert_eq!(detail.inspection().status(), InspectionStatus::Loading);
    detail.inspection_mut().close();
    assert_eq!(detail.inspection().status(), InspectionStatus::Closed);
    assert!(!detail.inspection().is_open());
    assert_eq!(detail.inspection().len(), 0);
}

#[test]
fn a_vanished_repository_is_a_typed_unavailable_state() {
    let mut detail = ready_detail(&[PATH]).0;
    let request = detail.inspection_mut().begin(PATH.to_owned(), REVISION.to_owned());
    let effect = detail
        .inspection_mut()
        .apply(request.generation, Err(Error::RepositoryNotFound { path: PathBuf::from("gone") }));
    assert_eq!(effect, InspectionEffect::Unavailable);
    assert_eq!(
        detail.inspection().status(),
        InspectionStatus::Unavailable(Unavailable::Repository(
            RepositoryUnavailableReason::Missing
        ))
    );
    let request = detail.inspection_mut().begin(PATH.to_owned(), REVISION.to_owned());
    let failed = detail
        .inspection_mut()
        .apply(request.generation, Err(Error::Ipc { detail: "closed".to_owned() }));
    assert!(matches!(failed, InspectionEffect::Failed(_)));
    assert_eq!(detail.inspection().status(), InspectionStatus::Failed);
}
