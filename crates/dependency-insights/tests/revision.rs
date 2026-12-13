use dependency_insights::cargo::{
    CargoDocumentParser, CargoLockfile, ParsedCargoLockfile, ParsedCargoManifest,
    StandardCargoDocumentParser,
};
use dependency_insights::inventory::inventory_with_direct;
use dependency_insights::revision;
use shared_types::{
    DependencyInsightStatus, DependencyNotice, DependencyUnsupportedReason, Ecosystem,
    PackageSource, ResolutionState,
};
use std::collections::BTreeMap;

#[derive(Default)]
struct CountingCargoParser {
    manifests: usize,
    lockfiles: usize,
}

impl CargoDocumentParser for CountingCargoParser {
    fn parse_manifest(
        &mut self,
        text: &str,
        path: &str,
    ) -> shared_errors::Result<ParsedCargoManifest> {
        self.manifests += 1;
        StandardCargoDocumentParser.parse_manifest(text, path)
    }

    fn parse_lockfile(
        &mut self,
        input: CargoLockfile<'_>,
    ) -> shared_errors::Result<ParsedCargoLockfile> {
        self.lockfiles += 1;
        StandardCargoDocumentParser.parse_lockfile(input)
    }
}

#[test]
fn cargo_revision_parses_each_workspace_document_once() {
    const MEMBERS: [&str; 3] = ["alpha", "beta", "gamma"];
    const LOCKFILE_COUNT: usize = 1;
    let mut documents = BTreeMap::from([
        (
            "Cargo.toml".to_owned(),
            b"[workspace]\nmembers=['alpha','beta','gamma']\n[workspace.dependencies]\nserde='1'\n"
                .to_vec(),
        ),
        (
            "Cargo.lock".to_owned(),
            b"version = 3\n[[package]]\nname = 'alpha'\nversion = '1.0.0'\ndependencies = ['serde']\n[[package]]\nname = 'beta'\nversion = '1.0.0'\ndependencies = ['serde']\n[[package]]\nname = 'gamma'\nversion = '1.0.0'\ndependencies = ['serde']\n[[package]]\nname = 'serde'\nversion = '1.0.0'\nsource = 'registry+https://github.com/rust-lang/crates.io-index'\n"
                .to_vec(),
        ),
    ]);
    for member in MEMBERS {
        documents.insert(
            format!("{member}/Cargo.toml"),
            format!("[package]\nname='{member}'\nversion='1.0.0'\n[dependencies]\nserde.workspace=true\n")
                .into_bytes(),
        );
    }
    let manifest_count = MEMBERS.len() + 1;
    assert_eq!(documents.len(), manifest_count + LOCKFILE_COUNT);
    let mut parser = CountingCargoParser::default();
    let rows = revision::analyze_with_cargo_parser(&documents, &[Ecosystem::CratesIo], &mut parser)
        .map(|(rows, _)| rows)
        .expect("workspace revision should analyze");
    assert_eq!(rows.len(), manifest_count);
    assert_eq!((parser.manifests, parser.lockfiles), (manifest_count, LOCKFILE_COUNT));
}

#[test]
fn revision_resolves_nested_cargo_workspace_and_missing_lock_explicitly() {
    let documents = BTreeMap::from([
        (
            "Cargo.toml".to_owned(),
            b"[workspace]\nmembers=['member']\n[workspace.dependencies]\nserde='1'\n".to_vec(),
        ),
        (
            "member/Cargo.toml".to_owned(),
            b"[package]\nname='member'\nversion='1.0.0'\n[dependencies]\nserde.workspace=true\n"
                .to_vec(),
        ),
    ]);
    let rows = revision::analyze(&documents, &[Ecosystem::CratesIo])
        .map(|(rows, _)| rows)
        .expect("workspace parsed");
    assert!(!rows.is_empty());
    assert_eq!(rows.len(), 2);
    let member = rows
        .iter()
        .find(|row| row.identity.manifest_path == "member/Cargo.toml")
        .expect("member dependency row");
    assert_eq!(member.identity.workspace_root, "");
    assert_eq!(member.resolution_state, ResolutionState::LockfileMissing);
    assert_ne!(member.status, DependencyInsightStatus::Clear);
}

#[test]
fn revision_emits_root_workspace_dependencies_with_exact_constraint_spans() {
    let manifest = "[workspace]\nmembers=['member']\n[workspace.dependencies]\nunicode-width='0.2'\nclap={version='4.5',features=['derive']}\n";
    let documents = BTreeMap::from([("Cargo.toml".to_owned(), manifest.as_bytes().to_vec())]);
    let rows = revision::analyze(&documents, &[Ecosystem::CratesIo])
        .map(|(rows, _)| rows)
        .expect("workspace parsed");
    assert_eq!(rows.len(), 2);
    for (name, raw) in [("unicode-width", "'0.2'"), ("clap", "'4.5'")] {
        let row = rows.iter().find(|row| row.identity.name == name).expect("workspace row");
        let span = row.declared.span.expect("workspace constraint span");
        assert_eq!(&manifest[span.byte_start as usize..span.byte_end as usize], raw);
    }
}

#[test]
fn revision_registry_configuration_prevents_public_cargo_classification() {
    let documents = BTreeMap::from([
        (
            "Cargo.toml".to_owned(),
            b"[package]\nname='app'\nversion='1.0.0'\n[dependencies]\nprivate_name='1'\n".to_vec(),
        ),
        (".cargo/config.toml".to_owned(), b"[source.crates-io]\nreplace-with='private'\n".to_vec()),
    ]);
    let rows = revision::analyze(&documents, &[Ecosystem::CratesIo])
        .map(|(rows, _)| rows)
        .expect("configured registry");
    assert!(!rows.is_empty());
    assert!(rows.iter().all(|row| row.identity.source != PackageSource::Registry
        && row.status == DependencyInsightStatus::Unsupported));
}

#[test]
fn oversized_revision_registry_configuration_reports_unsupported_reason() {
    let documents = BTreeMap::from([
        (
            "Cargo.toml".to_owned(),
            b"[package]\nname='app'\nversion='1.0.0'\n[dependencies]\nserde='1'\n".to_vec(),
        ),
        (".cargo/config.toml".to_owned(), vec![b'a'; revision::MAX_CONFIG_BYTES.saturating_add(1)]),
    ]);
    let rows = revision::analyze(&documents, &[Ecosystem::CratesIo])
        .map(|(rows, _)| rows)
        .expect("oversized repository config should not abort analysis");
    assert!(!rows.is_empty());
    let dependency = row(&rows, "serde");
    assert_eq!(dependency.status, DependencyInsightStatus::Unsupported);
    assert_eq!(dependency.resolution_state, ResolutionState::UnsupportedSource);
    assert_eq!(
        dependency.unsupported_reason,
        Some(DependencyUnsupportedReason::RegistryConfigurationInvalid)
    );
}

#[test]
fn competing_npm_lockfiles_degrade_only_their_manifest() {
    let documents = BTreeMap::from([
        ("package.json".to_owned(), br#"{"dependencies":{"left":"1.0.0"}}"#.to_vec()),
        ("package-lock.json".to_owned(), b"{}".to_vec()),
        ("pnpm-lock.yaml".to_owned(), b"{}".to_vec()),
        (
            "Cargo.toml".to_owned(),
            b"[package]\nname='app'\nversion='1.0.0'\n[dependencies]\nserde='1'\n".to_vec(),
        ),
    ]);
    let read = inventory_with_direct(documents, &[Ecosystem::Npm, Ecosystem::CratesIo], "rev")
        .expect("a lockfile tie must not abort the inventory");
    assert_eq!(
        read.notices,
        vec![DependencyNotice::AmbiguousLockfiles {
            manifest: "package.json".to_owned(),
            lockfiles: vec!["package-lock.json".to_owned(), "pnpm-lock.yaml".to_owned()],
        }]
    );
    let names: Vec<&str> = read.direct.iter().map(|row| row.identity.name.as_str()).collect();
    assert_eq!(names.len(), 2);
    assert!(names.contains(&"left") && names.contains(&"serde"));
    assert!(read.direct.iter().all(|row| row.resolved.is_none()));
}

const EMPTY_NPM_LOCK: &str = r#"{"lockfileVersion":3,"packages":{"":{}}}"#;

fn lock_notices(manifest: &str, locks: &[(&str, &str)]) -> Vec<DependencyNotice> {
    let mut documents = BTreeMap::from([("package.json".to_owned(), manifest.as_bytes().to_vec())]);
    for (name, content) in locks {
        documents.insert((*name).to_owned(), content.as_bytes().to_vec());
    }
    inventory_with_direct(documents, &[Ecosystem::Npm], "rev").expect("inventory loads").notices
}

fn unreadable_lockfile(notices: &[DependencyNotice]) -> Option<&str> {
    match notices {
        [DependencyNotice::UnreadableLockfile { lockfile, .. }] => Some(lockfile),
        _ => None,
    }
}

#[test]
fn package_manager_field_and_shrinkwrap_pick_the_lockfile() {
    let npm = r#"{"packageManager":"npm@10.0.0","dependencies":{}}"#;
    let pnpm = r#"{"packageManager":"pnpm@9.0.0","dependencies":{}}"#;
    let bare = r#"{"dependencies":{}}"#;
    let tie = [("package-lock.json", EMPTY_NPM_LOCK), ("pnpm-lock.yaml", "{}")];
    assert!(lock_notices(npm, &tie).is_empty());
    assert_eq!(unreadable_lockfile(&lock_notices(pnpm, &tie)), Some("pnpm-lock.yaml"));
    assert!(matches!(
        lock_notices(bare, &tie).as_slice(),
        [DependencyNotice::AmbiguousLockfiles { .. }]
    ));
    let both = [("npm-shrinkwrap.json", EMPTY_NPM_LOCK), ("package-lock.json", "{}")];
    assert!(lock_notices(bare, &both).is_empty());
}

#[test]
fn malformed_package_manager_field_does_not_abort_the_inventory() {
    assert!(lock_notices(r#"{"packageManager":1,"dependencies":{}}"#, &[]).is_empty());
}

#[test]
fn unreadable_cargo_lock_degrades_only_its_manifest() {
    let documents = BTreeMap::from([
        (
            "Cargo.toml".to_owned(),
            b"[package]\nname='app'\nversion='1.0.0'\n[dependencies]\nserde='1'\n".to_vec(),
        ),
        ("Cargo.lock".to_owned(), vec![0xff, 0xfe]),
    ]);
    let read = inventory_with_direct(documents, &[Ecosystem::CratesIo], "rev")
        .expect("an unreadable lock must not abort the inventory");
    assert_eq!(unreadable_lockfile(&read.notices), Some("Cargo.lock"));
    assert_eq!(read.direct.len(), 1);
}

fn npm_documents(config: &[u8]) -> BTreeMap<String, Vec<u8>> {
    BTreeMap::from([
        ("package.json".to_owned(), br#"{"dependencies":{"public":"1.0.0","@company/internal":"1.0.0","renamed":"npm:@company/aliased@1.0.0","local":"file:../local","gitdep":"git+https://example.test/repo.git"}}"#.to_vec()),
        ("package-lock.json".to_owned(), br#"{"lockfileVersion":3,"packages":{"":{"dependencies":{"public":"1.0.0","@company/internal":"1.0.0","renamed":"npm:@company/aliased@1.0.0","local":"file:../local","gitdep":"git+https://example.test/repo.git"}},"node_modules/public":{"version":"1.0.0","resolved":"https://registry.npmjs.org/public/-/public-1.0.0.tgz"},"node_modules/@company/internal":{"version":"1.0.0","resolved":"https://registry.npmjs.org/@company/internal/-/internal-1.0.0.tgz"},"node_modules/renamed":{"name":"@company/aliased","version":"1.0.0","resolved":"https://registry.npmjs.org/@company/aliased/-/aliased-1.0.0.tgz"}}}"#.to_vec()),
        (".npmrc".to_owned(), config.to_vec()),
    ])
}

fn cargo_documents(config: &[u8]) -> BTreeMap<String, Vec<u8>> {
    BTreeMap::from([
        ("Cargo.toml".to_owned(), b"[package]\nname='app'\nversion='1.0.0'\n[dependencies]\nserde='1'\nother='1'\nprivate={version='1',registry='company'}\nlocal={path='../local'}\n".to_vec()),
        (".cargo/config.toml".to_owned(), config.to_vec()),
    ])
}

fn row<'a>(
    rows: &'a [shared_types::DependencyInsight],
    name: &str,
) -> &'a shared_types::DependencyInsight {
    rows.iter().find(|row| row.identity.name == name).expect("fixture dependency must exist")
}

fn refused(row: &shared_types::DependencyInsight) {
    assert_eq!(row.identity.source, PackageSource::Unsupported);
    assert_eq!(row.resolution_state, ResolutionState::UnsupportedSource);
    assert_eq!(row.status, DependencyInsightStatus::Unsupported);
    assert_eq!(row.releases.state, shared_types::ReleaseState::Unsupported);
    assert!(row.resolved.is_none());
    shared_types::TransmittablePackageName::try_from_identity(&row.identity)
        .expect_err("redirected name cannot be transmitted");
}

#[test]
fn npm_configuration_redirects_only_the_target_scope_including_aliases() {
    let rows = revision::analyze(
        &npm_documents(b"@company:registry=https://private.example/\nsave-exact=true\n"),
        &[Ecosystem::Npm],
    )
    .map(|(rows, _)| rows)
    .expect("scoped config");
    assert!(rows.len() >= 5);
    assert_eq!(row(&rows, "public").identity.source, PackageSource::Registry);
    assert_eq!(row(&rows, "public").resolution_state, ResolutionState::Resolved);
    refused(row(&rows, "@company/internal"));
    refused(row(&rows, "@company/aliased"));
    assert_eq!(row(&rows, "local").identity.source, PackageSource::Path);
    assert_eq!(row(&rows, "gitdep").identity.source, PackageSource::Git);
}

#[test]
fn npm_public_and_credential_only_configuration_preserves_public_lock_evidence() {
    let configs = [
        b"save-exact=true\n".as_slice(),
        b"registry=\"https://registry.npmjs.org/\"\n",
        b"//registry.npmjs.org/:_authToken=SECRET_CG6\n",
    ];
    let mut parsed = 0;
    for config in configs {
        let rows = revision::analyze(&npm_documents(config), &[Ecosystem::Npm])
            .map(|(rows, _)| rows)
            .expect("public config");
        assert!(rows.len() >= 5);
        assert_eq!(row(&rows, "public").identity.source, PackageSource::Registry);
        assert_eq!(row(&rows, "@company/internal").identity.source, PackageSource::Registry);
        let serialized = serde_json::to_string(&rows).expect("rows serialize");
        assert!(!serialized.contains("SECRET_CG6"));
        parsed += 1;
    }
    assert!(parsed >= 3);
}

#[test]
fn npm_explicit_public_scope_overrides_private_default_without_promoting_other_names() {
    let rows = revision::analyze(
        &npm_documents(
            b"registry=https://private.example/\n@company:registry=https://registry.npmjs.org/\n",
        ),
        &[Ecosystem::Npm],
    )
    .map(|(rows, _)| rows)
    .expect("scoped public override");
    assert!(rows.len() >= 5);
    refused(row(&rows, "public"));
    assert_eq!(row(&rows, "@company/internal").identity.source, PackageSource::Registry);
    assert_eq!(row(&rows, "@company/aliased").identity.source, PackageSource::Registry);
    let mut documents = npm_documents(b"registry=https://registry.npmjs.org/\n");
    documents.remove("package-lock.json").expect("fixture lock");
    let rows = revision::analyze(&documents, &[Ecosystem::Npm])
        .map(|(rows, _)| rows)
        .expect("missing lock");
    assert!(rows.len() >= 5);
    assert_eq!(row(&rows, "public").identity.source, PackageSource::Registry);
    assert_eq!(row(&rows, "public").resolution_state, ResolutionState::LockfileMissing);
    assert_ne!(row(&rows, "public").status, DependencyInsightStatus::Clear);
}

#[test]
fn npm_invalid_registry_values_fail_closed_only_for_the_identified_scope() {
    let values = [
        "${REGISTRY}",
        "https://registry.npmjs.org.evil.test/",
        "https://SECRET_CG6@registry.npmjs.org/",
        "not a url",
        "",
    ];
    let mut parsed = 0;
    for value in values {
        let rows = revision::analyze(
            &npm_documents(format!("@company:registry={value}\n").as_bytes()),
            &[Ecosystem::Npm],
        )
        .map(|(rows, _)| rows)
        .expect("unknown scope registry");
        assert!(rows.len() >= 5);
        refused(row(&rows, "@company/internal"));
        refused(row(&rows, "@company/aliased"));
        assert_eq!(row(&rows, "public").identity.source, PackageSource::Registry);
        assert!(!serde_json::to_string(&rows).expect("rows").contains("SECRET_CG6"));
        parsed += 1;
    }
    assert!(parsed >= 5);
}

#[test]
fn npm_nested_configuration_does_not_affect_sibling_manifests() {
    let mut documents = npm_documents(b"registry=https://registry.npmjs.org/\n");
    documents.remove("package-lock.json").expect("fixture lock");
    documents
        .insert("nested/package.json".to_owned(), br#"{"dependencies":{"public":"1"}}"#.to_vec());
    documents
        .insert("sibling/package.json".to_owned(), br#"{"dependencies":{"public":"1"}}"#.to_vec());
    documents.insert("nested/.npmrc".to_owned(), b"registry=https://private.example/\n".to_vec());
    let rows = revision::analyze(&documents, &[Ecosystem::Npm])
        .map(|(rows, _)| rows)
        .expect("nested config");
    assert!(rows.len() >= 7);
    let nested = rows
        .iter()
        .find(|row| row.identity.manifest_path == "nested/package.json")
        .expect("nested row");
    let sibling = rows
        .iter()
        .find(|row| row.identity.manifest_path == "sibling/package.json")
        .expect("sibling row");
    refused(nested);
    assert_eq!(sibling.identity.source, PackageSource::Registry);
}

#[test]
fn cargo_unrelated_sources_and_credentials_do_not_redirect_crates_io() {
    let rows = revision::analyze(&cargo_documents(b"[build]\njobs=2\n[registries.company]\nindex='https://private.example/'\ntoken='SECRET_CG6'\n[source.unused]\ndirectory='../outside'\n"), &[Ecosystem::CratesIo]).map(|(rows, _)| rows).expect("unrelated config");
    assert!(rows.len() >= 4);
    assert_eq!(row(&rows, "serde").identity.source, PackageSource::Registry);
    assert_eq!(row(&rows, "other").identity.source, PackageSource::Registry);
    assert_eq!(row(&rows, "private").identity.source, PackageSource::PrivateRegistry);
    assert_eq!(row(&rows, "local").identity.source, PackageSource::Path);
    assert!(!serde_json::to_string(&rows).expect("rows").contains("SECRET_CG6"));
}

#[test]
fn cargo_source_replacement_chains_cycles_missing_targets_and_registry_indices_are_safe() {
    let configurations = [
        (
            "[source.crates-io]\nreplace-with='mirror'\n[source.mirror]\nregistry='sparse+https://index.crates.io/'\n",
            false,
        ),
        (
            "[source.crates-io]\nreplace-with='mirror'\n[registries.mirror]\nindex='https://github.com/rust-lang/crates.io-index'\n",
            false,
        ),
        (
            "[source.crates-io]\nreplace-with='mirror'\n[source.mirror]\nreplace-with='vendor'\n[source.vendor]\ndirectory='../outside'\n",
            true,
        ),
        ("[source.crates-io]\nreplace-with='missing'\n", true),
        (
            "[source.crates-io]\nreplace-with='mirror'\n[source.mirror]\nreplace-with='crates-io'\n",
            true,
        ),
        ("[registries.crates-io]\nindex='https://private.example/'\n", true),
    ];
    let mut parsed = 0;
    for (config, redirected) in configurations {
        let rows = revision::analyze(&cargo_documents(config.as_bytes()), &[Ecosystem::CratesIo])
            .map(|(rows, _)| rows)
            .expect("replacement config");
        assert!(rows.len() >= 4);
        if redirected {
            refused(row(&rows, "serde"));
        } else {
            assert_eq!(row(&rows, "serde").identity.source, PackageSource::Registry);
        }
        assert_eq!(row(&rows, "private").identity.source, PackageSource::PrivateRegistry);
        assert_eq!(row(&rows, "local").identity.source, PackageSource::Path);
        parsed += 1;
    }
    assert!(parsed >= 6);
}

#[test]
fn cargo_config_patch_redirects_only_its_real_package_name() {
    let rows = revision::analyze(
        &cargo_documents(b"[patch.crates-io]\nrenamed={package='serde',path='../../outside'}\n"),
        &[Ecosystem::CratesIo],
    )
    .map(|(rows, _)| rows)
    .expect("targeted patch");
    assert!(rows.len() >= 4);
    refused(row(&rows, "serde"));
    assert_eq!(row(&rows, "other").identity.source, PackageSource::Registry);
}

#[test]
fn cargo_config_precedence_merges_replacements_and_uses_legacy_filename() {
    let mut documents = cargo_documents(b"[source.crates-io]\nreplace-with='mirror'\n");
    documents.insert(
        "member/Cargo.toml".to_owned(),
        documents.get("Cargo.toml").expect("manifest").clone(),
    );
    documents.insert(
        "member/.cargo/config".to_owned(),
        b"[source.mirror]\nregistry='sparse+https://index.crates.io/'\n".to_vec(),
    );
    documents.insert("member/.cargo/config.toml".to_owned(), b"INVALID SECRET_CG6".to_vec());
    let rows = revision::analyze(&documents, &[Ecosystem::CratesIo])
        .map(|(rows, _)| rows)
        .expect("merged config");
    assert!(rows.len() >= 8);
    let root = rows
        .iter()
        .find(|row| row.identity.name == "serde" && row.identity.manifest_path == "Cargo.toml")
        .expect("root row");
    let member = rows
        .iter()
        .find(|row| {
            row.identity.name == "serde" && row.identity.manifest_path == "member/Cargo.toml"
        })
        .expect("member row");
    refused(root);
    assert_eq!(member.identity.source, PackageSource::Registry);
}

#[test]
fn invalid_or_oversized_configuration_never_leaks_credentials_or_becomes_public() {
    let oversized = vec![b'x'; revision::MAX_CONFIG_BYTES + 1];
    let cases = [b"INVALID SECRET_CG6".as_slice(), b"\xff", oversized.as_slice()];
    let mut parsed = 0;
    for config in cases {
        let npm = revision::analyze(&npm_documents(config), &[Ecosystem::Npm])
            .map(|(rows, _)| rows)
            .expect("npm invalid policy");
        let cargo = revision::analyze(&cargo_documents(config), &[Ecosystem::CratesIo])
            .map(|(rows, _)| rows)
            .expect("cargo invalid policy");
        assert!(npm.len() >= 5);
        assert!(cargo.len() >= 4);
        refused(row(&npm, "public"));
        refused(row(&cargo, "serde"));
        assert!(!serde_json::to_string(&npm).expect("npm rows").contains("SECRET_CG6"));
        assert!(!serde_json::to_string(&cargo).expect("cargo rows").contains("SECRET_CG6"));
        parsed += 1;
    }
    assert!(parsed >= 3);
}

#[test]
fn registry_configuration_count_depth_and_indirection_bounds_fail_closed() {
    let configs = [
        ("save-exact=true\n".repeat(revision::MAX_CONFIG_ENTRIES + 1), true),
        (format!("key={}\n", "x".repeat(revision::MAX_CONFIG_LINE_BYTES + 1)), true),
        ("userconfig=../../outside\n".to_owned(), true),
        (format!("[{}]\nx=1\n", vec!["nested"; revision::MAX_CONFIG_DEPTH + 1].join(".")), false),
        (format!("values=[{}]\n", vec!["1"; revision::MAX_CONFIG_NODES + 1].join(",")), false),
        ("include='../../outside'\n".to_owned(), false),
        (
            (0..=revision::MAX_CONFIG_ENTRIES)
                .map(|index| {
                    format!("[source.registry{index}]\nregistry='https://private.example/'\n")
                })
                .collect::<String>(),
            false,
        ),
        (
            (0..=revision::MAX_CONFIG_ENTRIES)
                .map(|index| format!("@scope{index}:registry=https://private.example/\n"))
                .collect::<String>(),
            true,
        ),
    ];
    let mut parsed = 0;
    for (config, npm) in configs {
        let (documents, ecosystem, name) = if npm {
            (npm_documents(config.as_bytes()), Ecosystem::Npm, "public")
        } else {
            (cargo_documents(config.as_bytes()), Ecosystem::CratesIo, "serde")
        };
        let rows = revision::analyze(&documents, &[ecosystem])
            .map(|(rows, _)| rows)
            .expect("bounded invalid policy");
        assert!(rows.len() >= 4);
        refused(row(&rows, name));
        parsed += 1;
    }
    assert!(parsed >= 6);
}

#[test]
fn workspace_member_configuration_cannot_make_a_private_workspace_source_public() {
    let mut cargo = cargo_documents(b"[source.crates-io]\nreplace-with='private'\n[source.private]\nregistry='https://private.example/'\n");
    cargo.insert("Cargo.toml".to_owned(), b"[workspace]\nmembers=['member']\n".to_vec());
    cargo.insert(
        "member/Cargo.toml".to_owned(),
        b"[package]\nname='member'\nversion='1.0.0'\n[dependencies]\nserde='1'\n".to_vec(),
    );
    cargo.insert(
        "member/.cargo/config.toml".to_owned(),
        b"[source.private]\nregistry='sparse+https://index.crates.io/'\n".to_vec(),
    );
    let rows = revision::analyze(&cargo, &[Ecosystem::CratesIo])
        .map(|(rows, _)| rows)
        .expect("workspace policy");
    assert!(!rows.is_empty());
    refused(row(&rows, "serde"));
    let mut npm = npm_documents(b"registry=https://private.example/\n");
    npm.insert(
        "member/package.json".to_owned(),
        br#"{"dependencies":{"public":"1.0.0"}}"#.to_vec(),
    );
    npm.insert("member/.npmrc".to_owned(), b"registry=https://registry.npmjs.org/\n".to_vec());
    let rows = revision::analyze(&npm, &[Ecosystem::Npm])
        .map(|(rows, _)| rows)
        .expect("npm workspace policy");
    assert!(rows.len() >= 6);
    refused(
        rows.iter()
            .find(|row| row.identity.manifest_path == "member/package.json")
            .expect("member dependency"),
    );
}

#[test]
fn unparseable_manifest_is_a_notice_not_a_failure_for_the_revision() {
    let documents = BTreeMap::from([
        ("package.json".to_owned(), br#"{"dependencies":{"left":"1.0.0"}}"#.to_vec()),
        ("fixtures/broken/package.json".to_owned(), b"{ not json".to_vec()),
    ]);
    let (rows, notices) =
        revision::analyze(&documents, &[Ecosystem::Npm]).expect("revision analysis");
    assert!(rows.iter().any(|row| row.identity.manifest_path == "package.json"));
    assert!(matches!(
        notices.as_slice(),
        [DependencyNotice::UnreadableManifest { manifest, .. }] if manifest == "fixtures/broken/package.json"
    ));
    assert!(revision::reject_notices((rows, notices)).is_err());
}

#[test]
fn unparseable_workspace_root_is_the_manifest_named_by_the_notice() {
    let documents = BTreeMap::from([
        ("Cargo.toml".to_owned(), b"[workspace\nmembers = [".to_vec()),
        (
            "member/Cargo.toml".to_owned(),
            b"[package]\nname = \"member\"\nversion = \"0.1.0\"\n".to_vec(),
        ),
    ]);
    let (_, notices) =
        revision::analyze(&documents, &[Ecosystem::CratesIo]).expect("revision analysis");
    assert!(!notices.is_empty());
    assert!(notices.iter().all(|notice| matches!(
        notice,
        DependencyNotice::UnreadableManifest { manifest, .. } if manifest == "Cargo.toml"
    )));
}
