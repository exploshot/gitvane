use std::collections::HashMap;

use shared_types::DiffFileSummary;

use super::pull_request_preview::{
    PreviewModel, PreviewOpenRefusal, PreviewPanelView, PreviewTarget,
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
struct ComparedPair {
    pub number: u64,
    pub base: String,
    pub head: String,
}

#[derive(Debug, Clone, Default)]
pub struct ComparisonView {
    pub number: u64,
    pub notice: Option<&'static str>,
    pub stale: bool,
    pub can_compare: bool,
    pub can_refresh: bool,
    pub can_close: bool,
    pub revisions: Vec<String>,
    pub changed: Vec<String>,
    pub hidden: usize,
    pub base_panel: Option<PreviewPanelView>,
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
    ) -> std::result::Result<(String, String, u64), PreviewOpenRefusal> {
        let base = self
            .bases
            .get(&number)
            .filter(|base| **base != head.revision)
            .ok_or(PreviewOpenRefusal::Missing)?
            .clone();
        let pinned =
            PreviewTarget { pull_request_id: head.pull_request_id.clone(), revision: base.clone() };
        self.base.close();
        self.base.set_targets(HashMap::from([(number, pinned)]));
        self.pair = Some(ComparedPair { number, base: base.clone(), head: head.revision.clone() });
        self.changed = None;
        self.sequence += 1;
        Ok((base, head.revision.clone(), self.sequence))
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

    pub fn view(&self, number: u64, head: &PreviewTarget) -> Option<ComparisonView> {
        let base = self.bases.get(&number);
        if base.is_some_and(|base| *base == head.revision) {
            return None;
        }
        let pair = self.pair.as_ref().filter(|pair| pair.number == number);
        let mut view = ComparisonView {
            number,
            can_compare: base.is_some() && pair.is_none(),
            can_refresh: base.is_some() && pair.is_some(),
            can_close: pair.is_some(),
            notice: base.is_none().then_some(copy::PREVIEW_COMPARE_BASE_ABSENT),
            ..ComparisonView::default()
        };
        let Some(pair) = pair else {
            return Some(view);
        };
        view.stale = base != Some(&pair.base) || head.revision != pair.head;
        view.revisions = vec![
            format!("{}{}", copy::PREVIEW_COMPARE_BASE_PREFIX, short_oid(&pair.base)),
            format!("{}{}", copy::PREVIEW_COMPARE_HEAD_PREFIX, short_oid(&pair.head)),
        ];
        if let Some(changed) = &self.changed {
            view.changed = changed.iter().take(CHANGED_PATH_ROW_LIMIT).cloned().collect();
            view.hidden = changed.len().saturating_sub(CHANGED_PATH_ROW_LIMIT);
        }
        view.base_panel = self.base.panel(Some(pair.number));
        Some(view)
    }
}
