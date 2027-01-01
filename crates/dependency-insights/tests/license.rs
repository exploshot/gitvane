use std::collections::BTreeMap;

use dependency_insights::license::{
    DenyLicenses, annotate_licenses, classify, license_change, license_concern as concern,
};
use shared_types::{
    DependencyComparison, DependencyDelta, DependencyIdentity, DependencyInventory,
    DependencyInventoryDiff, DependencyNode, DependencyRelation, Ecosystem, LicenseChange,
    LicenseConcern, LicenseKind, PackageSource,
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
    }
}

fn inventory(packages: &[(&str, &str, &str)]) -> DependencyInventory {
    DependencyInventory {
        revision_oid: OID.to_owned(),
        ecosystems: vec![Ecosystem::CratesIo],
        nodes: packages
            .iter()
            .map(|(name, version, license)| DependencyNode {
                identity: identity(name),
                resolved_version: (*version).to_owned(),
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
        (Some("MIT"), LicenseKind::Permissive),
        (Some("LGPL-2.1-or-later"), LicenseKind::WeakCopyleft),
        (Some("AGPL-3.0-only"), LicenseKind::StrongCopyleft),
        (Some("BUSL-1.1"), LicenseKind::NotOpenSource),
        (Some("Apache-2.0 WITH Commons-Clause"), LicenseKind::NotOpenSource),
        (Some("GPL-3.0 OR MIT"), LicenseKind::Permissive),
        (Some("MIT/Apache-2.0"), LicenseKind::Permissive),
        (Some("MIT AND GPL-2.0"), LicenseKind::StrongCopyleft),
        (Some("(MIT OR GPL-3.0) AND MPL-2.0"), LicenseKind::WeakCopyleft),
        (Some("GPL-2.0 WITH Classpath-exception-2.0"), LicenseKind::WeakCopyleft),
        (Some("Apache-2.0 WITH LLVM-exception"), LicenseKind::Permissive),
        (Some("MIT AND LicenseRef-custom"), LicenseKind::Unknown),
        (Some("SEE LICENSE IN LICENSE.md"), LicenseKind::Unknown),
        (Some("MIT OR"), LicenseKind::Unknown),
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
fn concerns_follow_deny_toml_before_the_hints() {
    let judged = |license, repository| concern(license, repository, None);
    assert_eq!(
        judged(Some("AGPL-3.0"), Some("MIT")),
        Some(LicenseConcern::StrongerThanRepository { repository: "MIT".to_owned() })
    );
    assert_eq!(judged(Some("AGPL-3.0"), Some("GPL-3.0")), None);
    assert_eq!(judged(Some("AGPL-3.0"), None), Some(LicenseConcern::RepositoryUnknown));
    assert_eq!(judged(None, Some("MIT")), Some(LicenseConcern::Unknown));
    let deny = DenyLicenses::parse(
        b"[licenses]\nallow = ['MIT', 'AGPL-3.0']\ndeny = ['ISC']\n\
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
    annotate_licenses(&mut diff, &base, &head, &BTreeMap::new()).expect("annotated");
    assert_eq!(diff.licenses_not_judged, vec![identity("twice")]);
}

#[test]
fn the_repository_license_comes_from_the_manifest_then_the_license_file() {
    let documents = |files: &[(&str, &str)]| -> BTreeMap<String, Vec<u8>> {
        files.iter().map(|(name, text)| ((*name).to_owned(), text.as_bytes().to_vec())).collect()
    };
    let cases: [(&[(&str, &str)], Option<&str>); 5] = [
        (&[("Cargo.toml", "[workspace.package]\nlicense = \"MIT\"")], Some("MIT")),
        (&[("package.json", "{\"license\":\"ISC\"}")], Some("ISC")),
        (&[("LICENSE", "GNU AFFERO GENERAL PUBLIC LICENSE\n  Version 3")], Some("AGPL-3.0")),
        (
            &[
                ("LICENSE-APACHE", "Apache License\nVersion 2.0, January 2004"),
                ("LICENSE-MIT", "Permission is hereby granted, free of charge, to any"),
            ],
            Some("Apache-2.0 OR MIT"),
        ),
        (&[("LICENSE", "All rights reserved.")], None),
    ];
    for (files, expected) in cases {
        let mut diff = empty_diff();
        diff.changed.push(DependencyDelta {
            identity: identity("added"),
            section: None,
            from: None,
            to: Some("1.0.0".to_owned()),
            introduced: Vec::new(),
            fixed: Vec::new(),
            license: None,
        });
        let head = inventory(&[("added", "1.0.0", "AGPL-3.0")]);
        annotate_licenses(&mut diff, &inventory(&[]), &head, &documents(files)).expect("annotated");
        let concern = diff.changed[0].license.as_ref().and_then(|it| it.concern.clone());
        let expected = match expected {
            Some("AGPL-3.0") => None,
            Some(repository) => {
                Some(LicenseConcern::StrongerThanRepository { repository: repository.to_owned() })
            }
            None => Some(LicenseConcern::RepositoryUnknown),
        };
        assert_eq!(concern, expected, "{files:?}");
    }
}
