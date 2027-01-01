use crate::common;

use common::commit_all;
use engine_git::{MAX_BLOB_TEXT_BYTES, RevisionBlobSource, export_preview_configuration_file};
use shared_errors::Error;
use shared_types::preview::{
    PREVIEW_SCHEMA_VERSION, PreviewCapabilities, PreviewCommand, PreviewExportOutcome,
    PreviewProposal, PreviewReadiness, PreviewRejection, PreviewUnavailable,
};

const PREVIEW_IMAGE: &str =
    "sha256:0000000000000000000000000000000000000000000000000000000000000000";

fn export_proposal(project_root: &str) -> PreviewProposal {
    PreviewProposal {
        schema_version: PREVIEW_SCHEMA_VERSION,
        project_root: project_root.to_owned(),
        image: PREVIEW_IMAGE.to_owned(),
        toolchain: "node".to_owned(),
        install: PreviewCommand { executable: "npm".to_owned(), args: vec!["ci".to_owned()] },
        start: PreviewCommand {
            executable: "npm".to_owned(),
            args: vec!["run".to_owned(), "dev".to_owned()],
        },
        readiness: PreviewReadiness { port: 5173, route: "/".to_owned() },
        capabilities: PreviewCapabilities { browser: true, screenshots: true, interaction: true },
        requirements: Vec::new(),
        egress_hosts: Vec::new(),
        backend: None,
        recipe: None,
    }
}

#[test]
fn preview_export_creates_only_a_new_checked_in_path() {
    let (directory, _) = commit_fixture(&[(TEXT_PATH, TEXT_BODY.as_bytes())]);
    let repository_path = directory.path().to_str().expect("path");
    let proposal = export_proposal(".");
    assert_eq!(
        export_preview_configuration_file(repository_path, &proposal, "schema_version: 1\n")
            .expect("export"),
        PreviewExportOutcome::Exported
    );
    assert_eq!(
        std::fs::read_to_string(directory.path().join(".gitvane/preview.yaml"))
            .expect("exported file"),
        "schema_version: 1\n"
    );
    assert_eq!(
        export_preview_configuration_file(repository_path, &proposal, "changed\n")
            .expect("second export"),
        PreviewExportOutcome::Rejected(PreviewRejection::ExportExists)
    );
    assert_eq!(
        std::fs::read_to_string(directory.path().join(".gitvane/preview.yaml"))
            .expect("unchanged file"),
        "schema_version: 1\n"
    );
}

#[test]
fn preview_export_rejects_an_existing_yml_configuration() {
    let (directory, _) = commit_fixture(&[(TEXT_PATH, TEXT_BODY.as_bytes())]);
    let configuration_directory = directory.path().join(".gitvane");
    std::fs::create_dir(&configuration_directory).expect("configuration directory");
    let existing = configuration_directory.join("preview.yml");
    std::fs::write(&existing, "existing\n").expect("existing configuration");
    let result = export_preview_configuration_file(
        directory.path().to_str().expect("path"),
        &export_proposal("."),
        "replacement\n",
    )
    .expect("export result");
    assert_eq!(result, PreviewExportOutcome::Rejected(PreviewRejection::ExportExists));
    assert_eq!(std::fs::read_to_string(existing).expect("existing content"), "existing\n");
    assert!(!configuration_directory.join("preview.yaml").exists());
}

#[test]
fn preview_export_rejects_a_symlinked_configuration_directory() {
    let (directory, _) = commit_fixture(&[(TEXT_PATH, TEXT_BODY.as_bytes())]);
    let outside = tempfile::tempdir().expect("outside");
    std::os::unix::fs::symlink(outside.path(), directory.path().join(".gitvane")).expect("symlink");
    let result = export_preview_configuration_file(
        directory.path().to_str().expect("path"),
        &export_proposal("."),
        "schema_version: 1\n",
    )
    .expect("export result");
    assert_eq!(result, PreviewExportOutcome::Rejected(PreviewRejection::InvalidPath));
    assert!(!outside.path().join("preview.yaml").exists());
}

#[test]
fn preview_export_refuses_a_project_root_symlink_outside_the_worktree() {
    let (directory, _) = commit_fixture(&[(TEXT_PATH, TEXT_BODY.as_bytes())]);
    let outside = tempfile::tempdir().expect("outside");
    std::os::unix::fs::symlink(outside.path(), directory.path().join("app"))
        .expect("project root symlink");
    let result = export_preview_configuration_file(
        directory.path().to_str().expect("path"),
        &export_proposal("app"),
        "schema_version: 1\n",
    )
    .expect("export result");
    assert_eq!(result, PreviewExportOutcome::Unavailable(PreviewUnavailable::ProjectRoot));
    assert!(!directory.path().join(".gitvane/preview.yaml").exists());
    assert!(!outside.path().join(".gitvane/preview.yaml").exists());
}

#[test]
fn preview_export_rejects_a_referenced_path_symlink_without_writing_configuration() {
    let (directory, _) = commit_fixture(&[(TEXT_PATH, TEXT_BODY.as_bytes())]);
    let outside = tempfile::tempdir().expect("outside");
    let outside_file = outside.path().join("run.sh");
    std::fs::write(&outside_file, "outside\n").expect("outside file");
    std::os::unix::fs::symlink(&outside_file, directory.path().join("run.sh"))
        .expect("referenced symlink");
    let mut proposal = export_proposal(".");
    proposal.start.args = vec!["./run.sh".to_owned()];
    let result = export_preview_configuration_file(
        directory.path().to_str().expect("path"),
        &proposal,
        "schema_version: 1\n",
    )
    .expect("export result");
    assert_eq!(result, PreviewExportOutcome::Unavailable(PreviewUnavailable::Configuration));
    assert!(!directory.path().join(".gitvane/preview.yaml").exists());
    assert_eq!(std::fs::read_to_string(outside_file).expect("outside content"), "outside\n");
}

const TEXT_PATH: &str = "notes/alpha.txt";
const OVERSIZED_PATH: &str = "assets/huge.txt";
const TEXT_BODY: &str = "hello\nworld\n";
const TRAVERSING_PATH: &str = "../outside/alpha.txt";
const ABSOLUTE_PATH: &str = "/etc/passwd";
const REJECTED_PATHS: &[&str] = &[
    TRAVERSING_PATH,
    ABSOLUTE_PATH,
    "",
    ".",
    "..",
    "./notes/alpha.txt",
    "notes/../../etc/passwd",
    "notes/./alpha.txt",
    "notes//alpha.txt",
    "notes/alpha.txt/",
    "/",
    "..\\outside\\alpha.txt",
    "notes\\..\\..\\etc\\passwd",
    "%2e%2e/outside/alpha.txt",
    "%2E%2E/outside/alpha.txt",
    "notes/%2e%2E/alpha.txt",
    "notes/%2f%2e%2e%2falpha.txt",
    "notes/%2e/alpha.txt",
    "notes/%5c%2e%2e/alpha.txt",
];

fn commit_fixture(files: &[(&str, &[u8])]) -> (tempfile::TempDir, String) {
    let (directory, repo) = test_support::repository();
    test_support::write_files(directory.path(), files);
    test_support::stage_all(&repo);
    let oid = commit_all(&repo, "fixture", None);
    (directory, oid.to_string())
}

#[test]
fn reading_a_path_present_at_a_commit_returns_its_text() {
    let (directory, oid) = commit_fixture(&[(TEXT_PATH, TEXT_BODY.as_bytes())]);
    let path = directory.path().to_str().expect("UTF-8 path");

    let source = RevisionBlobSource::open(path).expect("open source");
    let revision = source.revision(&oid).expect("resolve revision");
    let text = revision.read_blob_text(TEXT_PATH).expect("blob read");
    assert_eq!(text, Some(TEXT_BODY.to_string()));
}

#[test]
fn reading_an_oversized_blob_is_refused() {
    let body = vec![b'a'; MAX_BLOB_TEXT_BYTES + 1];
    assert!(body.len() > MAX_BLOB_TEXT_BYTES);
    let (directory, oid) = commit_fixture(&[(OVERSIZED_PATH, body.as_slice())]);
    let path = directory.path().to_str().expect("UTF-8 path");

    let source = RevisionBlobSource::open(path).expect("open source");
    let revision = source.revision(&oid).expect("resolve revision");
    let result = revision.read_blob_text(OVERSIZED_PATH);
    assert!(matches!(result, Err(Error::Validation { .. })));
}

#[test]
fn a_traversing_or_absolute_path_does_not_resolve_as_a_tree_entry() {
    let (directory, oid) = commit_fixture(&[(TEXT_PATH, TEXT_BODY.as_bytes())]);
    let path = directory.path().to_str().expect("UTF-8 path");

    let source = RevisionBlobSource::open(path).expect("open source");
    let revision = source.revision(&oid).expect("resolve revision");

    for rejected in REJECTED_PATHS {
        let result = revision.read_blob_text(rejected);
        assert!(
            matches!(result, Err(Error::Validation { .. })),
            "path must be refused before any tree lookup: {rejected:?}"
        );
    }

    let accepted = revision.read_blob_text(TEXT_PATH).expect("safe path read");
    assert_eq!(accepted, Some(TEXT_BODY.to_string()));
}

#[test]
fn bounded_text_reads_report_typed_sizes_before_returning_content() {
    let (directory, oid) = commit_fixture(&[(TEXT_PATH, TEXT_BODY.as_bytes())]);
    let source =
        RevisionBlobSource::open(directory.path().to_str().expect("fixture path")).expect("source");
    let revision = source.revision(&oid).expect("revision");
    assert_eq!(
        revision.read_blob_text_bounded(TEXT_PATH, TEXT_BODY.len()).expect("boundary"),
        Some(TEXT_BODY.to_owned())
    );
    assert!(
        matches!(revision.read_blob_text_bounded(TEXT_PATH, TEXT_BODY.len() - 1), Err(Error::CodeIndexSkipped { reason: shared_errors::CodeIndexSkip::Oversize { bytes, limit } }) if bytes == TEXT_BODY.len() && limit == bytes - 1)
    );
    assert_eq!(revision.read_blob_text_bounded("missing.txt", 0).expect("missing"), None);
}
