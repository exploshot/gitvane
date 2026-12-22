use shared_errors::RelaySpaceError;
use team_docs::{
    Anchor, AnchoredPoint, LivePresence, PRESENCE_FRAME_BYTES, PresenceFrame, SpaceEntry,
};

use crate::support::{OWNER, WRITER, identity, keys_of, reason, remove_writer, resign};

#[test]
fn a_presence_frame_is_no_log_entry_and_ends_with_the_membership() {
    let mut owner = keys_of(OWNER);
    let plan = Anchor::of("plan").unwrap();
    let cursor = Some(AnchoredPoint { anchor: plan, across: -40, down: 900 });
    let state = LivePresence { cursor, selection: Some(plan), typing: true };
    let document = Anchor::of("document").unwrap();
    let frame =
        PresenceFrame::seal(&keys_of(WRITER), &identity(WRITER), 9, document, &state).unwrap();
    let heard = PresenceFrame::open(&frame, &owner).unwrap();
    assert_eq!(heard.author, identity(WRITER).device_id());
    assert_eq!((heard.counter, heard.document, heard.state), (9, document, state));
    assert_eq!(frame.len(), PRESENCE_FRAME_BYTES);

    assert_eq!(reason(SpaceEntry::open(&frame, &owner)), RelaySpaceError::Unauthentic);
    let as_entry = resign(&frame, WRITER);
    assert_eq!(reason(PresenceFrame::open(&as_entry, &owner)), RelaySpaceError::Unauthentic);

    let record = remove_writer(&owner);
    owner.accept(&identity(OWNER), &record).unwrap();
    assert_eq!(reason(PresenceFrame::open(&frame, &owner)), RelaySpaceError::UnknownAuthor);
}
