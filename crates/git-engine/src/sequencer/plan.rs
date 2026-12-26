use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use git2::{Commit, ErrorCode, Oid, Repository};
use shared_errors::Error;

use crate::{ref_transaction, repository::git_err, validation::repository_zero_oid};

use super::messages::{abbreviated, pick_todo_line, subject_line};

const OPERATION: &str = "rebase_plan";
const BRANCHES: &str = "refs/heads/";
const ONTO: &str = "onto";
pub(super) const NEW_ROOT: &str = "[new root]";
const BRANCH_POINT: &str = "branch-point";
const LABEL_LIMIT: usize = 233;
const NOTHING_TO_DO: &str = "noop\n";
const HEX_OID_LENGTHS: [usize; 2] = [40, 64];
const UNLABELLED: &str = "a commit of the rebase has no label";

pub(super) struct Request<'a> {
    pub repo: &'a Repository,
    pub upstream: Oid,
    pub original: Oid,
    pub walk: &'a [Oid],
    pub dropped: &'a BTreeSet<Oid>,
    pub branch: &'a str,
    pub update_refs: bool,
    pub folded_labels: bool,
}

pub(super) struct Plan {
    pub todo: String,
    pub update_refs: String,
}

struct Builder<'a> {
    request: &'a Request<'a>,
    branches: HashMap<Oid, BTreeSet<String>>,
    todo: String,
    updates: BTreeMap<String, Oid>,
}

struct Labels {
    folded: bool,
    of: HashMap<Oid, String>,
    used: HashSet<String>,
}

pub(super) fn linear(request: &Request<'_>) -> Result<Plan, Error> {
    let mut builder = Builder::new(request, request.update_refs)?;
    for oid in request.walk {
        let commit = find(request.repo, *oid)?;
        if commit.parent_count() <= 1 && !request.dropped.contains(oid) {
            builder.todo.push_str(&pick_todo_line(&commit)?);
            builder.update_refs_at(*oid)?;
        }
    }
    builder.finish()
}

pub(super) fn with_merges(request: &Request<'_>, rebase_cousins: bool) -> Result<Plan, Error> {
    let repo = request.repo;
    let in_range: HashSet<Oid> = request.walk.iter().copied().collect();
    let base = match repo.merge_base(request.upstream, request.original) {
        Ok(base) => Some(base),
        Err(error) if error.code() == ErrorCode::NotFound => None,
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    let mut builder = Builder::new(request, true)?;
    let mut labels = Labels {
        folded: request.folded_labels,
        of: HashMap::new(),
        used: HashSet::from([ONTO.to_owned()]),
    };
    let mut merge_heads: HashMap<Oid, String> = HashMap::new();
    let mut kept_outside = HashSet::new();
    let mut tips = Vec::new();
    for oid in request.walk {
        let merge = find(repo, *oid)?;
        if merge.parent_count() < 2 || request.dropped.contains(oid) {
            continue;
        }
        let mut heads = String::new();
        for parent in merge.parent_ids().skip(1) {
            let head = if in_range.contains(&parent) {
                if !tips.contains(&parent) {
                    tips.push(parent);
                }
                let branch = builder.branches.get(&parent).and_then(|names| names.last());
                let subject = subject_line(&merge)?;
                let text = match branch.and_then(|name| name.strip_prefix(BRANCHES)) {
                    Some(name) => name,
                    None => merged_branch(&subject),
                };
                labels.assign(&find(repo, parent)?, text)?
            } else {
                kept_outside.insert(parent);
                if Some(parent) == base {
                    ONTO.to_owned()
                } else {
                    abbreviated(&find(repo, parent)?)?
                }
            };
            heads.push(' ');
            heads.push_str(&head);
        }
        merge_heads.insert(*oid, heads);
    }
    tips.push(request.original);
    let mut continued = HashSet::new();
    for oid in request.walk {
        let commit = find(repo, *oid)?;
        if let Some(parent) = commit.parent_ids().next()
            && in_range.contains(&parent)
            && !continued.insert(parent)
        {
            labels.assign(&find(repo, parent)?, BRANCH_POINT)?;
        }
    }
    builder.todo.push_str("label onto\n");
    let mut seen = HashSet::new();
    for tip in tips {
        let mut chain = Vec::new();
        let mut stop = Some(tip);
        while let Some(oid) = stop
            && in_range.contains(&oid)
            && seen.insert(oid)
        {
            chain.push(oid);
            stop = find(repo, oid)?.parent_ids().next();
        }
        let inside = stop.filter(|oid| in_range.contains(oid));
        if chain.is_empty() && inside.is_some() {
            continue;
        }
        let start = match (inside, stop) {
            (Some(oid), _) => described(labels.of(oid)?, &find(repo, oid)?)?,
            (None, None) if !rebase_cousins => NEW_ROOT.to_owned(),
            (None, Some(oid))
                if Some(oid) != base && (!rebase_cousins || kept_outside.contains(&oid)) =>
            {
                let commit = find(repo, oid)?;
                described(&abbreviated(&commit)?, &commit)?
            }
            (None, _) => ONTO.to_owned(),
        };
        builder.todo.push_str(&format!("\nreset {start}\n"));
        for oid in chain.iter().rev() {
            let commit = find(repo, *oid)?;
            if !request.dropped.contains(oid) {
                let line = match merge_heads.get(oid) {
                    Some(heads) => {
                        format!("merge -C {oid}{heads} # {}\n", subject_line(&commit)?)
                    }
                    None => pick_todo_line(&commit)?,
                };
                builder.todo.push_str(&line);
                if request.update_refs {
                    builder.update_refs_at(*oid)?;
                }
            }
            if let Some(label) = labels.of.get(oid) {
                builder.todo.push_str(&format!("label {label}\n"));
            }
        }
    }
    builder.finish()
}

impl<'a> Builder<'a> {
    fn new(request: &'a Request<'a>, read_branches: bool) -> Result<Self, Error> {
        let mut branches: HashMap<Oid, BTreeSet<String>> = HashMap::new();
        if read_branches {
            let failed = |error| git_err(OPERATION, error);
            for reference in request.repo.references_glob("refs/heads/*").map_err(failed)? {
                let reference = reference.map_err(failed)?;
                if let Some(oid) = reference.target() {
                    let name = reference.name().map_err(failed)?.to_owned();
                    branches.entry(oid).or_default().insert(name);
                }
            }
        }
        Ok(Self { request, branches, todo: String::new(), updates: BTreeMap::new() })
    }

    fn update_refs_at(&mut self, oid: Oid) -> Result<(), Error> {
        let Some(names) = self.branches.get(&oid) else { return Ok(()) };
        for name in names.iter().rev().filter(|name| *name != self.request.branch) {
            let branch = name
                .strip_prefix(BRANCHES)
                .ok_or_else(|| Error::Validation { reason: format!("{name} is not a branch") })?;
            match ref_transaction::refuse_checked_out_branch(self.request.repo, branch) {
                Ok(()) => {
                    self.todo.push_str(&format!("update-ref {name}\n\n"));
                    self.updates.insert(name.clone(), oid);
                }
                Err(Error::WorktreeBranchCheckedOut { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<Plan, Error> {
        let zero =
            repository_zero_oid(self.request.repo).map_err(|error| git_err(OPERATION, error))?;
        let todo = if self.todo.is_empty() { NOTHING_TO_DO.to_owned() } else { self.todo };
        let update_refs =
            self.updates.iter().map(|(name, oid)| format!("{name}\n{oid}\n{zero}\n")).collect();
        Ok(Plan { todo, update_refs })
    }
}

impl Labels {
    fn of(&self, oid: Oid) -> Result<&str, Error> {
        self.of
            .get(&oid)
            .map(String::as_str)
            .ok_or_else(|| Error::Validation { reason: UNLABELLED.to_owned() })
    }

    fn assign(&mut self, commit: &Commit<'_>, text: &str) -> Result<String, Error> {
        if let Some(label) = self.of.get(&commit.id()) {
            return Ok(label.clone());
        }
        let mut base = label_text(text);
        if base.is_empty() {
            base = format!("rev-{}", abbreviated(commit)?);
        }
        let mut label = base.clone();
        let mut number = 2;
        while is_full_oid(&label) || !self.used.insert(self.key(&label)) {
            label = format!("{base}-{number}");
            number += 1;
        }
        self.of.insert(commit.id(), label.clone());
        Ok(label)
    }

    fn key(&self, label: &str) -> String {
        if self.folded { label.to_lowercase() } else { label.to_owned() }
    }
}

fn find(repo: &Repository, oid: Oid) -> Result<Commit<'_>, Error> {
    repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))
}

fn described(target: &str, commit: &Commit<'_>) -> Result<String, Error> {
    Ok(format!("{target} # {}", subject_line(commit)?))
}

fn is_full_oid(label: &str) -> bool {
    HEX_OID_LENGTHS.contains(&label.len()) && label.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn merged_branch(subject: &str) -> &str {
    let Some(rest) = subject.strip_prefix("Merge ") else { return subject };
    let mut quoted = rest.split('\'').skip(1);
    if let (Some(name), Some(_)) = (quoted.next(), quoted.next()) {
        return name;
    }
    match rest.strip_prefix("pull request #").and_then(|request| request.split_once(" from ")) {
        Some((_, source)) => source,
        None => subject,
    }
}

fn label_text(text: &str) -> String {
    let mut label = String::new();
    for character in text.chars() {
        if !character.is_ascii() || character.is_ascii_alphanumeric() {
            label.push(character);
        } else if !label.is_empty() && !label.ends_with('-') {
            label.push('-');
        }
    }
    let mut end = label.len().min(LABEL_LIMIT);
    while !label.is_char_boundary(end) {
        end -= 1;
    }
    label.truncate(end);
    label
}
