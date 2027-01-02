use std::collections::BTreeMap;

use dependency_insights::deny_toml::DenyLicenses;
use dependency_insights::license::{classify, license_change, license_concern as concern};
use dependency_insights::license_diff::{LicenseDocuments, annotate_licenses, package_concerns};
use dependency_insights::license_source::repository_license;
use shared_types::{
    DependencyComparison, DependencyIdentity, DependencyInventory, DependencyInventoryDiff,
    DependencyNode, DependencyRelation, Ecosystem, LicenseChange, LicenseConcern, LicenseKind,
    PackageSource,
};

const OID: &str = "0000000000000000000000000000000000000000";
const MANIFEST: &str = "Cargo.toml";

fn identity(name: &str) -> DependencyIdentity {
    DependencyIdentity {
        ecosystem: Ecosystem::CratesIo,
        name: name.to_owned(),
        alias_of: None,
        source: PackageSource::Registry,
        manifest_path: MANIFEST.to_owned(),
        workspace_root: String::new(),
        version: None,
    }
}

fn empty_diff() -> DependencyInventoryDiff {
    DependencyInventoryDiff {
        comparison: DependencyComparison {
            base_provenance: Vec::new(),
            head_provenance: Vec::new(),
            introduced: Vec::new(),
            fixed: Vec::new(),
            unchanged: Vec::new(),
            added: Vec::new(),
            removed: Vec::new(),
            incomparable: Vec::new(),
            incomplete: None,
        },
        changed: Vec::new(),
        licenses_not_judged: Vec::new(),
        licenses_unread: None,
        deny_toml_changed: false,
    }
}

fn inventory(packages: &[(&str, &str, &str)]) -> DependencyInventory {
    DependencyInventory {
        packages: Default::default(),
        revision_oid: OID.to_owned(),
        ecosystems: vec![Ecosystem::CratesIo],
        manifests: vec![MANIFEST.to_owned()],
        nodes: packages
            .iter()
            .map(|(name, version, license)| DependencyNode {
                identity: identity(name),
                resolved_version: (*version).to_owned(),
                requires: Vec::new(),
                used_by: 0,
                used_in: vec![0],
                relation: DependencyRelation::Direct,
                manifest: MANIFEST.to_owned(),
                lockfile: None,
                span: None,
                license: Some((*license).to_owned()),
            })
            .collect(),
        truncated: false,
    }
}

#[test]
fn expressions_take_the_mildest_choice_and_the_strictest_part() {
    let cases = [
        (Some("LGPL-2.1-or-later"), LicenseKind::WeakCopyleft),
        (Some("AGPL-3.0-only"), LicenseKind::StrongCopyleft),
        (Some("BUSL-1.1"), LicenseKind::NotOpenSource),
        (Some("UNLICENSED"), LicenseKind::NotOpenSource),
        (Some("MS-PL"), LicenseKind::WeakCopyleft),
        (Some("CECILL-B"), LicenseKind::Permissive),
        (Some("bzip2-1.0.6"), LicenseKind::Permissive),
        (Some("GPL-3.0 OR MIT"), LicenseKind::Permissive),
        (Some("MIT AND GPL-2.0"), LicenseKind::StrongCopyleft),
        (Some("GPL-2.0 WITH Classpath-exception-2.0"), LicenseKind::WeakCopyleft),
        (Some("MIT AND LicenseRef-custom"), LicenseKind::Unknown),
        (Some("SEE LICENSE IN LICENSE.md"), LicenseKind::Unknown),
        (None, LicenseKind::Unknown),
    ];
    for (license, kind) in cases {
        assert_eq!(classify(license), kind, "{license:?}");
    }
}

#[test]
fn a_change_is_stricter_only_when_the_kind_rises() {
    let cases = [
        (Some("Apache-2.0"), Some("AGPL-3.0"), LicenseChange::Stricter),
        (Some("MIT OR Apache-2.0"), Some("MIT"), LicenseChange::Changed),
        (Some("MIT/Apache-2.0"), Some("Apache-2.0 OR MIT"), LicenseChange::Unchanged),
        (Some("MIT"), None, LicenseChange::UnknownSide),
        (None, Some("MIT"), LicenseChange::UnknownSide),
    ];
    for (before, after, change) in cases {
        assert_eq!(license_change(before, after), change, "{before:?} {after:?}");
    }
}

#[test]
fn an_unreadable_rule_file_keeps_the_verdicts_which_do_not_need_it() {
    let (closed, open) = (identity("closed"), identity("open"));
    for (file, content) in [("deny.toml", "[licenses"), (MANIFEST, "[package")] {
        let documents = BTreeMap::from([(file.to_owned(), content.as_bytes().to_vec())]);
        let packages = [(&closed, "1.0.0", Some("BUSL-1.1")), (&open, "1.0.0", Some("AGPL-3.0"))];
        let (concerns, failure) = package_concerns(packages.into_iter(), &documents);
        assert!(failure.is_some(), "{file}");
        let found: Vec<_> = concerns.into_iter().map(|known| known.concern).collect();
        assert_eq!(found, [LicenseConcern::NotOpenSource, LicenseConcern::RulesUnread], "{file}");
    }
}

#[test]
fn concerns_follow_deny_toml_before_the_hints() {
    let judged = |license, repository| concern(license, repository, None);
    assert_eq!(
        judged(Some("AGPL-3.0"), Some("MIT")),
        Some(LicenseConcern::StrongerThanRepository { repository: "MIT".to_owned() })
    );
    assert_eq!(judged(Some("GPL-3.0-only"), Some("AGPL-3.0-only")), None);
    assert_eq!(judged(Some("AGPL-3.0"), None), Some(LicenseConcern::RepositoryUnknown));
    assert_eq!(judged(None, Some("MIT")), Some(LicenseConcern::Unknown));
    let deny = DenyLicenses::parse(
        b"[licenses]\nallow = ['MIT', 'AGPL-3.0-only']\ndeny = ['ISC']\n\
          [[licenses.exceptions]]\ncrate = 'wanted@1.0.0'\nallow = ['Zlib']\n",
    )
    .expect("deny.toml");
    let ruled = |license, package, version| {
        concern(Some(license), Some("MIT"), Some((&deny, package, version)))
    };
    let refused = Some(LicenseConcern::RefusedByDenyToml);
    assert_eq!(ruled("AGPL-3.0-only", "any", "1.0.0"), None);
    assert_eq!(ruled("ISC", "any", "1.0.0"), refused);
    assert_eq!(ruled("ISC OR MIT", "any", "1.0.0"), None);
    assert_eq!(ruled("MIT AND Apache-2.0", "any", "1.0.0"), refused);
    assert_eq!(ruled("MIT WITH LLVM-exception", "any", "1.0.0"), refused);
    assert_eq!(ruled("Zlib", "wanted", "1.0.0"), None);
    assert_eq!(ruled("Zlib", "wanted", "2.0.0"), refused);
}

#[test]
fn several_versions_on_both_sides_are_reported_as_not_judged() {
    let base = inventory(&[("twice", "1.0.0", "MIT"), ("twice", "2.0.0", "MIT")]);
    let head = inventory(&[("twice", "1.1.0", "MIT"), ("twice", "2.1.0", "AGPL-3.0")]);
    let mut diff = empty_diff();
    let documents = LicenseDocuments { base: BTreeMap::new(), head: BTreeMap::new() };
    annotate_licenses(&mut diff, &base, &head, Ok(documents));
    assert_eq!(diff.licenses_not_judged, vec![identity("twice")]);
}

#[test]
fn the_repository_license_comes_from_the_manifest_then_the_license_file() {
    type Files<'a> = &'a [(&'a str, &'a str)];
    let cases: [(Files, Option<&str>); 4] = [
        (&[("Cargo.toml", "[workspace.package]\nlicense = \"MIT\"")], Some("MIT")),
        (&[("package.json", "{\"license\":\"ISC\"}")], Some("ISC")),
        (&[("LICENSE", "GNU AFFERO GENERAL PUBLIC LICENSE\n  Version 3")], Some("AGPL-3.0")),
        (&[("LICENSE", "All rights reserved.")], None),
    ];
    for (files, expected) in cases {
        let documents: BTreeMap<String, Vec<u8>> = files
            .iter()
            .map(|(name, text)| ((*name).to_owned(), text.as_bytes().to_vec()))
            .collect();
        let found = repository_license(&documents).expect("readable");
        assert_eq!(found.as_deref(), expected, "{files:?}");
    }
}

#[test]
fn strong_copyleft_must_match_the_repository_license() {
    let stronger = |repository: &str| {
        Some(LicenseConcern::StrongerThanRepository { repository: repository.to_owned() })
    };
    for license in ["AGPL-3.0", "GPL-3.0-only"] {
        let found = concern(Some(license), Some("GPL-2.0-only"), None);
        assert_eq!(found, stronger("GPL-2.0-only"), "{license}");
    }
    assert_eq!(concern(Some("GPL-2.0-or-later"), Some("GPL-3.0-only"), None), None);
}

#[test]
fn a_deny_toml_exception_holds_only_for_its_version() {
    let deny = DenyLicenses::parse(
        b"[licenses]\nallow = []\n\
          [[licenses.exceptions]]\nname = 'wanted'\nversion = '=1.0.0'\nallow = ['Zlib']\n",
    )
    .expect("deny.toml");
    let ruled = |version| concern(Some("Zlib"), None, Some((&deny, "wanted", version)));
    assert_eq!(ruled("1.0.0"), None);
    assert_eq!(ruled("2.0.0"), Some(LicenseConcern::RefusedByDenyToml));
}

#[test]
fn an_unreadable_deny_toml_only_leaves_licenses_unjudged() {
    let base = inventory(&[("one", "1.0.0", "MIT")]);
    let mut diff = empty_diff();
    let rule = BTreeMap::from([("deny.toml".to_owned(), b"[licenses".to_vec())]);
    let documents = LicenseDocuments { base: rule, head: BTreeMap::new() };
    annotate_licenses(&mut diff, &base, &base, Ok(documents));
    assert!(diff.licenses_unread.is_some_and(|reason| reason.contains("deny.toml")));
    assert!(diff.deny_toml_changed);
}
