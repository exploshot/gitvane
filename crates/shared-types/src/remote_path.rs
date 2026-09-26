pub const MAX_SSH_ABSOLUTE_PATH_BYTES: usize = 4096;

pub fn is_valid_ssh_absolute_path(value: &str) -> bool {
    value.starts_with('/')
        && value.len() > 1
        && value.len() <= MAX_SSH_ABSOLUTE_PATH_BYTES
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"/._-".contains(&byte))
        && value[1..].split('/').all(|part| !part.is_empty() && part != "." && part != "..")
}
