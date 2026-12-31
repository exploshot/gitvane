use crate::symbols;
use chrono::{DateTime, Days, Local, NaiveDate};
use gitvane_core::agent_run_setup::ACCOUNT_DEFAULT_MODEL;
use shared_errors::{AgentHistoryRejection, Error, Result};
use shared_types::AgentRun;
use shared_types::model_pool_history::{ModelPoolBinding, ModelPoolObservability};
use shared_types::repository_insights::AgentTypeRunStats;
use workspace_runtime::agent_stats::merge_agent_type_stats;

use super::agent_runs::{AgentRunsModel, cost_label, run_kind_label, sum_reported, usage_totals};
use super::flow_runs::{MILLIS_PER_SECOND, elapsed_label};
use super::insights::group_thousands;
use super::run_account::RunAccount;
use crate::copy;
use crate::messages::escape_control;
use crate::theme;

const PERCENT_FULL: u64 = 100;
const LIST_SEPARATOR: &str = ", ";
const MIDNIGHT_GAP_HOURS: u32 = 1;

pub const KIND_HEADERS: [::texts::Text; 6] = [
    copy::AGENT_USAGE_COLUMN_KIND,
    copy::AGENT_USAGE_RUNS,
    copy::AGENT_USAGE_SUCCESS,
    copy::AGENT_USAGE_COLUMN_DURATION,
    copy::AGENT_USAGE_TOKENS,
    copy::AGENT_USAGE_COST,
];
pub type StatsRow = [String; 6];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageDay {
    pub label: String,
    pub runs: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UsageView {
    pub summary: String,
    pub runs: u64,
    pub days: Vec<UsageDay>,
    pub kinds: Vec<StatsRow>,
}

fn percent(part: u64, whole: u64) -> Option<u8> {
    let value = part.saturating_mul(PERCENT_FULL).checked_div(whole)?;
    u8::try_from(value.min(PERCENT_FULL)).ok()
}

fn known<T>(value: Option<T>, text: impl FnOnce(T) -> String) -> String {
    value.map_or_else(|| symbols::AGENT_USAGE_UNKNOWN.to_owned(), text)
}

fn success_text(completed: u64, finished: u64) -> String {
    known(percent(completed, finished), copy::percent_label)
}

fn duration_text(total_ms: u64, measured: u64) -> String {
    let average = total_ms.checked_div(measured).and_then(|millis| i64::try_from(millis).ok());
    known(average, |millis| elapsed_label(millis / MILLIS_PER_SECOND))
}

fn finished(stats: &AgentTypeRunStats) -> u64 {
    stats.completed_count + stats.failed_count + stats.cancelled_count
}

fn kind_row(stats: &AgentTypeRunStats) -> StatsRow {
    [
        run_kind_label(stats.kind).to_owned(),
        stats.run_count.to_string(),
        success_text(stats.completed_count, finished(stats)),
        duration_text(stats.total_duration_ms, stats.measured_duration_count),
        known(sum_reported([stats.input_tokens, stats.output_tokens].into_iter()), group_thousands),
        known(cost_label(stats.cost_micros_usd, [stats]), |cost| cost),
    ]
}

fn day_of(run: &AgentRun) -> Option<NaiveDate> {
    DateTime::from_timestamp_millis(run.created_at_ms)
        .map(|started| started.with_timezone(&Local).date_naive())
}

pub fn throughput_window_start_ms() -> Result<i64> {
    let invalid_window = || Error::AgentHistory { reason: AgentHistoryRejection::InvalidWindow };
    let first = Local::now()
        .date_naive()
        .checked_sub_days(Days::new(theme::AGENT_USAGE_DAYS as u64 - 1))
        .ok_or_else(invalid_window)?;
    (0..=MIDNIGHT_GAP_HOURS)
        .filter_map(|hour| first.and_hms_opt(hour, 0, 0))
        .find_map(|start| start.and_local_timezone(Local).earliest())
        .map(|start| start.timestamp_millis())
        .ok_or_else(invalid_window)
}

fn days(model: &AgentRunsModel, today: NaiveDate) -> Vec<UsageDay> {
    let mut window: Vec<NaiveDate> = std::iter::successors(Some(today), NaiveDate::pred_opt)
        .take(theme::AGENT_USAGE_DAYS)
        .collect();
    window.reverse();
    window
        .into_iter()
        .map(|day| {
            let started = || {
                let scoped = model.runs().iter().filter(|run| model.in_scope(run));
                scoped.filter(move |run| day_of(run) == Some(day))
            };
            UsageDay {
                label: day.format(copy::AGENT_USAGE_DAY_FORMAT.as_str()).to_string(),
                runs: started().map(|_| 1).sum(),
            }
        })
        .collect()
}

pub fn usage_view(model: &AgentRunsModel) -> Option<UsageView> {
    let merged =
        merge_agent_type_stats(model.scoped_stats().flat_map(|stats| &stats.by_agent_type));
    let rows = &match merged {
        Ok(rows) => rows,
        Err(error) => {
            tracing::warn!(%error, "the agent usage cannot be added up");
            return None;
        }
    };
    let runs: u64 = rows.iter().map(|row| row.run_count).sum();
    if runs == 0 {
        return None;
    }
    let failed: u64 = rows.iter().map(|row| row.failed_count).sum();
    let (tokens, cost) = usage_totals(rows);
    Some(UsageView {
        summary: copy::agent_usage_summary(runs, tokens, cost_label(cost, rows), failed),
        runs,
        days: days(model, Local::now().date_naive()),
        kinds: rows.iter().map(kind_row).collect(),
    })
}

fn binding_text(binding: &ModelPoolBinding, accounts: &[RunAccount]) -> String {
    let account = accounts.iter().find(|account| account.id == binding.account_id);
    let model = binding.model.as_deref().filter(|model| *model != ACCOUNT_DEFAULT_MODEL);
    let limited = binding.limit_signal.as_ref().map(|_| copy::AGENT_MODEL_POOL_LIMITED.as_str());
    let provider = account
        .map(|account| account.plain_name.as_str())
        .or_else(|| binding.vendor.as_deref().map(copy::agent_vendor_name));
    [provider, model, limited]
        .into_iter()
        .flatten()
        .map(escape_control)
        .collect::<Vec<_>>()
        .join(LIST_SEPARATOR)
}

pub fn pool_account(pool: &ModelPoolObservability, accounts: &[RunAccount]) -> Option<String> {
    let ModelPoolObservability::Available { bindings, .. } = pool else {
        return None;
    };
    let text = binding_text(bindings.first()?, accounts);
    (!text.is_empty()).then_some(text)
}
