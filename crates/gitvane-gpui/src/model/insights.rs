use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Utc};
use shared_types::repository_insights::{
    ActivityCommit, ActivityGrouping, ActivityMatches, ActivityQuery, ActivitySelection,
    ActivityUnavailableReason, RepositoryActivity,
};

use crate::copy;
use crate::theme;

pub const DAY_SECONDS: i64 = 86_400;
pub const HISTORY_DAYS: i64 = 36_600;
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
const DAYS_PER_ERA: i64 = 146_097;
const ERA_SHIFT_DAYS: i64 = 719_468;
const DATE_PARTS: usize = 3;
const DATE_SEPARATOR: char = '-';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsightsPreset {
    Month,
    Quarter,
    Year,
    All,
}

impl InsightsPreset {
    pub const ALL: [Self; 4] = [Self::Month, Self::Quarter, Self::Year, Self::All];

    pub fn slug(self) -> &'static str {
        match self {
            Self::Month => "30",
            Self::Quarter => "90",
            Self::Year => "365",
            Self::All => "all",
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
            Self::Month => 30,
            Self::Quarter => 90,
            Self::Year => 365,
            Self::All => HISTORY_DAYS,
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
        ActivityGrouping::Day => "day",
        ActivityGrouping::Week => "week",
        ActivityGrouping::Month => "month",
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsightsAction {
    Open,
    Close,
    Refresh,
    Preset(InsightsPreset),
    Group(ActivityGrouping),
    Pick(InsightsPick),
    ClearPick,
    ShowMoreLargest,
    LoadMoreMatches,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Range {
    Preset(InsightsPreset),
    Custom { from: i64, through: i64 },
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
    activity: Option<RepositoryActivity>,
    settled: bool,
    generation: u64,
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
            activity: None,
            settled: false,
            generation: 0,
        }
    }
}

pub fn epoch_day(now: SystemTime) -> i64 {
    DateTime::<Utc>::from(now).timestamp().div_euclid(DAY_SECONDS)
}

fn civil_from_days(day: i64) -> (i64, i64, i64) {
    let shifted = day + ERA_SHIFT_DAYS;
    let era = shifted.div_euclid(DAYS_PER_ERA);
    let day_of_era = shifted.rem_euclid(DAYS_PER_ERA);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day_of_month = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day_of_month)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let adjusted = year - i64::from(month <= 2);
    let era = adjusted.div_euclid(400);
    let year_of_era = adjusted.rem_euclid(400);
    let month_index = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * DAYS_PER_ERA + day_of_era - ERA_SHIFT_DAYS
}

pub fn day_label(day: i64) -> String {
    let (year, month, day_of_month) = civil_from_days(day);
    format!("{year:04}-{month:02}-{day_of_month:02}")
}

pub fn parse_day(text: &str) -> Option<i64> {
    let parts: Vec<&str> = text.trim().split(DATE_SEPARATOR).collect();
    if parts.len() != DATE_PARTS {
        return None;
    }
    let year = parts[0].parse::<i64>().ok()?;
    let month = parts[1].parse::<i64>().ok()?;
    let day = parts[2].parse::<i64>().ok()?;
    let day_number = days_from_civil(year, month, day);
    (civil_from_days(day_number) == (year, month, day)).then_some(day_number)
}

fn period_through(start: i64, grouping: ActivityGrouping) -> i64 {
    match grouping {
        ActivityGrouping::Day => start,
        ActivityGrouping::Week => start + WEEK_LAST_OFFSET,
        ActivityGrouping::Month => {
            let (year, month, _) = civil_from_days(start);
            let (next_year, next_month) =
                if month == 12 { (year + 1, 1) } else { (year, month + 1) };
            days_from_civil(next_year, next_month, 1) - 1
        }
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

#[derive(Debug, Clone, PartialEq)]
pub struct StatTile {
    pub label: &'static str,
    pub value: String,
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
    pub radius_px: f32,
    pub opacity: f32,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BarCell {
    pub start_day: i64,
    pub commits_fraction: f32,
    pub additions_fraction: f32,
    pub deletions_fraction: f32,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitLine {
    pub sha: String,
    pub summary: String,
    pub author: String,
    pub date: String,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InsightsReady {
    pub progress: Option<String>,
    pub stats: Vec<StatTile>,
    pub calendar: Vec<Vec<Option<CalendarCell>>>,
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
    Notice(&'static str),
    Ready(Box<InsightsReady>),
}

fn commit_line(commit: &ActivityCommit) -> CommitLine {
    CommitLine {
        sha: commit.sha.chars().take(theme::SHORT_SHA_LEN).collect(),
        summary: commit.summary.clone(),
        author: commit.author.clone(),
        date: day_label(commit.timestamp.div_euclid(DAY_SECONDS)),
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

fn fraction(value: u64, peak: u64) -> f32 {
    if peak == 0 { 0.0 } else { value as f32 / peak as f32 }
}

impl InsightsModel {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self) {
        self.open = true;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.generation += 1;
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
        self.largest_limit += LARGEST_INITIAL_LIMIT;
    }

    pub fn load_more_matches(&mut self) {
        self.match_pages += 1;
    }

    fn bounds(&self, today: i64) -> (i64, i64) {
        match self.range {
            Range::Preset(preset) => (today - preset.days(), today),
            Range::Custom { from, through } => (from, through),
        }
    }

    fn selection(&self, today: i64) -> Option<ActivitySelection> {
        let (from, through) = self.bounds(today);
        let limit = SELECTION_LIMIT * self.match_pages;
        self.pick.map(|pick| match pick {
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
                through_day: period_through(start, self.grouping).min(through),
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

    pub fn begin_load(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    pub fn apply(&mut self, generation: u64, activity: Option<RepositoryActivity>) -> bool {
        if !self.open || generation != self.generation {
            return false;
        }
        self.activity = activity;
        self.settled = true;
        true
    }

    pub fn needs_poll(&self) -> bool {
        matches!(
            self.activity,
            Some(RepositoryActivity::Building)
                | Some(RepositoryActivity::Ready { is_complete: false, .. })
        )
    }

    pub fn body(&self, today: i64) -> InsightsBody {
        match &self.activity {
            None if self.settled => InsightsBody::Notice(copy::INSIGHTS_EMPTY),
            None | Some(RepositoryActivity::Building) => InsightsBody::Loading,
            Some(RepositoryActivity::Unavailable { reason }) => {
                InsightsBody::Notice(unavailable_line(*reason))
            }
            Some(ready @ RepositoryActivity::Ready { .. }) => self.ready(ready, today),
        }
    }

    fn ready(&self, activity: &RepositoryActivity, today: i64) -> InsightsBody {
        let RepositoryActivity::Ready {
            indexed_count,
            is_complete,
            lines_complete,
            calendar,
            punch_card,
            volume,
            largest,
            matches,
            ..
        } = activity
        else {
            return InsightsBody::Loading;
        };
        let commits: u64 = calendar.iter().map(|day| day.commits).sum();
        if commits == 0 && *is_complete {
            return InsightsBody::Notice(copy::INSIGHTS_EMPTY);
        }
        let (_, through) = self.bounds(today);
        let picked_day = match self.pick {
            Some(InsightsPick::Day(day)) => Some(day),
            _ => None,
        };
        let picked_period = match self.pick {
            Some(InsightsPick::Period(start)) => Some(start),
            _ => None,
        };
        let by_day: HashMap<i64, u64> = calendar.iter().map(|day| (day.day, day.commits)).collect();
        let peak_day = calendar.iter().map(|day| day.commits).fold(0, u64::max);
        let mut stats =
            vec![StatTile { label: copy::INSIGHTS_TOTAL_COMMITS, value: commits.to_string() }];
        if *lines_complete {
            stats.push(StatTile {
                label: copy::INSIGHTS_TOTAL_ADDITIONS,
                value: calendar.iter().map(|day| day.additions).sum::<u64>().to_string(),
            });
            stats.push(StatTile {
                label: copy::INSIGHTS_TOTAL_DELETIONS,
                value: calendar.iter().map(|day| day.deletions).sum::<u64>().to_string(),
            });
        }
        stats.push(StatTile {
            label: copy::INSIGHTS_ACTIVE_DAYS,
            value: calendar.iter().filter(|day| day.commits > 0).count().to_string(),
        });
        let start = through - (CALENDAR_DAYS - 1);
        let lead = weekday_row(start);
        let columns = (lead + CALENDAR_DAYS as usize).div_ceil(WEEKDAYS);
        let grid = (0..columns)
            .map(|column| {
                (0..WEEKDAYS)
                    .map(|row| {
                        let day = start + (column * WEEKDAYS + row) as i64 - lead as i64;
                        (start..=through).contains(&day).then(|| {
                            let count = by_day.get(&day).into_iter().copied().sum::<u64>();
                            CalendarCell {
                                day,
                                commits: count,
                                opacity: theme::INSIGHTS_HEAT_OPACITY[heat_level(count, peak_day)],
                                selected: picked_day == Some(day),
                            }
                        })
                    })
                    .collect()
            })
            .collect();
        let peak_punch = punch_card.iter().map(|cell| cell.commits).fold(0, u64::max);
        let picked_punch = match self.pick {
            Some(InsightsPick::Punch { weekday, hour }) => Some((weekday, hour)),
            _ => None,
        };
        let punch = punch_card
            .iter()
            .map(|cell| {
                let scale = fraction(cell.commits, peak_punch);
                PunchCell {
                    weekday: cell.weekday,
                    hour: cell.hour,
                    commits: cell.commits,
                    radius_px: theme::INSIGHTS_PUNCH_MIN_RADIUS_PX
                        + (theme::INSIGHTS_PUNCH_MAX_RADIUS_PX
                            - theme::INSIGHTS_PUNCH_MIN_RADIUS_PX)
                            * scale,
                    opacity: theme::INSIGHTS_PUNCH_MIN_OPACITY
                        + (1.0 - theme::INSIGHTS_PUNCH_MIN_OPACITY) * scale,
                    selected: picked_punch == Some((cell.weekday, cell.hour)),
                }
            })
            .collect();
        let peak_commits = volume.iter().map(|period| period.commits).fold(0, u64::max);
        let peak_lines =
            volume.iter().map(|period| period.additions.max(period.deletions)).fold(0, u64::max);
        let bars = volume
            .iter()
            .map(|period| BarCell {
                start_day: period.start_day,
                commits_fraction: fraction(period.commits, peak_commits),
                additions_fraction: fraction(period.additions, peak_lines),
                deletions_fraction: fraction(period.deletions, peak_lines),
                selected: picked_period == Some(period.start_day),
            })
            .collect();
        InsightsBody::Ready(Box::new(InsightsReady {
            progress: (!is_complete).then(|| copy::insights_progress(*indexed_count)),
            stats,
            calendar: grid,
            punch,
            volume: bars,
            largest: largest.iter().take(self.largest_limit).map(commit_line).collect(),
            largest_more: largest.len() > self.largest_limit,
            selection: self.selection_label(today),
            matches: matches
                .as_ref()
                .map(|found: &ActivityMatches| found.commits.iter().map(commit_line).collect()),
            matches_more: matches.as_ref().is_some_and(|found| found.has_more),
        }))
    }

    fn selection_label(&self, today: i64) -> Option<String> {
        self.selection(today).map(|selection| {
            let mut label = if selection.from_day == selection.through_day {
                day_label(selection.from_day)
            } else {
                format!(
                    "{}{}{}",
                    day_label(selection.from_day),
                    copy::INSIGHTS_SELECTED_DAYS_MID,
                    day_label(selection.through_day)
                )
            };
            if let (Some(weekday), Some(hour)) = (selection.weekday, selection.hour) {
                label.push_str(copy::INSIGHTS_SELECTED_WEEKDAY_LEAD);
                label.push_str(copy::INSIGHTS_WEEKDAYS[usize::from(weekday) % WEEKDAYS]);
                label.push_str(&format!(" {hour:02}{}", copy::INSIGHTS_SELECTED_HOUR_SUFFIX));
            }
            label
        })
    }
}
