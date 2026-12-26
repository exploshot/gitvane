use git2::{Commit, Config, ConfigLevel, Oid, Repository, Tree};
use shared_errors::Error;

use crate::GitEnvironmentPolicy;
use crate::atomic_write;
use crate::commit_message::conflict_comment;
use crate::commit_writer::{
    CleanUp, CommitKind, CommitRequestDraft, HookPolicy, PrepareSource, RawIdentity,
    comment_string, commit_index,
};
use crate::operation_state::{WorktreeRef, remove_worktree_ref, write_worktree_ref};
use crate::repository::git_err;
use crate::tree_merge::{MergeBase, MergeRequest, MergeSide, TreeMerge, apply_merge, merge_trees};

use super::messages;
use super::{StepAction, StepOptions, StepResult, step_worktree_ref};

const OPERATION: &str = "sequencer_pick";
const MERGE_MSG_FILE: &str = "MERGE_MSG";
const COMMIT_EDITMSG_FILE: &str = "COMMIT_EDITMSG";
const PICK_REQUIRES_SINGLE_PARENT: &str = "cherry-pick requires a non-merge commit";
const REVERT_MAINLINE_REQUIRED: &str = "revert of a merge commit requires a mainline parent";
const REVERT_MAINLINE_INVALID: &str = "mainline parent index is out of range";
const KNOWN_OPTION_KEYS: &[&str] = &[
    "record-origin",
    "signoff",
    "mainline",
    "no-commit",
    "edit",
    "strategy",
    "strategy-option",
    "allow-empty",
    "allow-empty-message",
    "keep-redundant-commits",
    "drop-redundant-commits",
    "gpg-sign",
    "allow-ff",
    "allow-rerere-auto",
    "default-msg-cleanup",
];
// NGG-4248: "resolve" refused, not honoured.
const KNOWN_STRATEGIES: &[&str] = &["ort", "recursive"];

pub(crate) struct SequencerOptions {
    pub(crate) record_origin: bool,
    pub(crate) signoff: bool,
    pub(crate) mainline: Option<u32>,
    pub(crate) no_commit: bool,
    pub(crate) allow_empty: bool,
    pub(crate) allow_empty_message: bool,
    pub(crate) drop_redundant_commits: bool,
    pub(crate) allow_ff: bool,
    pub(crate) merge_options: crate::merge_options::MergeOptions,
    pub(crate) gpg_sign: Option<String>,
    pub(crate) allow_rerere_auto: bool,
    pub(crate) default_msg_cleanup: CleanUp,
}

impl Default for SequencerOptions {
    fn default() -> Self {
        Self {
            record_origin: false,
            signoff: false,
            mainline: None,
            no_commit: false,
            allow_empty: false,
            allow_empty_message: false,
            drop_redundant_commits: false,
            allow_ff: false,
            merge_options: crate::merge_options::MergeOptions::default(),
            gpg_sign: None,
            allow_rerere_auto: false,
            default_msg_cleanup: CleanUp::Whitespace,
        }
    }
}

fn unsupported_option(key: &str) -> Error {
    Error::Validation { reason: format!("unsupported cherry-pick/revert option: {key}") }
}

fn unsupported_strategy(name: &str) -> Error {
    Error::Validation { reason: format!("unsupported merge strategy: {name}") }
}

fn invalid_option_value(key: &str) -> Error {
    Error::Validation { reason: format!("invalid value for cherry-pick/revert option: {key}") }
}

fn entry_value(entry: &git2::ConfigEntry<'_>) -> Result<String, Error> {
    if !entry.has_value() {
        return Ok("true".to_owned());
    }
    entry.value().map(str::to_owned).map_err(|error| git_err(OPERATION, error))
}

fn optional_bool(config: &git2::Config, key: &str) -> Result<bool, Error> {
    match config.get_bool(key) {
        Ok(value) => Ok(value),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(false),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn optional_string(config: &git2::Config, key: &str) -> Result<Option<String>, Error> {
    match config.get_string(key) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn optional_mainline(config: &git2::Config) -> Result<Option<u32>, Error> {
    match config.get_i32("options.mainline") {
        Ok(value) => u32::try_from(value).map(Some).map_err(|_| invalid_option_value("mainline")),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn cleanup_from_sequencer(value: Option<String>) -> Result<CleanUp, Error> {
    match value.as_deref() {
        None | Some("default" | "whitespace") => Ok(CleanUp::Whitespace),
        Some("verbatim") => Ok(CleanUp::Verbatim),
        Some("strip") => Ok(CleanUp::Strip),
        Some("scissors") => Ok(CleanUp::Scissors),
        Some(_) => Err(invalid_option_value("default-msg-cleanup")),
    }
}

pub(crate) fn read_sequencer_options(repo: &Repository) -> Result<SequencerOptions, Error> {
    let path = repo.path().join("sequencer").join("opts");
    if !path.is_file() {
        return Ok(SequencerOptions::default());
    }
    let config = git2::Config::open(&path).map_err(|error| git_err(OPERATION, error))?;
    {
        let mut entries =
            config.entries(Some("^options\\.")).map_err(|error| git_err(OPERATION, error))?;
        while let Some(entry) = entries.next() {
            let entry = entry.map_err(|error| git_err(OPERATION, error))?;
            let name = entry.name().map_err(|error| git_err(OPERATION, error))?;
            if !name.strip_prefix("options.").is_some_and(|key| KNOWN_OPTION_KEYS.contains(&key)) {
                return Err(unsupported_option(name));
            }
        }
    }
    let strategy = optional_string(&config, "options.strategy")?;
    if let Some(name) = &strategy
        && !KNOWN_STRATEGIES.contains(&name.as_str())
    {
        return Err(unsupported_strategy(name));
    }
    let mut strategy_option_tokens = Vec::new();
    {
        let mut entries = config
            .entries(Some("^options\\.strategy-option$"))
            .map_err(|error| git_err(OPERATION, error))?;
        while let Some(entry) = entries.next() {
            let entry = entry.map_err(|error| git_err(OPERATION, error))?;
            strategy_option_tokens.push(entry_value(entry)?);
        }
    }
    let merge_options = if strategy_option_tokens.is_empty() {
        crate::merge_options::MergeOptions::default()
    } else {
        crate::merge_options::parse_strategy_options(strategy_option_tokens.join(" ").as_bytes())?
    };
    let default_msg_cleanup =
        cleanup_from_sequencer(optional_string(&config, "options.default-msg-cleanup")?)?;
    Ok(SequencerOptions {
        record_origin: optional_bool(&config, "options.record-origin")?,
        signoff: optional_bool(&config, "options.signoff")?,
        mainline: optional_mainline(&config)?,
        no_commit: optional_bool(&config, "options.no-commit")?,
        allow_empty: optional_bool(&config, "options.allow-empty")?
            || optional_bool(&config, "options.keep-redundant-commits")?,
        allow_empty_message: optional_bool(&config, "options.allow-empty-message")?,
        drop_redundant_commits: optional_bool(&config, "options.drop-redundant-commits")?,
        allow_ff: optional_bool(&config, "options.allow-ff")?,
        gpg_sign: optional_string(&config, "options.gpg-sign")?,
        allow_rerere_auto: optional_bool(&config, "options.allow-rerere-auto")?,
        default_msg_cleanup,
        merge_options,
    })
}

struct StepTrees<'repo> {
    ours: Tree<'repo>,
    theirs: Tree<'repo>,
    base: Tree<'repo>,
    theirs_label: Vec<u8>,
    base_label: Vec<u8>,
}

pub(crate) fn run_step(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    oid: Oid,
    options: StepOptions<'_>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    on_stop_known: &dyn Fn(Oid) -> Result<(), Error>,
) -> Result<StepResult, Error> {
    checkpoint()?;
    let commit = repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
    let head_commit = current_head_commit(repo)?;
    let trees = step_trees(repo, &head_commit, &commit, &options.action)?;
    let worktree_ref = step_worktree_ref(&options.action);
    write_worktree_ref(repo, policy, worktree_ref, oid)?;
    if trees.ours.id() == trees.theirs.id() {
        if options.allow_empty {
            return commit_empty_step(repo, policy, &commit, &head_commit, &options);
        }
        pause_as_empty(repo, policy, trees.ours.id(), &commit, &options.action)?;
        return Ok(StepResult::Empty { oid });
    }
    let merged = if options.allow_fast_forward && trees.ours.id() == trees.base.id() {
        TreeMerge { tree: trees.theirs.id(), conflicts: Vec::new(), messages: Vec::new() }
    } else {
        let request = MergeRequest {
            base: MergeBase::Tree { tree: trees.base.id(), label: trees.base_label.clone() },
            ours: MergeSide { tree: trees.ours.id(), label: "HEAD".into() },
            theirs: MergeSide { tree: trees.theirs.id(), label: trees.theirs_label.clone() },
            options: options.merge_options.clone(),
        };
        // NGG-4248 review D8: no CHERRY_PICK_HEAD/REVERT_HEAD left behind.
        match merge_trees(repo, policy, &request, checkpoint) {
            Ok(merged) => merged,
            Err(error) => return Err(abandon_step(repo, policy, worktree_ref, error)),
        }
    };
    // NGG-4248: stop state recorded before the worktree gets conflict
    // markers or an empty-pause checkout, not after.
    let will_pause = !merged.conflicts.is_empty()
        || (merged.tree == head_commit.tree_id() && !options.allow_empty && !options.drop_empty);
    if will_pause {
        on_stop_known(oid)?;
    }
    if let Err(error) = with_sequencer_overrides(repo, &options, || {
        apply_merge(
            repo,
            policy,
            head_commit.id(),
            &merged,
            crate::tree_switch::IgnoredFiles::Overwrite,
        )
    }) {
        return Err(abandon_step(repo, policy, worktree_ref, error));
    }
    if !merged.conflicts.is_empty() {
        let paths = merged.staged_conflict_paths();
        let mut message = step_message(&commit, &options.action)?;
        if options.signoff {
            message = append_signoff(repo, policy, message)?;
        }
        let comment = conflict_comment_char(repo, &message)?;
        message.extend(conflict_comment(&paths, &comment));
        write_merge_message(repo, &messages::encode_for_commit(repo, message)?)?;
        return Ok(StepResult::Conflict { oid, paths });
    }
    if merged.tree == head_commit.tree_id() {
        if options.allow_empty {
            return commit_empty_step(repo, policy, &commit, &head_commit, &options);
        }
        if options.drop_empty {
            remove_worktree_ref(repo, policy, worktree_ref)?;
        } else {
            pause_as_empty(repo, policy, merged.tree, &commit, &options.action)?;
        }
        return Ok(StepResult::Empty { oid });
    }
    if !options.commit {
        let message = step_message(&commit, &options.action)?;
        write_merge_message(repo, &message)?;
        return Ok(StepResult::Skipped);
    }
    let draft = step_commit_draft(repo, policy, &commit, &head_commit, &options)?;
    // NGG-4248 review C M3: save it before attempting the commit, so a
    // signing error or a prepare-commit-msg refusal still leaves MERGE_MSG
    // for --continue, matching CHERRY_PICK_HEAD/REVERT_HEAD staying too.
    write_merge_message(repo, &draft.message)?;
    let written = with_sequencer_overrides(repo, &options, || commit_index(repo, policy, draft))?;
    Ok(StepResult::Committed(written.oid))
}

fn commit_empty_step(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    commit: &Commit<'_>,
    head_commit: &Commit<'_>,
    options: &StepOptions<'_>,
) -> Result<StepResult, Error> {
    if !options.commit {
        let message = step_message(commit, &options.action)?;
        write_merge_message(repo, &message)?;
        return Ok(StepResult::Skipped);
    }
    let mut draft = step_commit_draft(repo, policy, commit, head_commit, options)?;
    draft.allow_empty = true;
    // NGG-4248 review C M3: same as the non-empty commit path above.
    write_merge_message(repo, &draft.message)?;
    let written = with_sequencer_overrides(repo, options, || commit_index(repo, policy, draft))?;
    Ok(StepResult::Committed(written.oid))
}

fn with_sequencer_overrides<T>(
    repo: &Repository,
    options: &StepOptions<'_>,
    run: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    if options.gpg_sign.is_none() && !options.allow_rerere_auto {
        return run();
    }
    let previous = repo.config().map_err(|error| git_err(OPERATION, error))?;
    let mut contents = config_contents(&previous)?;
    if let Some(key) = &options.gpg_sign {
        contents.push_str("[commit]\ngpgSign = true\n");
        if !key.is_empty() {
            contents.push_str(&format!("[user]\nsigningKey = \"{}\"\n", config_escape(key)));
        }
    }
    if options.allow_rerere_auto {
        contents.push_str("[rerere]\nautoUpdate = true\n");
    }
    let mut configured = Config::new().map_err(|error| git_err(OPERATION, error))?;
    configured
        .add_buffer_with_repo(&contents, ConfigLevel::App, Some(repo))
        .map_err(|error| git_err(OPERATION, error))?;
    repo.set_config(&configured).map_err(|error| git_err(OPERATION, error))?;
    let outcome = run();
    repo.set_config(&previous).map_err(|error| git_err(OPERATION, error))?;
    outcome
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
    let mut entries = config.entries(None).map_err(|error| git_err(OPERATION, error))?;
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(|error| git_err(OPERATION, error))?;
        let name = entry.name().map_err(|error| git_err(OPERATION, error))?;
        let Some((section, rest)) = name.split_once('.') else {
            return Err(Error::Validation { reason: "invalid configuration key".to_owned() });
        };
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
            let value = entry.value().map_err(|error| git_err(OPERATION, error))?;
            contents.push_str(&format!(" = \"{}\"", config_escape(value)));
        }
        contents.push('\n');
    }
    Ok(contents)
}

fn abandon_step(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    worktree_ref: WorktreeRef,
    error: Error,
) -> Error {
    if let Err(cleanup) = remove_worktree_ref(repo, policy, worktree_ref) {
        tracing::warn!(%cleanup, "sequencer head cleanup failed after a refused step");
    }
    error
}

fn conflict_comment_char(repo: &Repository, message: &[u8]) -> Result<String, Error> {
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    comment_string(&config, message)
}

fn current_head_commit(repo: &Repository) -> Result<Commit<'_>, Error> {
    repo.head().and_then(|head| head.peel_to_commit()).map_err(|error| git_err(OPERATION, error))
}

fn step_trees<'repo>(
    repo: &Repository,
    head_commit: &Commit<'repo>,
    commit: &Commit<'repo>,
    action: &StepAction,
) -> Result<StepTrees<'repo>, Error> {
    let ours = head_commit.tree().map_err(|error| git_err(OPERATION, error))?;
    match action {
        StepAction::Pick { mainline } => {
            let parent = match mainline {
                Some(value) => mainline_parent(commit, *value)?,
                None => {
                    if commit.parent_count() != 1 {
                        return Err(Error::Validation {
                            reason: PICK_REQUIRES_SINGLE_PARENT.to_owned(),
                        });
                    }
                    commit.parent(0).map_err(|error| git_err(OPERATION, error))?
                }
            };
            Ok(StepTrees {
                ours,
                theirs: commit.tree().map_err(|error| git_err(OPERATION, error))?,
                base: parent.tree().map_err(|error| git_err(OPERATION, error))?,
                theirs_label: messages::commit_label(repo, commit)?,
                base_label: messages::parent_label(repo, commit)?,
            })
        }
        StepAction::Revert { mainline } => {
            let parent = mainline_parent(commit, *mainline)?;
            Ok(StepTrees {
                ours,
                theirs: parent.tree().map_err(|error| git_err(OPERATION, error))?,
                base: commit.tree().map_err(|error| git_err(OPERATION, error))?,
                theirs_label: messages::parent_label(repo, commit)?,
                base_label: messages::commit_label(repo, commit)?,
            })
        }
    }
}

// NGG-4248: shared by cherry-pick -m and revert -m.
fn mainline_parent<'repo>(commit: &Commit<'repo>, mainline: u32) -> Result<Commit<'repo>, Error> {
    let parent_count = commit.parent_count();
    if mainline == 0 {
        if parent_count != 1 {
            return Err(Error::Validation { reason: REVERT_MAINLINE_REQUIRED.to_owned() });
        }
        return commit.parent(0).map_err(|error| git_err(OPERATION, error));
    }
    let index = usize::try_from(mainline - 1)
        .map_err(|_| Error::Validation { reason: REVERT_MAINLINE_INVALID.to_owned() })?;
    if index >= parent_count {
        return Err(Error::Validation { reason: REVERT_MAINLINE_INVALID.to_owned() });
    }
    commit.parent(index).map_err(|error| git_err(OPERATION, error))
}

fn step_message(commit: &Commit<'_>, action: &StepAction) -> Result<Vec<u8>, Error> {
    match action {
        StepAction::Pick { .. } => messages::decoded_message(commit),
        StepAction::Revert { mainline } => {
            let parent = if commit.parent_count() > 1 {
                Some(mainline_parent(commit, *mainline)?)
            } else {
                None
            };
            messages::revert_message(commit, parent.as_ref())
        }
    }
}

fn sequenced_message(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    commit: &Commit<'_>,
    options: &StepOptions<'_>,
) -> Result<Vec<u8>, Error> {
    let mut message = step_message(commit, &options.action)?;
    if options.record_origin && matches!(options.action, StepAction::Pick { .. }) {
        message = with_trailing_newline(message);
        message.push(b'\n');
        message.extend(format!("(cherry picked from commit {})\n", commit.id()).into_bytes());
    }
    if options.signoff {
        message = append_signoff(repo, policy, message)?;
    }
    messages::encode_for_commit(repo, message)
}

pub(super) fn append_signoff(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    message: Vec<u8>,
) -> Result<Vec<u8>, Error> {
    let signature = crate::caller_config::signature(repo, policy, false)
        .map_err(|error| git_err(OPERATION, error))?;
    let identity = RawIdentity::from_signature(&signature);
    let mut trailer = b"Signed-off-by: ".to_vec();
    trailer.extend(&identity.name);
    trailer.extend(b" <");
    trailer.extend(&identity.email);
    trailer.extend(b">\n");
    let mut message = with_trailing_newline(message);
    if message.ends_with(&trailer) {
        return Ok(message);
    }
    if !ends_in_trailers(&message) {
        message.push(b'\n');
    }
    message.extend(trailer);
    Ok(message)
}

fn ends_in_trailers(message: &[u8]) -> bool {
    let body = message.trim_ascii_end();
    let Some(start) = body.windows(2).rposition(|pair| pair == b"\n\n") else {
        return false;
    };
    let block = &body[start + 2..];
    let is_trailer = |line: &[u8]| {
        let key = line.iter().take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'-');
        let key = key.count();
        line.starts_with(b"(cherry picked from commit ")
            || (key > 0 && line.get(key) == Some(&b':'))
    };
    let mut lines = block.split(|byte| *byte == b'\n');
    lines.next().is_some_and(is_trailer)
        && lines.all(|line| is_trailer(line) || line.first().is_some_and(u8::is_ascii_whitespace))
}

fn step_commit_draft<'a>(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    commit: &Commit<'_>,
    head_commit: &Commit<'_>,
    options: &StepOptions<'a>,
) -> Result<CommitRequestDraft<'a>, Error> {
    let message = sequenced_message(repo, policy, commit, options)?;
    let (kind, author) = match options.action {
        StepAction::Pick { .. } => (CommitKind::Pick, Some(messages::replay_author(repo, commit)?)),
        StepAction::Revert { .. } => (CommitKind::Revert, None),
    };
    let mut reflog = format!("{}: ", options.reflog).into_bytes();
    reflog.extend_from_slice(&crate::commit_message::reflog_subject(&message));
    Ok(CommitRequestDraft {
        kind,
        parents: vec![head_commit.id()],
        author,
        committer: None,
        committer_date: None,
        message,
        clean_up: options.message_cleanup,
        hooks: HookPolicy {
            pre: None,
            prepare: Some(PrepareSource::Message),
            commit_msg: false,
            post_commit: true,
        },
        allow_empty: false,
        allow_empty_message: options.allow_empty_message,
        reflog,
        extra_headers: Vec::new(),
    })
}

fn write_merge_message(repo: &Repository, message: &[u8]) -> Result<(), Error> {
    let path = repo.path().join(MERGE_MSG_FILE);
    atomic_write::publish(&path, message, false).map_err(|error| Error::Repo {
        operation: OPERATION,
        path: Some(path),
        detail: error.to_string(),
    })
}

fn write_commit_editmsg(repo: &Repository, message: &[u8]) -> Result<(), Error> {
    let path = repo.path().join(COMMIT_EDITMSG_FILE);
    atomic_write::publish(&path, message, false).map_err(|error| Error::Repo {
        operation: OPERATION,
        path: Some(path),
        detail: error.to_string(),
    })
}

fn with_trailing_newline(message: Vec<u8>) -> Vec<u8> {
    let mut message = message;
    if !message.ends_with(b"\n") {
        message.push(b'\n');
    }
    message
}

fn pause_as_empty(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    tree: Oid,
    commit: &Commit<'_>,
    action: &StepAction,
) -> Result<(), Error> {
    write_worktree_ref(repo, policy, crate::operation_state::WorktreeRef::AutoMerge, tree)?;
    let message = with_trailing_newline(step_message(commit, action)?);
    write_merge_message(repo, &message)?;
    write_commit_editmsg(repo, &message)
}
