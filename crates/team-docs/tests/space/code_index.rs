use shared_errors::RelaySpaceError;
use team_docs::{CodeIndexPart, SharedCodeBlob, SharedCodeChunk, SpaceEntry};

use crate::support::{OWNER, WRITER, identity, keys_of, reason, remove_writer};

const TERM: &str = "walnut";

fn blob() -> SharedCodeBlob {
    SharedCodeBlob {
        oid: "a".repeat(40),
        chunks: vec![SharedCodeChunk { first_line: 1, last_line: 3, terms: 1 }],
        postings: vec![(TERM.to_owned(), vec![(0, 1)])],
    }
}

#[test]
fn a_code_index_part_is_readable_only_by_members_and_names_no_blob() {
    let mut owner = keys_of(OWNER);
    let writer = keys_of(WRITER);
    let part = CodeIndexPart::seal(&writer, &identity(WRITER), vec![blob()]).unwrap();
    assert_eq!(CodeIndexPart::open(&part, &owner).unwrap(), vec![blob()]);
    for clear in [TERM.to_owned(), blob().oid] {
        assert!(!part.windows(clear.len()).any(|window| window == clear.as_bytes()));
    }
    assert_eq!(reason(SpaceEntry::open(&part, &owner)), RelaySpaceError::Unauthentic);
    let id = CodeIndexPart::id(&owner, &blob().oid).unwrap();
    assert_eq!(CodeIndexPart::id(&writer, &blob().oid).unwrap(), id);

    let record = remove_writer(&owner);
    owner.accept(&identity(OWNER), &record).unwrap();
    assert_eq!(reason(CodeIndexPart::open(&part, &owner)), RelaySpaceError::UnknownAuthor);
    assert_ne!(CodeIndexPart::id(&owner, &blob().oid).unwrap(), id);
}
