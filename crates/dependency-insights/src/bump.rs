use semver::Version;
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_actions::{DependencyBumpPlan, LockRewriteBlocker};
use shared_types::dependency_insights::DependencyInsight;
use shared_types::{Ecosystem, ProjectFileWrite};

const OPERATOR_PREFIXES: [char; 3] = ['^', '~', '='];
const NPM_WILDCARDS: [&str; 2] = ["x", "X"];
const VERSION_PUNCTUATION: [char; 3] = ['.', '+', '-'];
const PNPM_LOCKFILE: &str = "pnpm-lock.yaml";
const SPAN_MISSING: &str = "the declaration has no manifest span";
const SPAN_MISMATCH: &str = "the manifest span no longer holds the declared requirement";
const REQUIREMENT_UNSUPPORTED: &str = "only single-comparator requirements can be bumped";
const TARGET_INVALID: &str = "the target version is not a plain version";
const ECOSYSTEM_READ_ONLY: &str = "versions in this ecosystem cannot be changed";
const TRANSITIVE_REASON: &str = "transitive packages are bumped by the resolver";

fn invalid(detail: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::BumpPlanInvalid { detail: detail.to_owned() },
    }
}

pub fn transitive_refusal(lockfile: &str, package: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::LockfileNeedsResolver {
            lockfile: lockfile.to_owned(),
            package: package.to_owned(),
            reason: TRANSITIVE_REASON.to_owned(),
        },
    }
}

fn lock_blocker(row: &DependencyInsight) -> LockRewriteBlocker {
    match &row.resolved {
        None => LockRewriteBlocker::LockfileAbsent,
        Some(resolved) if resolved.lockfile_path.ends_with(PNPM_LOCKFILE) => {
            LockRewriteBlocker::FormatUnsupported
        }
        Some(_) => LockRewriteBlocker::ResolutionChanges,
    }
}

fn plain_version(value: &str) -> bool {
    value.starts_with(|first: char| first.is_ascii_digit())
        && value.chars().all(|character| {
            character.is_ascii_alphanumeric() || VERSION_PUNCTUATION.contains(&character)
        })
}

fn single_comparator(declared: &str) -> Result<(&str, &str)> {
    let (operator, rest) = match declared.chars().next() {
        Some(first) if OPERATOR_PREFIXES.contains(&first) => declared.split_at(first.len_utf8()),
        _ => ("", declared),
    };
    if !plain_version(rest) {
        return Err(invalid(REQUIREMENT_UNSUPPORTED));
    }
    Ok((operator, rest))
}

fn npm_partial_operator(version: &str) -> &'static str {
    match version.split('.').take_while(|part| !NPM_WILDCARDS.contains(part)).count() {
        1 => "^",
        2 => "~",
        _ => "",
    }
}

fn requirement(declared: &str, ecosystem: Ecosystem, to: &str) -> Result<String> {
    let (mut operator, rest) = single_comparator(declared)?;
    if operator.is_empty() && ecosystem == Ecosystem::Npm {
        operator = npm_partial_operator(rest);
    }
    if !plain_version(to) {
        return Err(invalid(TARGET_INVALID));
    }
    Ok(format!("{operator}{to}"))
}

pub fn is_wanted_update(declared: &str, current: &str, wanted: &str) -> bool {
    let newer = matches!(
        (Version::parse(current), Version::parse(wanted)),
        (Ok(current), Ok(wanted)) if wanted > current
    );
    newer && single_comparator(declared).is_ok()
}

fn installed(row: &DependencyInsight) -> String {
    match &row.resolved {
        Some(resolved) => resolved.version.clone(),
        None => row.declared.raw.clone(),
    }
}

pub fn admits_bump_target(from: &str, to: &str) -> bool {
    let (Ok(current), Ok(target)) = (Version::parse(from), Version::parse(to)) else {
        return true;
    };
    target > current
}

fn refuse_not_newer(row: &DependencyInsight, from: &str, to: &str) -> Result<()> {
    if admits_bump_target(from, to) {
        return Ok(());
    }
    Err(Error::DependencyInsights {
        reason: DependencyInsightsRejection::BumpTargetNotNewer {
            package: row.identity.name.clone(),
            current: from.to_owned(),
            target: to.to_owned(),
        },
    })
}

pub fn plan_bump(
    row: &DependencyInsight,
    manifest_text: &str,
    to: &str,
) -> Result<DependencyBumpPlan> {
    if !row.identity.ecosystem.rewrites_manifests() {
        return Err(invalid(ECOSYSTEM_READ_ONLY));
    }
    let from = installed(row);
    refuse_not_newer(row, &from, to)?;
    let span = row.declared.span.ok_or_else(|| invalid(SPAN_MISSING))?;
    let (start, end) = (span.byte_start as usize, span.byte_end as usize);
    let quoted = manifest_text.get(start..end).ok_or_else(|| invalid(SPAN_MISMATCH))?;
    let quote = quoted.chars().next().filter(|quote| matches!(quote, '"' | '\''));
    let inner = quote
        .and_then(|quote| quoted.strip_prefix(quote)?.strip_suffix(quote))
        .ok_or_else(|| invalid(SPAN_MISMATCH))?;
    if inner != row.declared.raw {
        return Err(invalid(SPAN_MISMATCH));
    }
    let replacement = requirement(inner, row.identity.ecosystem, to)?;
    let mut content = String::with_capacity(manifest_text.len() + replacement.len());
    content.push_str(&manifest_text[..start]);
    content.push_str(&quoted[..1]);
    content.push_str(&replacement);
    content.push_str(&quoted[quoted.len() - 1..]);
    content.push_str(&manifest_text[end..]);
    Ok(DependencyBumpPlan {
        identity: row.identity.clone(),
        from,
        to: to.to_owned(),
        files: vec![ProjectFileWrite {
            path: row.identity.manifest_path.clone(),
            content,
            preimage: Some(manifest_text.to_owned()),
        }],
        lockfile: lock_blocker(row),
    })
}
