use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::*;
use crate::error::IpcErrorCode;
use crate::ipc::dispatch::{
    grant_repository_to_scope, repository_identity_from_directory, GrantSource,
};

const UNIT_SEPARATOR_SYMBOL: char = '\u{241F}';
const HEX_DIGEST_LEN: usize = 64;
const MIN_POPULATION: usize = 1;

// Independently mirrors the gitvane.anchor.context.v1 framing documented on
// review_anchor.rs (CONTEXT_HASH_DOMAIN, digest_groups): NGG-342.
const CONTEXT_HASH_DOMAIN: &str = "gitvane.anchor.context.v1";
const TERMINATOR: u8 = b'\n';

fn reference_context_hash(groups: &[&[&str]]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(CONTEXT_HASH_DOMAIN.as_bytes());
    hasher.update([TERMINATOR]);
    for group in groups {
        hasher.update(group.len().to_string().as_bytes());
        hasher.update([TERMINATOR]);
        for line in group.iter() {
            hasher.update(line.as_bytes());
            hasher.update([TERMINATOR]);
        }
    }
    let digest = hasher.finalize();
    let mut rendered = String::with_capacity(digest.len() * 2);
    for byte in digest {
        rendered.push_str(&format!("{byte:02x}"));
    }
    rendered
}

fn init_repo(directory: &Path) -> git2::Repository {
    git2::Repository::init(directory).unwrap()
}

fn commit_file(repo: &git2::Repository, directory: &Path, name: &str, lines: &[&str]) -> String {
    std::fs::write(directory.join(name), format!("{}\n", lines.join("\n"))).unwrap();
    let mut index = repo.index().unwrap();
    index.add_all(["*"], git2::IndexAddOption::DEFAULT, None).unwrap();
    index.write().unwrap();
    let tree_oid = index.write_tree().unwrap();
    let tree = repo.find_tree(tree_oid).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let head = repo.head().ok().and_then(|reference| reference.target());
    let parents: Vec<git2::Commit<'_>> =
        head.map(|oid| repo.find_commit(oid).unwrap()).into_iter().collect();
    let parent_refs: Vec<&git2::Commit<'_>> = parents.iter().collect();
    repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &parent_refs)
        .unwrap()
        .to_string()
}

// see NGG-342: unit-test processes start with an empty grant registry, so
// every repo_path is refused (RepositoryNotInSession) until seeded here,
// following the pattern in tests/unit/indexed_read_dispatch.rs.
fn admitted_repository(directory: &tempfile::TempDir) -> PathBuf {
    let canonical = directory.path().canonicalize().unwrap();
    init_repo(&canonical);
    let identity = repository_identity_from_directory(&canonical).unwrap();
    grant_repository_to_scope(identity, &canonical, GrantSource::UserDialog).unwrap();
    canonical
}

fn line(value: u32) -> NonZeroU32 {
    NonZeroU32::new(value).unwrap()
}

fn request(
    repo_path: &str,
    file_path: &str,
    head_oid: &str,
    line_start: u32,
    line_end: u32,
) -> AnchorContextHashRequest {
    AnchorContextHashRequest {
        repo_path: repo_path.to_string(),
        file_path: file_path.to_string(),
        side: shared_types::DiffSide::New,
        line_start: line(line_start),
        line_end: line(line_end),
        base_oid: head_oid.to_string(),
        head_oid: head_oid.to_string(),
    }
}

#[tokio::test]
async fn command_digest_matches_the_engine_computation_and_an_independent_reference() {
    let directory = tempfile::tempdir().unwrap();
    let canonical = admitted_repository(&directory);
    let repo = init_repo(&canonical);
    let lines = [
        "fn alpha() {",
        "    let one = 1;",
        "    let two = 2;",
        "    let three = 3;",
        "    let four = 4;",
        "    let five = 5;",
        "    let six = 6;",
        "}",
    ];
    let head = commit_file(&repo, &canonical, "target.rs", &lines);
    let repo_path = canonical.to_str().unwrap().to_string();

    let expected_engine = git_engine::build_anchor(
        &git_engine::AnchorRequest {
            file_path: "target.rs",
            side: shared_types::DiffSide::New,
            line_start: 4,
            line_end: 4,
            base_oid: &head,
            head_oid: &head,
        },
        &git_engine::RevisionText::from_text(&format!("{}\n", lines.join("\n"))).unwrap(),
    )
    .unwrap()
    .context_hash;

    let leading: &[&str] = &lines[0..3];
    let trailing: &[&str] = &lines[4..7];
    let expected_reference = reference_context_hash(&[leading, trailing]);
    assert_eq!(expected_engine, expected_reference);
    assert_eq!(expected_engine.len(), HEX_DIGEST_LEN);

    let response =
        compute_anchor_context_hash(request(&repo_path, "target.rs", &head, 4, 4)).await.unwrap();
    assert_eq!(response, expected_engine);
}

#[tokio::test]
async fn a_tab_indented_line_produces_a_digest_that_passes_store_validation() {
    let directory = tempfile::tempdir().unwrap();
    let canonical = admitted_repository(&directory);
    let repo = init_repo(&canonical);
    let lines = [
        "fn alpha() {",
        "\tlet one = 1;",
        "\tlet two = 2;\t// trailing tab",
        "\tlet three = 3;",
        "\tlet four = 4;",
        "}",
    ];
    let head = commit_file(&repo, &canonical, "indented.rs", &lines);
    let repo_path = canonical.to_str().unwrap().to_string();

    let digest =
        compute_anchor_context_hash(request(&repo_path, "indented.rs", &head, 4, 4)).await.unwrap();

    assert_eq!(digest.len(), HEX_DIGEST_LEN);
    store::validate_text_field(&digest, store::MAX_TEXT_FIELD_BYTES).unwrap();
}

#[tokio::test]
async fn a_unit_separator_line_does_not_collide_with_its_split_halves() {
    let joined_directory = tempfile::tempdir().unwrap();
    let joined_canonical = admitted_repository(&joined_directory);
    let joined_repo = init_repo(&joined_canonical);
    let joined_lines = [
        "fn alpha() {",
        &format!("a{UNIT_SEPARATOR_SYMBOL}b"),
        "    let target = 3;",
        "    let four = 4;",
        "}",
    ];
    let joined_head = commit_file(&joined_repo, &joined_canonical, "joined.rs", &joined_lines);
    let joined_repo_path = joined_canonical.to_str().unwrap().to_string();

    let split_directory = tempfile::tempdir().unwrap();
    let split_canonical = admitted_repository(&split_directory);
    let split_repo = init_repo(&split_canonical);
    let split_lines = ["fn alpha() {", "a", "b", "    let target = 3;", "    let four = 4;", "}"];
    let split_head = commit_file(&split_repo, &split_canonical, "split.rs", &split_lines);
    let split_repo_path = split_canonical.to_str().unwrap().to_string();

    let joined_digest =
        compute_anchor_context_hash(request(&joined_repo_path, "joined.rs", &joined_head, 3, 3))
            .await
            .unwrap();
    let split_digest =
        compute_anchor_context_hash(request(&split_repo_path, "split.rs", &split_head, 4, 4))
            .await
            .unwrap();

    assert_eq!(joined_digest.len(), HEX_DIGEST_LEN);
    assert_eq!(split_digest.len(), HEX_DIGEST_LEN);
    assert_ne!(joined_digest, split_digest);
}

#[test]
fn a_zero_line_number_cannot_be_deserialized_into_the_request() {
    let payload = serde_json::json!({
        "repoPath": "/tmp/repo",
        "filePath": "src/main.rs",
        "side": "new",
        "lineStart": 0,
        "lineEnd": 1,
        "baseOid": "a".repeat(40),
        "headOid": "a".repeat(40),
    });
    let population: Vec<&str> = payload.as_object().unwrap().keys().map(|k| k.as_str()).collect();
    assert!(population.len() >= MIN_POPULATION);

    let parsed: Result<AnchorContextHashRequest, _> = serde_json::from_value(payload);
    assert!(parsed.is_err());
}

#[tokio::test]
async fn an_out_of_range_line_number_is_a_typed_error_not_a_clamp() {
    let directory = tempfile::tempdir().unwrap();
    let canonical = admitted_repository(&directory);
    let repo = init_repo(&canonical);
    let lines = ["only line one", "only line two"];
    let head = commit_file(&repo, &canonical, "short.rs", &lines);
    let repo_path = canonical.to_str().unwrap().to_string();

    let error = compute_anchor_context_hash(request(&repo_path, "short.rs", &head, 50, 50))
        .await
        .unwrap_err();

    assert_eq!(error.code, IpcErrorCode::ReviewAnchorRejected);
}

#[tokio::test]
async fn an_unadmitted_repository_is_refused_before_reading_its_anchor() {
    let directory = tempfile::tempdir().unwrap();
    let canonical = directory.path().canonicalize().unwrap();
    let repo = init_repo(&canonical);
    let head = commit_file(&repo, &canonical, "target.rs", &["first", "second", "third"]);
    let repo_path = canonical.to_str().unwrap();

    let error = compute_anchor_context_hash(request(repo_path, "target.rs", &head, 2, 2))
        .await
        .unwrap_err();

    assert_eq!(error.code, IpcErrorCode::RepositoryNotInSession);
}
