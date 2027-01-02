mod calls;
mod exchange;
mod format;
mod paths;
mod scan;

use engine_lore_wire::{LoreCall, LoreOutcome, LoreRequest, LoreServer, LoreToken, refused};
use lore_credential::{is_token_expired, user_info_from_token};
use shared_errors::{Error, LoreRefusal, Result};

pub use calls::{Session, finish};
pub use exchange::tell_what_arrives;
pub use paths::{require_known_links, require_no_git, require_no_git_inside};

pub fn answer(session: &Session, request: LoreRequest) -> Result<LoreOutcome> {
    let request = request.accept()?;
    let token = request.server.as_ref().and_then(|server| server.token.as_ref());
    let expired = token.is_some_and(has_expired);
    answered(session, request).map_err(|error| match error {
        Error::Lore { refusal: LoreRefusal::NotAllowed, detail } if expired => {
            refused(LoreRefusal::NotSignedIn, detail)
        }
        error => error,
    })
}

fn has_expired(token: &LoreToken) -> bool {
    user_info_from_token(token.expose().to_owned())
        .is_some_and(|user| is_token_expired(user.issued_at, user.expires, None, None))
}

fn answered(session: &Session, request: LoreRequest) -> Result<LoreOutcome> {
    let LoreRequest { root, call, server, .. } = request;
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
        LoreCall::Clone { repository, waiting } => {
            session.clone_into(&root, &repository, &waiting, &known(server)?)
        }
        LoreCall::Fetch
        | LoreCall::Pull
        | LoreCall::Push
        | LoreCall::LoadHistory { .. }
        | LoreCall::LoadChanges { .. }
        | LoreCall::LoadFile { .. } => {
            let server = known(server)?;
            let connection = session.require_server(&root, &server)?;
            let outcome = match call {
                LoreCall::Push => session.push(&root, &server),
                LoreCall::Pull => session.pull(&root, &server),
                LoreCall::LoadHistory { revisions } => {
                    session.load_history(&root, &server, &revisions)
                }
                LoreCall::LoadChanges { revision, paths } => {
                    session.load_changes(&root, &server, &revision, paths.as_deref())
                }
                LoreCall::LoadFile { revision, path } => {
                    session.load_file(&root, &server, &revision, &path)
                }
                _ => session.fetch(&root, &server),
            };
            drop(connection);
            outcome
        }
    }
}

fn known(server: Option<LoreServer>) -> Result<LoreServer> {
    server.ok_or_else(|| refused(LoreRefusal::NoServer, "no server was named"))
}
