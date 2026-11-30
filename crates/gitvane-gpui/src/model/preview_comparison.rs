use std::collections::HashMap;

use shared_errors::Result;
use shared_types::DiffFileSummary;
use shared_types::pull_request_ipc::NormalizedPullRequest;

use super::pull_request_preview::{
    PreviewModel, PreviewOpenRefusal, PreviewPanelView, PreviewTarget, pull_request_number,
};
use super::short_oid;
use crate::copy;

const CHANGED_PATH_ROW_LIMIT: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComparisonAction {
    Pin(u64),
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComparedPair {
    pub number: u64,
    pub base: String,
    pub head: String,
}

#[derive(Debug, Clone, Default)]
pub struct ComparisonView {
    pub number: u64,
    pub notice: Option<&'static str>,
    pub stale: bool,
    pub loading: bool,
    pub can_compare: bool,
    pub can_refresh: bool,
    pub can_close: bool,
    pub revisions: Vec<String>,
    pub changed: Vec<String>,
    pub hidden: usize,
    pub base_panel: Option<PreviewPanelView>,
}

pub fn preview_bases(items: &[NormalizedPullRequest]) -> Result<HashMap<u64, String>> {
    items
        .iter()
        .filter_map(|item| item.base_oid.as_ref().map(|base| (item, base)))
        .map(|(item, base)| Ok((pull_request_number(item)?, base.clone())))
        .collect()
}

fn changed_row(file: &DiffFileSummary) -> Option<String> {
    match (file.old_path.as_deref(), file.new_path.as_deref()) {
        (Some(old), Some(new)) if old != new => {
            Some(format!("{old}{}{new}", copy::PREVIEW_COMPARE_RENAMED))
        }
        (Some(path), _) | (None, Some(path)) => Some(path.to_owned()),
        (None, None) => None,
    }
}

#[derive(Default)]
pub struct PreviewComparison {
    bases: HashMap<u64, String>,
    pair: Option<ComparedPair>,
    changed: Option<Vec<String>>,
    base: PreviewModel,
    sequence: u64,
}

impl PreviewComparison {
    pub fn set_bases(&mut self, bases: HashMap<u64, String>) {
        self.bases = bases;
    }

    pub fn extend_bases(&mut self, bases: HashMap<u64, String>) {
        self.bases.extend(bases);
    }

    pub fn base(&self) -> &PreviewModel {
        &self.base
    }

    pub fn base_mut(&mut self) -> &mut PreviewModel {
        &mut self.base
    }

    pub fn is_current(&self, sequence: u64) -> bool {
        self.sequence == sequence
    }

    pub fn begin_pair(
        &mut self,
        number: u64,
        head: &PreviewTarget,
    ) -> std::result::Result<(ComparedPair, u64), PreviewOpenRefusal> {
        let base = self.bases.get(&number).ok_or(PreviewOpenRefusal::Missing)?.clone();
        let pair = ComparedPair { number, base: base.clone(), head: head.revision.clone() };
        let pinned =
            PreviewTarget { pull_request_id: head.pull_request_id.clone(), revision: base };
        self.base.close();
        self.base.set_targets(HashMap::from([(number, pinned)]));
        self.pair = Some(pair.clone());
        self.changed = None;
        self.sequence += 1;
        Ok((pair, self.sequence))
    }

    pub fn apply_changed(&mut self, sequence: u64, files: &[DiffFileSummary]) {
        if self.sequence == sequence {
            self.changed = Some(files.iter().filter_map(changed_row).collect());
        }
    }

    pub fn close(&mut self) {
        self.pair = None;
        self.changed = None;
        self.base.close();
        self.base.set_targets(HashMap::new());
        self.sequence += 1;
    }

    pub fn view(
        &self,
        number: u64,
        head: std::result::Result<&PreviewTarget, PreviewOpenRefusal>,
    ) -> ComparisonView {
        let base = self.bases.get(&number);
        let comparable = base.is_some() && head.is_ok();
        let mut view = ComparisonView {
            number,
            can_compare: comparable && self.pair.is_none(),
            can_refresh: comparable && self.pair.is_some(),
            can_close: self.pair.is_some(),
            notice: match (&head, base) {
                (Err(refusal), _) => Some(refusal.summary()),
                (Ok(_), None) => Some(copy::PREVIEW_COMPARE_BASE_ABSENT),
                (Ok(_), Some(_)) => None,
            },
            ..ComparisonView::default()
        };
        let Some(pair) = &self.pair else {
            return view;
        };
        view.stale = pair.number != number
            || base != Some(&pair.base)
            || head.is_ok_and(|target| target.revision != pair.head)
            || head.is_err();
        view.revisions = vec![
            format!("{}{}", copy::PREVIEW_COMPARE_BASE_PREFIX, short_oid(&pair.base)),
            format!("{}{}", copy::PREVIEW_COMPARE_HEAD_PREFIX, short_oid(&pair.head)),
        ];
        view.loading = self.changed.is_none();
        if let Some(changed) = &self.changed {
            view.changed = changed.iter().take(CHANGED_PATH_ROW_LIMIT).cloned().collect();
            view.hidden = changed.len().saturating_sub(CHANGED_PATH_ROW_LIMIT);
        }
        view.base_panel = self.base.panel(Some(pair.number));
        view
    }
}
