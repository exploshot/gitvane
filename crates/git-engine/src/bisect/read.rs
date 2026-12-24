use std::fs::OpenOptions;
use std::io::Read as _;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use git2::{Oid, Repository};
use shared_errors::{BisectRejection, Error};
use shared_types::bisect::{
    BisectMark, BisectOrigin, BisectPhase, BisectState, BisectTerms, BisectVerdict,
    MAX_BISECT_CANDIDATES,
};

use crate::GitEnvironmentPolicy;
use crate::git_environment::{capture_capped_output_cancellable, git_command};
use crate::validation::is_canonical_oid;

pub(super) const READ_OPERATION: &str = "read_bisect_state";
pub(super) const BISECT_ADMIN_PREFIX: &str = "gitvane-bisect-";

const BISECT_START_FILE: &str = "BISECT_START";
const BISECT_LOG_FILE: &str = "BISECT_LOG";
const BISECT_TERMS_FILE: &str = "BISECT_TERMS";
const BISECT_NAMES_FILE: &str = "BISECT_NAMES";
const BISECT_HEAD_FILE: &str = "BISECT_HEAD";
const BISECT_FIRST_PARENT_FILE: &str = "BISECT_FIRST_PARENT";
const BISECT_EXPECTED_REV_FILE: &str = "BISECT_EXPECTED_REV";

const BISECT_SMALL_FILE_MAX_BYTES: u64 = 4096;
const BISECT_LOG_MAX_BYTES: u64 = 1024 * 1024;
const MAX_REV_LIST_OUTPUT_BYTES: usize = 2 * 1024 * 1024;
const MAX_BISECT_STDERR_BYTES: usize = 64 * 1024;
const MAX_ERROR_CHARS: usize = 4096;
const SKIP_TERM: &str = "skip";
const PATH_SEPARATOR_TOKEN: &str = "--";
const SKIPPED_WALL_LINE: &str = "# only skipped commits left to test";

pub(super) struct BisectRangeQuery<'a> {
    pub(super) bad: &'a str,
    pub(super) good: &'a [String],
    pub(super) first_parent: bool,
    pub(super) paths: &'a [String],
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

fn read_bounded_bisect_file(
    repo: &Repository,
    name: &str,
    max_bytes: u64,
) -> Result<Option<Vec<u8>>, Error> {
    let Some(mut file) = open_bisect_file(repo, name)? else {
        return Ok(None);
    };
    let mut buffer = Vec::new();
    let read = file
        .by_ref()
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

fn is_valid_term(term: &str) -> bool {
    const RESERVED: [&str; 14] = [
        "start",
        "next",
        "reset",
        "visualize",
        "view",
        "replay",
        "log",
        "run",
        "terms",
        "help",
        "state",
        "status",
        "bisect",
        "skip",
    ];
    !term.is_empty()
        && !term.starts_with('-')
        && term.len() <= 40
        && term.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && !RESERVED.contains(&term)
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
    let Ok(text) = std::str::from_utf8(&raw) else {
        return Ok(None);
    };
    let Some(tokens) = tokenize_sq_quoted(text) else {
        return Ok(None);
    };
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
                    if lookahead.next() == Some('\\') && lookahead.next() == Some('\'') {
                        chars.next();
                        chars.next();
                        token.push('\'');
                        continue;
                    }
                    break;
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

fn extract_bracketed_oid(rest: &str) -> Option<String> {
    let (oid, _subject) = rest.split_once(']')?;
    is_canonical_oid(oid).then(|| oid.to_owned())
}

fn parse_mark_comment(line: &str, terms: &BisectTerms) -> Option<BisectMark> {
    let rest = line.strip_prefix("# ")?;
    let (word, remainder) = rest.split_once(": [")?;
    let oid = extract_bracketed_oid(remainder)?;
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
    let Ok(text) = std::str::from_utf8(raw) else {
        return parsed;
    };
    let first_marker = format!("# first {} commit: [", terms.bad);
    let possible_marker = format!("# possible first {} commit: [", terms.bad);
    for line in text.lines() {
        if line == SKIPPED_WALL_LINE {
            parsed.candidates.clear();
            parsed.more_candidates = false;
            continue;
        }
        if let Some(rest) = line.strip_prefix(possible_marker.as_str()) {
            if let Some(oid) = extract_bracketed_oid(rest) {
                if parsed.candidates.len() >= MAX_BISECT_CANDIDATES {
                    parsed.more_candidates = true;
                } else {
                    parsed.candidates.push(oid);
                }
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix(first_marker.as_str()) {
            if let Some(oid) = extract_bracketed_oid(rest) {
                parsed.found = Some(oid);
            }
            continue;
        }
        if let Some(mark) = parse_mark_comment(line, terms) {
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
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<u8>, Error> {
    let mut command = git_command(repo, environment)?;
    command.args(subcommand);
    query.apply(&mut command);
    let output = capture_capped_output_cancellable(
        &mut command,
        READ_OPERATION,
        Some(MAX_REV_LIST_OUTPUT_BYTES),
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
    let stdout =
        run_git_bisect_query(repo, environment, &["rev-list", "--bisect-vars"], query, checkpoint)?;
    Ok(parse_bisect_vars(&stdout))
}

fn parse_bisect_vars(raw: &[u8]) -> BisectVars {
    let text = String::from_utf8_lossy(raw);
    let mut next_commit = None;
    let mut remaining = None;
    let mut steps = None;
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim().trim_matches('\'');
        match key {
            "bisect_rev" if is_canonical_oid(value) => next_commit = Some(value.to_owned()),
            "bisect_all" => remaining = value.parse::<i64>().ok().and_then(non_negative_u32),
            "bisect_steps" => steps = value.parse::<i64>().ok().and_then(non_negative_u32),
            _ => {}
        }
    }
    BisectVars { next_commit, remaining, steps }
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

fn read_bisect_expected_rev(repo: &Repository) -> Result<Option<String>, Error> {
    let Some(raw) =
        read_bounded_bisect_file(repo, BISECT_EXPECTED_REV_FILE, BISECT_SMALL_FILE_MAX_BYTES)?
    else {
        return Ok(None);
    };
    let Ok(text) = std::str::from_utf8(&raw) else {
        return Ok(None);
    };
    let trimmed = text.trim();
    Ok(is_canonical_oid(trimmed).then(|| trimmed.to_owned()))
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

fn worktree_sort_key(state: &BisectState, is_current: bool) -> (bool, bool, String) {
    (!is_current, !matches!(state.origin, BisectOrigin::Own), state.worktree_path.clone())
}

pub fn read_bisect_states(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<BisectState>, Error> {
    let opened = crate::repository::open_repository(repo_path)?;
    let repo = crate::worktrees::resolve_main_repository(&opened, READ_OPERATION)?;
    let records = crate::worktrees::list_worktrees(repo_path)?;
    let current_path = repo.workdir().and_then(|path| path.to_str()).map(str::to_owned);
    let mut states = Vec::new();
    for record in records {
        if record.unavailable_reason.is_some() || record.prunable {
            continue;
        }
        checkpoint()?;
        let target = Path::new(&record.path);
        let is_main = Some(record.path.as_str()) == current_path.as_deref();
        let is_ours = if is_main {
            false
        } else {
            super::is_own_bisect_worktree(&repo, target, READ_OPERATION)?
        };
        let state = if is_main {
            read_one_worktree_bisect_state(&repo, &record.path, is_ours, environment, checkpoint)?
        } else {
            match crate::repository::open_admitted_linked_worktree(target, READ_OPERATION) {
                Ok(linked) => read_one_worktree_bisect_state(
                    &linked,
                    &record.path,
                    is_ours,
                    environment,
                    checkpoint,
                )?,
                Err(error) if error.is_repository_unavailable() => None,
                Err(error) => return Err(error),
            }
        };
        if let Some(state) = state {
            states.push(state);
        }
    }
    states.sort_by(|left, right| {
        let left_current = Some(left.worktree_path.as_str()) == current_path.as_deref();
        let right_current = Some(right.worktree_path.as_str()) == current_path.as_deref();
        worktree_sort_key(left, left_current).cmp(&worktree_sort_key(right, right_current))
    });
    Ok(states)
}
