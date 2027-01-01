mod calls;
mod format;
mod paths;
mod scan;

use engine_lore_wire::{LoreCall, LoreOutcome, LoreRequest};
use shared_errors::Result;

pub use calls::{Session, finish};

pub fn answer(session: &Session, request: LoreRequest) -> Result<LoreOutcome> {
    let LoreRequest { root, call, .. } = request.accept()?;
    if !matches!(call, LoreCall::Create { .. }) {
        format::require_known(&root)?;
    }
    match call {
        LoreCall::Create { name } => session.create(&root, name),
        LoreCall::Status => session.status(&root),
        LoreCall::Stage { paths } => session.stage(&root, &paths),
        LoreCall::Unstage { paths } => session.unstage(&root, &paths),
        LoreCall::Discard { paths } => session.discard(&root, &paths),
        LoreCall::Commit { message, author } => session.commit(&root, message, author),
    }
}
