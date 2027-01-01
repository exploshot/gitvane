use std::collections::BTreeSet;

use shared_types::{LicenseChange, LicenseConcern, LicenseKind, license_within_cap};
use spdx::expression::{ExprNode, Operator};
use spdx::{Expression, LicenseItem, LicenseReq, ParseMode};

use crate::deny_toml::DenyLicenses;

const PARSE_MODE: ParseMode =
    ParseMode { allow_imprecise_license_names: false, allow_unknown: true, ..ParseMode::LAX };
const PROPRIETARY: &str = "UNLICENSED";
const COMMONS_CLAUSE: &str = "Commons-Clause";
const NOT_OPEN_SOURCE: [&str; 6] =
    ["BUSL-", "Elastic-", "SSPL-", "CC-BY-NC", "CC-BY-ND", "PolyForm-"];
const WEAK_COPYLEFT: [&str; 8] =
    ["LGPL-", "MPL-", "EPL-", "CDDL-", "CPL-", "MS-RL", "MS-PL", "CECILL-C"];
const PERMISSIVE_FLAGGED_COPYLEFT: &str = "CECILL-B";
const PERMISSIVE_UNFLAGGED: [&str; 12] = [
    "CC-BY-",
    "CDLA-Permissive-",
    "curl",
    "bzip2-",
    "JSON",
    "blessing",
    "Beerware",
    "libpng-2",
    "MIT-CMU",
    "Unicode-DFS-",
    "PSF-2.0",
    PERMISSIVE_FLAGGED_COPYLEFT,
];
const AFFERO_FAMILY: &str = "AGPL";
const GENERAL_FAMILY: &str = "GPL";
const AFFERO_COMBINABLE_VERSION: &str = "3.0";
const ONLY_SUFFIX: &str = "-only";
const OR_LATER_SUFFIX: &str = "-or-later";
const LINKING_EXCEPTIONS: [&str; 8] = [
    "Bison-exception-2.2",
    "Classpath-exception-2.0",
    "Font-exception-2.0",
    "GCC-exception-3.1",
    "GCC-exception-2.0",
    "LLVM-exception",
    "OpenJDK-assembly-exception-1.0",
    "Universal-FOSS-exception-1.0",
];
const MAX_COMPARED_TERMS: usize = 12;

fn parse(license: &str) -> Option<Expression> {
    if !license_within_cap(license) {
        return None;
    }
    Expression::parse_mode(license, PARSE_MODE).ok()
}

fn requirement_kind(requirement: &LicenseReq) -> LicenseKind {
    let Some(id) = requirement.license.id() else { return LicenseKind::Unknown };
    let begins = |families: &[&str]| families.iter().any(|family| id.name.starts_with(family));
    let linking = requirement
        .addition
        .as_ref()
        .is_some_and(|addition| LINKING_EXCEPTIONS.contains(&addition.to_string().as_str()));
    if begins(&NOT_OPEN_SOURCE) {
        LicenseKind::NotOpenSource
    } else if begins(&WEAK_COPYLEFT) || (id.is_copyleft() && linking) {
        LicenseKind::WeakCopyleft
    } else if id.is_copyleft() && !id.name.starts_with(PERMISSIVE_FLAGGED_COPYLEFT) {
        LicenseKind::StrongCopyleft
    } else if id.is_osi_approved() || id.is_fsf_free_libre() || begins(&PERMISSIVE_UNFLAGGED) {
        LicenseKind::Permissive
    } else {
        LicenseKind::Unknown
    }
}

fn expression_kind(expression: &Expression) -> LicenseKind {
    let mut kinds = Vec::new();
    for node in expression.iter() {
        let kind = match node {
            ExprNode::Req(requirement) => requirement_kind(&requirement.req),
            ExprNode::Op(operator) => {
                let (Some(right), Some(left)) = (kinds.pop(), kinds.pop()) else {
                    return LicenseKind::Unknown;
                };
                match operator {
                    Operator::And => LicenseKind::max(left, right),
                    Operator::Or => LicenseKind::min(left, right),
                }
            }
        };
        kinds.push(kind);
    }
    match kinds.pop() {
        Some(kind) => kind,
        None => LicenseKind::Unknown,
    }
}

pub fn classify(license: Option<&str>) -> LicenseKind {
    let Some(license) = license else { return LicenseKind::Unknown };
    if license == PROPRIETARY || license.contains(COMMONS_CLAUSE) {
        return LicenseKind::NotOpenSource;
    }
    match parse(license) {
        Some(expression) => expression_kind(&expression),
        None => LicenseKind::Unknown,
    }
}

fn equivalent(left: &Expression, right: &Expression) -> bool {
    let terms: BTreeSet<&LicenseReq> =
        left.requirements().chain(right.requirements()).map(|term| &term.req).collect();
    terms.len() <= MAX_COMPARED_TERMS
        && (0..1_u32 << terms.len()).all(|held| {
            let holds = |requirement: &LicenseReq| {
                terms
                    .iter()
                    .enumerate()
                    .any(|(position, term)| *term == requirement && held & (1 << position) != 0)
            };
            left.evaluate(holds) == right.evaluate(holds)
        })
}

pub fn license_change(before: Option<&str>, after: Option<&str>) -> LicenseChange {
    let (Some(before), Some(after)) = (before, after) else {
        return LicenseChange::UnknownSide;
    };
    let same = parse(before).zip(parse(after)).is_some_and(|(old, new)| equivalent(&old, &new));
    if before == after || same {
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

struct Grant<'a> {
    family: &'a str,
    version: &'a str,
    later: bool,
}

fn grant(requirement: &LicenseReq) -> Option<Grant<'_>> {
    let name = requirement.license.id()?.name;
    let later = matches!(requirement.license, LicenseItem::Spdx { or_later: true, .. })
        || name.ends_with(OR_LATER_SUFFIX);
    let stem = name.trim_end_matches(ONLY_SUFFIX).trim_end_matches(OR_LATER_SUFFIX);
    let mut parts = stem.rsplitn(2, '-');
    let version = parts.next()?;
    let family = parts.next()?;
    Some(Grant { family, version, later })
}

fn accepts(repository: &Grant<'_>, dependency: &Grant<'_>) -> bool {
    if repository.family == dependency.family {
        return repository.version == dependency.version
            || (dependency.later && dependency.version < repository.version)
            || (repository.later && repository.version < dependency.version);
    }
    repository.family == AFFERO_FAMILY
        && dependency.family == GENERAL_FAMILY
        && (dependency.version == AFFERO_COMBINABLE_VERSION || dependency.later)
}

fn fits(dependency: &Expression, repository: &Expression) -> bool {
    dependency.evaluate(|requirement| match requirement_kind(requirement) {
        LicenseKind::Permissive | LicenseKind::WeakCopyleft => true,
        LicenseKind::StrongCopyleft => repository.requirements().any(|held| {
            held.req.license.id() == requirement.license.id()
                || grant(&held.req)
                    .zip(grant(requirement))
                    .is_some_and(|(held, wanted)| accepts(&held, &wanted))
        }),
        LicenseKind::NotOpenSource | LicenseKind::Unknown => false,
    })
}

pub fn license_concern(
    license: Option<&str>,
    repository: Option<&str>,
    deny: Option<(&DenyLicenses, &str, &str)>,
) -> Option<LicenseConcern> {
    let Some(expression) = license.and_then(parse) else {
        return Some(LicenseConcern::Unknown);
    };
    let ruled =
        deny.and_then(|(rule, package, version)| rule.refuses(&expression, package, version));
    if let Some(refused) = ruled {
        return refused.then_some(LicenseConcern::RefusedByDenyToml);
    }
    match classify(license) {
        LicenseKind::NotOpenSource => Some(LicenseConcern::NotOpenSource),
        LicenseKind::Unknown => Some(LicenseConcern::Unknown),
        LicenseKind::StrongCopyleft => {
            let known = repository
                .filter(|held| classify(Some(held)) != LicenseKind::Unknown)
                .and_then(|held| Some((held, parse(held)?)));
            match known {
                Some((_, held)) if fits(&expression, &held) => None,
                Some((repository, _)) => Some(LicenseConcern::StrongerThanRepository {
                    repository: repository.to_owned(),
                }),
                None => Some(LicenseConcern::RepositoryUnknown),
            }
        }
        LicenseKind::Permissive | LicenseKind::WeakCopyleft => None,
    }
}
