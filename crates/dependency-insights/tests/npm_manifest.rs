use dependency_insights::npm::{
    MAX_NPM_DOCUMENT_BYTES, MAX_NPM_DOCUMENT_DEPTH, MAX_NPM_DOCUMENT_NODES, MAX_NPM_YAML_DOCUMENTS,
    NpmLockfile, RegistryContext, RegistryProvenance, parse_manifest,
};
use dependency_insights::selection::select;
use shared_errors::{DependencyInsightsRejection, Error};
use shared_types::dependency_insights::{
    ConstraintKind, DependencyInsight, DependencyInsightSelector, DependencyInsightStatus,
    MAX_DEPENDENCY_NAME_BYTES, PackageSource, ResolutionState, TransmittablePackageName,
};

const MANIFEST: &str = r#"{
  "description": "Unicode λ and misleading dependencies text",
  "dependencies": {"react": "^18.0.0", "@scope/widgets": "~2.0.0"},
  "devDependencies": {"tool": "3.0.0"},
  "optionalDependencies": {"platform": "*"}
}"#;
const PNPM: &str = "lockfileVersion: '9.0'\nimporters:\n  .:\n    dependencies:\n      react:\n        specifier: ^18.0.0\n        version: 18.3.1(peer@1.0.0)\n      '@scope/widgets':\n        specifier: ~2.0.0\n        version: 2.0.7\n    devDependencies:\n      tool:\n        specifier: 3.0.0\n        version: 3.0.0\n    optionalDependencies:\n      platform:\n        specifier: '*'\n        version: 4.0.1\n";

const PNPM_ENVIRONMENT_DOCUMENT: &str = "lockfileVersion: '9.0'\nimporters:\n  .:\n    configDependencies:\n      env-tool:\n        specifier: 1.0.0\n        version: 1.0.0\npackages:\n  env-tool@1.0.0:\n    resolution: {integrity: sha512-env}\nsnapshots:\n  env-tool@1.0.0: {}\n";
const PNPM_PROJECT_SETTINGS: &str =
    "settings:\n  autoInstallPeers: true\n  excludeLinksFromLockfile: false\n";

fn pnpm_project_document() -> String {
    format!("{PNPM_PROJECT_SETTINGS}{PNPM}")
}

fn pnpm_stream(documents: &[String]) -> String {
    documents.iter().map(|document| format!("---\n{document}")).collect()
}

fn parse_rejected_lock(lock: &str) {
    let error = parse_manifest(
        "package.json",
        MANIFEST.as_bytes(),
        Some(NpmLockfile { path: "pnpm-lock.yaml", bytes: lock.as_bytes() }),
        &public_registry(),
    )
    .expect_err("rejected multi-document lock");
    assert!(matches!(
        error,
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::LockfileParseFailed { .. }
        }
    ));
}

fn public_registry() -> RegistryContext {
    RegistryContext { default: RegistryProvenance::PublicNpm, ..RegistryContext::default() }
}

fn parse(manifest: &str, lock: Option<&str>) -> Vec<DependencyInsight> {
    let lockfile = lock.map(|text| NpmLockfile { path: "pnpm-lock.yaml", bytes: text.as_bytes() });
    let rows = parse_manifest("package.json", manifest.as_bytes(), lockfile, &public_registry())
        .expect("valid fixture");
    assert_population(manifest, &rows);
    rows
}

fn assert_population(manifest: &str, rows: &[DependencyInsight]) {
    let manifest: serde_json::Value = serde_json::from_str(manifest).expect("manifest fixture");
    let count: usize = ["dependencies", "devDependencies", "optionalDependencies"]
        .iter()
        .filter_map(|section| manifest.get(section))
        .map(|section| section.as_object().expect("dependency object").len())
        .sum();
    assert!(count > 0);
    assert!(rows.len() >= count);
}

#[test]
fn package_json_direct_dependencies_carry_byte_spans() {
    let rows = parse(MANIFEST, None);
    for row in &rows {
        let span = row.declared.span.as_ref().expect("constraint span");
        let prefix = &MANIFEST.as_bytes()[..span.byte_start as usize];
        assert_eq!(span.line as usize, prefix.iter().filter(|byte| **byte == b'\n').count() + 1);
        assert_eq!(&MANIFEST[span.byte_start as usize..span.byte_end as usize], row.declared.raw);
        assert_eq!(row.status, DependencyInsightStatus::Unknown);
    }
    let escaped = r#"{"dependencies":{"re\u0061ct":"\u005e18.0.0"},"scripts":{"dependencies":{"react":"false"}}}"#;
    let rows = parse(escaped, None);
    let span = rows[0].declared.span.as_ref().expect("escaped string span");
    assert_eq!(&escaped[span.byte_start as usize..span.byte_end as usize], r"\u005e18.0.0");
    assert_eq!(rows[0].declared.raw, "^18.0.0");
}

#[test]
fn optional_dependencies_override_dependencies_without_duplicate_identity() {
    const LOCK: &str = "lockfileVersion: '9.0'\nimporters:\n  .:\n    optionalDependencies:\n      react:\n        version: 18.3.1\n";
    for dependency_specifier in ["^18.0.0", "^17.0.0"] {
        let manifest = format!(
            "{{\n  \"dependencies\": {{\"react\": \"{dependency_specifier}\"}},\n  \"optionalDependencies\": {{\"react\": \"^18.0.0\"}}\n}}"
        );
        let rows = parse_manifest(
            "package.json",
            manifest.as_bytes(),
            Some(NpmLockfile { path: "pnpm-lock.yaml", bytes: LOCK.as_bytes() }),
            &public_registry(),
        )
        .expect("overridden npm dependency");
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.identity.name, "react");
        assert_eq!(row.declared.raw, "^18.0.0");
        assert_eq!(row.resolution_state, ResolutionState::Resolved);
        assert_eq!(row.resolved.as_ref().expect("optional version").version, "18.3.1");
        let span = row.declared.span.as_ref().expect("optional span");
        assert_eq!(span.byte_start as usize, manifest.rfind("^18.0.0").expect("optional range"));
        let selector = DependencyInsightSelector {
            identity: row.identity.clone(),
            version: Some("18.3.1".to_owned()),
        };
        assert_eq!(select(rows.clone(), &selector).expect("unique selection"), *row);
    }
}

#[test]
fn pnpm_lock_resolves_exact_versions_for_direct_dependencies() {
    let rows = parse(MANIFEST, Some(PNPM));
    for row in &rows {
        assert_eq!(row.resolution_state, ResolutionState::Resolved);
        assert!(row.resolved.is_some());
        assert_eq!(row.status, DependencyInsightStatus::Unknown);
    }
    let react = rows.iter().find(|row| row.identity.name == "react").expect("react");
    assert_eq!(react.resolved.as_ref().expect("version").version, "18.3.1");
    for (version, body) in [
        ("5.4", "dependencies:\n  react: /react/18.3.1_peer@1.0.0\n"),
        (
            "6.0",
            "importers:\n  .:\n    dependencies:\n      react:\n        version: 18.3.1(peer@1.0.0)\n",
        ),
    ] {
        let lock = format!("lockfileVersion: {version}\n{body}");
        let rows = parse(r#"{"dependencies":{"react":"^18"}}"#, Some(&lock));
        assert_eq!(rows[0].resolved.as_ref().expect("legacy version").version, "18.3.1");
    }
}

#[test]
fn npm_alias_specifier_resolves_to_aliased_package_identity() {
    let manifest = r#"{"dependencies":{"compat":"npm:@scope/widgets@^2.0.0"}}"#;
    let lock = "lockfileVersion: '9.0'\nimporters:\n  .:\n    dependencies:\n      compat:\n        specifier: npm:@scope/widgets@^2.0.0\n        version: '@scope/widgets@2.1.0'\n";
    let rows = parse(manifest, Some(lock));
    assert_eq!(rows[0].identity.name, "@scope/widgets");
    assert_eq!(rows[0].identity.alias_of.as_deref(), Some("@scope/widgets"));
    assert_eq!(rows[0].resolved.as_ref().expect("alias version").version, "2.1.0");
    assert_eq!(
        TransmittablePackageName::try_from_identity(&rows[0].identity)
            .expect("public identity")
            .as_str(),
        "@scope/widgets"
    );
}

#[test]
fn workspace_package_json_resolves_against_pnpm_workspace_root() {
    let manifest = r#"{"dependencies":{"react":"^18.0.0","local":"workspace:*"}}"#;
    let lock = "lockfileVersion: '9.0'\nimporters:\n  .:\n    dependencies:\n      react:\n        version: 19.0.0\n  packages/ui:\n    dependencies:\n      react:\n        version: 18.3.1\n      local:\n        version: link:../local\n";
    let rows = parse_manifest(
        "frontend/packages/ui/package.json",
        manifest.as_bytes(),
        Some(NpmLockfile { path: "frontend/pnpm-lock.yaml", bytes: lock.as_bytes() }),
        &public_registry(),
    )
    .expect("workspace fixture");
    assert_population(manifest, &rows);
    for row in &rows {
        assert_eq!(row.identity.workspace_root, "frontend");
        assert_eq!(row.identity.manifest_path, "frontend/packages/ui/package.json");
    }
    let react = rows.iter().find(|row| row.identity.name == "react").expect("react");
    assert_eq!(react.resolved.as_ref().expect("workspace version").version, "18.3.1");
    let local = rows.iter().find(|row| row.identity.name == "local").expect("local");
    assert_eq!(local.identity.source, PackageSource::Path);
    assert_eq!(local.declared.kind, ConstraintKind::Workspace);
    assert_eq!(local.resolution_state, ResolutionState::UnsupportedSource);
}

#[test]
fn git_and_file_specifiers_yield_unsupported_source_uncertainty() {
    let manifest = r#"{"dependencies":{"git-package":"git+https://host/repo.git#abcdef","local":"file:../local","workspace":"workspace:*","shortcut":"owner/repo"}}"#;
    let rows = parse(manifest, None);
    for row in &rows {
        assert!(matches!(row.identity.source, PackageSource::Git | PackageSource::Path));
        assert_eq!(row.resolution_state, ResolutionState::UnsupportedSource);
        assert_eq!(row.status, DependencyInsightStatus::Unsupported);
        assert!(row.resolved.is_none());
        assert!(TransmittablePackageName::try_from_identity(&row.identity).is_err());
    }
}

#[test]
fn missing_pnpm_lock_yields_unresolved_not_manifest_range() {
    let rows = parse(MANIFEST, None);
    for row in &rows {
        assert_eq!(row.resolution_state, ResolutionState::LockfileMissing);
        assert!(row.resolved.is_none());
        assert!(!row.status.is_clear());
    }
}

#[test]
fn malformed_pnpm_lock_yields_typed_parse_rejection() {
    let cases = [
        "lockfileVersion: '9.0'\nimporters: [",
        "lockfileVersion: '99.0'\nimporters: {}",
        "lockfileVersion: '9.0'\nimporters: {}\nimporters: {}",
        "lockfileVersion: '9.0'\nimporters: []",
        "lockfileVersion: '9.0'\nimporters:\n  .:\n    dependencies:\n      react:\n        version: ^18.0.0",
        "lockfileVersion: '9.0'\nimporters: {}\n---\nother: document",
    ];
    let mut rejected = 0;
    for lock in cases {
        let error = parse_manifest(
            "package.json",
            MANIFEST.as_bytes(),
            Some(NpmLockfile { path: "pnpm-lock.yaml", bytes: lock.as_bytes() }),
            &public_registry(),
        )
        .expect_err("invalid YAML lock");
        assert!(matches!(
            error,
            Error::DependencyInsights {
                reason: DependencyInsightsRejection::LockfileParseFailed { .. }
            }
        ));
        rejected += 1;
    }
    assert!(rejected >= 5);
}

#[test]
fn two_document_pnpm_lock_reads_dependencies_from_the_project_document() {
    let environment = PNPM_ENVIRONMENT_DOCUMENT.to_owned();
    let project = pnpm_project_document();
    for documents in [[environment.clone(), project.clone()], [project, environment]] {
        let rows = parse(MANIFEST, Some(&pnpm_stream(&documents)));
        let baseline = parse(MANIFEST, Some(PNPM));
        assert!(rows.len() >= 4);
        let react = rows.iter().find(|row| row.identity.name == "react").expect("react row");
        assert_eq!(react.resolved.as_ref().expect("react version").version, "18.3.1");
        assert_eq!(rows.len(), baseline.len());
        for row in &rows {
            assert_eq!(row.resolution_state, ResolutionState::Resolved);
            let expected = baseline
                .iter()
                .find(|candidate| candidate.identity == row.identity)
                .expect("baseline row");
            assert_eq!(row.resolved, expected.resolved);
        }
    }
}

#[test]
fn multi_document_pnpm_lock_with_unexpected_shape_is_rejected() {
    let environment = PNPM_ENVIRONMENT_DOCUMENT.to_owned();
    let project = pnpm_project_document();
    let unexpected = "lockfileVersion: '9.0'\nimporters:\n  .:\n    dependencies:\n      react:\n        specifier: ^18.0.0\n        version: 17.0.0\n".to_owned();
    let cases = [
        vec![environment.clone(), project.clone(), unexpected.clone()],
        vec![environment.clone(), project.clone(), environment.clone()],
        vec![project.clone(), project.clone()],
        vec![environment.clone(), environment.clone()],
        vec![environment.clone(), unexpected.clone()],
        vec![environment.clone(), "other: document\n".to_owned()],
        vec![environment.clone(), "- list\n".to_owned()],
        vec![environment.clone(), String::new()],
    ];
    let mut rejected = 0;
    for documents in cases {
        parse_rejected_lock(&pnpm_stream(&documents));
        rejected += 1;
    }
    assert_eq!(rejected, 8);
}

#[test]
fn pnpm_lock_over_the_document_bound_is_rejected() {
    let environment = PNPM_ENVIRONMENT_DOCUMENT.to_owned();
    let mut documents = vec![environment, pnpm_project_document()];
    while documents.len() <= MAX_NPM_YAML_DOCUMENTS {
        documents.push(PNPM_ENVIRONMENT_DOCUMENT.to_owned());
    }
    assert_eq!(documents.len(), MAX_NPM_YAML_DOCUMENTS + 1);
    parse_rejected_lock(&pnpm_stream(&documents));
}

#[test]
fn duplicate_versions_of_one_package_are_all_reported() {
    let manifest = r#"{"dependencies":{"react":"^18","react-next":"npm:react@^19"}}"#;
    let lock = "lockfileVersion: '9.0'\nimporters:\n  .:\n    dependencies:\n      react:\n        version: 18.3.1\n      react-next:\n        version: react@19.0.0\n";
    let rows = parse(manifest, Some(lock));
    let versions: std::collections::BTreeSet<_> = rows
        .iter()
        .map(|row| {
            assert_eq!(row.identity.name, "react");
            row.resolved.as_ref().expect("exact version").version.as_str()
        })
        .collect();
    assert_eq!(versions, ["18.3.1", "19.0.0"].into_iter().collect());
}

#[test]
fn package_lock_versions_resolve_public_and_private_sources() {
    let manifest = r#"{"dependencies":{"react":"^18","secret":"^1"}}"#;
    let mut inspected = 0;
    for version in 1..=3 {
        let entries = if version == 1 {
            r#""dependencies":{"react":{"version":"18.3.1","resolved":"https://registry.npmjs.org/react/-/react-18.3.1.tgz"},"secret":{"version":"1.0.0","resolved":"https://private.example/secret.tgz"}}"#
        } else {
            r#""packages":{"":{"dependencies":{"react":"^18","secret":"^1"}},"node_modules/react":{"version":"18.3.1","resolved":"https://registry.npmjs.org/react/-/react-18.3.1.tgz"},"node_modules/secret":{"version":"1.0.0","resolved":"https://private.example/secret.tgz"}}"#
        };
        let lock = format!("{{\"lockfileVersion\":{version},{entries}}}");
        let rows = parse_manifest(
            "package.json",
            manifest.as_bytes(),
            Some(NpmLockfile { path: "package-lock.json", bytes: lock.as_bytes() }),
            &RegistryContext::default(),
        )
        .expect("npm lock fixture");
        assert_population(manifest, &rows);
        let public = rows.iter().find(|row| row.identity.name == "react").expect("public");
        assert_eq!(public.resolution_state, ResolutionState::Resolved);
        let private = rows.iter().find(|row| row.identity.name == "secret").expect("private");
        assert_eq!(private.identity.source, PackageSource::PrivateRegistry);
        assert_eq!(private.resolution_state, ResolutionState::UnsupportedSource);
        assert!(TransmittablePackageName::try_from_identity(&private.identity).is_err());
        inspected += rows.len();
    }
    assert!(inspected >= 6);
}

#[test]
fn incompatible_lockfile_versions_remain_unresolved() {
    let cases = [
        (
            r#"{"dependencies":{"react":"^2"}}"#,
            "package-lock.json",
            r#"{"lockfileVersion":1,"dependencies":{"react":{"version":"1.0.0"}}}"#,
        ),
        (
            r#"{"dependencies":{"react":"^2"}}"#,
            "package-lock.json",
            r#"{"lockfileVersion":3,"packages":{"node_modules/react":{"version":"1.0.0"}}}"#,
        ),
        (
            r#"{"dependencies":{"compat":"npm:react@^2"}}"#,
            "pnpm-lock.yaml",
            "lockfileVersion: '9.0'\nimporters:\n  .:\n    dependencies:\n      compat:\n        version: react@1.0.0\n",
        ),
        (
            r#"{"dependencies":{"react":"latest"}}"#,
            "package-lock.json",
            r#"{"lockfileVersion":3,"packages":{"node_modules/react":{"version":"1.0.0"}}}"#,
        ),
    ];
    for (manifest, path, lock) in cases {
        let rows = parse_manifest(
            "package.json",
            manifest.as_bytes(),
            Some(NpmLockfile { path, bytes: lock.as_bytes() }),
            &public_registry(),
        )
        .expect("valid lockfile fixture");
        assert_population(manifest, &rows);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].resolved.is_none());
        assert_eq!(rows[0].resolution_state, ResolutionState::Unresolved);
    }
}

#[test]
fn malformed_semver_range_is_a_typed_manifest_rejection() {
    let manifest = r#"{"dependencies":{"react":"^not-a-version"}}"#;
    let error = parse_manifest("package.json", manifest.as_bytes(), None, &public_registry())
        .expect_err("malformed semver range");
    assert!(matches!(
        error,
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::ManifestParseFailed { manifest, .. }
        } if manifest == "package.json"
    ));
}

#[test]
fn npm_range_alternatives_accept_compatible_lockfile_version() {
    let manifest = r#"{"dependencies":{"react":"^1 || ^2"}}"#;
    let lock = r#"{"lockfileVersion":3,"packages":{"node_modules/react":{"version":"2.1.0"}}}"#;
    let rows = parse_manifest(
        "package.json",
        manifest.as_bytes(),
        Some(NpmLockfile { path: "package-lock.json", bytes: lock.as_bytes() }),
        &public_registry(),
    )
    .expect("valid npm range fixture");
    assert_population(manifest, &rows);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].resolution_state, ResolutionState::Resolved);
    assert_eq!(rows[0].resolved.as_ref().expect("compatible version").version, "2.1.0");
}

#[test]
fn registry_context_never_assumes_unproven_public_provenance() {
    for registry in [
        RegistryContext::default(),
        RegistryContext { default: RegistryProvenance::Private, ..RegistryContext::default() },
    ] {
        let rows = parse_manifest(
            "package.json",
            MANIFEST.as_bytes(),
            Some(NpmLockfile { path: "pnpm-lock.yaml", bytes: PNPM.as_bytes() }),
            &registry,
        )
        .expect("unknown registry fixture");
        assert_population(MANIFEST, &rows);
        for row in &rows {
            assert_eq!(row.resolution_state, ResolutionState::UnsupportedSource);
            assert!(TransmittablePackageName::try_from_identity(&row.identity).is_err());
            assert!(!row.status.is_clear());
        }
    }
}

#[test]
fn pnpm_private_tarball_and_scoped_registry_are_not_transmittable() {
    let lock = format!(
        "{PNPM}packages:\n  react@18.3.1:\n    resolution:\n      tarball: https://private.example/react.tgz\n"
    );
    let mut registry = public_registry();
    registry.scopes.insert("@scope".to_owned(), RegistryProvenance::Private);
    let rows = parse_manifest(
        "package.json",
        MANIFEST.as_bytes(),
        Some(NpmLockfile { path: "pnpm-lock.yaml", bytes: lock.as_bytes() }),
        &registry,
    )
    .expect("private fixture");
    assert_population(MANIFEST, &rows);
    let private: Vec<_> =
        rows.iter().filter(|row| row.identity.source == PackageSource::PrivateRegistry).collect();
    assert!(private.len() >= 2);
    for row in private {
        assert!(TransmittablePackageName::try_from_identity(&row.identity).is_err());
        assert_eq!(row.resolution_state, ResolutionState::UnsupportedSource);
    }
}

#[test]
fn oversized_registry_scope_is_rejected_during_length_validation() {
    let scope = format!("@{}", "a".repeat(MAX_DEPENDENCY_NAME_BYTES));
    let mut registry = RegistryContext::default();
    registry.scopes.insert(scope.clone(), RegistryProvenance::Private);
    let error = parse_manifest("package.json", br#"{"dependencies":{}}"#, None, &registry)
        .expect_err("oversized registry scope");
    assert!(matches!(
        error,
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::DependencyNameTooLong { length, limit }
        } if length == scope.len().saturating_add("/scope-validation".len())
            && limit == MAX_DEPENDENCY_NAME_BYTES
    ));
}

#[test]
fn document_budgets_reject_oversize_depth_nodes_and_yaml_expansion() {
    let oversized = vec![b' '; MAX_NPM_DOCUMENT_BYTES + 1];
    let deep = format!(
        "{}null{}",
        "[".repeat(MAX_NPM_DOCUMENT_DEPTH + 1),
        "]".repeat(MAX_NPM_DOCUMENT_DEPTH + 1)
    );
    let broad = format!("[{}]", vec!["null"; MAX_NPM_DOCUMENT_NODES + 1].join(","));
    let mut rejected = 0;
    for bytes in [&oversized[..], deep.as_bytes(), broad.as_bytes()] {
        let error = parse_manifest("package.json", bytes, None, &public_registry())
            .expect_err("budget rejection");
        assert!(matches!(
            error,
            Error::DependencyInsights {
                reason: DependencyInsightsRejection::ManifestParseFailed { .. }
            }
        ));
        rejected += 1;
    }
    assert!(rejected >= 3);
    let yaml = format!(
        "lockfileVersion: '9.0'\nimporters: {{}}\nseed: &seed [a, b, c, d]\nexpanded: [{}]\n",
        vec!["*seed"; MAX_NPM_DOCUMENT_NODES].join(",")
    );
    let error = parse_manifest(
        "package.json",
        MANIFEST.as_bytes(),
        Some(NpmLockfile { path: "pnpm-lock.yaml", bytes: yaml.as_bytes() }),
        &public_registry(),
    )
    .expect_err("bounded alias expansion");
    assert!(matches!(
        error,
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::LockfileParseFailed { .. }
        }
    ));
}

#[test]
fn traversal_duplicate_keys_and_sibling_workspaces_are_rejected() {
    let mut rejected = 0;
    for path in [
        "../package.json",
        "/package.json",
        "folder/../package.json",
        "C:/package.json",
        "folder\\package.json",
    ] {
        assert!(parse_manifest(path, MANIFEST.as_bytes(), None, &public_registry()).is_err());
        rejected += 1;
    }
    assert!(rejected >= 5);
    assert!(
        parse_manifest(
            "package.json",
            br#"{"dependencies":{"react":"1.0.0","react":"2.0.0"}}"#,
            None,
            &public_registry()
        )
        .is_err()
    );
    assert!(
        parse_manifest(
            "frontend-other/package.json",
            MANIFEST.as_bytes(),
            Some(NpmLockfile { path: "frontend/pnpm-lock.yaml", bytes: PNPM.as_bytes() }),
            &public_registry()
        )
        .is_err()
    );
}

#[test]
fn npm_lock_alias_and_workspace_links_preserve_identity() {
    let manifest = r#"{"dependencies":{"compat":"npm:react@^18","local":"workspace:*"}}"#;
    let lock = br#"{"lockfileVersion":3,"packages":{"node_modules/compat":{"name":"react","version":"18.3.1","resolved":"https://registry.npmjs.org/react/-/react-18.3.1.tgz"},"node_modules/local":{"link":true,"resolved":"packages/local"}}}"#;
    let rows = parse_manifest(
        "packages/ui/package.json",
        manifest.as_bytes(),
        Some(NpmLockfile { path: "package-lock.json", bytes: lock }),
        &RegistryContext::default(),
    )
    .expect("npm workspace alias");
    assert_population(manifest, &rows);
    let alias = rows.iter().find(|row| row.identity.name == "react").expect("alias");
    assert_eq!(alias.resolved.as_ref().expect("alias version").version, "18.3.1");
    assert_eq!(alias.identity.alias_of.as_deref(), Some("react"));
    let local = rows.iter().find(|row| row.identity.name == "local").expect("local");
    assert_eq!(local.identity.source, PackageSource::Path);
    assert_eq!(local.resolution_state, ResolutionState::UnsupportedSource);
    let legacy =
        br#"{"lockfileVersion":1,"dependencies":{"compat":{"version":"npm:react@18.3.1"}}}"#;
    let manifest = r#"{"dependencies":{"compat":"npm:react@^18"}}"#;
    let rows = parse_manifest(
        "package.json",
        manifest.as_bytes(),
        Some(NpmLockfile { path: "npm-shrinkwrap.json", bytes: legacy }),
        &public_registry(),
    )
    .expect("shrinkwrap alias");
    assert_population(manifest, &rows);
    assert_eq!(rows[0].resolution_state, ResolutionState::Resolved);
    assert_eq!(rows[0].identity.name, "react");
}

#[test]
fn invalid_package_lock_and_invalid_manifests_are_typed_failures() {
    let mut rejected = 0;
    for lock in [
        r#"{"lockfileVersion":4,"packages":{}}"#,
        r#"{"lockfileVersion":3,"packages":[]}"#,
        r#"{"lockfileVersion":3,"packages":{"node_modules/react":{"version":"^18"}}}"#,
        r#"{"lockfileVersion":3,"packages":{"node_modules/react":{"version":"18.0.0","name":"wrong"}}}"#,
    ] {
        let error = parse_manifest(
            "package.json",
            MANIFEST.as_bytes(),
            Some(NpmLockfile { path: "package-lock.json", bytes: lock.as_bytes() }),
            &public_registry(),
        )
        .expect_err("invalid package lock");
        assert!(matches!(
            error,
            Error::DependencyInsights {
                reason: DependencyInsightsRejection::LockfileParseFailed { .. }
            }
        ));
        rejected += 1;
    }
    assert!(rejected >= 4);
    let mut rejected = 0;
    for manifest in [
        r#"{"dependencies":[]}"#,
        r#"{"dependencies":{"react":null}}"#,
        r#"{"dependencies":{"../../secret":"1.0.0"}}"#,
    ] {
        let error = parse_manifest("package.json", manifest.as_bytes(), None, &public_registry())
            .expect_err("invalid manifest");
        assert!(matches!(
            error,
            Error::DependencyInsights {
                reason: DependencyInsightsRejection::ManifestParseFailed { .. }
            }
        ));
        rejected += 1;
    }
    assert!(rejected >= 3);
}

#[test]
fn pnpm_legacy_identifiers_preserve_underscores_in_names() {
    let manifest = r#"{"dependencies":{"package_name":"^1"}}"#;
    let lock =
        "lockfileVersion: 5.4\ndependencies:\n  package_name: /package_name/1.2.3_peer@4.0.0\n";
    let rows = parse(manifest, Some(lock));
    assert_eq!(rows[0].identity.name, "package_name");
    assert_eq!(rows[0].resolved.as_ref().expect("exact version").version, "1.2.3");
}
