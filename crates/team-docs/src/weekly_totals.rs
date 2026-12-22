use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use shared_errors::{Result, TeamDocumentRejection};
use shared_types::AgentCli;
use shared_types::provider::ProviderKind;

use crate::authored::{Record, authored, require, require_bounded, verify_records};
use crate::document::{ContainerShape, Records, Schema, TeamDocument, TeamDocumentKind, join};
use crate::{DeviceKey, StateOutcome};

pub const WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const FIRST_MONDAY_MS: i64 = 4 * 24 * 60 * 60 * 1000;
const MAX_REPOSITORY_ID_BYTES: usize = 256;
const MAX_WEEKLY_RUNS: u64 = 1_000_000;
const MAX_WEEKLY_DURATION_MS: u64 = 1 << 53;

pub const fn week_start_ms(at_ms: i64) -> i64 {
    at_ms.saturating_sub((at_ms.saturating_sub(FIRST_MONDAY_MS)).rem_euclid(WEEK_MS))
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WeeklyRepository {
    pub provider: ProviderKind,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WeeklyTotal {
    pub week_start_ms: i64,
    pub repository: Option<WeeklyRepository>,
    pub agent: Option<AgentCli>,
    pub runs: u64,
    pub finished: u64,
    pub completed: u64,
    pub duration_ms: u64,
    pub delivered: u64,
    pub merged: u64,
    pub edited: u64,
    pub edit_known: u64,
}

impl Record for WeeklyTotal {
    const CONTAINER: &'static str = "totals";

    fn verify(&self) -> Result<()> {
        if let Some(repository) = &self.repository {
            require_bounded(&repository.id, MAX_REPOSITORY_ID_BYTES)?;
        }
        require(
            self.week_start_ms >= 0
                && week_start_ms(self.week_start_ms) == self.week_start_ms
                && self.runs <= MAX_WEEKLY_RUNS
                && self.finished <= self.runs
                && self.completed <= self.finished
                && self.duration_ms <= MAX_WEEKLY_DURATION_MS
                && self.delivered <= self.runs
                && self.merged <= self.delivered
                && self.edit_known <= self.merged
                && self.edited <= self.edit_known,
            TeamDocumentRejection::MalformedRecord,
        )
    }

    fn subject(&self) -> String {
        let repository =
            self.repository.as_ref().map(|held| format!("{:?}{}", held.provider, held.id));
        join(&[
            &self.week_start_ms.to_string(),
            &format!("{:?}", self.agent),
            &format!("{repository:?}"),
        ])
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceWeeklyTotal {
    pub device_id: String,
    pub total: WeeklyTotal,
}

pub struct WeeklyTotals;

impl Schema for WeeklyTotals {
    const KIND: TeamDocumentKind = TeamDocumentKind::WeeklyTotals;
    const CONTAINERS: &'static [ContainerShape] = &[authored(WeeklyTotal::CONTAINER)];

    fn verify_content(records: &Records) -> Result<()> {
        verify_records::<WeeklyTotal>(records)
    }
}

fn is_superseded(held: &WeeklyTotal, totals: &[WeeklyTotal]) -> bool {
    let mut week = totals.iter().filter(|total| total.week_start_ms == held.week_start_ms);
    let has_remote = held.repository.is_some();
    let kept = |total: &WeeklyTotal| total.repository.is_some() == has_remote;
    week.clone().next().is_some() && !week.any(kept)
}

pub type WeeklyTotalsDocument = TeamDocument<WeeklyTotals>;

impl WeeklyTotalsDocument {
    pub fn state(&self, key: &DeviceKey, totals: Option<&[WeeklyTotal]>) -> Result<StateOutcome> {
        let author = key.device_id().to_hex();
        let mut stated = BTreeMap::new();
        if let Some(totals) = totals {
            stated = self.latest(|device| device == author)?;
            stated.retain(|_, held| !is_superseded(held, totals));
            for total in totals {
                let subject = (author.clone(), total.subject());
                if stated.get(&subject).is_none_or(|earlier| earlier.runs <= total.runs) {
                    stated.insert(subject, total.clone());
                }
            }
        }
        let stated: Vec<WeeklyTotal> = stated.into_values().collect();
        let change = self.changes(&author, &stated, false)?;
        if change.is_empty() {
            return Ok(StateOutcome::Unchanged);
        }
        self.write(key, &[change])?;
        Ok(StateOutcome::Stated)
    }

    pub fn totals(&self, members: &BTreeSet<String>) -> Result<Vec<DeviceWeeklyTotal>> {
        let latest = self.latest(|device| members.contains(device))?;
        Ok(latest
            .into_iter()
            .map(|((device_id, _), total)| DeviceWeeklyTotal { device_id, total })
            .collect())
    }

    fn latest(
        &self,
        wanted: impl Fn(&str) -> bool,
    ) -> Result<BTreeMap<(String, String), WeeklyTotal>> {
        let records = self.records::<WeeklyTotal>()?;
        Ok(records
            .into_iter()
            .filter(|stated| wanted(&stated.author))
            .map(|stated| ((stated.author, stated.record.subject()), stated.record))
            .collect())
    }
}
