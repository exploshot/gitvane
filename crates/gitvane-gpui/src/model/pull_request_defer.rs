use std::collections::HashMap;

use gitvane_core::pull_request_deferrals::{MAX_DEFER_MINUTES, PullRequestDeferral};
use shared_errors::{Error, Result};

use crate::copy;

pub type Deferrals = HashMap<String, PullRequestDeferral>;

pub const DEFER_PRESET_MINUTES: [u64; 5] = [60, 240, 1_440, 4_320, 10_080];
pub const DEFAULT_DEFER_MINUTES: u64 = 1_440;
const DURATION_UNITS: [(char, u64); 4] = [('w', 10_080), ('d', 1_440), ('h', 60), ('m', 1)];
const MINUTE_UNIT: (char, u64) = ('m', 1);
const MILLIS_PER_MINUTE: u64 = 60_000;
const MILLIS_PER_SECOND: i64 = 1_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeferPrompt {
    pub key: String,
    pub reference: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeferAction {
    Edit(String),
    Preset(u64),
    Submit,
    Cancel,
}

pub fn parse_defer_minutes(text: &str) -> Result<u64> {
    let invalid = || Error::Validation { reason: copy::PR_DEFER_INVALID_DURATION.to_owned() };
    let trimmed = text.trim().to_lowercase();
    let unit_start = trimmed.find(|c: char| !c.is_ascii_digit()).ok_or_else(invalid)?;
    let (digits, unit) = trimmed.split_at(unit_start);
    let amount: u64 = digits.parse().map_err(|_| invalid())?;
    let mut unit_chars = unit.chars();
    let per_unit = unit_chars
        .next()
        .and_then(|symbol| DURATION_UNITS.iter().find(|(known, _)| *known == symbol))
        .filter(|_| unit_chars.next().is_none())
        .map(|(_, minutes)| *minutes)
        .ok_or_else(invalid)?;
    amount
        .checked_mul(per_unit)
        .filter(|minutes| (1..=MAX_DEFER_MINUTES).contains(minutes))
        .ok_or_else(invalid)
}

pub fn format_defer_minutes(minutes: u64) -> String {
    let (symbol, per_unit) = DURATION_UNITS.iter().fold(MINUTE_UNIT, |best, unit| {
        if minutes.is_multiple_of(unit.1) && unit.1 > best.1 { *unit } else { best }
    });
    format!("{}{symbol}", minutes / per_unit)
}

pub fn remaining_minutes(deferral: &PullRequestDeferral, now_ms: i64) -> Option<u64> {
    u64::try_from(deferral.until_ms - now_ms)
        .ok()
        .filter(|millis| *millis > 0)
        .map(|millis| millis.div_ceil(MILLIS_PER_MINUTE))
}

pub fn unix_millis(seconds: i64) -> i64 {
    seconds.saturating_mul(MILLIS_PER_SECOND)
}
