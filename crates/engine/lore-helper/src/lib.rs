mod calls;
mod exchange;
mod format;
mod paths;
mod scan;

use engine_lore_wire::{LoreCall, LoreOutcome, LoreRequest, LoreServer, refused};
use shared_errors::{LoreRefusal, Result};

pub use calls::{Session, finish};

pub fn answer(session: &Session, request: LoreRequest) -> Result<LoreOutcome> {
    let LoreRequest { root, call, server, .. } = request.accept()?;
    if !matches!(call, LoreCall::Create { .. } | LoreCall::Clone { .. }) {
        format::require_known(&root)?;
    }
    match call {
        LoreCall::Create { name } => session.create(&root, name),
        LoreCall::Status => session.status(&root),
        LoreCall::Stage { paths } => session.stage(&root, &paths),
        LoreCall::Unstage { paths } => session.unstage(&root, &paths),
        LoreCall::Discard { paths } => session.discard(&root, &paths),
        LoreCall::Commit { message, author } => session.commit(&root, message, author),
        LoreCall::Clone { repository } => session.clone_into(&root, &repository, &known(server)?),
        LoreCall::Fetch | LoreCall::Pull | LoreCall::Push => {
            let server = known(server)?;
            session.require_server(&root, &server)?;
            match call {
                LoreCall::Push => session.push(&root, &server),
                LoreCall::Pull => session.pull(&root, &server),
                _ => session.fetch(&root, &server),
            }
        }
    }
}

fn known(server: Option<LoreServer>) -> Result<LoreServer> {
    server.ok_or_else(|| refused(LoreRefusal::NoServer, "no server was named"))
}
