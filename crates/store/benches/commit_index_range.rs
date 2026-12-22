use std::fmt::Display;
use std::hint::black_box;
use std::io::Write;
use std::time::Instant;

use serde::Serialize;
use shared_errors::Error;
use shared_types::{CommitNode, CommitRange, Signature};

const POPULATION: usize = 600_000;
const CHUNK: usize = 10_000;
const REPETITIONS: usize = 40;
const WARMUPS: usize = 2;
const STARTS: [u64; 3] = [0, 50_000, 500_000];
const COUNTS: [u32; 4] = [60, 500, 1024, 5000];
const TWO_MS_NS: u64 = 2_000_000;
const REPO: &str = "benchmark-ordinary";
const SNAPSHOT: &str = "deterministic-600k-v1";

fn failure(error: impl Display) -> Error {
    Error::Store {
        operation: "commit_index_range_benchmark",
        table: "commit_index_v3".into(),
        detail: error.to_string(),
    }
}

fn require(condition: bool, message: &str) -> Result<(), Error> {
    if !condition {
        return Err(failure(message));
    }
    Ok(())
}

fn node(index: usize) -> CommitNode {
    let mut parents = Vec::new();
    if index + 1 < POPULATION {
        parents.push(format!("{:040x}", index + 1));
    }
    if index.is_multiple_of(17) && index + 7 < POPULATION {
        parents.push(format!("{:040x}", index + 7));
    }
    CommitNode {
        sha: format!("{index:040x}"),
        parents,
        author: Signature {
            name: format!("Fixture contributor {}", index % 97),
            email: format!("contributor-{}@example.test", index % 97),
            timestamp: 1_700_000_000 - index as i64,
            offset_minutes: 60,
        },
        committer: Signature {
            name: "Fixture integration maintainer".into(),
            email: "integration@example.test".into(),
            timestamp: 1_700_000_000 - index as i64,
            offset_minutes: 0,
        },
        summary: format!(
            "package-{}: update build inputs and regression coverage ({index})",
            index % 1024
        ),
        body: Some(format!(
            "Refresh the package definition after upstream changes.\n\nVerify dependency resolution, preserve platform checks, and document the resulting behavior.\nFixture change: {index}; review: https://example.test/review/{index}\n"
        )),
    }
}

fn validate(range: &CommitRange, start: u64, count: u32) -> Result<(), Error> {
    require(range.snapshot == SNAPSHOT && range.start == start, "range identity mismatch")?;
    require(
        range.indexed_count == POPULATION as u64 && range.is_complete,
        "range population mismatch",
    )?;
    require(
        !range.nodes.is_empty() && range.nodes.len() == count as usize,
        "range is empty or truncated",
    )?;
    for (offset, actual) in range.nodes.iter().enumerate() {
        let expected = node(start as usize + offset);
        require(
            actual.sha == expected.sha
                && actual.parents == expected.parents
                && actual.summary == expected.summary
                && actual.body == expected.body,
            "range ordinal or payload mismatch",
        )?;
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    start: u64,
    count: u32,
    returned_json_bytes: usize,
    read_nanoseconds: Vec<u64>,
    p50_nanoseconds: u64,
    p95_nanoseconds: u64,
    max_nanoseconds: u64,
    at_least_two_ms: usize,
}

fn elapsed_ns(start: Instant) -> Result<u64, Error> {
    u64::try_from(start.elapsed().as_nanos()).map_err(failure)
}

fn percentile(sorted: &[u64], numerator: usize) -> Result<u64, Error> {
    require(!sorted.is_empty(), "no timing samples")?;
    sorted
        .get((sorted.len() * numerator).div_ceil(100) - 1)
        .copied()
        .ok_or_else(|| failure("missing percentile sample"))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    schema_version: u32,
    run_id: String,
    revision_label: String,
    profile: &'static str,
    os: &'static str,
    architecture: &'static str,
    debug_assertions: bool,
    population: usize,
    database_bytes: u64,
    node_json_bytes_min: usize,
    node_json_bytes_max: usize,
    warmups_per_case: usize,
    repetitions_per_case: usize,
    cache_state: &'static str,
    timed_boundary: &'static str,
    limitations: &'static str,
    cases: Vec<Case>,
}

fn main() -> Result<(), Error> {
    let run_id = std::env::var("HISTORY_BENCH_RUN_ID").map_err(failure)?;
    let revision_label = std::env::var("HISTORY_BENCH_REVISION").map_err(failure)?;
    require(!run_id.is_empty() && !revision_label.is_empty(), "benchmark provenance is required")?;
    require(!cfg!(debug_assertions), "benchmark requires optimized bench profile")?;
    let directory = tempfile::tempdir().map_err(failure)?;
    let path = directory.path().join("ordinary.redb");
    let db = store::StoreHandle::from(redb::Database::create(&path).map_err(failure)?);
    store::begin_commit_index(&db, REPO, SNAPSHOT)?;
    let mut node_json_bytes_min = usize::MAX;
    let mut node_json_bytes_max = 0;
    for start in (0..POPULATION).step_by(CHUNK) {
        let nodes: Vec<_> = (start..(start + CHUNK).min(POPULATION)).map(node).collect();
        require(!nodes.is_empty(), "empty fixture chunk")?;
        for value in &nodes {
            let bytes = serde_json::to_vec(value).map_err(failure)?.len();
            node_json_bytes_min = node_json_bytes_min.min(bytes);
            node_json_bytes_max = node_json_bytes_max.max(bytes);
        }
        let layout = nodes
            .iter()
            .enumerate()
            .map(|(offset, node)| shared_types::GraphLayoutRow {
                sha: node.sha.clone(),
                row: start + offset,
                lane: 0,
                edges: Vec::new(),
            })
            .collect::<Vec<_>>();
        store::append_indexed_commits(&db, REPO, SNAPSHOT, start as u64, &nodes, &layout, &[])?;
    }
    let status = store::finish_commit_index(&db, REPO, SNAPSHOT)?;
    require(
        status.is_complete && status.indexed_count == POPULATION as u64,
        "fixture did not complete",
    )?;
    require(
        node_json_bytes_min > 0 && node_json_bytes_min <= node_json_bytes_max,
        "fixture size population missing",
    )?;
    let mut cases = Vec::new();
    for start in STARTS {
        for count in COUNTS {
            let range = store::get_commit_range(&db, REPO, SNAPSHOT, start, count)?;
            validate(&range, start, count)?;
            cases.push(Case {
                start,
                count,
                returned_json_bytes: serde_json::to_vec(&range).map_err(failure)?.len(),
                read_nanoseconds: Vec::with_capacity(REPETITIONS),
                p50_nanoseconds: 0,
                p95_nanoseconds: 0,
                max_nanoseconds: 0,
                at_least_two_ms: 0,
            });
        }
    }
    require(
        cases.len() == STARTS.len() * COUNTS.len() && !cases.is_empty(),
        "missing benchmark cases",
    )?;
    for round in 0..WARMUPS + REPETITIONS {
        for offset in 0..cases.len() {
            let index = (offset + round) % cases.len();
            let case = cases.get_mut(index).ok_or_else(|| failure("missing benchmark case"))?;
            let start = Instant::now();
            let range =
                store::get_commit_range(black_box(&db), REPO, SNAPSHOT, case.start, case.count)?;
            let elapsed = elapsed_ns(start)?;
            validate(black_box(&range), case.start, case.count)?;
            if round >= WARMUPS {
                case.read_nanoseconds.push(elapsed);
            }
        }
    }
    for case in &mut cases {
        require(case.read_nanoseconds.len() == REPETITIONS, "incomplete timing population")?;
        let mut sorted = case.read_nanoseconds.clone();
        sorted.sort_unstable();
        case.p50_nanoseconds = percentile(&sorted, 50)?;
        case.p95_nanoseconds = percentile(&sorted, 95)?;
        case.max_nanoseconds =
            sorted.last().copied().ok_or_else(|| failure("missing maximum sample"))?;
        case.at_least_two_ms = sorted.iter().filter(|value| **value >= TWO_MS_NS).count();
    }
    let report = Report {
        schema_version: 1,
        run_id,
        revision_label,
        profile: "ordinary-deterministic-v1",
        os: std::env::consts::OS,
        architecture: std::env::consts::ARCH,
        debug_assertions: cfg!(debug_assertions),
        population: status.indexed_count as usize,
        database_bytes: std::fs::metadata(&path).map_err(failure)?.len(),
        node_json_bytes_min,
        node_json_bytes_max,
        warmups_per_case: WARMUPS,
        repetitions_per_case: REPETITIONS,
        cache_state: "same process after fixture writes, validation and explicit warmups; OS cache not evicted",
        timed_boundary: "public store::get_commit_range call through owned return; excludes result validation, destruction and final IPC encoding",
        limitations: "synthetic ordinary profile; quiet benchmark has no writer; shared host contention is uncontrolled; not native IPC, paint, cold-storage or zero-copy evidence",
        cases,
    };
    drop(db);
    directory.close().map_err(failure)?;
    let mut output = std::io::stdout().lock();
    serde_json::to_writer(&mut output, &report).map_err(failure)?;
    writeln!(output).map_err(failure)?;
    Ok(())
}
