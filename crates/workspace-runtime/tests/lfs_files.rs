use shared_errors::{Error, Result};
use shared_types::LeftLfsFile;
use std::sync::atomic::{AtomicUsize, Ordering};
use workspace_runtime::lfs_files::{LfsHost, MAX_LEFT_FILES_PER_ANSWER, left_files_of};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const LONGEST_TEXT: usize = 3 * 4096;
const TOTAL_BYTES: usize = 32 * 1024 * 1024;

struct EndlessHost {
    page: Vec<LeftLfsFile>,
    answers: AtomicUsize,
}

impl EndlessHost {
    fn naming(page: Vec<LeftLfsFile>) -> Self {
        Self { page, answers: AtomicUsize::new(0) }
    }
}

impl LfsHost for EndlessHost {
    async fn read(&self, operation: ReadOperation) -> Result<ReadResult> {
        assert!(matches!(operation, ReadOperation::LfsFilesLeft { only_failed: false }));
        self.answers.fetch_add(1, Ordering::Relaxed);
        Ok(ReadResult::LfsFilesLeft(self.page.clone()))
    }

    async fn mutate(&self, _: MutationOperation) -> Result<MutationResult> {
        panic!("a list of files changes nothing")
    }
}

fn file(path: usize, blob_oid: usize, oid: usize, reason: usize) -> LeftLfsFile {
    LeftLfsFile {
        path: "p".repeat(path),
        blob_oid: "b".repeat(blob_oid),
        oid: "a".repeat(oid),
        size: 1,
        reason: Some("r".repeat(reason)),
    }
}

#[tokio::test]
async fn a_list_from_a_host_is_bounded_in_every_text_and_in_total() {
    let longest = file(LONGEST_TEXT, 64, 64, LONGEST_TEXT);
    let host = EndlessHost::naming(vec![longest.clone()]);
    assert_eq!(left_files_of(&host, false).await.unwrap(), std::slice::from_ref(&longest));

    let refused = [
        vec![file(LONGEST_TEXT + 1, 40, 64, 1)],
        vec![file(1, 65, 64, 1)],
        vec![file(1, 40, 65, 1)],
        vec![file(1, 40, 64, LONGEST_TEXT + 1)],
        vec![file(1, 40, 64, 1); MAX_LEFT_FILES_PER_ANSWER + 1],
    ];
    let mut checked = 0;
    for page in refused {
        let host = EndlessHost::naming(page);
        let error = left_files_of(&host, false).await.unwrap_err();
        assert!(matches!(error, Error::Validation { .. }), "{error}");
        assert_eq!(host.answers.load(Ordering::Relaxed), 1);
        checked += 1;
    }
    assert_eq!(checked, 5);

    let page = vec![longest; MAX_LEFT_FILES_PER_ANSWER];
    let page_bytes = MAX_LEFT_FILES_PER_ANSWER * 2 * (LONGEST_TEXT + 64);
    let host = EndlessHost::naming(page);
    let files = left_files_of(&host, false).await.unwrap();
    let answers = TOTAL_BYTES.div_ceil(page_bytes);
    assert_eq!(host.answers.load(Ordering::Relaxed), answers);
    assert_eq!(files.len(), answers * MAX_LEFT_FILES_PER_ANSWER);
}
