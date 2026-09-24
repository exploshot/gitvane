use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use shared_types::CheckoutRequest;
use workspace_runtime::mutations::{MutationOperation, MutationResult};

const COMMAND: &str = "checkout";

pub async fn run(target: &Target, revision: String) -> Result<Output, Failure> {
    let request = CheckoutRequest { target: revision };
    let result = target.mutate(MutationOperation::Checkout { request }).await?;
    let MutationResult::Checkout(outcome) = &result else {
        return Err(result_mismatch(COMMAND));
    };
    Output::new(COMMAND, &result, views::checkout(outcome))
}
