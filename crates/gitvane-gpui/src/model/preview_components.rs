use shared_errors::Result;
use shared_types::DiffFileStatus;
use shared_types::preview::{
    MAX_PREVIEW_ADAPTER_INSTANCES, PreviewAdapterSnapshot, PreviewAdapterStatus,
};
use shared_types::provider::ProviderChangedFile;
use workspace_runtime::preview_adapter::snapshot_without_instances;
use workspace_runtime::preview_mapping::renders;

use super::pull_request_preview::PreviewSide;
use crate::copy;
use crate::messages::escape_control;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewStep {
    Previous,
    Next,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewFile {
    head: Option<String>,
    base: Option<String>,
}

impl PreviewFile {
    pub fn on(&self, side: PreviewSide) -> Option<&str> {
        match side {
            PreviewSide::Head => self.head.as_deref(),
            PreviewSide::Base => self.base.as_deref(),
        }
    }
}

impl From<&ProviderChangedFile> for PreviewFile {
    fn from(file: &ProviderChangedFile) -> Self {
        let base = match file.kind {
            DiffFileStatus::Added | DiffFileStatus::Copied => None,
            DiffFileStatus::Modified
            | DiffFileStatus::Deleted
            | DiffFileStatus::Renamed
            | DiffFileStatus::TypeChanged => {
                file.previous_path.clone().or_else(|| Some(file.path.clone()))
            }
        };
        let head = (file.kind != DiffFileStatus::Deleted).then(|| file.path.clone());
        Self { head, base }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewFileView {
    pub path: String,
    pub line: Option<&'static str>,
    pub limited: bool,
    pub position: Option<(usize, usize)>,
}

#[derive(Default)]
enum PageReport {
    #[default]
    Waiting,
    Read(PreviewAdapterSnapshot),
    Failed,
}

pub struct PreviewComponents {
    source_prefix: String,
    document: u64,
    greeted: bool,
    report: PageReport,
    position: usize,
    unseen: bool,
    published: Option<PreviewAdapterSnapshot>,
    publishing: bool,
}

impl PreviewComponents {
    pub fn new(source_prefix: String) -> Self {
        Self {
            source_prefix,
            document: 0,
            greeted: false,
            report: PageReport::Waiting,
            position: 0,
            unseen: true,
            published: None,
            publishing: false,
        }
    }

    pub fn source_prefix(&self) -> &str {
        &self.source_prefix
    }

    pub fn begin_document(&mut self, document: u64) {
        if self.document != document {
            self.document = document;
            self.greeted = false;
            self.position = 0;
            if !self.ended() {
                self.report = PageReport::Waiting;
            }
        }
    }

    pub fn greet(&mut self) -> bool {
        !std::mem::replace(&mut self.greeted, true)
    }

    pub fn ended(&self) -> bool {
        matches!(self.report, PageReport::Failed)
    }

    pub fn settle(&mut self, document: u64, outcome: Result<PreviewAdapterSnapshot>) -> Result<()> {
        if self.document != document || self.ended() {
            return Ok(());
        }
        let snapshot = outcome.inspect_err(|_| self.report = PageReport::Failed)?;
        self.report = PageReport::Read(snapshot);
        Ok(())
    }

    pub fn begin_publish(&mut self) -> Option<PreviewAdapterSnapshot> {
        let latest = match &self.report {
            PageReport::Waiting => return None,
            PageReport::Read(snapshot) => snapshot.clone(),
            PageReport::Failed => snapshot_without_instances(PreviewAdapterStatus::Error),
        };
        if self.publishing || self.published.as_ref() == Some(&latest) {
            return None;
        }
        self.publishing = true;
        self.published = Some(latest.clone());
        Some(latest)
    }

    pub fn end_publish(&mut self) {
        self.publishing = false;
    }

    pub fn refile(&mut self) {
        self.published = None;
    }

    pub fn reselect(&mut self) {
        self.position = 0;
        self.unseen = true;
    }

    fn instances(&self, path: &str) -> Vec<&str> {
        match (&self.report, path.strip_prefix(self.source_prefix.as_str())) {
            (PageReport::Read(snapshot), Some(path)) => snapshot
                .instances
                .iter()
                .filter(|instance| instance.source.path == path)
                .map(|instance| instance.instance_id.as_str())
                .collect(),
            _ => Vec::new(),
        }
    }

    pub fn reveal(&mut self, path: &str) -> Option<String> {
        let first = self.instances(path).first().copied().filter(|_| self.unseen)?.to_owned();
        self.unseen = false;
        Some(first)
    }

    pub fn step(&mut self, path: &str, step: PreviewStep) -> Option<String> {
        let instances = self.instances(path);
        let last = instances.len().checked_sub(1)?;
        let position = match (step, self.position.min(last)) {
            (PreviewStep::Next, at) if at == last => 0,
            (PreviewStep::Next, at) => at + 1,
            (PreviewStep::Previous, 0) => last,
            (PreviewStep::Previous, at) => at - 1,
        };
        let instance = instances[position].to_owned();
        self.position = position;
        Some(instance)
    }

    pub fn view(&self, file: &PreviewFile, side: PreviewSide) -> Option<PreviewFileView> {
        let (other, missing) = match side {
            PreviewSide::Head => (PreviewSide::Base, copy::PREVIEW_FILE_REMOVED),
            PreviewSide::Base => (PreviewSide::Head, copy::PREVIEW_FILE_NEW),
        };
        let Some(path) = file.on(side) else {
            return Some(PreviewFileView {
                path: escape_control(file.on(other)?),
                line: Some(missing.as_str()),
                limited: false,
                position: None,
            });
        };
        let count = self.instances(path).len();
        let position = count.checked_sub(1).map(|last| (self.position.min(last) + 1, count));
        let (line, limited) = match &self.report {
            PageReport::Read(snapshot) => {
                let line = match snapshot.status {
                    PreviewAdapterStatus::Unsupported => Some(copy::PREVIEW_FILE_UNSUPPORTED),
                    PreviewAdapterStatus::Available if count > 0 => None,
                    PreviewAdapterStatus::Available
                        if renders(snapshot.adapter_name.as_deref(), path) =>
                    {
                        Some(copy::PREVIEW_FILE_ABSENT)
                    }
                    PreviewAdapterStatus::Available => Some(copy::PREVIEW_FILE_WITHOUT_COMPONENT),
                    PreviewAdapterStatus::Absent
                    | PreviewAdapterStatus::Error
                    | PreviewAdapterStatus::Unavailable => None,
                };
                (line, snapshot.instances.len() == MAX_PREVIEW_ADAPTER_INSTANCES)
            }
            PageReport::Waiting | PageReport::Failed => (None, false),
        };
        Some(PreviewFileView {
            path: escape_control(path),
            line: line.map(|text| text.as_str()),
            limited,
            position,
        })
    }
}
