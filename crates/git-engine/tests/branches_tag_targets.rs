use crate::common;

use common::{commit_all, scratch_repo_path, test_signature, write_file};
use git_engine::list_branches_with_checkpoint;
use git2::{ObjectType, Oid, Repository};
use shared_errors::Error;

const FILE: &str = "tagged.txt";
const CONTENT: &str = "tagged\n";
const BLOB_CONTENT: &str = "not a commit\n";
const COMMIT_TAG: &str = "release";
const BLOB_TAG: &str = "blob-tag";
const BROKEN_TAG: &str = "broken";
const MISSING_OID: &str = "0123456789abcdef0123456789abcdef01234567";
const EXPECTED_TAG_POPULATION: usize = 1;

struct Fixture {
    directory: std::path::PathBuf,
    repo: Repository,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.directory).unwrap();
    }
}

impl Fixture {
    fn new(name: &str) -> Self {
        let directory = scratch_repo_path(name);
        std::fs::create_dir_all(&directory).unwrap();
        let repo = Repository::init(&directory).unwrap();
        write_file(&directory, FILE, CONTENT);
        let mut index = repo.index().unwrap();
        index.add_path(std::path::Path::new(FILE)).unwrap();
        index.write().unwrap();
        commit_all(&repo, "initial", None);
        Self { directory, repo }
    }

    fn path(&self) -> &str {
        self.directory.to_str().unwrap()
    }
}

#[test]
fn tag_pointing_at_a_blob_is_skipped_without_failing_the_listing() {
    let fixture = Fixture::new("tag-blob-target");
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    let signature = test_signature();
    fixture.repo.tag(COMMIT_TAG, head.as_object(), &signature, COMMIT_TAG, false).unwrap();
    let blob = fixture.repo.blob(BLOB_CONTENT.as_bytes()).unwrap();
    let blob_object = fixture.repo.find_object(blob, Some(ObjectType::Blob)).unwrap();
    fixture.repo.tag(BLOB_TAG, &blob_object, &signature, BLOB_TAG, false).unwrap();

    let refs = list_branches_with_checkpoint(fixture.path(), &|| Ok(())).unwrap();
    let tags: Vec<&str> = refs
        .iter()
        .filter(|reference| reference.full_name.starts_with("refs/tags/"))
        .map(|reference| reference.name.as_str())
        .collect();

    assert_eq!(tags.len(), EXPECTED_TAG_POPULATION);
    assert_eq!(tags, vec![COMMIT_TAG]);
    assert!(
        refs.iter().any(|reference| reference.name == COMMIT_TAG
            && reference.target_sha == head.id().to_string())
    );
}

#[test]
fn tag_whose_target_object_is_absent_from_the_odb_fails_the_listing() {
    let fixture = Fixture::new("tag-missing-object");
    let missing = Oid::from_str(MISSING_OID).unwrap();
    assert!(!fixture.repo.odb().unwrap().exists(missing));
    let tag_directory = fixture.repo.path().join("refs/tags");
    std::fs::create_dir_all(&tag_directory).unwrap();
    std::fs::write(tag_directory.join(BROKEN_TAG), format!("{missing}\n")).unwrap();
    assert_eq!(fixture.repo.tag_names(None).unwrap().len(), 1);

    let failure = list_branches_with_checkpoint(fixture.path(), &|| Ok(())).unwrap_err();

    assert!(matches!(failure, Error::Git { operation: "tag_peel", .. }), "{failure:?}");
}
