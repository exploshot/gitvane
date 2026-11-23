use dependency_insights::cargo::{
    CargoAnalysisInput, CargoLockfile, MAX_CARGO_DOCUMENT_BYTES, MAX_CARGO_TOML_DEPTH,
    analyze_cargo,
};
use shared_errors::{DependencyInsightsRejection, Error};
use shared_types::dependency_insights::{
    ConstraintKind, DependencyInsight, DependencyInsightStatus, MAX_DEPENDENCY_NAME_BYTES,
    PackageSource, ResolutionState, TransmittablePackageName,
};

#[test]
fn dependency_name_length_has_one_typed_boundary() {
    let accepted = format!("[dependencies]\n{} = '1'\n", "a".repeat(MAX_DEPENDENCY_NAME_BYTES));
    assert!(analyze(&accepted, None).is_ok());
    let name = "a".repeat(MAX_DEPENDENCY_NAME_BYTES + 1);
    let rejected = format!("[dependencies]\n{name} = '1'\n");
    assert!(matches!(
        analyze(&rejected, None),
        Err(Error::DependencyInsights {
            reason: DependencyInsightsRejection::DependencyNameTooLong { length, limit }
        }) if length == name.len() && limit == MAX_DEPENDENCY_NAME_BYTES
    ));
}

const MANIFEST: &str = include_str!("fixtures/cargo/direct.toml");
const LOCK: &str = include_str!("fixtures/cargo/direct.lock");
const WORKSPACE: &str = include_str!("fixtures/cargo/workspace.toml");
const MEMBER: &str = include_str!("fixtures/cargo/member.toml");
const INHERITED_PACKAGE_VERSION: &str = include_str!("fixtures/cargo/inherited_member.toml");
const ROOT_WORKSPACE: &str = include_str!("fixtures/cargo/inherited_workspace.toml");
const VIRTUAL_WORKSPACE: &str = include_str!("fixtures/cargo/virtual_workspace.toml");
const VIRTUAL_WORKSPACE_LOCK: &str = include_str!("fixtures/cargo/virtual_workspace.lock");
const FOO_IMPL: &str = include_str!("fixtures/cargo/foo_impl.toml");
const VIRTUAL_ROOT_DEPENDENCY_COUNT: usize = 2;
const VIRTUAL_MEMBER_DEPENDENCY_COUNT: usize = 1;

fn analyze(manifest: &str, lock: Option<&str>) -> shared_errors::Result<Vec<DependencyInsight>> {
    analyze_cargo(CargoAnalysisInput {
        manifest_path: "Cargo.toml",
        manifest_text: manifest,
        workspace_root: "",
        workspace_manifest: None,
        lockfile: lock.map(|text| CargoLockfile { path: "Cargo.lock", text }),
    })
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
    let insights = analyze_cargo(CargoAnalysisInput {
        manifest_path: "crates/member/Cargo.toml",
        manifest_text: MEMBER,
        workspace_root: "",
        workspace_manifest: Some(WORKSPACE),
        lockfile: Some(CargoLockfile { path: "Cargo.lock", text: LOCK }),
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
fn inherited_workspace_package_version_selects_the_matching_lockfile_root() {
    let member =
        "[package]\nname = 'member'\nversion.workspace = true\n\n[dependencies]\nserde = '1'\n";
    let workspace =
        "[workspace]\nmembers = ['crates/member']\n\n[workspace.package]\nversion = '0.2.0'\n";
    let lock = "version = 4\n\n[[package]]\nname = 'member'\nversion = '0.1.0'\ndependencies = ['serde']\n\n[[package]]\nname = 'member'\nversion = '0.2.0'\ndependencies = ['serde']\n\n[[package]]\nname = 'serde'\nversion = '1.0.219'\nsource = 'registry+https://github.com/rust-lang/crates.io-index'\n";
    let insights = analyze_cargo(CargoAnalysisInput {
        manifest_path: "crates/member/Cargo.toml",
        manifest_text: member,
        workspace_root: "",
        workspace_manifest: Some(workspace),
        lockfile: Some(CargoLockfile { path: "Cargo.lock", text: lock }),
    })
    .expect("inherited workspace package version");
    assert_eq!(insights.len(), 1);
    assert_eq!(insights[0].resolution_state, ResolutionState::Resolved);
    assert_eq!(insights[0].resolved.as_ref().expect("lockfile match").version, "1.0.219");
}

#[test]
fn virtual_workspace_ignores_non_member_path_package_edges() {
    let insights = analyze_virtual_workspace(VIRTUAL_WORKSPACE_LOCK)
        .expect("virtual workspace dependency resolution");
    assert_virtual_workspace_rows(&insights, VIRTUAL_MEMBER_DEPENDENCY_COUNT);
    let serde = insights
        .iter()
        .find(|insight| {
            insight.identity.name == "serde" && insight.identity.manifest_path == "Cargo.toml"
        })
        .expect("workspace serde");
    assert_eq!(serde.resolution_state, ResolutionState::Resolved);
    assert_eq!(serde.resolved.as_ref().expect("member lock edge").version, "1.0.219");
    let orphan = insights.iter().find(|insight| insight.identity.name == "orphan").expect("orphan");
    assert_eq!(orphan.resolution_state, ResolutionState::Unresolved);
    assert!(orphan.resolved.is_none());
}

#[test]
fn virtual_workspace_ignores_member_edges_without_workspace_inheritance() {
    for (declaration, member_count) in [
        ("", 0),
        ("[dependencies]\nserde = '^1.0'\n", VIRTUAL_MEMBER_DEPENDENCY_COUNT),
        ("[dependencies]\norphan = { workspace = true }\n", VIRTUAL_MEMBER_DEPENDENCY_COUNT),
    ] {
        let member = format!("[package]\nname = 'foo'\nversion = '0.1.0'\n\n{declaration}");
        let documents = std::collections::BTreeMap::from([
            ("Cargo.toml".to_owned(), VIRTUAL_WORKSPACE.as_bytes().to_vec()),
            ("Cargo.lock".to_owned(), VIRTUAL_WORKSPACE_LOCK.as_bytes().to_vec()),
            ("crates/foo-impl/Cargo.toml".to_owned(), member.into_bytes()),
        ]);
        let rows = dependency_insights::revision::analyze(
            &documents,
            &[shared_types::dependency_insights::Ecosystem::CratesIo],
        )
        .map(|(rows, _)| rows)
        .expect("workspace without serde inheritance");
        assert_virtual_workspace_rows(&rows, member_count);
        let serde = rows
            .iter()
            .find(|row| row.identity.name == "serde" && row.identity.manifest_path == "Cargo.toml")
            .expect("workspace serde row");
        assert_eq!(serde.resolution_state, ResolutionState::Unresolved);
        assert!(serde.resolved.is_none());
    }
}

#[test]
fn virtual_workspace_bounds_member_pattern_count_before_glob_matching() {
    let patterns = vec!["'crates/*'"; dependency_insights::revision::MAX_REVISION_DOCUMENTS + 1];
    let workspace = format!(
        "[workspace]\nmembers = [{}]\n\n[workspace.dependencies]\nserde = '^1.0'\n",
        patterns.join(", ")
    );
    let documents = std::collections::BTreeMap::from([
        ("Cargo.toml".to_owned(), workspace.into_bytes()),
        ("Cargo.lock".to_owned(), VIRTUAL_WORKSPACE_LOCK.as_bytes().to_vec()),
        ("crates/foo-impl/Cargo.toml".to_owned(), FOO_IMPL.as_bytes().to_vec()),
    ]);
    let rows = dependency_insights::revision::analyze(
        &documents,
        &[shared_types::dependency_insights::Ecosystem::CratesIo],
    )
    .map(|(rows, _)| rows)
    .expect("bounded member patterns");
    assert!(!rows.is_empty());
    let serde = rows.iter().find(|row| row.identity.name == "serde").expect("serde row");
    assert_eq!(serde.resolution_state, ResolutionState::Unresolved);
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
fn virtual_workspace_dependency_without_member_lock_edge_is_unresolved() {
    let lock =
        VIRTUAL_WORKSPACE_LOCK.replace("dependencies = [\"serde 1.0.219\"]", "dependencies = []");
    let insights =
        analyze_virtual_workspace(&lock).expect("virtual workspace without a dependency edge");
    assert_virtual_workspace_rows(&insights, VIRTUAL_MEMBER_DEPENDENCY_COUNT);
    assert!(insights.iter().all(|insight| insight.resolution_state == ResolutionState::Unresolved));
    assert!(insights.iter().all(|insight| insight.resolved.is_none()));
}

#[test]
fn virtual_workspace_resolves_member_with_package_name_different_from_path() {
    let rows = analyze_virtual_workspace(VIRTUAL_WORKSPACE_LOCK).expect("renamed workspace member");
    assert_virtual_workspace_rows(&rows, VIRTUAL_MEMBER_DEPENDENCY_COUNT);
    let serde = rows
        .iter()
        .find(|row| row.identity.name == "serde" && row.identity.manifest_path == "Cargo.toml")
        .expect("workspace serde row");
    assert_eq!(serde.resolution_state, ResolutionState::Resolved);
    assert_eq!(serde.resolved.as_ref().expect("member edge").version, "1.0.219");
    let member = rows
        .iter()
        .find(|row| row.identity.manifest_path == "crates/foo-impl/Cargo.toml")
        .expect("member serde row");
    assert_eq!(member.identity.name, "serde");
    assert_eq!(member.resolution_state, ResolutionState::Resolved);
    assert_eq!(member.resolved.as_ref().expect("member lock edge").version, "1.0.219");
}

#[test]
fn virtual_workspace_with_missing_member_manifest_is_unresolved() {
    let documents = std::collections::BTreeMap::from([
        ("Cargo.toml".to_owned(), VIRTUAL_WORKSPACE.as_bytes().to_vec()),
        ("Cargo.lock".to_owned(), VIRTUAL_WORKSPACE_LOCK.as_bytes().to_vec()),
    ]);
    let rows = dependency_insights::revision::analyze(
        &documents,
        &[shared_types::dependency_insights::Ecosystem::CratesIo],
    )
    .map(|(rows, _)| rows)
    .expect("missing member manifest");
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.resolution_state == ResolutionState::Unresolved));
}

#[test]
fn virtual_workspace_with_unreadable_member_manifest_is_unresolved() {
    let documents = std::collections::BTreeMap::from([
        ("Cargo.toml".to_owned(), VIRTUAL_WORKSPACE.as_bytes().to_vec()),
        ("Cargo.lock".to_owned(), VIRTUAL_WORKSPACE_LOCK.as_bytes().to_vec()),
        ("crates/foo-impl/Cargo.toml".to_owned(), vec![0xff]),
    ]);
    let rows = dependency_insights::revision::analyze(
        &documents,
        &[shared_types::dependency_insights::Ecosystem::CratesIo],
    )
    .map(|(rows, _)| rows)
    .expect("unreadable member manifest");
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.resolution_state == ResolutionState::Unresolved));
}

#[test]
fn package_version_inheritance_preserves_dependency_insights() {
    let fixture = toml_edit::ImDocument::parse(INHERITED_PACKAGE_VERSION).expect("valid fixture");
    let expected_count: usize = ["dependencies", "dev-dependencies", "build-dependencies"]
        .into_iter()
        .filter_map(|name| fixture.get(name))
        .map(|table| table.as_table_like().expect("fixture dependency table").len())
        .sum();
    assert!(expected_count > 0);
    let insights = analyze_cargo(CargoAnalysisInput {
        manifest_path: "crates/member/Cargo.toml",
        manifest_text: INHERITED_PACKAGE_VERSION,
        workspace_root: "",
        workspace_manifest: Some(ROOT_WORKSPACE),
        lockfile: None,
    })
    .expect("inherited package version");
    populated(INHERITED_PACKAGE_VERSION, &insights);
    assert_eq!(insights.len(), expected_count);
    assert!(insights.iter().any(|insight| insight.identity.name == "serde"));
}

#[test]
fn workspace_root_emits_plain_and_inline_dependency_declarations_with_spans() {
    let manifest = "[workspace]\nmembers = ['crates/app']\n\n[workspace.dependencies]\nunicode-width = '0.2'\nclap = { version = '4.5', features = ['derive'] }\n";
    let insights = analyze(manifest, None).expect("workspace dependencies");
    assert_eq!(insights.len(), 2);
    let unicode_width = insights
        .iter()
        .find(|insight| insight.identity.name == "unicode-width")
        .expect("plain workspace dependency");
    assert_eq!(unicode_width.declared.raw, "0.2");
    let unicode_span = unicode_width.declared.span.expect("plain dependency span");
    assert_eq!(
        &manifest[unicode_span.byte_start as usize..unicode_span.byte_end as usize],
        "'0.2'"
    );
    let clap = insights
        .iter()
        .find(|insight| insight.identity.name == "clap")
        .expect("inline workspace dependency");
    assert_eq!(clap.declared.raw, "4.5");
    let clap_span = clap.declared.span.expect("inline dependency span");
    assert_eq!(&manifest[clap_span.byte_start as usize..clap_span.byte_end as usize], "'4.5'");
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
fn unspanned_version_item_reaches_dependency_validation() {
    let manifest = "[dependencies]\nbroken.version.major = '1'\n";
    let error = analyze(manifest, None).expect_err("version must be a string");
    assert!(matches!(
        error,
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::ManifestParseFailed { manifest, detail }
        } if manifest == "Cargo.toml" && detail == "dependency field has an invalid type or exceeds its limit"
    ));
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
            reason: DependencyInsightsRejection::LockfileParseFailed { .. }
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
fn cargo_direct_resolution_selects_the_manifest_package_version() {
    let manifest = "[package]\nname = 'demo'\nversion = '2.0.0'\n[dependencies]\nshared = '^1'\n";
    let lock = "version = 4\n[[package]]\nname = 'demo'\nversion = '1.0.0'\ndependencies = ['shared 1.0.0']\n[[package]]\nname = 'demo'\nversion = '2.0.0'\ndependencies = ['shared 1.1.0']\n[[package]]\nname = 'shared'\nversion = '1.0.0'\nsource = 'registry+https://github.com/rust-lang/crates.io-index'\n[[package]]\nname = 'shared'\nversion = '1.1.0'\nsource = 'registry+https://github.com/rust-lang/crates.io-index'\n";
    let insights = analyze(manifest, Some(lock)).expect("manifest package identity");
    populated(manifest, &insights);
    assert_eq!(insights.len(), 1);
    assert_eq!(insights[0].resolution_state, ResolutionState::Resolved);
    assert_eq!(insights[0].resolved.as_ref().expect("direct version").version, "1.1.0");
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
fn cargo_rejects_invalid_structure_versions_and_duplicate_packages() {
    for lock in [
        LOCK.replacen("version = 4", "version = 5", 1),
        LOCK.replacen("version = 4", "version = 0", 1),
        format!(
            "{LOCK}\n[[package]]\nname = 'syn'\nversion = '2.0.100'\nsource = 'registry+https://github.com/rust-lang/crates.io-index'\n"
        ),
        "version = 4\n".to_owned(),
        LOCK.replacen("1.0.219", "not-a-version", 1),
    ] {
        let error = analyze(MANIFEST, Some(&lock)).expect_err("invalid lock");
        assert!(matches!(
            error,
            Error::DependencyInsights {
                reason: DependencyInsightsRejection::LockfileParseFailed { .. }
            }
        ));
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
    analyze_cargo(CargoAnalysisInput {
        manifest_path: "../Cargo.toml",
        manifest_text: MANIFEST,
        workspace_root: "",
        workspace_manifest: None,
        lockfile: None,
    })
    .expect_err("traversal rejected");
}

#[test]
fn cargo_unmatched_lock_versions_remain_unknown() {
    let manifest = "[dependencies]\nserde = '999'\n";
    let insights = analyze(manifest, Some(LOCK)).expect("unmatched constraint");
    populated(manifest, &insights);
    for insight in insights {
        assert_eq!(insight.resolution_state, ResolutionState::Unresolved);
        assert_eq!(insight.status, DependencyInsightStatus::Unknown);
        assert!(insight.resolved.is_none());
    }
}

#[test]
fn cargo_spans_support_quoted_keys_tables_and_multiline_values() {
    let manifest = "[package]\nname = 'demo'\ndescription = 'é漢字'\n\n[dependencies]\n'serde' = '''1'''\n\n[dependencies.syn]\nversion = '2'\nfeatures = ['full']\n";
    let insights = analyze(manifest, Some(LOCK)).expect("spanned TOML forms");
    populated(manifest, &insights);
    for insight in insights {
        let span = insight.declared.span.expect("valid span");
        let token = &manifest[span.byte_start as usize..span.byte_end as usize];
        assert!(token.contains(&insight.declared.raw));
        assert_eq!(insight.resolution_state, ResolutionState::Resolved);
    }
}

#[test]
fn cargo_local_lock_package_is_unsupported_and_sparse_public_is_resolved() {
    let local_lock =
        LOCK.replace("source = \"registry+https://github.com/rust-lang/crates.io-index\"", "");
    let insights = analyze(MANIFEST, Some(&local_lock)).expect("path lock identities");
    populated(MANIFEST, &insights);
    for insight in insights {
        assert_eq!(insight.identity.source, PackageSource::Path);
        assert_eq!(insight.resolution_state, ResolutionState::UnsupportedSource);
    }
    let sparse_lock = LOCK.replace(
        "registry+https://github.com/rust-lang/crates.io-index",
        "sparse+https://index.crates.io/",
    );
    let insights = analyze(MANIFEST, Some(&sparse_lock)).expect("public sparse index");
    populated(MANIFEST, &insights);
    for insight in insights {
        assert_eq!(insight.identity.source, PackageSource::Registry);
        assert_eq!(insight.resolution_state, ResolutionState::Resolved);
    }
}

#[test]
fn cargo_dependency_count_budget_rejects_excess_declarations() {
    let manifest = format!(
        "[dependencies]\n{}",
        (0..=shared_types::dependency_insights::MAX_DEPENDENCY_INSIGHTS)
            .map(|index| format!("dep_{index} = '1'\n"))
            .collect::<String>()
    );
    let parsed: toml::Value = toml::from_str(&manifest).expect("valid generated fixture");
    assert!(
        parsed["dependencies"].as_table().expect("dependencies").len()
            > shared_types::dependency_insights::MAX_DEPENDENCY_INSIGHTS
    );
    let error = analyze(&manifest, None).expect_err("dependency count rejected");
    assert!(matches!(
        error,
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::ManifestParseFailed { .. }
        }
    ));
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

#[test]
fn cargo_dotted_inline_and_full_dependency_tables_preserve_spans_and_inheritance() {
    const MIN_ANALYZED_DECLARATIONS: usize = 36;
    const EXPECTED_DECLARATIONS_PER_MANIFEST: usize = 1;
    const FIRST_SOURCE_POSITION: usize = 1;
    const PREFIX: &str = "[package]\nname = 'demo'\ndescription = 'é漢字'\n";
    const VERSION_FIELD: &str = "version = '1'";
    const WORKSPACE_FIELD: &str = "workspace = true";
    let mut analyzed = 0;
    for section in [
        "dependencies",
        "dev-dependencies",
        "build-dependencies",
        "target.'cfg(unix)'.dependencies",
        "target.'cfg(unix)'.dev-dependencies",
        "target.'cfg(unix)'.build-dependencies",
    ] {
        for inherited in [false, true] {
            let field = if inherited { WORKSPACE_FIELD } else { VERSION_FIELD };
            let forms = [
                (
                    format!("[{section}]\nserde.{field}\n"),
                    format!("[workspace.dependencies]\nserde.{VERSION_FIELD}\n"),
                ),
                (
                    format!("[{section}]\nserde = {{ {field} }}\n"),
                    format!("[workspace.dependencies]\nserde = {{ {VERSION_FIELD} }}\n"),
                ),
                (
                    format!("[{section}.serde]\n{field}\n"),
                    format!("[workspace.dependencies.serde]\n{VERSION_FIELD}\n"),
                ),
            ];
            for (declaration, workspace) in forms {
                let manifest = format!("{PREFIX}{declaration}");
                let insights = analyze_cargo(CargoAnalysisInput {
                    manifest_path: "member/Cargo.toml",
                    manifest_text: &manifest,
                    workspace_root: "",
                    workspace_manifest: inherited.then_some(workspace.as_str()),
                    lockfile: None,
                })
                .expect("all Cargo dependency table forms are valid");
                assert!(!insights.is_empty(), "{manifest}");
                assert_eq!(insights.len(), EXPECTED_DECLARATIONS_PER_MANIFEST);
                for insight in insights {
                    analyzed += 1;
                    assert_eq!(insight.identity.name, "serde");
                    assert_eq!(insight.identity.source, PackageSource::Registry);
                    assert_eq!(insight.declared.raw, "1");
                    assert_eq!(
                        insight.declared.kind,
                        if inherited { ConstraintKind::Inherited } else { ConstraintKind::Caret }
                    );
                    assert_eq!(insight.resolution_state, ResolutionState::LockfileMissing);
                    assert_eq!(insight.status, DependencyInsightStatus::Unknown);
                    let span = insight.declared.span.expect("declaration span");
                    let start = span.byte_start as usize;
                    let end = span.byte_end as usize;
                    assert!(start >= PREFIX.len());
                    let token = manifest.get(start..end).expect("UTF-8 byte boundaries");
                    if inherited {
                        assert!(token.contains(field), "{token}");
                    } else {
                        assert_eq!(token, "'1'");
                    }
                    let line_start = manifest[..start]
                        .rfind('\n')
                        .map_or(0, |index| index + FIRST_SOURCE_POSITION);
                    assert_eq!(span.column as usize, start - line_start + FIRST_SOURCE_POSITION);
                    assert_eq!(
                        span.line as usize,
                        manifest[..start].bytes().filter(|byte| *byte == b'\n').count()
                            + FIRST_SOURCE_POSITION
                    );
                }
            }
        }
    }
    assert!(analyzed >= MIN_ANALYZED_DECLARATIONS);
}

#[test]
fn revision_workspace_and_member_anchors_point_into_their_own_manifests() {
    const ROOT_PATH: &str = "Cargo.toml";
    const MEMBER_PATH: &str = "crates/member/Cargo.toml";
    const MINIMUM_WORKSPACE_INSIGHTS: usize = 4;
    let documents = std::collections::BTreeMap::from([
        (ROOT_PATH.to_owned(), WORKSPACE.as_bytes().to_vec()),
        (MEMBER_PATH.to_owned(), MEMBER.as_bytes().to_vec()),
        ("Cargo.lock".to_owned(), LOCK.as_bytes().to_vec()),
    ]);
    let rows =
        dependency_insights::revision::analyze(&documents, &[shared_types::Ecosystem::CratesIo])
            .map(|(rows, _)| rows)
            .expect("workspace revision");
    assert!(rows.len() >= MINIMUM_WORKSPACE_INSIGHTS);
    let root = rows
        .iter()
        .find(|row| row.identity.manifest_path == ROOT_PATH && row.identity.name == "serde")
        .expect("workspace declaration");
    let member = rows
        .iter()
        .find(|row| row.identity.manifest_path == MEMBER_PATH && row.identity.name == "serde")
        .expect("inherited declaration");
    assert_eq!(root.declared.raw, member.declared.raw);
    assert_eq!(member.declared.kind, ConstraintKind::Inherited);
    let root_span = root.declared.span.expect("root span");
    let member_span = member.declared.span.expect("member span");
    assert_eq!(&WORKSPACE[root_span.byte_start as usize..root_span.byte_end as usize], "\"1\"");
    assert_eq!(
        &MEMBER[member_span.byte_start as usize..member_span.byte_end as usize],
        "{ workspace = true, features = [\"alloc\"], optional = true }"
    );
    for row in &rows {
        let text =
            std::str::from_utf8(documents.get(&row.identity.manifest_path).expect("own document"))
                .expect("UTF-8 fixture");
        let span = row.declared.span.expect("declaration span");
        let prefix = &text[..span.byte_start as usize];
        assert_eq!(span.line as usize, prefix.bytes().filter(|byte| *byte == b'\n').count() + 1);
        assert_eq!(
            span.column as usize,
            prefix.len() - prefix.rfind('\n').map_or(0, |offset| offset + 1) + 1
        );
    }
}
