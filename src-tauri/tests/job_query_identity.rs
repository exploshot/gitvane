use std::path::Path;

use ngg::ipc::dispatch::{
    repository_operation_job, repository_request_job, unique_repository_operation_job,
};
use ngg::review_repository::review_operation_job;

fn operation(scope: &Path) -> shared_types::JobId {
    repository_operation_job("repository-operation", scope).unwrap()
}

fn opaque_operation(scope: &Path) -> shared_types::JobId {
    unique_repository_operation_job("repository-operation", scope).unwrap()
}

#[test]
fn repository_jobs_include_scope_and_operation_callsite() {
    let owner = Path::new("/repository/owner");
    let other = Path::new("/repository/other");
    let first = operation(owner);
    let repeated = operation(owner);
    let other_repository = operation(other);
    let other_operation = repository_operation_job("repository-operation", owner).unwrap();
    assert_eq!(first.query_key, repeated.query_key);
    assert_ne!(first.query_key, other_repository.query_key);
    assert_ne!(first.query_key, other_operation.query_key);
}

#[test]
fn workdir_file_jobs_include_operation_and_file_argument() {
    let repository = Path::new("/repository/owner");
    let first = repository_request_job("open-workdir-file", repository, &"first.rs").unwrap();
    let repeated = repository_request_job("open-workdir-file", repository, &"first.rs").unwrap();
    let other_file = repository_request_job("open-workdir-file", repository, &"second.rs").unwrap();
    let reveal = repository_request_job("reveal-workdir-file", repository, &"first.rs").unwrap();
    assert_eq!(first.query_key, repeated.query_key);
    assert_ne!(first.query_key, other_file.query_key);
    assert_ne!(first.query_key, reveal.query_key);
}

#[test]
fn opaque_reads_cannot_join_across_different_captured_arguments() {
    let repository = Path::new("/repository/owner");
    let first = opaque_operation(repository);
    let second = opaque_operation(repository);
    assert_ne!(first.query_key, second.query_key);
}

#[test]
fn review_jobs_include_kind_review_head_and_file() {
    let repository = Path::new("/repository/owner");
    let first = ("review-1", "head-1", "first.rs");
    let repeated = review_operation_job("review-analysis", repository, &first).unwrap();
    let analysis = review_operation_job("review-analysis", repository, &first).unwrap();
    let other_review =
        review_operation_job("review-analysis", repository, &("review-2", "head-1", "first.rs"))
            .unwrap();
    let other_head =
        review_operation_job("review-analysis", repository, &("review-1", "head-2", "first.rs"))
            .unwrap();
    let other_file =
        review_operation_job("review-analysis", repository, &("review-1", "head-1", "second.rs"))
            .unwrap();
    let other_kind = review_operation_job("review-revalidation", repository, &first).unwrap();
    let other_repository =
        review_operation_job("review-analysis", Path::new("/repository/other"), &first).unwrap();
    assert_eq!(repeated.query_key, analysis.query_key);
    assert_ne!(analysis.query_key, other_review.query_key);
    assert_ne!(analysis.query_key, other_head.query_key);
    assert_ne!(analysis.query_key, other_file.query_key);
    assert_ne!(analysis.query_key, other_kind.query_key);
    assert_ne!(analysis.query_key, other_repository.query_key);
}
