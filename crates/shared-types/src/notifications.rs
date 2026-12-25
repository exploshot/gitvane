use serde::{Deserialize, Serialize};

const CLOCK_SEPARATOR: char = ':';
const CLOCK_FIELD_DIGITS: usize = 2;
const HOURS_PER_DAY: u16 = 24;
const MINUTES_PER_HOUR: u16 = 60;
const DEFAULT_QUIET_FROM: &str = "22:00";
const DEFAULT_QUIET_UNTIL: &str = "07:00";
const DEFAULT_NIGHT_SUMMARY_AT: &str = "08:00";
const INVALID_CLOCK: &str = "a notification time must be written as HH:MM";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckNotices {
    #[default]
    Off,
    Failed,
    All,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NotificationSettings {
    pub checks: CheckNotices,
    pub agent_waiting: bool,
    pub agent_finished: bool,
    pub agent_failed: bool,
    pub night_build: bool,
    pub review_requested: bool,
    pub review_received: bool,
    pub titles: bool,
    pub quiet_hours: bool,
    pub quiet_from: String,
    pub quiet_until: String,
    pub night_summary_at: String,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            checks: CheckNotices::Off,
            agent_waiting: false,
            agent_finished: false,
            agent_failed: false,
            night_build: false,
            review_requested: false,
            review_received: false,
            titles: false,
            quiet_hours: false,
            quiet_from: DEFAULT_QUIET_FROM.to_owned(),
            quiet_until: DEFAULT_QUIET_UNTIL.to_owned(),
            night_summary_at: DEFAULT_NIGHT_SUMMARY_AT.to_owned(),
        }
    }
}

pub fn minute_of_day(text: &str) -> shared_errors::Result<u16> {
    let invalid = || shared_errors::Error::Validation { reason: INVALID_CLOCK.to_owned() };
    let (hours, minutes) = text.split_once(CLOCK_SEPARATOR).ok_or_else(invalid)?;
    let field = |part: &str| -> shared_errors::Result<u16> {
        if part.len() != CLOCK_FIELD_DIGITS || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(invalid());
        }
        part.parse::<u16>().map_err(|_| invalid())
    };
    let (hours, minutes) = (field(hours)?, field(minutes)?);
    if hours >= HOURS_PER_DAY || minutes >= MINUTES_PER_HOUR {
        return Err(invalid());
    }
    Ok(hours * MINUTES_PER_HOUR + minutes)
}

impl NotificationSettings {
    pub fn validated(&self) -> shared_errors::Result<&Self> {
        for clock in [&self.quiet_from, &self.quiet_until, &self.night_summary_at] {
            minute_of_day(clock)?;
        }
        Ok(self)
    }

    pub fn watches_pull_requests(&self) -> bool {
        self.checks != CheckNotices::Off || self.review_requested || self.review_received
    }

    pub fn watches_agent_runs(&self) -> bool {
        self.agent_waiting || self.agent_finished || self.agent_failed
    }

    pub fn any_enabled(&self) -> bool {
        self.watches_pull_requests() || self.watches_agent_runs() || self.night_build
    }
}
