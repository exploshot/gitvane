use shared_errors::{DependencyInsightsRejection, Error};
use shared_types::dependency_actions::{MAX_BUMP_CONTENT_BYTES, MAX_DEPENDENCY_LICENSE_BYTES};
use shared_types::{
    DependencyBumpPlan, DependencyIdentity, Ecosystem, LockRewriteBlocker, PackageSource,
    ProjectFileWrite, license_within_cap,
};

fn plan(
    path: &str,
    content: String,
    from: &str,
    to: &str,
    lockfile: LockRewriteBlocker,
) -> DependencyBumpPlan {
    DependencyBumpPlan {
        identity: DependencyIdentity {
            ecosystem: Ecosystem::CratesIo,
            name: "serde".to_owned(),
            alias_of: None,
            source: PackageSource::Registry,
            version: None,
            manifest_path: "Cargo.toml".to_owned(),
            workspace_root: String::new(),
        },
        from: from.to_owned(),
        to: to.to_owned(),
        files: vec![ProjectFileWrite {
            path: path.to_owned(),
            content,
            preimage: Some(String::new()),
        }],
        lockfile,
    }
}

fn manifest_only() -> LockRewriteBlocker {
    LockRewriteBlocker::ResolutionChanges
}

fn reason(error: Error) -> DependencyInsightsRejection {
    match error {
        Error::DependencyInsights { reason } => reason,
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn a_valid_manifest_bump_passes() {
    assert!(plan("Cargo.toml", "x".into(), "1.0.0", "1.1.0", manifest_only()).validated().is_ok());
}

#[test]
fn bump_refusals_have_their_own_variants() {
    let lock = plan("Cargo.lock", "x".into(), "1.0.0", "1.1.0", manifest_only());
    assert!(matches!(
        reason(lock.validated().expect_err("lock")),
        DependencyInsightsRejection::BumpPathNotAllowed { .. }
    ));
    let oversized = plan(
        "Cargo.toml",
        "x".repeat(MAX_BUMP_CONTENT_BYTES + 1),
        "1.0.0",
        "1.1.0",
        manifest_only(),
    );
    let unchanged = plan("Cargo.toml", "x".into(), "1.0.0", "1.0.0", manifest_only());
    let mut oversized_preimage = plan("Cargo.toml", "x".into(), "1.0.0", "1.1.0", manifest_only());
    oversized_preimage.files[0].preimage = Some("x".repeat(MAX_BUMP_CONTENT_BYTES + 1));
    let mut no_preimage = plan("Cargo.toml", "x".into(), "1.0.0", "1.1.0", manifest_only());
    no_preimage.files[0].preimage = None;
    let cases = [oversized, unchanged, oversized_preimage, no_preimage];
    assert_eq!(cases.len(), 4);
    for case in cases {
        assert!(matches!(
            reason(case.validated().expect_err("refused")),
            DependencyInsightsRejection::BumpPlanInvalid { .. }
        ));
    }
}

#[test]
fn licence_strings_are_capped_and_control_free() {
    assert!(license_within_cap("MIT OR Apache-2.0"));
    assert!(!license_within_cap(""));
    assert!(!license_within_cap(&"M".repeat(MAX_DEPENDENCY_LICENSE_BYTES + 1)));
    assert!(!license_within_cap("MIT\n"));
}

#[test]
fn vendored_manifests_are_refused() {
    let mut vendored = plan("Cargo.toml", "x".into(), "1.0.0", "1.1.0", manifest_only());
    for path in ["node_modules/a/package.json", "vendor/a/Cargo.toml", "target/Cargo.toml"] {
        vendored.files[0].path = path.to_owned();
        vendored.identity.manifest_path = path.to_owned();
        assert!(matches!(
            reason(vendored.validated().expect_err(path)),
            DependencyInsightsRejection::BumpPathNotAllowed { .. }
        ));
    }
}
