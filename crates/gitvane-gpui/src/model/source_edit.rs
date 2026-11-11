use shared_errors::{Error, Result};
use shared_types::{
    WorkingFileRead, WorkingFileSave, WorkingFileSaveRequest, WorkingFileUnavailable,
    WorkingFileVersion,
};

use crate::copy;
use crate::model::LoadGate;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourcePhase {
    Closed,
    Loading,
    Editing,
    Saving,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceEffect {
    Stale,
    Opened,
    Saved,
    Refused(&'static str),
    Failed(String),
}

fn unavailable_line(reason: WorkingFileUnavailable) -> &'static str {
    match reason {
        WorkingFileUnavailable::Missing => copy::SOURCE_MISSING,
        WorkingFileUnavailable::NotRegularFile => copy::SOURCE_NOT_REGULAR,
        WorkingFileUnavailable::Binary => copy::SOURCE_BINARY,
        WorkingFileUnavailable::NotUtf8 => copy::SOURCE_NOT_UTF8,
        WorkingFileUnavailable::TooLarge => copy::SOURCE_TOO_LARGE,
        WorkingFileUnavailable::UnsupportedPlatform => copy::SOURCE_UNSUPPORTED_PLATFORM,
    }
}

#[derive(Debug)]
pub struct SourceEditModel {
    gate: LoadGate,
    phase: SourcePhase,
    path: Option<String>,
    content: String,
    original: String,
    version: Option<WorkingFileVersion>,
    stale: bool,
}

impl Default for SourceEditModel {
    fn default() -> Self {
        Self {
            gate: LoadGate::default(),
            phase: SourcePhase::Closed,
            path: None,
            content: String::new(),
            original: String::new(),
            version: None,
            stale: false,
        }
    }
}

impl SourceEditModel {
    pub fn phase(&self) -> SourcePhase {
        self.phase
    }

    pub fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    pub fn content(&self) -> &str {
        &self.content
    }

    pub fn stale(&self) -> bool {
        self.stale
    }

    pub fn dirty(&self) -> bool {
        self.version.is_some() && self.content != self.original
    }

    pub fn open_editor(&self) -> bool {
        self.phase != SourcePhase::Closed
    }

    pub fn begin_open(&mut self, path: &str) -> u64 {
        self.reset(SourcePhase::Loading);
        self.path = Some(path.to_owned());
        self.gate.begin()
    }

    pub fn close(&mut self) {
        self.gate.begin();
        self.reset(SourcePhase::Closed);
    }

    pub fn apply_read(
        &mut self,
        generation: u64,
        outcome: Result<WorkingFileRead>,
    ) -> SourceEffect {
        if !self.gate.admits(generation) || self.phase != SourcePhase::Loading {
            return SourceEffect::Stale;
        }
        match outcome {
            Ok(WorkingFileRead::Editable { content, version, .. }) => {
                self.original = content.clone();
                self.content = content;
                self.version = Some(version);
                self.phase = SourcePhase::Editing;
                SourceEffect::Opened
            }
            Ok(WorkingFileRead::Unavailable { reason, .. }) => {
                self.reset(SourcePhase::Closed);
                SourceEffect::Refused(unavailable_line(reason))
            }
            Err(error) => {
                self.reset(SourcePhase::Closed);
                SourceEffect::Failed(error.to_string())
            }
        }
    }

    pub fn edit(&mut self, content: String) {
        if self.phase == SourcePhase::Editing {
            self.content = content;
        }
    }

    pub fn begin_save(&mut self) -> Option<(u64, WorkingFileSaveRequest)> {
        if self.phase != SourcePhase::Editing || !self.dirty() {
            return None;
        }
        let request = WorkingFileSaveRequest {
            path: self.path.clone()?,
            content: self.content.clone(),
            version: self.version.clone()?,
        };
        self.phase = SourcePhase::Saving;
        Some((self.gate.begin(), request))
    }

    pub fn apply_save(
        &mut self,
        generation: u64,
        outcome: Result<WorkingFileSave>,
    ) -> SourceEffect {
        if !self.gate.admits(generation) || self.phase != SourcePhase::Saving {
            return SourceEffect::Stale;
        }
        match outcome {
            Ok(_) => {
                self.reset(SourcePhase::Closed);
                SourceEffect::Saved
            }
            Err(error) => {
                self.phase = SourcePhase::Editing;
                self.stale = matches!(
                    error,
                    Error::WorkingFileStale { .. } | Error::WorkingFilePublished { .. }
                );
                SourceEffect::Failed(error.to_string())
            }
        }
    }

    fn reset(&mut self, phase: SourcePhase) {
        self.phase = phase;
        self.path = None;
        self.content.clear();
        self.original.clear();
        self.version = None;
        self.stale = false;
    }
}
