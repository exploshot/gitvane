use std::process::Command;

const REPOSITORY_LOCATION_VARIABLES: [&str; 11] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_GRAFT_FILE",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
    "GIT_CEILING_DIRECTORIES",
    "GIT_SHALLOW_FILE",
];

pub(crate) fn scrub_repository_location(command: &mut Command) {
    for name in REPOSITORY_LOCATION_VARIABLES {
        command.env_remove(name);
    }
    crate::repository::apply_subprocess_repository_selection(command);
}
