use git2::{ObjectType, Oid, Repository};

const AUTHOR: &str = "Test <test@example.test>";

pub fn write_linear_commits(
    repository: &Repository,
    tree: Oid,
    mut parent: Option<Oid>,
    count: usize,
    message: &str,
) -> Oid {
    let odb = repository.odb().expect("object database");
    for index in 0..count {
        let mut raw = format!("tree {tree}\n");
        if let Some(parent) = parent {
            raw.push_str(&format!("parent {parent}\n"));
        }
        raw.push_str(&format!(
            "author {AUTHOR} {index} +0000\ncommitter {AUTHOR} {index} +0000\n\n{message}\n"
        ));
        parent = Some(odb.write(ObjectType::Commit, raw.as_bytes()).expect("commit write"));
    }
    parent.expect("chain population")
}
