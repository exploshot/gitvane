pub fn requests_not_set(reviewers: &[String], labels: &[String]) -> String {
    super::new_pr_requests_not_set(reviewers.join(", "), labels.join(", "))
}
