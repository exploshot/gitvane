use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Datelike, Months, NaiveDate, Utc};
use shared_types::repository_insights::{
    ActivityCommit, ActivityDay, ActivityGrouping, ActivityPunch, ActivityQuery, ActivitySelection,
    ActivityUnavailableReason, ActivityVolume, RepositoryActivity,
};

use crate::copy;
use crate::element_ids::{
    INSIGHTS_GROUP_DAY_SLUG, INSIGHTS_GROUP_MONTH_SLUG, INSIGHTS_GROUP_WEEK_SLUG,
    INSIGHTS_PRESET_ALL_SLUG,
};
use crate::model::short_oid;
use crate::model::times::fetched_label;
use crate::model::{Axis, axis_fraction, nice_axis, sparkline};
use crate::theme;
use workspace_runtime::repository_insights::{MAX_RANGE_DAYS, period_start};

pub const DAY_SECONDS: i64 = 86_400;
pub const CALENDAR_DAYS: i64 = 366;
pub const CALENDAR_CELLS: usize = CALENDAR_DAYS as usize;
pub const SELECTION_LIMIT: u32 = 200;
pub const LARGEST_INITIAL_LIMIT: usize = 10;
pub const POLL_INTERVAL: Duration = Duration::from_millis(1000);
const EPOCH_WEEKDAY_OFFSET: i64 = 3;
pub const PUNCH_HOURS: usize = 24;
const WEEKDAYS: usize = 7;
const HEAT_LEVELS: usize = 4;
const WEEK_LAST_OFFSET: i64 = 6;
const UNIX_EPOCH_DAYS_FROM_CE: i64 = 719_163;
const AXIS_DAY_FORMAT: &str = "%b %-d";
const AXIS_MONTH_FORMAT: &str = "%b %y";
const DATE_FORMAT: &str = "%Y-%m-%d";
const QUIET_DAY_COMMITS: u64 = 0;
const QUIET_PERIOD: (u64, u64, u64) = (0, 0, 0);
const PRESET_MONTH_DAYS: i64 = 30;
const PRESET_QUARTER_DAYS: i64 = 90;
const PRESET_YEAR_DAYS: i64 = 365;
const LARGEST_EXPANDED_LIMIT: usize = usize::MAX;
const THOUSANDS_GROUP: usize = 3;
const THOUSANDS_SEPARATOR: char = ',';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsightsPreset {
    Month,
    Quarter,
    Year,
    All,
}

impl InsightsPreset {
    pub const ALL: [Self; 4] = [Self::Month, Self::Quarter, Self::Year, Self::All];

    pub fn slug(self) -> String {
        match self {
            Self::All => INSIGHTS_PRESET_ALL_SLUG.to_owned(),
            _ => self.days().to_string(),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Month => copy::INSIGHTS_RANGE_30,
            Self::Quarter => copy::INSIGHTS_RANGE_90,
            Self::Year => copy::INSIGHTS_RANGE_YEAR,
            Self::All => copy::INSIGHTS_RANGE_ALL,
        }
    }

    pub fn days(self) -> i64 {
        match self {
            Self::Month => PRESET_MONTH_DAYS,
            Self::Quarter => PRESET_QUARTER_DAYS,
            Self::Year => PRESET_YEAR_DAYS,
            Self::All => MAX_RANGE_DAYS,
        }
    }

    fn grouping(self, current: ActivityGrouping) -> ActivityGrouping {
        match self {
            Self::All => ActivityGrouping::Month,
            _ => current,
        }
    }
}

pub fn grouping_slug(grouping: ActivityGrouping) -> &'static str {
    match grouping {
        ActivityGrouping::Day => INSIGHTS_GROUP_DAY_SLUG,
        ActivityGrouping::Week => INSIGHTS_GROUP_WEEK_SLUG,
        ActivityGrouping::Month => INSIGHTS_GROUP_MONTH_SLUG,
    }
}

pub fn grouping_label(grouping: ActivityGrouping) -> &'static str {
    match grouping {
        ActivityGrouping::Day => copy::INSIGHTS_GROUP_DAY,
        ActivityGrouping::Week => copy::INSIGHTS_GROUP_WEEK,
        ActivityGrouping::Month => copy::INSIGHTS_GROUP_MONTH,
    }
}

pub const GROUPINGS: [ActivityGrouping; 3] =
    [ActivityGrouping::Day, ActivityGrouping::Week, ActivityGrouping::Month];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsightsPick {
    Day(i64),
    Punch { weekday: u8, hour: u8 },
    Period(i64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InsightsAction {
    Refresh,
    Preset(InsightsPreset),
    Group(ActivityGrouping),
    Pick(InsightsPick),
    ClearPick,
    ShowMoreLargest,
    LoadMoreMatches,
    OpenCommit(String),
    ToggleSection(InsightsSection),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsightsSection {
    Ci,
    Dependencies,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Range {
    Preset(InsightsPreset),
    Custom { from: i64, through: i64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LoadedWindow {
    from: i64,
    through: i64,
    grouping: ActivityGrouping,
    full_history: bool,
}

#[derive(Debug)]
struct Loaded {
    window: LoadedWindow,
    activity: RepositoryActivity,
}

#[derive(Debug)]
pub struct InsightsModel {
    open: bool,
    range: Range,
    grouping: ActivityGrouping,
    from_draft: String,
    through_draft: String,
    pick: Option<InsightsPick>,
    match_pages: u32,
    largest_limit: usize,
    loaded: Option<Loaded>,
    pending: Option<LoadedWindow>,
    failed: bool,
    generation: u64,
    job: Rc<Cell<Option<u64>>>,
    reported_unavailable: Option<&'static str>,
    updated_millis: Option<i64>,
    ci_open: bool,
    dependencies_open: bool,
}

impl Default for InsightsModel {
    fn default() -> Self {
        Self {
            open: false,
            range: Range::Preset(InsightsPreset::Year),
            grouping: ActivityGrouping::Week,
            from_draft: String::new(),
            through_draft: String::new(),
            pick: None,
            match_pages: 1,
            largest_limit: LARGEST_INITIAL_LIMIT,
            loaded: None,
            pending: None,
            failed: false,
            generation: 0,
            job: Rc::default(),
            reported_unavailable: None,
            updated_millis: None,
            ci_open: false,
            dependencies_open: false,
        }
    }
}

pub fn epoch_day(now: SystemTime) -> i64 {
    DateTime::<Utc>::from(now).timestamp().div_euclid(DAY_SECONDS)
}

fn date_from_day(day: i64) -> Option<NaiveDate> {
    i32::try_from(day + UNIX_EPOCH_DAYS_FROM_CE).ok().and_then(NaiveDate::from_num_days_from_ce_opt)
}

fn day_from_date(date: NaiveDate) -> i64 {
    i64::from(date.num_days_from_ce()) - UNIX_EPOCH_DAYS_FROM_CE
}

pub fn day_label(day: i64) -> Option<String> {
    date_from_day(day).map(|date| date.format(DATE_FORMAT).to_string())
}

pub fn parse_day(text: &str) -> Option<i64> {
    NaiveDate::parse_from_str(text.trim(), DATE_FORMAT).ok().map(day_from_date)
}

pub fn period_through(start: i64, grouping: ActivityGrouping) -> Option<i64> {
    match grouping {
        ActivityGrouping::Day => Some(start),
        ActivityGrouping::Week => Some(start + WEEK_LAST_OFFSET),
        ActivityGrouping::Month => date_from_day(start)?
            .with_day(1)?
            .checked_add_months(Months::new(1))
            .map(|next| day_from_date(next) - 1),
    }
}

pub fn heat_level(commits: u64, peak: u64) -> usize {
    if commits == 0 || peak == 0 {
        return 0;
    }
    let ratio = (commits as f64).ln_1p() / (peak as f64).ln_1p();
    ((ratio * HEAT_LEVELS as f64).ceil() as usize).clamp(1, HEAT_LEVELS)
}

pub fn weekday_row(day: i64) -> usize {
    (day + EPOCH_WEEKDAY_OFFSET).rem_euclid(WEEKDAYS as i64) as usize
}

pub fn group_thousands(value: u64) -> String {
    let digits = value.to_string();
    let lead = digits.len() % THOUSANDS_GROUP;
    let mut grouped = String::with_capacity(digits.len() * 2);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (index + THOUSANDS_GROUP - lead).is_multiple_of(THOUSANDS_GROUP) {
            grouped.push(THOUSANDS_SEPARATOR);
        }
        grouped.push(digit);
    }
    grouped
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatTone {
    Neutral,
    Positive,
    Negative,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StatTile {
    pub label: &'static str,
    pub value: String,
    pub tone: StatTone,
    pub spark: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CalendarCell {
    pub day: i64,
    pub commits: u64,
    pub opacity: f32,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PunchCell {
    pub weekday: u8,
    pub hour: u8,
    pub commits: u64,
    pub opacity: f32,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BarCell {
    pub start_day: i64,
    pub date: String,
    pub axis_label: String,
    pub commits: u64,
    pub additions: u64,
    pub deletions: u64,
    pub commits_fraction: f32,
    pub additions_fraction: f32,
    pub deletions_fraction: f32,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitLine {
    pub oid: String,
    pub sha: String,
    pub summary: String,
    pub byline: String,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InsightsReady {
    pub counts_complete: bool,
    pub lines_complete: bool,
    pub volume_summary: String,
    pub churn_summary: String,
    pub stats: Vec<StatTile>,
    pub calendar: Vec<Vec<Option<CalendarCell>>>,
    pub calendar_months: Vec<Option<&'static str>>,
    pub volume_axis: Axis,
    pub churn_axis: Axis,
    pub punch: Vec<PunchCell>,
    pub volume: Vec<BarCell>,
    pub largest: Vec<CommitLine>,
    pub largest_more: bool,
    pub selection: Option<String>,
    pub matches: Option<Vec<CommitLine>>,
    pub matches_more: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InsightsBody {
    Loading,
    Empty,
    Unavailable,
    Ready(Box<InsightsReady>),
}

fn commit_line(commit: &ActivityCommit) -> CommitLine {
    let date = day_label(commit.timestamp.div_euclid(DAY_SECONDS));
    CommitLine {
        oid: commit.sha.clone(),
        sha: short_oid(&commit.sha),
        summary: commit.summary.clone(),
        byline: copy::insights_byline(&commit.author, date.as_deref()),
        additions: commit.additions,
        deletions: commit.deletions,
    }
}

fn unavailable_line(reason: ActivityUnavailableReason) -> &'static str {
    match reason {
        ActivityUnavailableReason::Repository => copy::INSIGHTS_UNAVAILABLE_REPOSITORY,
        ActivityUnavailableReason::RemoteSession => copy::INSIGHTS_UNAVAILABLE_REMOTE,
        ActivityUnavailableReason::HistoryIndex => copy::INSIGHTS_UNAVAILABLE_INDEX,
        ActivityUnavailableReason::Cache => copy::INSIGHTS_UNAVAILABLE_CACHE,
    }
}

fn axis_label(day: i64, grouping: ActivityGrouping) -> Option<String> {
    let format = match grouping {
        ActivityGrouping::Month => AXIS_MONTH_FORMAT,
        ActivityGrouping::Day | ActivityGrouping::Week => AXIS_DAY_FORMAT,
    };
    date_from_day(day).map(|date| date.format(format).to_string())
}

fn month_labels(columns: &[Vec<Option<CalendarCell>>]) -> Vec<Option<&'static str>> {
    let mut previous = None;
    columns
        .iter()
        .map(|column| {
            let month = column
                .iter()
                .flatten()
                .next()
                .and_then(|cell| date_from_day(cell.day))
                .map(|date| date.month0() as usize);
            let label = match (month, previous) {
                (Some(month), last) if last != Some(month) => {
                    copy::INSIGHTS_MONTHS.get(month).copied()
                }
                _ => None,
            };
            previous = month.or(previous);
            label
        })
        .collect()
}

impl InsightsModel {
    pub fn open(&mut self) {
        self.open = true;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.generation += 1;
        self.reported_unavailable = None;
    }

    pub fn grouping(&self) -> ActivityGrouping {
        self.grouping
    }

    pub fn preset(&self) -> Option<InsightsPreset> {
        match self.range {
            Range::Preset(preset) => Some(preset),
            Range::Custom { .. } => None,
        }
    }

    pub fn from_draft(&self) -> &str {
        &self.from_draft
    }

    pub fn through_draft(&self) -> &str {
        &self.through_draft
    }

    pub fn set_preset(&mut self, preset: InsightsPreset) {
        self.range = Range::Preset(preset);
        self.grouping = preset.grouping(self.grouping);
        self.from_draft.clear();
        self.through_draft.clear();
        self.reset_selection();
    }

    pub fn set_from_draft(&mut self, text: String) {
        self.from_draft = text;
        self.apply_custom();
    }

    pub fn set_through_draft(&mut self, text: String) {
        self.through_draft = text;
        self.apply_custom();
    }

    fn apply_custom(&mut self) {
        if let (Some(from), Some(through)) =
            (parse_day(&self.from_draft), parse_day(&self.through_draft))
            && from <= through
        {
            self.range = Range::Custom { from, through };
            self.reset_selection();
        }
    }

    pub fn set_grouping(&mut self, grouping: ActivityGrouping) {
        self.grouping = grouping;
        self.reset_selection();
    }

    pub fn pick(&mut self, pick: InsightsPick) {
        self.pick = Some(pick);
        self.match_pages = 1;
    }

    pub fn clear_pick(&mut self) {
        self.pick = None;
        self.match_pages = 1;
    }

    fn reset_selection(&mut self) {
        self.clear_pick();
        self.largest_limit = LARGEST_INITIAL_LIMIT;
    }

    pub fn show_more_largest(&mut self) {
        self.largest_limit = LARGEST_EXPANDED_LIMIT;
    }

    pub fn load_more_matches(&mut self) {
        self.match_pages += 1;
    }

    fn bounds(&self, today: i64) -> (i64, i64) {
        match self.range {
            Range::Preset(preset) => (today - preset.days() + 1, today),
            Range::Custom { from, through } => (from, through),
        }
    }

    fn selection(&self, today: i64) -> Option<ActivitySelection> {
        let (from, through) = self.bounds(today);
        let limit = SELECTION_LIMIT * self.match_pages;
        Some(match self.pick? {
            InsightsPick::Day(day) => ActivitySelection {
                from_day: day,
                through_day: day,
                weekday: None,
                hour: None,
                offset: 0,
                limit,
            },
            InsightsPick::Punch { weekday, hour } => ActivitySelection {
                from_day: from,
                through_day: through,
                weekday: Some(weekday),
                hour: Some(hour),
                offset: 0,
                limit,
            },
            InsightsPick::Period(start) => ActivitySelection {
                from_day: start.max(from),
                through_day: period_through(start, self.grouping)?.min(through),
                weekday: None,
                hour: None,
                offset: 0,
                limit,
            },
        })
    }

    pub fn query(&self, today: i64) -> ActivityQuery {
        let (from_day, through_day) = self.bounds(today);
        ActivityQuery {
            from_day,
            through_day,
            grouping: self.grouping,
            selection: self.selection(today),
        }
    }

    pub fn is_current(&self, generation: u64) -> bool {
        self.open && generation == self.generation
    }

    fn window(&self, today: i64) -> LoadedWindow {
        let (from, through) = self.bounds(today);
        LoadedWindow {
            from,
            through,
            grouping: self.grouping,
            full_history: matches!(self.range, Range::Preset(InsightsPreset::All)),
        }
    }

    pub fn begin_load(&mut self, today: i64) -> u64 {
        self.generation += 1;
        self.pending = Some(self.window(today));
        self.generation
    }

    pub fn apply(&mut self, generation: u64, activity: RepositoryActivity) -> bool {
        if !self.is_current(generation) {
            return false;
        }
        self.loaded = self.pending.map(|window| Loaded { window, activity });
        self.updated_millis = Some(DateTime::<Utc>::from(SystemTime::now()).timestamp_millis());
        self.failed = false;
        true
    }

    pub fn fail(&mut self, generation: u64) -> bool {
        if !self.is_current(generation) {
            return false;
        }
        self.loaded = None;
        self.failed = true;
        true
    }

    pub fn needs_poll(&self) -> bool {
        matches!(
            self.loaded.as_ref().map(|loaded| &loaded.activity),
            Some(RepositoryActivity::Building)
                | Some(RepositoryActivity::Ready { is_complete: false, .. })
        )
    }

    pub fn updated_label(&self) -> Option<String> {
        self.updated_millis.map(|millis| fetched_label(Some(millis)))
    }

    pub fn toggle_section(&mut self, section: InsightsSection) {
        match section {
            InsightsSection::Ci => self.ci_open = !self.ci_open,
            InsightsSection::Dependencies => self.dependencies_open = !self.dependencies_open,
        }
    }

    pub fn section_open(&self, section: InsightsSection) -> bool {
        match section {
            InsightsSection::Ci => self.ci_open,
            InsightsSection::Dependencies => self.dependencies_open,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn job(&self) -> Option<u64> {
        self.job.get()
    }

    pub fn set_job(&self, job: u64) {
        self.job.set(Some(job));
    }

    pub fn take_job(&self) -> Option<u64> {
        self.job.take()
    }

    pub fn job_cell(&self) -> Rc<Cell<Option<u64>>> {
        Rc::clone(&self.job)
    }

    pub fn changed_unavailable_line(&mut self) -> Option<&'static str> {
        let line = match self.loaded.as_ref().map(|loaded| &loaded.activity) {
            Some(RepositoryActivity::Unavailable { reason }) => Some(unavailable_line(*reason)),
            _ => None,
        };
        if line == self.reported_unavailable {
            return None;
        }
        self.reported_unavailable = line;
        line
    }

    pub fn body(&self, today: i64) -> InsightsBody {
        match self.loaded.as_ref() {
            None if self.failed => InsightsBody::Unavailable,
            None => InsightsBody::Loading,
            Some(Loaded { activity: RepositoryActivity::Building, .. }) => InsightsBody::Loading,
            Some(Loaded { activity: RepositoryActivity::Unavailable { .. }, .. }) => {
                InsightsBody::Unavailable
            }
            Some(Loaded {
                window,
                activity:
                    RepositoryActivity::Ready {
                        is_complete,
                        counts_complete,
                        lines_complete,
                        calendar,
                        punch_card,
                        volume,
                        largest,
                        matches,
                        ..
                    },
            }) => {
                let commits: u64 = calendar.iter().map(|day| day.commits).sum();
                if commits == 0 && *is_complete {
                    return InsightsBody::Empty;
                }
                let additions: u64 = calendar.iter().map(|day| day.additions).sum();
                let deletions: u64 = calendar.iter().map(|day| day.deletions).sum();
                let peak_commits = volume.iter().map(|period| period.commits).fold(0, u64::max);
                let peak_lines = volume
                    .iter()
                    .map(|period| period.additions + period.deletions)
                    .fold(0, u64::max);
                let volume_axis = nice_axis(peak_commits);
                let churn_axis = nice_axis(peak_lines);
                let calendar_cells = self.calendar_grid(calendar, window);
                InsightsBody::Ready(Box::new(InsightsReady {
                    counts_complete: *counts_complete,
                    lines_complete: *lines_complete,
                    volume_summary: copy::insights_volume_summary(&group_thousands(commits)),
                    churn_summary: copy::insights_churn_summary(
                        &group_thousands(additions),
                        &group_thousands(deletions),
                    ),
                    stats: stat_tiles(calendar, (commits, additions, deletions), *lines_complete),
                    calendar_months: month_labels(&calendar_cells),
                    calendar: calendar_cells,
                    punch: self.punch_cells(punch_card),
                    volume: self.volume_bars(volume, window, &volume_axis, &churn_axis),
                    volume_axis,
                    churn_axis,
                    largest: largest.iter().take(self.largest_limit).map(commit_line).collect(),
                    largest_more: largest.len() > self.largest_limit,
                    selection: self.selection_label(today),
                    matches: matches
                        .as_ref()
                        .map(|found| found.commits.iter().map(commit_line).collect()),
                    matches_more: matches.as_ref().is_some_and(|found| found.has_more),
                }))
            }
        }
    }

    fn calendar_grid(
        &self,
        calendar: &[ActivityDay],
        window: &LoadedWindow,
    ) -> Vec<Vec<Option<CalendarCell>>> {
        let through = window.through;
        let start = through - (CALENDAR_DAYS - 1);
        let peak_day = calendar.iter().map(|day| day.commits).fold(0, u64::max);
        let picked_day = match self.pick {
            Some(InsightsPick::Day(day)) => Some(day),
            _ => None,
        };
        let mut counts = [QUIET_DAY_COMMITS; CALENDAR_CELLS];
        for entry in calendar.iter().filter(|entry| (start..=through).contains(&entry.day)) {
            counts[(entry.day - start) as usize] = entry.commits;
        }
        let lead = weekday_row(start);
        let columns = (lead + CALENDAR_CELLS).div_ceil(WEEKDAYS);
        let cells: Vec<Option<CalendarCell>> = std::iter::repeat_n(None, lead)
            .chain(counts.iter().zip(start..).map(|(&commits, day)| {
                Some(CalendarCell {
                    day,
                    commits,
                    opacity: theme::INSIGHTS_HEAT_OPACITY[heat_level(commits, peak_day)],
                    selected: picked_day == Some(day),
                })
            }))
            .chain(std::iter::repeat(None))
            .take(columns * WEEKDAYS)
            .collect();
        cells.chunks(WEEKDAYS).map(<[_]>::to_vec).collect()
    }

    fn punch_cells(&self, punch_card: &[ActivityPunch]) -> Vec<PunchCell> {
        let peak_punch = punch_card.iter().map(|cell| cell.commits).fold(0, u64::max);
        let picked_punch = match self.pick {
            Some(InsightsPick::Punch { weekday, hour }) => Some((weekday, hour)),
            _ => None,
        };
        punch_card
            .iter()
            .map(|cell| PunchCell {
                weekday: cell.weekday,
                hour: cell.hour,
                commits: cell.commits,
                opacity: theme::INSIGHTS_HEAT_OPACITY[heat_level(cell.commits, peak_punch)],
                selected: picked_punch == Some((cell.weekday, cell.hour)),
            })
            .collect()
    }

    fn volume_bars(
        &self,
        volume: &[ActivityVolume],
        window: &LoadedWindow,
        volume_axis: &Axis,
        churn_axis: &Axis,
    ) -> Vec<BarCell> {
        let LoadedWindow { from, through, grouping, full_history } = *window;
        let first_day = if full_history {
            volume.iter().map(|period| period.start_day).min()
        } else {
            Some(from)
        };
        let by_start: HashMap<i64, &ActivityVolume> =
            volume.iter().map(|period| (period.start_day, period)).collect();
        let picked_period = match self.pick {
            Some(InsightsPick::Period(start)) => Some(start),
            _ => None,
        };
        std::iter::successors(first_day.map(|day| period_start(day, grouping)), |&start| {
            period_through(start, grouping).map(|last| last + 1)
        })
        .take_while(|&start| start <= through)
        .filter_map(|start| {
            let date = day_label(start)?;
            let axis_label = axis_label(start, grouping)?;
            let (commits, additions, deletions) = match by_start.get(&start) {
                Some(period) => (period.commits, period.additions, period.deletions),
                None => QUIET_PERIOD,
            };
            Some(BarCell {
                start_day: start,
                date,
                axis_label,
                commits,
                additions,
                deletions,
                commits_fraction: axis_fraction(commits, volume_axis),
                additions_fraction: axis_fraction(additions, churn_axis),
                deletions_fraction: axis_fraction(deletions, churn_axis),
                selected: picked_period == Some(start),
            })
        })
        .collect()
    }

    fn selection_label(&self, today: i64) -> Option<String> {
        let selection = self.selection(today)?;
        let from = day_label(selection.from_day)?;
        let mut label = if selection.from_day == selection.through_day {
            from
        } else {
            copy::insights_selected_days(&from, &day_label(selection.through_day)?)
        };
        if let (Some(weekday), Some(hour)) = (selection.weekday, selection.hour) {
            label.push_str(&copy::insights_selected_slot(
                copy::INSIGHTS_WEEKDAYS[usize::from(weekday) % WEEKDAYS],
                hour,
            ));
        }
        Some(label)
    }
}

fn spark_of(calendar: &[ActivityDay], value: fn(&ActivityDay) -> u64) -> Vec<f32> {
    let points: Vec<(i64, u64)> = calendar.iter().map(|day| (day.day, value(day))).collect();
    sparkline(&points)
}

fn stat_tiles(
    calendar: &[ActivityDay],
    (commits, additions, deletions): (u64, u64, u64),
    lines_complete: bool,
) -> Vec<StatTile> {
    let mut stats = vec![StatTile {
        label: copy::INSIGHTS_TOTAL_COMMITS,
        value: group_thousands(commits),
        tone: StatTone::Neutral,
        spark: spark_of(calendar, |day| day.commits),
    }];
    if lines_complete {
        stats.push(StatTile {
            label: copy::INSIGHTS_TOTAL_ADDITIONS,
            value: group_thousands(additions),
            tone: StatTone::Positive,
            spark: spark_of(calendar, |day| day.additions),
        });
        stats.push(StatTile {
            label: copy::INSIGHTS_TOTAL_DELETIONS,
            value: group_thousands(deletions),
            tone: StatTone::Negative,
            spark: spark_of(calendar, |day| day.deletions),
        });
    }
    stats.push(StatTile {
        label: copy::INSIGHTS_ACTIVE_DAYS,
        value: group_thousands(calendar.iter().filter(|day| day.commits > 0).count() as u64),
        tone: StatTone::Neutral,
        spark: spark_of(calendar, |day| u64::from(day.commits > 0)),
    });
    stats
}
