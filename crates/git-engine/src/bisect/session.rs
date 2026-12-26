use std::ffi::OsString;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;

use git2::{ErrorCode, ObjectType, Oid, Repository};
use shared_errors::{BisectRejection, BranchIntegrationRejection, Error};
use shared_types::bisect::{BisectRequest, BisectTerms, BisectVerdict};

use super::choose;
use super::read::{self, BisectRangeQuery, CurrentMarks};
use crate::GitEnvironmentPolicy;
use crate::programs::hooks::{HookCall, HookName, HookOutcome, run_hook};
use crate::repository::git_err;

const OPERATION: &str = "bisect";
const START: &str = "BISECT_START";
const LOG: &str = "BISECT_LOG";
const TERMS: &str = "BISECT_TERMS";
const NAMES: &str = "BISECT_NAMES";
const EXPECTED: &str = "BISECT_EXPECTED_REV";
const ANCESTORS: &str = "BISECT_ANCESTORS_OK";
const ANCESTORS_MODE: u32 = 0o600;
const FIRST_PARENT: &str = "BISECT_FIRST_PARENT";
const BISECT_HEAD: &str = "BISECT_HEAD";
const SKIP: &str = "skip";
const REF_PREFIX: &str = "refs/bisect/";
const BRANCH_PREFIX: &str = "refs/heads/";
const REMOVED_FILES: [&str; 7] = [ANCESTORS, LOG, NAMES, "BISECT_RUN", TERMS, FIRST_PARENT, START];

pub(super) enum SessionEnd {
    Next(Oid),
    Found(Oid),
    OnlySkipped,
    MergeBaseBad,
}

impl SessionEnd {
    pub(super) fn commit(&self) -> Option<Oid> {
        match self {
            Self::Next(oid) | Self::Found(oid) => Some(*oid),
            Self::OnlySkipped | Self::MergeBaseBad => None,
        }
    }
}

pub(super) fn start(
    repo: &Repository,
    request: &BisectRequest,
    bad: Oid,
    good: Oid,
    environment: GitEnvironmentPolicy,
) -> Result<SessionEnd, Error> {
    crate::caller_config::apply(repo, environment)?;
    if read::bisect_is_running(repo)? {
        return Err(Error::Bisect { reason: BisectRejection::AlreadyRunning });
    }
    let head = repo.head().map_err(|error| git_err(OPERATION, error))?;
    let origin = if repo.head_detached().map_err(|error| git_err(OPERATION, error))? {
        head.target().ok_or_else(|| invalid("HEAD has no target"))?.to_string()
    } else {
        head.name()
            .map_err(|error| git_err(OPERATION, error))?
            .strip_prefix(BRANCH_PREFIX)
            .ok_or_else(|| invalid("HEAD is not a local branch"))?
            .to_owned()
    };
    let terms = BisectTerms::default();
    let mut args = Vec::new();
    if request.first_parent {
        args.push("--first-parent".to_owned());
    }
    args.extend([bad.to_string(), good.to_string()]);
    let mut names = Vec::new();
    if !request.paths.is_empty() {
        names.push("--".to_owned());
        names.extend(request.paths.iter().cloned());
        args.extend(names.iter().cloned());
    }
    write(repo, START, format!("{origin}\n").as_bytes())?;
    if request.first_parent {
        write(repo, FIRST_PARENT, b"\n")?;
    }
    write(repo, NAMES, &quoted_line(&names))?;
    mark(repo, &terms.bad, bad, false, environment)?;
    mark(repo, &terms.good, good, false, environment)?;
    write(repo, TERMS, format!("{}\n{}\n", terms.bad, terms.good).as_bytes())?;
    let mut line = b"git bisect start".to_vec();
    for arg in &args {
        line.push(b' ');
        line.extend(crate::operation_state::quote_shell(arg.as_bytes()));
    }
    line.push(b'\n');
    append(repo, &line)?;
    next(repo, environment)
}

pub(super) fn step(
    repo: &Repository,
    oid: Oid,
    verdict: BisectVerdict,
    environment: GitEnvironmentPolicy,
) -> Result<SessionEnd, Error> {
    crate::caller_config::apply(repo, environment)?;
    let terms = read::read_bisect_terms(repo)?;
    let term = match verdict {
        BisectVerdict::Good => Some(terms.good.as_str()),
        BisectVerdict::Bad => Some(terms.bad.as_str()),
        BisectVerdict::Skip => Some(SKIP),
        BisectVerdict::Next | BisectVerdict::TakeBack => None,
    };
    if matches!(verdict, BisectVerdict::TakeBack) {
        return take_back(repo, &terms, environment);
    }
    if let Some(term) = term {
        repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
        if !read::bisect_file_present(repo, TERMS)? {
            write(repo, TERMS, format!("{}\n{}\n", terms.bad, terms.good).as_bytes())?;
        }
        mark(repo, term, oid, true, environment)?;
        if let Some(expected) = read_text(repo, EXPECTED)?
            && expected.trim() != oid.to_string()
        {
            remove_file(repo, ANCESTORS)?;
            remove_ref(repo, EXPECTED, environment)?;
        }
    }
    if !matches!(verdict, BisectVerdict::Next) {
        let marks = read::read_current_marks(repo, &terms)?;
        if marks.bad.is_none() || marks.good.is_empty() {
            return Ok(SessionEnd::Next(oid));
        }
    }
    next(repo, environment)
}

fn take_back(
    repo: &Repository,
    terms: &BisectTerms,
    environment: GitEnvironmentPolicy,
) -> Result<SessionEnd, Error> {
    let (mut log, kept) = read::log_without_last_answer(repo, terms)?;
    let recorded = log.len();
    for name in bisect_refs(repo, OPERATION)? {
        remove_ref(repo, &name, environment)?;
    }
    let mut named = false;
    for (label, oid) in log[..kept].split(|&byte| byte == b'\n').filter_map(read::logged_mark) {
        named |= label == terms.bad || label == terms.good;
        if label == terms.bad || label == terms.good || label == SKIP {
            set_ref(repo, &mark_ref(terms, label, oid), oid, environment)?;
        }
    }
    remove_file(repo, ANCESTORS)?;
    remove_ref(repo, EXPECTED, environment)?;
    let marks = read::read_current_marks(repo, terms)?;
    let end = if marks.bad.is_none() || marks.good.is_empty() {
        if !named && *terms == BisectTerms::default() {
            remove_file(repo, TERMS)?;
        }
        SessionEnd::Next(leave_tested_commit(repo, environment)?)
    } else {
        next(repo, environment)?
    };
    // Written last, so a repeat after a kill takes back the same answer.
    let now = read::read_bounded_bisect_file(repo, LOG, read::BISECT_LOG_MAX_BYTES)?;
    log.truncate(kept);
    log.extend(now.into_iter().flatten().skip(recorded));
    write(repo, LOG, &log)?;
    Ok(end)
}

fn leave_tested_commit(repo: &Repository, environment: GitEnvironmentPolicy) -> Result<Oid, Error> {
    let without_checkout = read::bisect_without_checkout(repo)?;
    if !without_checkout && let Some(start) = read_text(repo, START)? {
        return_to(repo, start.trim(), OPERATION, environment)?;
    }
    let head = repo.refname_to_id("HEAD").map_err(|error| git_err(OPERATION, error))?;
    if without_checkout {
        set_ref(repo, BISECT_HEAD, head, environment)?;
    }
    Ok(head)
}

fn mark_ref(terms: &BisectTerms, term: &str, oid: Oid) -> String {
    if term == terms.bad {
        format!("{REF_PREFIX}{term}")
    } else {
        format!("{REF_PREFIX}{term}-{oid}")
    }
}

fn bisect_refs(repo: &Repository, operation: &'static str) -> Result<Vec<String>, Error> {
    let failed = |error| git_err(operation, error);
    let mut names = Vec::new();
    for reference in repo.references_glob("refs/bisect/*").map_err(failed)? {
        names.push(reference.map_err(failed)?.name().map_err(failed)?.to_owned());
    }
    Ok(names)
}

fn next(repo: &Repository, environment: GitEnvironmentPolicy) -> Result<SessionEnd, Error> {
    let terms = read::read_bisect_terms(repo)?;
    let marks = read::read_current_marks(repo, &terms)?;
    let bad = marks.bad.ok_or(Error::Bisect { reason: BisectRejection::NotRunning })?;
    if !read::bisect_file_present(repo, ANCESTORS)? && !marks.good.is_empty() {
        if let Some(end) = check_ancestors(repo, &marks, bad, environment)? {
            return Ok(end);
        }
        write(repo, ANCESTORS, b"")?;
    }
    let paths =
        read::read_bisect_paths(repo)?.ok_or_else(|| invalid("BISECT_NAMES is malformed"))?;
    let bad_text = bad.to_string();
    let good: Vec<_> = marks.good.iter().map(Oid::to_string).collect();
    let query = BisectRangeQuery {
        bad: &bad_text,
        good: &good,
        first_parent: read::bisect_first_parent(repo)?,
        paths: &paths,
    };
    let choice = choose::choose(repo, &query, &marks.skipped, &|| Ok(()))?;
    match choice.next {
        None if choice.tried.is_empty() => {
            Err(Error::Bisect { reason: BisectRejection::NothingToTest })
        }
        None => only_skipped(repo, &terms, &query),
        Some(oid) if oid == bad => {
            if !choice.tried.is_empty() {
                return only_skipped(repo, &terms, &query);
            }
            append(repo, &entry(repo, &format!("first {} commit", terms.bad), oid)?)?;
            Ok(SessionEnd::Found(oid))
        }
        Some(oid) => {
            checkout(repo, oid, environment)?;
            Ok(SessionEnd::Next(oid))
        }
    }
}

fn check_ancestors(
    repo: &Repository,
    marks: &CurrentMarks,
    bad: Oid,
    environment: GitEnvironmentPolicy,
) -> Result<Option<SessionEnd>, Error> {
    let mut diverged = false;
    for good in &marks.good {
        if *good == bad
            || repo.graph_descendant_of(*good, bad).map_err(|error| git_err(OPERATION, error))?
        {
            return Ok(Some(SessionEnd::MergeBaseBad));
        }
        if !repo.graph_descendant_of(bad, *good).map_err(|error| git_err(OPERATION, error))? {
            diverged = true;
        }
    }
    if diverged {
        let revisions: Vec<_> = std::iter::once(bad).chain(marks.good.iter().copied()).collect();
        let bases = match repo.merge_bases_many(&revisions) {
            Ok(bases) => bases,
            Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
            Err(error) => return Err(git_err(OPERATION, error)),
        };
        for base in bases.iter() {
            if *base == bad {
                return Ok(Some(SessionEnd::MergeBaseBad));
            }
            if !marks.good.contains(base) && !marks.skipped.contains(base) {
                checkout(repo, *base, environment)?;
                return Ok(Some(SessionEnd::Next(*base)));
            }
        }
    }
    Ok(None)
}

fn only_skipped(
    repo: &Repository,
    terms: &BisectTerms,
    query: &BisectRangeQuery<'_>,
) -> Result<SessionEnd, Error> {
    let query =
        BisectRangeQuery { bad: query.bad, good: query.good, first_parent: false, paths: &[] };
    let mut log = b"# only skipped commits left to test\n".to_vec();
    for oid in choose::commits(repo, &query, &|| Ok(()))? {
        log.extend(entry(repo, &format!("possible first {} commit", terms.bad), oid)?);
    }
    append(repo, &log)?;
    Ok(SessionEnd::OnlySkipped)
}

fn mark(
    repo: &Repository,
    term: &str,
    oid: Oid,
    log_command: bool,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let terms = read::read_bisect_terms(repo)?;
    let name = mark_ref(&terms, term, oid);
    let mut log = entry(repo, term, oid)?;
    if log_command {
        log.extend(format!("git bisect {term} {oid}\n").as_bytes());
    }
    // NGG-4248 Low 3: validated before the ref write, not after.
    let prepared = prepared_log(repo, &log)?;
    set_ref(repo, &name, oid, environment)?;
    write(repo, LOG, &prepared)
}

fn entry(repo: &Repository, label: &str, oid: Oid) -> Result<Vec<u8>, Error> {
    let commit = repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
    let mut entry = format!("# {label}: [{oid}] ").into_bytes();
    if let Some(subject) = commit.summary_bytes() {
        entry.extend(subject);
    }
    entry.push(b'\n');
    Ok(entry)
}

fn checkout(repo: &Repository, oid: Oid, environment: GitEnvironmentPolicy) -> Result<(), Error> {
    set_ref(repo, EXPECTED, oid, environment)?;
    if read::bisect_without_checkout(repo)? {
        return set_ref(repo, BISECT_HEAD, oid, environment);
    }
    switch_head(repo, oid, None, &oid.to_string(), environment)
}

fn switch_head(
    repo: &Repository,
    oid: Oid,
    branch: Option<&str>,
    expression: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let head = repo.head().map_err(|error| git_err(OPERATION, error))?;
    let previous = head.target().ok_or_else(|| invalid("HEAD has no target"))?;
    let previous_name = if repo.head_detached().map_err(|error| git_err(OPERATION, error))? {
        previous.to_string()
    } else {
        head.name()
            .map_err(|error| git_err(OPERATION, error))?
            .strip_prefix(BRANCH_PREFIX)
            .ok_or_else(|| invalid("HEAD is not a local branch"))?
            .to_owned()
    };
    // NGG-4248 Low 1: locked and compared before switch_tree writes.
    let mut transaction = crate::ref_transaction::transaction(repo, environment, OPERATION)?;
    transaction.lock_ref("HEAD")?;
    let locked = repo.refname_to_id("HEAD").map_err(|error| git_err(OPERATION, error))?;
    if locked != previous {
        return Err(Error::Bisect { reason: BisectRejection::CommitMoved });
    }
    let from = repo.find_commit(previous).map_err(|error| git_err(OPERATION, error))?.tree_id();
    let to = repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?.tree_id();
    crate::tree_switch::switch_tree(
        repo,
        environment,
        Some(from),
        to,
        crate::tree_switch::IgnoredFiles::Overwrite,
    )
    .map_err(|error| match error {
        Error::BranchIntegration {
            reason: BranchIntegrationRejection::DirtyTarget { paths, omitted },
        } => Error::Bisect {
            reason: BisectRejection::LocalChanges { total: paths.len() + omitted, paths },
        },
        other => invalid(&other.to_string()),
    })?;
    let signature = crate::operation_state::reflog_identity(repo, environment)?;
    let message = format!("checkout: moving from {previous_name} to {expression}");
    match branch {
        Some(name) => transaction.set_symbolic_target("HEAD", name, Some(&signature), &message)?,
        None => transaction.set_target("HEAD", oid, Some(&signature), &message)?,
    }
    transaction.finish()?;
    let result = run_hook(
        repo,
        environment,
        HookCall {
            name: HookName::PostCheckout,
            arguments: vec![
                OsString::from(previous.to_string()),
                OsString::from(oid.to_string()),
                OsString::from("1"),
            ],
            input: None,
            environment: Vec::new(),
        },
        None,
    )?;
    match result {
        HookOutcome::Refused(output) => Err(Error::HookRejected {
            hook: "post-checkout".to_owned(),
            status: output
                .status
                .code()
                .ok_or_else(|| invalid("post-checkout hook terminated by signal"))?,
            output: String::from_utf8_lossy(&output.stderr).into_owned(),
        }),
        HookOutcome::Absent | HookOutcome::Ignored(_) | HookOutcome::Passed(_) => Ok(()),
    }
}

pub(super) fn reset(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    operation: &'static str,
    target_head: bool,
) -> Result<(), Error> {
    crate::caller_config::apply(repo, environment)?;
    if !read::bisect_without_checkout(repo)? {
        let target = if target_head { Some("HEAD".to_owned()) } else { read_text(repo, START)? };
        if let Some(target) = target {
            return_to(repo, target.trim(), operation, environment)?;
        }
    }
    let mut names = bisect_refs(repo, operation)?;
    names.extend([BISECT_HEAD.to_owned(), EXPECTED.to_owned()]);
    for name in names {
        remove_ref(repo, &name, environment)?;
    }
    for name in REMOVED_FILES {
        remove_file(repo, name)?;
    }
    Ok(())
}

fn return_to(
    repo: &Repository,
    target: &str,
    operation: &'static str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let name = format!("{BRANCH_PREFIX}{target}");
    // NGG-4248 Medium 3: branch before tag, matching git checkout.
    let (oid, branch) = if target != "HEAD" {
        match repo.find_reference(&name) {
            Ok(reference) => {
                let oid =
                    reference.peel_to_commit().map_err(|error| git_err(operation, error))?.id();
                (oid, Some(name.clone()))
            }
            Err(error) if error.code() == ErrorCode::NotFound => {
                let oid = crate::revision::revparse_peeled(repo, target, ObjectType::Commit)?.id();
                (oid, None)
            }
            Err(error) => return Err(git_err(operation, error)),
        }
    } else {
        let oid = crate::revision::revparse_peeled(repo, target, ObjectType::Commit)?.id();
        (oid, None)
    };
    switch_head(repo, oid, branch.as_deref(), target, environment)
}

fn set_ref(
    repo: &Repository,
    name: &str,
    oid: Oid,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let mut transaction = crate::ref_transaction::transaction(repo, environment, OPERATION)?;
    transaction.lock_ref(name)?;
    transaction.set_target(name, oid, None, "")?;
    transaction.finish()
}

fn remove_ref(
    repo: &Repository,
    name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    match repo.find_reference(name) {
        Ok(reference) => crate::ref_transaction::delete_reference(repo, &reference, environment),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(()),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn read_text(repo: &Repository, name: &str) -> Result<Option<String>, Error> {
    read::read_bounded_bisect_file(repo, name, read::BISECT_SMALL_FILE_MAX_BYTES)?
        .map(|bytes| String::from_utf8(bytes).map_err(|error| invalid(&error.to_string())))
        .transpose()
}

fn write(repo: &Repository, name: &str, content: &[u8]) -> Result<(), Error> {
    let path = repo.path().join(name);
    let result = if name == ANCESTORS {
        crate::atomic_write::publish_new_with(
            &path,
            content,
            std::fs::Permissions::from_mode(ANCESTORS_MODE),
        )
    } else {
        crate::atomic_write::publish(&path, content, false)
    };
    result.map_err(|error| invalid(&error.to_string()))
}

fn prepared_log(repo: &Repository, content: &[u8]) -> Result<Vec<u8>, Error> {
    let existing = read::read_bounded_bisect_file(repo, LOG, read::BISECT_LOG_MAX_BYTES)?;
    let log: Vec<u8> = existing.iter().flatten().chain(content).copied().collect();
    if log.len() as u64 > read::BISECT_LOG_MAX_BYTES {
        return Err(invalid("BISECT_LOG exceeds the bounded read limit"));
    }
    Ok(log)
}

fn append(repo: &Repository, content: &[u8]) -> Result<(), Error> {
    write(repo, LOG, &prepared_log(repo, content)?)
}

fn remove_file(repo: &Repository, name: &str) -> Result<(), Error> {
    match std::fs::remove_file(repo.path().join(name)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(invalid(&error.to_string())),
    }
}

fn quoted_line(args: &[String]) -> Vec<u8> {
    let mut line = Vec::new();
    for arg in args {
        line.push(b' ');
        line.extend(crate::operation_state::quote_shell(arg.as_bytes()));
    }
    line.push(b'\n');
    line
}

fn invalid(detail: &str) -> Error {
    Error::Bisect { reason: BisectRejection::Git { detail: detail.to_owned() } }
}
