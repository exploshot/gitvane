use std::collections::{BTreeMap, BTreeSet};

use git2::{Index, Oid, Repository};
use shared_errors::Error;

use crate::{
    GitEnvironmentPolicy,
    commit_writer::{CommitDraft, RawIdentity, identity, optional, write_commit_object},
    discard::index_entry,
    git_environment::{config_values, optional_config},
    repository::git_err,
};

const OPERATION: &str = "rewrite_notes";
const NOTES_PREFIX: &str = "refs/notes/";
const MODE_CONFIG: &str = "notes.rewriteMode";
const MODE_VARIABLE: &str = "GIT_NOTES_REWRITE_MODE";
const REFERENCE_CONFIG: &str = "notes.rewriteRef";
const REFERENCE_VARIABLE: &str = "GIT_NOTES_REWRITE_REF";
const MODES: [(&str, Mode); 4] = [
    ("concatenate", Mode::Concatenate),
    ("overwrite", Mode::Overwrite),
    ("ignore", Mode::KeepExisting),
    ("cat_sort_uniq", Mode::SortedLines),
];

pub(crate) enum NotesRewrite<'a> {
    Amend { author: &'a RawIdentity, committer: &'a RawIdentity },
    Rebase,
}

impl NotesRewrite<'_> {
    fn switch(&self) -> &'static str {
        match self {
            Self::Amend { .. } => "notes.rewrite.amend",
            Self::Rebase => "notes.rewrite.rebase",
        }
    }

    fn subject(&self) -> &'static str {
        match self {
            Self::Amend { .. } => "Notes added by 'git commit --amend'",
            Self::Rebase => "Notes added by 'git notes copy'",
        }
    }
}

type Note = (Vec<u8>, Oid, u32);

#[derive(Clone, Copy)]
enum Mode {
    Concatenate,
    Overwrite,
    KeepExisting,
    SortedLines,
}

// The commits exist already, so a failure here is a warning, as in git.
pub(crate) fn rewrite_notes(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    command: &NotesRewrite<'_>,
    rewritten: &[(Oid, Oid)],
) -> Vec<String> {
    let mut warnings = Vec::new();
    if let Err(error) = rewrite_all(repo, policy, command, rewritten, &mut warnings) {
        warnings.push(error.to_string());
    }
    warnings
}

fn failed(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

fn invalid(detail: String) -> Error {
    Error::Git { operation: OPERATION, detail }
}

fn caller_value(policy: GitEnvironmentPolicy, name: &str) -> Result<Option<String>, Error> {
    if policy != GitEnvironmentPolicy::HonourCaller {
        return Ok(None);
    }
    std::env::var_os(name)
        .map(|value| value.into_string().map_err(|_| invalid(format!("{name} is not UTF-8"))))
        .transpose()
}

fn rewrite_all(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    command: &NotesRewrite<'_>,
    rewritten: &[(Oid, Oid)],
    warnings: &mut Vec<String>,
) -> Result<(), Error> {
    let config = repo.config().map_err(failed)?;
    if optional_config(config.get_bool(command.switch()), OPERATION)? == Some(false) {
        return Ok(());
    }
    let patterns = match caller_value(policy, REFERENCE_VARIABLE)? {
        Some(list) => list.split(':').filter(|name| !name.is_empty()).map(str::to_owned).collect(),
        None => config_values(&config, REFERENCE_CONFIG)?,
    };
    let mut references = BTreeSet::new();
    for pattern in patterns {
        if !pattern.starts_with(NOTES_PREFIX) {
            warnings
                .push(format!("notes in {pattern} are not copied, it is outside {NOTES_PREFIX}"));
            continue;
        }
        for reference in repo.references_glob(&pattern).map_err(failed)? {
            references.insert(reference.map_err(failed)?.name().map_err(failed)?.to_owned());
        }
    }
    if references.is_empty() {
        return Ok(());
    }
    let requested = match caller_value(policy, MODE_VARIABLE)? {
        Some(mode) => Some(mode),
        None => optional(&config, MODE_CONFIG)?,
    };
    let mode = match requested {
        None => Mode::Concatenate,
        Some(name) => match MODES.iter().find(|(known, _)| known.eq_ignore_ascii_case(&name)) {
            Some((_, mode)) => *mode,
            None => {
                warnings.push(format!("unknown mode for copied notes: {name}"));
                Mode::KeepExisting
            }
        },
    };
    let (author, committer) = match command {
        NotesRewrite::Amend { author, committer } => ((*author).clone(), (*committer).clone()),
        NotesRewrite::Rebase => {
            (identity(repo, policy, true, None)?, identity(repo, policy, false, None)?)
        }
    };
    for reference in references {
        let tip = repo.refname_to_id(&reference).map_err(failed)?;
        let Some(tree) = copied_tree(repo, tip, rewritten, mode)? else {
            continue;
        };
        let draft = CommitDraft {
            tree,
            parents: vec![tip],
            author: author.clone(),
            committer: committer.clone(),
            message: format!("{}\n", command.subject()).into_bytes(),
            encoding: None,
            extra_headers: Vec::new(),
            sign: false,
        };
        let commit = write_commit_object(repo, policy, &draft, None)?;
        let reflog = format!("notes: {}", command.subject());
        crate::ref_transaction::update(repo, policy, &reference, Some(commit), tip, &reflog)?;
    }
    Ok(())
}

fn copied_tree(
    repo: &Repository,
    tip: Oid,
    rewritten: &[(Oid, Oid)],
    mode: Mode,
) -> Result<Option<Oid>, Error> {
    let tree = repo.find_commit(tip).and_then(|commit| commit.tree()).map_err(failed)?;
    let mut index = Index::new_ext(repo.object_format()).map_err(failed)?;
    index.read_tree(&tree).map_err(failed)?;
    let mut notes: BTreeMap<Vec<u8>, Note> = index
        .iter()
        .map(|entry| {
            let name = entry.path.iter().copied().filter(|byte| *byte != b'/').collect();
            (name, (entry.path, entry.id, entry.mode))
        })
        .collect();
    let mut is_changed = false;
    for (old, new) in rewritten {
        let Some((source, note, file_mode)) = notes.get(old.to_string().as_bytes()).cloned() else {
            continue;
        };
        let name = new.to_string().into_bytes();
        let (path, note) = match notes.get(&name) {
            Some((path, existing, _)) => match combined(repo, mode, *existing, note)? {
                Some(note) => (path.clone(), note),
                None => continue,
            },
            None => (fanned_out(&source, &name)?, note),
        };
        index.add(&index_entry(path.clone(), note, file_mode)).map_err(failed)?;
        notes.insert(name, (path, note, file_mode));
        is_changed = true;
    }
    is_changed.then(|| index.write_tree_to(repo).map_err(failed)).transpose()
}

fn fanned_out(pattern: &[u8], name: &[u8]) -> Result<Vec<u8>, Error> {
    let mut rest = name.iter();
    pattern
        .iter()
        .map(|byte| if *byte == b'/' { Some(b'/') } else { rest.next().copied() })
        .collect::<Option<_>>()
        .ok_or_else(|| invalid("a note is stored under a name that is too long".to_owned()))
}

fn combined(
    repo: &Repository,
    mode: Mode,
    existing: Oid,
    added: Oid,
) -> Result<Option<Oid>, Error> {
    if existing == added {
        return Ok(None);
    }
    let read = |oid| repo.find_blob(oid).map(|blob| blob.content().to_vec()).map_err(failed);
    let bytes = match mode {
        Mode::KeepExisting => return Ok(None),
        Mode::Overwrite => return Ok(Some(added)),
        Mode::Concatenate => {
            let (mut bytes, added) = (read(existing)?, read(added)?);
            if !bytes.is_empty() && !added.is_empty() {
                if !bytes.ends_with(b"\n") {
                    bytes.push(b'\n');
                }
                bytes.push(b'\n');
            }
            bytes.extend(added);
            bytes
        }
        Mode::SortedLines => {
            let bytes = [read(existing)?, read(added)?].join(&b'\n');
            let lines: BTreeSet<&[u8]> =
                bytes.split(|byte| *byte == b'\n').filter(|line| !line.is_empty()).collect();
            lines.into_iter().flat_map(|line| [line, b"\n"].concat()).collect()
        }
    };
    repo.blob(&bytes).map(Some).map_err(failed)
}
