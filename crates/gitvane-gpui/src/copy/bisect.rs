pub fn bisect_bar_commit_line(short_oid: &str, subject: &str) -> String {
    format!("{short_oid} {subject}")
}

pub fn bisect_commit_detail_line(author: &str, date: &str) -> String {
    format!("{author} \u{2022} {date}")
}

pub fn bisect_bar_steps_left(steps: u32) -> String {
    if steps == 0 { super::BISECT_LAST_STEP.to_owned() } else { super::bisect_steps_left(steps) }
}

pub fn bisect_pull_request_line(number: u64, title: &str) -> String {
    format!("#{number} {title}")
}

pub fn bisect_revert_confirm_line(short_oid: &str, branch: Option<&str>) -> String {
    match branch {
        Some(branch) => super::bisect_revert_to_branch(short_oid, branch),
        None => super::bisect_revert_to_head(short_oid),
    }
}

pub fn bisect_report(
    good: &str,
    bad: &str,
    first_bad: &str,
    tested: &[(String, &'static str)],
) -> String {
    let found = super::common_first_bad_commit(first_bad);
    let tested_title = super::BISECT_REPORT_TESTED;
    let mut report = format!("Bisect: good {good}, bad {bad}\n{found}\n{tested_title}\n");
    for (sha, verdict) in tested {
        report.push_str(&format!("  {sha} {verdict}\n"));
    }
    report
}

pub fn bisect_run_timeout_label() -> String {
    super::bisect_run_timeout(shared_types::MAX_LOCAL_CHECK_TIMEOUT_SECS)
}
