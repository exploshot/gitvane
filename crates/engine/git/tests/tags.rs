use crate::common;

use common::{commit_all, scratch_repo_path, write_file};
use engine_git::{GitEnvironmentPolicy, create_tag, list_tags};
use git2::{ObjectType, Oid, Repository};
use shared_errors::Error;
use shared_types::{TagAnnotation, TagCreateRequest};

const FILE: &str = "tagged.txt";
const CONTENT: &str = "tagged\n";
const LIGHTWEIGHT_TAG: &str = "v1.0.0-lightweight";
const ANNOTATED_TAG: &str = "v1.0.0-annotated";
const COLLIDING_TAG: &str = "already-exists";
const ILLEGAL_TAG_NAME: &str = "bad~name";
const TAGGER_NAME: &str = "Tag Author";
const TAGGER_EMAIL: &str = "tagger@example.test";
const ANNOTATION_MESSAGE: &str = "release notes";
const SINGLE_TAG_POPULATION: usize = 1;
const NO_TAG_POPULATION: usize = 0;
#[cfg(unix)]
const SIGNED_ENV_CHILD: &str = "GITVANE_SIGNED_TAG_ENV_CHILD";
#[cfg(unix)]
const SIGNED_ENV_MARKER: &str = "GITVANE_SIGNED_TAG_ENV_MARKER";
#[cfg(unix)]
const POISON_DATE: &str = "2009-02-13T23:31:30 +0000";
#[cfg(unix)]
const SIGNED_CONFIG_ENTRY_COUNT: &str = "2";

#[test]
fn list_tags_returns_annotated_and_lightweight_tags_in_name_order_not_creation_order() {
    let fixture = Fixture::new("tag-list-git2");
    assert_eq!(
        list_tags(fixture.path(), GitEnvironmentPolicy::ScrubInherited).unwrap().names.len(),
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
    assert_eq!(listed.names.len(), fixture.repo.tag_names(None).unwrap().len());
    assert_eq!(listed.names, [ANNOTATED_TAG, LIGHTWEIGHT_TAG]);
    assert!(!listed.more);
}

#[test]
fn list_tags_orders_numbers_by_value_without_a_configured_sort() {
    let fixture = Fixture::new("tag-list-numbers");
    let head = fixture.repo.find_object(fixture.head_oid, None).unwrap();
    for name in ["v1.0.0", "v1.0.0-beta.10", "v1.0.0-beta.2", "v1.0.0-beta.1"] {
        fixture.repo.tag_lightweight(name, &head, false).unwrap();
    }
    let listed = list_tags(fixture.path(), GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_eq!(listed.names, ["v1.0.0-beta.1", "v1.0.0-beta.2", "v1.0.0-beta.10", "v1.0.0"]);
}

#[test]
fn above_the_limit_the_newest_tags_are_listed() {
    let fixture = Fixture::new("tag-list-limit");
    let head = fixture.repo.find_commit(fixture.head_oid).unwrap();
    let later = git2::Signature::new(
        TAGGER_NAME,
        TAGGER_EMAIL,
        &git2::Time::new(head.time().seconds() + 1, 0),
    )
    .unwrap();
    let newer = fixture
        .repo
        .commit(None, &later, &later, "newer", &head.tree().unwrap(), &[&head])
        .unwrap();
    let older: String = (0..=engine_git::TAG_LIST_LIMIT)
        .map(|index| format!("{} refs/tags/a{index:06}\n", fixture.head_oid))
        .collect();
    std::fs::write(
        fixture.repo.path().join("packed-refs"),
        format!("{older}{newer} refs/tags/z-newest\n"),
    )
    .unwrap();

    let listed = list_tags(fixture.path(), GitEnvironmentPolicy::ScrubInherited).unwrap();

    assert!(listed.more);
    assert_eq!(listed.names.len(), engine_git::TAG_LIST_LIMIT);
    assert!(listed.names.iter().any(|name| name == "z-newest"));
}

#[test]
fn list_tags_cuts_names_beyond_the_byte_limit_and_says_so() {
    let fixture = Fixture::new("tag-list-bytes");
    let padding = "x".repeat(200);
    let count = engine_git::MAX_LIST_TAG_BYTES / padding.len() + 1;
    let packed: String = (0..count)
        .map(|index| format!("{} refs/tags/{padding}{index:06}\n", fixture.head_oid))
        .collect();
    std::fs::write(fixture.repo.path().join("packed-refs"), packed).unwrap();

    let listed = list_tags(fixture.path(), GitEnvironmentPolicy::ScrubInherited).unwrap();

    assert!(listed.more);
    assert!(!listed.names.is_empty() && listed.names.len() < count);
    let bytes: usize = listed.names.iter().map(String::len).sum();
    assert!(bytes <= engine_git::MAX_LIST_TAG_BYTES);
}

#[cfg(unix)]
#[test]
fn signed_tag_signer_ignores_daemon_identity_and_dates() {
    if let Some(marker) = std::env::var_os(SIGNED_ENV_CHILD) {
        let fixture = Fixture::new("tag-signed-environment");
        let mut request = annotated_request(&fixture, ANNOTATED_TAG);
        request.sign = true;
        fixture
            .repo
            .config()
            .unwrap()
            .set_str("gpg.program", std::env::var("GITVANE_TEST_SIGNER").unwrap().as_str())
            .unwrap();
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
    let signer = directory.path().join("recording-signer");
    common::script_fixture::write_executable(
        &signer,
        "#!/bin/sh\nprintf '%s|%s|%s|%s|%s|%s|%s|%s|%s|%s' \"$GIT_AUTHOR_NAME\" \"$GIT_AUTHOR_EMAIL\" \"$GIT_AUTHOR_DATE\" \"$GIT_COMMITTER_NAME\" \"$GIT_COMMITTER_EMAIL\" \"$GIT_COMMITTER_DATE\" \"$GIT_CONFIG_COUNT\" \"$GIT_CONFIG_PARAMETERS\" \"$GIT_CONFIG_SYSTEM\" \"$GIT_CONFIG_NOSYSTEM\" > \"$GITVANE_SIGNED_TAG_ENV_MARKER\"\ncat >/dev/null\nprintf '%s\\n' '-----BEGIN PGP SIGNATURE-----' 'fixture' '-----END PGP SIGNATURE-----'\nprintf '[GNUPG:] SIG_CREATED D 1 10 00 1700000000 fixture\\n' >&2\n",
    );
    let marker = directory.path().join("tag-env");
    let system_config = directory.path().join("daemon-system.gitconfig");
    std::fs::write(&system_config, "[user]\n\tname = Daemon User\n\temail = daemon@example.test\n")
        .expect("daemon system config");
    let output = test_support::test_process(&test_support::this_test())
        .arg("--nocapture")
        .env(SIGNED_ENV_CHILD, &marker)
        .env(SIGNED_ENV_MARKER, &marker)
        .env("GITVANE_TEST_SIGNER", &signer)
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
    test_support::assert_one_test_ran(&output);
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
        test_support::stage(&repo, FILE);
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

const CLEANUP_TWIN_TEXTS: [&str; 5] = [
    "\n\n  leading blank lines above  \n# a comment line\nmiddle text with trailing spaces   \n\n\ntrailing blank lines",
    "line with trailing spaces   \nsecond line\t\t",
    "kept line\n# comment line\nanother kept",
    "no newline at all",
    "kept\n   # indented, not a comment\nend",
];

#[test]
fn annotated_tag_message_matches_git_cleanup_when_signed_or_honouring_caller() {
    for (index, text) in CLEANUP_TWIN_TEXTS.iter().enumerate() {
        let fixture = Fixture::new(&format!("tag-cleanup-twin-{index}"));
        let git_name = format!("stock-{index}");
        let status = test_support::isolated_git_command(&fixture.directory)
            .args(["tag", "-a", "-m", text, &git_name])
            .status()
            .unwrap();
        assert!(status.success());
        let expected = fixture
            .repo
            .find_reference(&format!("refs/tags/{git_name}"))
            .unwrap()
            .peel_to_tag()
            .unwrap()
            .message_bytes()
            .unwrap()
            .to_vec();

        let mut request = annotated_request(&fixture, &format!("product-{index}"));
        request.annotation = Some(TagAnnotation { message: (*text).to_string() });
        create_tag(fixture.path(), &request, GitEnvironmentPolicy::HonourCaller).unwrap();
        let produced = fixture
            .repo
            .find_reference(&format!("refs/tags/product-{index}"))
            .unwrap()
            .peel_to_tag()
            .unwrap()
            .message_bytes()
            .unwrap()
            .to_vec();
        assert_eq!(produced, expected, "text index {index}");
    }
}

#[test]
fn unsigned_tag_message_is_kept_byte_for_byte_without_honouring_caller() {
    let fixture = Fixture::new("tag-cleanup-verbatim");
    let text = CLEANUP_TWIN_TEXTS[0];
    let mut request = annotated_request(&fixture, "verbatim-tag");
    request.annotation = Some(TagAnnotation { message: text.to_string() });
    create_tag(fixture.path(), &request, GitEnvironmentPolicy::ScrubInherited).unwrap();
    let produced = fixture
        .repo
        .find_reference("refs/tags/verbatim-tag")
        .unwrap()
        .peel_to_tag()
        .unwrap()
        .message_bytes()
        .unwrap()
        .to_vec();
    assert_eq!(produced, text.as_bytes());
}

#[test]
fn signing_requested_without_a_message_is_refused_without_a_terminal() {
    let fixture = Fixture::new("tag-sign-no-message-refused");
    let mut request = lightweight_request(&fixture, "sign-no-message");
    request.sign = true;
    let error =
        create_tag(fixture.path(), &request, GitEnvironmentPolicy::HonourCaller).unwrap_err();
    assert!(matches!(error, Error::Validation { .. }));
}

#[test]
fn config_only_signing_without_a_message_is_refused_without_a_terminal() {
    let fixture = Fixture::new("tag-sign-config-no-message-refused");
    fixture.repo.config().unwrap().set_bool("tag.gpgSign", true).unwrap();
    let request = lightweight_request(&fixture, "sign-config-no-message");
    let error =
        create_tag(fixture.path(), &request, GitEnvironmentPolicy::HonourCaller).unwrap_err();
    assert!(matches!(error, Error::Validation { .. }));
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
fn a_tag_message_keeps_lines_that_start_with_a_number_sign() {
    const TEXT: &str = "#123 release\n\n# highlights\n";
    let fixture = Fixture::new("tag-number-sign");
    let mut request = annotated_request(&fixture, ANNOTATED_TAG);
    request.annotation = Some(TagAnnotation { message: TEXT.to_owned() });
    let outcome =
        create_tag(fixture.path(), &request, GitEnvironmentPolicy::ScrubInherited).unwrap();
    let tag = fixture.repo.find_tag(Oid::from_str(&outcome.tag_oid).unwrap()).unwrap();
    assert_eq!(tag.message().unwrap(), Some(TEXT));
}

#[test]
fn describe_names_a_commit_after_the_nearest_usable_tag() {
    let fixture = Fixture::new("tag-describe");
    let spec = engine_git::DescribeSpec::default();
    let run = |spec: &engine_git::DescribeSpec| {
        engine_git::describe(fixture.path(), spec, &|| Ok(())).unwrap()
    };
    let named = |name: String| engine_git::DescribeOutcome::Described(name);
    assert!(matches!(run(&spec), engine_git::DescribeOutcome::Refused(reason)
        if reason.starts_with("No names found")));
    let parent = fixture.repo.find_commit(fixture.head_oid).unwrap();
    fixture.repo.tag_lightweight("light", parent.as_object(), false).unwrap();
    assert!(matches!(run(&spec), engine_git::DescribeOutcome::Refused(reason)
        if reason.ends_with("try --tags.")));
    let tags = engine_git::DescribeSpec { tags: true, ..spec.clone() };
    assert_eq!(run(&tags), named("light".to_owned()));
    let tagger = git2::Signature::now(TAGGER_NAME, TAGGER_EMAIL).unwrap();
    fixture.repo.tag("v1.0", parent.as_object(), &tagger, ANNOTATION_MESSAGE, false).unwrap();
    let tree = parent.tree().unwrap();
    let commit = |reference, message, parents: &[&git2::Commit<'_>]| {
        let oid =
            fixture.repo.commit(reference, &tagger, &tagger, message, &tree, parents).unwrap();
        fixture.repo.find_commit(oid).unwrap()
    };
    let side = commit(None, "side", &[&parent]);
    let main = commit(Some("HEAD"), "main", &[&parent]);
    let merge = commit(Some("HEAD"), "merge", &[&main, &side]);
    let abbreviated = &merge.id().to_string()[..7];
    assert_eq!(run(&spec), named(format!("v1.0-3-g{abbreviated}")));
    let first = engine_git::DescribeSpec { first_parent: true, ..spec.clone() };
    assert_eq!(run(&first), named(format!("v1.0-2-g{abbreviated}")));
    let excluded = engine_git::DescribeSpec {
        excluding: vec!["v*".to_owned()],
        tags: true,
        abbrev: Some(0),
        ..spec
    };
    assert_eq!(run(&excluded), named("light".to_owned()));
}

#[test]
fn describe_counts_a_merged_history_older_than_the_tagged_line() {
    let fixture = Fixture::new("tag-describe-merged");
    let tree = fixture.repo.find_commit(fixture.head_oid).unwrap().tree().unwrap();
    let commit = |seconds, parents: &[&git2::Commit<'_>]| {
        let time = git2::Time::new(seconds, 0);
        let signature = git2::Signature::new(TAGGER_NAME, TAGGER_EMAIL, &time).unwrap();
        let oid = fixture
            .repo
            .commit(None, &signature, &signature, &seconds.to_string(), &tree, parents)
            .unwrap();
        fixture.repo.find_commit(oid).unwrap()
    };
    let root = commit(100, &[]);
    let tagged = commit(200, &[&root]);
    let unrelated = commit(10, &[]);
    let side = commit(20, &[&unrelated]);
    let merge = commit(300, &[&tagged, &side]);
    let elsewhere = commit(30, &[]);
    let tagger = git2::Signature::now(TAGGER_NAME, TAGGER_EMAIL).unwrap();
    for (name, target) in [("v1", &tagged), ("v2", &elsewhere)] {
        fixture.repo.tag(name, target.as_object(), &tagger, ANNOTATION_MESSAGE, false).unwrap();
    }
    let spec = engine_git::DescribeSpec {
        revision: Some(merge.id().to_string()),
        ..engine_git::DescribeSpec::default()
    };
    let abbreviated = &merge.id().to_string()[..7];
    assert_eq!(
        engine_git::describe(fixture.path(), &spec, &|| Ok(())).unwrap(),
        engine_git::DescribeOutcome::Described(format!("v1-3-g{abbreviated}"))
    );
}

#[test]
fn describe_uses_every_ref_or_the_tag_that_contains_a_commit() {
    let fixture = Fixture::new("tag-describe-refs");
    let tree = fixture.repo.find_commit(fixture.head_oid).unwrap().tree().unwrap();
    let commit = |seconds, parents: &[&git2::Commit<'_>]| {
        let time = git2::Time::new(seconds, 0);
        let signature = git2::Signature::new(TAGGER_NAME, TAGGER_EMAIL, &time).unwrap();
        let oid = fixture
            .repo
            .commit(None, &signature, &signature, &seconds.to_string(), &tree, parents)
            .unwrap();
        fixture.repo.find_commit(oid).unwrap()
    };
    let root = commit(100, &[]);
    let side = commit(200, &[&root]);
    let main = commit(300, &[&root]);
    let merge = commit(400, &[&main, &side]);
    let tip = commit(500, &[&merge]);
    let tagger = git2::Signature::now(TAGGER_NAME, TAGGER_EMAIL).unwrap();
    fixture.repo.tag("v2", tip.as_object(), &tagger, ANNOTATION_MESSAGE, false).unwrap();
    fixture.repo.reference("refs/heads/topic", side.id(), true, "topic").unwrap();
    let run = |revision: git2::Oid, spec: engine_git::DescribeSpec| {
        let spec = engine_git::DescribeSpec { revision: Some(revision.to_string()), ..spec };
        engine_git::describe(fixture.path(), &spec, &|| Ok(())).unwrap()
    };
    let named = |name: &str| engine_git::DescribeOutcome::Described(name.to_owned());
    let spec = engine_git::DescribeSpec::default();
    let all = engine_git::DescribeSpec { all: true, ..spec.clone() };
    assert_eq!(run(side.id(), all.clone()), named("heads/topic"));
    let contains = engine_git::DescribeSpec { contains: true, ..spec.clone() };
    assert_eq!(run(tip.id(), contains.clone()), named("v2^0"));
    assert_eq!(run(main.id(), contains.clone()), named("v2~2"));
    assert_eq!(run(side.id(), contains.clone()), named("v2~1^2"));
    assert_eq!(run(root.id(), contains.clone()), named("v2~3"));
    let none = engine_git::DescribeSpec { candidates: Some(0), ..spec };
    assert!(matches!(run(merge.id(), none), engine_git::DescribeOutcome::Refused(reason)
        if reason.starts_with("no tag exactly matches")));
    let object =
        fixture.repo.tag("v3", main.as_object(), &tagger, ANNOTATION_MESSAGE, false).unwrap();
    fixture.repo.reference("refs/keep/old", object, true, "keep").unwrap();
    fixture.repo.tag_delete("v3").unwrap();
    assert_eq!(run(main.id(), all), named("tags/v3"));
    fixture.repo.reference("refs/v2", tip.id(), true, "shadow").unwrap();
    assert_eq!(run(tip.id(), contains), named("tags/v2^0"));
}
