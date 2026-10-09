use std::collections::BTreeMap;

use shared_errors::{Error, Result};
use shared_types::repository_insights::{
    ActivityCommit, ActivityDay, ActivityGrouping, ActivityMatches, ActivityPunch, ActivityQuery,
    ActivityVolume, RepositoryActivity,
};
use store::ActivityCachedDay;

const MIN_DAY: i64 = -719162;
const MAX_DAY: i64 = 2932896;
const MAX_RANGE_DAYS: i64 = 36600;
const DAYS_PER_ERA: i64 = 146097;
const CIVIL_EPOCH_OFFSET: i64 = 719468;
const YEARS_PER_ERA: i64 = 400;
const WEEKDAY_EPOCH_OFFSET: i64 = 3;
const DAYS_PER_WEEK: i64 = 7;
const HOURS_PER_DAY: usize = 24;
const LARGEST_LIMIT: usize = 20;
const MAX_SELECTION_LIMIT: u32 = 200;
const DAYS_PER_SHORT_CYCLE: i64 = 1460;
const DAYS_PER_CENTURY: i64 = 36524;
const DAYS_PER_FOUR_CENTURIES_MINUS_ONE: i64 = 146096;
const DAYS_PER_COMMON_YEAR: i64 = 365;
const MONTH_PHASE_MULTIPLIER: i64 = 5;
const MONTH_PHASE_OFFSET: i64 = 2;
const MONTH_PHASE_DIVISOR: i64 = 153;
const MARCH_PHASE_BOUNDARY: i64 = 10;
const MONTHS_BEFORE_MARCH: i64 = 3;
const MONTHS_AFTER_DECEMBER: i64 = 9;
const JANUARY_FEBRUARY_BOUNDARY: i64 = 2;
const YEARS_PER_LEAP_CYCLE: i64 = 4;
const YEARS_PER_CENTURY: i64 = 100;

pub fn validate_query(query: &ActivityQuery) -> Result<()> {
    if query.from_day < MIN_DAY
        || query.through_day > MAX_DAY
        || query.from_day > query.through_day
        || query.through_day - query.from_day >= MAX_RANGE_DAYS
    {
        return Err(Error::Validation { reason: "activity date range is invalid".to_owned() });
    }
    if query.selection.as_ref().is_some_and(|selection| {
        selection.from_day < query.from_day
            || selection.through_day > query.through_day
            || selection.from_day > selection.through_day
            || selection.weekday.is_some_and(|weekday| i64::from(weekday) >= DAYS_PER_WEEK)
            || selection.hour.is_some_and(|hour| usize::from(hour) >= HOURS_PER_DAY)
            || selection.limit == 0
            || selection.limit > MAX_SELECTION_LIMIT
    }) {
        return Err(Error::Validation { reason: "activity selection is invalid".to_owned() });
    }
    Ok(())
}

fn civil_from_day(day: i64) -> (i64, i64) {
    let shifted = day + CIVIL_EPOCH_OFFSET;
    let era = shifted.div_euclid(DAYS_PER_ERA);
    let year_of_era = {
        let day_of_era = shifted - era * DAYS_PER_ERA;
        (day_of_era - day_of_era / DAYS_PER_SHORT_CYCLE + day_of_era / DAYS_PER_CENTURY
            - day_of_era / DAYS_PER_FOUR_CENTURIES_MINUS_ONE)
            / DAYS_PER_COMMON_YEAR
    };
    let day_of_era = shifted - era * DAYS_PER_ERA;
    let day_of_year = day_of_era
        - (DAYS_PER_COMMON_YEAR * year_of_era + year_of_era / YEARS_PER_LEAP_CYCLE
            - year_of_era / YEARS_PER_CENTURY);
    let month_phase =
        (MONTH_PHASE_MULTIPLIER * day_of_year + MONTH_PHASE_OFFSET) / MONTH_PHASE_DIVISOR;
    let month = month_phase
        + if month_phase < MARCH_PHASE_BOUNDARY {
            MONTHS_BEFORE_MARCH
        } else {
            -MONTHS_AFTER_DECEMBER
        };
    let year = year_of_era + era * YEARS_PER_ERA + i64::from(month <= JANUARY_FEBRUARY_BOUNDARY);
    (year, month)
}

fn month_start(day: i64) -> i64 {
    let (year, month) = civil_from_day(day);
    let previous_year = year - i64::from(month <= JANUARY_FEBRUARY_BOUNDARY);
    let era = previous_year.div_euclid(YEARS_PER_ERA);
    let year_of_era = previous_year - era * YEARS_PER_ERA;
    let month_phase = month
        + if month > JANUARY_FEBRUARY_BOUNDARY {
            -MONTHS_BEFORE_MARCH
        } else {
            MONTHS_AFTER_DECEMBER
        };
    let day_of_year =
        (MONTH_PHASE_DIVISOR * month_phase + MONTH_PHASE_OFFSET) / MONTH_PHASE_MULTIPLIER;
    let day_of_era = year_of_era * DAYS_PER_COMMON_YEAR + year_of_era / YEARS_PER_LEAP_CYCLE
        - year_of_era / YEARS_PER_CENTURY
        + day_of_year;
    era * DAYS_PER_ERA + day_of_era - CIVIL_EPOCH_OFFSET
}

fn period_start(day: i64, grouping: ActivityGrouping) -> i64 {
    match grouping {
        ActivityGrouping::Day => day,
        ActivityGrouping::Week => day - (day + WEEKDAY_EPOCH_OFFSET).rem_euclid(DAYS_PER_WEEK),
        ActivityGrouping::Month => month_start(day),
    }
}

fn checked_sum(left: u64, right: u64) -> Result<u64> {
    left.checked_add(right)
        .ok_or_else(|| Error::Validation { reason: "activity total overflow".to_owned() })
}

pub fn summarize(
    snapshot: String,
    indexed_count: u64,
    is_complete: bool,
    query: &ActivityQuery,
    days: &[ActivityCachedDay],
    matches: Option<ActivityMatches>,
) -> Result<RepositoryActivity> {
    validate_query(query)?;
    let mut calendar = Vec::with_capacity(days.len());
    let mut punch = [[0_u64; HOURS_PER_DAY]; DAYS_PER_WEEK as usize];
    let mut volume = BTreeMap::<i64, ActivityVolume>::new();
    let mut largest = Vec::<ActivityCommit>::new();
    for day in days {
        if day.day < query.from_day || day.day > query.through_day {
            return Err(Error::Validation {
                reason: "activity cache returned an out-of-range day".to_owned(),
            });
        }
        calendar.push(ActivityDay {
            day: day.day,
            commits: day.commits,
            additions: day.additions,
            deletions: day.deletions,
        });
        let weekday = (day.day + WEEKDAY_EPOCH_OFFSET).rem_euclid(DAYS_PER_WEEK) as usize;
        for (hour, count) in day.hours.iter().enumerate() {
            punch[weekday][hour] = checked_sum(punch[weekday][hour], *count)?;
        }
        let period = period_start(day.day, query.grouping);
        let row = volume.entry(period).or_insert(ActivityVolume {
            start_day: period,
            commits: 0,
            additions: 0,
            deletions: 0,
        });
        row.commits = checked_sum(row.commits, day.commits)?;
        row.additions = checked_sum(row.additions, day.additions)?;
        row.deletions = checked_sum(row.deletions, day.deletions)?;
        largest.extend(day.largest.iter().cloned());
    }
    largest.sort_by(|left, right| {
        (u128::from(right.additions) + u128::from(right.deletions))
            .cmp(&(u128::from(left.additions) + u128::from(left.deletions)))
            .then_with(|| left.sha.cmp(&right.sha))
    });
    largest.truncate(LARGEST_LIMIT);
    let punch_card = punch
        .into_iter()
        .enumerate()
        .flat_map(|(weekday, hours)| {
            hours.into_iter().enumerate().map(move |(hour, commits)| ActivityPunch {
                weekday: weekday as u8,
                hour: hour as u8,
                commits,
            })
        })
        .collect();
    Ok(RepositoryActivity::Available {
        snapshot,
        indexed_count,
        is_complete,
        calendar,
        punch_card,
        volume: volume.into_values().collect(),
        largest,
        matches,
    })
}
