use std::collections::HashMap;

use shared_errors::Result;
use shared_types::DiffFileSummary;

use super::diff::path_title;
use super::pull_request_preview::{PreviewModel, PreviewPanelView, PreviewTarget};
use super::short_oid;
use crate::copy;

const CHANGED_PATH_ROW_LIMIT: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComparisonAction {
    Pin(u64),
    Start,
    CopyConfiguration,
    Close,
}

struct ComparedPair {
    number: u64,
    base: String,
    head: String,
    changed: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ComparisonView {
    pub number: u64,
    pub notice: Option<&'static str>,
    pub stale: bool,
    pub can_pin: bool,
    pub can_close: bool,
    pub can_start: bool,
    pub can_copy: bool,
    pub revisions: Vec<String>,
    pub changed: Vec<String>,
    pub hidden: usize,
    pub base_panel: Option<PreviewPanelView>,
}

#[derive(Default)]
pub struct PreviewComparison {
    pub bases: HashMap<u64, String>,
    pub base: PreviewModel,
    pair: Option<ComparedPair>,
    sequence: u64,
}

impl PreviewComparison {
    pub fn set_bases(&mut self, bases: HashMap<u64, String>) {
        let compared = self.pair.as_ref().map(|pair| pair.number);
        let held = compared.and_then(|number| self.bases.remove_entry(&number));
        self.bases = held.into_iter().chain(bases).collect();
    }

    pub fn begin_pair(
        &mut self,
        number: u64,
        head: &PreviewTarget,
    ) -> std::result::Result<(String, String, u64), &'static str> {
        let base = self
            .bases
            .get(&number)
            .filter(|base| **base != head.revision)
            .ok_or(copy::REVIEW_PREVIEW_TARGET_MISSING)?
            .clone();
        let pinned =
            PreviewTarget { pull_request_id: head.pull_request_id.clone(), revision: base.clone() };
        self.base.close();
        self.base.set_targets(HashMap::from([(number, pinned)]));
        self.pair = Some(ComparedPair {
            number,
            base: base.clone(),
            head: head.revision.clone(),
            changed: Vec::new(),
        });
        self.sequence += 1;
        Ok((base, head.revision.clone(), self.sequence))
    }

    pub fn apply_changed(
        &mut self,
        sequence: u64,
        files: Result<Vec<DiffFileSummary>>,
    ) -> Result<()> {
        let Some(pair) = self.pair.as_mut().filter(|_| self.sequence == sequence) else {
            return Ok(());
        };
        pair.changed = files?
            .iter()
            .map(|file| path_title(&file.old_path, &file.new_path))
            .filter(|row| !row.is_empty())
            .collect();
        Ok(())
    }

    pub fn close(&mut self) {
        self.pair = None;
        self.base.close();
        self.base.set_targets(HashMap::new());
        self.sequence += 1;
    }

    pub fn view(&self, number: u64, head: &PreviewTarget) -> Option<ComparisonView> {
        let base = self.bases.get(&number);
        let pair = self.pair.as_ref().filter(|pair| pair.number == number);
        if pair.is_none() && base.is_some_and(|base| *base == head.revision) {
            return None;
        }
        let mut view = ComparisonView {
            number,
            can_pin: base.is_some_and(|base| *base != head.revision),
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
        view.changed = pair.changed.iter().take(CHANGED_PATH_ROW_LIMIT).cloned().collect();
        view.hidden = pair.changed.len().saturating_sub(CHANGED_PATH_ROW_LIMIT);
        view.base_panel = self.base.panel(Some(pair.number));
        Some(view)
    }
}
