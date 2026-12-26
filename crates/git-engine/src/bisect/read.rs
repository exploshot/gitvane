use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::{Read as _, Write as _};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use git2::{Oid, Repository};
use shared_errors::{BisectRejection, Error};
use shared_types::bisect::{
    BisectMark, BisectOrigin, BisectPhase, BisectState, BisectTerms, BisectVerdict,
    MAX_BISECT_CANDIDATES,
};

use crate::GitEnvironmentPolicy;
use crate::git_environment::{capture_capped_output_cancellable, git_command};
use crate::validation::{canonical_oid, is_canonical_oid};

pub(super) const READ_OPERATION: &str = "read_bisect_state";
pub(super) const BISECT_ADMIN_PREFIX: &str = "gitvane-bisect-";
const BISECT_MARKER_FILE: &str = "gitvane-bisect";
const BISECT_MARKER_CONTENT: &str = "gitvane-bisect-worktree\nformat: 1\n";

const BISECT_START_FILE: &str = "BISECT_START";
const BISECT_LOG_FILE: &str = "BISECT_LOG";
const BISECT_REPLAY_FILE: &str = "GITVANE_BISECT_REPLAY";
const LOG_COMMAND_PREFIX: &[u8] = b"git bisect ";
const LOG_START_PREFIX: &[u8] = b"git bisect start";
const BISECT_TERMS_FILE: &str = "BISECT_TERMS";
const BISECT_NAMES_FILE: &str = "BISECT_NAMES";
const BISECT_HEAD_FILE: &str = "BISECT_HEAD";
const BISECT_FIRST_PARENT_FILE: &str = "BISECT_FIRST_PARENT";
const BISECT_EXPECTED_REV_FILE: &str = "BISECT_EXPECTED_REV";

const BISECT_SMALL_FILE_MAX_BYTES: u64 = 4096;
const BISECT_LOG_MAX_BYTES: u64 = 1024 * 1024;
const MAX_REV_LIST_OUTPUT_BYTES: usize = 2 * 1024 * 1024;
const BISECT_OID_LINE_BYTES: usize = 65;
const MAX_BISECT_STDERR_BYTES: usize = 64 * 1024;
const MAX_ERROR_CHARS: usize = 4096;
const SKIP_TERM: &str = "skip";
const POSSIBLE_COMMIT_INVALID: &str = "a bisect range takes full commit ids only";
const PATH_SEPARATOR_TOKEN: &str = "--";
const SKIPPED_WALL_LINE: &str = "# only skipped commits left to test";

pub struct BisectRangeQuery<'a> {
    pub bad: &'a str,
    pub good: &'a [String],
    pub first_parent: bool,
    pub paths: &'a [String],
}

impl BisectRangeQuery<'_> {
    fn apply(&self, command: &mut std::process::Command) {
        if self.first_parent {
            command.arg("--first-parent");
        }
        command.arg(self.bad);
        if !self.good.is_empty() {
            command.arg("--not").args(self.good);
        }
        if !self.paths.is_empty() {
            command.arg(PATH_SEPARATOR_TOKEN).args(self.paths);
        }
    }
}

pub(super) struct BisectVars {
    pub(super) next_commit: Option<String>,
    pub(super) remaining: Option<u32>,
    pub(super) steps: Option<u32>,
}

fn open_bisect_file(repo: &Repository, name: &str) -> Result<Option<std::fs::File>, Error> {
    let path = repo.path().join(name);
    match OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&path) {
        Ok(file) => Ok(Some(file)),
        Err(error) if is_missing_or_symlink(&error) => Ok(None),
        Err(error) => Err(Error::Git { operation: READ_OPERATION, detail: error.to_string() }),
    }
}

fn is_missing_or_symlink(error: &std::io::Error) -> bool {
    matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory)
        || error.raw_os_error() == Some(libc::ELOOP)
}

pub(super) fn bisect_file_present(repo: &Repository, name: &str) -> Result<bool, Error> {
    Ok(open_bisect_file(repo, name)?.is_some())
}

pub(super) fn write_bisect_marker(repo: &Repository, operation: &'static str) -> Result<(), Error> {
    let path = repo.path().join(BISECT_MARKER_FILE);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .map_err(|error| Error::Git { operation, detail: error.to_string() })?;
    file.write_all(BISECT_MARKER_CONTENT.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|error| Error::Git { operation, detail: error.to_string() })
}

pub(super) fn bisect_marker_present(
    repo: &Repository,
    operation: &'static str,
) -> Result<bool, Error> {
    let path = repo.path().join(BISECT_MARKER_FILE);
    let mut file = match OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&path) {
        Ok(file) => file,
        Err(error) if is_missing_or_symlink(&error) => return Ok(false),
        Err(error) => return Err(Error::Git { operation, detail: error.to_string() }),
    };
    let mut content = String::new();
    file.read_to_string(&mut content)
        .map_err(|error| Error::Git { operation, detail: error.to_string() })?;
    Ok(content == BISECT_MARKER_CONTENT)
}

fn resolve_admin_directory(
    checkout: &Path,
    operation: &'static str,
) -> Result<Option<std::path::PathBuf>, Error> {
    let dotgit = checkout.join(".git");
    let metadata = match std::fs::symlink_metadata(&dotgit) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Error::Git { operation, detail: error.to_string() }),
    };
    if metadata.is_dir() {
        return Ok(Some(dotgit));
    }
    if !metadata.is_file() {
        return Ok(None);
    }
    let contents = std::fs::read_to_string(&dotgit)
        .map_err(|error| Error::Git { operation, detail: error.to_string() })?;
    let Some(gitdir) = contents.trim_end().strip_prefix("gitdir:") else {
        return Ok(None);
    };
    let gitdir = Path::new(gitdir.trim());
    Ok(Some(if gitdir.is_absolute() { gitdir.to_path_buf() } else { checkout.join(gitdir) }))
}

pub(super) fn worktree_bisect_interesting(
    checkout: &Path,
    operation: &'static str,
) -> Result<bool, Error> {
    let Some(admin) = resolve_admin_directory(checkout, operation)? else { return Ok(false) };
    let exists = |name: &str| -> Result<bool, Error> {
        admin
            .join(name)
            .try_exists()
            .map_err(|error| Error::Git { operation, detail: error.to_string() })
    };
    Ok(exists(BISECT_START_FILE)? || exists(BISECT_MARKER_FILE)?)
}

fn read_bounded_bisect_file(
    repo: &Repository,
    name: &str,
    max_bytes: u64,
) -> Result<Option<Vec<u8>>, Error> {
    let Some(file) = open_bisect_file(repo, name)? else {
        return Ok(None);
    };
    let mut buffer = Vec::new();
    let read = file
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut buffer)
        .map_err(|error| Error::Git { operation: READ_OPERATION, detail: error.to_string() })?;
    if u64::try_from(read).is_ok_and(|read| read > max_bytes) {
        return Err(Error::Bisect {
            reason: BisectRejection::Git {
                detail: format!("{name} exceeds the bounded read limit"),
            },
        });
    }
    Ok(Some(buffer))
}

pub(super) fn write_replay_without_last_answer(repo: &Repository) -> Result<PathBuf, Error> {
    let log = read_bounded_bisect_file(repo, BISECT_LOG_FILE, BISECT_LOG_MAX_BYTES)?
        .ok_or(Error::Bisect { reason: BisectRejection::NotRunning })?;
    let lines: Vec<&[u8]> = log.split_inclusive(|&byte| byte == b'\n').collect();
    let last = lines
        .iter()
        .rposition(|line| {
            line.starts_with(LOG_COMMAND_PREFIX) && !line.starts_with(LOG_START_PREFIX)
        })
        .ok_or(Error::Bisect { reason: BisectRejection::NothingToTakeBack })?;
    let path = repo.path().join(BISECT_REPLAY_FILE);
    std::fs::write(&path, lines[..last].concat())
        .map_err(|error| Error::Git { operation: READ_OPERATION, detail: error.to_string() })?;
    Ok(path)
}

pub(super) fn read_bisect_terms(repo: &Repository) -> Result<BisectTerms, Error> {
    let Some(raw) = read_bounded_bisect_file(repo, BISECT_TERMS_FILE, BISECT_SMALL_FILE_MAX_BYTES)?
    else {
        return Ok(BisectTerms::default());
    };
    let invalid = || Error::Bisect { reason: BisectRejection::InvalidTerms };
    let text = std::str::from_utf8(&raw).map_err(|_| invalid())?;
    let mut lines = text.lines();
    let bad = lines.next().map(str::trim).filter(|line| !line.is_empty()).ok_or_else(invalid)?;
    let good = lines.next().map(str::trim).filter(|line| !line.is_empty()).ok_or_else(invalid)?;
    if !is_valid_term(bad) || !is_valid_term(good) {
        return Err(invalid());
    }
    Ok(BisectTerms { bad: bad.to_owned(), good: good.to_owned() })
}

fn is_valid_ref_component(component: &str) -> bool {
    !component.is_empty()
        && !component.starts_with('.')
        && component != "@"
        && !component.ends_with(".lock")
}

fn is_valid_term(term: &str) -> bool {
    const RESERVED: [&str; 11] = [
        "help",
        "start",
        "skip",
        "next",
        "reset",
        "visualize",
        "view",
        "replay",
        "log",
        "run",
        "terms",
    ];
    const MAX_TERM_LEN: usize = 256;
    if term.is_empty()
        || term.len() > MAX_TERM_LEN
        || term.starts_with('-')
        || term.starts_with('/')
        || term.ends_with('/')
        || term.ends_with('.')
        || term.contains("..")
        || term.contains("@{")
        || RESERVED.contains(&term)
    {
        return false;
    }
    if !term.split('/').all(is_valid_ref_component) {
        return false;
    }
    term.chars().all(|c| !c.is_control() && !matches!(c, ' ' | '~' | '^' | ':' | '?' | '*' | '['))
}

pub(super) fn bisect_first_parent(repo: &Repository) -> Result<bool, Error> {
    bisect_file_present(repo, BISECT_FIRST_PARENT_FILE)
}

pub(super) fn bisect_without_checkout(repo: &Repository) -> Result<bool, Error> {
    bisect_file_present(repo, BISECT_HEAD_FILE)
}

pub(super) fn bisect_is_running(repo: &Repository) -> Result<bool, Error> {
    bisect_file_present(repo, BISECT_START_FILE)
}

pub(super) fn read_bisect_paths(repo: &Repository) -> Result<Option<Vec<String>>, Error> {
    let Some(raw) = read_bounded_bisect_file(repo, BISECT_NAMES_FILE, BISECT_SMALL_FILE_MAX_BYTES)?
    else {
        return Ok(Some(Vec::new()));
    };
    let text = std::str::from_utf8(&raw).map_err(|_| malformed_bisect_data(BISECT_NAMES_FILE))?;
    let tokens =
        tokenize_sq_quoted(text).ok_or_else(|| malformed_bisect_data(BISECT_NAMES_FILE))?;
    if tokens.is_empty() {
        return Ok(Some(Vec::new()));
    }
    match tokens.iter().position(|token| token == PATH_SEPARATOR_TOKEN) {
        Some(index) => Ok(Some(tokens[index + 1..].to_vec())),
        None => Ok(None),
    }
}

pub(super) fn tokenize_sq_quoted(text: &str) -> Option<Vec<String>> {
    let mut chars = text.chars().peekable();
    let mut tokens = Vec::new();
    loop {
        while matches!(chars.peek(), Some(next) if next.is_whitespace()) {
            chars.next();
        }
        if chars.peek().is_none() {
            break;
        }
        if chars.next() != Some('\'') {
            return None;
        }
        let mut token = String::new();
        loop {
            match chars.next() {
                None => return None,
                Some('\'') => {
                    let mut lookahead = chars.clone();
                    let escaped = match (lookahead.next(), lookahead.next(), lookahead.next()) {
                        (Some('\\'), Some(escaped @ ('\'' | '!')), Some('\'')) => Some(escaped),
                        _ => None,
                    };
                    let Some(escaped) = escaped else { break };
                    chars.next();
                    chars.next();
                    chars.next();
                    token.push(escaped);
                }
                Some(other) => token.push(other),
            }
        }
        tokens.push(token);
    }
    Some(tokens)
}

#[derive(Default)]
struct ParsedLog {
    marks: Vec<BisectMark>,
    found: Option<String>,
    candidates: Vec<String>,
    more_candidates: bool,
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

fn extract_bracketed_oid_bytes(rest: &[u8]) -> Option<String> {
    let bracket = rest.iter().position(|&byte| byte == b']')?;
    let oid = std::str::from_utf8(&rest[..bracket]).ok()?;
    is_canonical_oid(oid).then(|| oid.to_owned())
}

fn parse_mark_comment_bytes(line: &[u8], terms: &BisectTerms) -> Option<BisectMark> {
    let rest = line.strip_prefix(b"# ")?;
    let separator = b": [";
    let position = find_subslice(rest, separator)?;
    let word = std::str::from_utf8(&rest[..position]).ok()?;
    let oid = extract_bracketed_oid_bytes(&rest[position + separator.len()..])?;
    let verdict = if word == terms.bad {
        BisectVerdict::Bad
    } else if word == terms.good {
        BisectVerdict::Good
    } else if word == SKIP_TERM {
        BisectVerdict::Skip
    } else {
        return None;
    };
    Some(BisectMark { commit_oid: oid, verdict })
}

fn parse_bisect_log(raw: &[u8], terms: &BisectTerms) -> ParsedLog {
    let mut parsed = ParsedLog::default();
    let first_marker = format!("# first {} commit: [", terms.bad);
    let possible_marker = format!("# possible first {} commit: [", terms.bad);
    for line in raw.split(|&byte| byte == b'\n') {
        if line == SKIPPED_WALL_LINE.as_bytes() {
            parsed.candidates.clear();
            parsed.more_candidates = false;
            continue;
        }
        if let Some(rest) = line.strip_prefix(possible_marker.as_bytes()) {
            if let Some(oid) = extract_bracketed_oid_bytes(rest) {
                if parsed.candidates.len() >= MAX_BISECT_CANDIDATES {
                    parsed.more_candidates = true;
                } else {
                    parsed.candidates.push(oid);
                }
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix(first_marker.as_bytes()) {
            if let Some(oid) = extract_bracketed_oid_bytes(rest) {
                parsed.found = Some(oid);
            }
            continue;
        }
        if let Some(mark) = parse_mark_comment_bytes(line, terms) {
            parsed.marks.push(mark);
        }
    }
    parsed
}

fn run_git_bisect_query(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    subcommand: &[&str],
    query: &BisectRangeQuery<'_>,
    stdout_limit: usize,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<u8>, Error> {
    let mut command = git_command(repo, environment)?;
    command.args(subcommand);
    query.apply(&mut command);
    let output = capture_capped_output_cancellable(
        &mut command,
        READ_OPERATION,
        Some(stdout_limit),
        MAX_BISECT_STDERR_BYTES,
        checkpoint,
    )?;
    if !output.status.success() {
        let detail: String =
            String::from_utf8_lossy(&output.stderr).trim().chars().take(MAX_ERROR_CHARS).collect();
        return Err(Error::Bisect { reason: BisectRejection::Git { detail } });
    }
    Ok(output.stdout)
}

pub(super) fn bisect_vars(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    query: &BisectRangeQuery<'_>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<BisectVars, Error> {
    let stdout = run_git_bisect_query(
        repo,
        environment,
        &["rev-list", "--bisect-vars"],
        query,
        MAX_REV_LIST_OUTPUT_BYTES,
        checkpoint,
    )?;
    parse_bisect_vars(&stdout)
}

pub(super) fn possible_commits(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    query: &BisectRangeQuery<'_>,
    skipped: &[String],
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<String>, Error> {
    canonical_oid(query.bad, POSSIBLE_COMMIT_INVALID)?;
    for commit in query.good {
        canonical_oid(commit, POSSIBLE_COMMIT_INVALID)?;
    }
    let max_lines = MAX_BISECT_CANDIDATES.saturating_add(skipped.len()).saturating_add(1);
    let stdout = run_git_bisect_query(
        repo,
        environment,
        &["rev-list", &format!("--max-count={max_lines}")],
        query,
        max_lines.saturating_mul(BISECT_OID_LINE_BYTES),
        checkpoint,
    )?;
    let skip: HashSet<&str> = skipped.iter().map(String::as_str).collect();
    let text = String::from_utf8_lossy(&stdout);
    let mut commits = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if !is_canonical_oid(line) {
            return Err(malformed_bisect_data("rev-list output"));
        }
        if skip.contains(line) {
            continue;
        }
        if commits.len() >= MAX_BISECT_CANDIDATES {
            return Err(Error::Bisect { reason: BisectRejection::TooManyPossibleCommits });
        }
        commits.push(line.to_owned());
    }
    Ok(commits)
}

fn parse_bisect_number(value: &str, field: &str) -> Result<u32, Error> {
    value.parse::<i64>().ok().and_then(non_negative_u32).ok_or_else(|| malformed_bisect_data(field))
}

fn parse_bisect_vars(raw: &[u8]) -> Result<BisectVars, Error> {
    let text = String::from_utf8_lossy(raw);
    let mut next_commit = None;
    let mut remaining = None;
    let mut steps = None;
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim().trim_matches('\'');
        match key {
            "bisect_rev" if is_canonical_oid(value) => next_commit = Some(value.to_owned()),
            "bisect_all" => remaining = Some(parse_bisect_number(value, "bisect_all")?),
            "bisect_steps" => steps = Some(parse_bisect_number(value, "bisect_steps")?),
            _ => {}
        }
    }
    Ok(BisectVars { next_commit, remaining, steps })
}

fn non_negative_u32(value: i64) -> Option<u32> {
    u32::try_from(value).ok()
}

pub(super) struct CurrentMarks {
    pub(super) bad: Option<Oid>,
    pub(super) good: Vec<Oid>,
    pub(super) skipped: Vec<Oid>,
}

fn bisect_ref_target(repo: &Repository, name: &str) -> Result<Option<Oid>, Error> {
    match repo.find_reference(name) {
        Ok(reference) => Ok(reference.target()),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(crate::repository::git_err(READ_OPERATION, error)),
    }
}

fn bisect_ref_set(repo: &Repository, glob: &str) -> Result<Vec<Oid>, Error> {
    let references = repo
        .references_glob(glob)
        .map_err(|error| crate::repository::git_err(READ_OPERATION, error))?;
    let mut oids = Vec::new();
    for reference in references {
        let reference =
            reference.map_err(|error| crate::repository::git_err(READ_OPERATION, error))?;
        if let Some(oid) = reference.target() {
            oids.push(oid);
        }
    }
    oids.sort();
    Ok(oids)
}

pub(super) fn read_current_marks(
    repo: &Repository,
    terms: &BisectTerms,
) -> Result<CurrentMarks, Error> {
    let bad = bisect_ref_target(repo, &format!("refs/bisect/{}", terms.bad))?;
    let good = bisect_ref_set(repo, &format!("refs/bisect/{}-*", terms.good))?;
    let skipped = bisect_ref_set(repo, "refs/bisect/skip-*")?;
    Ok(CurrentMarks { bad, good, skipped })
}

fn fixed_since_merge_base(
    repo: &Repository,
    bad: Oid,
    good: &[Oid],
) -> Result<Option<String>, Error> {
    for good_id in good {
        if crate::revision::reachable_from_head(repo, *good_id, bad, READ_OPERATION)? {
            return Ok(Some(bad.to_string()));
        }
    }
    Ok(None)
}

pub(super) fn current_head_oid(repo: &Repository) -> Result<Option<String>, Error> {
    match repo.head() {
        Ok(head) => Ok(head.target().map(|oid| oid.to_string())),
        Err(error)
            if matches!(
                error.code(),
                git2::ErrorCode::UnbornBranch | git2::ErrorCode::NotFound
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(crate::repository::git_err(READ_OPERATION, error)),
    }
}

fn malformed_bisect_data(name: &str) -> Error {
    Error::Bisect { reason: BisectRejection::Git { detail: format!("{name} is malformed") } }
}

fn read_bisect_expected_rev(repo: &Repository) -> Result<Option<String>, Error> {
    let Some(raw) =
        read_bounded_bisect_file(repo, BISECT_EXPECTED_REV_FILE, BISECT_SMALL_FILE_MAX_BYTES)?
    else {
        return Ok(None);
    };
    let text =
        std::str::from_utf8(&raw).map_err(|_| malformed_bisect_data(BISECT_EXPECTED_REV_FILE))?;
    let trimmed = text.trim();
    if !is_canonical_oid(trimmed) {
        return Err(malformed_bisect_data(BISECT_EXPECTED_REV_FILE));
    }
    Ok(Some(trimmed.to_owned()))
}

struct StateBase {
    worktree_path: String,
    origin: BisectOrigin,
    terms: BisectTerms,
    current: Option<String>,
    marks: Vec<BisectMark>,
    good: Vec<String>,
    bad: Vec<String>,
    skipped: Vec<String>,
    first_parent: bool,
    paths: Option<Vec<String>>,
}

impl StateBase {
    fn finish(
        self,
        phase: BisectPhase,
        candidates: Vec<String>,
        more_candidates: bool,
        steps_left: Option<u32>,
    ) -> BisectState {
        BisectState {
            worktree_path: self.worktree_path,
            origin: self.origin,
            phase,
            terms: self.terms,
            current: self.current,
            good: self.good,
            bad: self.bad,
            skipped: self.skipped,
            marks: self.marks,
            candidates,
            more_candidates,
            steps_left,
            first_parent: self.first_parent,
            paths: self.paths,
        }
    }
}

pub(super) fn read_one_worktree_bisect_state(
    repo: &Repository,
    worktree_path: &str,
    is_ours: bool,
    environment: GitEnvironmentPolicy,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Option<BisectState>, Error> {
    let origin = if is_ours { BisectOrigin::Own } else { BisectOrigin::Other };
    if !bisect_is_running(repo)? {
        if !is_ours {
            return Ok(None);
        }
        let base = StateBase {
            worktree_path: worktree_path.to_owned(),
            origin,
            terms: BisectTerms::default(),
            current: None,
            marks: Vec::new(),
            good: Vec::new(),
            bad: Vec::new(),
            skipped: Vec::new(),
            first_parent: false,
            paths: None,
        };
        return Ok(Some(base.finish(BisectPhase::Leftover, Vec::new(), false, None)));
    }
    let terms = read_bisect_terms(repo)?;
    let without_checkout = bisect_without_checkout(repo)?;
    let first_parent = bisect_first_parent(repo)?;
    let raw_paths = read_bisect_paths(repo)?;
    let parsed_log = match read_bounded_bisect_file(repo, BISECT_LOG_FILE, BISECT_LOG_MAX_BYTES)? {
        Some(raw) => parse_bisect_log(&raw, &terms),
        None => ParsedLog::default(),
    };
    let current = current_head_oid(repo)?;
    let marks_now = read_current_marks(repo, &terms)?;
    let good_strings: Vec<String> = marks_now.good.iter().map(Oid::to_string).collect();
    let bad_strings: Vec<String> = marks_now.bad.iter().map(Oid::to_string).collect();
    let skipped_strings: Vec<String> = marks_now.skipped.iter().map(Oid::to_string).collect();

    let base = StateBase {
        worktree_path: worktree_path.to_owned(),
        origin,
        terms,
        current,
        marks: parsed_log.marks,
        good: good_strings,
        bad: bad_strings,
        skipped: skipped_strings,
        first_parent,
        paths: raw_paths.clone(),
    };

    if without_checkout {
        return Ok(Some(base.finish(BisectPhase::WithoutCheckout, Vec::new(), false, None)));
    }
    if marks_now.good.is_empty() {
        return Ok(Some(base.finish(BisectPhase::NeedsGood, Vec::new(), false, None)));
    }
    let Some(bad_oid) = marks_now.bad else {
        return Ok(Some(base.finish(BisectPhase::NeedsBad, Vec::new(), false, None)));
    };
    if let Some(merge_base) = fixed_since_merge_base(repo, bad_oid, &marks_now.good)? {
        return Ok(Some(base.finish(
            BisectPhase::FixedSince { merge_base },
            Vec::new(),
            false,
            None,
        )));
    }
    if let Some(found) = parsed_log.found {
        return Ok(Some(base.finish(
            BisectPhase::Found { commit: found },
            Vec::new(),
            false,
            Some(0),
        )));
    }
    if !parsed_log.candidates.is_empty() {
        return Ok(Some(base.finish(
            BisectPhase::Ambiguous,
            parsed_log.candidates,
            parsed_log.more_candidates,
            None,
        )));
    }
    let expected = read_bisect_expected_rev(repo)?;
    let on_expected_commit = matches!((&expected, &base.current), (Some(expected), Some(current)) if expected == current);
    if !on_expected_commit {
        return Ok(Some(base.finish(BisectPhase::OffCommit, Vec::new(), false, None)));
    }
    let Some(paths) = raw_paths else {
        return Ok(Some(base.finish(BisectPhase::Testing, Vec::new(), false, None)));
    };
    let bad_text = bad_oid.to_string();
    let good_text: Vec<String> = marks_now.good.iter().map(Oid::to_string).collect();
    let query = BisectRangeQuery { bad: &bad_text, good: &good_text, first_parent, paths: &paths };
    let vars = bisect_vars(repo, environment, &query, checkpoint)?;
    Ok(Some(base.finish(BisectPhase::Testing, Vec::new(), false, vars.steps)))
}

fn unreadable_state(worktree_path: &str, origin: BisectOrigin, error: &Error) -> BisectState {
    BisectState {
        worktree_path: worktree_path.to_owned(),
        origin,
        phase: BisectPhase::Unreadable { detail: error.to_string() },
        terms: BisectTerms::default(),
        current: None,
        good: Vec::new(),
        bad: Vec::new(),
        skipped: Vec::new(),
        marks: Vec::new(),
        candidates: Vec::new(),
        more_candidates: false,
        steps_left: None,
        first_parent: false,
        paths: None,
    }
}

fn unreadable_origin(checkout: &Path) -> BisectOrigin {
    let marked = crate::repository::open_admitted_linked_worktree(checkout, READ_OPERATION)
        .and_then(|linked| bisect_marker_present(&linked, READ_OPERATION));
    match marked {
        Ok(true) => BisectOrigin::Own,
        Ok(false) => BisectOrigin::Other,
        Err(_) => BisectOrigin::Unknown,
    }
}

fn read_one_worktree(
    worktree_path: &str,
    environment: GitEnvironmentPolicy,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Option<BisectState>, Error> {
    let linked =
        crate::repository::open_admitted_linked_worktree(Path::new(worktree_path), READ_OPERATION)?;
    let is_ours = bisect_marker_present(&linked, READ_OPERATION)?;
    read_one_worktree_bisect_state(&linked, worktree_path, is_ours, environment, checkpoint)
}

pub fn read_bisect_states(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<BisectState>, Error> {
    let records = crate::worktrees::list_worktrees(repo_path)?;
    let mut states = Vec::new();
    for record in records {
        if record.unavailable_reason.is_some() || record.prunable {
            continue;
        }
        checkpoint()?;
        let checkout = Path::new(&record.path);
        match worktree_bisect_interesting(checkout, READ_OPERATION) {
            Ok(false) => continue,
            Ok(true) => {}
            Err(error) => {
                states.push(unreadable_state(&record.path, unreadable_origin(checkout), &error));
                continue;
            }
        }
        match read_one_worktree(&record.path, environment, checkpoint) {
            Ok(Some(state)) => states.push(state),
            Ok(None) => {}
            Err(error @ (Error::JobCancelled { .. } | Error::RepositoryMetadataChanged { .. })) => {
                return Err(error);
            }
            Err(error) => {
                states.push(unreadable_state(&record.path, unreadable_origin(checkout), &error));
            }
        }
    }
    Ok(states)
}
