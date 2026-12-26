use std::cell::Cell;
use std::rc::Rc;

use gitvane_gpui::atoms::AvatarSource;
use gitvane_gpui::model::{Before, BlameModel};
use providers::avatar::{AvatarOrigin, AvatarUnavailable};
use shared_types::{FileBlame, FileBlameLine};

const PATH: &str = "src/lib.rs";
const FIRST_SHA: &str = "feedface";
const SECOND_SHA: &str = "cafebabe";
const EMAIL: &str = "ada@example.test";
const PICTURE_URL: &str = "https://avatars.example.test/u/1";

fn blame_line(number: usize, sha: &str) -> FileBlameLine {
    FileBlameLine {
        before_history: false,
        number,
        content: String::new(),
        sha: sha.to_owned(),
        original_path: PATH.to_owned(),
        original_line: number,
        author: "Ada Lovelace".to_owned(),
        author_email: EMAIL.to_owned(),
        timestamp: 0,
        offset_minutes: 0,
        summary: "init".to_owned(),
        parent_sha: None,
        parent_path: None,
    }
}

#[test]
fn blame_picture_is_looked_up_by_email_for_block_starts_only() {
    let mut model = BlameModel::default();
    let request = model.begin(Before { revision: FIRST_SHA.to_owned(), path: PATH.to_owned() });
    let blame = FileBlame {
        revision: FIRST_SHA.to_owned(),
        path: PATH.to_owned(),
        lines: vec![blame_line(1, FIRST_SHA), blame_line(2, FIRST_SHA), blame_line(3, SECOND_SHA)],
    };
    model.apply(request.generation, Ok(blame), 0);
    let lookups = Rc::new(Cell::new(0));
    let counter = Rc::clone(&lookups);
    let lookup = move |email: &str| {
        counter.set(counter.get() + 1);
        (email == EMAIL).then(|| AvatarSource {
            url: PICTURE_URL.to_owned(),
            origin: AvatarOrigin::Unavailable(AvatarUnavailable::ConnectionUnavailable),
        })
    };
    let line = |number| model.line(number).expect("blamed line");
    assert!(line(1).picture(false, &lookup).is_some());
    assert!(line(3).picture(false, &lookup).is_some());
    assert_eq!(lookups.get(), 2);
    assert!(line(2).picture(false, &lookup).is_none());
    assert_eq!(lookups.get(), 2);
    assert!(line(2).picture(true, &lookup).is_some());
    assert_eq!(lookups.get(), 3);
}
