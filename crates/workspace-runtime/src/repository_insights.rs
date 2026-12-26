use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use shared_errors::{Error, Result};
use shared_types::repository_insights::{
    ActivityCommit, ActivityDay, ActivityGrouping, ActivityMatches, ActivityPunch, ActivityQuery,
    ActivityVolume, CouplingCommit, CouplingRelation, CouplingReport, CouplingSnapshot,
    CouplingUnavailableReason, RepositoryActivity,
};
use store::ActivityCachedDay;

const MIN_DAY: i64 = -719162;
const MAX_DAY: i64 = 2932896;
pub const MAX_RANGE_DAYS: i64 = 36600;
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

pub fn period_start(day: i64, grouping: ActivityGrouping) -> i64 {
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

pub struct ActivityCoverage {
    pub snapshot: String,
    pub indexed_count: u64,
    pub is_complete: bool,
    pub counts_complete: bool,
    pub line_indexed_count: u64,
    pub lines_complete: bool,
}

pub fn summarize(
    coverage: ActivityCoverage,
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
    let ActivityCoverage {
        snapshot,
        indexed_count,
        is_complete,
        counts_complete,
        line_indexed_count,
        lines_complete,
    } = coverage;
    Ok(RepositoryActivity::Ready {
        snapshot,
        indexed_count,
        is_complete,
        counts_complete,
        line_indexed_count,
        lines_complete,
        calendar,
        punch_card,
        volume: volume.into_values().collect(),
        largest,
        matches,
    })
}
pub const COUPLING_MIN_SUPPORT: u32 = 3;
pub const COUPLING_MIN_SCORE: f64 = 0.6;
pub const COUPLING_SELECTION_LIMIT: usize = 512;
pub const COUPLING_PATH_BYTES: usize = 4096;
const INVALID_REPOSITORY_IDENTITY: &str = "repository identity is not valid UTF-8";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum CouplingSample {
    Ready { window_commits: u32, commits: Vec<Vec<String>> },
    Unavailable { reason: CouplingUnavailableReason },
}

impl CouplingSample {
    pub fn report(self, paths: &[String]) -> CouplingReport {
        match self {
            Self::Ready { window_commits, commits } => {
                score_sample(&commits, window_commits, paths)
            }
            Self::Unavailable { reason } => CouplingReport::Unavailable { reason },
        }
    }
}

pub fn relation_score(support: u32, path_commits: u32) -> Option<f64> {
    if path_commits == 0 || support > path_commits {
        return None;
    }
    Some(f64::from(support) / f64::from(path_commits))
}

pub fn valid_selection_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= COUPLING_PATH_BYTES
        && !path.starts_with('/')
        && !path.split('/').any(|part| part == "..")
        && !path.chars().any(char::is_control)
}

pub fn missing_relations(
    relations: &[CouplingRelation],
    paths: &[String],
) -> Vec<CouplingRelation> {
    let selected: BTreeSet<&str> = paths.iter().map(String::as_str).collect();
    relations
        .iter()
        .filter(|relation| !selected.contains(relation.companion.as_str()))
        .cloned()
        .collect()
}

pub fn coupling_sample(
    repo_path: &str,
    cache: Option<&store::StoreHandle>,
) -> Result<CouplingSample> {
    let head = match git_engine::coupling_head(repo_path) {
        Ok(head) => head,
        Err(error) => return repository_unavailable(error),
    };
    coupling_sample_at_head(repo_path, cache, head.as_deref())
}

pub fn coupling_sample_at_head(
    repo_path: &str,
    cache: Option<&store::StoreHandle>,
    resolved_head: Option<&str>,
) -> Result<CouplingSample> {
    let repository = match git_engine::repository_identity(repo_path) {
        Ok(path) => match path.to_str() {
            Some(path) => path.to_owned(),
            None => {
                return Err(shared_errors::Error::Validation {
                    reason: INVALID_REPOSITORY_IDENTITY.to_owned(),
                });
            }
        },
        Err(error) => return repository_unavailable(error),
    };
    let repository = match git_engine::history_cut(repo_path) {
        Ok(cut) => format!("{repository}{}", cut.join(" ")),
        Err(error) => return repository_unavailable(error),
    };
    let cached = cache
        .map(|database| store::get_coupling_snapshot(database, &repository))
        .transpose()?
        .flatten();
    let since =
        cached.as_ref().map(|snapshot| snapshot.head.as_str()).filter(|head| !head.is_empty());
    let had_cache = since.is_some();
    let walk = match git_engine::coupling_commits(repo_path, resolved_head, since) {
        Ok(walk) => walk,
        Err(error) => return repository_unavailable(error),
    };
    let can_extend = walk.incremental && walk.commits.len() <= git_engine::COUPLING_WINDOW;
    let (head, commits) = if can_extend {
        let mut commits = walk.commits;
        if let Some(snapshot) = cached {
            commits.extend(snapshot.commits);
        }
        commits.truncate(git_engine::COUPLING_WINDOW);
        (walk.head, commits)
    } else {
        let fresh = if had_cache {
            match git_engine::coupling_commits(repo_path, resolved_head, None) {
                Ok(walk) => walk,
                Err(error) => return repository_unavailable(error),
            }
        } else {
            walk
        };
        (fresh.head, fresh.commits.into_iter().take(git_engine::COUPLING_WINDOW).collect())
    };
    let snapshot = CouplingSnapshot { head, commits };
    if let Some(database) = cache {
        let _cache_write = store::put_coupling_snapshot(database, &repository, &snapshot)?;
    }
    Ok(sample(&snapshot.commits))
}

fn repository_unavailable(error: shared_errors::Error) -> Result<CouplingSample> {
    if shared_errors::is_repository_unavailable_code(error.code()) {
        Ok(CouplingSample::Unavailable { reason: CouplingUnavailableReason::Repository })
    } else {
        Err(error)
    }
}

pub fn sample(commits: &[CouplingCommit]) -> CouplingSample {
    CouplingSample::Ready {
        window_commits: commits.len() as u32,
        commits: commits
            .iter()
            .filter(|commit| commit.files.len() <= git_engine::COUPLING_FILE_CAP)
            .map(|commit| commit.files.clone())
            .collect(),
    }
}

fn score_sample(commits: &[Vec<String>], window_commits: u32, paths: &[String]) -> CouplingReport {
    let selected: BTreeSet<&str> = paths.iter().map(String::as_str).collect();
    let mut appearances = BTreeMap::<&str, u32>::new();
    let mut pairs = BTreeMap::<(&str, &str), u32>::new();
    for commit in commits {
        let files: BTreeSet<&str> = commit.iter().map(String::as_str).collect();
        for path in &files {
            *appearances.entry(*path).or_default() += 1;
            for companion in &files {
                if path != companion {
                    *pairs.entry((*path, *companion)).or_default() += 1;
                }
            }
        }
    }
    let (observed_paths, unobserved_paths): (Vec<&str>, Vec<&str>) =
        selected.iter().copied().partition(|path| appearances.contains_key(path));
    let mut relations = Vec::new();
    for ((path, companion), support) in pairs {
        if !selected.contains(path) || support < COUPLING_MIN_SUPPORT {
            continue;
        }
        let Some(&path_commits) = appearances.get(path) else { continue };
        let Some(score) = relation_score(support, path_commits) else { continue };
        if score < COUPLING_MIN_SCORE {
            continue;
        }
        let relation = CouplingRelation {
            path: path.to_owned(),
            companion: companion.to_owned(),
            support,
            path_commits,
        };
        relations.push(relation);
    }
    let missing = missing_relations(&relations, paths);
    CouplingReport::Ready {
        window_commits,
        eligible_commits: commits.len() as u32,
        observed_paths: observed_paths.into_iter().map(str::to_owned).collect(),
        unobserved_paths: unobserved_paths.into_iter().map(str::to_owned).collect(),
        relations,
        missing,
    }
}
