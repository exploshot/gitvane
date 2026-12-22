use shared_errors::Error;
use shared_types::provider::ProviderKind;
use shared_types::repository_insights::OwnershipGaps;
use workspace_runtime::file_hotspots::{FileHotspot, FileHotspots};
use workspace_runtime::ownership_gaps::{Codeowners, CodeownersSyntax, from_hotspots};

const SINCE: i64 = 1_700_000_000;
const GITHUB_CODEOWNERS_PATH: &str = ".github/CODEOWNERS";
const GITHUB_CODEOWNERS_CONTENT: &str = "* @team\n!secret.rs\nunowned.rs\n";

fn hotspot(path: &str) -> FileHotspot {
    FileHotspot {
        path: path.to_owned(),
        insertions: 12,
        deletions: 0,
        commit_count: 2,
        last_touch: SINCE,
        hotspot: true,
    }
}

fn github_codeowners_repository() -> tempfile::TempDir {
    let directory = tempfile::tempdir().expect("temporary repository");
    git2::Repository::init(directory.path()).expect("repository initialized");
    std::fs::create_dir(directory.path().join(".github")).expect("GitHub directory");
    std::fs::write(directory.path().join(GITHUB_CODEOWNERS_PATH), GITHUB_CODEOWNERS_CONTENT)
        .expect("CODEOWNERS written");
    directory
}

const MALFORMED_OWNER_FLOOR: usize = 20;
const VALID_OWNER_FLOOR: usize = 8;

#[test]
fn github_last_matching_rule_can_remove_coverage() {
    let rules = Codeowners::parse(
        "* @default\n/src/ @team\n/src/generated/\n/src/generated/safe.rs @team\n",
        CodeownersSyntax::GitHub,
    )
    .expect("GitHub rules parse");
    assert!(rules.covers("src/lib.rs"));
    assert!(!rules.covers("src/generated/output.rs"));
    assert!(rules.covers("src/generated/safe.rs"));
    assert!(rules.covers("docs/readme.md"));
}

#[test]
fn gitlab_root_codeowners_applies_section_owners() {
    let directory = tempfile::tempdir().expect("temporary repository");
    git2::Repository::init(directory.path()).expect("repository initialized");
    std::fs::write(directory.path().join("CODEOWNERS"), "[Source] @team\n/src/\n")
        .expect("CODEOWNERS written");
    let database = store::open_in_memory().expect("cache opened");
    let result = from_hotspots(
        &database,
        directory.path().to_str().expect("UTF-8 repository path"),
        Some(ProviderKind::GitLab),
        FileHotspots::Available {
            since: SINCE,
            files: vec![hotspot("src/covered.rs"), hotspot("open.rs")],
        },
    )
    .expect("gaps computed");
    let OwnershipGaps::Available { codeowners_path, files, .. } = result else {
        panic!("gaps unavailable");
    };
    assert_eq!(codeowners_path.as_deref(), Some("CODEOWNERS"));
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "open.rs");
}

#[test]
fn gitlab_sections_defaults_exclusions_and_last_rule_are_applied() {
    let rules = Codeowners::parse(
        "[Docs] @docs\nREADME.md\n*.md @writers\nREADME.md\n![a]/invalid\n!internal/README.md\n[Security]\n/internal/README.md @security\n",
        CodeownersSyntax::GitLab,
    ).expect("GitLab rules parse");
    assert!(rules.covers("README.md"));
    assert!(rules.covers("nested/README.md"));
    assert!(rules.covers("internal/README.md"));
    assert!(rules.covers("guide.md"));
    assert!(!rules.covers("source.rs"));
}

#[test]
fn malformed_owner_handles_do_not_cover() {
    let malformed = [
        "@/",
        "@org/",
        "@/team",
        "@-user",
        "@user-",
        "@user.",
        "@user_",
        "@user_x",
        "@user_ab",
        "@user_abcdefghi",
        "@abcdefghijklmnopqrstuvwxyz0123456789ab_octo",
        "@user_name_x",
        "@user_sh-ort",
        "@_shortcode",
        "@user--name",
        "@org/-team",
        "@first.last",
        "@a/b/c",
        "@user!",
        "a@",
        "a@b",
        "a@.b",
    ];
    let mut rejected = 0;
    for owner in malformed {
        let rules = Codeowners::parse(&format!("/config/ {owner}\n"), CodeownersSyntax::GitHub)
            .expect("GitHub rules parse");
        assert!(!rules.covers("config/settings.yml"), "{owner} covered");
        rejected += 1;
    }
    assert!(rejected >= MALFORMED_OWNER_FLOOR, "{rejected} malformed owners checked");
    let valid = [
        "@user",
        "@user-1",
        "@mona-cat_octo",
        "@user_abc",
        "@user_abcdefgh",
        "@org/team-name",
        "@org/team_name",
        "first.last@example.com",
    ];
    let mut accepted = 0;
    for owner in valid {
        let rules = Codeowners::parse(&format!("/config/ {owner}\n"), CodeownersSyntax::GitHub)
            .expect("GitHub rules parse");
        assert!(rules.covers("config/settings.yml"), "{owner} not covered");
        accepted += 1;
    }
    assert!(accepted >= VALID_OWNER_FLOOR, "{accepted} valid owners checked");
    let nested = Codeowners::parse("/config/ @group/sub/first.last\n", CodeownersSyntax::GitLab)
        .expect("GitLab rules parse");
    assert!(nested.covers("config/settings.yml"));
}

#[test]
fn uncovered_hotspots_group_into_directories_and_cache_tracks_codeowners_edits() {
    let directory = tempfile::tempdir().expect("temporary repository");
    git2::Repository::init(directory.path()).expect("repository initialized");
    let repository = directory.path().to_str().expect("UTF-8 repository path");
    let database = store::open_in_memory().expect("cache opened");
    let hotspots = FileHotspots::Available {
        since: SINCE,
        files: vec![hotspot("src/core/one.rs"), hotspot("src/ui/two.rs")],
    };
    std::fs::write(directory.path().join("CODEOWNERS"), "/src/core/ @core\n")
        .expect("CODEOWNERS written");
    let first = from_hotspots(&database, repository, Some(ProviderKind::GitHub), hotspots.clone())
        .expect("gaps computed");
    let OwnershipGaps::Available { files, directories, .. } = first else {
        panic!("gaps unavailable");
    };
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "src/ui/two.rs");
    assert_eq!(directories.len(), 2);
    assert_eq!(directories[0].path, "src/");
    assert_eq!(directories[1].path, "src/ui/");
    std::fs::write(directory.path().join("CODEOWNERS"), "/src/ @team\n")
        .expect("CODEOWNERS changed");
    let second = from_hotspots(&database, repository, Some(ProviderKind::GitHub), hotspots)
        .expect("gaps recomputed");
    let OwnershipGaps::Available { files, directories, .. } = second else {
        panic!("gaps unavailable");
    };
    assert_eq!(files.len(), 0);
    assert_eq!(directories.len(), 0);
}

#[test]
fn missing_repository_is_typed_repository_unavailable_even_with_cached_hotspots() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let database = store::open_in_memory().expect("cache opened");
    let result = from_hotspots(
        &database,
        directory.path().join("missing").to_str().expect("UTF-8 path"),
        Some(ProviderKind::GitHub),
        FileHotspots::Available { since: SINCE, files: vec![hotspot("src/lib.rs")] },
    )
    .expect("typed result");
    assert!(matches!(result, OwnershipGaps::RepositoryUnavailable { .. }));
    let directory = github_codeowners_repository();
    let database = store::open_in_memory().expect("cache opened");
    std::fs::remove_dir_all(directory.path().join(".git")).expect("remove Git metadata");
    let result = from_hotspots(
        &database,
        directory.path().to_str().expect("UTF-8 repository path"),
        Some(ProviderKind::GitHub),
        FileHotspots::Available { since: SINCE, files: vec![hotspot("src/lib.rs")] },
    )
    .expect("typed result");
    assert!(matches!(result, OwnershipGaps::RepositoryUnavailable { .. }));
    std::fs::write(directory.path().join(".git"), "invalid Git metadata")
        .expect("replace Git metadata");
    let result = from_hotspots(
        &database,
        directory.path().to_str().expect("UTF-8 repository path"),
        Some(ProviderKind::GitHub),
        FileHotspots::Available { since: SINCE, files: vec![hotspot("src/lib.rs")] },
    )
    .expect("typed result");
    assert!(matches!(result, OwnershipGaps::RepositoryUnavailable { .. }));
    let result = from_hotspots(
        &database,
        "\0",
        Some(ProviderKind::GitHub),
        FileHotspots::Available { since: SINCE, files: vec![hotspot("src/lib.rs")] },
    );
    assert!(matches!(result, Err(Error::Validation { .. })));
}

#[test]
fn traversal_shaped_hotspot_path_is_typed_unavailable() {
    let directory = tempfile::tempdir().expect("temporary repository");
    git2::Repository::init(directory.path()).expect("repository initialized");
    let database = store::open_in_memory().expect("cache opened");
    let result = from_hotspots(
        &database,
        directory.path().to_str().expect("UTF-8 repository path"),
        Some(ProviderKind::GitHub),
        FileHotspots::Available { since: SINCE, files: vec![hotspot("../outside.rs")] },
    )
    .expect("typed result");
    assert!(matches!(result, OwnershipGaps::Unavailable { .. }));
}
