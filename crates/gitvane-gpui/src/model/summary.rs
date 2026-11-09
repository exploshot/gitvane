use workspace_runtime::dashboard_view::{AttentionCoverage, Count, DashboardSummary, ViewFilter};

use crate::copy;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummaryTabView {
    pub filter: ViewFilter,
    pub label: &'static str,
    pub count: String,
    pub detail: String,
    pub selected: bool,
    pub enabled: bool,
}

fn count_text(count: Count) -> String {
    match count {
        Count::Known(value) => value.to_string(),
        Count::Unknown => copy::UNKNOWN.to_owned(),
    }
}

fn label_of(filter: ViewFilter) -> &'static str {
    match filter {
        ViewFilter::Repositories => copy::SUMMARY_REPOSITORIES,
        ViewFilter::Attention => copy::SUMMARY_ATTENTION,
        ViewFilter::AwaitingReview => copy::SUMMARY_AWAITING_REVIEW,
        ViewFilter::Authored => copy::SUMMARY_AUTHORED,
    }
}

fn count_of(summary: &DashboardSummary, filter: ViewFilter) -> String {
    match filter {
        ViewFilter::Repositories => count_text(summary.repositories()),
        ViewFilter::Attention => count_text(summary.attention_count()),
        ViewFilter::AwaitingReview | ViewFilter::Authored => copy::UNKNOWN.to_owned(),
    }
}

fn detail_of(summary: &DashboardSummary, filter: ViewFilter) -> String {
    match filter {
        ViewFilter::Repositories => copy::repositories_checked(summary.ready, summary.total),
        ViewFilter::Attention => match summary.attention_coverage() {
            AttentionCoverage::Refreshing => copy::UNKNOWN.to_owned(),
            AttentionCoverage::Complete { total } => copy::attention_of_total(total),
            AttentionCoverage::Partial { checked } => copy::attention_of_checked(checked),
        },
        ViewFilter::AwaitingReview | ViewFilter::Authored => copy::UNKNOWN.to_owned(),
    }
}

pub(crate) fn summary_tabs(
    summary: &DashboardSummary,
    selected: ViewFilter,
) -> Vec<SummaryTabView> {
    ViewFilter::ALL
        .iter()
        .map(|&filter| SummaryTabView {
            filter,
            label: label_of(filter),
            count: count_of(summary, filter),
            detail: detail_of(summary, filter),
            selected: filter == selected,
            enabled: match filter {
                ViewFilter::Repositories | ViewFilter::Attention => summary.selectable(filter),
                ViewFilter::AwaitingReview | ViewFilter::Authored => false,
            },
        })
        .collect()
}
