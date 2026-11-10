use std::collections::HashMap;
use std::path::{Path, PathBuf};

use shared_types::{CommitIdentity, CommitRequest, Signature};
use workspace_runtime::mutations::MutationOperation;

const PARAGRAPH_BREAK: &str = "\n\n";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ComposerField {
    #[default]
    Summary,
    Description,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposerRefusal {
    EmptyMessage,
    NothingStaged,
    IdentityMissing,
    AmendHeadUnknown,
    AmendHeadChanged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommitMoment {
    pub timestamp: i64,
    pub offset_minutes: i32,
}

#[derive(Debug, Clone, Default)]
pub struct ComposerModel {
    summary: String,
    description: String,
    amend: bool,
    amend_head: Option<String>,
    field: ComposerField,
    committing: bool,
}

impl ComposerModel {
    pub fn summary(&self) -> &str {
        &self.summary
    }

    pub fn description(&self) -> &str {
        &self.description
    }

    pub fn field(&self) -> ComposerField {
        self.field
    }

    pub fn focus(&mut self, field: ComposerField) {
        self.field = field;
    }

    pub fn active_text(&self) -> &str {
        match self.field {
            ComposerField::Summary => &self.summary,
            ComposerField::Description => &self.description,
        }
    }

    pub fn set_active_text(&mut self, text: String) {
        match self.field {
            ComposerField::Summary => self.summary = text,
            ComposerField::Description => self.description = text,
        }
    }

    pub fn amend(&self) -> bool {
        self.amend
    }

    pub fn toggle_amend(&mut self, head: Option<&str>) {
        self.amend = !self.amend;
        self.amend_head = head.filter(|_| self.amend).map(str::to_owned);
    }

    pub fn committing(&self) -> bool {
        self.committing
    }

    pub fn set_committing(&mut self, committing: bool) {
        self.committing = committing;
    }

    pub fn message(&self) -> String {
        let summary = self.summary.trim();
        let description = self.description.trim();
        if description.is_empty() {
            summary.to_owned()
        } else {
            format!("{summary}{PARAGRAPH_BREAK}{description}")
        }
    }

    pub fn submit(
        &self,
        staged: usize,
        identity: Option<&CommitIdentity>,
        head: Option<&str>,
        moment: CommitMoment,
    ) -> Result<MutationOperation, ComposerRefusal> {
        if self.summary.trim().is_empty() {
            return Err(ComposerRefusal::EmptyMessage);
        }
        if !self.amend && staged == 0 {
            return Err(ComposerRefusal::NothingStaged);
        }
        let identity = identity.ok_or(ComposerRefusal::IdentityMissing)?;
        if self.amend {
            let head = head.ok_or(ComposerRefusal::AmendHeadUnknown)?;
            if self.amend_head.as_deref() != Some(head) {
                return Err(ComposerRefusal::AmendHeadChanged);
            }
        }
        let request = CommitRequest {
            message: self.message(),
            author: Signature {
                name: identity.name.clone(),
                email: identity.email.clone(),
                timestamp: moment.timestamp,
                offset_minutes: moment.offset_minutes,
            },
            author_date: None,
            committer_date: None,
            no_verify: false,
        };
        Ok(if self.amend {
            MutationOperation::AmendCommit { request }
        } else {
            MutationOperation::CreateCommit { request }
        })
    }

    pub fn reset(&mut self) {
        self.summary.clear();
        self.description.clear();
        self.amend = false;
        self.amend_head = None;
        self.field = ComposerField::Summary;
    }

    fn is_blank(&self) -> bool {
        self.summary.is_empty() && self.description.is_empty() && !self.amend
    }

    fn draft(&self) -> Self {
        Self { committing: false, field: ComposerField::Summary, ..self.clone() }
    }
}

#[derive(Debug, Default)]
pub struct CommitDrafts {
    drafts: HashMap<PathBuf, ComposerModel>,
}

impl CommitDrafts {
    pub fn take(&mut self, path: &Path) -> Option<ComposerModel> {
        self.drafts.remove(path)
    }

    pub fn keep(&mut self, path: PathBuf, composer: &ComposerModel) {
        if composer.is_blank() {
            self.drafts.remove(&path);
        } else {
            self.drafts.insert(path, composer.draft());
        }
    }
}
