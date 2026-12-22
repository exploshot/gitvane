use git_fixtures::{commit_files, signature};
use git2::Repository;
use shared_types::preview::{
    PreviewConfigurationOutcome, PreviewConfigurationSource, PreviewExportOutcome,
    PreviewRejection, PreviewUnavailable,
};
use shared_types::repository_configuration::ResolutionContext;
use std::path::Path;
use tempfile::TempDir;
use workspace_runtime::preview_configuration::{
    parse_preview_yaml, preview_configuration, write_preview_configuration,
};
use workspace_runtime::preview_guest_layers::required_layers;

const GUEST_COMMANDS: &str = include_str!("../../../nix/guest-commands.json");
const IMAGE: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn fixture() -> (TempDir, Repository) {
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    (directory, repository)
}

fn commit(repository: &Repository, files: &[(&str, &str)]) -> String {
    commit_files(repository, files, &signature("Preview Fixture", "preview@example.test"))
}

fn source(path: &Path, revision: &str) -> PreviewConfigurationOutcome {
    preview_configuration(
        path.to_str().unwrap(),
        revision,
        &ResolutionContext::default(),
        &|_| Some(IMAGE.to_owned()),
        false,
    )
}

fn yaml(project_root: &str) -> String {
    format!(
        "schema_version: 1\nlayers:\n  - scope:\n      kind: repository\n    proposal:\n      schema_version: 1\n      project_root: {project_root}\n      toolchain: node\n      install:\n        executable: npm\n        args: [ci]\n      start:\n        executable: npm\n        args: [run, dev]\n      readiness:\n        port: 5173\n        route: /\n      capabilities:\n        browser: true\n        screenshots: true\n        interaction: true\n      requirements: []\n"
    )
}

#[test]
fn shared_export_reports_a_missing_repository_as_unavailable() {
    let (directory, repository) = fixture();
    let revision = commit(&repository, &[("package.json", "{\"scripts\":{\"dev\":\"vite\"}}")]);
    let PreviewConfigurationOutcome::Draft(draft) = source(directory.path(), &revision) else {
        panic!("expected a detected draft");
    };
    let missing = directory.path().join("missing");
    let outcome = write_preview_configuration(missing.to_str().expect("path"), &draft.proposal);
    assert_eq!(outcome, PreviewExportOutcome::Unavailable(PreviewUnavailable::Repository));
}

#[test]
fn detects_each_supported_project_family_at_the_exact_revision() {
    let cases = [
        ("package.json", "{\"scripts\":{\"dev\":\"vite\"}}", "node"),
        ("manage.py", "from django.core.management import execute_from_command_line", "python"),
        ("pyproject.toml", "[project]\nname = 'web'\ndependencies = ['uvicorn']\n", "python"),
    ];
    let shipped: Vec<serde_json::Value> = serde_json::from_str(GUEST_COMMANDS).unwrap();
    let mut detected = 0;
    let mut checked = 0;
    for (marker, contents, toolchain) in cases {
        let (directory, repository) = fixture();
        let revision = commit(&repository, &[(marker, contents)]);
        let PreviewConfigurationOutcome::Draft(draft) = source(directory.path(), &revision) else {
            panic!("expected a detected draft for {marker}");
        };
        assert_eq!(draft.source, PreviewConfigurationSource::Detected);
        assert_eq!(draft.proposal.toolchain, toolchain);
        assert_eq!(draft.proposal.image, IMAGE);
        let layers = required_layers(&draft.proposal).unwrap();
        for command in [&draft.proposal.install, &draft.proposal.start] {
            let path = format!("/bin/{}", command.executable);
            assert!(
                shipped.iter().any(|entry| entry["path"] == path.as_str()
                    && layers.iter().any(|layer| entry["layer"] == *layer)),
                "{marker} proposes {path} outside {layers:?}"
            );
            checked += 1;
        }
        detected += 1;
    }
    assert_eq!(checked, detected * 2);
}

#[test]
fn checked_in_yaml_from_head_replaces_base_revision() {
    let (directory, repository) = fixture();
    let base = commit(&repository, &[(".gitvane/preview.yaml", &yaml("."))]);
    let head =
        commit(&repository, &[(".gitvane/preview.yaml", &yaml("web")), ("web/index.html", "ok")]);
    let PreviewConfigurationOutcome::Draft(base_draft) = source(directory.path(), &base) else {
        panic!("base configuration unavailable");
    };
    let PreviewConfigurationOutcome::Draft(head_draft) = source(directory.path(), &head) else {
        panic!("head configuration unavailable");
    };
    assert_eq!(base_draft.proposal.project_root, ".");
    assert_eq!(head_draft.proposal.project_root, "web");
    assert_ne!(base_draft.proposal.digest().unwrap(), head_draft.proposal.digest().unwrap());
}

#[test]
fn yaml_limits_and_special_features_are_rejected() {
    let base = yaml(".");
    let cases = [
        base.replace("toolchain: node", "toolchain: &tool node"),
        base.replace("project_root: .", "project_root: &root .")
            .replace("toolchain: node", "toolchain: *root"),
        base.replace("schema_version: 1\n", "schema_version: 1\nschema_version: 1\n"),
        base.replace("toolchain: node", "toolchain: !custom node"),
    ];
    for text in cases {
        assert!(
            parse_preview_yaml(&text, &|_| Some(IMAGE.to_owned()), &ResolutionContext::default())
                .is_err()
        );
    }
    let over_limit = format!("{base}{}", "x".repeat(64 * 1024));
    assert!(over_limit.len() > shared_types::preview::MAX_PREVIEW_CONFIG_BYTES);
    assert_eq!(
        parse_preview_yaml(&over_limit, &|_| Some(IMAGE.to_owned()), &ResolutionContext::default()),
        Err(PreviewRejection::ConfigurationTooLarge)
    );
}

#[test]
fn alias_bomb_is_rejected_before_expansion() {
    let mut bomb = yaml(".").replace("requirements: []", "requirements: &a []");
    let base_layer = yaml(".").replace("schema_version: 1\nlayers:\n", "");
    for index in 0..4 {
        let layer = base_layer
            .replace(
                "kind: repository",
                &format!("kind: branch_pattern\n      pattern: feature/{index}"),
            )
            .replace("requirements: []", "requirements: *a");
        bomb.push_str(&layer);
    }
    let context =
        ResolutionContext { branch_name: Some("feature/1".to_owned()), worktree_identity: None };
    assert_eq!(
        parse_preview_yaml(&bomb, &|_| Some(IMAGE.to_owned()), &context),
        Err(PreviewRejection::InvalidConfiguration)
    );
}

#[test]
fn unknown_keys_schema_mismatches_and_outside_paths_are_rejected() {
    let base = yaml(".");
    assert_eq!(
        parse_preview_yaml(
            &format!("{base}unknown: true\n"),
            &|_| Some(IMAGE.to_owned()),
            &ResolutionContext::default()
        ),
        Err(PreviewRejection::InvalidConfiguration)
    );
    assert_eq!(
        parse_preview_yaml(
            &base.replace("schema_version: 1", "schema_version: 2"),
            &|_| Some(IMAGE.to_owned()),
            &ResolutionContext::default()
        ),
        Err(PreviewRejection::UnsupportedVersion)
    );
    assert_eq!(
        parse_preview_yaml(
            &yaml("../outside"),
            &|_| Some(IMAGE.to_owned()),
            &ResolutionContext::default()
        ),
        Err(PreviewRejection::InvalidPath)
    );
}
