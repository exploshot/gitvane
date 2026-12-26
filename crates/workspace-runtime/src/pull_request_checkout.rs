use shared_errors::Error;
use shared_types::provider::ProviderKind;
use shared_types::remote_clone::CloneUrl;
use shared_types::{
    CheckoutRequest, FetchOutcome, FetchRequest, PullRequestBranch, PullRequestBranchRequest,
    PullRequestHeadSource,
};

const GITHUB_HEAD_PREFIX: &str = "refs/pull/";
const GITLAB_HEAD_PREFIX: &str = "refs/merge-requests/";
const HEAD_SUFFIX: &str = "/head";
const FORCE_PREFIX: &str = "+";
const REFSPEC_SEPARATOR: &str = ":";
const DESTINATION_PREFIX: &str = "refs/gitvane/checkout/";
const FALLBACK_BRANCH_PREFIX: &str = "pr/";
const MAX_NAME_BYTES: usize = 255;
const FORBIDDEN_NAME_CHARACTERS: &str = "~^:?*[\\";
const FORBIDDEN_NAME_SEQUENCES: [&str; 3] = ["..", "@{", "//"];
const FORBIDDEN_NAME_SUFFIXES: [&str; 3] = ["/", ".", ".lock"];
const FORBIDDEN_NAME_PREFIXES: [&str; 2] = ["-", "/"];
const INVALID_REMOTE: &str = "pull request checkout remote name is invalid";
const INVALID_BRANCH: &str = "pull request checkout branch name is invalid";
const INVALID_NUMBER: &str = "pull request checkout number is invalid";
const INVALID_HEAD: &str = "pull request checkout expected head is not a commit id";
pub const PULL_REQUEST_HEAD_MOVED: &str = "The pull request has new commits since it was read; \
     read the list again, then check it out once more";
const URL_MARK: &str = "://";
const OBJECT_ID_LENGTHS: [usize; 2] = [40, 64];

#[derive(Debug, Clone)]
pub struct PullRequestCheckoutInput {
    pub provider: ProviderKind,
    pub remote_name: String,
    pub number: u64,
    pub head_branch: Option<String>,
    pub expected_head: String,
    pub head: PullRequestHeadSource,
    pub maintainers_can_edit: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestCheckedOut {
    pub branch: PullRequestBranch,
    pub taken_name: Option<String>,
    pub head: PullRequestHeadSource,
    pub maintainers_can_edit: Option<bool>,
}

impl PullRequestCheckedOut {
    pub fn note(&self) -> Option<String> {
        let mut sentences = Vec::new();
        if let Some(taken) = &self.taken_name {
            sentences.push(format!(
                "Checked out as {}, because the branch {taken} already exists.",
                self.branch.branch_name
            ));
        }
        if self.branch.local_commits {
            sentences.push(
                "The branch differs from the pull request head, so it was left where it is."
                    .to_owned(),
            );
        }
        match &self.head {
            PullRequestHeadSource::Tracked { .. } => {}
            PullRequestHeadSource::Unknown {} => sentences.push(
                "GitVane cannot tell where its source branch is, so a push from it is refused."
                    .to_owned(),
            ),
            PullRequestHeadSource::Fork { path, branch, .. } => {
                sentences.push(format!("A push goes to {path}:{branch}."));
                match self.maintainers_can_edit {
                    Some(true) => sentences.push("Its author lets maintainers edit it.".to_owned()),
                    Some(false) => sentences.push(
                        "Its author does not let maintainers edit it, so a push may be refused."
                            .to_owned(),
                    ),
                    None => {}
                }
            }
        }
        (!sentences.is_empty()).then(|| sentences.join(" "))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestCheckoutPlan {
    pub fetch: FetchRequest,
    pub fetched_ref: String,
    pub request: PullRequestBranchRequest,
    pub maintainers_can_edit: Option<bool>,
}

fn valid_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_NAME_BYTES
        && !value.chars().any(|character| {
            character.is_control()
                || character.is_whitespace()
                || FORBIDDEN_NAME_CHARACTERS.contains(character)
        })
        && !FORBIDDEN_NAME_SEQUENCES.iter().any(|sequence| value.contains(sequence))
        && !FORBIDDEN_NAME_SUFFIXES.iter().any(|suffix| value.ends_with(suffix))
        && !FORBIDDEN_NAME_PREFIXES.iter().any(|prefix| value.starts_with(prefix))
        && !value.split('/').any(|segment| segment.starts_with('.') || segment.ends_with(".lock"))
}

fn validated(value: &str, reason: &'static str) -> Result<(), Error> {
    if valid_name(value) { Ok(()) } else { Err(Error::Validation { reason: reason.to_owned() }) }
}

fn head_prefix(provider: ProviderKind) -> &'static str {
    match provider {
        ProviderKind::GitHub | ProviderKind::Forgejo => GITHUB_HEAD_PREFIX,
        ProviderKind::GitLab => GITLAB_HEAD_PREFIX,
    }
}

pub fn plan_pull_request_checkout(
    input: PullRequestCheckoutInput,
) -> Result<PullRequestCheckoutPlan, Error> {
    if input.remote_name.contains(URL_MARK) {
        CloneUrl::try_from(input.remote_name.clone())?;
    } else {
        validated(&input.remote_name, INVALID_REMOTE)?;
    }
    if input.number == 0 {
        return Err(Error::Validation { reason: INVALID_NUMBER.to_owned() });
    }
    if !OBJECT_ID_LENGTHS.contains(&input.expected_head.len())
        || !input.expected_head.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(Error::Validation { reason: INVALID_HEAD.to_owned() });
    }
    if let Some(branch) = &input.head_branch {
        validated(branch, INVALID_BRANCH)?;
    }
    let branch_name = match input.head_branch {
        Some(branch) => branch,
        None => format!("{FALLBACK_BRANCH_PREFIX}{}", input.number),
    };
    let fetched_ref = format!("{DESTINATION_PREFIX}{}", input.number);
    let source = format!("{}{}{HEAD_SUFFIX}", head_prefix(input.provider), input.number);
    Ok(PullRequestCheckoutPlan {
        fetch: FetchRequest {
            remote_name: input.remote_name,
            refspecs: vec![format!("{FORCE_PREFIX}{source}{REFSPEC_SEPARATOR}{fetched_ref}")],
            prune: false,
            download_tags: false,
        },
        fetched_ref,
        request: PullRequestBranchRequest {
            number: input.number,
            branch_name,
            head_oid: input.expected_head,
            head: input.head,
        },
        maintainers_can_edit: input.maintainers_can_edit,
    })
}

pub trait PullRequestCheckoutHost {
    type Failure: From<Error>;

    fn fetch(
        &self,
        request: FetchRequest,
    ) -> impl Future<Output = Result<FetchOutcome, Self::Failure>>;
    fn resolve(&self, revision: String) -> impl Future<Output = Result<String, Self::Failure>>;
    fn prepare_branch(
        &self,
        request: PullRequestBranchRequest,
    ) -> impl Future<Output = Result<PullRequestBranch, Self::Failure>>;
    fn checkout(&self, request: CheckoutRequest)
    -> impl Future<Output = Result<(), Self::Failure>>;
}

pub async fn run_pull_request_checkout<H: PullRequestCheckoutHost>(
    host: &H,
    plan: &PullRequestCheckoutPlan,
) -> Result<PullRequestCheckedOut, H::Failure> {
    host.fetch(plan.fetch.clone()).await?;
    let fetched = host.resolve(plan.fetched_ref.clone()).await?;
    if !fetched.eq_ignore_ascii_case(&plan.request.head_oid) {
        return Err(Error::Validation { reason: PULL_REQUEST_HEAD_MOVED.to_owned() }.into());
    }
    let branch = host.prepare_branch(plan.request.clone()).await?;
    host.checkout(CheckoutRequest { target: branch.branch_name.clone() }).await?;
    let wanted = &plan.request.branch_name;
    let taken_name = (branch.branch_name != *wanted).then(|| wanted.clone());
    Ok(PullRequestCheckedOut {
        branch,
        taken_name,
        head: plan.request.head.clone(),
        maintainers_can_edit: plan.maintainers_can_edit,
    })
}
