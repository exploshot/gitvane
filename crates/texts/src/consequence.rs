use shared_types::{
    DeletionLoss, LandedBranch, MAX_CONSEQUENCE_ENTRIES, OperationConsequence, RemoteRewrite,
    SignatureLoss,
};

use crate::age::age_short;
use crate::{Text, copy};

const MAX_NAMED_BRANCHES: usize = 3;
const LIST_SEPARATOR: &str = ", ";

pub fn signature_loss(loss: SignatureLoss) -> Option<String> {
    (!loss.is_none()).then(|| copy::consequence_signatures_lost(loss.commits))
}

pub fn branches_above(branches: &[String]) -> Option<String> {
    (!branches.is_empty())
        .then(|| copy::consequence_branches_above(named_branches(branches.iter().cloned())))
}

fn named_branches(branches: impl ExactSizeIterator<Item = String>) -> String {
    let rest = branches.len().saturating_sub(MAX_NAMED_BRANCHES);
    branches
        .take(MAX_NAMED_BRANCHES)
        .chain((rest > 0).then(|| copy::consequence_more_branches(rest)))
        .collect::<Vec<_>>()
        .join(LIST_SEPARATOR)
}

fn landed(landed: &LandedBranch) -> String {
    let LandedBranch { branch, commit, target, subject } = landed;
    copy::consequence_landed(branch, commit, target, subject)
}

pub fn losses(consequence: &OperationConsequence) -> Vec<String> {
    let capped = consequence.truncated;
    let mut sentences = match &consequence.loss {
        None => Vec::new(),
        Some(DeletionLoss::Branches { merged, published }) => vec![
            match consequence.discarded_commits.len() {
                0 => copy::CONSEQUENCE_NOTHING_LOST.to_owned(),
                lost if capped => copy::consequence_commits_lost_capped(lost),
                lost => copy::consequence_commits_lost(lost),
            },
            merged_line(*merged).to_owned(),
            if *published { copy::CONSEQUENCE_PUBLISHED } else { copy::CONSEQUENCE_NOT_PUBLISHED }
                .to_owned(),
        ],
        Some(DeletionLoss::Tag { commit_reachable }) => vec![
            match commit_reachable {
                Some(true) => copy::CONSEQUENCE_TAG_COMMIT_KEPT,
                Some(false) => copy::CONSEQUENCE_TAG_COMMIT_LOST,
                None => copy::CONSEQUENCE_TAG_COMMIT_UNKNOWN,
            }
            .to_owned(),
        ],
        Some(DeletionLoss::Stash { files, only_copy }) => vec![
            if capped {
                copy::consequence_stash_files_capped(*files)
            } else {
                copy::consequence_stash_files(*files)
            },
            if *only_copy {
                copy::CONSEQUENCE_STASH_ONLY_COPY
            } else {
                copy::CONSEQUENCE_STASH_ALSO_HELD
            }
            .to_owned(),
        ],
        Some(DeletionLoss::Files { files, bytes, unsaved }) => vec![
            if capped {
                copy::consequence_files_capped(*files, bytes)
            } else {
                copy::consequence_files(*files, bytes)
            },
            match *unsaved {
                0 => copy::CONSEQUENCE_FILES_KEPT.to_owned(),
                lost if lost == *files => copy::consequence_files_lost(lost),
                lost => copy::consequence_files_partly_lost(lost),
            },
        ],
    };
    sentences.extend(consequence.landed.iter().map(landed));
    sentences
}

fn merged_line(merged: Option<bool>) -> Text {
    match merged {
        Some(true) => copy::CONSEQUENCE_MERGED,
        Some(false) => copy::CONSEQUENCE_NOT_MERGED,
        None => copy::CONSEQUENCE_MERGED_UNKNOWN,
    }
}

fn sorted_branches(rewrite: &RemoteRewrite) -> Vec<(&String, &usize)> {
    let mut branches = rewrite.branches.iter().collect::<Vec<_>>();
    branches.sort_by_key(|(name, _)| {
        rewrite.rewritten_branch.as_deref() != name.split_once('/').map(|(_, local)| local)
    });
    branches
}

fn places(rewrite: &RemoteRewrite) -> String {
    let single = rewrite.published_commits == 1;
    named_branches(sorted_branches(rewrite).into_iter().map(|(name, count)| {
        if single { name.clone() } else { copy::rewrite_commits_on_branch(count, name) }
    }))
}

fn places_short(rewrite: &RemoteRewrite) -> String {
    match sorted_branches(rewrite).as_slice() {
        [] => String::new(),
        [(name, _)] => (*name).clone(),
        [(name, _), rest @ ..] => copy::consequence_branch_and_more(name, rest.len()),
    }
}

fn published(rewrite: &RemoteRewrite, places: String) -> String {
    match (rewrite.published_commits, rewrite.capped) {
        (1, false) => copy::rewrite_published_one(places),
        (count, false) => copy::rewrite_published(count, places),
        (count, true) => copy::rewrite_published_capped(count, places),
    }
}

fn audience(rewrite: &RemoteRewrite) -> Text {
    match (rewrite.touches_default_branch, rewrite.own_branch) {
        (Some(true), _) => copy::REWRITE_DEFAULT_BRANCH,
        (_, true) => copy::REWRITE_OWN_COMMITS,
        _ => copy::REWRITE_OTHERS_MAY_HAVE,
    }
}

fn unpublished(rewrite: &RemoteRewrite) -> Option<String> {
    match (rewrite.capped, rewrite.incomplete) {
        (true, _) => Some(copy::rewrite_check_capped(MAX_CONSEQUENCE_ENTRIES)),
        (false, true) => Some(copy::REWRITE_CHECK_INCOMPLETE.to_owned()),
        (false, false) => None,
    }
}

fn last_fetch(rewrite: &RemoteRewrite, now: i64) -> String {
    match rewrite.last_fetched_unix.filter(|fetched| *fetched <= now) {
        Some(fetched) => copy::rewrite_last_fetch(age_short(fetched, now)),
        None => copy::REWRITE_LAST_FETCH_UNKNOWN.to_owned(),
    }
}

pub fn remote_rewrite(rewrite: &RemoteRewrite, now: i64) -> Option<String> {
    if rewrite.published_commits == 0 {
        return unpublished(rewrite);
    }
    Some(format!(
        "{} {} {} {}",
        published(rewrite, places(rewrite)),
        audience(rewrite),
        copy::REWRITE_NEEDS_OVERWRITE,
        last_fetch(rewrite, now)
    ))
}

pub fn remote_rewrite_summary(rewrite: &RemoteRewrite, now: i64) -> Option<String> {
    if rewrite.published_commits == 0 {
        return unpublished(rewrite);
    }
    Some(format!(
        "{} {} {} {}",
        copy::REWRITE_NEEDS_OVERWRITE,
        audience(rewrite),
        published(rewrite, places_short(rewrite)),
        last_fetch(rewrite, now)
    ))
}
