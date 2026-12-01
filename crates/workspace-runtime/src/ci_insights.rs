use std::collections::{BTreeMap, BTreeSet};

use shared_errors::{Error, Result};
use shared_types::repository_insights::{
    CI_INSIGHT_MAX_ATTEMPTS, CI_INSIGHT_SLOWEST_LIMIT, CI_INSIGHT_TREND_LIMIT,
    CI_STATUS_ATTEMPT_PREFIX,
};
use shared_types::{
    CiCheckAttempt, CiCheckTrend, CiDurationPoint, CiHeadDuration, CiInsights, CiInsightsReport,
    CiInsightsUnavailableReason, CiSlowJob,
};

const MAX_ID_BYTES: usize = 128;
const MAX_NAME_BYTES: usize = 256;
const MAX_BRANCH_BYTES: usize = 256;
const MAX_REPOSITORY_BYTES: usize = 1024;
const PERCENT: u32 = 100;
const SHA1_OID_HEX_BYTES: usize = 40;
const SHA256_OID_HEX_BYTES: usize = 64;
const INVALID_SCOPE: &str = "CI insight repository or branch is invalid";
const INVALID_ATTEMPT: &str = "CI insight check attempt is invalid";
const TOO_MANY_ATTEMPTS: &str = "CI insight check history exceeds its bound";
const SUCCESS: &str = "success";
const FAILURE: &str = "failure";
const TIMED_OUT: &str = "timedout";
const SKIPPED: &str = "skipped";

pub fn observe(
    database: &store::StoreHandle,
    repository_id: &str,
    branch: &str,
    number: u64,
    current_heads: &[String],
    incoming: &[CiCheckAttempt],
) -> Result<CiInsights> {
    let current = analyze(repository_id, branch, incoming)?;
    let merged = store::merge_ci_check_attempts(
        database,
        repository_id,
        branch,
        number,
        current_heads,
        incoming,
    )?;
    if matches!(current, CiInsights::Unavailable { .. }) {
        return Ok(current);
    }
    analyze(repository_id, branch, &merged)
}

pub fn analyze(
    repository_id: &str,
    branch: &str,
    attempts: &[CiCheckAttempt],
) -> Result<CiInsights> {
    if repository_id.is_empty()
        || repository_id.len() > MAX_REPOSITORY_BYTES
        || branch.is_empty()
        || branch.len() > MAX_BRANCH_BYTES
        || branch.chars().any(char::is_control)
    {
        return Err(Error::Validation { reason: INVALID_SCOPE.to_owned() });
    }
    if attempts.len() > CI_INSIGHT_MAX_ATTEMPTS {
        return Err(Error::Validation { reason: TOO_MANY_ATTEMPTS.to_owned() });
    }
    let mut unique = BTreeMap::new();
    for attempt in attempts {
        validate(attempt)?;
        unique.insert(attempt.id.clone(), attempt.clone());
    }
    if unique.is_empty() {
        return Ok(CiInsights::Unavailable { reason: CiInsightsUnavailableReason::NoCheckHistory });
    }
    if unique.values().any(|attempt| {
        matches!(attempt.conclusion.as_deref(), Some(SUCCESS | FAILURE | TIMED_OUT))
            && attempt.completed_at_seconds.is_none()
    }) {
        return Ok(CiInsights::Unavailable {
            reason: CiInsightsUnavailableReason::HistoryIncomplete,
        });
    }
    let mut by_name: BTreeMap<String, BTreeMap<String, Vec<CiCheckAttempt>>> = BTreeMap::new();
    let mut slowest = Vec::new();
    let mut attempts_by_name: BTreeMap<&str, Vec<&CiCheckAttempt>> = BTreeMap::new();
    for attempt in unique.values() {
        attempts_by_name.entry(attempt.name.as_str()).or_default().push(attempt);
        by_name
            .entry(attempt.name.clone())
            .or_default()
            .entry(attempt.head_oid.clone())
            .or_default()
            .push(attempt.clone());
        if let Some((completed, duration)) = duration(attempt) {
            slowest.push((
                completed,
                CiSlowJob {
                    name: attempt.name.clone(),
                    head_oid: attempt.head_oid.clone(),
                    duration_seconds: duration,
                },
            ));
        }
    }
    let mut checks = Vec::with_capacity(by_name.len());
    for (name, heads) in by_name {
        let mut observed_heads = 0_u32;
        let mut flaky_heads = 0_u32;
        let mut points = Vec::new();
        let mut head_durations = Vec::new();
        for (head_oid, runs) in heads {
            let head_start = points.len();
            let mut failures = BTreeSet::new();
            let mut successes = BTreeSet::new();
            for run in runs {
                match (run.conclusion.as_deref(), run.completed_at_seconds) {
                    (Some(FAILURE | TIMED_OUT), Some(at)) => {
                        failures.insert(at);
                    }
                    (Some(SUCCESS), Some(at)) => {
                        successes.insert(at);
                    }
                    _ => {}
                }
                if let Some((completed_at_seconds, duration_seconds)) = duration(&run) {
                    points.push(CiDurationPoint {
                        head_oid: head_oid.clone(),
                        completed_at_seconds,
                        duration_seconds,
                        conclusion: run.conclusion.clone(),
                        attempt: run.attempt,
                    });
                }
            }
            if let Some(longest) =
                points[head_start..].iter().max_by_key(|point| point.duration_seconds)
            {
                head_durations.push(CiHeadDuration {
                    head_oid: head_oid.clone(),
                    completed_at_seconds: longest.completed_at_seconds,
                    duration_seconds: longest.duration_seconds,
                });
            }
            if !failures.is_empty() || !successes.is_empty() {
                observed_heads += 1;
            }
            if failures.iter().any(|failed| successes.iter().any(|passed| passed > failed)) {
                flaky_heads += 1;
            }
        }
        points.sort_by(|left, right| {
            (left.completed_at_seconds, &left.head_oid)
                .cmp(&(right.completed_at_seconds, &right.head_oid))
        });
        head_durations.sort_by(|left, right| {
            (left.completed_at_seconds, &left.head_oid)
                .cmp(&(right.completed_at_seconds, &right.head_oid))
        });
        bounded_recent(&mut points);
        bounded_recent(&mut head_durations);
        let newest = newest_attempt(&attempts_by_name, &name);
        let flake_rate_percent = (flaky_heads * PERCENT).checked_div(observed_heads);
        checks.push(CiCheckTrend {
            name,
            observed_heads,
            flaky_heads,
            flake_rate_percent,
            duration_trend: points,
            head_durations,
            check_id: newest
                .filter(|attempt| !attempt.id.starts_with(CI_STATUS_ATTEMPT_PREFIX))
                .map(|attempt| attempt.id.clone()),
            workflow: newest.and_then(|attempt| attempt.workflow.clone()),
        });
    }
    slowest.sort_by(|left, right| {
        right.1.duration_seconds.cmp(&left.1.duration_seconds).then_with(|| {
            (&left.1.name, &left.1.head_oid, left.0).cmp(&(
                &right.1.name,
                &right.1.head_oid,
                right.0,
            ))
        })
    });
    slowest.truncate(CI_INSIGHT_SLOWEST_LIMIT);
    Ok(CiInsights::Ready(CiInsightsReport {
        repository_id: repository_id.to_owned(),
        branch: branch.to_owned(),
        observed_attempts: unique.len() as u32,
        checks,
        slowest_jobs: slowest.into_iter().map(|(_, job)| job).collect(),
    }))
}

fn bounded_recent<T>(items: &mut Vec<T>) {
    if items.len() > CI_INSIGHT_TREND_LIMIT {
        items.drain(..items.len() - CI_INSIGHT_TREND_LIMIT);
    }
}

fn recency(attempt: &CiCheckAttempt) -> Option<i64> {
    attempt.completed_at_seconds.max(attempt.started_at_seconds)
}

fn newest_attempt<'a>(
    attempts_by_name: &BTreeMap<&str, Vec<&'a CiCheckAttempt>>,
    name: &str,
) -> Option<&'a CiCheckAttempt> {
    attempts_by_name
        .get(name)?
        .iter()
        .copied()
        .max_by(|left, right| (recency(left), &left.id).cmp(&(recency(right), &right.id)))
}

fn validate(attempt: &CiCheckAttempt) -> Result<()> {
    let oid = &attempt.head_oid;
    if attempt.id.is_empty()
        || attempt.id.len() > MAX_ID_BYTES
        || attempt.name.is_empty()
        || attempt.name.len() > MAX_NAME_BYTES
        || attempt.name.chars().any(char::is_control)
        || attempt.workflow.as_ref().is_some_and(|workflow| {
            workflow.len() > MAX_NAME_BYTES || workflow.chars().any(char::is_control)
        })
        || !matches!(oid.len(), SHA1_OID_HEX_BYTES | SHA256_OID_HEX_BYTES)
        || !oid.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(Error::Validation { reason: INVALID_ATTEMPT.to_owned() });
    }
    Ok(())
}

fn duration(attempt: &CiCheckAttempt) -> Option<(i64, u64)> {
    if attempt.conclusion.as_deref() == Some(SKIPPED) {
        return None;
    }
    attempt.started_at_seconds.zip(attempt.completed_at_seconds).and_then(|(start, end)| {
        u64::try_from(end.checked_sub(start)?).ok().map(|span| (end, span))
    })
}
