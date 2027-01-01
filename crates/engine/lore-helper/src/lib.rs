mod calls;
mod format;

use engine_lore_wire::{LoreCall, LoreOutcome, LoreRequest};
use shared_errors::Result;

pub use calls::{Session, finish};

pub fn answer(session: &Session, request: LoreRequest) -> Result<LoreOutcome> {
    let LoreRequest { root, call, .. } = request.accept()?;
    match call {
        LoreCall::Create { name } => session.create(&root, name),
        LoreCall::Stage { paths } => {
            format::require_known(&root)?;
            session.stage(&root, &paths)
        }
        LoreCall::Commit { message, author } => {
            format::require_known(&root)?;
            session.commit(&root, message, author)
        }
    }
}
