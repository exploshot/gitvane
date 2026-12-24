use std::sync::Arc;

use gitvane_gpui::model::{Anchoring, DiffLayout, DiffRow, TokenCache, flatten};
use gitvane_gpui::theme;
use shared_types::{DiffBlob, DiffFile, DiffFileStatus, LfsBlobStatus};

fn binary_file(old: Option<DiffBlob>, new: Option<DiffBlob>) -> DiffFile {
    DiffFile {
        context: None,
        context_unavailable_reason: None,
        old_path: Some("asset.bin".to_owned()),
        new_path: Some("asset.bin".to_owned()),
        status: DiffFileStatus::Modified,
        binary: true,
        old_blob: old,
        new_blob: new,
        encoding: None,
        hunks: Vec::new(),
        content_unchanged: false,
    }
}

fn not_downloaded(oid: &str, size: u64) -> DiffBlob {
    DiffBlob {
        working: None,
        oid: Some(oid.to_owned()),
        bytes: size,
        lfs: Some(LfsBlobStatus::NotDownloaded { size }),
    }
}

fn binary_row(files: &[Arc<DiffFile>]) -> DiffRow {
    let rows = flatten(
        files,
        &[],
        DiffLayout::Unified,
        Anchoring::Staging,
        &mut TokenCache::new(theme::REVIEW_PARSED_FILES_CAPACITY),
    );
    rows.into_iter()
        .find(|row| matches!(row, DiffRow::Binary { slice: 0, .. }))
        .expect("a binary row for a binary file")
}

#[test]
fn binary_row_attributes_each_missing_lfs_object_to_its_own_side() {
    let old = not_downloaded("old-object-oid", 111);
    let new = not_downloaded("new-object-oid", 222);
    let files = vec![Arc::new(binary_file(Some(old), Some(new)))];
    let DiffRow::Binary { notice, .. } = binary_row(&files) else {
        panic!("expected a binary row");
    };
    let old_target = notice.old.expect("the old side is missing its download target");
    let new_target = notice.new.expect("the new side is missing its download target");
    assert_eq!(old_target.oid, "old-object-oid");
    assert_eq!(old_target.bytes, 111);
    assert_eq!(new_target.oid, "new-object-oid");
    assert_eq!(new_target.bytes, 222);
}

#[test]
fn binary_row_does_not_offer_a_download_for_an_already_found_side() {
    let old = not_downloaded("missing-oid", 333);
    let new = DiffBlob { working: None, oid: Some("found-oid".to_owned()), bytes: 444, lfs: None };
    let files = vec![Arc::new(binary_file(Some(old), Some(new)))];
    let DiffRow::Binary { notice, .. } = binary_row(&files) else {
        panic!("expected a binary row");
    };
    assert_eq!(notice.old.map(|target| target.oid), Some("missing-oid".to_owned()));
    assert!(notice.new.is_none());
}
