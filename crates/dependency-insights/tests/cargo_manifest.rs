use dependency_insights::cargo::{MAX_CARGO_DOCUMENT_BYTES, MAX_CARGO_TOML_DEPTH};
use shared_errors::{DependencyInsightsRejection, Error};
use shared_types::dependency_insights::{
    ConstraintKind, DependencyInsight, DependencyInsightStatus, PackageSource, ResolutionState,
    TransmittablePackageName,
};

const MANIFEST: &str = include_str!("fixtures/cargo/direct.toml");
const LOCK: &str = include_str!("fixtures/cargo/direct.lock");
const WORKSPACE: &str = include_str!("fixtures/cargo/workspace.toml");
const MEMBER: &str = include_str!("fixtures/cargo/member.toml");
const VIRTUAL_WORKSPACE: &str = include_str!("fixtures/cargo/virtual_workspace.toml");
const VIRTUAL_WORKSPACE_LOCK: &str = include_str!("fixtures/cargo/virtual_workspace.lock");
const FOO_IMPL: &str = include_str!("fixtures/cargo/foo_impl.toml");
const VIRTUAL_ROOT_DEPENDENCY_COUNT: usize = 2;
const VIRTUAL_MEMBER_DEPENDENCY_COUNT: usize = 1;

fn analyze(manifest: &str, lock: Option<&str>) -> shared_errors::Result<Vec<DependencyInsight>> {
    let mut documents =
        std::collections::BTreeMap::from([("Cargo.toml".to_owned(), manifest.as_bytes().to_vec())]);
    if let Some(lock) = lock {
        documents.insert("Cargo.lock".to_owned(), lock.as_bytes().to_vec());
    }
    dependency_insights::revision::analyze(
        &documents,
        &[shared_types::dependency_insights::Ecosystem::CratesIo],
    )
    .and_then(dependency_insights::revision::reject_notices)
}

fn analyze_virtual_workspace(lock: &str) -> shared_errors::Result<Vec<DependencyInsight>> {
    let documents = std::collections::BTreeMap::from([
        ("Cargo.toml".to_owned(), VIRTUAL_WORKSPACE.as_bytes().to_vec()),
        ("Cargo.lock".to_owned(), lock.as_bytes().to_vec()),
        ("crates/foo-impl/Cargo.toml".to_owned(), FOO_IMPL.as_bytes().to_vec()),
    ]);
    dependency_insights::revision::analyze(
        &documents,
        &[shared_types::dependency_insights::Ecosystem::CratesIo],
    )
    .map(|(rows, _)| rows)
}

fn assert_virtual_workspace_rows(rows: &[DependencyInsight], member_count: usize) {
    assert!(!rows.is_empty());
    assert_eq!(rows.len(), VIRTUAL_ROOT_DEPENDENCY_COUNT + member_count);
    assert_eq!(
        rows.iter().filter(|row| row.identity.manifest_path == "Cargo.toml").count(),
        VIRTUAL_ROOT_DEPENDENCY_COUNT
    );
    assert_eq!(
        rows.iter()
            .filter(|row| row.identity.manifest_path == "crates/foo-impl/Cargo.toml")
            .count(),
        member_count
    );
}

fn populated(manifest: &str, insights: &[DependencyInsight]) {
    let parsed: toml::Value = toml::from_str(manifest).expect("valid fixture");
    let dependencies =
        parsed.get("dependencies").and_then(toml::Value::as_table).expect("fixture dependencies");
    assert!(!dependencies.is_empty());
    assert!(insights.len() >= dependencies.len());
}

#[test]
fn cargo_toml_direct_dependencies_carry_byte_spans() {
    let insights = analyze(MANIFEST, None).expect("parse manifest");
    populated(MANIFEST, &insights);
    assert_eq!(insights.len(), 6);
    for insight in &insights {
        let span = insight.declared.span.expect("declaration span");
        let token = &MANIFEST[span.byte_start as usize..span.byte_end as usize];
        assert!(token.contains(&insight.declared.raw));
        let line_start =
            MANIFEST[..span.byte_start as usize].rfind('\n').map_or(0, |index| index + 1);
        assert_eq!(span.column as usize, span.byte_start as usize - line_start + 1);
        assert_eq!(
            span.line as usize,
            MANIFEST[..span.byte_start as usize].bytes().filter(|byte| *byte == b'\n').count() + 1
        );
        assert_ne!(insight.status, DependencyInsightStatus::Clear);
    }
    assert!(insights.iter().any(|insight| insight.identity.name == "libc"));
    assert!(insights.iter().any(|insight| insight.identity.name == "cc"));
    assert!(insights.iter().any(|insight| insight.identity.name == "pretty_assertions"));
}

#[test]
fn cargo_lock_resolves_exact_versions_for_direct_dependencies() {
    for lock in [
        LOCK.to_owned(),
        LOCK.replacen("version = 4", "version = 3", 1),
        LOCK.replacen("version = 4", "version = 2", 1),
        LOCK.replacen("version = 4", "version = 1", 1),
        LOCK.replacen("version = 4", "", 1),
    ] {
        let insights = analyze(MANIFEST, Some(&lock)).expect("parse supported lock version");
        populated(MANIFEST, &insights);
        for insight in insights {
            assert_eq!(insight.resolution_state, ResolutionState::Resolved);
            let resolved = insight.resolved.expect("exact version");
            assert!(semver::Version::parse(&resolved.version).is_ok());
            assert_ne!(resolved.version, insight.declared.raw);
            let span = resolved.span.expect("lock span");
            assert_eq!(
                &lock[span.byte_start as usize..span.byte_end as usize],
                format!("\"{}\"", resolved.version)
            );
            assert_eq!(insight.status, DependencyInsightStatus::Unknown);
        }
    }
}

#[test]
fn renamed_dependency_package_key_resolves_to_real_crate_name() {
    let insights = analyze(MANIFEST, Some(LOCK)).expect("parse renamed dependency");
    populated(MANIFEST, &insights);
    let renamed =
        insights.iter().find(|insight| insight.declared.raw == "2").expect("renamed dependency");
    assert_eq!(renamed.identity.name, "syn");
    assert_eq!(renamed.identity.alias_of.as_deref(), Some("syn"));
    assert_eq!(renamed.resolved.as_ref().expect("resolved").version, "2.0.100");
}

#[test]
fn workspace_dependency_inheritance_resolves_from_workspace_root() {
    let insights = dependency_insights::revision::analyze(
        &std::collections::BTreeMap::from([
            ("Cargo.toml".to_owned(), WORKSPACE.as_bytes().to_vec()),
            ("crates/member/Cargo.toml".to_owned(), MEMBER.as_bytes().to_vec()),
            ("Cargo.lock".to_owned(), LOCK.as_bytes().to_vec()),
        ]),
        &[shared_types::dependency_insights::Ecosystem::CratesIo],
    )
    .and_then(dependency_insights::revision::reject_notices)
    .map(|rows| {
        rows.into_iter()
            .filter(|row| row.identity.manifest_path == "crates/member/Cargo.toml")
            .collect::<Vec<_>>()
    })
    .expect("inherited dependencies");
    populated(MEMBER, &insights);
    let public = insights
        .iter()
        .find(|insight| insight.identity.name == "serde")
        .expect("inherited public dependency");
    assert_eq!(public.declared.kind, ConstraintKind::Inherited);
    assert_eq!(public.resolved.as_ref().expect("resolved").version, "1.0.219");
    let span = public.declared.span.expect("member span");
    assert!(MEMBER[span.byte_start as usize..span.byte_end as usize].contains("workspace = true"));
    let private = insights
        .iter()
        .find(|insight| insight.identity.name == "private")
        .expect("inherited private dependency");
    assert_eq!(private.identity.source, PackageSource::PrivateRegistry);
    assert_eq!(private.resolution_state, ResolutionState::UnsupportedSource);
}

#[test]
fn virtual_workspace_globs_resolve_members_and_exclude_matching_directories() {
    for pattern in ["crates/*", "crates/foo-imp?", "crates/foo-imp[l]"] {
        let workspace = format!(
            "[workspace]\nmembers = ['{pattern}']\nexclude = ['crates/detached']\n\n[workspace.dependencies]\nserde = '^1.0'\norphan = '^2.0'\n"
        );
        let documents = std::collections::BTreeMap::from([
            ("Cargo.toml".to_owned(), workspace.into_bytes()),
            ("Cargo.lock".to_owned(), VIRTUAL_WORKSPACE_LOCK.as_bytes().to_vec()),
            ("crates/foo-impl/Cargo.toml".to_owned(), FOO_IMPL.as_bytes().to_vec()),
            (
                "crates/detached/Cargo.toml".to_owned(),
                b"[package]\nname = 'detached'\nversion = '0.1.0'\n".to_vec(),
            ),
            (
                "crates/nested/detached/Cargo.toml".to_owned(),
                b"[package]\nname = 'detached'\nversion = '0.1.0'\n".to_vec(),
            ),
        ]);
        let rows = dependency_insights::revision::analyze(
            &documents,
            &[shared_types::dependency_insights::Ecosystem::CratesIo],
        )
        .map(|(rows, _)| rows)
        .expect("workspace glob resolution");
        assert_virtual_workspace_rows(&rows, VIRTUAL_MEMBER_DEPENDENCY_COUNT);
        let serde = rows
            .iter()
            .find(|row| row.identity.name == "serde" && row.identity.manifest_path == "Cargo.toml")
            .expect("workspace serde row");
        assert_eq!(serde.resolution_state, ResolutionState::Resolved, "{pattern}");
        let orphan = rows.iter().find(|row| row.identity.name == "orphan").expect("orphan row");
        assert_eq!(orphan.resolution_state, ResolutionState::Unresolved, "{pattern}");
    }
}

#[test]
fn virtual_workspace_ignores_same_name_non_member_path_package() {
    let lock = format!(
        "{VIRTUAL_WORKSPACE_LOCK}\n[[package]]\nname = 'foo'\nversion = '0.2.0'\ndependencies = ['orphan 2.0.0']\n"
    );
    let rows = analyze_virtual_workspace(&lock).expect("same-name non-member lock package");
    assert_virtual_workspace_rows(&rows, VIRTUAL_MEMBER_DEPENDENCY_COUNT);
    let serde = rows
        .iter()
        .find(|row| row.identity.name == "serde" && row.identity.manifest_path == "Cargo.toml")
        .expect("workspace serde row");
    assert_eq!(serde.resolution_state, ResolutionState::Resolved);
    let orphan = rows.iter().find(|row| row.identity.name == "orphan").expect("orphan row");
    assert_eq!(orphan.resolution_state, ResolutionState::Unresolved);
}

#[test]
fn git_and_path_dependencies_yield_unsupported_source_uncertainty() {
    let manifest = "[dependencies]\ngit_dep = { git = 'https://example.invalid/repo' }\nlocal_dep = { path = '../local' }\nprivate_dep = { version = '1', registry = 'private' }\n";
    let insights = analyze(manifest, None).expect("non-public declarations");
    populated(manifest, &insights);
    for insight in &insights {
        assert_eq!(insight.resolution_state, ResolutionState::UnsupportedSource);
        assert_eq!(insight.status, DependencyInsightStatus::Unsupported);
        assert!(insight.resolved.is_none());
        assert!(TransmittablePackageName::try_from_identity(&insight.identity).is_err());
    }
    assert!(insights.iter().any(|insight| insight.identity.source == PackageSource::Git));
    assert!(insights.iter().any(|insight| insight.identity.source == PackageSource::Path));
    assert!(
        insights.iter().any(|insight| insight.identity.source == PackageSource::PrivateRegistry)
    );
    for (name, expected) in [
        ("git_dep", "{ git = 'https://example.invalid/repo' }"),
        ("local_dep", "{ path = '../local' }"),
        ("private_dep", "'1'"),
    ] {
        let insight = insights
            .iter()
            .find(|insight| insight.identity.name == name)
            .expect("dependency fixture entry");
        let span = insight.declared.span.as_ref().expect("constraint span");
        assert_eq!(&manifest[span.byte_start as usize..span.byte_end as usize], expected);
    }
}

#[test]
fn missing_cargo_lock_yields_unresolved_not_manifest_range() {
    let insights = analyze(MANIFEST, None).expect("manifest without lock");
    populated(MANIFEST, &insights);
    for insight in insights {
        assert_eq!(insight.resolution_state, ResolutionState::LockfileMissing);
        assert!(insight.resolved.is_none());
        assert_eq!(insight.status, DependencyInsightStatus::Unknown);
    }
}

#[test]
fn malformed_cargo_lock_yields_typed_parse_rejection() {
    let error = analyze(MANIFEST, Some("[[package]\nname =")).expect_err("malformed lock");
    assert!(matches!(
        error,
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::ManifestParseFailed { .. }
        }
    ));
}

#[test]
fn two_major_versions_of_one_crate_are_both_reported() {
    let insights = analyze(MANIFEST, Some(LOCK)).expect("multiple versions");
    populated(MANIFEST, &insights);
    let versions: Vec<_> = insights
        .iter()
        .filter(|insight| insight.identity.name == "syn")
        .map(|insight| insight.resolved.as_ref().expect("resolved").version.as_str())
        .collect();
    assert_eq!(versions.len(), 2);
    assert!(versions.contains(&"1.0.109"));
    assert!(versions.contains(&"2.0.100"));
    let broad = "[package]\nname = 'demo'\nversion = '0.1.0'\n[dependencies]\nsyn = '*'\n";
    let insights = analyze(broad, Some(LOCK)).expect("all matching versions");
    populated(broad, &insights);
    assert_eq!(insights.len(), versions.len());
}

#[test]
fn cargo_direct_resolution_excludes_transitive_version_in_same_range() {
    let manifest = "[package]\nname = 'demo'\nversion = '0.1.0'\n[dependencies]\nshared = '^1'\ntransitive = { path = '../transitive' }\n";
    let lock = "version = 4\n[[package]]\nname = 'demo'\nversion = '0.1.0'\ndependencies = ['shared 1.0.0', 'transitive']\n[[package]]\nname = 'shared'\nversion = '1.0.0'\nsource = 'registry+https://github.com/rust-lang/crates.io-index'\n[[package]]\nname = 'shared'\nversion = '1.1.0'\nsource = 'registry+https://github.com/rust-lang/crates.io-index'\n[[package]]\nname = 'transitive'\nversion = '0.1.0'\ndependencies = ['shared 1.1.0']\n";
    let insights = analyze(manifest, Some(lock)).expect("direct lockfile edge");
    populated(manifest, &insights);
    let direct: Vec<_> = insights.iter().filter(|row| row.identity.name == "shared").collect();
    assert_eq!(direct.len(), 1);
    assert_eq!(direct[0].resolution_state, ResolutionState::Resolved);
    assert_eq!(direct[0].resolved.as_ref().expect("direct version").version, "1.0.0");
}

#[test]
fn cargo_private_lock_sources_cannot_be_transmitted() {
    for source in [
        "registry+https://private.invalid/index",
        "sparse+https://private.invalid/",
        "git+https://example.invalid/project#abcdef",
        "registry+https://github.com/rust-lang/crates.io-index.evil",
    ] {
        let lock = LOCK.replace("registry+https://github.com/rust-lang/crates.io-index", source);
        let insights = analyze(MANIFEST, Some(&lock)).expect("private lock sources");
        populated(MANIFEST, &insights);
        for insight in insights {
            assert_eq!(insight.resolution_state, ResolutionState::UnsupportedSource);
            assert!(TransmittablePackageName::try_from_identity(&insight.identity).is_err());
        }
    }
}

#[test]
fn cargo_rejects_size_depth_paths_and_invalid_inheritance() {
    let oversized = " ".repeat(MAX_CARGO_DOCUMENT_BYTES + 1);
    let deep = format!(
        "value = {}0{}",
        "[".repeat(MAX_CARGO_TOML_DEPTH + 1),
        "]".repeat(MAX_CARGO_TOML_DEPTH + 1)
    );
    for manifest in [
        &oversized,
        &deep,
        "[dependencies]\nserde = { workspace = true }",
        "[dependencies]\nserde = { version = 1 }",
        "[dependencies]\nserde = { workspace = true, version = '1' }",
        "[dependencies]\nserde = { version = '1', features = [1] }",
    ] {
        analyze(manifest, None).expect_err("invalid manifest rejected");
    }
    dependency_insights::revision::analyze(
        &std::collections::BTreeMap::from([(
            "../Cargo.toml".to_owned(),
            MANIFEST.as_bytes().to_vec(),
        )]),
        &[shared_types::dependency_insights::Ecosystem::CratesIo],
    )
    .expect_err("traversal rejected");
}

#[test]
fn cargo_prerelease_versions_require_explicit_prerelease_constraints() {
    let lock = LOCK.replace("1.0.219", "1.0.219-alpha.1");
    let stable = "[package]\nname = 'demo'\nversion = '0.1.0'\n[dependencies]\nserde = '1'\n";
    let insights = analyze(stable, Some(&lock)).expect("stable requirement");
    populated(stable, &insights);
    assert_eq!(insights[0].resolution_state, ResolutionState::Unresolved);
    let prerelease =
        "[package]\nname = 'demo'\nversion = '0.1.0'\n[dependencies]\nserde = '=1.0.219-alpha.1'\n";
    let insights = analyze(prerelease, Some(&lock)).expect("prerelease requirement");
    populated(prerelease, &insights);
    assert_eq!(insights[0].resolution_state, ResolutionState::Resolved);
}
