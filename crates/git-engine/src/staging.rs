use std::path::{Component, Path};

use git2::{ApplyLocation, Commit, Diff as GitDiff, Repository};
use shared_errors::Error;
use shared_types::{DiffFile, DiffHunk, DiffLine, DiffLineOrigin};

use crate::repository::{git_err, open_repository};

const DEV_NULL_PATH: &str = "/dev/null";
const NO_NEWLINE_MARKER: &str = "\\ No newline at end of file\n";

pub fn stage_file(repo_path: &str, path: &str) -> Result<(), Error> {
    validate_repo_relative_path(path)?;
    let repo = open_repository(repo_path)?;
    let workdir = repo_workdir(&repo)?;
    let mut index = repo.index().map_err(|err| git_err("repo_index", err))?;

    if workdir.join(path).exists() {
        index.add_path(Path::new(path)).map_err(|err| staging_err("add_path", err))?;
    } else {
        index.remove_path(Path::new(path)).map_err(|err| staging_err("remove_path", err))?;
    }

    index.write().map_err(|err| staging_err("index_write", err))
}

pub fn unstage_file(repo_path: &str, path: &str) -> Result<(), Error> {
    validate_repo_relative_path(path)?;
    let repo = open_repository(repo_path)?;
    let head_commit = head_commit(&repo)?;
    let target = head_commit.as_ref().map(Commit::as_object);

    repo.reset_default(target, [path]).map_err(|err| staging_err("reset_default", err))
}

pub fn stage_hunk(repo_path: &str, file: &DiffFile, hunk: &DiffHunk) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let patch = build_hunk_patch(file, hunk, false)?;
    apply_patch(&repo, &patch, ApplyLocation::Index)
}

pub fn unstage_hunk(repo_path: &str, file: &DiffFile, hunk: &DiffHunk) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let patch = build_hunk_patch(file, hunk, true)?;
    apply_patch(&repo, &patch, ApplyLocation::Index)
}

pub fn discard_hunk(repo_path: &str, file: &DiffFile, hunk: &DiffHunk) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let patch = build_hunk_patch(file, hunk, true)?;
    apply_patch(&repo, &patch, ApplyLocation::WorkDir)
}

fn repo_workdir(repo: &Repository) -> Result<&Path, Error> {
    repo.workdir().ok_or_else(|| Error::Repo {
        operation: "workdir",
        path: None,
        detail: "repository has no working directory (bare repo)".to_string(),
    })
}

fn head_commit(repo: &Repository) -> Result<Option<Commit<'_>>, Error> {
    match repo.head() {
        Ok(reference) => {
            let commit =
                reference.peel_to_commit().map_err(|err| git_err("head_peel_to_commit", err))?;
            Ok(Some(commit))
        }
        Err(err)
            if err.code() == git2::ErrorCode::UnbornBranch
                || err.code() == git2::ErrorCode::NotFound =>
        {
            Ok(None)
        }
        Err(err) => Err(git_err("head", err)),
    }
}

fn apply_patch(repo: &Repository, patch_text: &str, location: ApplyLocation) -> Result<(), Error> {
    let diff = GitDiff::from_buffer(patch_text.as_bytes())
        .map_err(|err| staging_err("diff_from_buffer", err))?;
    repo.apply(&diff, location, None).map_err(|err| staging_err("repository_apply", err))
}

// NGG-15: hunk identity assumes old_path == new_path; rename-aware
// hunk patch headers are not implemented yet.
fn build_hunk_patch(file: &DiffFile, hunk: &DiffHunk, reverse: bool) -> Result<String, Error> {
    let git_path =
        file.new_path.as_deref().or(file.old_path.as_deref()).ok_or_else(|| Error::Staging {
            operation: "build_hunk_patch",
            detail: "diff file has neither old_path nor new_path".to_string(),
        })?;
    validate_repo_relative_path(git_path)?;

    let (old_side, new_side) = if reverse {
        (file.new_path.as_deref(), file.old_path.as_deref())
    } else {
        (file.old_path.as_deref(), file.new_path.as_deref())
    };
    let old_header = side_header('a', old_side);
    let new_header = side_header('b', new_side);

    let (old_start, old_lines, new_start, new_lines) = if reverse {
        (hunk.new_start, hunk.new_lines, hunk.old_start, hunk.old_lines)
    } else {
        (hunk.old_start, hunk.old_lines, hunk.new_start, hunk.new_lines)
    };

    let mut patch = String::new();
    patch.push_str(&format!("diff --git a/{git_path} b/{git_path}\n"));
    patch.push_str(&format!("--- {old_header}\n"));
    patch.push_str(&format!("+++ {new_header}\n"));
    patch.push_str(&format!("@@ -{old_start},{old_lines} +{new_start},{new_lines} @@\n"));

    append_hunk_lines(&mut patch, hunk, reverse);

    Ok(patch)
}

fn side_header(prefix: char, path: Option<&str>) -> String {
    match path {
        Some(path) => format!("{prefix}/{path}"),
        None => DEV_NULL_PATH.to_string(),
    }
}

fn origin_prefix(origin: DiffLineOrigin) -> char {
    match origin {
        DiffLineOrigin::Context => ' ',
        DiffLineOrigin::Addition => '+',
        DiffLineOrigin::Deletion => '-',
    }
}

fn reverse_origin(origin: DiffLineOrigin) -> DiffLineOrigin {
    match origin {
        DiffLineOrigin::Addition => DiffLineOrigin::Deletion,
        DiffLineOrigin::Deletion => DiffLineOrigin::Addition,
        DiffLineOrigin::Context => DiffLineOrigin::Context,
    }
}

fn append_hunk_lines(patch: &mut String, hunk: &DiffHunk, reverse: bool) {
    if reverse {
        append_reversed_hunk_lines(patch, hunk);
    } else {
        for line in &hunk.lines {
            append_patch_line(patch, line.origin, &line.content);
        }
    }
}

fn append_reversed_hunk_lines(patch: &mut String, hunk: &DiffHunk) {
    let mut changes = Vec::new();

    for line in &hunk.lines {
        if line.origin == DiffLineOrigin::Context {
            append_reversed_changes(patch, &changes);
            changes.clear();
            append_patch_line(patch, line.origin, &line.content);
        } else {
            changes.push(line);
        }
    }

    append_reversed_changes(patch, &changes);
}

fn append_reversed_changes(patch: &mut String, changes: &[&DiffLine]) {
    for origin in [DiffLineOrigin::Addition, DiffLineOrigin::Deletion] {
        for line in changes {
            if line.origin == origin {
                append_patch_line(patch, reverse_origin(origin), &line.content);
            }
        }
    }
}

fn append_patch_line(patch: &mut String, origin: DiffLineOrigin, content: &str) {
    patch.push(origin_prefix(origin));
    patch.push_str(content);

    if !content.ends_with('\n') {
        patch.push('\n');
        patch.push_str(NO_NEWLINE_MARKER);
    }
}

fn staging_err(operation: &'static str, err: git2::Error) -> Error {
    Error::Staging { operation, detail: err.message().to_string() }
}

fn validate_repo_relative_path(path: &str) -> Result<(), Error> {
    if path.is_empty() {
        return Err(Error::Validation { reason: "path must not be empty".to_string() });
    }

    let candidate = Path::new(path);
    if candidate.is_absolute() {
        return Err(Error::Validation {
            reason: format!("path '{path}' must be relative to the repository root"),
        });
    }

    for component in candidate.components() {
        match component {
            Component::Normal(_) => {}
            _ => {
                return Err(Error::Validation {
                    reason: format!("path '{path}' contains a disallowed path component"),
                });
            }
        }
    }

    Ok(())
}
