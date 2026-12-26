use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap},
    ffi::OsString,
    path::PathBuf,
    time::Instant,
};

use git2::{
    Config, ConfigLevel, DiffFormat, DiffOptions, ErrorCode, Index, Oid, Reference, Repository,
    Signature, Sort,
};
use shared_errors::{Error, ProgramRole, RebasedLeft};
use shared_types::RebaseStepMessage;

use crate::{
    GitEnvironmentPolicy,
    autostash::{AutostashEnd, AutostashFile, apply_autostash, create_autostash},
    commit_writer::{
        CleanUp, CommitDraft, CommitKind, CommitRequestDraft, HookPolicy, PrepareSource,
        RawIdentity, commit_hook_environment, commit_index, identity, set_date,
        write_commit_object,
    },
    external_filter::worktree_differs,
    git_environment::GIT_REFLOG_ACTION_ENV,
    merge_options::MergeOptions,
    native_rebase::{REBASE_MESSAGE_REQUIRED, refuse_untracked_in_the_way},
    notes_rewrite::{NotesRewrite, rewrite_notes},
    open_change::OpenChange,
    operation_state::{
        MergeState, StateDirectory, WorktreeRef, quote_shell, remove_branch_state,
        remove_worktree_ref, unquote_shell, worktree_ref_target, write_worktree_ref,
    },
    programs::{
        self, Invocation, Program, ProgramLimits,
        hooks::{HookCall, HookEnvironment, HookName, HookOutcome, run_hook},
    },
    promisor::{attach, object_lookup_error, prepare_checkout},
    ref_transaction::{self, transaction},
    repository::git_err,
    sequencer::{StepAction, StepOptions, StepResult, no_stop, run_step},
    tree_merge::{MergeBase, MergeRequest, MergeSide, apply_merge, merge_trees},
    tree_switch::{self, IgnoredFiles},
};

use super::cherry::{ChangeId, commit_change_id};
use super::pick::append_signoff;
use super::todo::{self, Command, Line};
use super::{messages, plan};

const OPERATION: &str = "native_rebase";
const DIRECTORY: &str = "rebase-merge";
const TODO: &str = "git-rebase-todo";
const DONE: &str = "done";
const HEAD: &str = "HEAD";
const DETACHED: &str = "detached HEAD";
const LABEL_PREFIX: &str = "refs/rewritten/";
const HEAD_BEFORE: &str = "gitvane-head-before";
const APPLY_DIRECTORY: &str = "rebase-apply";
const APPLY_ORIGIN: &str = "gitvane-apply-origin";
const FINISHED_MARKER: &str = "gitvane-finished";
const ALREADY_FINISHED: &str = "the rebase is already finished; continue to close it";
const UPDATED_REF_SUBJECT: &str = "rewritten during rebase";
const OUTPUT_LIMIT: usize = 64 * 1024;
const DEFAULT_TODO_COMMENT: &str = "#";
const STOP_FILES: [&str; 9] = [
    "stopped-sha",
    "amend",
    "author-script",
    "message",
    "patch",
    "message-squash",
    "message-fixup",
    "current-fixups",
    HEAD_BEFORE,
];
const SIGNOFF: &str = "signoff";
const COMMITTER_DATE_IS_AUTHOR_DATE: &str = "cdate_is_adate";
const IGNORE_DATE: &str = "ignore_date";
const FORCING_OPTIONS: [&str; 3] = [SIGNOFF, COMMITTER_DATE_IS_AUTHOR_DATE, IGNORE_DATE];
const CLOCK_ONLY: &str = "clock";
const APPLY_OPTIONS: &str = "apply-opt";
const APPLY_SIGN: &str = "sign";
const UNSUPPORTED: &str =
    "this rebase was started by git with an option GitVane cannot apply; finish it with git";
const NO_MESSAGE_WANTED: &str = "this step of the rebase is not waiting for a commit message";
const NO_STEP_COMMIT: &str = "this rebase step names no commit";
const EMPTY_MESSAGE: &str = "the commit message is empty";
const HELD_MESSAGE: &str = "gitvane-message";
const BECAME_EMPTY: &str = "has no changes left here; continue the rebase to leave it out";
const UNMOVED_REFS: &str =
    "the rebase is complete, but these branches changed meanwhile and were not moved";
const AMEND_DURING_MERGE: &str =
    "rebase cannot continue: finish or abort the in-progress merge before editing this commit";
const STAGED_AFTER_OWN_COMMIT: &str =
    "rebase cannot continue: commit or discard the changes staged after your own commit";
const TODO_CHANGED_DURING_STEP: &str = "git-rebase-todo changed unexpectedly during the step";

pub(crate) struct Start<'a> {
    pub upstream: Oid,
    pub onto: Oid,
    pub autostash: bool,
    pub alone: bool,
    pub action: &'a str,
}

struct Session<'a> {
    repo: &'a Repository,
    policy: GitEnvironmentPolicy,
    files: StateDirectory,
    action: String,
    written: RefCell<Option<Vec<u8>>>,
}

pub(crate) fn waiting_step(repo: &Repository) -> Result<Option<RebaseStepMessage>, Error> {
    let files = StateDirectory::open(repo, DIRECTORY);
    if !files.exists() || files.read(FINISHED_MARKER)?.is_some() {
        return Ok(None);
    }
    let commit = match files.read("stopped-sha")? {
        Some(stopped) if awaits_commit(repo)? => match last_done(repo, &files)? {
            Some(Command::Edited(_)) => Some(stopped_commit(repo, &stopped)?),
            _ => None,
        },
        _ => next_edited(repo, &files)?,
    };
    commit.map(|oid| step_text(repo, oid)).transpose()
}

fn stopped_commit(repo: &Repository, bytes: &[u8]) -> Result<Oid, Error> {
    let text = std::str::from_utf8(bytes).map_err(|error| failure(&error.to_string()))?;
    resolve(repo, text.trim())
}

fn awaits_commit(repo: &Repository) -> Result<bool, Error> {
    let mut index = repo.index().map_err(git_failure)?;
    index.read(false).map_err(git_failure)?;
    if index.has_conflicts() || MergeState::read(repo)?.is_some() {
        return Ok(true);
    }
    let tree = repo.head().and_then(|head| head.peel_to_tree()).map_err(git_failure)?;
    let diff = repo.diff_tree_to_index(Some(&tree), Some(&index), None).map_err(git_failure)?;
    Ok(diff.deltas().next().is_some())
}

fn last_done(repo: &Repository, files: &StateDirectory) -> Result<Option<Command>, Error> {
    let Some(bytes) = files.read(DONE)? else { return Ok(None) };
    let lines = todo::parse(&bytes, &todo_comment(repo, &bytes)?)?;
    Ok(lines.into_iter().rev().find_map(|line| line.command))
}

fn next_edited(repo: &Repository, files: &StateDirectory) -> Result<Option<Oid>, Error> {
    let bytes = required(files, TODO)?;
    let lines = todo::parse(&bytes, &todo_comment(repo, &bytes)?)?;
    match lines.into_iter().find_map(|line| line.command) {
        Some(Command::Edited(step)) => step_commit(repo, &step).map(Some),
        _ => Ok(None),
    }
}

fn step_commit(repo: &Repository, step: &Command) -> Result<Oid, Error> {
    match step {
        Command::Pick(revision)
        | Command::Fixup { revision, .. }
        | Command::Merge { original: Some(revision), .. } => resolve(repo, revision),
        _ => Err(failure(NO_STEP_COMMIT)),
    }
}

fn step_text(repo: &Repository, oid: Oid) -> Result<RebaseStepMessage, Error> {
    let commit = repo.find_commit(oid).map_err(git_failure)?;
    let message = replay_message(repo, &commit)?;
    let encoding = messages::target_commit_encoding(repo)?;
    let message = crate::log_text::decode_bytes(&message, encoding.as_deref()).into_owned();
    Ok(RebaseStepMessage { commit: oid.to_string(), message })
}

pub(crate) fn hold_message(repo: &Repository, step: &RebaseStepMessage) -> Result<(), Error> {
    if step.message.trim().is_empty() {
        return Err(failure(EMPTY_MESSAGE));
    }
    if waiting_step(repo)?.is_none_or(|waiting| waiting.commit != step.commit) {
        return Err(failure(NO_MESSAGE_WANTED));
    }
    let mut held = format!("{}\n", step.commit).into_bytes();
    held.extend(messages::encode_for_commit(repo, step.message.as_bytes().to_vec())?);
    StateDirectory::open(repo, DIRECTORY).write(HELD_MESSAGE, &held)
}

pub(crate) fn release_message(repo: &Repository) -> Result<(), Error> {
    StateDirectory::open(repo, DIRECTORY).remove_file(HELD_MESSAGE)
}

pub(crate) fn start(
    repo: &mut Repository,
    policy: GitEnvironmentPolicy,
    request: Start<'_>,
) -> Result<(), Error> {
    attach(repo, policy)?;
    let original = head(repo)?;
    let name = head_name(repo)?;
    let autostash = request.autostash || config_bool(repo, "rebase.autoStash", false)?;
    let mut commits = all_commits(repo, original, request.upstream)?;
    let in_history = original == request.onto
        || repo.graph_descendant_of(original, request.onto).map_err(git_failure)?;
    let mut has_merges = false;
    for oid in &commits {
        has_merges |= repo.find_commit(*oid).map_err(git_failure)?.parent_count() > 1;
    }
    if in_history && request.upstream == request.onto && !has_merges {
        return Ok(());
    }
    let dropped = upstream_patches(repo, original, request.upstream)?;
    let update_refs = !request.alone && config_bool(repo, "rebase.updateRefs", false)?;
    let (preserve_merges, rebase_cousins) =
        match repo.config().and_then(|config| config.get_string("rebase.rebaseMerges")) {
            Ok(value) => match value.as_str() {
                "true" | "no-rebase-cousins" => (true, false),
                "rebase-cousins" => (true, true),
                "false" => (false, false),
                _ => return Err(failure("invalid rebase.rebaseMerges setting")),
            },
            Err(error) if error.code() == ErrorCode::NotFound => (false, false),
            Err(error) => return Err(git_failure(error)),
        };
    let shape = plan::Request {
        repo,
        upstream: request.upstream,
        original,
        walk: &commits,
        dropped: &dropped,
        branch: &name,
        update_refs,
        folded_labels: config_bool(repo, "core.ignoreCase", false)?,
    };
    let plan::Plan { todo: lines, update_refs: updates } = if preserve_merges {
        plan::with_merges(&shape, rebase_cousins)?
    } else {
        plan::linear(&shape)?
    };
    commits.retain(|oid| !dropped.contains(oid));
    let files = StateDirectory::open(repo, DIRECTORY);
    if files.exists() || StateDirectory::open(repo, APPLY_DIRECTORY).exists() {
        return Err(Error::RebaseInProgress);
    }
    hook(repo, policy, HookName::PreRebase, vec![request.upstream.to_string().into()], None, true)?;
    let _environment = HookEnvironment::add([("GIT_SEQUENCE_EDITOR", ":".into())]);
    if !autostash {
        require_clean(repo, policy)?;
    }
    prepare_rebase_checkout(repo, policy, request.onto, &commits)?;
    let change = OpenChange::begin(OPERATION)?;
    files.create()?;
    let prepared = (|| {
        files.write("head-name", format!("{name}\n").as_bytes())?;
        files.write("orig-head", format!("{original}\n").as_bytes())?;
        files.write("onto", format!("{}\n", request.onto).as_bytes())?;
        files.write(TODO, lines.as_bytes())?;
        files.write("git-rebase-todo.backup", lines.as_bytes())?;
        files.write(DONE, b"")?;
        if !updates.is_empty() {
            files.write("update-refs", updates.as_bytes())?;
        }
        let step_count = todo::parse(lines.as_bytes(), DEFAULT_TODO_COMMENT)?
            .iter()
            .filter(|line| line.command.is_some())
            .count();
        files.write("end", format!("{step_count}\n").as_bytes())?;
        files.write("msgnum", b"0\n")?;
        for file in ["interactive", "no-reschedule-failed-exec", "drop_redundant_commits"] {
            files.write(file, b"")?;
        }
        if config_bool(repo, "commit.gpgSign", false)? {
            files.write("gpg_sign_opt", b"-S\n")?;
        }
        if autostash {
            create_autostash(repo, policy, AutostashFile::Rebase)?;
        }
        Ok(())
    })();
    if let Err(error) = prepared {
        if files.read("autostash")?.is_none() {
            return Err(crate::worktrees::with_rollback(error, files.remove_all()));
        }
        return Err(error);
    }
    write_worktree_ref(repo, policy, WorktreeRef::OrigHead, original)?;
    // NGG-4248 F5: a refused start checkout must leave no rebase state behind
    // (git leaves none either), so a later abort cannot discard edits made
    // after the refusal instead of reporting "no rebase in progress".
    if let Err(error) =
        tree_switch::switch_tree(repo, policy, Some(original), request.onto, IgnoredFiles::Keep)
    {
        return Err(crate::worktrees::with_rollback(
            error,
            finish_cleanup(repo, policy, DIRECTORY, AutostashFile::Rebase),
        ));
    }
    let action = request.action.to_owned();
    let session = Session { repo, policy, files, action, written: RefCell::default() };
    session
        .detach(request.onto, &format!("{} (start): checkout {}", request.action, request.onto))?;
    hook(
        repo,
        policy,
        HookName::PostCheckout,
        vec![original.to_string().into(), request.onto.to_string().into(), "1".into()],
        None,
        false,
    )?;
    drop(session);
    change.complete();
    drive(repo, policy, request.action)
}

pub(crate) fn resume(
    repo: &mut Repository,
    policy: GitEnvironmentPolicy,
    skip: bool,
    action: &str,
) -> Result<(), Error> {
    let change = OpenChange::begin(OPERATION)?;
    for (directory, from) in
        [(DIRECTORY, AutostashFile::Rebase), (APPLY_DIRECTORY, AutostashFile::ApplyRebase)]
    {
        if StateDirectory::open(repo, directory).read(FINISHED_MARKER)?.is_some() {
            finish_cleanup(repo, policy, directory, from)?;
            change.complete();
            return Ok(());
        }
    }
    if StateDirectory::open(repo, APPLY_DIRECTORY).exists() {
        import_apply_session(repo, policy)?;
    }
    let files = StateDirectory::open(repo, DIRECTORY);
    if !files.exists() {
        return Err(failure("no paused rebase"));
    }
    {
        let session =
            Session { repo, policy, files, action: action.to_owned(), written: RefCell::default() };
        session.recover_checkout()?;
        if skip {
            reset_hard(repo, policy, head(repo)?, tree_switch::AssumedUnchanged::Restore)?;
            session.clear_stop()?;
        } else {
            session.with_options(|| session.complete_stop())?;
        }
    }
    change.complete();
    drive(repo, policy, action)
}

pub(crate) fn abort(
    repo: &mut Repository,
    policy: GitEnvironmentPolicy,
    action: &str,
) -> Result<(), Error> {
    let directory =
        if StateDirectory::open(repo, DIRECTORY).exists() { DIRECTORY } else { APPLY_DIRECTORY };
    let files = StateDirectory::open(repo, directory);
    let original = read_oid(&files, "orig-head")?;
    let name = read_text(&files, "head-name")?;
    let from =
        if directory == DIRECTORY { AutostashFile::Rebase } else { AutostashFile::ApplyRebase };
    if files.read(FINISHED_MARKER)?.is_some() {
        if head(repo)? != original {
            return Err(failure(ALREADY_FINISHED));
        }
        return finish_cleanup(repo, policy, directory, from);
    }
    if head_name(repo)? == name && head(repo)? == original && files.read("autostash")?.is_none() {
        // NGG-4248 review C L5: a failed exec can dirty the tree before any
        // commit moves HEAD; discard it the same way the general abort path
        // below does, instead of refusing the abort over it.
        let change = OpenChange::begin(OPERATION)?;
        reset_hard(repo, policy, original, tree_switch::AssumedUnchanged::Restore)?;
        files.remove_all()?;
        remove_branch_state(repo, policy)?;
        remove_worktree_ref(repo, policy, WorktreeRef::RebaseHead)?;
        change.complete();
        return Ok(());
    }
    if name != DETACHED && name != HEAD {
        if !name.starts_with("refs/heads/") || !Reference::is_valid_name(&name) {
            return Err(failure("invalid original rebase branch"));
        }
        if repo.refname_to_id(&name).map_err(git_failure)? != original {
            return Err(failure("original branch moved during rebase; abort retained the session"));
        }
    }
    let change = OpenChange::begin(OPERATION)?;
    reset_hard(repo, policy, original, tree_switch::AssumedUnchanged::Restore)?;
    let session =
        Session { repo, policy, files, action: action.to_owned(), written: RefCell::default() };
    session.restore_head(
        original,
        &name,
        &format!("{action} (abort): returning to {name}"),
        false,
    )?;
    session.cleanup_labels()?;
    remove_worktree_ref(repo, policy, WorktreeRef::RebaseHead)?;
    remove_branch_state(session.repo, policy)?;
    session.files.write(FINISHED_MARKER, b"")?;
    drop(session);
    finish_cleanup(repo, policy, directory, from)?;
    change.complete();
    Ok(())
}

fn import_apply_session(repo: &Repository, policy: GitEnvironmentPolicy) -> Result<(), Error> {
    let source = StateDirectory::open(repo, APPLY_DIRECTORY);
    let target = StateDirectory::open(repo, DIRECTORY);
    if target.exists() {
        // A crash between finishing this import and removing the source can
        // leave both directories; if the target is fully written, finish the
        // removal instead of refusing forever. See NGG-4248.
        let stopped = target.read("stopped-sha")?;
        let ref_target = worktree_ref_target(repo, WorktreeRef::RebaseHead)?;
        let finished = match (target.read(APPLY_ORIGIN)?, stopped, ref_target) {
            (Some(_), Some(stopped), Some(head)) => parse_oid(&stopped)? == head,
            _ => false,
        };
        if !finished {
            return Err(failure("both rebase backends have state; retain both for recovery"));
        }
        return source.remove_all();
    }
    if source.read("rebasing")?.is_none() {
        return Err(failure("the active mail application is not a rebase"));
    }
    if let Some(value) = source.read(APPLY_OPTIONS)?
        && !value.trim_ascii().is_empty()
    {
        return Err(unsupported(APPLY_OPTIONS));
    }
    let signoff = source.read(APPLY_SIGN)?.is_some_and(|value| value.trim_ascii() == b"t");
    let next: usize =
        read_text(&source, "next")?.parse().map_err(|_| failure("invalid apply step"))?;
    let last: usize =
        read_text(&source, "last")?.parse().map_err(|_| failure("invalid apply end"))?;
    if next == 0 || last < next {
        return Err(failure("invalid apply progress"));
    }
    let original = read_oid(&source, "orig-head")?;
    repo.find_commit(original).map_err(git_failure)?;
    let name = read_text(&source, "head-name")?;
    let onto = read_oid(&source, "onto")?;
    repo.find_commit(onto).map_err(git_failure)?;
    let mut commits = Vec::new();
    for number in next..=last {
        let patch = required(&source, &format!("{number:04}"))?;
        let first =
            patch.split(|byte| *byte == b'\n').next().ok_or_else(|| failure("empty mail patch"))?;
        let text = std::str::from_utf8(first).map_err(|error| failure(&error.to_string()))?;
        let revision = text
            .strip_prefix("From ")
            .and_then(|line| line.split_whitespace().next())
            .ok_or_else(|| failure("mail patch has no original commit"))?;
        let oid = parse_oid(revision.as_bytes())?;
        repo.find_commit(oid).map_err(git_failure)?;
        commits.push(oid);
    }
    let current = *commits.first().ok_or_else(|| failure("empty apply range"))?;
    let current_commit = repo.find_commit(current).map_err(git_failure)?;
    let current_line = crate::sequencer::pick_todo_line(&current_commit)?;
    let mut todo = String::new();
    for oid in commits.iter().skip(1) {
        let commit = repo.find_commit(*oid).map_err(git_failure)?;
        todo.push_str(&crate::sequencer::pick_todo_line(&commit)?);
    }
    target.create()?;
    for (name, value) in [
        ("head-name", format!("{name}\n")),
        ("orig-head", format!("{original}\n")),
        ("onto", format!("{onto}\n")),
        ("msgnum", "1\n".to_owned()),
        ("end", format!("{}\n", commits.len())),
        (DONE, current_line.clone()),
    ] {
        target.write(name, value.as_bytes())?;
    }
    target.write(TODO, todo.as_bytes())?;
    target.write("git-rebase-todo.backup", format!("{current_line}{todo}").as_bytes())?;
    target.write("interactive", b"")?;
    target.write("stopped-sha", format!("{current}\n").as_bytes())?;
    let message = required(&source, "final-commit")?;
    target.write("message", &message)?;
    target.write("author-script", &required(&source, "author-script")?)?;
    target.write("drop_redundant_commits", b"")?;
    for (from, to) in [
        ("autostash", "autostash"),
        ("rewritten", "rewritten-list"),
        ("gpg_sign_opt", "gpg_sign_opt"),
    ] {
        if let Some(value) = source.read(from)? {
            target.write(to, &value)?;
        }
    }
    if signoff {
        target.write(SIGNOFF, b"--signoff\n")?;
    }
    target.write(APPLY_ORIGIN, b"")?;
    write_worktree_ref(repo, policy, WorktreeRef::RebaseHead, current)?;
    source.remove_all()
}

fn drive(repo: &mut Repository, policy: GitEnvironmentPolicy, action: &str) -> Result<(), Error> {
    let started = Instant::now();
    let budget = programs::PROCESS_LIMIT.with(|limit| limit.get());
    loop {
        if let Some(budget) = budget
            && started.elapsed() >= budget
        {
            return Err(Error::OperationTimedOut { operation: OPERATION, budget });
        }
        let session = Session {
            repo,
            policy,
            files: StateDirectory::open(repo, DIRECTORY),
            action: action.to_owned(),
            written: RefCell::default(),
        };
        if session.files.read(FINISHED_MARKER)?.is_some() {
            drop(session);
            return finish_cleanup(repo, policy, DIRECTORY, AutostashFile::Rebase);
        }
        let bytes = required(&session.files, TODO)?;
        let lines = todo::parse(&bytes, &todo_comment(session.repo, &bytes)?)?;
        let change = OpenChange::begin(OPERATION)?;
        let Some(line) = lines.first() else {
            let unmoved = session.finish()?;
            session.files.write(FINISHED_MARKER, b"")?;
            drop(session);
            finish_cleanup(repo, policy, DIRECTORY, AutostashFile::Rebase)?;
            change.complete();
            if !unmoved.is_empty() {
                return Err(failure(&format!("{UNMOVED_REFS}: {}", unmoved.join(", "))));
            }
            return Ok(());
        };
        let pause = session.with_options(|| session.execute(line))?;
        // NGG-4248 review C M1: re-read the todo after the step, so an exec
        // script or hook that appended to it is not overwritten by the
        // bytes read before the step ran.
        let refreshed = required(&session.files, TODO)?;
        let remaining = refreshed
            .strip_prefix(line.raw.as_slice())
            .ok_or_else(|| failure(TODO_CHANGED_DURING_STEP))?;
        session.consume(line, remaining)?;
        if pause {
            session.files.remove_file(HEAD_BEFORE)?;
            change.complete();
            return Ok(());
        }
        change.complete();
    }
}

pub(crate) enum RebaseStrategy {
    Merge(MergeOptions),
    Ours,
}

impl Session<'_> {
    fn rebase_strategy(&self) -> Result<RebaseStrategy, Error> {
        let strategy = match self.files.read("strategy")? {
            Some(bytes) => std::str::from_utf8(&bytes)
                .map_err(|error| failure(&error.to_string()))?
                .trim()
                .to_owned(),
            None => String::new(),
        };
        if strategy == "ours" {
            return Ok(RebaseStrategy::Ours);
        }
        if !strategy.is_empty() && !matches!(strategy.as_str(), "ort" | "recursive" | "resolve") {
            return Err(failure(&format!(
                "unsupported rebase strategy: {strategy}; session retained"
            )));
        }
        let options = match self.files.read("strategy_opts")? {
            Some(bytes) => crate::merge_options::parse_strategy_options(&bytes)?,
            None => MergeOptions::default(),
        };
        Ok(RebaseStrategy::Merge(options))
    }

    fn merge_options(&self) -> Result<MergeOptions, Error> {
        match self.rebase_strategy()? {
            RebaseStrategy::Merge(options) => Ok(options),
            RebaseStrategy::Ours => Ok(MergeOptions::default()),
        }
    }

    fn with_options<T>(&self, run: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
        self.rebase_strategy()?;
        let Some(signing) = self.files.read("gpg_sign_opt")? else { return run() };
        let signing =
            std::str::from_utf8(&signing).map_err(|error| failure(&error.to_string()))?.trim_end();
        let key =
            signing.strip_prefix("-S").ok_or_else(|| failure("invalid rebase signing option"))?;
        let previous = self.repo.config().map_err(git_failure)?;
        let mut contents = config_contents(&previous)?;
        contents.push_str("[commit]\ngpgSign = true\n");
        if !key.is_empty() {
            contents.push_str(&format!("[user]\nsigningKey = \"{}\"\n", config_escape(key)));
        }
        let mut configured = Config::new().map_err(git_failure)?;
        configured
            .add_buffer_with_repo(&contents, ConfigLevel::App, Some(self.repo))
            .map_err(git_failure)?;
        self.repo.set_config(&configured).map_err(git_failure)?;
        let outcome = run();
        self.repo.set_config(&previous).map_err(git_failure)?;
        outcome
    }

    fn has_option(&self, name: &str) -> Result<bool, Error> {
        Ok(self.files.read(name)?.is_some())
    }

    fn take_message(&self, commit: Oid) -> Result<Option<Vec<u8>>, Error> {
        let Some(held) = self.files.read(HELD_MESSAGE)? else { return Ok(None) };
        let Some(message) = held.strip_prefix(format!("{commit}\n").as_bytes()) else {
            return Ok(None);
        };
        let message = message.to_vec();
        self.files.remove_file(HELD_MESSAGE)?;
        Ok(Some(message))
    }

    fn signed_written(&self, step: &Command, message: Vec<u8>) -> Result<Vec<u8>, Error> {
        match step {
            Command::Fixup { .. } => Ok(message),
            _ => self.signed_off(message),
        }
    }

    fn rewrites_every_commit(&self) -> Result<bool, Error> {
        if self.written.borrow().is_some() {
            return Ok(true);
        }
        for name in FORCING_OPTIONS {
            if self.has_option(name)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn signed_off(&self, message: Vec<u8>) -> Result<Vec<u8>, Error> {
        if !self.has_option(SIGNOFF)? {
            return Ok(message);
        }
        append_signoff(self.repo, self.policy, message)
    }

    fn recover_checkout(&self) -> Result<(), Error> {
        let current_name = head_name(self.repo)?;
        let name = read_text(&self.files, "head-name")?;
        if current_name == DETACHED || current_name != name {
            return Ok(());
        }
        let original = read_oid(&self.files, "orig-head")?;
        let current = head(self.repo)?;
        let todo = required(&self.files, TODO)?;
        let progressed = self.files.read(DONE)?.is_some_and(|done| !done.is_empty());
        if todo.is_empty() && (progressed || current != original) {
            return Ok(());
        }
        if progressed || current != original {
            return Err(failure("HEAD moved before the rebase checkout completed"));
        }
        let onto = read_oid(&self.files, "onto")?;
        tree_switch::switch_tree(self.repo, self.policy, Some(original), onto, IgnoredFiles::Keep)?;
        self.detach(onto, &format!("{} (start): checkout {onto}", self.action))
    }

    fn execute(&self, line: &Line) -> Result<bool, Error> {
        match &line.command {
            Some(command) => self.perform(line, command),
            None => Ok(false),
        }
    }

    fn perform(&self, line: &Line, command: &Command) -> Result<bool, Error> {
        match command {
            Command::Pick(revision) | Command::Edit(revision) => {
                let oid = resolve(self.repo, revision)?;
                self.pick(oid)?;
                if matches!(command, Command::Edit(_)) {
                    self.prepare_stop(oid)?;
                    self.files.write("amend", format!("{}\n", head(self.repo)?).as_bytes())?;
                    return Ok(true);
                }
            }
            Command::Squash(revision) => self.fold(resolve(self.repo, revision)?, true, false)?,
            Command::Fixup { revision, replace_message } => {
                self.fold(resolve(self.repo, revision)?, false, *replace_message)?
            }
            Command::Drop | Command::Noop => {}
            Command::Edited(step) => {
                let commit = step_commit(self.repo, step)?;
                let Some(message) = self.take_message(commit)? else {
                    return Err(failure(REBASE_MESSAGE_REQUIRED));
                };
                *self.written.borrow_mut() = Some(self.signed_written(step, message)?);
                let stopped = self.perform(line, step);
                self.written.borrow_mut().take();
                return stopped;
            }
            Command::Exec(script) => {
                if let Err(error) = self.exec(script) {
                    if self.files.read("reschedule-failed-exec")?.is_none() {
                        let bytes = required(&self.files, TODO)?;
                        let remaining = bytes
                            .strip_prefix(line.raw.as_slice())
                            .ok_or_else(|| failure(TODO_CHANGED_DURING_STEP))?;
                        self.consume(line, remaining)?;
                    }
                    return Err(error);
                }
            }
            Command::Break => return Ok(true),
            Command::Label(label) => self.label(label)?,
            Command::Reset(label) => {
                let target = self.resolve_label(label)?;
                // NGG-4248 F2: a sequencer reset moves HEAD within the same
                // rebase, unlike --abort/--skip returning to the caller; keep
                // assume-unchanged edits the way git does for this step.
                reset_hard(self.repo, self.policy, target, tree_switch::AssumedUnchanged::Keep)?;
                self.detach(target, &format!("{} (reset): '{label}'", self.action))?;
            }
            Command::UpdateRef(name) => self.update_ref(name)?,
            Command::Merge { original, heads, subject } => {
                self.merge(original.as_deref(), heads, subject.as_deref())?
            }
        }
        Ok(false)
    }

    fn pick(&self, oid: Oid) -> Result<(), Error> {
        let current = head(self.repo)?;
        if self.was_rewritten(oid, current)? {
            return Ok(());
        }
        let original = self.repo.find_commit(oid).map_err(git_failure)?;
        if matches!(self.rebase_strategy()?, RebaseStrategy::Ours) {
            return self.recreate(&original);
        }
        let fast_forward = original.parent_count() == 1
            && original.parent_id(0).map_err(git_failure)? == current
            && self.files.read("gpg_sign_opt")?.is_none()
            && !self.rewrites_every_commit()?;
        if fast_forward {
            return self.fast_forward(current, oid);
        }
        if original.parent_count() == 0 {
            let empty = self
                .repo
                .treebuilder(None)
                .and_then(|builder| builder.write())
                .map_err(git_failure)?;
            let request = MergeRequest {
                base: MergeBase::Tree { tree: empty, label: Vec::new() },
                ours: MergeSide {
                    tree: self.repo.find_commit(current).map_err(git_failure)?.tree_id(),
                    label: HEAD.into(),
                },
                theirs: MergeSide { tree: original.tree_id(), label: oid.to_string().into() },
                options: self.merge_options()?,
            };
            let merged = merge_trees(self.repo, self.policy, &request, &|| Ok(()))?;
            // NGG-4248: stop state before the worktree gets conflict markers.
            if !merged.conflicts.is_empty() {
                self.prepare_stop(oid)?;
            }
            apply_merge(self.repo, self.policy, current, &merged, IgnoredFiles::Keep)?;
            if !merged.conflicts.is_empty() {
                self.pass_step()?;
                return Err(conflict(self.repo, oid, merged.staged_conflict_paths())?);
            }
            return self.recreate(&original);
        }
        let empty = original.parent_count() > 0
            && original.tree_id() == original.parent(0).map_err(git_failure)?.tree_id();
        if empty {
            return self.recreate(&original);
        }
        let reflog = format!("{} (pick)", self.action);
        let result = run_step(
            self.repo,
            self.policy,
            oid,
            StepOptions {
                action: StepAction::Pick { mainline: None },
                commit: false,
                drop_empty: true,
                allow_empty: false,
                allow_fast_forward: true,
                record_origin: false,
                signoff: self.has_option(SIGNOFF)?,
                reflog: &reflog,
                merge_options: self.merge_options()?,
                gpg_sign: None,
                allow_rerere_auto: false,
                message_cleanup: CleanUp::Whitespace,
                allow_empty_message: false,
            },
            &|| Ok(()),
            &|oid| self.prepare_stop(oid),
        )?;
        remove_worktree_ref(self.repo, self.policy, WorktreeRef::CherryPickHead)?;
        if !matches!(result, StepResult::Conflict { .. }) && self.parents_on(current)?.is_empty() {
            return self.recreate(&original);
        }
        match result {
            StepResult::Committed(new) => self.rewritten(oid, new)?,
            StepResult::Skipped => return self.recreate(&original),
            StepResult::Empty { .. } if self.files.read("keep_redundant_commits")?.is_some() => {
                return self.recreate(&original);
            }
            StepResult::Empty { oid } => {
                if self.files.read("drop_redundant_commits")?.is_none() {
                    self.prepare_stop(oid)?;
                    self.pass_step()?;
                    return Err(failure(&format!("{oid} {BECAME_EMPTY}")));
                }
                self.rewritten(oid, current)?;
            }
            StepResult::Conflict { oid, paths } => {
                // NGG-4248: stop state is already written, before the
                // worktree merge, by run_step's on_stop_known callback.
                self.pass_step()?;
                return Err(conflict(self.repo, oid, paths)?);
            }
        }
        self.clear_pick_stop()
    }

    fn fast_forward(&self, current: Oid, oid: Oid) -> Result<(), Error> {
        tree_switch::switch_tree(self.repo, self.policy, Some(current), oid, IgnoredFiles::Keep)?;
        self.detach(oid, &format!("{}: fast-forward", self.action))?;
        self.rewritten(oid, oid)?;
        self.clear_pick_stop()
    }

    fn recreate(&self, original: &git2::Commit<'_>) -> Result<(), Error> {
        let new = self.commit_step(
            original.id(),
            self.signed_off(replay_message(self.repo, original)?)?,
            Some(messages::replay_author(self.repo, original)?),
            self.parents_on(head(self.repo)?)?,
            "pick",
        )?;
        self.rewritten(original.id(), new)?;
        self.clear_pick_stop()
    }

    fn parents_on(&self, current: Oid) -> Result<Vec<Oid>, Error> {
        let root = self.files.read("squash-onto")?.map(|bytes| parse_oid(&bytes)).transpose()?;
        Ok(if root == Some(current) { Vec::new() } else { vec![current] })
    }

    fn pass_step(&self) -> Result<(), Error> {
        let bytes = required(&self.files, TODO)?;
        let lines = todo::parse(&bytes, &todo_comment(self.repo, &bytes)?)?;
        let line = lines.first().ok_or_else(|| failure("missing stopped instruction"))?;
        self.consume(line, &bytes[line.raw.len()..])?;
        self.files.remove_file(HEAD_BEFORE)
    }

    fn prepare_stop(&self, oid: Oid) -> Result<(), Error> {
        self.files.write(HEAD_BEFORE, format!("{}\n", head(self.repo)?).as_bytes())?;
        let commit = self.repo.find_commit(oid).map_err(git_failure)?;
        self.files.write("stopped-sha", format!("{oid}\n").as_bytes())?;
        let message = self.signed_off(replay_message(self.repo, &commit)?)?;
        self.files.write("message", &ensure_blank_line(&message))?;
        let tree = commit.tree().map_err(git_failure)?;
        let parent = if commit.parent_count() == 0 {
            None
        } else {
            Some(commit.parent(0).and_then(|parent| parent.tree()).map_err(git_failure)?)
        };
        let hex_length =
            u16::try_from(oid.to_string().len()).map_err(|_| failure("object id is too long"))?;
        let mut options = DiffOptions::new();
        options.id_abbrev(hex_length);
        let mut diff = self
            .repo
            .diff_tree_to_tree(parent.as_ref(), Some(&tree), Some(&mut options))
            .map_err(git_failure)?;
        diff.find_similar(None).map_err(git_failure)?;
        let mut patch = Vec::new();
        diff.print(DiffFormat::Patch, |_, _, line| {
            if matches!(line.origin(), '+' | '-' | ' ') {
                patch.push(line.origin() as u8);
            }
            patch.extend_from_slice(line.content());
            true
        })
        .map_err(git_failure)?;
        self.files.write("patch", &patch)?;
        self.write_author(&messages::replay_author(self.repo, &commit)?)?;
        write_worktree_ref(self.repo, self.policy, WorktreeRef::RebaseHead, oid)
    }

    fn write_author(&self, author: &RawIdentity) -> Result<(), Error> {
        let mut script = Vec::new();
        for (name, value) in [
            ("GIT_AUTHOR_NAME", author.name.clone()),
            ("GIT_AUTHOR_EMAIL", author.email.clone()),
            (
                "GIT_AUTHOR_DATE",
                format!("@{} {}", author.seconds, String::from_utf8_lossy(&author.offset))
                    .into_bytes(),
            ),
        ] {
            script.extend_from_slice(name.as_bytes());
            script.push(b'=');
            script.extend_from_slice(&quote_shell(&value));
            script.push(b'\n');
        }
        self.files.write("author-script", &script)
    }

    fn complete_stop(&self) -> Result<(), Error> {
        let Some(bytes) = self.files.read("stopped-sha")? else {
            return require_clean(self.repo, self.policy);
        };
        let original = stopped_commit(self.repo, &bytes)?;
        let current = head(self.repo)?;
        let index = tree_switch::index_of_present_files(self.repo)?;
        if index.has_conflicts() {
            let paths = index
                .conflicts()
                .map_err(git_failure)?
                .map(|entry| {
                    let entry = entry.map_err(git_failure)?;
                    entry
                        .our
                        .or(entry.their)
                        .or(entry.ancestor)
                        .map(|entry| entry.path)
                        .ok_or_else(|| failure("conflict has no path"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            return Err(conflict(self.repo, original, paths)?);
        }
        let mut unstaged_options = git2::DiffOptions::new();
        unstaged_options.ignore_submodules(true);
        if worktree_differs(self.repo, self.policy, OPERATION, Some(&index), &mut unstaged_options)?
        {
            return Err(failure("rebase cannot continue: you have unstaged changes"));
        }
        let staged = self.staged_change(&index)?;
        let merge = MergeState::read(self.repo)?;
        let head_before =
            self.files.read(HEAD_BEFORE)?.map(|value| parse_oid(&value)).transpose()?;
        // NGG-4248 review C H1: a merge step can write state before the
        // worktree is switched; redo it when nothing landed since, rather
        // than committing HEAD's own tree as a false merge of the side.
        if merge.is_some() && !staged && head_before == Some(current) {
            return self.clear_stop();
        }
        let amend = self.files.read("amend")?.map(|value| parse_oid(&value)).transpose()?;
        // NGG-4248 review C M2: an external merge started during an edit
        // stop must not be silently folded into the edited commit, which
        // would drop the merge's second parent without notice.
        if amend == Some(current) && merge.is_some() {
            return Err(failure(AMEND_DURING_MERGE));
        }
        let changed = merge.is_some() || staged;
        if !changed && amend.is_none() && head_before == Some(current) {
            let todo_bytes = required(&self.files, TODO)?;
            let todo = todo::parse(&todo_bytes, &todo_comment(self.repo, &todo_bytes)?)?;
            if let Some(Line {
                command: Some(Command::Pick(revision) | Command::Edit(revision)),
                ..
            }) = todo.first()
                && resolve(self.repo, revision)? == original
            {
                return self.clear_stop();
            }
        }
        // NGG-4248 review C L3: HEAD moved past the recorded stop through
        // the user's own commit; do not restamp more staged work with the
        // stale saved message and author.
        if changed && amend.is_some() && amend != Some(current) && merge.is_none() {
            return Err(failure(STAGED_AFTER_OWN_COMMIT));
        }
        let new = if changed {
            if let Some(Command::Edited(step)) = last_done(self.repo, &self.files)? {
                let Some(message) = self.take_message(original)? else {
                    return Err(failure(REBASE_MESSAGE_REQUIRED));
                };
                *self.written.borrow_mut() = Some(self.signed_written(&step, message)?);
            }
            let message = required(&self.files, "message")?;
            let author = self.saved_author(original)?;
            let parents = if amend == Some(current) {
                self.repo.find_commit(current).map_err(git_failure)?.parent_ids().collect()
            } else if let Some(state) = merge {
                let mut parents = vec![current];
                parents.extend(state.heads);
                parents
            } else {
                self.parents_on(current)?
            };
            let clean_up = self.continuation_cleanup_mode()?;
            if self.files.read(APPLY_ORIGIN)?.is_some() {
                self.commit(message, Some(author), parents, "pick", clean_up)?
            } else {
                // git writes this one commit in a process of its own, and only
                // its hooks see these variables. See NGG-4248.
                let action = format!("{} (continue)", self.action).into();
                let _author = commit_hook_environment(&author, None);
                let _action = HookEnvironment::add([(GIT_REFLOG_ACTION_ENV, action)]);
                self.commit(message, Some(author), parents, "continue", clean_up)?
            }
        } else {
            current
        };
        self.written.borrow_mut().take();
        self.rewritten(original, new)?;
        self.flush_pending(new)?;
        self.clear_stop()
    }

    fn staged_change(&self, index: &Index) -> Result<bool, Error> {
        let tree = self.repo.head().and_then(|head| head.peel_to_tree()).map_err(git_failure)?;
        let diff =
            self.repo.diff_tree_to_index(Some(&tree), Some(index), None).map_err(git_failure)?;
        Ok(diff.deltas().next().is_some())
    }

    fn flush_pending(&self, new: Oid) -> Result<(), Error> {
        if let Some(bytes) = self.files.read("rewritten-pending")? {
            let text = std::str::from_utf8(&bytes).map_err(|error| failure(&error.to_string()))?;
            for old in text.lines() {
                self.rewritten(parse_oid(old.as_bytes())?, new)?;
            }
            self.files.remove_file("rewritten-pending")?;
        }
        Ok(())
    }

    fn saved_author(&self, original: Oid) -> Result<RawIdentity, Error> {
        let commit = self.repo.find_commit(original).map_err(git_failure)?;
        let mut author = messages::replay_author(self.repo, &commit)?;
        if let Some(script) = self.files.read("author-script")? {
            let encoding = messages::target_commit_encoding(self.repo)?;
            let text = crate::log_text::decode_bytes(&script, encoding.as_deref());
            let encoded =
                |value: &str| messages::encode_for_commit(self.repo, value.as_bytes().to_vec());
            for line in text.lines() {
                let (name, value) =
                    line.split_once('=').ok_or_else(|| failure("invalid author-script"))?;
                let words =
                    unquote_shell(value).ok_or_else(|| failure("invalid author-script quoting"))?;
                let [value] = words.as_slice() else {
                    return Err(failure("invalid author-script value"));
                };
                match name {
                    "GIT_AUTHOR_NAME" => author.name = encoded(value)?,
                    "GIT_AUTHOR_EMAIL" => author.email = encoded(value)?,
                    "GIT_AUTHOR_DATE" => set_date(&mut author, value)?,
                    _ => return Err(failure("unknown author-script assignment")),
                }
            }
        }
        Ok(author)
    }

    fn fold(&self, oid: Oid, squash: bool, replace_message: bool) -> Result<(), Error> {
        let current = head(self.repo)?;
        // NGG-4248 review C L4: mirrors pick()'s own guard so a crash after
        // the squash/fixup commit but before consume() does not fold the
        // same commit's message in twice on retry.
        if self.was_rewritten(oid, current)? {
            return Ok(());
        }
        let previous = self.repo.find_commit(current).map_err(git_failure)?;
        let commit = self.repo.find_commit(oid).map_err(git_failure)?;
        let mut message = replay_message(self.repo, &previous)?;
        if squash {
            message.extend_from_slice(b"\n");
            message.extend_from_slice(&replay_message(self.repo, &commit)?);
        }
        if replace_message {
            message = replay_message(self.repo, &commit)?;
        }
        self.prepare_stop(oid)?;
        let author = messages::replay_author(self.repo, &previous)?;
        self.write_author(&author)?;
        self.files.write("message", &ensure_blank_line(&message))?;
        self.files.write("amend", format!("{current}\n").as_bytes())?;
        let reflog = format!("{} ({})", self.action, if squash { "squash" } else { "fixup" });
        let result = run_step(
            self.repo,
            self.policy,
            oid,
            StepOptions {
                action: StepAction::Pick { mainline: None },
                commit: false,
                drop_empty: false,
                allow_empty: false,
                allow_fast_forward: false,
                record_origin: false,
                signoff: false,
                reflog: &reflog,
                merge_options: self.merge_options()?,
                gpg_sign: None,
                allow_rerere_auto: false,
                message_cleanup: CleanUp::Whitespace,
                allow_empty_message: false,
            },
            &|| Ok(()),
            // NGG-4248: fold already wrote stop state above, unconditionally.
            &no_stop,
        )?;
        remove_worktree_ref(self.repo, self.policy, WorktreeRef::CherryPickHead)?;
        if let StepResult::Conflict { oid, paths } = result {
            self.pass_step()?;
            return Err(conflict(self.repo, oid, paths)?);
        }
        let new = self.commit_step(
            oid,
            message,
            Some(author),
            previous.parent_ids().collect(),
            if squash { "squash" } else { "fixup" },
        )?;
        self.rewritten(current, new)?;
        self.rewritten(oid, new)?;
        // squash always leaves REBASE_HEAD set, the same as edit, because it
        // always opens the combined message for editing; fixup never does.
        if squash { self.clear_stop() } else { self.clear_pick_stop() }
    }

    fn commit_step(
        &self,
        oid: Oid,
        message: Vec<u8>,
        author: Option<RawIdentity>,
        parents: Vec<Oid>,
        step: &str,
    ) -> Result<Oid, Error> {
        let error = match self.commit(message, author, parents, step, CleanUp::Verbatim) {
            Ok(new) => return Ok(new),
            Err(error) => error,
        };
        Err(crate::worktrees::with_rollback(error, self.stop_uncommitted(oid)))
    }

    fn stop_uncommitted(&self, oid: Oid) -> Result<(), Error> {
        let index = self.repo.index().map_err(git_failure)?;
        if MergeState::read(self.repo)?.is_none() && !self.staged_change(&index)? {
            return Ok(());
        }
        if self.files.read("stopped-sha")?.is_none() {
            self.prepare_stop(oid)?;
        }
        self.pass_step()
    }

    fn commit(
        &self,
        message: Vec<u8>,
        author: Option<RawIdentity>,
        parents: Vec<Oid>,
        step: &str,
        clean_up: CleanUp,
    ) -> Result<Oid, Error> {
        let written = self.written.borrow().clone();
        let verify_message = written.is_some();
        let (message, clean_up) = match written {
            Some(written) => (written, CleanUp::Whitespace),
            None => (message, clean_up),
        };
        let mut reflog = format!("{} ({step}): ", self.action).into_bytes();
        reflog.extend_from_slice(&crate::commit_message::reflog_subject(&message));
        let ignore_date = self.has_option(IGNORE_DATE)?;
        let dated_alike = self.has_option(COMMITTER_DATE_IS_AUTHOR_DATE)?;
        let mut author = match author {
            None if ignore_date || dated_alike => {
                Some(identity(self.repo, self.policy, true, None)?)
            }
            author => author,
        };
        if ignore_date && let Some(author) = author.as_mut() {
            let clock = Signature::now(CLOCK_ONLY, CLOCK_ONLY).map_err(git_failure)?;
            let now = RawIdentity::from_signature(&clock);
            author.seconds = now.seconds;
            author.offset = now.offset;
        }
        let committer_date = author.as_ref().filter(|_| dated_alike).map(|author| {
            format!("@{} {}", author.seconds, String::from_utf8_lossy(&author.offset))
        });
        let result = commit_index(
            self.repo,
            self.policy,
            CommitRequestDraft {
                kind: CommitKind::Replay,
                parents,
                author,
                committer: None,
                committer_date: committer_date.as_deref(),
                message,
                clean_up,
                hooks: HookPolicy {
                    pre: None,
                    prepare: Some(PrepareSource::Message),
                    commit_msg: verify_message,
                    post_commit: true,
                },
                allow_empty: true,
                allow_empty_message: false,
                reflog,
                extra_headers: Vec::new(),
            },
        )?;
        Ok(result.oid)
    }

    fn continuation_cleanup_mode(&self) -> Result<CleanUp, Error> {
        let config = self.repo.config().map_err(git_failure)?;
        match config_string(&config, "commit.cleanup")?.as_deref() {
            None | Some("default") => Ok(CleanUp::Strip),
            Some("whitespace") => Ok(CleanUp::Whitespace),
            Some("strip") => Ok(CleanUp::Strip),
            Some("verbatim") => Ok(CleanUp::Verbatim),
            Some("scissors") => Ok(CleanUp::Scissors),
            Some(_) => Err(failure("invalid commit.cleanup value")),
        }
    }

    fn exec(&self, script: &str) -> Result<(), Error> {
        let directory =
            self.repo.workdir().ok_or_else(|| failure("rebase exec needs a worktree"))?;
        let output = programs::run(
            self.repo,
            self.policy,
            Program {
                role: ProgramRole::RebaseExec,
                configured_by: TODO.to_owned(),
                invocation: Invocation::Direct {
                    program: std::ffi::OsStr::new("sh"),
                    arguments: vec!["-c".into(), script.into()],
                },
                directory,
                environment: vec![("GIT_EDITOR", "true".into())],
                input: None,
                limits: ProgramLimits { stdout: OUTPUT_LIMIT, stderr: OUTPUT_LIMIT, time: None },
                force_index_file: false,
                merge_stdout_into_stderr: false,
            },
            None,
        )?;
        if !output.status.success() {
            return Err(failure(&format!(
                "rebase exec failed: {}",
                String::from_utf8_lossy(&output.stderr)
            )));
        }
        self.repo.index().and_then(|mut index| index.read(true)).map_err(git_failure)?;
        require_clean(self.repo, self.policy)
    }

    fn label(&self, label: &str) -> Result<(), Error> {
        let name = label_name(label)?;
        let mut labels = Vec::new();
        if let Some(previous) = self.files.read("refs-to-delete")? {
            labels.extend(previous);
        }
        labels.extend_from_slice(format!("{name}\n").as_bytes());
        self.files.write("refs-to-delete", &labels)?;
        let mut update = transaction(self.repo, self.policy, OPERATION)?;
        update.lock_ref(&name)?;
        update.set_target(&name, head(self.repo)?, None, format!("rebase (label): {label}"))?;
        update.finish()
    }

    fn resolve_label(&self, label: &str) -> Result<Oid, Error> {
        if label == plan::NEW_ROOT {
            if let Some(bytes) = self.files.read("squash-onto")? {
                return parse_oid(&bytes);
            }
            let tree = self
                .repo
                .treebuilder(None)
                .and_then(|builder| builder.write())
                .map_err(git_failure)?;
            let who = identity(self.repo, self.policy, false, None)?;
            let oid = write_commit_object(
                self.repo,
                self.policy,
                &CommitDraft {
                    tree,
                    parents: Vec::new(),
                    author: who.clone(),
                    committer: who,
                    message: b"GitVane rebase root\n".to_vec(),
                    encoding: None,
                    extra_headers: Vec::new(),
                    sign: false,
                },
                None,
            )?;
            self.files.write("squash-onto", format!("{oid}\n").as_bytes())?;
            return Ok(oid);
        }
        let name = label_name(label)?;
        match self.repo.refname_to_id(&name) {
            Ok(oid) => Ok(oid),
            Err(error) if error.code() == ErrorCode::NotFound => resolve(self.repo, label),
            Err(error) => Err(git_failure(error)),
        }
    }

    fn merge(
        &self,
        original: Option<&str>,
        labels: &[String],
        subject: Option<&str>,
    ) -> Result<(), Error> {
        let current = head(self.repo)?;
        let original = original.map(|revision| resolve(self.repo, revision)).transpose()?;
        let (message, author) = match original {
            Some(oid) => {
                let commit = self.repo.find_commit(oid).map_err(git_failure)?;
                (
                    replay_message(self.repo, &commit)?,
                    Some(messages::replay_author(self.repo, &commit)?),
                )
            }
            None => {
                let kind = if labels.len() == 1 { "branch" } else { "branches" };
                let subject = match subject {
                    Some(subject) => subject.to_owned(),
                    None => format!("Merge {kind} '{}'", labels.join(" ")),
                };
                (format!("{subject}\n").into_bytes(), None)
            }
        };
        let others =
            labels.iter().map(|label| self.resolve_label(label)).collect::<Result<Vec<_>, _>>()?;
        let mut parents = vec![current];
        parents.extend(&others);
        if let Some(oid) = original
            && self.files.read("gpg_sign_opt")?.is_none()
            && !self.rewrites_every_commit()?
            && self
                .repo
                .find_commit(oid)
                .map_err(git_failure)?
                .parent_ids()
                .eq(parents.iter().copied())
        {
            return self.fast_forward(current, oid);
        }
        let mut contained = true;
        for other in &others {
            contained &= *other == current
                || self.repo.graph_descendant_of(current, *other).map_err(git_failure)?;
        }
        if contained {
            return match original {
                Some(oid) => self.rewritten(oid, current),
                None => Ok(()),
            };
        }
        let stopped = match original {
            Some(oid) => oid,
            None => *others.first().ok_or_else(|| failure("merge has no heads"))?,
        };
        self.prepare_stop(stopped)?;
        self.files.write("message", &ensure_blank_line(&message))?;
        MergeState { heads: others.clone(), mode: Some("no-ff"), message: message.clone() }
            .write(self.repo)?;
        let mut tree = self.repo.find_commit(current).map_err(git_failure)?.tree_id();
        let ours_strategy = matches!(self.rebase_strategy()?, RebaseStrategy::Ours);
        for (index, other) in others.iter().enumerate() {
            if ours_strategy {
                continue;
            }
            let bases: Vec<Oid> = match self.repo.merge_bases(current, *other) {
                Ok(bases) => bases.iter().copied().collect(),
                Err(error) if error.code() == ErrorCode::NotFound => Vec::new(),
                Err(error) => return Err(git_failure(error)),
            };
            let base = if bases.is_empty() {
                let empty = self
                    .repo
                    .treebuilder(None)
                    .and_then(|builder| builder.write())
                    .map_err(git_failure)?;
                MergeBase::Tree { tree: empty, label: Vec::new() }
            } else {
                MergeBase::Commits(bases)
            };
            let request = MergeRequest {
                base,
                ours: MergeSide { tree, label: HEAD.into() },
                theirs: MergeSide {
                    tree: self.repo.find_commit(*other).map_err(git_failure)?.tree_id(),
                    label: labels[index].as_str().into(),
                },
                options: self.merge_options()?,
            };
            let merged = merge_trees(self.repo, self.policy, &request, &|| Ok(()))?;
            if !merged.conflicts.is_empty() {
                apply_merge(self.repo, self.policy, current, &merged, IgnoredFiles::Keep)?;
                self.pass_step()?;
                return Err(conflict(self.repo, stopped, merged.staged_conflict_paths())?);
            }
            tree = merged.tree;
        }
        // NGG-4248 review C H1: git overwrites an ignored file in the way
        // of a rebase merge step rather than stopping for it.
        tree_switch::switch_tree(
            self.repo,
            self.policy,
            Some(current),
            tree,
            IgnoredFiles::Overwrite,
        )?;
        let new = self.commit_step(stopped, message, author, parents, "merge")?;
        if let Some(original) = original {
            self.rewritten(original, new)?;
        }
        self.clear_pick_stop()
    }

    fn update_ref(&self, name: &str) -> Result<(), Error> {
        if !name.starts_with("refs/heads/") || !Reference::is_valid_name(name) {
            return Err(failure("invalid update-ref instruction"));
        }
        let mut entries = self.update_refs()?;
        let new = head(self.repo)?;
        if let Some(entry) = entries.iter_mut().find(|entry| entry.0 == name) {
            entry.2 = new;
        } else {
            let old = self.repo.refname_to_id(name).map_err(git_failure)?;
            entries.push((name.to_owned(), old, new));
        }
        let bytes: String =
            entries.into_iter().map(|(name, old, new)| format!("{name}\n{old}\n{new}\n")).collect();
        self.files.write("update-refs", bytes.as_bytes())
    }

    fn update_refs(&self) -> Result<Vec<(String, Oid, Oid)>, Error> {
        let Some(bytes) = self.files.read("update-refs")? else { return Ok(Vec::new()) };
        let text = std::str::from_utf8(&bytes).map_err(|error| failure(&error.to_string()))?;
        let mut lines = text.lines();
        let mut refs = Vec::new();
        while let Some(name) = lines.next() {
            if !Reference::is_valid_name(name) {
                return Err(failure("invalid rebase update-refs state"));
            }
            let old = lines.next().ok_or_else(|| failure("missing old update-ref value"))?;
            let new = lines.next().ok_or_else(|| failure("missing new update-ref value"))?;
            refs.push((name.to_owned(), parse_oid(old.as_bytes())?, parse_oid(new.as_bytes())?));
        }
        Ok(refs)
    }

    fn consume(&self, line: &Line, remaining: &[u8]) -> Result<(), Error> {
        self.files.append(DONE, &line.raw)?;
        if line.command.is_some() {
            let previous = match self.files.read("msgnum")? {
                Some(bytes) => {
                    let text =
                        std::str::from_utf8(&bytes).map_err(|error| failure(&error.to_string()))?;
                    text.trim().parse::<u64>().map_err(|error| failure(&error.to_string()))?
                }
                None => 0,
            };
            self.files.write("msgnum", format!("{}\n", previous + 1).as_bytes())?;
        }
        self.files.write(TODO, remaining)
    }

    fn rewritten(&self, old: Oid, new: Oid) -> Result<(), Error> {
        self.files.append("rewritten-list", format!("{old} {new}\n").as_bytes())
    }

    fn was_rewritten(&self, old: Oid, new: Oid) -> Result<bool, Error> {
        let Some(bytes) = self.files.read("rewritten-list")? else { return Ok(false) };
        let text = std::str::from_utf8(&bytes).map_err(|error| failure(&error.to_string()))?;
        Ok(text.lines().any(|line| line == format!("{old} {new}")))
    }

    fn clear_stop(&self) -> Result<(), Error> {
        for file in STOP_FILES {
            self.files.remove_file(file)?;
        }
        crate::operation_state::clear_branch_state(self.repo, self.policy, false)
    }

    // Drops REBASE_HEAD after a step that wrote it itself finishes clean;
    // complete_stop/skip never call this (NGG-4248).
    fn clear_pick_stop(&self) -> Result<(), Error> {
        remove_worktree_ref(self.repo, self.policy, WorktreeRef::RebaseHead)?;
        self.clear_stop()
    }

    fn move_updated_refs(&self, updates: Vec<(String, Oid, Oid)>) -> Vec<String> {
        let mut unmoved = Vec::new();
        for (name, old, new) in updates {
            if new.is_zero()
                || matches!(self.repo.refname_to_id(&name), Ok(present) if present == new)
            {
                continue;
            }
            if let Err(error) = ref_transaction::update(
                self.repo,
                self.policy,
                &name,
                Some(new),
                old,
                UPDATED_REF_SUBJECT,
            ) {
                tracing::warn!(%error, %name, "stacked branch was not moved after the rebase");
                unmoved.push(name);
            }
        }
        unmoved
    }

    fn finish(&self) -> Result<Vec<String>, Error> {
        let new = head(self.repo)?;
        self.flush_pending(new)?;
        let name = read_text(&self.files, "head-name")?;
        let updates = self.update_refs()?;
        self.restore_head(
            new,
            &name,
            &format!("{} (finish): returning to {name}", self.action),
            true,
        )?;
        let unmoved = self.move_updated_refs(updates);
        if let Some(rewritten) = self.files.read("rewritten-list")? {
            let rewritten = resolve_rewritten_chain(&rewritten)?;
            for warning in rewrite_notes(self.repo, self.policy, &NotesRewrite::Rebase, &rewritten)
            {
                tracing::warn!(%warning, "notes of the rebased commits");
            }
            let input: String =
                rewritten.iter().map(|(old, new)| format!("{old} {new}\n")).collect();
            hook(
                self.repo,
                self.policy,
                HookName::PostRewrite,
                vec!["rebase".into()],
                Some(input.as_bytes()),
                false,
            )?;
        }
        self.cleanup_labels()?;
        // The apply backend drops REBASE_HEAD at finish even with nothing
        // left to replay; the merge backend never does (NGG-4248).
        if self.files.read(APPLY_ORIGIN)?.is_some() {
            remove_worktree_ref(self.repo, self.policy, WorktreeRef::RebaseHead)?;
        }
        self.clear_stop()?;
        Ok(unmoved)
    }

    fn detach(&self, oid: Oid, message: &str) -> Result<(), Error> {
        let signature = crate::operation_state::reflog_identity(self.repo, self.policy)?;
        let mut update = transaction(self.repo, self.policy, OPERATION)?;
        update.lock_ref(HEAD)?;
        update.set_target(HEAD, oid, Some(&signature), message)?;
        update.finish()
    }

    fn restore_head(&self, oid: Oid, name: &str, message: &str, finish: bool) -> Result<(), Error> {
        let signature = crate::operation_state::reflog_identity(self.repo, self.policy)?;
        if name == DETACHED || name == "HEAD" {
            let mut update = transaction(self.repo, self.policy, OPERATION)?;
            update.lock_ref(HEAD)?;
            update.set_target(HEAD, oid, Some(&signature), message)?;
            return update.finish();
        }
        if !name.starts_with("refs/heads/") || !Reference::is_valid_name(name) {
            return Err(failure("invalid rebase head-name"));
        }
        let original = read_oid(&self.files, "orig-head")?;
        if finish {
            let onto = read_oid(&self.files, "onto")?;
            let mut branch_update = transaction(self.repo, self.policy, OPERATION)?;
            branch_update.lock_ref(name)?;
            let locked = branch_update.locked_target(name)?;
            if locked != Some(original) && locked != Some(oid) {
                return Err(failure(
                    "original branch moved during rebase; branch and recovery state were retained",
                ));
            }
            branch_update.set_target(
                name,
                oid,
                Some(&signature),
                format!("{} (finish): {name} onto {onto}", self.action),
            )?;
            branch_update.finish()?;
        } else {
            let actual = self.repo.refname_to_id(name).map_err(git_failure)?;
            if actual != original && actual != oid {
                return Err(failure(
                    "original branch moved during rebase; branch and recovery state were retained",
                ));
            }
            if actual != oid {
                return Err(failure("original branch moved during rebase abort"));
            }
        }
        let mut head_update = transaction(self.repo, self.policy, OPERATION)?;
        head_update.lock_ref(HEAD)?;
        head_update.set_symbolic_target(HEAD, name, Some(&signature), message)?;
        head_update.finish()
    }

    fn cleanup_labels(&self) -> Result<(), Error> {
        let Some(bytes) = self.files.read("refs-to-delete")? else { return Ok(()) };
        let text = std::str::from_utf8(&bytes).map_err(|error| failure(&error.to_string()))?;
        for name in text.lines() {
            if !name.starts_with(LABEL_PREFIX) || !Reference::is_valid_name(name) {
                return Err(failure("invalid temporary rebase ref"));
            }
            match self.repo.find_reference(name) {
                Ok(reference) => {
                    ref_transaction::delete_reference(self.repo, &reference, self.policy)?
                }
                Err(error) if error.code() == ErrorCode::NotFound => {}
                Err(error) => return Err(git_failure(error)),
            }
        }
        Ok(())
    }
}

fn all_commits(repo: &Repository, original: Oid, upstream: Oid) -> Result<Vec<Oid>, Error> {
    let mut walk = repo.revwalk().map_err(git_failure)?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE).map_err(git_failure)?;
    walk.push(original).map_err(git_failure)?;
    walk.hide(upstream).map_err(git_failure)?;
    let mut commits = Vec::new();
    for oid in walk {
        let oid = oid.map_err(git_failure)?;
        commits.push(oid);
    }
    Ok(commits)
}

fn replay_list(repo: &Repository, original: Oid, upstream: Oid) -> Result<Vec<Oid>, Error> {
    let mut commits = Vec::new();
    for oid in all_commits(repo, original, upstream)? {
        if repo.find_commit(oid).map_err(git_failure)?.parent_count() <= 1 {
            commits.push(oid);
        }
    }
    Ok(commits)
}

fn upstream_patches(
    repo: &Repository,
    original: Oid,
    upstream: Oid,
) -> Result<BTreeSet<Oid>, Error> {
    let started = Instant::now();
    let budget = programs::PROCESS_LIMIT.with(|limit| limit.get());
    let check_budget = || -> Result<(), Error> {
        if let Some(budget) = budget
            && started.elapsed() >= budget
        {
            return Err(Error::OperationTimedOut { operation: OPERATION, budget });
        }
        Ok(())
    };
    let mut patches = BTreeSet::new();
    for oid in replay_list(repo, upstream, original)? {
        check_budget()?;
        if let Some(patch) = commit_change(repo, oid)? {
            patches.insert(patch);
        }
    }
    let mut duplicates = BTreeSet::new();
    for oid in replay_list(repo, original, upstream)? {
        check_budget()?;
        if let Some(patch) = commit_change(repo, oid)?
            && patches.contains(&patch)
        {
            duplicates.insert(oid);
        }
    }
    Ok(duplicates)
}

fn commit_change(repo: &Repository, oid: Oid) -> Result<Option<ChangeId>, Error> {
    commit_change_id(repo, &repo.find_commit(oid).map_err(git_failure)?)
}

// NGG-4248 / NGG-4423: shared tail for a normal finish and for resuming
// after a crash between writing FINISHED_MARKER and this call running;
// apply_autostash no-ops once its own state file is gone, never twice.
fn finish_cleanup(
    repo: &mut Repository,
    policy: GitEnvironmentPolicy,
    directory: &str,
    from: AutostashFile,
) -> Result<(), Error> {
    let result = apply_autostash(repo, policy, from)?;
    StateDirectory::open(repo, directory).remove_all()?;
    report_autostash(result)
}

fn reset_hard(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    target: Oid,
    assumed: tree_switch::AssumedUnchanged,
) -> Result<(), Error> {
    refuse_untracked_in_the_way(repo, target)?;
    tree_switch::reset_worktree_to(repo, policy, target, assumed)?;
    tree_switch::reset_index_to(repo, policy, target)
}

fn unsupported(option: &str) -> Error {
    failure(&format!("{UNSUPPORTED}: {option}"))
}

fn head(repo: &Repository) -> Result<Oid, Error> {
    repo.head()
        .and_then(|head| head.peel_to_commit())
        .map(|commit| commit.id())
        .map_err(git_failure)
}

fn head_name(repo: &Repository) -> Result<String, Error> {
    if repo.head_detached().map_err(git_failure)? {
        return Ok(DETACHED.to_owned());
    }
    repo.head().and_then(|head| head.name().map(str::to_owned)).map_err(git_failure)
}

fn resolve(repo: &Repository, revision: &str) -> Result<Oid, Error> {
    repo.revparse_single(revision)
        .and_then(|object| object.peel_to_commit())
        .map(|commit| commit.id())
        .map_err(git_failure)
}

fn label_name(label: &str) -> Result<String, Error> {
    let name = format!("{LABEL_PREFIX}{label}");
    if !Reference::is_valid_name(&name) || label.starts_with('/') {
        return Err(failure("invalid rebase label"));
    }
    Ok(name)
}

fn ensure_blank_line(message: &[u8]) -> Vec<u8> {
    let mut result = message.to_vec();
    while result.last() == Some(&b'\n') {
        result.pop();
    }
    result.push(b'\n');
    result.push(b'\n');
    result
}

fn required(files: &StateDirectory, name: &str) -> Result<Vec<u8>, Error> {
    files.read(name)?.ok_or_else(|| failure(&format!("missing rebase state: {name}")))
}

fn replay_message(repo: &Repository, commit: &git2::Commit<'_>) -> Result<Vec<u8>, Error> {
    messages::encode_for_commit(repo, messages::decoded_message(commit)?)
}

fn resolve_rewritten_chain(bytes: &[u8]) -> Result<Vec<(Oid, Oid)>, Error> {
    let text = std::str::from_utf8(bytes).map_err(|error| failure(&error.to_string()))?;
    let mut entries: Vec<(Oid, Oid)> = Vec::new();
    let mut by_source: HashMap<Oid, usize> = HashMap::new();
    // NGG-4248 review C M4: a target can be shared by several still-open
    // entries at once (pick A, fixup X, fixup Y all land on one commit in
    // turn), so a single index per target silently dropped the others.
    let mut by_target: HashMap<Oid, Vec<usize>> = HashMap::new();
    for line in text.lines() {
        let (source, target) =
            line.split_once(' ').ok_or_else(|| failure("invalid rewrite mapping"))?;
        let source = parse_oid(source.as_bytes())?;
        let target = parse_oid(target.as_bytes())?;
        let matched = match by_source.get(&source) {
            Some(&index) => vec![index],
            None => by_target.remove(&source).into_iter().flatten().collect(),
        };
        if matched.is_empty() {
            let index = entries.len();
            by_source.insert(source, index);
            by_target.entry(target).or_default().push(index);
            entries.push((source, target));
            continue;
        }
        for &index in &matched {
            entries[index].1 = target;
        }
        by_target.entry(target).or_default().extend(matched);
    }
    Ok(entries)
}

fn todo_comment(repo: &Repository, bytes: &[u8]) -> Result<String, Error> {
    let config = repo.config().map_err(git_failure)?;
    crate::commit_writer::comment_string(&config, bytes)
}

fn config_string(config: &Config, key: &str) -> Result<Option<String>, Error> {
    match config.get_string(key) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_failure(error)),
    }
}

fn read_text(files: &StateDirectory, name: &str) -> Result<String, Error> {
    let bytes = required(files, name)?;
    let text = std::str::from_utf8(&bytes).map_err(|error| failure(&error.to_string()))?;
    Ok(text.trim_end().to_owned())
}

fn parse_oid(bytes: &[u8]) -> Result<Oid, Error> {
    let text = std::str::from_utf8(bytes).map_err(|error| failure(&error.to_string()))?;
    crate::validation::parse_oid(text.trim()).map_err(git_failure)
}

fn read_oid(files: &StateDirectory, name: &str) -> Result<Oid, Error> {
    parse_oid(&required(files, name)?)
}

fn require_clean(repo: &Repository, policy: GitEnvironmentPolicy) -> Result<(), Error> {
    let commit = repo.head().and_then(|head| head.peel_to_commit()).map_err(git_failure)?;
    let tree = commit.tree().map_err(git_failure)?;
    tree_switch::require_index_matches(repo, tree.id())?;
    let index = tree_switch::index_of_present_files(repo)?;
    let mut options = git2::DiffOptions::new();
    options.ignore_submodules(true);
    if worktree_differs(repo, policy, OPERATION, Some(&index), &mut options)? {
        return Err(failure("rebase requires a clean working tree or autostash"));
    }
    Ok(())
}

fn config_bool(repo: &Repository, name: &str, absent: bool) -> Result<bool, Error> {
    match repo.config().and_then(|config| config.get_bool(name)) {
        Ok(value) => Ok(value),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(absent),
        Err(error) => Err(git_failure(error)),
    }
}

fn hook(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    name: HookName,
    arguments: Vec<OsString>,
    input: Option<&[u8]>,
    required: bool,
) -> Result<(), Error> {
    let outcome =
        run_hook(repo, policy, HookCall { name, arguments, input, environment: Vec::new() }, None)?;
    if let HookOutcome::Refused(output) = outcome
        && required
    {
        let Some(status) = output.status.code() else {
            return Err(failure(&format!(
                "{} hook was killed by a signal ({}): {}",
                name.file_name(),
                output.status,
                String::from_utf8_lossy(&output.stderr)
            )));
        };
        return Err(Error::HookRejected {
            hook: name.file_name().to_owned(),
            status,
            output: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    Ok(())
}

fn conflict(repo: &Repository, oid: Oid, paths: Vec<Vec<u8>>) -> Result<Error, Error> {
    let paths = paths
        .into_iter()
        .map(|path| String::from_utf8(path).map_err(|_| failure("conflicted path is not UTF-8")))
        .collect::<Result<Vec<_>, _>>()?;
    let path = repo.workdir().ok_or_else(|| failure("rebase needs a worktree"))?;
    Ok(Error::RebaseConflict {
        commit_oid: oid.to_string(),
        paths,
        sequencer_path: PathBuf::from(path),
    })
}

fn report_autostash(result: AutostashEnd) -> Result<(), Error> {
    match result {
        AutostashEnd::None | AutostashEnd::Applied => Ok(()),
        AutostashEnd::KeptInStash(oid) => {
            tracing::warn!(%oid, "autostash retained in refs/stash");
            Err(Error::RebasedLocalChanges { left: RebasedLeft::ConflictsKeptInStash })
        }
    }
}

fn config_escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
        .replace('\u{8}', "\\b")
}

fn config_contents(config: &Config) -> Result<String, Error> {
    let mut contents = String::new();
    let mut entries = config.entries(None).map_err(git_failure)?;
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(git_failure)?;
        let name = entry.name().map_err(git_failure)?;
        let (section, rest) =
            name.split_once('.').ok_or_else(|| failure("invalid configuration key"))?;
        if section.eq_ignore_ascii_case("include") || section.eq_ignore_ascii_case("includeif") {
            continue;
        }
        let (subsection, key) = match rest.rsplit_once('.') {
            Some((subsection, key)) => (Some(subsection), key),
            None => (None, rest),
        };
        contents.push('[');
        contents.push_str(section);
        if let Some(subsection) = subsection {
            contents.push_str(&format!(" \"{}\"", config_escape(subsection)));
        }
        contents.push_str("]\n");
        contents.push_str(key);
        if entry.has_value() {
            contents.push_str(&format!(
                " = \"{}\"",
                config_escape(entry.value().map_err(git_failure)?)
            ));
        }
        contents.push('\n');
    }
    Ok(contents)
}

fn git_failure(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

fn prepare_commit_checkout(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    oid: Oid,
) -> Result<(), Error> {
    let tree = match repo.find_commit(oid).and_then(|commit| commit.tree()) {
        Ok(tree) => tree,
        Err(error) => return Err(object_lookup_error(repo, oid, OPERATION, error)?),
    };
    prepare_checkout(repo, policy, &tree)
}

fn prepare_rebase_checkout(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    onto: Oid,
    commits: &[Oid],
) -> Result<(), Error> {
    prepare_commit_checkout(repo, policy, onto)?;
    for &oid in commits {
        prepare_commit_checkout(repo, policy, oid)?;
        let commit = repo.find_commit(oid).map_err(git_failure)?;
        if commit.parent_count() > 0 {
            let parent = commit.parent_id(0).map_err(git_failure)?;
            prepare_commit_checkout(repo, policy, parent)?;
        }
    }
    Ok(())
}
fn failure(detail: &str) -> Error {
    Error::Git { operation: OPERATION, detail: detail.to_owned() }
}
