use std::collections::HashMap;
use std::ops::Range;
use std::time::Duration;

use shared_types::repository_insights::{GraphHeatMetric, GraphHeatRange};

pub const GRAPH_HEAT_RANGE_LIMIT: u32 = 256;
pub const GRAPH_HEAT_REQUEST_DELAY: Duration = Duration::from_millis(80);
const CHURN_SATURATION: f32 = 500.0;
const FILES_CHANGED_SATURATION: f32 = 50.0;
const ALPHA_BASE: f32 = 0.08;
const ALPHA_RANGE: f32 = 0.4;
const PERCENT: f32 = 100.0;

pub const GRAPH_HEAT_CHOICES: [Option<GraphHeatMetric>; 3] =
    [None, Some(GraphHeatMetric::Churn), Some(GraphHeatMetric::FilesChanged)];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeatRequest {
    pub snapshot: String,
    pub start: u64,
    pub count: u32,
    pub metric: GraphHeatMetric,
}

#[derive(Debug, Default)]
pub struct GraphHeat {
    metric: Option<GraphHeatMetric>,
    snapshot: Option<String>,
    values: HashMap<u64, u64>,
    wanted: Option<HeatRequest>,
    failed: Option<(String, GraphHeatMetric)>,
}

fn saturation(metric: GraphHeatMetric) -> f32 {
    match metric {
        GraphHeatMetric::Churn => CHURN_SATURATION,
        GraphHeatMetric::FilesChanged => FILES_CHANGED_SATURATION,
    }
}

fn heat_percent(metric: GraphHeatMetric, value: u64) -> u32 {
    let intensity = ((value as f32).ln_1p() / saturation(metric).ln_1p()).min(1.0);
    ((ALPHA_BASE + ALPHA_RANGE * intensity) * PERCENT).round() as u32
}

impl GraphHeat {
    pub fn metric(&self) -> Option<GraphHeatMetric> {
        self.metric
    }

    pub fn select(&mut self, metric: Option<GraphHeatMetric>) {
        self.metric = metric;
        self.values.clear();
        self.wanted = None;
        self.failed = None;
    }

    pub fn percent(&self, snapshot: &str, position: u64) -> Option<u32> {
        let metric = self.metric?;
        if self.snapshot.as_deref() != Some(snapshot) {
            return None;
        }
        self.values.get(&position).map(|value| heat_percent(metric, *value))
    }

    pub fn plan(&mut self, snapshot: &str, span: Range<u64>) -> Option<HeatRequest> {
        let metric = self.metric?;
        if self.snapshot.as_deref() != Some(snapshot) {
            self.snapshot = Some(snapshot.to_owned());
            self.values.clear();
            self.wanted = None;
        }
        let start = span.clone().find(|position| !self.values.contains_key(position))?;
        let count = (span.end - start).min(u64::from(GRAPH_HEAT_RANGE_LIMIT)) as u32;
        let unchanged = self.wanted.as_ref().is_some_and(|wanted| {
            wanted.snapshot == snapshot
                && wanted.start == start
                && wanted.count == count
                && wanted.metric == metric
        });
        if unchanged {
            return None;
        }
        let request = HeatRequest { snapshot: snapshot.to_owned(), start, count, metric };
        self.wanted = Some(request.clone());
        Some(request)
    }

    pub fn first_failure(&mut self, request: &HeatRequest) -> bool {
        let key = (request.snapshot.clone(), request.metric);
        if self.failed.as_ref() == Some(&key) {
            return false;
        }
        self.failed = Some(key);
        true
    }

    pub fn is_wanted(&self, request: &HeatRequest) -> bool {
        self.wanted.as_ref() == Some(request)
    }

    pub fn apply(&mut self, range: GraphHeatRange) {
        if self.metric == Some(range.metric) && self.snapshot.as_deref() == Some(&range.snapshot) {
            self.values.extend(range.points.into_iter().map(|point| (point.position, point.value)));
        }
    }
}
