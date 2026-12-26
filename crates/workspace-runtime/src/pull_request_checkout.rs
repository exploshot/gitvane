use shared_errors::Error;
use shared_types::provider::ProviderKind;
use shared_types::remote_clone::CloneUrl;
use shared_types::{
    BranchCreateRequest, BranchRef, CheckoutRequest, FetchOutcome, FetchRequest,
    ForkTrackingRequest,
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
const BRANCH_DIVERGED: &str = "local branch already exists at a different commit";
const SHORT_HEAD: usize = 8;
const URL_MARK: &str = "://";
const OBJECT_ID_LENGTHS: [usize; 2] = [40, 64];

#[derive(Debug, Clone)]
pub struct PullRequestCheckoutInput {
    pub provider: ProviderKind,
    pub remote_name: String,
    pub number: u64,
    pub head_branch: Option<String>,
    pub expected_head: String,
    pub fork: Option<ForkHead>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkHead {
    pub base_remote: Option<String>,
    pub base_path: String,
    pub path: String,
    pub url: String,
    pub branch: String,
    pub maintainers_can_edit: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestCheckedOut {
    pub branch_name: String,
    pub taken_name: Option<String>,
    pub fork: Option<ForkHead>,
}

impl PullRequestCheckedOut {
    pub fn note(&self) -> Option<String> {
        let mut sentences = Vec::new();
        if let Some(taken) = &self.taken_name {
            sentences.push(format!(
                "Checked out as {}, because the branch {taken} already exists.",
                self.branch_name
            ));
        }
        if let Some(fork) = &self.fork {
            sentences.push(format!("A push goes to {}:{}.", fork.path, fork.branch));
            match fork.maintainers_can_edit {
                Some(true) => sentences.push("Its author lets maintainers edit it.".to_owned()),
                Some(false) => sentences.push(
                    "Its author does not let maintainers edit it, so a push may be refused."
                        .to_owned(),
                ),
                None => {}
            }
        }
        (!sentences.is_empty()).then(|| sentences.join(" "))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestCheckoutPlan {
    pub number: u64,
    pub fork: Option<ForkHead>,
    pub fetch: FetchRequest,
    pub fetched_ref: String,
    pub branch_name: String,
    pub expected_head: String,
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
        number: input.number,
        fork: input.fork,
        fetch: FetchRequest {
            remote_name: input.remote_name,
            refspecs: vec![format!("{FORCE_PREFIX}{source}{REFSPEC_SEPARATOR}{fetched_ref}")],
            prune: false,
            download_tags: false,
        },
        fetched_ref,
        branch_name,
        expected_head: input.expected_head,
    })
}

pub trait PullRequestCheckoutHost {
    type Failure: From<Error>;

    fn fetch(
        &self,
        request: FetchRequest,
    ) -> impl Future<Output = Result<FetchOutcome, Self::Failure>>;
    fn resolve(&self, revision: String) -> impl Future<Output = Result<String, Self::Failure>>;
    fn local_branch(
        &self,
        branch_name: String,
    ) -> impl Future<Output = Result<Option<BranchRef>, Self::Failure>>;
    fn track_fork(
        &self,
        request: ForkTrackingRequest,
    ) -> impl Future<Output = Result<String, Self::Failure>>;
    fn create_branch(
        &self,
        request: BranchCreateRequest,
    ) -> impl Future<Output = Result<(), Self::Failure>>;
    fn checkout(&self, request: CheckoutRequest)
    -> impl Future<Output = Result<(), Self::Failure>>;
}

pub async fn run_pull_request_checkout<H: PullRequestCheckoutHost>(
    host: &H,
    plan: &PullRequestCheckoutPlan,
) -> Result<PullRequestCheckedOut, H::Failure> {
    host.fetch(plan.fetch.clone()).await?;
    let fetched = host.resolve(plan.fetched_ref.clone()).await?;
    if !fetched.eq_ignore_ascii_case(&plan.expected_head) {
        return Err(Error::Validation { reason: PULL_REQUEST_HEAD_MOVED.to_owned() }.into());
    }
    let (branch_name, exists) = free_branch(host, plan).await?;
    if !exists {
        host.create_branch(BranchCreateRequest {
            branch_name: branch_name.clone(),
            start_point: plan.expected_head.clone(),
        })
        .await?;
    }
    if let Some(fork) = &plan.fork {
        host.track_fork(ForkTrackingRequest {
            branch_name: branch_name.clone(),
            base_remote: fork.base_remote.clone(),
            base_path: fork.base_path.clone(),
            fork_path: fork.path.clone(),
            fork_url: fork.url.clone(),
            head_branch: fork.branch.clone(),
            head_oid: plan.expected_head.clone(),
        })
        .await?;
    }
    host.checkout(CheckoutRequest { target: branch_name.clone() }).await?;
    let taken_name = (branch_name != plan.branch_name).then(|| plan.branch_name.clone());
    Ok(PullRequestCheckedOut { branch_name, taken_name, fork: plan.fork.clone() })
}

async fn free_branch<H: PullRequestCheckoutHost>(
    host: &H,
    plan: &PullRequestCheckoutPlan,
) -> Result<(String, bool), H::Failure> {
    let numbered = format!("{}-{}", plan.number, plan.branch_name);
    let short: String = plan.expected_head.chars().take(SHORT_HEAD).collect();
    for name in [plan.branch_name.clone(), numbered.clone(), format!("{numbered}-{short}")] {
        let Some(held) = host.local_branch(name.clone()).await? else {
            return Ok((name, false));
        };
        let elsewhere = plan.fork.as_ref().is_some_and(|fork| {
            let base = fork.base_remote.as_ref().map(|base| format!("{base}/{}", fork.branch));
            let own = format!("/{}", fork.branch);
            held.upstream.as_ref().is_some_and(|upstream| {
                base.as_ref() == Some(upstream) || !upstream.ends_with(&own)
            })
        });
        if held.target_sha.eq_ignore_ascii_case(&plan.expected_head) && !elsewhere {
            return Ok((name, true));
        }
    }
    Err(Error::Validation { reason: BRANCH_DIVERGED.to_owned() }.into())
}
