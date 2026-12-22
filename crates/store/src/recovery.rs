use std::collections::BTreeMap;
use std::io::Write;
use std::sync::{Arc, Mutex, Weak};

use redb::TableHandle;
use shared_errors::Error;
use shared_types::CommitNode;

use crate::StoreHandle;
use crate::{COMMIT_GRAPH_CACHE_TABLE, get_commit_graph, put_commit_graph};

const CACHE_MISS_OPERATION: &str = "reconstruct_cache_miss";
const CACHE_MISS_DETAIL: &str = "cache absent or transaction not committed; reconstructing";
const FLIGHT_LOCK_OPERATION: &str = "cache_flight_lock";
const DIAGNOSTIC_WRITE_OPERATION: &str = "cache_diagnostic_write";

type Flight = Mutex<Option<CommitGraphRead>>;
type FlightKey = (usize, Vec<u8>);
static FLIGHTS: Mutex<BTreeMap<FlightKey, Weak<Flight>>> = Mutex::new(BTreeMap::new());

#[derive(Clone, Debug)]
pub struct CommitGraphRead {
    pub nodes: Vec<CommitNode>,
    pub diagnostics: Vec<Arc<Error>>,
}

pub fn get_or_compute_commit_graph<F>(
    database: &StoreHandle,
    cache_key: &[u8],
    compute: F,
) -> Result<Vec<CommitNode>, Error>
where
    F: FnOnce() -> Result<Vec<CommitNode>, Error>,
{
    let read = get_or_compute_commit_graph_report(database, cache_key, compute)?;
    for diagnostic in &read.diagnostics {
        writeln!(std::io::stderr().lock(), "{diagnostic}")
            .map_err(|error| diagnostic_error(DIAGNOSTIC_WRITE_OPERATION, error))?;
    }
    Ok(read.nodes)
}

pub fn get_or_compute_commit_graph_report<F>(
    database: &StoreHandle,
    cache_key: &[u8],
    compute: F,
) -> Result<CommitGraphRead, Error>
where
    F: FnOnce() -> Result<Vec<CommitNode>, Error>,
{
    let flight = {
        let mut flights =
            FLIGHTS.lock().map_err(|error| diagnostic_error(FLIGHT_LOCK_OPERATION, error))?;
        flights.retain(|_, flight| flight.strong_count() > 0);
        let key = (std::ptr::from_ref(database) as usize, cache_key.to_vec());
        match flights.get(&key).and_then(Weak::upgrade) {
            Some(flight) => flight,
            None => {
                let flight = Arc::new(Mutex::new(None));
                flights.insert(key, Arc::downgrade(&flight));
                flight
            }
        }
    };
    let mut completed =
        flight.lock().map_err(|error| diagnostic_error(FLIGHT_LOCK_OPERATION, error))?;
    if let Some(read) = completed.as_ref() {
        return Ok(read.clone());
    }
    let mut diagnostics = Vec::new();
    match get_commit_graph(database, cache_key) {
        Ok(Some(nodes)) => return Ok(CommitGraphRead { nodes, diagnostics }),
        Ok(None) => {
            diagnostics.push(Arc::new(diagnostic_error(CACHE_MISS_OPERATION, CACHE_MISS_DETAIL)))
        }
        Err(error) => diagnostics.push(Arc::new(error)),
    }
    let nodes = compute()?;
    if let Err(error) = put_commit_graph(database, cache_key, &nodes) {
        diagnostics.push(Arc::new(error));
    }
    let read = CommitGraphRead { nodes, diagnostics };
    *completed = Some(read.clone());
    Ok(read)
}

fn diagnostic_error(operation: &'static str, detail: impl std::fmt::Display) -> Error {
    Error::Store {
        operation,
        table: COMMIT_GRAPH_CACHE_TABLE.name().to_string(),
        detail: detail.to_string(),
    }
}
