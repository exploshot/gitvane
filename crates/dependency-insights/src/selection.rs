use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::{DependencyInsight, DependencyInsightSelector, MAX_DEPENDENCY_INSIGHTS};

const INVALID_LOOKUP: &str =
    "dependency lookup requires exactly one full identity and version match";

pub fn select(
    insights: Vec<DependencyInsight>,
    selector: &DependencyInsightSelector,
) -> Result<DependencyInsight> {
    selector.validated()?;
    let invalid = || Error::DependencyInsights {
        reason: DependencyInsightsRejection::AdvisoryRecordInvalid {
            identifier: INVALID_LOOKUP.to_owned(),
            detail: INVALID_LOOKUP.to_owned(),
        },
    };
    if insights.len() > MAX_DEPENDENCY_INSIGHTS {
        return Err(invalid());
    }
    let mut matches = insights.into_iter().filter(|row| selector.matches(row));
    let row = matches.next().ok_or_else(invalid)?;
    if matches.next().is_some() {
        return Err(invalid());
    }
    Ok(row)
}
