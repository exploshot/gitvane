use std::collections::BTreeSet;

use shared_types::{LicenseChange, LicenseConcern, LicenseKind, license_within_cap};
use spdx::expression::{ExprNode, Operator};
use spdx::{Expression, LicenseReq, ParseMode};

use crate::deny_toml::DenyLicenses;

const PARSE_MODE: ParseMode =
    ParseMode { allow_imprecise_license_names: false, allow_unknown: true, ..ParseMode::LAX };
const PROPRIETARY: &str = "UNLICENSED";
const COMMONS_CLAUSE: &str = "Commons-Clause";
const NOT_OPEN_SOURCE: [&str; 6] =
    ["BUSL-", "Elastic-", "SSPL-", "CC-BY-NC", "CC-BY-ND", "PolyForm-"];
const WEAK_COPYLEFT: [&str; 6] = ["LGPL-", "MPL-", "EPL-", "CDDL-", "CPL-", "MS-RL"];
const PERMISSIVE_UNFLAGGED: [&str; 3] = ["CC-BY-", "CDLA-Permissive-", "curl"];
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
    } else if id.is_copyleft() {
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
