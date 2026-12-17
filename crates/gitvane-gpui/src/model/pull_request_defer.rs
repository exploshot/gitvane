use std::collections::HashMap;

use gitvane_core::pull_request_deferrals::PullRequestDeferral;

pub type Deferrals = HashMap<String, PullRequestDeferral>;

pub const DEFER_PRESET_MINUTES: [u64; 5] = [60, 240, 1_440, 4_320, 10_080];
pub const DEFAULT_DEFER_MINUTES: u64 = 1_440;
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

pub fn unix_millis(seconds: i64) -> i64 {
    seconds.saturating_mul(MILLIS_PER_SECOND)
}
