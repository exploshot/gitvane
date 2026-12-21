use std::path::Path;

use git2::{Repository, Signature};
use shared_types::preview::{
    PreviewConfigurationOutcome, PreviewConfigurationSource, PreviewExportOutcome,
    PreviewRejection, PreviewUnavailable,
};
use shared_types::repository_configuration::ResolutionContext;
use tempfile::TempDir;
use workspace_runtime::preview_configuration::{
    export_preview_yaml, parse_preview_yaml, preview_configuration, write_preview_configuration,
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
    let root = repository.workdir().unwrap();
    for (path, contents) in files {
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, contents).unwrap();
    }
    let mut index = repository.index().unwrap();
    for (path, _) in files {
        index.add_path(Path::new(path)).unwrap();
    }
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now("Preview Fixture", "preview@example.test").unwrap();
    let parent = repository.head().ok().and_then(|head| head.peel_to_commit().ok());
    let parents = parent.iter().collect::<Vec<_>>();
    repository
        .commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &parents)
        .unwrap()
        .to_string()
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
    assert!(detected > 0);
    assert_eq!(checked, detected * 2);
}

type DetectionCase<'a> = (&'a [(&'a str, &'a str)], &'a str, u16);

#[test]
fn detects_package_managers_scripts_and_framework_ports() {
    let package = "{\"scripts\":{\"dev\":\"run\",\"preview\":\"run\",\"start\":\"run\"}}";
    let cases: [DetectionCase; 7] = [
        (&[("package.json", package), ("package-lock.json", "{}")], "npm", 3000),
        (&[("package.json", package), ("pnpm-lock.yaml", "lockfileVersion: 9")], "pnpm", 3000),
        (&[("package.json", package), ("yarn.lock", "")], "yarn", 3000),
        (&[("package.json", package), ("vite.config.ts", "")], "npm", 5173),
        (&[("package.json", package), ("next.config.mjs", "")], "npm", 3000),
        (&[("package.json", package), ("nuxt.config.ts", "")], "npm", 3000),
        (&[("package.json", package), ("svelte.config.js", "")], "npm", 5173),
    ];
    let mut detected = 0;
    for (files, manager, port) in cases {
        let (directory, repository) = fixture();
        let revision = commit(&repository, files);
        let PreviewConfigurationOutcome::Draft(draft) = source(directory.path(), &revision) else {
            panic!("package detector unavailable");
        };
        let expected_executable = if manager == "npm" { "npm" } else { "npx" };
        assert_eq!(draft.proposal.install.executable, expected_executable);
        if manager != "npm" {
            assert!(!draft.proposal.install.args.is_empty());
            assert!(draft.proposal.install.args.iter().any(|argument| argument == manager));
        }
        assert_eq!(draft.proposal.start.args.last().unwrap(), "dev");
        assert_eq!(draft.proposal.readiness.port, port);
        detected += 1;
    }
    assert!(detected > 0);
}

#[test]
fn package_script_fallbacks_use_preview_then_start() {
    let cases = [
        ("preview", "{\"scripts\":{\"preview\":\"vite preview\"}}"),
        ("start", "{\"scripts\":{\"start\":\"node server.js\"}}"),
    ];
    let mut detected = 0;
    for (script, manifest) in cases {
        let (directory, repository) = fixture();
        let revision = commit(&repository, &[("package.json", manifest)]);
        let PreviewConfigurationOutcome::Draft(draft) = source(directory.path(), &revision) else {
            panic!("script fallback unavailable");
        };
        assert_eq!(draft.proposal.start.args.last().unwrap(), script);
        detected += 1;
    }
    assert!(detected > 0);
}

#[test]
fn detects_python_manifests_and_refuses_unshipped_rust_tools() {
    let cases = [
        ("pyproject.toml", "[project]\nname = 'web'\ndependencies = ['Django>=5']\n", "django"),
        ("pyproject.toml", "[project]\nname = 'web'\ndependencies = ['flask']\n", "flask"),
    ];
    let mut detected = 0;
    for (marker, contents, executable) in cases {
        let (directory, repository) = fixture();
        let revision = commit(&repository, &[(marker, contents)]);
        let PreviewConfigurationOutcome::Draft(draft) = source(directory.path(), &revision) else {
            panic!("dependency detector unavailable");
        };
        assert!(!draft.proposal.start.args.is_empty());
        assert!(draft.proposal.start.args.iter().any(|argument| argument == executable));
        detected += 1;
    }
    assert!(detected > 0);
    let unshipped_tools: [&[(&str, &str)]; 4] = [
        &[("Trunk.toml", "[build]\n")],
        &[("Dioxus.toml", "[application]\n")],
        &[("Cargo.toml", "[dependencies]\nleptos = '0.8'\n")],
        &[("Cargo.toml", "[dependencies]\ndioxus = '0.6'\n")],
    ];
    let mut refused = 0;
    for files in unshipped_tools {
        let (directory, repository) = fixture();
        let revision = commit(&repository, files);
        assert_eq!(
            source(directory.path(), &revision),
            PreviewConfigurationOutcome::Rejected(PreviewRejection::NoProjectDetected)
        );
        refused += 1;
    }
    assert!(refused > 0);
}

#[test]
fn short_yaml_extension_is_accepted() {
    let (directory, repository) = fixture();
    let revision = commit(&repository, &[(".gitvane/preview.yml", &yaml("."))]);
    let PreviewConfigurationOutcome::Draft(draft) = source(directory.path(), &revision) else {
        panic!("short extension was unavailable");
    };
    assert_eq!(draft.source, PreviewConfigurationSource::File);
}

#[test]
fn explicit_image_pin_and_export_round_trip() {
    let text =
        yaml(".").replace("toolchain: node", &format!("image: {IMAGE}\n      toolchain: custom"));
    let draft = parse_preview_yaml(&text, &|_| None, &ResolutionContext::default()).unwrap();
    assert_eq!(draft.proposal.image, IMAGE);
    let exported = export_preview_yaml(&draft.proposal).unwrap();
    let restored = parse_preview_yaml(&exported, &|_| None, &ResolutionContext::default()).unwrap();
    assert_eq!(restored.proposal, draft.proposal);
}

#[test]
fn file_requirements_use_strict_snake_case_fields() {
    let text = yaml(".").replace(
        "requirements: []",
        "requirements:\n        - name: database\n          seed_data: false",
    );
    let draft =
        parse_preview_yaml(&text, &|_| Some(IMAGE.to_owned()), &ResolutionContext::default())
            .unwrap();
    assert_eq!(draft.proposal.requirements.len(), 1);
    assert!(!draft.proposal.requirements[0].seed_data);
    let exported = export_preview_yaml(&draft.proposal).unwrap();
    assert!(exported.contains("seed_data: false"));
}

#[test]
fn managed_image_resolution_is_scoped_to_the_detected_toolchain() {
    let (directory, repository) = fixture();
    let revision = commit(&repository, &[("manage.py", "from django.core import management")]);
    let unavailable = preview_configuration(
        directory.path().to_str().unwrap(),
        &revision,
        &ResolutionContext::default(),
        &|toolchain| (toolchain == "node").then(|| IMAGE.to_owned()),
        false,
    );
    assert_eq!(unavailable, PreviewConfigurationOutcome::Unavailable(PreviewUnavailable::Guest));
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
fn malformed_yaml_and_missing_project_root_are_typed() {
    let (directory, repository) = fixture();
    let malformed = commit(&repository, &[(".gitvane/preview.yaml", "schema_version: nope\n")]);
    assert_eq!(
        source(directory.path(), &malformed),
        PreviewConfigurationOutcome::Rejected(PreviewRejection::InvalidConfiguration)
    );
    let missing = commit(&repository, &[(".gitvane/preview.yaml", &yaml("missing"))]);
    assert_eq!(
        source(directory.path(), &missing),
        PreviewConfigurationOutcome::Unavailable(PreviewUnavailable::ProjectRoot)
    );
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
    let mut rejected = 0;
    for text in cases {
        assert!(
            parse_preview_yaml(&text, &|_| Some(IMAGE.to_owned()), &ResolutionContext::default())
                .is_err()
        );
        rejected += 1;
    }
    assert!(rejected > 0);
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
    let mut aliases = 0;
    for index in 0..4 {
        let layer = base_layer
            .replace(
                "kind: repository",
                &format!("kind: branch_pattern\n      pattern: feature/{index}"),
            )
            .replace("requirements: []", "requirements: *a");
        bomb.push_str(&layer);
        aliases += 1;
    }
    assert!(aliases > 0);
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

#[test]
fn file_scopes_select_branch_and_worktree_layers() {
    let base = yaml(".");
    let branch = base.replace("kind: repository", "kind: branch_pattern\n      pattern: feature/*");
    let worktree =
        base.replace("kind: repository", "kind: worktree\n      worktree_identity: worktree-1");
    let context = ResolutionContext {
        branch_name: Some("feature/review".to_owned()),
        worktree_identity: Some("worktree-1".to_owned()),
    };
    let branch_draft = parse_preview_yaml(&branch, &|_| Some(IMAGE.to_owned()), &context).unwrap();
    let worktree_draft =
        parse_preview_yaml(&worktree, &|_| Some(IMAGE.to_owned()), &context).unwrap();
    assert_eq!(branch_draft.layers.len(), 1);
    assert_eq!(worktree_draft.layers.len(), 1);
    assert_eq!(branch_draft.proposal.project_root, ".");
    assert_eq!(worktree_draft.proposal.project_root, ".");
}

#[test]
fn yaml_preserves_norway_and_requires_quoted_version_strings() {
    let norway = yaml(".").replace("toolchain: node", "toolchain: NO");
    let version = yaml(".").replace("toolchain: node", "toolchain: 3.10");
    let quoted_version = yaml(".").replace("toolchain: node", "toolchain: '3.10'");
    assert_eq!(
        parse_preview_yaml(&norway, &|_| Some(IMAGE.to_owned()), &ResolutionContext::default())
            .unwrap()
            .proposal
            .toolchain,
        "NO"
    );
    assert_eq!(
        parse_preview_yaml(&version, &|_| Some(IMAGE.to_owned()), &ResolutionContext::default()),
        Err(PreviewRejection::InvalidConfiguration)
    );
    assert_eq!(
        parse_preview_yaml(
            &quoted_version,
            &|_| Some(IMAGE.to_owned()),
            &ResolutionContext::default()
        )
        .unwrap()
        .proposal
        .toolchain,
        "3.10"
    );
}

#[test]
fn no_project_marker_is_a_typed_rejection() {
    let (directory, repository) = fixture();
    let revision = commit(&repository, &[("README.md", "readme")]);
    assert_eq!(
        source(directory.path(), &revision),
        PreviewConfigurationOutcome::Rejected(PreviewRejection::NoProjectDetected)
    );
}
