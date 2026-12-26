pub const LOCAL_PR_STAYS_HERE: &str =
    "A local pull request stays on this computer. Nothing is sent to a server.";
pub const NEW_PR_TITLE: &str = "New pull request";
pub const NEW_PR_BASE_FIELD: &str = "Base branch";
pub const NEW_PR_TARGET_FIELD: &str = "Into repository";
pub const NEW_PR_TEMPLATE_FIELD: &str = "Template";
pub const NEW_PR_TEMPLATE_DEFAULT: &str = "Default";
pub const NEW_PR_OPEN_EXISTING: &str = "Open pull request";
pub const NEW_PR_OPEN_FAILED: &str = "Could not open the pull request";
pub const NEW_PR_LABELS_UNAVAILABLE: &str = "Labels are left out: the list could not be read";
pub const NEW_PR_TITLE_FIELD: &str = "Title";
pub const NEW_PR_TITLE_PLACEHOLDER: &str = "What does this change?";
pub const NEW_PR_BODY_FIELD: &str = "Description";
pub const NEW_PR_BODY_PLACEHOLDER: &str = "Markdown";
pub const NEW_PR_PREVIEW: &str = "Preview";
pub const NEW_PR_WRITE: &str = "Write";
pub const NEW_PR_DRAFT: &str = "Draft";
pub const NEW_PR_CREATE: &str = "Create pull request";
pub const NEW_PR_TITLE_MISSING: &str = "Enter a title";
pub const NEW_PR_FAILED: &str = "Could not create the pull request";
pub const NEW_PR_LOAD_FAILED: &str = "Could not prepare the pull request";
pub const JOB_PREPARING_PULL_REQUEST: &str = "Preparing pull request";
pub const JOB_CREATING_PULL_REQUEST: &str = "Creating pull request";
pub const PR_TEXT_EDIT: &str = "Edit title and description";
pub const PR_TEXT_CHANGED_QUESTION: &str =
    "The text on the server changed while you were writing. Replace it with yours?";
pub const PR_TEXT_TAKE_SERVER: &str = "Take the server text";
pub const PR_TEXT_REPLACE: &str = "Replace it";
pub const PR_TEXT_UNSURE: &str = "The server did not confirm the new text";
pub const PR_TEXT_LOAD_FAILED: &str = "Could not read the title and description";
pub const JOB_LOADING_PR_TEXT: &str = "Reading title and description";
pub fn pull_request_source(branch: &str) -> String {
    format!("From branch {branch}")
}
pub fn pull_request_people_need_write(repository: &str) -> String {
    format!("Reviewers and labels need write access to {repository}")
}
pub const NEW_PR_NO_LABELS: &str = "This repository has no labels";
pub const NEW_PR_NO_REVIEWER_MATCH: &str = "No account matches";
pub const NEW_PR_REVIEWERS_FIELD: &str = "Reviewers";
pub const NEW_PR_LABELS_FIELD: &str = "Labels";
pub const NEW_PR_TEMPLATE_UNREADABLE: &str =
    "The repository's template could not be read and is left out";
pub const NEW_PR_PUSH: &str = "Push branch first";
pub const NEW_PR_OPEN_PUSH: &str = "Open push";
pub const NEW_PR_REMOVE: &str = "Remove";
pub const NEW_PR_DIVERGED: &str =
    "The branch and its copy on the server have diverged. Push it before opening a pull request";
pub const NEW_PR_NEEDS_PUSH: &str = "Push the branch first";
pub const NEW_PR_UNSURE: &str =
    "The server did not confirm the pull request. Create looks for it before trying again";

pub fn pull_request_already_open(number: u64) -> String {
    format!("Already open as #{number}: nothing from this form was sent")
}

pub fn base_names_from(target: &str, source: &str) -> String {
    format!("{target} has no remote: branches and template come from {source}")
}

pub fn requests_not_set(reviewers: &[String], labels: &[String]) -> String {
    format!(
        "The pull request is open, but these were not set. Reviewers: {}; labels: {}",
        reviewers.join(", "),
        labels.join(", ")
    )
}
pub const JOB_SEARCHING_REVIEWERS: &str = "Searching reviewers";
