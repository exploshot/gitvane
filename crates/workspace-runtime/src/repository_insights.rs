use std::collections::{BTreeMap, BTreeSet};

use shared_types::repository_insights::{
    CouplingCommit, CouplingRelation, CouplingReport, CouplingSnapshot, CouplingUnavailableReason,
};

pub const COUPLING_MIN_SUPPORT: u32 = 3;
pub const COUPLING_MIN_SCORE: f64 = 0.6;
pub const COUPLING_SELECTION_LIMIT: usize = 512;
pub const COUPLING_PATH_BYTES: usize = 4096;

pub fn relation_score(support: u32, path_commits: u32) -> Option<f64> {
    if path_commits == 0 || support > path_commits {
        return None;
    }
    Some(f64::from(support) / f64::from(path_commits))
}

pub fn valid_selection_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= COUPLING_PATH_BYTES
        && !path.starts_with('/')
        && !path.split('/').any(|part| part == "..")
        && !path.chars().any(char::is_control)
}

pub fn missing_relations(
    relations: &[CouplingRelation],
    paths: &[String],
) -> Vec<CouplingRelation> {
    let selected: BTreeSet<&str> = paths.iter().map(String::as_str).collect();
    relations
        .iter()
        .filter(|relation| !selected.contains(relation.companion.as_str()))
        .cloned()
        .collect()
}

pub fn coupling(
    repo_path: &str,
    paths: &[String],
    cache: Option<&store::StoreHandle>,
) -> CouplingReport {
    let repository = match git_engine::repository_identity(repo_path) {
        Ok(path) => match path.to_str() {
            Some(path) => path.to_owned(),
            None => {
                return CouplingReport::Unavailable {
                    reason: CouplingUnavailableReason::Repository,
                };
            }
        },
        Err(_) => {
            return CouplingReport::Unavailable { reason: CouplingUnavailableReason::Repository };
        }
    };
    let cached = match cache
        .map(|database| store::get_coupling_snapshot(database, &repository))
        .transpose()
    {
        Ok(snapshot) => snapshot.flatten(),
        Err(_) => return CouplingReport::Unavailable { reason: CouplingUnavailableReason::Cache },
    };
    let since =
        cached.as_ref().map(|snapshot| snapshot.head.as_str()).filter(|head| !head.is_empty());
    let had_cache = since.is_some();
    let walk = match git_engine::coupling_commits(repo_path, since) {
        Ok(walk) => walk,
        Err(_) => {
            return CouplingReport::Unavailable { reason: CouplingUnavailableReason::Repository };
        }
    };
    let head = walk.head.clone();
    let can_extend = walk.incremental && walk.commits.len() <= git_engine::COUPLING_WINDOW;
    let commits = if can_extend {
        let mut commits = walk.commits;
        if let Some(snapshot) = cached {
            commits.extend(snapshot.commits);
        }
        commits.truncate(git_engine::COUPLING_WINDOW);
        commits
    } else {
        let fresh = if had_cache {
            match git_engine::coupling_commits(repo_path, None) {
                Ok(walk) => walk,
                Err(_) => {
                    return CouplingReport::Unavailable {
                        reason: CouplingUnavailableReason::Repository,
                    };
                }
            }
        } else {
            walk
        };
        fresh.commits.into_iter().take(git_engine::COUPLING_WINDOW).collect()
    };
    let snapshot = CouplingSnapshot { head, commits };
    if let Some(database) = cache {
        if store::put_coupling_snapshot(database, &repository, &snapshot).is_err() {
            return CouplingReport::Unavailable { reason: CouplingUnavailableReason::Cache };
        }
    }
    score(&snapshot.commits, paths)
}

pub fn score(commits: &[CouplingCommit], paths: &[String]) -> CouplingReport {
    let selected: BTreeSet<&str> = paths.iter().map(String::as_str).collect();
    let mut appearances = BTreeMap::<&str, u32>::new();
    let mut pairs = BTreeMap::<(&str, &str), u32>::new();
    let mut eligible = 0_u32;
    for commit in commits {
        if commit.files.len() > git_engine::COUPLING_FILE_CAP {
            continue;
        }
        eligible += 1;
        let files: BTreeSet<&str> = commit.files.iter().map(String::as_str).collect();
        for path in &files {
            *appearances.entry(*path).or_default() += 1;
            for companion in &files {
                if path != companion {
                    *pairs.entry((*path, *companion)).or_default() += 1;
                }
            }
        }
    }
    let (observed_paths, unobserved_paths): (Vec<_>, Vec<_>) =
        selected.iter().partition(|path| appearances.contains_key(**path));
    let mut relations = Vec::new();
    for ((path, companion), support) in pairs {
        if !selected.contains(path) || support < COUPLING_MIN_SUPPORT {
            continue;
        }
        let Some(&path_commits) = appearances.get(path) else { continue };
        let Some(score) = relation_score(support, path_commits) else { continue };
        if score < COUPLING_MIN_SCORE {
            continue;
        }
        let relation = CouplingRelation {
            path: path.to_owned(),
            companion: companion.to_owned(),
            support,
            path_commits,
        };
        relations.push(relation);
    }
    let missing = missing_relations(&relations, paths);
    CouplingReport::Ready {
        window_commits: commits.len() as u32,
        eligible_commits: eligible,
        observed_paths: observed_paths.into_iter().map(|path| (*path).to_owned()).collect(),
        unobserved_paths: unobserved_paths.into_iter().map(|path| (*path).to_owned()).collect(),
        relations,
        missing,
    }
}
