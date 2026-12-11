use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

use git2::{ObjectType, Oid};
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};

use crate::structural_match::{StructuralMatchOutcome, match_structural_triplet};
use crate::structural_merge::{StructuralMergeOutcome, merge_structural_triplet};
use crate::structural_parse::{
    MAX_STRUCTURAL_BLOB_BYTES, MAX_STRUCTURAL_NODES, StructuralDeclineReason,
    StructuralParseOutcome, language_for_path, parse_structural_triplet,
};
use crate::structural_print::{PrintOutcome, print_merge_plan};

const REQUEST_MAGIC: &[u8; 4] = b"GVSR";
const RESPONSE_MAGIC: &[u8; 4] = b"GVSP";
const PROTOCOL_VERSION: u8 = 1;
const STATUS_RESOLVED: u8 = 0;
const STATUS_DECLINED: u8 = 1;
const NO_DECLINE_CODE: u8 = 0;
const OID_BYTES: usize = 20;
const HASH_BYTES: usize = 32;
const FRAME_BYTES: usize = 4;
const MAX_PATH_BYTES: usize = 4096;
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const RESPONSE_OVERHEAD_BYTES: usize =
    RESPONSE_MAGIC.len() + 3 + 3 * OID_BYTES + FRAME_BYTES + HASH_BYTES;
const REQUEST_OVERHEAD_BYTES: usize = REQUEST_MAGIC.len() + 1 + 4 * FRAME_BYTES + 3 * OID_BYTES;
const MAX_REQUEST_BYTES: usize =
    3 * MAX_STRUCTURAL_BLOB_BYTES + MAX_PATH_BYTES + REQUEST_OVERHEAD_BYTES;
const HELPER_TIMEOUT: Duration = Duration::from_secs(8);
const POLL_INTERVAL: Duration = Duration::from_millis(5);
const HELPER_NAME: &str = "gitvane-structural-helper";
const HELPER_CURRENT_DIRECTORY: &str = "/";
const DEPENDENCY_DIRECTORY: &str = "deps";
const HELPER_MISSING: &str = "missing";
const HELPER_NOT_EXECUTABLE: &str = "not executable";
const HELPER_EXECUTABLE_UNKNOWN: &str = "running executable is unavailable";
const HELPER_ALREADY_CONFIGURED: &str = "running executable was already configured";
const CLEANUP_KILL: &str = "kill";
const CLEANUP_WAIT: &str = "wait";
const CLEANUP_WRITER: &str = "join writer";
const CLEANUP_READER: &str = "join reader";
const CLEANUP_WORKERS: &str = "join workers";
const HELPER_POLL: &str = "poll structural helper";
const WORKER_PANICKED: &str = "worker thread panicked";
const BOTH_WORKERS_PANICKED: &str = "writer and reader threads panicked";
#[cfg(unix)]
const EXECUTABLE_PERMISSION_MASK: u32 = 0o111;
static HELPER_EXECUTABLE: OnceLock<PathBuf> = OnceLock::new();
pub const HELPER_ARGUMENT: &str = "--gitvane-structural-helper";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StructuralResolution {
    Resolved(Vec<u8>),
    Declined(StructuralAttemptDecline),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructuralAttemptDecline {
    Unsupported,
    Parse,
    Match,
    Merge,
    Print,
    Budget,
    Timeout,
    HelperFailed,
    Stale,
}

pub struct StructuralBlobs<'a> {
    pub path: &'a str,
    pub base: &'a [u8],
    pub ours: &'a [u8],
    pub theirs: &'a [u8],
}

struct Request {
    path: String,
    base: Vec<u8>,
    ours: Vec<u8>,
    theirs: Vec<u8>,
    oids: [[u8; OID_BYTES]; 3],
}

pub fn resolve_structurally(blobs: &StructuralBlobs<'_>) -> Result<StructuralResolution> {
    if language_for_path(blobs.path).is_none() {
        return Ok(declined(StructuralAttemptDecline::Unsupported));
    }
    let program = helper_path()?;
    resolve_with_program(blobs, &program, HELPER_TIMEOUT)
}

#[doc(hidden)]
pub fn resolve_structurally_with_program_for_tests(
    blobs: &StructuralBlobs<'_>,
    program: &Path,
    timeout: Duration,
) -> Result<StructuralResolution> {
    resolve_with_program(blobs, program, timeout)
}

fn resolve_with_program(
    blobs: &StructuralBlobs<'_>,
    program: &Path,
    timeout: Duration,
) -> Result<StructuralResolution> {
    if !valid_path(blobs.path) {
        return Ok(declined(StructuralAttemptDecline::Unsupported));
    }
    if [blobs.base, blobs.ours, blobs.theirs]
        .iter()
        .any(|blob| blob.len() > MAX_STRUCTURAL_BLOB_BYTES)
    {
        return Ok(declined(StructuralAttemptDecline::Budget));
    }
    let request = match encode_request(blobs) {
        Some(request) => request,
        None => return Ok(declined(StructuralAttemptDecline::HelperFailed)),
    };
    let mut command = Command::new(program);
    let mut child = match command
        .env_clear()
        .current_dir(Path::new(HELPER_CURRENT_DIRECTORY))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return Ok(declined(StructuralAttemptDecline::HelperFailed)),
    };
    let Some(mut stdin) = child.stdin.take() else {
        stop_helper(&mut child)?;
        return Ok(declined(StructuralAttemptDecline::HelperFailed));
    };
    let Some(mut stdout) = child.stdout.take() else {
        stop_helper(&mut child)?;
        return Ok(declined(StructuralAttemptDecline::HelperFailed));
    };
    let (write_tx, write_rx) = mpsc::sync_channel(1);
    let writer = std::thread::spawn(move || {
        let result = stdin.write_all(&request).is_ok();
        drop(stdin);
        let _ = write_tx.send(result);
    });
    let (read_tx, read_rx) = mpsc::sync_channel(1);
    let reader = std::thread::spawn(move || {
        let mut response = Vec::new();
        let result = stdout
            .by_ref()
            .take((MAX_RESPONSE_BYTES + FRAME_BYTES + 1) as u64)
            .read_to_end(&mut response);
        let _ = read_tx.send(result.map(|_| response));
    });
    let started = Instant::now();
    let mut read_result = None;
    let status = loop {
        if read_result.is_none() {
            match read_rx.try_recv() {
                Ok(Ok(response)) if response.len() > MAX_RESPONSE_BYTES + FRAME_BYTES => {
                    cleanup_helper(&mut child, writer, reader)?;
                    return Ok(declined(StructuralAttemptDecline::Budget));
                }
                Ok(result) => read_result = Some(result),
                Err(mpsc::TryRecvError::Disconnected) => {
                    cleanup_helper(&mut child, writer, reader)?;
                    return Ok(declined(StructuralAttemptDecline::HelperFailed));
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Err(error) => {
                cleanup_helper(&mut child, writer, reader)?;
                return Err(Error::Git { operation: HELPER_POLL, detail: error.to_string() });
            }
            Ok(None) if started.elapsed() >= timeout => {
                cleanup_helper(&mut child, writer, reader)?;
                return Ok(declined(StructuralAttemptDecline::Timeout));
            }
            Ok(None) => std::thread::sleep(POLL_INTERVAL),
        }
    };
    join_helper_threads(writer, reader)?;
    if !status.success() || !matches!(write_rx.try_recv(), Ok(true)) {
        return Ok(declined(StructuralAttemptDecline::HelperFailed));
    }
    let response = match read_result {
        Some(Ok(response)) => response,
        Some(Err(_)) => return Ok(declined(StructuralAttemptDecline::HelperFailed)),
        None => match read_rx.try_recv() {
            Ok(Ok(response)) => response,
            _ => return Ok(declined(StructuralAttemptDecline::HelperFailed)),
        },
    };
    if response.len() > MAX_RESPONSE_BYTES + FRAME_BYTES {
        return Ok(declined(StructuralAttemptDecline::Budget));
    }
    Ok(decode_response(&response, blobs))
}

fn cleanup_error(operation: &'static str, detail: String) -> Error {
    Error::StructuralHelperCleanup { operation, detail }
}

fn stop_helper(child: &mut Child) -> Result<()> {
    if let Err(error) = child.kill() {
        match child.try_wait() {
            Ok(Some(_)) => return Ok(()),
            Ok(None) => return Err(cleanup_error(CLEANUP_KILL, error.to_string())),
            Err(status_error) => {
                return Err(cleanup_error(
                    CLEANUP_KILL,
                    format!("{error}; status check failed: {status_error}"),
                ));
            }
        }
    }
    child.wait().map_err(|error| cleanup_error(CLEANUP_WAIT, error.to_string()))?;
    Ok(())
}

fn join_helper_threads(writer: JoinHandle<()>, reader: JoinHandle<()>) -> Result<()> {
    let writer_result = writer.join();
    let reader_result = reader.join();
    match (writer_result, reader_result) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(_), Ok(())) => Err(cleanup_error(CLEANUP_WRITER, WORKER_PANICKED.to_string())),
        (Ok(()), Err(_)) => Err(cleanup_error(CLEANUP_READER, WORKER_PANICKED.to_string())),
        (Err(_), Err(_)) => Err(cleanup_error(CLEANUP_WORKERS, BOTH_WORKERS_PANICKED.to_string())),
    }
}

#[doc(hidden)]
pub fn cleanup_helper(
    child: &mut Child,
    writer: JoinHandle<()>,
    reader: JoinHandle<()>,
) -> Result<()> {
    stop_helper(child)?;
    join_helper_threads(writer, reader)
}

pub fn configure_helper_executable(executable: PathBuf) -> Result<()> {
    let resolved = std::fs::canonicalize(&executable).map_err(|_| {
        Error::StructuralHelperUnavailable { path: executable, reason: HELPER_EXECUTABLE_UNKNOWN }
    })?;
    HELPER_EXECUTABLE.set(resolved).map_err(|path| Error::StructuralHelperUnavailable {
        path,
        reason: HELPER_ALREADY_CONFIGURED,
    })
}

fn helper_path() -> Result<PathBuf> {
    let executable = match HELPER_EXECUTABLE.get() {
        Some(path) => path.clone(),
        None => std::env::current_exe().map_err(|_| Error::StructuralHelperUnavailable {
            path: PathBuf::from(HELPER_NAME),
            reason: HELPER_EXECUTABLE_UNKNOWN,
        })?,
    };
    resolve_helper_path_for_executable(&executable)
}

pub fn resolve_helper_path_for_executable(executable: &Path) -> Result<PathBuf> {
    if !executable.is_absolute() {
        return Err(Error::StructuralHelperUnavailable {
            path: executable.to_path_buf(),
            reason: HELPER_EXECUTABLE_UNKNOWN,
        });
    }
    let executable =
        std::fs::canonicalize(executable).map_err(|_| Error::StructuralHelperUnavailable {
            path: executable.to_path_buf(),
            reason: HELPER_EXECUTABLE_UNKNOWN,
        })?;
    let parent = executable.parent().ok_or_else(|| Error::StructuralHelperUnavailable {
        path: executable.to_path_buf(),
        reason: HELPER_EXECUTABLE_UNKNOWN,
    })?;
    let directory = if cfg!(debug_assertions)
        && parent.file_name().is_some_and(|name| name == DEPENDENCY_DIRECTORY)
    {
        parent.parent().ok_or_else(|| Error::StructuralHelperUnavailable {
            path: executable.to_path_buf(),
            reason: HELPER_EXECUTABLE_UNKNOWN,
        })?
    } else {
        parent
    };
    let path = directory.join(format!("{HELPER_NAME}{}", std::env::consts::EXE_SUFFIX));
    let metadata = std::fs::symlink_metadata(&path).map_err(|_| {
        Error::StructuralHelperUnavailable { path: path.clone(), reason: HELPER_MISSING }
    })?;
    if !metadata.is_file() {
        return Err(Error::StructuralHelperUnavailable { path, reason: HELPER_MISSING });
    }
    #[cfg(unix)]
    if metadata.permissions().mode() & EXECUTABLE_PERMISSION_MASK == 0 {
        return Err(Error::StructuralHelperUnavailable { path, reason: HELPER_NOT_EXECUTABLE });
    }
    Ok(path)
}

fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PATH_BYTES
        && !path.as_bytes().contains(&0)
        && Path::new(path).components().all(|part| matches!(part, Component::Normal(_)))
}

fn blob_oid(bytes: &[u8]) -> Option<[u8; OID_BYTES]> {
    let oid = Oid::hash_object(ObjectType::Blob, bytes).ok()?;
    let mut result = [0; OID_BYTES];
    result.copy_from_slice(oid.as_bytes());
    Some(result)
}

fn encode_request(blobs: &StructuralBlobs<'_>) -> Option<Vec<u8>> {
    let oids = [blob_oid(blobs.base)?, blob_oid(blobs.ours)?, blob_oid(blobs.theirs)?];
    let mut body = Vec::new();
    body.extend_from_slice(REQUEST_MAGIC);
    body.push(PROTOCOL_VERSION);
    for length in [blobs.path.len(), blobs.base.len(), blobs.ours.len(), blobs.theirs.len()] {
        body.extend_from_slice(&u32::try_from(length).ok()?.to_be_bytes());
    }
    for oid in oids {
        body.extend_from_slice(&oid);
    }
    body.extend_from_slice(blobs.path.as_bytes());
    body.extend_from_slice(blobs.base);
    body.extend_from_slice(blobs.ours);
    body.extend_from_slice(blobs.theirs);
    frame(&body)
}

fn frame(body: &[u8]) -> Option<Vec<u8>> {
    let length = u32::try_from(body.len()).ok()?;
    let mut bytes = Vec::with_capacity(FRAME_BYTES + body.len());
    bytes.extend_from_slice(&length.to_be_bytes());
    bytes.extend_from_slice(body);
    Some(bytes)
}

fn take<'a>(input: &mut &'a [u8], count: usize) -> Option<&'a [u8]> {
    if input.len() < count {
        return None;
    }
    let (value, remaining) = input.split_at(count);
    *input = remaining;
    Some(value)
}

fn read_length(input: &mut &[u8]) -> Option<usize> {
    let bytes: [u8; FRAME_BYTES] = take(input, FRAME_BYTES)?.try_into().ok()?;
    usize::try_from(u32::from_be_bytes(bytes)).ok()
}

fn decode_request(bytes: &[u8]) -> Option<(Request, bool)> {
    let mut input = bytes;
    if take(&mut input, REQUEST_MAGIC.len())? != REQUEST_MAGIC
        || take(&mut input, 1)? != [PROTOCOL_VERSION]
    {
        return None;
    }
    let lengths = [
        read_length(&mut input)?,
        read_length(&mut input)?,
        read_length(&mut input)?,
        read_length(&mut input)?,
    ];
    if lengths[0] > MAX_PATH_BYTES
        || lengths[1..].iter().any(|size| *size > MAX_STRUCTURAL_BLOB_BYTES)
    {
        return None;
    }
    let mut oids = [[0; OID_BYTES]; 3];
    for oid in &mut oids {
        oid.copy_from_slice(take(&mut input, OID_BYTES)?);
    }
    let path = std::str::from_utf8(take(&mut input, lengths[0])?).ok()?.to_owned();
    if !valid_path(&path) {
        return None;
    }
    let base = take(&mut input, lengths[1])?.to_vec();
    let ours = take(&mut input, lengths[2])?.to_vec();
    let theirs = take(&mut input, lengths[3])?.to_vec();
    if !input.is_empty() {
        return None;
    }
    let mut stale = false;
    for (actual, stated) in [&base, &ours, &theirs].into_iter().zip(oids) {
        stale |= blob_oid(actual)? != stated;
    }
    Some((Request { path, base, ours, theirs, oids }, stale))
}

fn decline_code(reason: StructuralAttemptDecline) -> u8 {
    match reason {
        StructuralAttemptDecline::Unsupported => 1,
        StructuralAttemptDecline::Parse => 2,
        StructuralAttemptDecline::Match => 3,
        StructuralAttemptDecline::Merge => 4,
        StructuralAttemptDecline::Print => 5,
        StructuralAttemptDecline::Budget => 6,
        StructuralAttemptDecline::Timeout => 7,
        StructuralAttemptDecline::HelperFailed => 8,
        StructuralAttemptDecline::Stale => 9,
    }
}

fn decode_decline(code: u8) -> Option<StructuralAttemptDecline> {
    Some(match code {
        1 => StructuralAttemptDecline::Unsupported,
        2 => StructuralAttemptDecline::Parse,
        3 => StructuralAttemptDecline::Match,
        4 => StructuralAttemptDecline::Merge,
        5 => StructuralAttemptDecline::Print,
        6 => StructuralAttemptDecline::Budget,
        7 => StructuralAttemptDecline::Timeout,
        8 => StructuralAttemptDecline::HelperFailed,
        9 => StructuralAttemptDecline::Stale,
        _ => return None,
    })
}

fn encode_response(result: StructuralResolution, oids: [[u8; OID_BYTES]; 3]) -> Option<Vec<u8>> {
    let (status, reason, output) = match result {
        StructuralResolution::Resolved(bytes) => (STATUS_RESOLVED, NO_DECLINE_CODE, bytes),
        StructuralResolution::Declined(reason) => {
            (STATUS_DECLINED, decline_code(reason), Vec::new())
        }
    };
    if output.len() > MAX_RESPONSE_BYTES - RESPONSE_OVERHEAD_BYTES {
        return encode_response(declined(StructuralAttemptDecline::Budget), oids);
    }
    let mut body = Vec::new();
    body.extend_from_slice(RESPONSE_MAGIC);
    body.extend_from_slice(&[PROTOCOL_VERSION, status, reason]);
    for oid in oids {
        body.extend_from_slice(&oid);
    }
    body.extend_from_slice(&u32::try_from(output.len()).ok()?.to_be_bytes());
    body.extend_from_slice(&Sha256::digest(&output));
    body.extend_from_slice(&output);
    frame(&body)
}

fn decode_response(bytes: &[u8], blobs: &StructuralBlobs<'_>) -> StructuralResolution {
    let mut input = bytes;
    let Some(length) = read_length(&mut input) else {
        return declined(StructuralAttemptDecline::HelperFailed);
    };
    if length != input.len() || length > MAX_RESPONSE_BYTES {
        return declined(StructuralAttemptDecline::HelperFailed);
    }
    if take(&mut input, RESPONSE_MAGIC.len()) != Some(RESPONSE_MAGIC.as_slice())
        || take(&mut input, 1) != Some([PROTOCOL_VERSION].as_slice())
    {
        return declined(StructuralAttemptDecline::HelperFailed);
    }
    let Some(status) = take(&mut input, 1).and_then(|bytes| bytes.first()).copied() else {
        return declined(StructuralAttemptDecline::HelperFailed);
    };
    let Some(reason) = take(&mut input, 1).and_then(|bytes| bytes.first()).copied() else {
        return declined(StructuralAttemptDecline::HelperFailed);
    };
    for source in [blobs.base, blobs.ours, blobs.theirs] {
        let Some(echoed) = take(&mut input, OID_BYTES) else {
            return declined(StructuralAttemptDecline::HelperFailed);
        };
        if blob_oid(source).as_ref().map(|oid| oid.as_slice()) != Some(echoed) {
            return declined(StructuralAttemptDecline::Stale);
        }
    }
    let Some(output_length) = read_length(&mut input) else {
        return declined(StructuralAttemptDecline::HelperFailed);
    };
    let Some(hash) = take(&mut input, HASH_BYTES) else {
        return declined(StructuralAttemptDecline::HelperFailed);
    };
    let Some(output) = take(&mut input, output_length) else {
        return declined(StructuralAttemptDecline::HelperFailed);
    };
    if !input.is_empty() || &Sha256::digest(output)[..] != hash {
        return declined(StructuralAttemptDecline::HelperFailed);
    }
    match (status, reason, output.is_empty()) {
        (STATUS_RESOLVED, NO_DECLINE_CODE, _) => StructuralResolution::Resolved(output.to_vec()),
        (STATUS_DECLINED, code, true) => match decode_decline(code) {
            Some(reason) => declined(reason),
            None => declined(StructuralAttemptDecline::HelperFailed),
        },
        _ => declined(StructuralAttemptDecline::HelperFailed),
    }
}

fn declined(reason: StructuralAttemptDecline) -> StructuralResolution {
    StructuralResolution::Declined(reason)
}

fn classify_parse(reason: StructuralDeclineReason) -> StructuralAttemptDecline {
    match reason {
        StructuralDeclineReason::UnsupportedPath => StructuralAttemptDecline::Unsupported,
        StructuralDeclineReason::Oversize
        | StructuralDeclineReason::NodeBudget
        | StructuralDeclineReason::ComparisonBudget => StructuralAttemptDecline::Budget,
        StructuralDeclineReason::ParseTimeout => StructuralAttemptDecline::Timeout,
        _ => StructuralAttemptDecline::Parse,
    }
}

fn compute(request: &Request) -> StructuralResolution {
    let parsed = match parse_structural_triplet(
        &request.path,
        &request.base,
        &request.ours,
        &request.theirs,
    ) {
        Ok(StructuralParseOutcome::Parsed(parsed)) => parsed,
        Ok(StructuralParseOutcome::Declined(reason)) => {
            return declined(classify_parse(reason.reason));
        }
        Err(_) => return declined(StructuralAttemptDecline::HelperFailed),
    };
    if [&parsed.base, &parsed.ours, &parsed.theirs]
        .iter()
        .any(|blob| blob.nodes.len() > MAX_STRUCTURAL_NODES)
    {
        return declined(StructuralAttemptDecline::Budget);
    }
    match match_structural_triplet(&request.path, &parsed) {
        Ok(StructuralMatchOutcome::Matched(_)) => {}
        Ok(StructuralMatchOutcome::Declined(reason)) => {
            return declined(if reason.reason == StructuralDeclineReason::ComparisonBudget {
                StructuralAttemptDecline::Budget
            } else {
                StructuralAttemptDecline::Match
            });
        }
        Err(_) => return declined(StructuralAttemptDecline::HelperFailed),
    }
    let plan = match merge_structural_triplet(&request.path, &parsed) {
        Ok(StructuralMergeOutcome::Merged(plan)) => plan,
        Ok(StructuralMergeOutcome::Conflicted(_)) => {
            return declined(StructuralAttemptDecline::Merge);
        }
        Ok(StructuralMergeOutcome::Declined(reason)) => {
            return declined(if reason.reason == StructuralDeclineReason::ComparisonBudget {
                StructuralAttemptDecline::Budget
            } else {
                StructuralAttemptDecline::Merge
            });
        }
        Err(_) => return declined(StructuralAttemptDecline::HelperFailed),
    };
    match print_merge_plan(&parsed, &plan) {
        Ok(PrintOutcome::Printed(bytes)) if bytes.len() <= MAX_RESPONSE_BYTES => {
            StructuralResolution::Resolved(bytes)
        }
        Ok(PrintOutcome::Printed(_)) => declined(StructuralAttemptDecline::Budget),
        Ok(PrintOutcome::Declined(_)) => declined(StructuralAttemptDecline::Print),
        Err(_) => declined(StructuralAttemptDecline::HelperFailed),
    }
}

#[doc(hidden)]
pub fn run_helper_stdio() -> i32 {
    if !close_inherited_fds() {
        return 1;
    }
    let mut input = std::io::stdin().lock();
    let Some(length) = read_frame_length(&mut input) else {
        return 1;
    };
    if length > MAX_REQUEST_BYTES {
        return 1;
    }
    let mut body = vec![0; length];
    if input.read_exact(&mut body).is_err() {
        return 1;
    }
    let mut trailing = [0];
    if !matches!(input.read(&mut trailing), Ok(0)) {
        return 1;
    }
    let Some((request, stale)) = decode_request(&body) else {
        return 1;
    };
    if !restrict_helper() {
        return 1;
    }
    let result = if stale { declined(StructuralAttemptDecline::Stale) } else { compute(&request) };
    let Some(response) = encode_response(result, request.oids) else {
        return 1;
    };
    if std::io::stdout().lock().write_all(&response).is_err() {
        return 1;
    }
    0
}

fn read_frame_length(reader: &mut impl Read) -> Option<usize> {
    let mut bytes = [0; FRAME_BYTES];
    reader.read_exact(&mut bytes).ok()?;
    usize::try_from(u32::from_be_bytes(bytes)).ok()
}

#[cfg(target_os = "linux")]
fn close_inherited_fds() -> bool {
    if unsafe { libc::syscall(libc::SYS_close_range, 3_u32, u32::MAX, 0_u32) } == 0 {
        return true;
    }
    close_fds_by_limit()
}

#[cfg(target_os = "macos")]
fn close_inherited_fds() -> bool {
    close_fds_by_limit()
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn close_fds_by_limit() -> bool {
    let mut limits = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limits) } != 0 {
        return false;
    }
    let Ok(limit) = i32::try_from(limits.rlim_cur) else {
        return false;
    };
    for descriptor in 3..limit {
        if unsafe { libc::close(descriptor) } != 0
            && std::io::Error::last_os_error().raw_os_error() != Some(libc::EBADF)
        {
            return false;
        }
    }
    true
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn close_inherited_fds() -> bool {
    false
}

#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
fn restrict_helper() -> bool {
    linux_sandbox::restrict()
}

#[cfg(target_os = "macos")]
fn restrict_helper() -> bool {
    macos_sandbox::restrict()
}

#[cfg(not(any(
    target_os = "macos",
    all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64"))
)))]
fn restrict_helper() -> bool {
    false
}

#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
mod linux_sandbox {
    use libc::{sock_filter, sock_fprog};

    const BPF_LOAD_SYSCALL: u16 = 0x20;
    const BPF_LOAD_ARCH: u16 = 0x20;
    const BPF_JUMP_EQUAL: u16 = 0x15;
    const BPF_JUMP_SET: u16 = 0x45;
    const BPF_RETURN: u16 = 0x06;
    const SECCOMP_ARCH_OFFSET: u32 = 4;
    const X32_SYSCALL_BIT: u32 = 0x4000_0000;
    #[cfg(target_arch = "x86_64")]
    const EXPECTED_ARCH: u32 = 0xc000_003e;
    #[cfg(target_arch = "aarch64")]
    const EXPECTED_ARCH: u32 = 0xc000_00b7;

    const COMMON_BLOCKED: &[libc::c_long] = &[
        libc::SYS_socket,
        libc::SYS_socketpair,
        libc::SYS_connect,
        libc::SYS_bind,
        libc::SYS_listen,
        libc::SYS_accept,
        libc::SYS_accept4,
        libc::SYS_openat,
        libc::SYS_openat2,
        libc::SYS_unlinkat,
        libc::SYS_renameat,
        libc::SYS_renameat2,
        libc::SYS_mkdirat,
        libc::SYS_ftruncate,
        libc::SYS_linkat,
        libc::SYS_symlinkat,
        libc::SYS_fchmodat,
        libc::SYS_clone,
        libc::SYS_clone3,
        libc::SYS_execve,
        libc::SYS_execveat,
        libc::SYS_io_uring_setup,
        libc::SYS_ptrace,
        libc::SYS_process_vm_writev,
    ];
    #[cfg(target_arch = "x86_64")]
    const ARCH_BLOCKED: &[libc::c_long] = &[
        libc::SYS_open,
        libc::SYS_creat,
        libc::SYS_unlink,
        libc::SYS_rename,
        libc::SYS_mkdir,
        libc::SYS_rmdir,
        libc::SYS_truncate,
        libc::SYS_link,
        libc::SYS_symlink,
        libc::SYS_chmod,
        libc::SYS_fchmod,
        libc::SYS_fork,
        libc::SYS_vfork,
    ];
    #[cfg(target_arch = "aarch64")]
    const ARCH_BLOCKED: &[libc::c_long] = &[];

    pub(super) fn restrict() -> bool {
        let blocked = [COMMON_BLOCKED, ARCH_BLOCKED].concat();
        let mut filters = Vec::with_capacity(2 * blocked.len() + 7);
        filters.push(sock_filter { code: BPF_LOAD_ARCH, jt: 0, jf: 0, k: SECCOMP_ARCH_OFFSET });
        filters.push(sock_filter { code: BPF_JUMP_EQUAL, jt: 1, jf: 0, k: EXPECTED_ARCH });
        filters.push(sock_filter {
            code: BPF_RETURN,
            jt: 0,
            jf: 0,
            k: libc::SECCOMP_RET_KILL_PROCESS,
        });
        filters.push(sock_filter { code: BPF_LOAD_SYSCALL, jt: 0, jf: 0, k: 0 });
        filters.push(sock_filter { code: BPF_JUMP_SET, jt: 0, jf: 1, k: X32_SYSCALL_BIT });
        filters.push(sock_filter {
            code: BPF_RETURN,
            jt: 0,
            jf: 0,
            k: libc::SECCOMP_RET_KILL_PROCESS,
        });
        for syscall in blocked {
            filters.push(sock_filter { code: BPF_JUMP_EQUAL, jt: 0, jf: 1, k: syscall as u32 });
            filters.push(sock_filter {
                code: BPF_RETURN,
                jt: 0,
                jf: 0,
                k: libc::SECCOMP_RET_ERRNO | libc::EPERM as u32,
            });
        }
        filters.push(sock_filter { code: BPF_RETURN, jt: 0, jf: 0, k: libc::SECCOMP_RET_ALLOW });
        let program = sock_fprog { len: filters.len() as u16, filter: filters.as_mut_ptr() };
        unsafe {
            libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0
                && libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &program) == 0
        }
    }
}

#[cfg(target_os = "macos")]
mod macos_sandbox {
    use std::ffi::{CString, c_char, c_int};

    #[link(name = "sandbox")]
    unsafe extern "C" {
        fn sandbox_init(profile: *const c_char, flags: u64, error: *mut *mut c_char) -> c_int;
        fn sandbox_free_error(error: *mut c_char);
    }

    const POLICY: &str = "(version 1)(allow default)(deny network*)(deny file-write*)(deny process-fork)(deny process-exec)";

    pub(super) fn restrict() -> bool {
        let Ok(profile) = CString::new(POLICY) else {
            return false;
        };
        let mut error = std::ptr::null_mut();
        let result = unsafe { sandbox_init(profile.as_ptr(), 0, &mut error) };
        if !error.is_null() {
            unsafe { sandbox_free_error(error) };
        }
        result == 0
    }
}
