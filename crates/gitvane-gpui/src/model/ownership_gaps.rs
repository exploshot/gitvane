use std::time::SystemTime;

use shared_errors::{Error, Result};
use shared_types::repository_insights::OwnershipGaps;

use super::repository::LoadGate;
use super::times::{SECONDS_PER_DAY, epoch_seconds};
use crate::copy;

const OWNERSHIP_WINDOW_DAYS: i64 = 90;

pub fn ownership_window_start() -> i64 {
    epoch_seconds(SystemTime::now()) - OWNERSHIP_WINDOW_DAYS * SECONDS_PER_DAY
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
    Unavailable,
    Covered,
    Gaps(Vec<OwnershipLine>),
}

#[derive(Debug)]
pub enum OwnershipEffect {
    Stale,
    Settled,
    Building,
    Failed(Error),
}

#[derive(Debug, Default)]
pub struct OwnershipGapsModel {
    gate: LoadGate,
    rows: OwnershipRows,
}

impl OwnershipGapsModel {
    pub fn begin(&mut self) -> u64 {
        self.gate.begin()
    }

    pub fn reset(&mut self) {
        self.gate.begin();
        self.rows = OwnershipRows::Hidden;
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
        match outcome {
            Err(error) => OwnershipEffect::Failed(error),
            Ok(OwnershipGaps::IndexBuilding | OwnershipGaps::SnapshotReplaced) => {
                OwnershipEffect::Building
            }
            Ok(OwnershipGaps::Unavailable { reason }) => {
                self.rows = OwnershipRows::Unavailable;
                OwnershipEffect::Failed(Error::Validation { reason })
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
