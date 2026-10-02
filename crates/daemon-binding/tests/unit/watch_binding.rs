use std::collections::BTreeMap;
use std::convert::TryFrom;

use git_engine::RepositoryWatchSnapshot;
use shared_types::remote_events::{InvalidationKind, MAX_REF_BYTES};
use shared_types::remote_protocol::{RemoteGrantId, RemoteIncarnationId, RemoteSessionId};
use workspace_runtime::remote_watch::{RemoteInvalidation, RemoteWatchBinding, RemoteWatchOwner};

#[test]
fn individually_invalid_changed_refs_require_resync()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let oversized_ref = format!("refs/heads/{}", "x".repeat(MAX_REF_BYTES));
    assert!(oversized_ref.len() > MAX_REF_BYTES);

    let owner = RemoteWatchOwner {
        session: RemoteSessionId::try_from(String::from("session-watch-regression"))?,
        incarnation: RemoteIncarnationId::try_from(String::from("daemon-watch-regression"))?,
        grant: RemoteGrantId::try_from(String::from("grant-watch-regression"))?,
    };
    let binding = RemoteWatchBinding { owner, epoch: 1 };
    assert_ref_resync(oversized_ref, &binding)?;
    assert_ref_resync(String::from("heads/main"), &binding)?;
    Ok(())
}

fn assert_ref_resync(
    name: String,
    binding: &RemoteWatchBinding,
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let previous =
        RepositoryWatchSnapshot { head_oid: None, refs: BTreeMap::new(), truncated: false };
    let current = RepositoryWatchSnapshot {
        head_oid: None,
        refs: BTreeMap::from([(name, String::from("target"))]),
        truncated: false,
    };
    let (event, kind) = crate::watch_binding::build_invalidation(
        &previous,
        &current,
        RemoteInvalidation::Changed { sequence: 1, ref_changes: None },
        binding,
        1,
    )?;

    assert_eq!(kind, InvalidationKind::ResyncRequired);
    assert_eq!(event.kind, InvalidationKind::ResyncRequired);
    assert!(event.updated_refs.is_empty());
    event.validate()?;
    Ok(())
}
