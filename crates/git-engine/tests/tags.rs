use crate::common;

use common::{commit_all, scratch_repo_path, write_file};
use git_engine::{GitEnvironmentPolicy, create_tag, list_tags};
use git2::{ObjectType, Oid, Repository};
use shared_errors::Error;
use shared_types::{TagAnnotation, TagCreateRequest};

const FILE: &str = "tagged.txt";
const CONTENT: &str = "tagged\n";
const BLOB_CONTENT: &str = "not a commit\n";
const LIGHTWEIGHT_TAG: &str = "v1.0.0-lightweight";
const ANNOTATED_TAG: &str = "v1.0.0-annotated";
const COLLIDING_TAG: &str = "already-exists";
const SOURCE_TAG: &str = "source-tag-object";
const TARGET_CASES: [&str; 4] = ["commit", "tree", "blob", "tag"];
const ILLEGAL_TAG_NAME: &str = "bad~name";
const MISSING_OID: &str = "0123456789abcdef0123456789abcdef01234567";
const TAGGER_NAME: &str = "Tag Author";
const TAGGER_EMAIL: &str = "tagger@example.test";
const ANNOTATION_MESSAGE: &str = "release notes";
const OVER_LONG_MESSAGE_BYTES: usize = 16 * 1024 + 1;
const SINGLE_TAG_POPULATION: usize = 1;
const NO_TAG_POPULATION: usize = 0;
const MISSING_IDENTITY_CASE: &str = "GITVANE_MISSING_TAG_IDENTITY";
#[cfg(unix)]
const SIGNED_ENV_CHILD: &str = "GITVANE_SIGNED_TAG_ENV_CHILD";
#[cfg(unix)]
const SIGNED_ENV_MARKER: &str = "GITVANE_SIGNED_TAG_ENV_MARKER";
#[cfg(unix)]
const REAL_GIT: &str = "GITVANE_SIGNED_TAG_REAL_GIT";
#[cfg(unix)]
const POISON_DATE: &str = "2009-02-13T23:31:30 +0000";
#[cfg(unix)]
const SIGNED_CONFIG_ENTRY_COUNT: &str = "2";
const EXCESS_TAG_COUNT: usize = 100_001;
const LONG_TAG_NAME_BYTES: usize = 255;
const LONG_TAG_COUNT: usize = 16_500;
const PACKED_REFS: &str = "packed-refs";
const PACKED_REFS_HEADER: &str = "# pack-refs with: peeled fully-peeled sorted\n";

#[test]
fn list_tags_refuses_excessive_tag_count() {
    let fixture = Fixture::new("tag-list-limit");
    let mut packed = String::from(PACKED_REFS_HEADER);
    for index in 0..EXCESS_TAG_COUNT {
        packed.push_str(&format!("{} refs/tags/t{index}\n", fixture.head_oid));
    }
    std::fs::write(fixture.repo.path().join(PACKED_REFS), packed).unwrap();
    assert_eq!(fixture.repo.tag_names(None).unwrap().len(), EXCESS_TAG_COUNT);
    let error = list_tags(fixture.path(), GitEnvironmentPolicy::ScrubInherited).unwrap_err();
    assert!(matches!(error, Error::TagCountLimitExceeded { .. }), "{error:?}");
}

#[test]
fn list_tags_refuses_excessive_tag_name_bytes() {
    let fixture = Fixture::new("tag-list-bytes");
    let mut packed = String::from(PACKED_REFS_HEADER);
    for index in 0..LONG_TAG_COUNT {
        packed.push_str(&format!(
            "{} refs/tags/{index:a>width$}\n",
            fixture.head_oid,
            width = LONG_TAG_NAME_BYTES
        ));
    }
    std::fs::write(fixture.repo.path().join(PACKED_REFS), packed).unwrap();
    assert_eq!(fixture.repo.tag_names(None).unwrap().len(), LONG_TAG_COUNT);
    let error = list_tags(fixture.path(), GitEnvironmentPolicy::ScrubInherited).unwrap_err();
    assert!(matches!(error, Error::OutputLimitExceeded { .. }), "{error:?}");
}

#[test]
fn list_tags_returns_annotated_and_lightweight_tags_in_name_order_not_creation_order() {
    let fixture = Fixture::new("tag-list-git2");
    assert_eq!(
        list_tags(fixture.path(), GitEnvironmentPolicy::ScrubInherited).unwrap().len(),
        NO_TAG_POPULATION
    );
    let head = fixture.repo.find_object(fixture.head_oid, None).unwrap();
    let tagger = git2::Signature::now(TAGGER_NAME, TAGGER_EMAIL).unwrap();
    let lightweight_oid = fixture.repo.tag_lightweight(LIGHTWEIGHT_TAG, &head, false).unwrap();
    assert_eq!(lightweight_oid, fixture.head_oid);
    let annotated_oid =
        fixture.repo.tag(ANNOTATED_TAG, &head, &tagger, ANNOTATION_MESSAGE, false).unwrap();
    assert_eq!(
        fixture.repo.find_object(annotated_oid, None).unwrap().kind(),
        Some(ObjectType::Tag)
    );
    let listed = list_tags(fixture.path(), GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_eq!(listed.len(), fixture.repo.tag_names(None).unwrap().len());
    assert_eq!(listed, [ANNOTATED_TAG, LIGHTWEIGHT_TAG]);
}

#[cfg(unix)]
#[test]
fn signed_tag_subprocess_ignores_daemon_identity_and_dates() {
    if let Some(marker) = std::env::var_os(SIGNED_ENV_CHILD) {
        let fixture = Fixture::new("tag-signed-environment");
        let mut request = annotated_request(&fixture, ANNOTATED_TAG);
        request.sign = true;
        let outcome = create_tag(fixture.path(), &request, GitEnvironmentPolicy::ScrubInherited)
            .expect("signed tag subprocess");
        assert!(outcome.annotated);
        assert_eq!(outcome.target_oid, fixture.head_oid.to_string());
        let reference = fixture
            .repo
            .find_reference(&format!("refs/tags/{ANNOTATED_TAG}"))
            .expect("created tag reference");
        assert_eq!(
            reference.target().expect("tag oid"),
            Oid::from_str(&outcome.tag_oid).expect("outcome oid")
        );
        let tag = fixture
            .repo
            .find_tag(Oid::from_str(&outcome.tag_oid).expect("tag oid"))
            .expect("created tag object");
        assert_eq!(tag.tagger().expect("tagger").name().expect("tagger name"), TAGGER_NAME);
        assert_eq!(tag.tagger().expect("tagger").email().expect("tagger email"), TAGGER_EMAIL);
        let captured = std::fs::read_to_string(marker).expect("signed tag subprocess capture");
        assert_eq!(captured, "|||||||||");
        return;
    }
    let directory = tempfile::tempdir().expect("shim directory");
    let real_git = std::process::Command::new("which").arg("git").output().expect("locate git");
    assert!(real_git.status.success());
    let real_git = String::from_utf8(real_git.stdout).expect("git path");
    let shim = directory.path().join("git");
    common::script_fixture::write_executable(
        &shim,
        "#!/bin/sh\nif [ \"$3\" = tag ]; then printf '%s|%s|%s|%s|%s|%s|%s|%s|%s|%s' \"$GIT_AUTHOR_NAME\" \"$GIT_AUTHOR_EMAIL\" \"$GIT_AUTHOR_DATE\" \"$GIT_COMMITTER_NAME\" \"$GIT_COMMITTER_EMAIL\" \"$GIT_COMMITTER_DATE\" \"$GIT_CONFIG_COUNT\" \"$GIT_CONFIG_PARAMETERS\" \"$GIT_CONFIG_SYSTEM\" \"$GIT_CONFIG_NOSYSTEM\" > \"$GITVANE_SIGNED_TAG_ENV_MARKER\"; repo=$2; shift 3; if [ \"$1\" != -s ]; then exit 1; fi; shift; exec \"$GITVANE_SIGNED_TAG_REAL_GIT\" -C \"$repo\" tag -a \"$@\"; fi\nexec \"$GITVANE_SIGNED_TAG_REAL_GIT\" \"$@\"\n",
    );
    let original_path = std::env::var_os("PATH").expect("PATH");
    let mut paths = vec![directory.path().to_path_buf()];
    paths.extend(std::env::split_paths(&original_path));
    let path = std::env::join_paths(paths).expect("shim PATH");
    let marker = directory.path().join("tag-env");
    let system_config = directory.path().join("daemon-system.gitconfig");
    std::fs::write(&system_config, "[user]\n\tname = Daemon User\n\temail = daemon@example.test\n")
        .expect("daemon system config");
    let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .args([
            "--exact",
            "tags::signed_tag_subprocess_ignores_daemon_identity_and_dates",
            "--nocapture",
        ])
        .env(SIGNED_ENV_CHILD, &marker)
        .env(SIGNED_ENV_MARKER, &marker)
        .env(REAL_GIT, real_git.trim())
        .env("PATH", path)
        .env("GIT_AUTHOR_NAME", "Daemon User")
        .env("GIT_AUTHOR_EMAIL", "daemon@example.test")
        .env("GIT_AUTHOR_DATE", POISON_DATE)
        .env("GIT_COMMITTER_NAME", "Daemon User")
        .env("GIT_COMMITTER_EMAIL", "daemon@example.test")
        .env("GIT_COMMITTER_DATE", POISON_DATE)
        .env("GIT_CONFIG_COUNT", SIGNED_CONFIG_ENTRY_COUNT)
        .env("GIT_CONFIG_KEY_0", "user.name")
        .env("GIT_CONFIG_VALUE_0", "Daemon User")
        .env("GIT_CONFIG_KEY_1", "user.email")
        .env("GIT_CONFIG_VALUE_1", "daemon@example.test")
        .env("GIT_CONFIG_PARAMETERS", "'user.name=Daemon User' 'user.email=daemon@example.test'")
        .env("GIT_CONFIG_SYSTEM", &system_config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("signed tag child");
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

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
        let mut config = repo.config().unwrap();
        config.set_str("user.name", TAGGER_NAME).unwrap();
        config.set_str("user.email", TAGGER_EMAIL).unwrap();
        Self { directory, repo, head_oid }
    }

    fn path(&self) -> &str {
        self.directory.to_str().unwrap()
    }
}

fn lightweight_request(fixture: &Fixture, tag_name: &str) -> TagCreateRequest {
    TagCreateRequest {
        tag_name: tag_name.to_string(),
        target_oid: fixture.head_oid.to_string(),
        annotation: None,
        sign: false,
    }
}

fn annotated_request(fixture: &Fixture, tag_name: &str) -> TagCreateRequest {
    TagCreateRequest {
        tag_name: tag_name.to_string(),
        target_oid: fixture.head_oid.to_string(),
        annotation: Some(TagAnnotation { message: ANNOTATION_MESSAGE.to_string() }),
        sign: false,
    }
}

#[test]
fn lightweight_tag_points_directly_at_target_and_is_read_back_as_such() {
    let fixture = Fixture::new("tag-create-lightweight");
    let outcome = create_tag(
        fixture.path(),
        &lightweight_request(&fixture, LIGHTWEIGHT_TAG),
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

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
    let before = fixture.repo.signature().unwrap().when();
    let outcome = create_tag(
        fixture.path(),
        &annotated_request(&fixture, ANNOTATED_TAG),
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let after = fixture.repo.signature().unwrap().when();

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
    let when = tag_object.tagger().unwrap().when();
    assert!((before.seconds()..=after.seconds()).contains(&when.seconds()));
    assert!([before.offset_minutes(), after.offset_minutes()].contains(&when.offset_minutes()));

    let reference = fixture.repo.find_reference(&format!("refs/tags/{ANNOTATED_TAG}")).unwrap();
    assert_eq!(reference.target().unwrap(), tag_oid);
}

#[test]
fn illegal_tag_name_is_a_typed_refusal() {
    let fixture = Fixture::new("tag-illegal-name");
    let failure = create_tag(
        fixture.path(),
        &lightweight_request(&fixture, ILLEGAL_TAG_NAME),
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();

    assert!(matches!(failure, Error::Validation { .. }), "{failure:?}");
    assert_eq!(fixture.repo.tag_names(None).unwrap().len(), NO_TAG_POPULATION);
}

#[test]
fn colliding_tag_name_is_refused_without_replacing_the_existing_tag() {
    let fixture = Fixture::new("tag-collision");
    create_tag(
        fixture.path(),
        &lightweight_request(&fixture, COLLIDING_TAG),
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    write_file(&fixture.directory, FILE, "second\n");
    let mut index = fixture.repo.index().unwrap();
    index.add_path(std::path::Path::new(FILE)).unwrap();
    index.write().unwrap();
    let second_oid = commit_all(&fixture.repo, "second", Some(fixture.head_oid));

    let mut colliding = lightweight_request(&fixture, COLLIDING_TAG);
    colliding.target_oid = second_oid.to_string();
    let failure =
        create_tag(fixture.path(), &colliding, GitEnvironmentPolicy::ScrubInherited).unwrap_err();

    assert!(
        matches!(failure, Error::TagExists { ref tag_name } if tag_name == COLLIDING_TAG),
        "{failure:?}"
    );
    let reference = fixture.repo.find_reference(&format!("refs/tags/{COLLIDING_TAG}")).unwrap();
    assert_eq!(reference.target().unwrap(), fixture.head_oid);
}

#[test]
fn signed_tag_collision_is_a_typed_refusal_without_replacing_the_existing_tag() {
    let fixture = Fixture::new("tag-signed-collision");
    create_tag(
        fixture.path(),
        &lightweight_request(&fixture, COLLIDING_TAG),
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let mut request = annotated_request(&fixture, COLLIDING_TAG);
    request.sign = true;

    let failure =
        create_tag(fixture.path(), &request, GitEnvironmentPolicy::ScrubInherited).unwrap_err();

    assert!(
        matches!(failure, Error::TagExists { ref tag_name } if tag_name == COLLIDING_TAG),
        "{failure:?}"
    );
    let reference = fixture.repo.find_reference(&format!("refs/tags/{COLLIDING_TAG}")).unwrap();
    assert_eq!(reference.target().unwrap(), fixture.head_oid);
    assert_eq!(fixture.repo.tag_names(None).unwrap().len(), SINGLE_TAG_POPULATION);
}

#[test]
fn unresolvable_target_oid_is_a_typed_refusal() {
    let fixture = Fixture::new("tag-missing-target");
    let missing = Oid::from_str(MISSING_OID).unwrap();
    assert!(!fixture.repo.odb().unwrap().exists(missing));
    let mut request = lightweight_request(&fixture, LIGHTWEIGHT_TAG);
    request.target_oid = MISSING_OID.to_string();

    let failure =
        create_tag(fixture.path(), &request, GitEnvironmentPolicy::ScrubInherited).unwrap_err();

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
    request.annotation = Some(TagAnnotation { message: "a".repeat(OVER_LONG_MESSAGE_BYTES) });

    let failure =
        create_tag(fixture.path(), &request, GitEnvironmentPolicy::ScrubInherited).unwrap_err();

    assert!(matches!(failure, Error::Validation { .. }), "{failure:?}");
    assert_eq!(fixture.repo.tag_names(None).unwrap().len(), NO_TAG_POPULATION);
}

#[test]
fn signing_without_an_annotation_is_refused_before_creating_a_tag() {
    let fixture = Fixture::new("tag-sign-without-message");
    let mut request = lightweight_request(&fixture, ANNOTATED_TAG);
    request.sign = true;

    let failure =
        create_tag(fixture.path(), &request, GitEnvironmentPolicy::ScrubInherited).unwrap_err();

    assert!(matches!(failure, Error::Validation { .. }), "{failure:?}");
    assert_eq!(fixture.repo.tag_names(None).unwrap().len(), NO_TAG_POPULATION);
}

#[test]
fn lightweight_and_annotated_tags_preserve_each_git_object_target() {
    let fixture = Fixture::new("tag-object-targets");
    let tree_oid = fixture.repo.find_commit(fixture.head_oid).unwrap().tree_id();
    let blob_oid = fixture.repo.blob(BLOB_CONTENT.as_bytes()).unwrap();
    let source = create_tag(
        fixture.path(),
        &annotated_request(&fixture, SOURCE_TAG),
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let tag_oid = Oid::from_str(&source.tag_oid).unwrap();
    let targets = [fixture.head_oid, tree_oid, blob_oid, tag_oid];
    assert_eq!(targets.len(), TARGET_CASES.len());

    for (name, target_oid) in TARGET_CASES.into_iter().zip(targets) {
        let lightweight_name = format!("{name}-lightweight");
        let mut lightweight = lightweight_request(&fixture, &lightweight_name);
        lightweight.target_oid = target_oid.to_string();
        let outcome =
            create_tag(fixture.path(), &lightweight, GitEnvironmentPolicy::ScrubInherited).unwrap();
        assert!(!outcome.annotated);
        assert_eq!(outcome.target_oid, target_oid.to_string());
        assert_eq!(outcome.tag_oid, target_oid.to_string());
        let reference =
            fixture.repo.find_reference(&format!("refs/tags/{lightweight_name}")).unwrap();
        assert_eq!(reference.target().unwrap(), target_oid);

        let annotated_name = format!("{name}-annotated");
        let mut annotated = annotated_request(&fixture, &annotated_name);
        annotated.target_oid = target_oid.to_string();
        let outcome =
            create_tag(fixture.path(), &annotated, GitEnvironmentPolicy::ScrubInherited).unwrap();
        assert!(outcome.annotated);
        assert_eq!(outcome.target_oid, target_oid.to_string());
        let created_tag = fixture.repo.find_tag(Oid::from_str(&outcome.tag_oid).unwrap()).unwrap();
        assert_eq!(created_tag.target_id(), target_oid);
    }
}

#[test]
fn malformed_configured_tagger_is_a_typed_refusal() {
    let fixture = Fixture::new("tag-invalid-signature");
    fixture.repo.config().unwrap().set_str("user.email", "contains spaces").unwrap();
    let failure = create_tag(
        fixture.path(),
        &annotated_request(&fixture, ANNOTATED_TAG),
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(failure, Error::Validation { .. }), "{failure:?}");
    assert_eq!(fixture.repo.tag_names(None).unwrap().len(), NO_TAG_POPULATION);
}

#[test]
fn missing_repository_identity_refuses_annotations_but_allows_lightweight_tags() {
    for key in ["user.name", "user.email"] {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "tags::missing_tag_identity_child", "--nocapture"])
            .env(MISSING_IDENTITY_CASE, key)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{key}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
#[ignore = "isolated child fixture configures process-global libgit2 paths"]
fn missing_tag_identity_child() {
    let missing = std::env::var(MISSING_IDENTITY_CASE).unwrap();
    let config_root = tempfile::tempdir().unwrap();
    unsafe {
        for level in [git2::ConfigLevel::System, git2::ConfigLevel::Global, git2::ConfigLevel::XDG]
        {
            git2::opts::set_search_path(level, config_root.path().to_str().unwrap()).unwrap();
        }
    }
    let fixture = Fixture::new("tag-missing-identity");
    fixture.repo.config().unwrap().remove(&missing).unwrap();
    let failure = create_tag(
        fixture.path(),
        &annotated_request(&fixture, ANNOTATED_TAG),
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(
        matches!(failure, Error::Validation { ref reason }
        if reason.contains("user.name") && reason.contains("user.email")),
        "{failure:?}"
    );
    assert_eq!(fixture.repo.tag_names(None).unwrap().len(), NO_TAG_POPULATION);
    let outcome = create_tag(
        fixture.path(),
        &lightweight_request(&fixture, LIGHTWEIGHT_TAG),
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(!outcome.annotated);
    assert_eq!(fixture.repo.tag_names(None).unwrap().len(), SINGLE_TAG_POPULATION);
}
