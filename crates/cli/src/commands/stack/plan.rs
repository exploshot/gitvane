use super::*;
use shared_types::RefKind;
use store::StackPlanDraft;

const PLAN_SHOW_COMMAND: &str = "stack.plan-show";
const PLAN_SET_COMMAND: &str = "stack.plan-set";
const PLAN_DISCARD_COMMAND: &str = "stack.plan-discard";
const PLAN_CREATE_COMMAND: &str = "stack.plan-create";
const TOKEN_WITHOUT_SUBMIT: &str = "token options apply only with --submit";
const INVALID_PLAN_JSON: &str = "invalid stack plan JSON payload";

pub(super) async fn run(local: &Local, command: PlanCommand) -> Result<Output, Failure> {
    match command {
        PlanCommand::Show => show(local).await,
        PlanCommand::Set { payload } => set(local, payload).await,
        PlanCommand::Discard => discard(local).await,
        PlanCommand::Create { submit, token } => create(local, submit, token).await,
    }
}

fn plan_identity(local: &Local) -> Result<String, Failure> {
    Ok(stack_commands::path_to_utf8_owned(&identity_path(local)?)?)
}

async fn show(local: &Local) -> Result<Output, Failure> {
    let identity = plan_identity(local)?;
    let repo_path = repo_path_string(local)?;
    let store = open_store().await?;
    let listing_store = Arc::clone(&store);
    let draft = blocking(move || store::load_stack_plan_draft(&store, &identity)).await?;
    let text = match draft.as_ref() {
        None => views::stack::plan(None),
        Some(shown) => {
            let listing = stack_commands::list_stacks_for_repository_impl(
                &STACK_SERVICES,
                &listing_store,
                identity_path(local)?,
                repo_path.clone(),
            )
            .await?;
            let owned = listing
                .stacks
                .iter()
                .flat_map(|stack| stack.nodes.iter())
                .map(|node| node.branch_name.as_str())
                .collect();
            let (trunk, refs) = blocking(move || {
                let trunk = git_engine::StackRepository::open(
                    &repo_path,
                    git_engine::STACK_ANCESTRY_MAX_COMMITS,
                )?
                .default_trunk_branch()?;
                Ok((trunk, git_engine::list_branch_refs(&repo_path)?))
            })
            .await?;
            let branches: Vec<&str> = refs
                .iter()
                .filter(|branch| matches!(branch.kind, RefKind::LocalBranch))
                .map(|branch| branch.name.as_str())
                .collect();
            views::stack::plan_show(shown, &trunk, &branches, &owned)
        }
    };
    Output::new(PLAN_SHOW_COMMAND, &StackResult::PlanShow(draft), text)
}

async fn set(local: &Local, payload: String) -> Result<Output, Failure> {
    let draft: StackPlanDraft = serde_json::from_str(&payload)
        .map_err(|error| Error::Validation { reason: format!("{INVALID_PLAN_JSON}: {error}") })?;
    let identity = plan_identity(local)?;
    let store = open_store().await?;
    let saved = blocking(move || {
        store::save_stack_plan_draft(&store, &identity, &draft)?;
        Ok(draft)
    })
    .await?;
    let text = views::stack::plan(Some(&saved));
    Output::new(PLAN_SET_COMMAND, &StackResult::PlanSet(saved), text)
}

async fn discard(local: &Local) -> Result<Output, Failure> {
    let identity = plan_identity(local)?;
    let store = open_store().await?;
    let discarded = blocking(move || store::discard_stack_plan_draft(&store, &identity)).await?;
    let text = views::stack::plan_discarded(discarded);
    Output::new(PLAN_DISCARD_COMMAND, &StackResult::PlanDiscard(discarded), text)
}

async fn create(local: &Local, submit: bool, token: TokenArgs) -> Result<Output, Failure> {
    if !submit && token.selected() {
        return Err(Error::Validation { reason: TOKEN_WITHOUT_SUBMIT.to_string() }.into());
    }
    let store = open_store().await?;
    let created = local
        .stack_mutation(MutationInterruption::Unsupported, move |canonical, job_context| {
            gitvane_core::stack_plan::create_stack_from_plan_impl(
                &STACK_SERVICES,
                store,
                canonical,
                &job_context,
            )
        })
        .await?;
    let mut text = views::stack::create(&created);
    if !submit {
        return Output::new(PLAN_CREATE_COMMAND, &StackResult::PlanCreate(Box::new(created)), text);
    }
    let stack_id = created.id.as_str().to_owned();
    let (preview, confirmation_token) =
        submission_preview_with_token(local, stack_id, token).await?;
    text.push_str(&views::stack::submission_preview(&preview, &confirmation_token));
    let result = StackResult::PlanCreateAndSubmit {
        stack: Box::new(created),
        preview: Box::new(preview),
        confirmation_token,
    };
    Output::new(PLAN_CREATE_COMMAND, &result, text)
}
