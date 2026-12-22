use dependency_insights::inventory::inventory_with_direct;
use dependency_insights::revision;
use shared_types::{
    DependencyInsightStatus, DependencyNotice, Ecosystem, PackageSource, ResolutionState,
};
use std::collections::BTreeMap;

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

fn unreadable_lockfile(notices: &[DependencyNotice]) -> Option<&str> {
    match notices {
        [DependencyNotice::UnreadableLockfile { lockfile, .. }] => Some(lockfile),
        _ => None,
    }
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
