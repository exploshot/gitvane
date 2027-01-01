use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::{
    DependencyIdentity, DependencyInventory, DependencyInventoryDiff, DependencyLicense,
    DependencyNode, DependencyRelation, Ecosystem, LicenseChange, LicenseConcern, LicenseKind,
    license_within_cap,
};

use crate::compare::{IdentityKey, identity_key};
use crate::config_export::DENY_CONFIG_PATH;
use crate::tree::dependency_paths;

const CARGO_MANIFEST: &str = "Cargo.toml";
const NPM_MANIFEST: &str = "package.json";
const LICENSE_FILES: [&str; 7] =
    ["LICENSE", "LICENSE.md", "LICENSE.txt", "LICENCE", "LICENCE.md", "COPYING", "COPYING.md"];
const DUAL_LICENSE_FILES: [&str; 2] = ["LICENSE-APACHE", "LICENSE-MIT"];
const LICENSE_HEAD_CHARS: usize = 1_000;
const ANY_SEPARATOR: &str = " OR ";

const LICENSE_TITLES: [(&[&str], &str); 16] = [
    (&["AFFERO GENERAL PUBLIC LICENSE", "VERSION 3"], "AGPL-3.0"),
    (&["LESSER GENERAL PUBLIC LICENSE", "VERSION 2.1"], "LGPL-2.1"),
    (&["LESSER GENERAL PUBLIC LICENSE", "VERSION 3"], "LGPL-3.0"),
    (&["GNU GENERAL PUBLIC LICENSE", "VERSION 3"], "GPL-3.0"),
    (&["GNU GENERAL PUBLIC LICENSE", "VERSION 2"], "GPL-2.0"),
    (&["MOZILLA PUBLIC LICENSE", "2.0"], "MPL-2.0"),
    (&["APACHE LICENSE", "VERSION 2.0"], "Apache-2.0"),
    (&["BUSINESS SOURCE LICENSE"], "BUSL-1.1"),
    (&["SERVER SIDE PUBLIC LICENSE"], "SSPL-1.0"),
    (&["ELASTIC LICENSE 2.0"], "Elastic-2.0"),
    (&["BOOST SOFTWARE LICENSE"], "BSL-1.0"),
    (&["CC0 1.0 UNIVERSAL"], "CC0-1.0"),
    (&["PERMISSION IS HEREBY GRANTED, FREE OF CHARGE"], "MIT"),
    (&["REDISTRIBUTION AND USE IN SOURCE AND BINARY FORMS"], "BSD-3-Clause"),
    (&["PERMISSION TO USE, COPY, MODIFY, AND/OR DISTRIBUTE"], "ISC"),
    (&["FREE AND UNENCUMBERED SOFTWARE"], "Unlicense"),
];

const PERMISSIVE: &str = "0bsd apache-1.1 apache-2.0 artistic-2.0 blueoak-1.0.0 bsd-1-clause \
     bsd-2-clause bsd-3-clause bsl-1.0 cc-by-3.0 cc-by-4.0 cc0-1.0 cdla-permissive-2.0 curl \
     hpnd isc mit mit-0 ncsa openssl postgresql psf-2.0 python-2.0 unicode-3.0 \
     unicode-dfs-2016 unlicense wtfpl zlib";
const WEAK_COPYLEFT: &str = "cddl-1.0 cddl-1.1 cpl-1.0 epl-1.0 epl-2.0 lgpl-2.0 lgpl-2.1 \
     lgpl-3.0 mpl-1.1 mpl-2.0 ms-rl";
const STRONG_COPYLEFT: &str = "agpl-1.0 agpl-3.0 cc-by-sa-4.0 cecill-2.1 eupl-1.1 eupl-1.2 \
     gpl-2.0 gpl-3.0 osl-3.0";
const NOT_OPEN_SOURCE: &str = "busl-1.1 elastic-2.0 sspl-1.0 unlicensed commons-clause";
const NOT_OPEN_SOURCE_FAMILIES: [&str; 3] = ["cc-by-nc", "cc-by-nd", "polyform-"];
const LINKING_EXCEPTIONS: &str = "bison-exception-2.2 classpath-exception-2.0 font-exception-2.0 \
     gcc-exception-3.1 gcc-exception-2.0 llvm-exception openjdk-assembly-exception-1.0 \
     universal-foss-exception-1.0";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Expression {
    License { id: String, exception: Option<String> },
    Any(BTreeSet<Expression>),
    All(BTreeSet<Expression>),
}

impl Expression {
    pub fn parse(text: &str) -> Option<Self> {
        if !license_within_cap(text) {
            return None;
        }
        let spaced = text.replace('/', ANY_SEPARATOR).replace('(', " ( ").replace(')', " ) ");
        let mut tokens = spaced.split_whitespace().peekable();
        let parsed = parse_any(&mut tokens)?;
        tokens.next().is_none().then_some(parsed)
    }

    pub fn kind(&self) -> LicenseKind {
        match self {
            Self::License { id, exception } => license_kind(id, exception.as_deref()),
            Self::Any(options) => {
                options.iter().map(Self::kind).fold(LicenseKind::Unknown, LicenseKind::min)
            }
            Self::All(parts) => {
                parts.iter().map(Self::kind).fold(LicenseKind::Permissive, LicenseKind::max)
            }
        }
    }

    fn satisfiable(&self, accepts: &dyn Fn(&str, Option<&str>) -> bool) -> bool {
        match self {
            Self::License { id, exception } => accepts(id, exception.as_deref()),
            Self::Any(options) => options.iter().any(|option| option.satisfiable(accepts)),
            Self::All(parts) => parts.iter().all(|part| part.satisfiable(accepts)),
        }
    }
}

type Tokens<'a> = std::iter::Peekable<std::str::SplitWhitespace<'a>>;

fn operator(token: &str, name: &str) -> bool {
    token == name || token == name.to_ascii_lowercase()
}

fn parse_any(tokens: &mut Tokens<'_>) -> Option<Expression> {
    parse_list(tokens, "OR", parse_all, Expression::Any)
}

fn parse_all(tokens: &mut Tokens<'_>) -> Option<Expression> {
    parse_list(tokens, "AND", parse_one, Expression::All)
}

fn parse_list(
    tokens: &mut Tokens<'_>,
    joined_by: &str,
    item: fn(&mut Tokens<'_>) -> Option<Expression>,
    group: fn(BTreeSet<Expression>) -> Expression,
) -> Option<Expression> {
    let mut items = BTreeSet::from([item(tokens)?]);
    while tokens.next_if(|token| operator(token, joined_by)).is_some() {
        items.insert(item(tokens)?);
    }
    if items.len() == 1 { items.pop_first() } else { Some(group(items)) }
}

fn parse_one(tokens: &mut Tokens<'_>) -> Option<Expression> {
    let token = tokens.next()?;
    if token == "(" {
        let inner = parse_any(tokens)?;
        return (tokens.next()? == ")").then_some(inner);
    }
    let id = identifier(token)?;
    let exception = match tokens.next_if(|token| operator(token, "WITH")) {
        Some(_) => Some(identifier(tokens.next()?)?),
        None => None,
    };
    Some(Expression::License { id, exception })
}

fn identifier(token: &str) -> Option<String> {
    let reserved = ["AND", "OR", "WITH"].iter().any(|name| operator(token, name));
    let spelled = token.bytes().all(|byte| byte.is_ascii_alphanumeric() || b".-+:".contains(&byte));
    (!reserved && spelled).then(|| token.to_owned())
}

fn base_name(id: &str) -> String {
    let lower = id.to_ascii_lowercase();
    let unmarked = lower.trim_end_matches('+');
    let unversioned = unmarked.strip_suffix("-only");
    match unversioned.or_else(|| unmarked.strip_suffix("-or-later")) {
        Some(name) => name.to_owned(),
        None => unmarked.to_owned(),
    }
}

fn license_kind(id: &str, exception: Option<&str>) -> LicenseKind {
    let name = base_name(id);
    let exception = exception.map(str::to_ascii_lowercase);
    let named = |list: &str, wanted: &str| list.split_whitespace().any(|entry| entry == wanted);
    let listed = |list: &str| named(list, &name);
    if listed(NOT_OPEN_SOURCE)
        || NOT_OPEN_SOURCE_FAMILIES.iter().any(|family| name.starts_with(family))
        || exception.as_deref().is_some_and(|it| named(NOT_OPEN_SOURCE, it))
    {
        LicenseKind::NotOpenSource
    } else if listed(PERMISSIVE) {
        LicenseKind::Permissive
    } else if listed(WEAK_COPYLEFT) {
        LicenseKind::WeakCopyleft
    } else if !listed(STRONG_COPYLEFT) {
        LicenseKind::Unknown
    } else if exception.as_deref().is_some_and(|it| named(LINKING_EXCEPTIONS, it)) {
        LicenseKind::WeakCopyleft
    } else {
        LicenseKind::StrongCopyleft
    }
}

pub fn classify(license: Option<&str>) -> LicenseKind {
    match license.and_then(Expression::parse) {
        Some(expression) => expression.kind(),
        None => LicenseKind::Unknown,
    }
}

pub fn license_change(before: Option<&str>, after: Option<&str>) -> LicenseChange {
    let (Some(before), Some(after)) = (before, after) else {
        return LicenseChange::UnknownSide;
    };
    let (old, new) = (Expression::parse(before), Expression::parse(after));
    if before == after || (old.is_some() && old == new) {
        return LicenseChange::Unchanged;
    }
    let (old, new) = (classify(Some(before)), classify(Some(after)));
    if old == LicenseKind::Unknown || new == LicenseKind::Unknown {
        LicenseChange::UnknownSide
    } else if new > old {
        LicenseChange::Stricter
    } else {
        LicenseChange::Changed
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct DenyLicenses {
    allow: Option<Vec<String>>,
    #[serde(default)]
    deny: Vec<String>,
    #[serde(default)]
    exceptions: Vec<DenyException>,
}

#[derive(Debug, Deserialize)]
struct DenyException {
    #[serde(rename = "crate", alias = "name")]
    package: String,
    allow: Vec<String>,
}

#[derive(Deserialize)]
struct DenyDocument {
    #[serde(default)]
    licenses: DenyLicenses,
}

impl DenyLicenses {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let failed = |detail: String| unreadable(DENY_CONFIG_PATH, detail);
        let text = std::str::from_utf8(bytes).map_err(|error| failed(error.to_string()))?;
        let document: DenyDocument =
            toml::from_str(text).map_err(|error| failed(error.to_string()))?;
        Ok(document.licenses)
    }

    fn refuses(&self, expression: &Expression, package: &str, version: &str) -> Option<bool> {
        let kept = |id: &str, _: Option<&str>| {
            !self.deny.iter().any(|entry| base_name(entry) == base_name(id))
        };
        if !expression.satisfiable(&kept) {
            return Some(true);
        }
        let allow = self.allow.as_ref()?;
        let excepted = self.exceptions.iter().filter(|it| match it.package.split_once('@') {
            Some((name, wanted)) => name == package && wanted == version,
            None => it.package == package,
        });
        let allowed: Vec<Expression> = allow
            .iter()
            .chain(excepted.flat_map(|it| &it.allow))
            .filter_map(|entry| Expression::parse(entry))
            .collect();
        let accepted = |id: &str, exception: Option<&str>| {
            kept(id, exception)
                && allowed.iter().any(|entry| match entry {
                    Expression::License { id: listed, exception: with } => {
                        base_name(listed) == base_name(id)
                            && with.as_deref().map(str::to_ascii_lowercase)
                                == exception.map(str::to_ascii_lowercase)
                    }
                    Expression::Any(_) | Expression::All(_) => false,
                })
        };
        Some(!expression.satisfiable(&accepted))
    }
}

pub fn license_concern(
    license: Option<&str>,
    repository: Option<&str>,
    deny: Option<(&DenyLicenses, &str, &str)>,
) -> Option<LicenseConcern> {
    let Some(expression) = license.and_then(Expression::parse) else {
        return Some(LicenseConcern::Unknown);
    };
    let ruled =
        deny.and_then(|(rule, package, version)| rule.refuses(&expression, package, version));
    if let Some(refused) = ruled {
        return refused.then_some(LicenseConcern::RefusedByDenyToml);
    }
    match expression.kind() {
        LicenseKind::NotOpenSource => Some(LicenseConcern::NotOpenSource),
        LicenseKind::Unknown => Some(LicenseConcern::Unknown),
        LicenseKind::StrongCopyleft => match (repository, classify(repository)) {
            (_, LicenseKind::StrongCopyleft) => None,
            (Some(repository), kind) if kind != LicenseKind::Unknown => {
                Some(LicenseConcern::StrongerThanRepository { repository: repository.to_owned() })
            }
            _ => Some(LicenseConcern::RepositoryUnknown),
        },
        LicenseKind::Permissive | LicenseKind::WeakCopyleft => None,
    }
}

pub fn is_license_source(name: &str) -> bool {
    [CARGO_MANIFEST, NPM_MANIFEST, DENY_CONFIG_PATH]
        .iter()
        .chain(&LICENSE_FILES)
        .chain(&DUAL_LICENSE_FILES)
        .any(|known| *known == name)
}

fn repository_license(documents: &BTreeMap<String, Vec<u8>>) -> Result<Option<String>> {
    if let Some(bytes) = documents.get(CARGO_MANIFEST) {
        let failed = |detail: String| unreadable(CARGO_MANIFEST, detail);
        let text = std::str::from_utf8(bytes).map_err(|error| failed(error.to_string()))?;
        let document: toml::Value =
            toml::from_str(text).map_err(|error| failed(error.to_string()))?;
        let declared = [
            document.get("package"),
            document.get("workspace").and_then(|workspace| workspace.get("package")),
        ]
        .into_iter()
        .flatten()
        .find_map(|package| package.get("license").and_then(toml::Value::as_str));
        if let Some(license) = declared.filter(|license| license_within_cap(license)) {
            return Ok(Some(license.to_owned()));
        }
    }
    if let Some(bytes) = documents.get(NPM_MANIFEST) {
        let document: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|error| unreadable(NPM_MANIFEST, error.to_string()))?;
        let declared = document.get("license").and_then(serde_json::Value::as_str);
        if let Some(license) = declared.filter(|license| license_within_cap(license)) {
            return Ok(Some(license.to_owned()));
        }
    }
    if let Some(bytes) = LICENSE_FILES.iter().find_map(|name| documents.get(*name)) {
        return Ok(license_of_text(bytes).map(str::to_owned));
    }
    let dual: Option<BTreeSet<&str>> = DUAL_LICENSE_FILES
        .iter()
        .filter_map(|name| documents.get(*name))
        .map(|bytes| license_of_text(bytes))
        .collect();
    Ok(dual
        .filter(|found| !found.is_empty())
        .map(|found| found.into_iter().collect::<Vec<_>>().join(ANY_SEPARATOR)))
}

fn unreadable(manifest: &str, detail: String) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::ManifestParseFailed {
            manifest: manifest.to_owned(),
            detail,
        },
    }
}

fn license_of_text(bytes: &[u8]) -> Option<&'static str> {
    let text = String::from_utf8_lossy(bytes);
    let mut head = String::new();
    for word in text.split_whitespace() {
        if head.len() >= LICENSE_HEAD_CHARS {
            break;
        }
        head.push_str(&word.to_uppercase());
        head.push(' ');
    }
    LICENSE_TITLES
        .iter()
        .find(|(needles, _)| needles.iter().all(|needle| head.contains(needle)))
        .map(|(_, license)| *license)
}

type Locked<'a> = BTreeMap<(IdentityKey, &'a str), &'a DependencyNode>;

fn locked(inventory: &DependencyInventory) -> Locked<'_> {
    inventory
        .nodes
        .iter()
        .map(|node| ((identity_key(&node.identity), node.resolved_version.as_str()), node))
        .collect()
}

pub fn annotate_licenses(
    diff: &mut DependencyInventoryDiff,
    base: &DependencyInventory,
    head: &DependencyInventory,
    documents: &BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    let repository = repository_license(documents)?;
    let deny =
        documents.get(DENY_CONFIG_PATH).map(|bytes| DenyLicenses::parse(bytes)).transpose()?;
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
        let concern = if change == Some(LicenseChange::Unchanged) {
            None
        } else {
            let cargo = delta.identity.ecosystem == Ecosystem::CratesIo;
            let rule = deny.as_ref().filter(|_| cargo);
            license_concern(
                after.as_deref(),
                repository.as_deref(),
                rule.map(|rule| (rule, delta.identity.name.as_str(), to)),
            )
        };
        let mut license = DependencyLicense {
            kind: classify(after.as_deref()),
            before,
            after,
            change,
            concern,
            through: Vec::new(),
        };
        let indirect = node.is_some_and(|node| node.relation != DependencyRelation::Direct);
        if indirect && license.is_noteworthy() {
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
    Ok(())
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
