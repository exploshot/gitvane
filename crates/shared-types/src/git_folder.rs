use std::path::Path;

const PLACES: [(&str, usize); 2] = [(".git", 1), (".jj/repo/store/git", 4)];

pub fn folder_of_git_directory(directory: &Path) -> &Path {
    for (place, depth) in PLACES {
        if directory.ends_with(place)
            && let Some(folder) = directory.ancestors().nth(depth)
            && !folder.as_os_str().is_empty()
        {
            return folder;
        }
    }
    directory
}
