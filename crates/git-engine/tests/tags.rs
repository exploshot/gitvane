pub mod common;

use common::{commit_all, scratch_repo_path, write_file};
use git2::{ObjectType, Oid, Repository};
use git_engine::create_tag;
use shared_errors::Error;
use shared_types::{Signature, TagAnnotation, TagCreateRequest};

const FILE: &str = "tagged.txt";
const CONTENT: &str = "tagged\n";
const BLOB_CONTENT: &str = "not a commit\n";
const LIGHTWEIGHT_TAG: &str = "v1.0.0-lightweight";
const ANNOTATED_TAG: &str = "v1.0.0-annotated";
const COLLIDING_TAG: &str = "already-exists";
const BLOB_TARGET_TAG: &str = "blob-target";
const ILLEGAL_TAG_NAME: &str = "bad~name";
const MISSING_OID: &str = "0123456789abcdef0123456789abcdef01234567";
const TAGGER_NAME: &str = "Tag Author";
const TAGGER_EMAIL: &str = "tagger@example.test";
const TAGGER_TIMESTAMP: i64 = 1_700_000_000;
const TAGGER_OFFSET: i32 = 60;
const ANNOTATION_MESSAGE: &str = "release notes";
const OVER_LONG_MESSAGE_BYTES: usize = 16 * 1024 + 1;
const SINGLE_TAG_POPULATION: usize = 1;
const NO_TAG_POPULATION: usize = 0;

struct Fixture {
    directory: std::path::PathBuf,
    repo: Repository,
    head_oid: Oid,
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
        let head_oid = commit_all(&repo, "initial", None);
        Self { directory, repo, head_oid }
    }

    fn path(&self) -> &str {
        self.directory.to_str().unwrap()
    }
}

fn tagger() -> Signature {
    Signature {
        name: TAGGER_NAME.to_string(),
        email: TAGGER_EMAIL.to_string(),
        timestamp: TAGGER_TIMESTAMP,
        offset_minutes: TAGGER_OFFSET,
    }
}

fn lightweight_request(fixture: &Fixture, tag_name: &str) -> TagCreateRequest {
    TagCreateRequest {
        tag_name: tag_name.to_string(),
        target_oid: fixture.head_oid.to_string(),
        annotation: None,
    }
}

fn annotated_request(fixture: &Fixture, tag_name: &str) -> TagCreateRequest {
    TagCreateRequest {
        tag_name: tag_name.to_string(),
        target_oid: fixture.head_oid.to_string(),
        annotation: Some(TagAnnotation {
            message: ANNOTATION_MESSAGE.to_string(),
            tagger: tagger(),
        }),
    }
}

#[test]
fn lightweight_tag_points_directly_at_target_and_is_read_back_as_such() {
    let fixture = Fixture::new("tag-create-lightweight");
    let outcome =
        create_tag(fixture.path(), &lightweight_request(&fixture, LIGHTWEIGHT_TAG)).unwrap();

    assert!(!outcome.annotated);
    assert_eq!(outcome.tag_name, LIGHTWEIGHT_TAG);
    assert_eq!(outcome.target_oid, fixture.head_oid.to_string());
    assert_eq!(outcome.tag_oid, fixture.head_oid.to_string());
    assert_eq!(fixture.repo.tag_names(None).unwrap().len(), SINGLE_TAG_POPULATION);

    let reference = fixture.repo.find_reference(&format!("refs/tags/{LIGHTWEIGHT_TAG}")).unwrap();
    let direct_target = reference.target().unwrap();
    assert_eq!(direct_target, fixture.head_oid);
    let peeled = reference.peel(ObjectType::Any).unwrap();
    assert_eq!(peeled.id(), fixture.head_oid);
}

#[test]
fn annotated_tag_creates_a_distinct_tag_object_with_message_and_tagger() {
    let fixture = Fixture::new("tag-create-annotated");
    let outcome = create_tag(fixture.path(), &annotated_request(&fixture, ANNOTATED_TAG)).unwrap();

    assert!(outcome.annotated);
    assert_eq!(outcome.tag_name, ANNOTATED_TAG);
    assert_eq!(outcome.target_oid, fixture.head_oid.to_string());
    assert_ne!(outcome.tag_oid, outcome.target_oid);
    assert_eq!(fixture.repo.tag_names(None).unwrap().len(), SINGLE_TAG_POPULATION);

    let tag_oid = Oid::from_str(&outcome.tag_oid).unwrap();
    let tag_object = fixture.repo.find_tag(tag_oid).unwrap();
    assert_eq!(tag_object.target_id(), fixture.head_oid);
    assert_eq!(tag_object.message().unwrap(), Some(ANNOTATION_MESSAGE));
    assert_eq!(tag_object.tagger().unwrap().name().unwrap(), TAGGER_NAME);
    assert_eq!(tag_object.tagger().unwrap().email().unwrap(), TAGGER_EMAIL);
    assert_eq!(tag_object.tagger().unwrap().when().seconds(), TAGGER_TIMESTAMP);
    assert_eq!(tag_object.tagger().unwrap().when().offset_minutes(), TAGGER_OFFSET);

    let reference = fixture.repo.find_reference(&format!("refs/tags/{ANNOTATED_TAG}")).unwrap();
    assert_eq!(reference.target().unwrap(), tag_oid);
}

#[test]
fn illegal_tag_name_is_a_typed_refusal() {
    let fixture = Fixture::new("tag-illegal-name");
    let failure =
        create_tag(fixture.path(), &lightweight_request(&fixture, ILLEGAL_TAG_NAME)).unwrap_err();

    assert!(matches!(failure, Error::Validation { .. }), "{failure:?}");
    assert_eq!(fixture.repo.tag_names(None).unwrap().len(), NO_TAG_POPULATION);
}

#[test]
fn colliding_tag_name_is_refused_without_replacing_the_existing_tag() {
    let fixture = Fixture::new("tag-collision");
    create_tag(fixture.path(), &lightweight_request(&fixture, COLLIDING_TAG)).unwrap();
    write_file(&fixture.directory, FILE, "second\n");
    let mut index = fixture.repo.index().unwrap();
    index.add_path(std::path::Path::new(FILE)).unwrap();
    index.write().unwrap();
    let second_oid = commit_all(&fixture.repo, "second", Some(fixture.head_oid));

    let mut colliding = lightweight_request(&fixture, COLLIDING_TAG);
    colliding.target_oid = second_oid.to_string();
    let failure = create_tag(fixture.path(), &colliding).unwrap_err();

    assert!(
        matches!(failure, Error::TagExists { ref tag_name } if tag_name == COLLIDING_TAG),
        "{failure:?}"
    );
    let reference = fixture.repo.find_reference(&format!("refs/tags/{COLLIDING_TAG}")).unwrap();
    assert_eq!(reference.target().unwrap(), fixture.head_oid);
}

#[test]
fn unresolvable_target_oid_is_a_typed_refusal() {
    let fixture = Fixture::new("tag-missing-target");
    let missing = Oid::from_str(MISSING_OID).unwrap();
    assert!(!fixture.repo.odb().unwrap().exists(missing));
    let mut request = lightweight_request(&fixture, LIGHTWEIGHT_TAG);
    request.target_oid = MISSING_OID.to_string();

    let failure = create_tag(fixture.path(), &request).unwrap_err();

    assert!(
        matches!(failure, Error::TagTargetInvalid { ref tag_name, .. } if tag_name == LIGHTWEIGHT_TAG),
        "{failure:?}"
    );
    assert_eq!(fixture.repo.tag_names(None).unwrap().len(), NO_TAG_POPULATION);
}

#[test]
fn over_long_annotated_message_is_a_typed_refusal() {
    let fixture = Fixture::new("tag-message-too-long");
    let mut request = annotated_request(&fixture, ANNOTATED_TAG);
    request.annotation =
        Some(TagAnnotation { message: "a".repeat(OVER_LONG_MESSAGE_BYTES), tagger: tagger() });

    let failure = create_tag(fixture.path(), &request).unwrap_err();

    assert!(matches!(failure, Error::Validation { .. }), "{failure:?}");
    assert_eq!(fixture.repo.tag_names(None).unwrap().len(), NO_TAG_POPULATION);
}

#[test]
fn tag_on_a_non_commit_object_is_refused() {
    let fixture = Fixture::new("tag-non-commit-target");
    let blob_oid = fixture.repo.blob(BLOB_CONTENT.as_bytes()).unwrap();
    let mut request = lightweight_request(&fixture, BLOB_TARGET_TAG);
    request.target_oid = blob_oid.to_string();

    let failure = create_tag(fixture.path(), &request).unwrap_err();

    assert!(
        matches!(failure, Error::TagTargetInvalid { ref tag_name, .. } if tag_name == BLOB_TARGET_TAG),
        "{failure:?}"
    );
    assert_eq!(fixture.repo.tag_names(None).unwrap().len(), NO_TAG_POPULATION);
}

#[test]
fn malformed_tagger_signature_is_a_typed_refusal() {
    let fixture = Fixture::new("tag-invalid-signature");
    let mut request = annotated_request(&fixture, ANNOTATED_TAG);
    request.annotation =
        Some(TagAnnotation { message: ANNOTATION_MESSAGE.to_string(), tagger: tagger() });
    if let Some(annotation) = request.annotation.as_mut() {
        annotation.tagger.name = "bad\nname".to_string();
    }

    let failure = create_tag(fixture.path(), &request).unwrap_err();

    assert!(matches!(failure, Error::Validation { .. }), "{failure:?}");
    assert_eq!(fixture.repo.tag_names(None).unwrap().len(), NO_TAG_POPULATION);
}
