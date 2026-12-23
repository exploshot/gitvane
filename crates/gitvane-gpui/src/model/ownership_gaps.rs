use std::time::SystemTime;

use shared_errors::Result;
use shared_types::repository_insights::OwnershipGapUnavailability::{Limited, SyntaxUnknown};
use shared_types::repository_insights::OwnershipGaps;

use super::repository::LoadGate;
use super::times::{SECONDS_PER_DAY, epoch_seconds};
use crate::copy;
use crate::jobs::is_superseded;
use crate::messages::failure_detail;

const OWNERSHIP_WINDOW_DAYS: i64 = 90;
const CODEOWNERS_FILE_NAME: &str = "CODEOWNERS";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnershipInputs {
    head: Option<String>,
    codeowners: Vec<String>,
}

impl OwnershipInputs {
    pub fn new<'a>(head: Option<&str>, paths: impl Iterator<Item = &'a str>) -> Self {
        let mut codeowners: Vec<String> = paths
            .filter(|path| path.rsplit('/').next() == Some(CODEOWNERS_FILE_NAME))
            .map(str::to_owned)
            .collect();
        codeowners.sort_unstable();
        codeowners.dedup();
        Self { head: head.map(str::to_owned), codeowners }
    }

    fn matches(&self, loaded: &Option<Self>) -> bool {
        self.codeowners.is_empty() && loaded.as_ref() == Some(self)
    }
}

pub fn ownership_window_start() -> i64 {
    let start = epoch_seconds(SystemTime::now()) - OWNERSHIP_WINDOW_DAYS * SECONDS_PER_DAY;
    start - start.rem_euclid(SECONDS_PER_DAY)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnershipLine {
    pub path: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum OwnershipRows {
    #[default]
    Hidden,
    Absent,
    Covered,
    Limited(String),
    Gaps(Vec<OwnershipLine>),
}

#[derive(Debug)]
pub enum OwnershipEffect {
    Stale,
    Settled,
    Building,
    Unavailable(String),
}

#[derive(Debug, Default)]
pub struct OwnershipGapsModel {
    gate: LoadGate,
    rows: OwnershipRows,
    loaded: Option<OwnershipInputs>,
    pending: Option<OwnershipInputs>,
    running: bool,
}

impl OwnershipGapsModel {
    pub fn begin(&mut self) -> u64 {
        self.gate.begin()
    }

    pub fn reset(&mut self) {
        self.gate.begin();
        self.rows = OwnershipRows::Hidden;
        self.loaded = None;
        self.pending = None;
        self.running = false;
    }

    pub fn request(&mut self, inputs: OwnershipInputs) -> Option<u64> {
        if self.running {
            self.pending = (!inputs.matches(&self.loaded)).then_some(inputs);
            return None;
        }
        if inputs.matches(&self.loaded) {
            return None;
        }
        self.loaded = Some(inputs);
        self.running = true;
        Some(self.gate.begin())
    }

    pub fn take_pending(&mut self) -> Option<OwnershipInputs> {
        if self.running {
            return None;
        }
        self.pending.take()
    }

    pub fn admits(&self, generation: u64) -> bool {
        self.gate.admits(generation)
    }

    pub fn rows(&self) -> &OwnershipRows {
        &self.rows
    }

    pub fn apply(&mut self, generation: u64, outcome: Result<OwnershipGaps>) -> OwnershipEffect {
        if !self.gate.admits(generation) {
            return OwnershipEffect::Stale;
        }
        self.rows = OwnershipRows::Hidden;
        let effect = self.settle(outcome);
        self.running = matches!(effect, OwnershipEffect::Building);
        effect
    }

    fn settle(&mut self, outcome: Result<OwnershipGaps>) -> OwnershipEffect {
        match outcome {
            Err(error) => {
                self.loaded = None;
                if is_superseded(&error) {
                    OwnershipEffect::Settled
                } else {
                    OwnershipEffect::Unavailable(failure_detail(&error))
                }
            }
            Ok(OwnershipGaps::IndexBuilding | OwnershipGaps::SnapshotReplaced) => {
                OwnershipEffect::Building
            }
            Ok(OwnershipGaps::Unavailable { reason: SyntaxUnknown }) => OwnershipEffect::Settled,
            Ok(OwnershipGaps::Unavailable { reason: Limited(reason) }) => {
                self.rows = OwnershipRows::Limited(copy::ownership_limited(&reason));
                OwnershipEffect::Settled
            }
            Ok(OwnershipGaps::RepositoryUnavailable { .. }) => OwnershipEffect::Settled,
            Ok(OwnershipGaps::Available { codeowners_path: None, .. }) => {
                self.rows = OwnershipRows::Absent;
                OwnershipEffect::Settled
            }
            Ok(OwnershipGaps::Available { files, .. }) if files.is_empty() => {
                self.rows = OwnershipRows::Covered;
                OwnershipEffect::Settled
            }
            Ok(OwnershipGaps::Available { files, directories, .. }) => {
                self.rows = OwnershipRows::Gaps(
                    directories
                        .into_iter()
                        .map(|directory| OwnershipLine {
                            path: directory.path,
                            detail: copy::ownership_directory_detail(
                                directory.uncovered_hotspot_files,
                            ),
                        })
                        .chain(files.into_iter().map(|file| OwnershipLine {
                            path: file.path,
                            detail: copy::ownership_file_detail(file.commit_count),
                        }))
                        .collect(),
                );
                OwnershipEffect::Settled
            }
        }
    }
}
