use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::provider::ProviderKind;
use shared_types::repository_insights::OwnershipGaps;
use workspace_runtime::file_hotspots::{FileHotspot, FileHotspots};
use workspace_runtime::ownership_gaps::{Codeowners, CodeownersSyntax, from_hotspots};

const SINCE: i64 = 1_700_000_000;
const GITHUB_CODEOWNERS_PATH: &str = ".github/CODEOWNERS";
const GITHUB_CODEOWNERS_CONTENT: &str = "* @team\n!secret.rs\nunowned.rs\n";
const OLD_CACHE_KEY_VERSION: u8 = 2;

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
fn github_wildcard_with_slash_stays_at_repository_root() {
    let rules = Codeowners::parse(
        "docs/* @docs\n*.rs @rust\n!/secret @invalid\n",
        CodeownersSyntax::GitHub,
    )
    .expect("GitHub rules parse");
    assert!(rules.covers("docs/intro.md"));
    assert!(!rules.covers("other/docs/intro.md"));
    assert!(!rules.covers("docs/nested/intro.md"));
    assert!(rules.covers("nested/lib.rs"));
}

#[test]
fn github_inline_comment_does_not_supply_an_owner() {
    let rules = Codeowners::parse(
        "/generated/ @team\n/generated/private/ # @only-a-comment\n",
        CodeownersSyntax::GitHub,
    )
    .expect("GitHub rules parse");
    assert!(rules.covers("generated/public/output.rs"));
    assert!(!rules.covers("generated/private/output.rs"));
}

#[test]
fn github_rejects_escaped_comment_patterns() {
    let rules = Codeowners::parse("\\#secret @invalid\n", CodeownersSyntax::GitHub)
        .expect("GitHub rules parse");
    assert!(!rules.covers("#secret"));
}

#[test]
fn github_codeowners_read_ignores_unsupported_exclusion_lines() {
    let directory = github_codeowners_repository();
    let database = store::open_in_memory().expect("cache opened");
    let result = from_hotspots(
        &database,
        directory.path().to_str().expect("UTF-8 repository path"),
        Some(ProviderKind::GitHub),
        FileHotspots::Available {
            since: SINCE,
            files: vec![hotspot("secret.rs"), hotspot("unowned.rs")],
        },
    )
    .expect("gaps computed");
    let OwnershipGaps::Available { codeowners_path, files, .. } = result else {
        panic!("gaps unavailable");
    };
    assert_eq!(codeowners_path.as_deref(), Some(GITHUB_CODEOWNERS_PATH));
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "unowned.rs");
}

#[test]
fn github_root_codeowners_ignores_unsupported_exclusion_lines() {
    let directory = tempfile::tempdir().expect("temporary repository");
    git2::Repository::init(directory.path()).expect("repository initialized");
    std::fs::write(directory.path().join("CODEOWNERS"), GITHUB_CODEOWNERS_CONTENT)
        .expect("CODEOWNERS written");
    let database = store::open_in_memory().expect("cache opened");
    let result = from_hotspots(
        &database,
        directory.path().to_str().expect("UTF-8 repository path"),
        Some(ProviderKind::GitHub),
        FileHotspots::Available {
            since: SINCE,
            files: vec![hotspot("secret.rs"), hotspot("unowned.rs")],
        },
    )
    .expect("gaps computed");
    let OwnershipGaps::Available { codeowners_path, files, .. } = result else {
        panic!("gaps unavailable");
    };
    assert_eq!(codeowners_path.as_deref(), Some("CODEOWNERS"));
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "unowned.rs");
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
fn gitlab_ignores_github_codeowners_location() {
    let directory = tempfile::tempdir().expect("temporary repository");
    git2::Repository::init(directory.path()).expect("repository initialized");
    std::fs::create_dir(directory.path().join(".github")).expect("CODEOWNERS directory");
    std::fs::write(directory.path().join(GITHUB_CODEOWNERS_PATH), "[Source] @team\n/src/\n")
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
    assert_eq!(codeowners_path, None);
    assert_eq!(files.len(), 2);
}

#[test]
fn github_ignores_gitlab_codeowners_location() {
    let directory = tempfile::tempdir().expect("temporary repository");
    git2::Repository::init(directory.path()).expect("repository initialized");
    std::fs::create_dir(directory.path().join(".gitlab")).expect("CODEOWNERS directory");
    std::fs::write(directory.path().join(".gitlab/CODEOWNERS"), GITHUB_CODEOWNERS_CONTENT)
        .expect("CODEOWNERS written");
    let database = store::open_in_memory().expect("cache opened");
    let result = from_hotspots(
        &database,
        directory.path().to_str().expect("UTF-8 repository path"),
        Some(ProviderKind::GitHub),
        FileHotspots::Available {
            since: SINCE,
            files: vec![hotspot("secret.rs"), hotspot("unowned.rs")],
        },
    )
    .expect("gaps computed");
    let OwnershipGaps::Available { codeowners_path, files, .. } = result else {
        panic!("gaps unavailable");
    };
    assert_eq!(codeowners_path, None);
    assert_eq!(files.len(), 2);
}

#[test]
fn unknown_provider_returns_typed_ownership_syntax_unavailable() {
    let directory = tempfile::tempdir().expect("temporary repository");
    git2::Repository::init(directory.path()).expect("repository initialized");
    std::fs::write(directory.path().join("CODEOWNERS"), "* @team\n").expect("CODEOWNERS written");
    let database = store::open_in_memory().expect("cache opened");
    let result = from_hotspots(
        &database,
        directory.path().to_str().expect("UTF-8 repository path"),
        None,
        FileHotspots::Available { since: SINCE, files: vec![hotspot("src/lib.rs")] },
    )
    .expect("typed result");
    assert!(matches!(
        result,
        OwnershipGaps::Unavailable {
            reason: shared_types::repository_insights::OwnershipGapUnavailability::SyntaxUnknown
        }
    ));
}

#[test]
fn provider_change_uses_separate_ownership_cache_entries() {
    let directory = tempfile::tempdir().expect("temporary repository");
    git2::Repository::init(directory.path()).expect("repository initialized");
    std::fs::write(directory.path().join("CODEOWNERS"), "[Source] @team\n/src/\n")
        .expect("CODEOWNERS written");
    let database = store::open_in_memory().expect("cache opened");
    let repository = directory.path().to_str().expect("UTF-8 repository path");
    let hotspots = FileHotspots::Available {
        since: SINCE,
        files: vec![hotspot("src/covered.rs"), hotspot("open.rs")],
    };
    let gitlab = from_hotspots(&database, repository, Some(ProviderKind::GitLab), hotspots.clone())
        .expect("GitLab gaps computed");
    let github = from_hotspots(&database, repository, Some(ProviderKind::GitHub), hotspots)
        .expect("GitHub gaps computed");
    let OwnershipGaps::Available { files: gitlab_files, .. } = gitlab else {
        panic!("GitLab gaps unavailable");
    };
    let OwnershipGaps::Available { files: github_files, .. } = github else {
        panic!("GitHub gaps unavailable");
    };
    assert_eq!(gitlab_files.len(), 1);
    assert_eq!(github_files.len(), 2);
}

#[test]
fn github_codeowners_read_ignores_previous_syntax_cache() {
    let directory = github_codeowners_repository();
    let repository = directory.path().to_str().expect("UTF-8 repository path");
    let database = store::open_in_memory().expect("cache opened");
    let files = vec![hotspot("secret.rs"), hotspot("unowned.rs")];
    let mut digest = Sha256::new();
    digest.update(repository.as_bytes());
    digest.update(SINCE.to_be_bytes());
    digest.update(GITHUB_CODEOWNERS_PATH.as_bytes());
    digest.update(GITHUB_CODEOWNERS_CONTENT.as_bytes());
    digest.update(serde_json::to_vec(&files).expect("hotspots encoded"));
    let mut previous_key = vec![OLD_CACHE_KEY_VERSION];
    previous_key.extend_from_slice(&digest.finalize());
    let stale = OwnershipGaps::Available {
        since: SINCE,
        codeowners_path: Some(GITHUB_CODEOWNERS_PATH.to_owned()),
        files: Vec::new(),
        directories: Vec::new(),
    };
    store::put_ownership_gaps(&database, repository, &previous_key, &stale)
        .expect("previous cache populated");
    let result = from_hotspots(
        &database,
        repository,
        Some(ProviderKind::GitHub),
        FileHotspots::Available { since: SINCE, files },
    )
    .expect("gaps recomputed");
    let OwnershipGaps::Available { files, .. } = result else {
        panic!("gaps unavailable");
    };
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "unowned.rs");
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
fn gitlab_later_ownerless_rule_overrides_earlier_owner() {
    let rules =
        Codeowners::parse("[Backend]\n*.rs @backend\n/private.rs\n", CodeownersSyntax::GitLab)
            .expect("GitLab rules parse");
    assert!(rules.covers("src/lib.rs"));
    assert!(!rules.covers("private.rs"));
}

#[test]
fn gitlab_bare_username_leaves_hotspot_uncovered() {
    let directory = tempfile::tempdir().expect("temporary repository");
    git2::Repository::init(directory.path()).expect("repository initialized");
    std::fs::write(
        directory.path().join("CODEOWNERS"),
        "/config/ maintainer\n/ops/ @\n/roles/ @@\n/src/ @user\n/docs/ @group\n/mail/ maintainer@example.com\n",
    )
    .expect("CODEOWNERS written");
    let database = store::open_in_memory().expect("cache opened");
    let result = from_hotspots(
        &database,
        directory.path().to_str().expect("UTF-8 repository path"),
        Some(ProviderKind::GitLab),
        FileHotspots::Available {
            since: SINCE,
            files: vec![
                hotspot("config/settings.yml"),
                hotspot("ops/deploy.sh"),
                hotspot("roles/admin.yml"),
                hotspot("src/main.rs"),
                hotspot("docs/readme.md"),
                hotspot("mail/message.txt"),
            ],
        },
    )
    .expect("gaps computed");
    let OwnershipGaps::Available { files, .. } = result else {
        panic!("gaps unavailable");
    };
    let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(paths, ["config/settings.yml", "ops/deploy.sh", "roles/admin.yml"]);
}

#[test]
fn owner_syntax_follows_the_provider() {
    let content = "/config/ @@maintainer\n/src/ @org/team\n/mail/ a@b@c\n";
    let github = Codeowners::parse(content, CodeownersSyntax::GitHub).expect("GitHub rules parse");
    assert!(!github.covers("config/settings.yml"));
    assert!(github.covers("src/main.rs"));
    assert!(!github.covers("mail/message.txt"));
    let gitlab = Codeowners::parse(content, CodeownersSyntax::GitLab).expect("GitLab rules parse");
    assert!(gitlab.covers("config/settings.yml"));
    assert!(gitlab.covers("src/main.rs"));
    assert!(!gitlab.covers("mail/message.txt"));
}

#[test]
fn github_skips_a_line_with_an_invalid_owner() {
    let rules = Codeowners::parse("* @team\n/config/ @@maintainer\n", CodeownersSyntax::GitHub)
        .expect("GitHub rules parse");
    assert!(rules.covers("config/settings.yml"));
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
fn gitlab_accepts_only_known_owner_roles() {
    let rules = Codeowners::parse(
        "/config/ @@reporter\n/src/ @@Developer\n/ops/ @@maintainers\n",
        CodeownersSyntax::GitLab,
    )
    .expect("GitLab rules parse");
    assert!(!rules.covers("config/settings.yml"));
    assert!(rules.covers("src/main.rs"));
    assert!(rules.covers("ops/deploy.sh"));
}

#[test]
fn gitlab_bare_section_default_does_not_cover_hotspot() {
    let rules = Codeowners::parse(
        "[Unowned] maintainer\n/config/\n[Owned] @group\n/src/\n",
        CodeownersSyntax::GitLab,
    )
    .expect("GitLab rules parse");
    assert!(!rules.covers("config/settings.yml"));
    assert!(rules.covers("src/main.rs"));
}

#[test]
fn gitlab_exclusion_cannot_be_reversed_in_the_same_section() {
    let rules =
        Codeowners::parse("* @team\n!secret.rs\n/secret.rs @later\n", CodeownersSyntax::GitLab)
            .expect("GitLab rules parse");
    assert!(rules.covers("public.rs"));
    assert!(!rules.covers("secret.rs"));
}

#[test]
fn gitlab_globstar_matches_zero_and_nested_directories() {
    let rules =
        Codeowners::parse("/docs/**/index.md @docs\n**/logs/ @logs\n", CodeownersSyntax::GitLab)
            .expect("GitLab globstar rules parse");
    assert!(rules.covers("docs/index.md"));
    assert!(rules.covers("docs/api/index.md"));
    assert!(rules.covers("logs/output.txt"));
    assert!(rules.covers("deep/logs/output.txt"));
    assert!(!rules.covers("docs/guide.md"));
}

#[test]
fn gitlab_escaped_spaces_obey_last_matching_rule() {
    let rules = Codeowners::parse(
        "/folder\\ with\\ spaces/ @team\n/folder\\ with\\ spaces/private/\n",
        CodeownersSyntax::GitLab,
    )
    .expect("GitLab escaped-space rules parse");
    assert!(rules.covers("folder with spaces/public.rs"));
    assert!(!rules.covers("folder with spaces/private/secret.rs"));
    assert!(!rules.covers("folder/with/spaces/public.rs"));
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
fn missing_repository_from_hotspot_read_is_typed_repository_unavailable() {
    let database = store::open_in_memory().expect("cache opened");
    let result = from_hotspots(
        &database,
        "/missing-repository",
        Some(ProviderKind::GitHub),
        FileHotspots::Unavailable { reason: "repository is unavailable".to_owned() },
    )
    .expect("typed result");
    assert!(matches!(result, OwnershipGaps::RepositoryUnavailable { .. }));
    let directory = github_codeowners_repository();
    let result = from_hotspots(
        &database,
        directory.path().to_str().expect("UTF-8 repository path"),
        Some(ProviderKind::GitHub),
        FileHotspots::Unavailable { reason: "repository is unavailable".to_owned() },
    )
    .expect("typed result");
    assert!(matches!(result, OwnershipGaps::Unavailable { .. }));
    std::fs::remove_dir_all(directory.path().join(".git")).expect("remove Git metadata");
    let result = from_hotspots(
        &database,
        directory.path().to_str().expect("UTF-8 repository path"),
        Some(ProviderKind::GitHub),
        FileHotspots::Unavailable { reason: "repository is unavailable".to_owned() },
    )
    .expect("typed result");
    assert!(matches!(result, OwnershipGaps::RepositoryUnavailable { .. }));
}

#[test]
fn gitlab_codeowners_in_repository_directory_is_used_for_coverage() {
    let directory = tempfile::tempdir().expect("temporary repository");
    git2::Repository::init(directory.path()).expect("repository initialized");
    std::fs::create_dir(directory.path().join(".gitlab")).expect("GitLab directory");
    std::fs::write(directory.path().join(".gitlab/CODEOWNERS"), "[Source] @team\n/src/\n")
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
    assert_eq!(codeowners_path.as_deref(), Some(".gitlab/CODEOWNERS"));
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "open.rs");
}

#[test]
fn unreadable_codeowners_is_typed_unavailable() {
    let directory = tempfile::tempdir().expect("temporary repository");
    git2::Repository::init(directory.path()).expect("repository initialized");
    std::fs::write(directory.path().join("CODEOWNERS"), [0_u8, 1_u8])
        .expect("binary CODEOWNERS written");
    let database = store::open_in_memory().expect("cache opened");
    let result = from_hotspots(
        &database,
        directory.path().to_str().expect("UTF-8 repository path"),
        Some(ProviderKind::GitHub),
        FileHotspots::Available { since: SINCE, files: vec![hotspot("src/lib.rs")] },
    )
    .expect("typed result");
    assert!(matches!(result, OwnershipGaps::Unavailable { .. }));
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
