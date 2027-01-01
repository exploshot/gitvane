use shared_errors::{Error, ForeignRepositoryKind};

pub const JUJUTSU_DIRECTORY: &str = ".jj";
const FOREIGN_CONTROL_DIRECTORIES: [(&str, ForeignRepositoryKind); 3] = [
    (".lore", ForeignRepositoryKind::Lore),
    (".urc", ForeignRepositoryKind::Lore),
    (JUJUTSU_DIRECTORY, ForeignRepositoryKind::Jujutsu),
];

pub fn explain_missing_repository(error: Error) -> Error {
    let Error::RepositoryNotFound { path } = error else {
        return error;
    };
    let Ok(resolved) = path.canonicalize() else {
        return Error::RepositoryNotFound { path };
    };
    let foreign = resolved.ancestors().find_map(|folder| {
        FOREIGN_CONTROL_DIRECTORIES
            .iter()
            .find(|(directory, _)| folder.join(directory).is_dir())
            .map(|(_, kind)| (folder.to_path_buf(), *kind))
    });
    match foreign {
        Some((path, kind)) => Error::UnsupportedRepository { path, kind },
        None => Error::RepositoryNotFound { path },
    }
}
