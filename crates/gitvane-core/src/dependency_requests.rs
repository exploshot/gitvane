use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::{DEPENDENCY_INSIGHTS_SCHEMA_VERSION, DependencyAnalysisScope};

const OPERATION: &str = "dependency insights";
const REQUEST_LOCK: &str = "dependency request registry lock is poisoned";
const REQUEST_SCAN_LOCK: &str = "dependency scan registry lock is poisoned";
const REQUEST_BUDGET: &str = "dependency selection registry exceeds its bound";
pub const MAX_REQUEST_SELECTIONS: usize = 4096;

#[derive(Default)]
pub struct RequestGenerations {
    requests: Mutex<BTreeMap<String, SelectionGeneration>>,
    active_scans: Mutex<BTreeMap<String, Weak<()>>>,
}

struct SelectionGeneration {
    generation: u32,
    active: Weak<()>,
}

#[derive(Debug)]
pub struct RequestGeneration {
    selection_id: String,
    generation: u32,
    active: Arc<()>,
    _online_scan: Option<Arc<()>>,
}

pub(crate) fn invalid(detail: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::AdvisoryRecordInvalid {
            identifier: OPERATION.to_owned(),
            detail: detail.to_owned(),
        },
    }
}

fn superseded(selection_id: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::RequestSuperseded { request: selection_id.to_owned() },
    }
}

impl RequestGenerations {
    pub fn begin(&self, scope: &DependencyAnalysisScope) -> Result<RequestGeneration> {
        scope.validate_selection()?;
        let mut requests = self.requests.lock().map_err(|_| invalid(REQUEST_LOCK))?;
        if let Some(current) = requests.get(&scope.selection_id) {
            if scope.generation < current.generation {
                return Err(superseded(&scope.selection_id));
            }
        } else if requests.len() >= MAX_REQUEST_SELECTIONS {
            requests.retain(|_, selection| selection.active.strong_count() > 0);
            if requests.len() >= MAX_REQUEST_SELECTIONS {
                return Err(invalid(REQUEST_BUDGET));
            }
        }
        let active =
            match requests.get(&scope.selection_id).and_then(|entry| entry.active.upgrade()) {
                Some(active) => active,
                None => Arc::new(()),
            };
        requests.insert(
            scope.selection_id.clone(),
            SelectionGeneration { generation: scope.generation, active: Arc::downgrade(&active) },
        );
        Ok(RequestGeneration {
            selection_id: scope.selection_id.clone(),
            generation: scope.generation,
            active,
            _online_scan: None,
        })
    }

    pub fn begin_online_scan(&self, scope: &DependencyAnalysisScope) -> Result<RequestGeneration> {
        scope.validate_selection()?;
        let key = scope.selection_id.clone();
        let mut active_scans = self.active_scans.lock().map_err(|_| invalid(REQUEST_SCAN_LOCK))?;
        active_scans.retain(|_, active| active.strong_count() > 0);
        if active_scans.get(&key).is_some_and(|active| active.strong_count() > 0) {
            return Err(superseded(&key));
        }
        let scan = Arc::new(());
        active_scans.insert(key.clone(), Arc::downgrade(&scan));
        let mut request = match self.begin(scope) {
            Ok(request) => request,
            Err(error) => {
                active_scans.remove(&key);
                return Err(error);
            }
        };
        request._online_scan = Some(scan);
        Ok(request)
    }

    pub fn checkpoint(&self, request: &RequestGeneration) -> Result<()> {
        let requests = self.requests.lock().map_err(|_| invalid(REQUEST_LOCK))?;
        if requests.get(&request.selection_id).is_some_and(|entry| {
            entry.generation == request.generation
                && entry.active.ptr_eq(&Arc::downgrade(&request.active))
        }) {
            Ok(())
        } else {
            Err(superseded(&request.selection_id))
        }
    }
}

static REQUESTS: OnceLock<RequestGenerations> = OnceLock::new();

pub fn requests() -> &'static RequestGenerations {
    REQUESTS.get_or_init(RequestGenerations::default)
}

pub fn begin_request(scope: &DependencyAnalysisScope) -> Result<RequestGeneration> {
    scope.validated(DEPENDENCY_INSIGHTS_SCHEMA_VERSION)?;
    requests().begin(scope)
}

pub fn begin_online_scan(scope: &DependencyAnalysisScope) -> Result<RequestGeneration> {
    scope.validated(DEPENDENCY_INSIGHTS_SCHEMA_VERSION)?;
    requests().begin_online_scan(scope)
}
