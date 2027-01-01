use std::{collections::HashMap, ffi::OsString, fs};

use git2::{
    Commit, Config, ErrorCode, ObjectType, Oid, Reflog, Repository, Revwalk, Signature, Sort,
};
use shared_errors::{CommitCause, Error};
use shared_types::SwitchReturnOutcome;

use crate::{
    GitEnvironmentPolicy,
    commit_message::{clean_message, reflog_subject},
    notes_rewrite::{NotesRewrite, rewrite_notes},
    open_change::{IndexLock, OpenChange},
    programs::{
        hooks::{
            HookCall, HookEnvironment, HookName, HookOutcome, IgnoredHook, hook_installed, run_hook,
        },
        signer::{SignedObject, Signer, signing_wanted},
    },
    repository::git_err,
};

const SIGNATURE_HEADERS: [&str; 2] = ["gpgsig", "gpgsig-sha256"];
const OPERATION: &str = "commit";
const HOOK_TERMINATED_STATUS: i32 = -1;
const EDIT_MESSAGE: &str = "COMMIT_EDITMSG";
const EMPTY_MESSAGE: &str = "commit message must not be empty or contain NUL";
pub const EMPTY_INDEX: &str = "index has no changes relative to HEAD";
const EMPTY_AMEND: &str = "amending would make the most recent commit empty";
pub(crate) const REBASE_MERGE_DIRECTORY: &str = "rebase-merge";
pub const COMMIT_IDENTITY_MISSING: &str =
    "configure valid user.name and user.email before committing";
const BAD_IDENTITY: &str = COMMIT_IDENTITY_MISSING;
const MINUTES_PER_HOUR: i32 = 60;
const MAX_OFFSET_MINUTES: i32 = 23 * MINUTES_PER_HOUR + 59;
const MAX_MESSAGE_BYTES: u64 = 16 * 1024 * 1024;
const PUBLISHED_REF_GLOBS: [&str; 3] = ["refs/heads/*", "refs/remotes/*", "refs/tags/*"];

#[derive(Clone, Copy)]
pub(crate) enum CleanUp {
    Default,
    Strip,
    Whitespace,
    Verbatim,
    Scissors,
}

#[derive(Clone, Copy)]
pub(crate) enum CommitKind {
    New,
    Amend,
    MergeContinue,
    Merge,
    PickContinue,
    Pick,
    RevertContinue,
    Revert,
    Replay,
}

pub(crate) struct HookPolicy {
    pub pre: Option<HookName>,
    pub prepare: Option<PrepareSource>,
    pub commit_msg: bool,
    pub post_commit: bool,
}

pub(crate) enum PrepareSource {
    Message,
    Merge,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct RawIdentity {
    pub name: Vec<u8>,
    pub email: Vec<u8>,
    pub seconds: i64,
    pub offset: Vec<u8>,
}

impl RawIdentity {
    pub(crate) fn from_signature(signature: &git2::Signature<'_>) -> Self {
        let time = signature.when();
        let minutes = time.offset_minutes().abs();
        Self {
            name: signature.name_bytes().to_vec(),
            email: signature.email_bytes().to_vec(),
            seconds: time.seconds(),
            offset: format!(
                "{}{:02}{:02}",
                time.sign(),
                minutes / MINUTES_PER_HOUR,
                minutes % MINUTES_PER_HOUR
            )
            .into_bytes(),
        }
    }

    pub(crate) fn from_commit_author_utf8(commit: &git2::Commit<'_>) -> Result<Self, Error> {
        let mut identity = Self::from_signature(&commit.author());
        let encoding = commit.message_encoding().map_err(|error| git_err(OPERATION, error))?;
        if encoding.is_some() {
            for value in [&mut identity.name, &mut identity.email] {
                *value = crate::log_text::decode_bytes(value, encoding).into_owned().into_bytes();
            }
        }
        Ok(identity)
    }

    pub(crate) fn bytes(&self) -> Result<Vec<u8>, Error> {
        if self.name.iter().chain(&self.email).any(|byte| matches!(byte, 0 | b'\n' | b'<' | b'>')) {
            return Err(failure(BAD_IDENTITY));
        }
        self.offset_minutes()?;
        let mut bytes = self.name.clone();
        bytes.extend_from_slice(b" <");
        bytes.extend_from_slice(&self.email);
        bytes.extend_from_slice(format!("> {} ", self.seconds).as_bytes());
        bytes.extend_from_slice(&self.offset);
        Ok(bytes)
    }

    fn offset_minutes(&self) -> Result<i32, Error> {
        let offset = std::str::from_utf8(&self.offset).map_err(|_| failure(BAD_IDENTITY))?;
        if offset.len() != 5
            || !matches!(offset.as_bytes()[0], b'+' | b'-')
            || !offset.as_bytes()[1..].iter().all(u8::is_ascii_digit)
        {
            return Err(failure(BAD_IDENTITY));
        }
        let hours: i32 = offset[1..3].parse().map_err(|_| failure(BAD_IDENTITY))?;
        let minutes: i32 = offset[3..].parse().map_err(|_| failure(BAD_IDENTITY))?;
        let total = hours * MINUTES_PER_HOUR + minutes;
        if minutes >= MINUTES_PER_HOUR || total > MAX_OFFSET_MINUTES {
            return Err(failure(BAD_IDENTITY));
        }
        Ok(if offset.starts_with('-') { -total } else { total })
    }

    fn signature(&self, repo: &Repository, oid: Oid) -> Result<git2::Signature<'static>, Error> {
        let commit = repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
        let signature = commit.committer();
        if Self::from_signature(&signature) == *self {
            return Ok(signature.to_owned());
        }
        let offset = self.offset_minutes()?;
        let name = std::str::from_utf8(&self.name).map_err(|_| failure(BAD_IDENTITY))?;
        let email = std::str::from_utf8(&self.email).map_err(|_| failure(BAD_IDENTITY))?;
        git2::Signature::new(name, email, &git2::Time::new(self.seconds, offset))
            .map_err(|error| git_err(OPERATION, error))
    }
}

pub(crate) struct CommitDraft {
    pub tree: Oid,
    pub parents: Vec<Oid>,
    pub author: RawIdentity,
    pub committer: RawIdentity,
    pub message: Vec<u8>,
    pub encoding: Option<String>,
    pub extra_headers: Vec<(String, Vec<u8>)>,
    pub sign: bool,
}

pub(crate) fn write_commit_object(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    draft: &CommitDraft,
    checkpoint: Option<&dyn Fn() -> Result<(), Error>>,
) -> Result<Oid, Error> {
    write_signed_by(repo, repo, policy, draft, checkpoint)
}

fn write_signed_by(
    repo: &Repository,
    signing: &Repository,
    policy: GitEnvironmentPolicy,
    draft: &CommitDraft,
    checkpoint: Option<&dyn Fn() -> Result<(), Error>>,
) -> Result<Oid, Error> {
    if draft.message.contains(&0) {
        return Err(failure(EMPTY_MESSAGE));
    }
    if let Some(checkpoint) = checkpoint {
        checkpoint()?;
    }
    repo.find_tree(draft.tree).map_err(|error| git_err(OPERATION, error))?;
    for parent in &draft.parents {
        repo.find_commit(*parent).map_err(|error| git_err(OPERATION, error))?;
    }
    let mut bytes = format!("tree {}\n", draft.tree).into_bytes();
    for parent in &draft.parents {
        bytes.extend_from_slice(format!("parent {parent}\n").as_bytes());
    }
    for (name, identity) in [("author", &draft.author), ("committer", &draft.committer)] {
        bytes.extend_from_slice(name.as_bytes());
        bytes.push(b' ');
        bytes.extend_from_slice(&identity.bytes()?);
        bytes.push(b'\n');
    }
    if let Some(encoding) = &draft.encoding
        && !encoding.eq_ignore_ascii_case("utf-8")
        && !encoding.eq_ignore_ascii_case("utf8")
    {
        if encoding.bytes().any(|byte| byte.is_ascii_control()) {
            return Err(failure("invalid commit encoding header"));
        }
        append_header(&mut bytes, "encoding", encoding.as_bytes())?;
    }
    for (name, value) in &draft.extra_headers {
        if !SIGNATURE_HEADERS.contains(&name.as_str()) {
            append_header(&mut bytes, name, value)?;
        }
    }
    let mut payload = bytes.clone();
    payload.push(b'\n');
    payload.extend_from_slice(&draft.message);
    if draft.sign {
        let config = signing.config().map_err(|error| git_err(OPERATION, error))?;
        let committer = format!(
            "{} <{}>",
            String::from_utf8_lossy(&draft.committer.name),
            String::from_utf8_lossy(&draft.committer.email)
        );
        let signer = Signer::configured(&config, &committer).map_err(signing_failure)?;
        let signature =
            signer.sign(signing, policy, &payload, checkpoint).map_err(signing_failure)?;
        let header = if repo.object_format() == git2::ObjectFormat::Sha256 {
            "gpgsig-sha256"
        } else {
            "gpgsig"
        };
        let signature =
            signature.strip_suffix(b"\n").map_or(signature.as_slice(), |signature| signature);
        let mut indented = Vec::new();
        for (index, line) in signature.split(|byte| *byte == b'\n').enumerate() {
            if index != 0 {
                indented.extend_from_slice(b"\n ");
            }
            indented.extend_from_slice(line);
        }
        append_header(&mut bytes, header, &indented)?;
        bytes.push(b'\n');
        bytes.extend_from_slice(&draft.message);
        payload = bytes;
    }
    repo.odb()
        .and_then(|odb| odb.write(ObjectType::Commit, &payload))
        .map_err(|error| git_err(OPERATION, error))
}

// source configures signing, target receives the object.
pub(crate) fn rewrite_commit(
    source: &Repository,
    target: &Repository,
    policy: GitEnvironmentPolicy,
    (author, committer): (&git2::Signature<'_>, &git2::Signature<'_>),
    message: &[u8],
    tree: Oid,
    parents: Vec<Oid>,
) -> Result<Oid, Error> {
    let config = source.config().map_err(|error| git_err(OPERATION, error))?;
    let draft = CommitDraft {
        tree,
        parents,
        author: RawIdentity::from_signature(author),
        committer: RawIdentity::from_signature(committer),
        message: message.to_vec(),
        encoding: None,
        extra_headers: Vec::new(),
        sign: signing_wanted(&config, SignedObject::Commit)?,
    };
    write_signed_by(target, source, policy, &draft, None)
}

pub(crate) fn sign_rewritten(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    tips: &mut [&mut Oid],
) -> Result<HashMap<Oid, Oid>, Error> {
    let failed = |error| git_err(OPERATION, error);
    let config = repo.config().map_err(failed)?;
    if tips.is_empty() || !signing_wanted(&config, SignedObject::Commit)? {
        return Ok(HashMap::new());
    }
    let committer = identity(repo, policy, false, None)?;
    let mut walk = repo.revwalk().map_err(failed)?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE).map_err(failed)?;
    for tip in tips.iter() {
        walk.push(**tip).map_err(failed)?;
    }
    for glob in PUBLISHED_REF_GLOBS {
        walk.hide_glob(glob).map_err(failed)?;
    }
    let moved = rewrite_commits(repo, policy, walk, |original, remapped, kept| {
        Ok((remapped || !is_signed(original)).then(|| CommitDraft {
            committer: committer.clone(),
            sign: true,
            ..kept
        }))
    })?;
    for tip in tips {
        if let Some(new) = moved.get(&**tip) {
            **tip = *new;
        }
    }
    Ok(moved)
}

pub(crate) fn is_signed(commit: &Commit<'_>) -> bool {
    SIGNATURE_HEADERS.iter().any(|header| commit.header_field_bytes(header).is_ok())
}

pub(crate) fn rewrite_commits(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    walk: Revwalk<'_>,
    mut redraft: impl FnMut(&Commit<'_>, bool, CommitDraft) -> Result<Option<CommitDraft>, Error>,
) -> Result<HashMap<Oid, Oid>, Error> {
    let failed = |error| git_err(OPERATION, error);
    let mut moved = HashMap::<Oid, Oid>::new();
    for oid in walk {
        let original = repo.find_commit(oid.map_err(failed)?).map_err(failed)?;
        let remapped = original.parent_ids().any(|parent| moved.contains_key(&parent));
        let parents = original
            .parent_ids()
            .map(|parent| match moved.get(&parent) {
                Some(new) => *new,
                None => parent,
            })
            .collect();
        let kept = CommitDraft {
            tree: original.tree_id(),
            parents,
            author: RawIdentity::from_signature(&original.author()),
            committer: RawIdentity::from_signature(&original.committer()),
            message: original.message_raw_bytes().to_vec(),
            encoding: original.message_encoding().map_err(failed)?.map(str::to_owned),
            extra_headers: extra_headers(&original)?,
            sign: false,
        };
        if let Some(draft) = redraft(&original, remapped, kept)? {
            moved.insert(original.id(), write_commit_object(repo, policy, &draft, None)?);
        }
    }
    Ok(moved)
}

fn append_header(bytes: &mut Vec<u8>, name: &str, value: &[u8]) -> Result<(), Error> {
    if name.is_empty()
        || name.bytes().any(|byte| byte.is_ascii_whitespace() || byte == 0)
        || value.contains(&0)
        || value.split(|byte| *byte == b'\n').skip(1).any(|line| !line.starts_with(b" "))
    {
        return Err(failure("invalid commit header"));
    }
    bytes.extend_from_slice(name.as_bytes());
    bytes.push(b' ');
    bytes.extend_from_slice(value);
    bytes.push(b'\n');
    Ok(())
}

pub(crate) fn identity(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    author: bool,
    date: Option<&str>,
) -> Result<RawIdentity, Error> {
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    let role = if author { "author" } else { "committer" };
    let environment_role = if author { "AUTHOR" } else { "COMMITTER" };
    let field = |field: &str| -> Result<Vec<u8>, Error> {
        if policy == GitEnvironmentPolicy::HonourCaller
            && let Some(value) =
                std::env::var_os(format!("GIT_{environment_role}_{}", field.to_ascii_uppercase()))
        {
            use std::os::unix::ffi::OsStringExt;
            return Ok(value.into_vec());
        }
        for key in [format!("{role}.{field}"), format!("user.{field}")] {
            match config.get_entry(&key) {
                Ok(value) if value.has_value() => return Ok(value.value_bytes().to_vec()),
                Ok(_) => return Err(failure(BAD_IDENTITY)),
                Err(error) if error.code() == ErrorCode::NotFound => {}
                Err(error) => return Err(git_err(OPERATION, error)),
            }
        }
        if field == "email"
            && policy == GitEnvironmentPolicy::HonourCaller
            && let Some(value) = std::env::var_os("EMAIL")
        {
            use std::os::unix::ffi::OsStringExt;
            return Ok(value.into_vec());
        }
        Err(failure(BAD_IDENTITY))
    };
    let now = git2::Signature::now("GitVane", "gitvane@example.invalid")
        .map_err(|error| git_err(OPERATION, error))?;
    let mut identity = RawIdentity::from_signature(&now);
    identity.name = field("name")?;
    identity.email = field("email")?;
    let crud = |byte: &u8| {
        byte.is_ascii_control() || byte.is_ascii_whitespace() || b".,:;<>\"\\'".contains(byte)
    };
    for value in [&mut identity.name, &mut identity.email] {
        let start = value.iter().position(|byte| !crud(byte));
        let end = value.iter().rposition(|byte| !crud(byte));
        *value = match (start, end) {
            (Some(start), Some(end)) => value[start..=end].to_vec(),
            _ => Vec::new(),
        };
        value.retain(|byte| !matches!(byte, b'<' | b'>' | b'\n'));
    }
    let inherited_date = if policy == GitEnvironmentPolicy::HonourCaller && date.is_none() {
        match std::env::var(format!("GIT_{environment_role}_DATE")) {
            Ok(value) => Some(value),
            Err(std::env::VarError::NotPresent) => None,
            Err(error) => return Err(failure(&error.to_string())),
        }
    } else {
        None
    };
    if let Some(date) = date.or(inherited_date.as_deref()) {
        set_date(&mut identity, date)?;
    }
    if identity.name.is_empty() {
        return Err(failure(BAD_IDENTITY));
    }
    identity.bytes()?;
    Ok(identity)
}

pub(crate) fn set_date(identity: &mut RawIdentity, date: &str) -> Result<(), Error> {
    identity.seconds =
        git2::Time::parse_seconds(date).map_err(|error| git_err(OPERATION, error))?;
    let date = date.trim();
    let offset = date.rfind(['+', '-']).and_then(|position| {
        let candidate = &date[position..];
        if (candidate.len() == 5 || candidate.len() == 6)
            && candidate[1..].bytes().all(|byte| byte.is_ascii_digit() || byte == b':')
        {
            Some(candidate.replace(':', ""))
        } else {
            None
        }
    });
    if let Some(offset) = offset {
        identity.offset = offset.into_bytes();
    } else if let Some(hours) = named_offset(date) {
        let sign = if hours < 0 { '-' } else { '+' };
        identity.offset = format!("{sign}{:02}00", hours.abs()).into_bytes();
    } else {
        let local = crate::commit::author_signature_at(
            "date".to_owned(),
            "date@example.test".to_owned(),
            identity.seconds,
        )?;
        let time = git2::Time::new(identity.seconds, local.offset_minutes);
        let signature = git2::Signature::new("date", "date@example.test", &time)
            .map_err(|error| git_err(OPERATION, error))?;
        identity.offset = RawIdentity::from_signature(&signature).offset;
    }
    identity.bytes()?;
    Ok(())
}

fn named_offset(date: &str) -> Option<i32> {
    date.split(|character: char| !character.is_ascii_alphabetic()).rev().find_map(|token| {
        match token.to_ascii_uppercase().as_str() {
            "IDLW" => Some(-12),
            "NT" => Some(-11),
            "CAT" | "HST" => Some(-10),
            "HDT" | "YST" => Some(-9),
            "YDT" | "PST" => Some(-8),
            "PDT" | "MST" => Some(-7),
            "MDT" | "CST" => Some(-6),
            "CDT" | "EST" => Some(-5),
            "EDT" => Some(-4),
            "AST" => Some(-3),
            "ADT" => Some(-2),
            "WAT" => Some(-1),
            "GMT" | "UTC" | "Z" | "WET" => Some(0),
            "BST" | "CET" | "MET" | "MEWT" | "FWT" => Some(1),
            "MEST" | "CEST" | "MESZ" | "FST" | "EET" => Some(2),
            "EEST" => Some(3),
            "WAST" => Some(7),
            "WADT" | "CCT" => Some(8),
            "JST" => Some(9),
            "EAST" | "GST" => Some(10),
            "EADT" => Some(11),
            "NZT" | "NZST" | "IDLE" => Some(12),
            "NZDT" => Some(13),
            _ => None,
        }
    })
}

pub(crate) struct HeadSnapshot {
    pub oid: Option<Oid>,
    symbolic: Option<String>,
}

impl HeadSnapshot {
    pub(crate) fn read(repo: &Repository) -> Result<Self, Error> {
        let head = repo.find_reference("HEAD").map_err(|error| git_err(OPERATION, error))?;
        let symbolic =
            head.symbolic_target().map_err(|error| git_err(OPERATION, error))?.map(str::to_owned);
        let oid = match head.resolve() {
            Ok(reference) => Some(
                reference
                    .target()
                    .ok_or_else(|| failure("HEAD does not resolve to a direct reference"))?,
            ),
            Err(error)
                if symbolic.is_some()
                    && matches!(error.code(), ErrorCode::NotFound | ErrorCode::UnbornBranch) =>
            {
                None
            }
            Err(error) => return Err(git_err(OPERATION, error)),
        };
        Ok(Self { oid, symbolic })
    }
}

fn move_head(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    new: Oid,
    expected: HeadSnapshot,
    who: &RawIdentity,
    reflog: &[u8],
) -> Result<(), Error> {
    let mut transaction = crate::ref_transaction::transaction(repo, policy, OPERATION)?;
    transaction.lock_ref("HEAD")?;
    let head = repo.find_reference("HEAD").map_err(|error| git_err(OPERATION, error))?;
    let branch =
        head.symbolic_target().map_err(|error| git_err(OPERATION, error))?.map(str::to_owned);
    if branch != expected.symbolic {
        return Err(failure("HEAD changed its symbolic target while preparing the commit"));
    }
    if let Some(branch) = &branch {
        transaction.lock_ref(branch)?;
        match repo.find_reference(branch) {
            Ok(reference) if reference.symbolic_target_bytes().is_some() => {
                return Err(failure("HEAD branch is another symbolic reference"));
            }
            Ok(_) => {}
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(git_err(OPERATION, error)),
        }
    }
    let current = HeadSnapshot::read(repo)?.oid;
    if current != expected.oid {
        let zero = crate::validation::repository_zero_oid(repo)
            .map_err(|error| git_err(OPERATION, error))?;
        return Err(Error::RefOldValueMismatch {
            ref_name: "HEAD".to_owned(),
            expected: match expected.oid {
                Some(oid) => oid,
                None => zero,
            }
            .to_string(),
            actual: current.map(|oid| oid.to_string()),
        });
    }
    let signature = who.signature(repo, new)?;
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    let log_new = match optional(&config, "core.logAllRefUpdates")? {
        None => !repo.is_bare(),
        Some(value) if value.eq_ignore_ascii_case("always") => true,
        Some(value) => Config::parse_bool(&value).map_err(|error| git_err(OPERATION, error))?,
    };
    match branch {
        Some(branch) => {
            let old = transaction.locked_target(&branch)?;
            let old = match old {
                Some(oid) => oid,
                None => crate::validation::repository_zero_oid(repo)
                    .map_err(|error| git_err(OPERATION, error))?,
            };
            transaction.set_target(&branch, new, Some(&signature), reflog)?;
            if log_new
                || repo.reference_has_log(&branch).map_err(|error| git_err(OPERATION, error))?
            {
                let log = moved_log(repo, &branch, (old, new), &signature, reflog)?;
                transaction.set_reflog(&branch, log)?;
            }
            transaction.set_symbolic_target("HEAD", &branch, Some(&signature), reflog)?;
            if log_new
                || repo.reference_has_log("HEAD").map_err(|error| git_err(OPERATION, error))?
            {
                let log = moved_log(repo, "HEAD", (old, new), &signature, reflog)?;
                transaction.set_reflog("HEAD", log)?;
            }
        }
        None => transaction.set_target("HEAD", new, Some(&signature), reflog)?,
    }
    transaction.finish()?;
    Ok(())
}

// libgit2 takes an entry's old id from the entry before it
fn moved_log<'repo>(
    repo: &'repo Repository,
    name: &str,
    (old, new): (Oid, Oid),
    who: &Signature<'_>,
    message: &[u8],
) -> Result<Reflog<'repo>, Error> {
    let mut log = repo.reflog(name).map_err(|error| git_err(OPERATION, error))?;
    log.append_bytes(old, who, None).map_err(|error| git_err(OPERATION, error))?;
    log.append_bytes(new, who, Some(message)).map_err(|error| git_err(OPERATION, error))?;
    log.remove(1, false).map_err(|error| git_err(OPERATION, error))?;
    Ok(log)
}

pub(crate) type BeforeMove<'a> = &'a mut dyn FnMut(Oid) -> Result<(), Error>;

pub(crate) struct CommitRequestDraft<'a> {
    pub kind: CommitKind,
    pub parents: Vec<Oid>,
    pub author: Option<RawIdentity>,
    pub committer: Option<RawIdentity>,
    pub committer_date: Option<&'a str>,
    pub message: Vec<u8>,
    pub clean_up: CleanUp,
    pub hooks: HookPolicy,
    pub allow_empty: bool,
    pub allow_empty_message: bool,
    pub reflog: Vec<u8>,
    // A true merge of an annotated tag carries the tag's raw headers (mergetag)
    // onto the new commit; every other caller leaves this empty.
    pub extra_headers: Vec<(String, Vec<u8>)>,
}

pub(crate) struct WrittenCommit {
    pub oid: Oid,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub local_changes: Option<SwitchReturnOutcome>,
}

fn is_fast_replay(kind: CommitKind) -> bool {
    matches!(kind, CommitKind::Pick | CommitKind::Revert | CommitKind::Merge | CommitKind::Replay)
}

fn retains_auto_merge(kind: CommitKind) -> bool {
    matches!(kind, CommitKind::Pick | CommitKind::Revert | CommitKind::Replay)
}

pub(crate) fn commit_index(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    request: CommitRequestDraft<'_>,
) -> Result<WrittenCommit, Error> {
    commit_index_at(repo, policy, request, HeadSnapshot::read(repo)?, &mut |_| Ok(()))
}

pub(crate) fn commit_index_at(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    request: CommitRequestDraft<'_>,
    snapshot: HeadSnapshot,
    before_move: BeforeMove<'_>,
) -> Result<WrittenCommit, Error> {
    let change = OpenChange::begin(OPERATION)?;
    let expected = snapshot.oid;
    let own_process = !is_fast_replay(request.kind);
    if own_process {
        drop(IndexLock::take(repo, OPERATION)?);
    }
    let committer = match request.committer {
        Some(committer) => committer,
        None => identity(repo, policy, false, request.committer_date)?,
    };
    let author = match request.author {
        Some(author) => author,
        None => identity(repo, policy, true, None)?,
    };
    if own_process && author.name.is_empty() {
        return Err(failure(BAD_IDENTITY));
    }
    let _environment =
        own_process.then(|| commit_hook_environment(&author, request.committer_date));
    let mut hooks = CommitHooks { repo, policy, stderr: Vec::new() };
    let mut index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    index.read(true).map_err(|error| git_err(OPERATION, error))?;
    if index.has_conflicts() {
        return Err(failure("repository has unresolved conflicts"));
    }
    if let Some(pre) = request.hooks.pre {
        hooks.run(pre, Vec::new(), None, true)?;
        index.read(true).map_err(|error| git_err(OPERATION, error))?;
    }
    let tree = crate::commit::staged_tree(repo, |error| git_err(OPERATION, error))?;
    let unchanged = match request.parents.first() {
        Some(parent) => {
            repo.find_commit(*parent).map_err(|error| git_err(OPERATION, error))?.tree_id()
                == tree.id()
        }
        None => tree.is_empty(),
    };
    if unchanged && !request.allow_empty && request.parents.len() < 2 {
        let reason =
            if matches!(request.kind, CommitKind::Amend) { EMPTY_AMEND } else { EMPTY_INDEX };
        return Err(Error::Validation { reason: reason.to_owned() });
    }
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    let configured_mode = cleanup_mode(&config, request.clean_up)?;
    let mode = if matches!(request.clean_up, CleanUp::Default)
        && matches!(configured_mode, CleanUp::Scissors)
    {
        CleanUp::Whitespace
    } else {
        configured_mode
    };
    let comment = comment_string(&config, &request.message)?;
    let message_path = repo.path().join(EDIT_MESSAGE);
    let mut initial_message = request.message;
    if !matches!(mode, CleanUp::Verbatim) && !initial_message.ends_with(b"\n") {
        initial_message.push(b'\n');
    }
    let initial_message = if matches!(mode, CleanUp::Verbatim) {
        initial_message
    } else {
        clean_message(&initial_message, CleanUp::Whitespace, &comment)
    };
    let hook_needs_message_file = (request.hooks.prepare.is_some()
        && hook_installed(repo, policy, HookName::PrepareCommitMsg)?)
        || (request.hooks.commit_msg && hook_installed(repo, policy, HookName::CommitMsg)?);
    let persist_edit_message = own_process || hook_needs_message_file;
    let message = if persist_edit_message {
        crate::atomic_write::publish(&message_path, &initial_message, false)
            .map_err(|error| failure(&error.to_string()))?;
        if let Some(source) = request.hooks.prepare {
            let mut arguments = vec![message_path.as_os_str().to_owned()];
            match source {
                PrepareSource::Message => arguments.push("message".into()),
                PrepareSource::Merge => arguments.push("merge".into()),
            }
            hooks.run(HookName::PrepareCommitMsg, arguments, None, true)?;
        }
        if request.hooks.commit_msg {
            hooks.run(
                HookName::CommitMsg,
                vec![message_path.as_os_str().to_owned()],
                None,
                true,
            )?;
        }
        let file = fs::File::open(&message_path).map_err(|error| failure(&error.to_string()))?;
        let mut message = Vec::new();
        std::io::Read::read_to_end(
            &mut std::io::Read::take(file, MAX_MESSAGE_BYTES + 1),
            &mut message,
        )
        .map_err(|error| failure(&error.to_string()))?;
        if message.len() as u64 > MAX_MESSAGE_BYTES {
            return Err(failure("commit message exceeds the maximum length"));
        }
        clean_message(&message, mode, &comment)
    } else {
        clean_message(&initial_message, mode, &comment)
    };
    if message.contains(&0) {
        return Err(failure(EMPTY_MESSAGE));
    }
    if message.is_empty()
        && !matches!(request.clean_up, CleanUp::Verbatim)
        && !request.allow_empty_message
    {
        return Err(failure(EMPTY_MESSAGE));
    }
    let mut extra_headers = if matches!(request.kind, CommitKind::Amend) {
        let old = expected.ok_or_else(|| failure("cannot amend an unborn HEAD"))?;
        extra_headers(&repo.find_commit(old).map_err(|error| git_err(OPERATION, error))?)?
    } else {
        Vec::new()
    };
    extra_headers.extend(request.extra_headers);
    let encoding = optional(&config, "i18n.commitEncoding")?;
    let draft = CommitDraft {
        tree: tree.id(),
        parents: request.parents,
        author,
        committer,
        message,
        encoding,
        extra_headers,
        sign: signing_wanted(&config, SignedObject::Commit)?,
    };
    let oid = write_commit_object(repo, policy, &draft, None)?;
    let reflog = if request.reflog.is_empty() {
        let action = match request.kind {
            CommitKind::Amend => "commit (amend)",
            CommitKind::Merge | CommitKind::MergeContinue => "commit (merge)",
            CommitKind::PickContinue if repo.path().join(REBASE_MERGE_DIRECTORY).is_dir() => {
                "commit (rebase)"
            }
            CommitKind::Pick | CommitKind::PickContinue => "commit (cherry-pick)",
            _ if expected.is_none() => "commit (initial)",
            _ => "commit",
        };
        let action = match std::env::var("GIT_REFLOG_ACTION") {
            Ok(value) => value,
            Err(std::env::VarError::NotPresent) => action.to_owned(),
            Err(error) => return Err(failure(&error.to_string())),
        };
        let mut bytes = format!("{action}: ").into_bytes();
        bytes.extend_from_slice(&reflog_subject(&draft.message));
        bytes
    } else {
        request.reflog
    };
    before_move(oid)?;
    move_head(repo, policy, oid, snapshot, &draft.committer, &reflog)?;
    let held = crate::git_environment::hold_process_stop();
    match crate::tree_merge::rerere::run(repo, policy) {
        Ok(messages) => {
            for message in messages {
                hooks.stderr.extend_from_slice(message.as_bytes());
                hooks.stderr.push(b'\n');
            }
        }
        Err(error) => hooks.stderr.extend_from_slice(format!("warning: {error}\n").as_bytes()),
    }
    crate::operation_state::clear_branch_state(repo, policy, !retains_auto_merge(request.kind))?;
    if request.hooks.post_commit {
        crate::git_environment::with_process_stop(held.stop(), || {
            hooks.run(HookName::PostCommit, Vec::new(), None, false)
        })?;
    }
    if matches!(request.kind, CommitKind::Amend) {
        let old = expected.ok_or_else(|| failure("cannot amend an unborn HEAD"))?;
        let identities = NotesRewrite::Amend { author: &draft.author, committer: &draft.committer };
        for warning in rewrite_notes(repo, policy, &identities, &[(old, oid)]) {
            hooks.stderr.extend_from_slice(format!("warning: {warning}\n").as_bytes());
        }
        let input = format!("{old} {oid}\n");
        hooks.run(HookName::PostRewrite, vec!["amend".into()], Some(input.as_bytes()), false)?;
    }
    let mut local_changes = None;
    if own_process {
        match return_merge_autostash(repo, policy) {
            Ok(returned) => local_changes = returned,
            Err(error) => hooks.stderr.extend_from_slice(format!("{error}\n").as_bytes()),
        }
    }
    if let Some(detail) = local_changes.as_ref().and_then(|kept| kept.detail.as_ref()) {
        hooks.stderr.extend_from_slice(format!("{detail}\n").as_bytes());
    }
    change.complete();
    Ok(WrittenCommit { oid, stdout: Vec::new(), stderr: hooks.stderr, local_changes })
}

fn return_merge_autostash(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
) -> Result<Option<SwitchReturnOutcome>, Error> {
    if !crate::operation_state::has_merge_autostash(repo)? {
        return Ok(None);
    }
    let path = repo
        .workdir()
        .and_then(std::path::Path::to_str)
        .ok_or_else(|| failure("the saved changes need a worktree with a UTF-8 path"))?;
    let mut worktree = crate::caller_config::open(path, policy)?;
    crate::promisor::attach(&worktree, policy)?;
    let returned = crate::merge::apply_pending_merge_autostash(&mut worktree, policy)?;
    repo.index()
        .and_then(|mut index| index.read(true))
        .map_err(|error| git_err(OPERATION, error))?;
    Ok(returned)
}

pub(crate) fn commit_hook_environment(author: &RawIdentity, date: Option<&str>) -> HookEnvironment {
    use std::os::unix::ffi::OsStringExt;
    let when = format!("@{} {}", author.seconds, String::from_utf8_lossy(&author.offset));
    HookEnvironment::add(
        [
            ("GIT_AUTHOR_NAME", OsString::from_vec(author.name.clone())),
            ("GIT_AUTHOR_EMAIL", OsString::from_vec(author.email.clone())),
            ("GIT_AUTHOR_DATE", OsString::from(when)),
        ]
        .into_iter()
        .chain(date.map(|date| ("GIT_COMMITTER_DATE", OsString::from(date)))),
    )
}

struct CommitHooks<'a> {
    repo: &'a Repository,
    policy: GitEnvironmentPolicy,
    stderr: Vec<u8>,
}

impl CommitHooks<'_> {
    fn run(
        &mut self,
        name: HookName,
        arguments: Vec<OsString>,
        input: Option<&[u8]>,
        required: bool,
    ) -> Result<(), Error> {
        let label = name.file_name();
        let outcome = run_hook(
            self.repo,
            self.policy,
            HookCall { name, arguments, input, environment: Vec::new() },
            None,
        );
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) if !required => {
                self.stderr.extend_from_slice(format!("{error}\n").as_bytes());
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        match outcome {
            HookOutcome::Absent => {}
            HookOutcome::Ignored(IgnoredHook { path, output }) => {
                if let Some(output) = output {
                    self.stderr.extend_from_slice(&output.stdout);
                    self.stderr.extend_from_slice(&output.stderr);
                }
                self.stderr.extend_from_slice(
                    format!(
                        "hint: The '{}' hook was ignored because it's not set as executable.\n",
                        path.display()
                    )
                    .as_bytes(),
                );
            }
            HookOutcome::Passed(output) | HookOutcome::Refused(output) => {
                self.stderr.extend_from_slice(&output.stdout);
                self.stderr.extend_from_slice(&output.stderr);
                if required && !output.status.success() {
                    let code = match output.status.code() {
                        Some(code) => code,
                        None => HOOK_TERMINATED_STATUS,
                    };
                    let prefix = format!("{label} hook exited with status {code}: ");
                    let budget = crate::command_failure::MAX_ERROR_CHARS
                        .saturating_sub(prefix.chars().count());
                    let detail = crate::command_failure::printable(
                        &crate::command_failure::bounded_failure_detail(
                            &output.stdout,
                            &output.stderr,
                            budget,
                        ),
                    );
                    return Err(Error::Commit {
                        cause: CommitCause::HookRejected,
                        detail: format!("{prefix}{detail}"),
                    });
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn optional(config: &Config, key: &str) -> Result<Option<String>, Error> {
    match config.get_string(key) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn cleanup_mode(config: &Config, requested: CleanUp) -> Result<CleanUp, Error> {
    if !matches!(requested, CleanUp::Default) {
        return Ok(requested);
    }
    match optional(config, "commit.cleanup")?.as_deref() {
        None | Some("default" | "whitespace") => Ok(CleanUp::Whitespace),
        Some("strip") => Ok(CleanUp::Strip),
        Some("verbatim") => Ok(CleanUp::Verbatim),
        Some("scissors") => Ok(CleanUp::Scissors),
        Some(_) => Err(failure("invalid commit.cleanup value")),
    }
}

pub(crate) fn comment_string(config: &Config, message: &[u8]) -> Result<String, Error> {
    let configured = match optional(config, "core.commentString")? {
        Some(value) => Some(value),
        None => optional(config, "core.commentChar")?,
    };
    match configured.as_deref() {
        None => Ok("#".to_owned()),
        Some("auto") => {
            for candidate in b"#;@!$%^&|:" {
                if !message.split(|byte| *byte == b'\n').any(|line| line.first() == Some(candidate))
                {
                    return Ok(char::from(*candidate).to_string());
                }
            }
            Err(failure("unable to select an unused comment character"))
        }
        Some(value) if !value.is_empty() && !value.contains(['\n', '\r', '\0']) => {
            Ok(value.to_owned())
        }
        Some(_) => Err(failure("invalid commit comment string")),
    }
}

fn extra_headers(commit: &git2::Commit<'_>) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let mut headers: Vec<(String, Vec<u8>)> = Vec::new();
    for line in
        commit.raw_header_bytes().split(|byte| *byte == b'\n').filter(|line| !line.is_empty())
    {
        if line.starts_with(b" ") {
            let (_, value) =
                headers.last_mut().ok_or_else(|| failure("invalid continued commit header"))?;
            value.push(b'\n');
            value.extend_from_slice(line);
        } else {
            let split = line
                .iter()
                .position(|byte| *byte == b' ')
                .ok_or_else(|| failure("invalid commit header"))?;
            let name =
                std::str::from_utf8(&line[..split]).map_err(|error| failure(&error.to_string()))?;
            headers.push((name.to_owned(), line[split + 1..].to_vec()));
        }
    }
    headers.retain(|(name, _)| {
        !matches!(
            name.as_str(),
            "tree" | "parent" | "author" | "committer" | "encoding" | "gpgsig" | "gpgsig-sha256"
        )
    });
    Ok(headers)
}

fn signing_failure(error: Error) -> Error {
    match error {
        Error::ProgramMissing { .. } | Error::SigningFailed { .. } => failure(&error.to_string()),
        error => error,
    }
}

fn failure(detail: &str) -> Error {
    Error::Commit { detail: detail.to_owned(), cause: CommitCause::Other }
}
