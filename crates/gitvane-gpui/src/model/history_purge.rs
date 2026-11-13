use std::collections::BTreeSet;
use std::path::Path;

use shared_types::JobId;
use shared_types::history_purge::{
    PathMatcher, PruneEmpty, PurgeManifest, PurgeReport, PurgeRequest, RefScope, SecretPattern,
};
use shared_types::repository_insights::{HistorySizeOutcome, HistorySizeReport};

use super::form_focus::FieldFocus;
use crate::copy;

const JOB_QUERY_PREFIX: &str = "history-purge:";
const JOB_SEQUENCE: u32 = 0;
const LINE_BREAK: char = '\n';
const GLOB_CHARACTERS: [char; 3] = ['*', '?', '['];
const DIRECTORY_SUFFIX: char = '/';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PurgeStep {
    Select,
    Preview,
    Result,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PurgeField {
    Paths,
    Refs,
    Secrets,
    Confirm,
}

impl PurgeField {
    pub fn multiline(self) -> bool {
        !matches!(self, Self::Confirm)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PurgeTarget {
    Result,
    Previous(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PurgeAction {
    Open,
    Close,
    Focus(PurgeField),
    ToggleAllRefs,
    ToggleKeepEmpty,
    ToggleGitignore,
    ToggleFinalizeConfirmed,
    Preview,
    Back,
    Run,
    AuditSize,
    ToggleBlob(usize),
    ApplyBlobs,
    LoadPrevious,
    Undo(PurgeTarget),
    Finalize(PurgeTarget),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PurgeRefusal {
    NoName,
    NoInput,
    NoRefs,
    Busy,
    NotPreviewed,
    NameMismatch,
    NotConfirmed,
    NoPurge,
    PathNotLiteral,
}

impl PurgeRefusal {
    pub fn line(self) -> &'static str {
        match self {
            Self::NoName => copy::REFUSAL_PURGE_NO_NAME,
            Self::NoInput => copy::REFUSAL_PURGE_NO_INPUT,
            Self::NoRefs => copy::REFUSAL_PURGE_NO_REFS,
            Self::Busy => copy::REFUSAL_PURGE_BUSY,
            Self::NotPreviewed => copy::REFUSAL_PURGE_NOT_PREVIEWED,
            Self::NameMismatch => copy::REFUSAL_PURGE_NAME_MISMATCH,
            Self::NotConfirmed => copy::REFUSAL_PURGE_NOT_CONFIRMED,
            Self::NoPurge => copy::REFUSAL_PURGE_NO_PURGE,
            Self::PathNotLiteral => copy::REFUSAL_PURGE_PATH_NOT_LITERAL,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SizeAudit {
    Idle,
    Loading,
    Ready(HistorySizeReport),
    Unavailable,
}

#[derive(Debug)]
pub struct HistoryPurgeModel {
    open: bool,
    busy: bool,
    step: PurgeStep,
    paths: String,
    refs: String,
    secrets: String,
    confirm: String,
    all_refs: bool,
    keep_empty: bool,
    add_gitignore: bool,
    finalize_confirmed: bool,
    focus: FieldFocus<PurgeField>,
    preview: Option<PurgeReport>,
    result: Option<PurgeReport>,
    size: SizeAudit,
    selected_blobs: BTreeSet<usize>,
    previous: Option<Vec<PurgeManifest>>,
}

impl Default for HistoryPurgeModel {
    fn default() -> Self {
        Self {
            open: false,
            busy: false,
            step: PurgeStep::Select,
            paths: String::new(),
            refs: String::new(),
            secrets: String::new(),
            confirm: String::new(),
            all_refs: true,
            keep_empty: false,
            add_gitignore: false,
            finalize_confirmed: false,
            focus: FieldFocus::default(),
            preview: None,
            result: None,
            size: SizeAudit::Idle,
            selected_blobs: BTreeSet::new(),
            previous: None,
        }
    }
}

pub fn purge_job_id(background_job: u64) -> JobId {
    JobId { query_key: format!("{JOB_QUERY_PREFIX}{background_job}"), sequence: JOB_SEQUENCE }
}

pub fn repository_name(repository: &Path) -> Option<&str> {
    repository.file_name().and_then(|name| name.to_str())
}

fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.split(LINE_BREAK).map(str::trim).filter(|line| !line.is_empty())
}

fn literal_pattern(path: &str) -> String {
    path.chars()
        .map(|character| {
            if GLOB_CHARACTERS.contains(&character) {
                format!("[{character}]")
            } else {
                character.to_string()
            }
        })
        .collect()
}

pub fn literal_path(path: &str) -> Result<&str, PurgeRefusal> {
    if path.contains(LINE_BREAK) || path.trim() != path {
        return Err(PurgeRefusal::PathNotLiteral);
    }
    Ok(path)
}

fn matcher(line: &str) -> PathMatcher {
    if line.contains(GLOB_CHARACTERS) {
        PathMatcher::Glob { pattern: line.as_bytes().to_vec() }
    } else if let Some(directory) = line.strip_suffix(DIRECTORY_SUFFIX) {
        PathMatcher::Directory { path: directory.as_bytes().to_vec() }
    } else {
        PathMatcher::Exact { path: line.as_bytes().to_vec() }
    }
}

impl HistoryPurgeModel {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    pub fn step(&self) -> PurgeStep {
        self.step
    }

    pub fn open(&mut self) {
        self.open = true;
    }

    pub fn open_literal(&mut self, path: &str) {
        self.open = true;
        if !self.busy {
            self.paths = literal_pattern(path);
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        if !self.busy {
            *self = Self::default();
        }
    }

    pub fn text(&self, field: PurgeField) -> &str {
        match field {
            PurgeField::Paths => &self.paths,
            PurgeField::Refs => &self.refs,
            PurgeField::Secrets => &self.secrets,
            PurgeField::Confirm => &self.confirm,
        }
    }

    pub fn set_text(&mut self, field: PurgeField, text: String) {
        match (field, self.step) {
            (PurgeField::Paths, PurgeStep::Select) => self.paths = text,
            (PurgeField::Refs, PurgeStep::Select) => self.refs = text,
            (PurgeField::Secrets, PurgeStep::Select) => self.secrets = text,
            (PurgeField::Confirm, PurgeStep::Preview) => self.confirm = text,
            _ => {}
        }
    }

    pub fn focused(&self) -> Option<PurgeField> {
        self.focus.current()
    }

    pub fn focus(&mut self, field: Option<PurgeField>) {
        self.focus.set(field);
    }

    pub fn all_refs(&self) -> bool {
        self.all_refs
    }

    pub fn keep_empty(&self) -> bool {
        self.keep_empty
    }

    pub fn add_gitignore(&self) -> bool {
        self.add_gitignore
    }

    pub fn finalize_confirmed(&self) -> bool {
        self.finalize_confirmed
    }

    pub fn toggle_all_refs(&mut self) {
        self.all_refs = !self.all_refs;
    }

    pub fn toggle_keep_empty(&mut self) {
        self.keep_empty = !self.keep_empty;
    }

    pub fn toggle_gitignore(&mut self) {
        self.add_gitignore = !self.add_gitignore;
    }

    pub fn toggle_finalize_confirmed(&mut self) {
        self.finalize_confirmed = !self.finalize_confirmed;
    }

    pub fn scope(&self) -> RefScope {
        if self.all_refs {
            RefScope::All
        } else {
            RefScope::Explicit { refs: lines(&self.refs).map(str::to_owned).collect() }
        }
    }

    pub fn request(&self, dry_run: bool) -> PurgeRequest {
        PurgeRequest {
            paths: lines(&self.paths).map(matcher).collect(),
            refs: self.scope(),
            replace_text: lines(&self.secrets)
                .map(|secret| SecretPattern::Literal { bytes: secret.as_bytes().to_vec() })
                .collect(),
            prune_empty: if self.keep_empty { PruneEmpty::Keep } else { PruneEmpty::Drop },
            dry_run,
            add_to_gitignore: self.add_gitignore,
            expected_plan_fingerprint: None,
        }
    }

    pub fn valid_input(&self) -> Result<(), PurgeRefusal> {
        let request = self.request(true);
        if request.paths.is_empty() && request.replace_text.is_empty() {
            return Err(PurgeRefusal::NoInput);
        }
        match request.refs {
            RefScope::Explicit { refs } if refs.is_empty() => Err(PurgeRefusal::NoRefs),
            _ => Ok(()),
        }
    }

    pub fn start_preview(&mut self) -> Result<PurgeRequest, PurgeRefusal> {
        if self.busy {
            return Err(PurgeRefusal::Busy);
        }
        self.valid_input()?;
        self.busy = true;
        Ok(self.request(true))
    }

    pub fn finish_preview(&mut self, report: PurgeReport) {
        self.busy = false;
        self.preview = Some(report);
        self.step = PurgeStep::Preview;
        self.confirm.clear();
        self.focus.set(None);
    }

    pub fn preview(&self) -> Option<&PurgeReport> {
        self.preview.as_ref()
    }

    pub fn confirmed(&self, repository: &Path) -> bool {
        repository_name(repository).is_some_and(|name| name == self.confirm.trim())
    }

    pub fn can_run(&self, repository: &Path) -> bool {
        !self.busy
            && self.confirmed(repository)
            && self.preview.as_ref().is_some_and(|preview| preview.plan_fingerprint.is_some())
    }

    pub fn start_run(&mut self, repository: &Path) -> Result<PurgeRequest, PurgeRefusal> {
        if self.busy {
            return Err(PurgeRefusal::Busy);
        }
        let fingerprint = self
            .preview
            .as_ref()
            .and_then(|preview| preview.plan_fingerprint.clone())
            .ok_or(PurgeRefusal::NotPreviewed)?;
        if !self.confirmed(repository) {
            return Err(PurgeRefusal::NameMismatch);
        }
        self.busy = true;
        Ok(PurgeRequest { expected_plan_fingerprint: Some(fingerprint), ..self.request(false) })
    }

    pub fn finish_run(&mut self, report: PurgeReport) {
        self.busy = false;
        self.result = Some(report);
        self.preview = None;
        self.previous = None;
        self.step = PurgeStep::Result;
        self.confirm.clear();
        self.focus.set(None);
    }

    pub fn fail(&mut self) {
        self.busy = false;
    }

    pub fn result(&self) -> Option<&PurgeReport> {
        self.result.as_ref()
    }

    pub fn back(&mut self) {
        if !self.busy {
            self.step = PurgeStep::Select;
            self.preview = None;
            self.confirm.clear();
            self.focus.set(None);
        }
    }

    pub fn restart(&mut self) {
        if !self.busy {
            *self = Self { open: self.open, ..Self::default() };
        }
    }

    pub fn size(&self) -> &SizeAudit {
        &self.size
    }

    pub fn start_size_audit(&mut self) -> Result<RefScope, PurgeRefusal> {
        if matches!(self.size, SizeAudit::Loading) {
            return Err(PurgeRefusal::Busy);
        }
        if let RefScope::Explicit { refs } = self.scope()
            && refs.is_empty()
        {
            return Err(PurgeRefusal::NoRefs);
        }
        self.size = SizeAudit::Loading;
        self.selected_blobs.clear();
        Ok(self.scope())
    }

    pub fn set_size(&mut self, outcome: HistorySizeOutcome) {
        self.size = match outcome {
            HistorySizeOutcome::Ready(report) => SizeAudit::Ready(report),
            HistorySizeOutcome::Unavailable { .. } => SizeAudit::Unavailable,
        };
    }

    pub fn fail_size_audit(&mut self) {
        self.size = SizeAudit::Idle;
    }

    pub fn blob_selected(&self, index: usize) -> bool {
        self.selected_blobs.contains(&index)
    }

    pub fn selected_blob_count(&self) -> usize {
        self.selected_blobs.len()
    }

    pub fn toggle_blob(&mut self, index: usize) {
        let SizeAudit::Ready(report) = &self.size else {
            return;
        };
        if index >= report.blobs.len() {
            return;
        }
        if !self.selected_blobs.remove(&index) {
            self.selected_blobs.insert(index);
        }
    }

    pub fn apply_blobs(&mut self) {
        let SizeAudit::Ready(report) = &self.size else {
            return;
        };
        let mut known: BTreeSet<String> = lines(&self.paths).map(str::to_owned).collect();
        let mut text = self.paths.clone();
        for index in &self.selected_blobs {
            let Some(blob) = report.blobs.get(*index) else {
                continue;
            };
            if known.insert(blob.path.clone()) {
                if !text.is_empty() && !text.ends_with(LINE_BREAK) {
                    text.push(LINE_BREAK);
                }
                text.push_str(&blob.path);
                text.push(LINE_BREAK);
            }
        }
        self.paths = text;
        self.selected_blobs.clear();
    }

    pub fn previous(&self) -> Option<&[PurgeManifest]> {
        self.previous.as_deref()
    }

    pub fn set_previous(&mut self, manifests: Vec<PurgeManifest>) {
        self.previous = Some(manifests);
    }

    pub fn purge_id(&self, target: PurgeTarget) -> Result<String, PurgeRefusal> {
        let id = match target {
            PurgeTarget::Result => self.result.as_ref().map(|report| report.purge_id.clone()),
            PurgeTarget::Previous(index) => self
                .previous
                .as_ref()
                .and_then(|manifests| manifests.get(index))
                .map(|manifest| manifest.purge_id.clone()),
        };
        id.ok_or(PurgeRefusal::NoPurge)
    }

    pub fn start_undo(&mut self, target: PurgeTarget) -> Result<String, PurgeRefusal> {
        if self.busy {
            return Err(PurgeRefusal::Busy);
        }
        let id = self.purge_id(target)?;
        self.busy = true;
        Ok(id)
    }

    pub fn start_finalize(&mut self, target: PurgeTarget) -> Result<String, PurgeRefusal> {
        if self.busy {
            return Err(PurgeRefusal::Busy);
        }
        if !self.finalize_confirmed {
            return Err(PurgeRefusal::NotConfirmed);
        }
        let id = self.purge_id(target)?;
        self.busy = true;
        Ok(id)
    }

    pub fn finish_housekeeping(&mut self) {
        self.busy = false;
        self.finalize_confirmed = false;
        self.result = None;
        self.previous = None;
        self.step = PurgeStep::Select;
    }
}
