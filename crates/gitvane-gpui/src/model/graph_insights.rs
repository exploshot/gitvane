use shared_errors::{Error, Result};
use shared_types::repository_insights::GraphDateMap;

pub const GRAPH_INSIGHTS_BAR_MIN_FRACTION: f32 = 0.05;
const INVALID_BIN_RANGE: &str = "the date range does not match the loaded commit date map";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BinRange {
    pub from: usize,
    pub to: usize,
}

impl BinRange {
    pub fn contains(self, bin: usize) -> bool {
        (self.from..=self.to).contains(&bin)
    }
}

#[derive(Debug, Default)]
pub struct GraphInsights {
    enabled: bool,
    loading: bool,
    failed: bool,
    map: Option<GraphDateMap>,
    pending_start: Option<usize>,
    selected: Option<BinRange>,
    empty: bool,
}

pub fn bar_fraction(count: u64, peak: u64) -> f32 {
    if peak == 0 {
        return GRAPH_INSIGHTS_BAR_MIN_FRACTION;
    }
    (count as f32 / peak as f32).max(GRAPH_INSIGHTS_BAR_MIN_FRACTION)
}

pub fn bin_bounds(map: &GraphDateMap, range: BinRange) -> Result<(i64, i64)> {
    let invalid = || Error::Validation { reason: INVALID_BIN_RANGE.to_owned() };
    let count = map.bins.len() as u128;
    let earliest = i128::from(map.earliest_timestamp);
    let span =
        u128::try_from(i128::from(map.latest_timestamp) - earliest + 1).map_err(|_| invalid())?;
    if count == 0 || range.to < range.from || range.to as u128 >= count {
        return Err(invalid());
    }
    let start = earliest + (span * range.from as u128).div_ceil(count) as i128;
    let end = earliest + (span * (range.to as u128 + 1)).div_ceil(count) as i128 - 1;
    let start = i64::try_from(start).map_err(|_| invalid())?;
    let end = i64::try_from(end).map_err(|_| invalid())?;
    Ok((start, end))
}

impl GraphInsights {
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn toggle(&mut self) {
        self.enabled = !self.enabled;
        self.failed = false;
        if !self.enabled {
            self.clear();
        }
    }

    pub fn wants_load(&self, snapshot: &str) -> bool {
        self.enabled
            && !self.loading
            && !self.failed
            && self.map.as_ref().is_none_or(|map| map.snapshot != snapshot)
    }

    pub fn begin_load(&mut self) {
        self.loading = true;
        self.clear();
        self.map = None;
    }

    pub fn finish_load(&mut self, outcome: Option<GraphDateMap>) {
        self.loading = false;
        self.failed = outcome.is_none();
        self.map = outcome;
    }

    pub fn map(&self) -> Option<&GraphDateMap> {
        self.map.as_ref()
    }

    pub fn click_bin(&mut self, bin: usize) -> Option<BinRange> {
        self.empty = false;
        match self.pending_start.take() {
            None => {
                self.pending_start = Some(bin);
                self.selected = None;
                None
            }
            Some(start) => {
                let range = BinRange { from: start.min(bin), to: start.max(bin) };
                self.selected = Some(range);
                Some(range)
            }
        }
    }

    pub fn bounds(&self, range: BinRange) -> Result<(i64, i64)> {
        let map = self
            .map
            .as_ref()
            .ok_or_else(|| Error::Validation { reason: INVALID_BIN_RANGE.to_owned() })?;
        bin_bounds(map, range)
    }

    pub fn mark_empty(&mut self, empty: bool) {
        self.empty = empty;
    }

    pub fn is_empty_range(&self) -> bool {
        self.empty
    }

    pub fn clear(&mut self) {
        self.pending_start = None;
        self.selected = None;
        self.empty = false;
    }

    pub fn has_selection(&self) -> bool {
        self.pending_start.is_some() || self.selected.is_some()
    }

    pub fn marks(&self, bin: usize) -> bool {
        self.pending_start == Some(bin) || self.selected.is_some_and(|range| range.contains(bin))
    }
}
