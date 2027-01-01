use std::collections::{BTreeMap, BTreeSet};

use shared_errors::{Error, Result};
use shared_types::{
    DependencyIdentity, DependencyInventory, DependencyInventoryDiff, DependencyLicense,
    DependencyNode, DependencyRelation, Ecosystem, LicenseChange, LicenseConcern,
    PackageLicenseConcern,
};

use crate::compare::{IdentityKey, identity_key};
use crate::config_export::DENY_CONFIG_PATH;
use crate::deny_toml::DenyLicenses;
use crate::license::{classify, license_change, license_concern};
use crate::license_source::repository_license;
use crate::tree::dependency_paths;

type Locked<'a> = BTreeMap<(IdentityKey, &'a str), &'a DependencyNode>;

fn locked(inventory: &DependencyInventory) -> Locked<'_> {
    inventory
        .nodes
        .iter()
        .map(|node| ((identity_key(&node.identity), node.resolved_version.as_str()), node))
        .collect()
}

pub struct LicenseDocuments {
    pub base: BTreeMap<String, Vec<u8>>,
    pub head: BTreeMap<String, Vec<u8>>,
}

pub fn annotate_licenses(
    diff: &mut DependencyInventoryDiff,
    base: &DependencyInventory,
    head: &DependencyInventory,
    documents: Result<LicenseDocuments>,
) {
    let judged = documents.and_then(|documents| judge(diff, base, head, &documents));
    if let Err(error) = judged {
        diff.licenses_unread = Some(error.to_string());
    }
}

fn judge(
    diff: &mut DependencyInventoryDiff,
    base: &DependencyInventory,
    head: &DependencyInventory,
    documents: &LicenseDocuments,
) -> Result<()> {
    let rule = documents.base.get(DENY_CONFIG_PATH);
    diff.deny_toml_changed = rule != documents.head.get(DENY_CONFIG_PATH);
    let rules = Rules::read(&documents.head, rule);
    let (before_nodes, after_nodes) = (locked(base), locked(head));
    diff.licenses_not_judged = not_judged(diff, &before_nodes, &after_nodes);
    for delta in &mut diff.changed {
        let Some(to) = delta.to.as_deref() else { continue };
        let key = identity_key(&delta.identity);
        let node = after_nodes.get(&(key.clone(), to));
        let after = node.and_then(|node| node.license.clone());
        let before = delta
            .from
            .as_deref()
            .and_then(|from| before_nodes.get(&(key, from)))
            .and_then(|node| node.license.clone());
        let change =
            delta.from.is_some().then(|| license_change(before.as_deref(), after.as_deref()));
        let concern = (change != Some(LicenseChange::Unchanged))
            .then(|| rules.concern(&delta.identity, to, after.as_deref()))
            .flatten();
        let mut license = DependencyLicense {
            kind: classify(after.as_deref()),
            before,
            after,
            change,
            concern,
            through: Vec::new(),
        };
        let indirect = node.is_some_and(|node| node.relation != DependencyRelation::Direct);
        if indirect && (delta.from.is_none() || license.is_noteworthy()) {
            let identity =
                DependencyIdentity { version: Some(to.to_owned()), ..delta.identity.clone() };
            let shortest =
                dependency_paths(head, &identity)?.into_iter().min_by_key(|path| path.hops.len());
            if let Some(path) = shortest {
                license.through = path.hops;
            }
        }
        delta.license = Some(license);
    }
    diff.licenses_unread = rules.failure.map(|error| error.to_string());
    Ok(())
}

struct Rules {
    repository: Option<String>,
    repository_unread: bool,
    deny: Option<DenyLicenses>,
    deny_unread: bool,
    failure: Option<Error>,
}

impl Rules {
    fn read(documents: &BTreeMap<String, Vec<u8>>, deny: Option<&Vec<u8>>) -> Self {
        let (repository, repository_failure) = match repository_license(documents) {
            Ok(repository) => (repository, None),
            Err(failure) => (None, Some(failure)),
        };
        let (deny, deny_failure) = match deny.map(|bytes| DenyLicenses::parse(bytes)).transpose() {
            Ok(deny) => (deny, None),
            Err(failure) => (None, Some(failure)),
        };
        Self {
            repository,
            repository_unread: repository_failure.is_some(),
            deny,
            deny_unread: deny_failure.is_some(),
            failure: repository_failure.or(deny_failure),
        }
    }

    fn concern(
        &self,
        identity: &DependencyIdentity,
        version: &str,
        license: Option<&str>,
    ) -> Option<LicenseConcern> {
        let cargo = identity.ecosystem == Ecosystem::CratesIo;
        let rule = self.deny.as_ref().filter(|_| cargo);
        let found = license_concern(
            license,
            self.repository.as_deref(),
            rule.map(|rule| (rule, identity.name.as_str(), version)),
        );
        let unruled = cargo && self.deny_unread;
        match found {
            None if unruled => Some(LicenseConcern::RulesUnread),
            Some(LicenseConcern::RepositoryUnknown) if unruled || self.repository_unread => {
                Some(LicenseConcern::RulesUnread)
            }
            found => found,
        }
    }
}

pub fn package_concerns<'a>(
    packages: impl Iterator<Item = (&'a DependencyIdentity, &'a str, Option<&'a str>)>,
    documents: &BTreeMap<String, Vec<u8>>,
) -> (Vec<PackageLicenseConcern>, Option<Error>) {
    let rules = Rules::read(documents, documents.get(DENY_CONFIG_PATH));
    let concerns = packages
        .filter_map(|(identity, version, license)| {
            Some(PackageLicenseConcern {
                identity: identity.clone(),
                version: version.to_owned(),
                concern: rules.concern(identity, version, license)?,
            })
        })
        .collect();
    (concerns, rules.failure)
}

fn not_judged(
    diff: &DependencyInventoryDiff,
    before: &Locked<'_>,
    after: &Locked<'_>,
) -> Vec<DependencyIdentity> {
    let listed: BTreeSet<IdentityKey> =
        diff.changed.iter().map(|delta| identity_key(&delta.identity)).collect();
    let known: BTreeSet<&IdentityKey> = before.keys().map(|(key, _)| key).collect();
    let skipped: BTreeMap<&IdentityKey, &DependencyIdentity> = after
        .iter()
        .filter(|(slot, _)| !before.contains_key(slot))
        .filter(|((key, _), _)| known.contains(key) && !listed.contains(key))
        .map(|((key, _), node)| (key, &node.identity))
        .collect();
    skipped.into_values().cloned().collect()
}
