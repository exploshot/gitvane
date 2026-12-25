use crate::commit_writer::CleanUp;

const SCISSORS: &[u8] = b" ------------------------ >8 ------------------------";

pub(crate) fn clean_message(raw: &[u8], mode: CleanUp, comment: &str) -> Vec<u8> {
    if matches!(mode, CleanUp::Verbatim) {
        return raw.to_vec();
    }
    let mut result = Vec::new();
    let mut blank = false;
    for line in raw.split(|byte| *byte == b'\n') {
        if matches!(mode, CleanUp::Scissors)
            && line.strip_prefix(comment.as_bytes()).is_some_and(|rest| rest.starts_with(SCISSORS))
        {
            break;
        }
        if matches!(mode, CleanUp::Strip) && line.starts_with(comment.as_bytes()) {
            continue;
        }
        let line = line.trim_ascii_end();
        if line.is_empty() {
            blank = !result.is_empty();
        } else {
            if blank {
                result.push(b'\n');
            }
            result.extend_from_slice(line);
            result.push(b'\n');
            blank = false;
        }
    }
    result
}

pub(crate) fn subject(message: &[u8]) -> Vec<u8> {
    let mut result = Vec::new();
    for line in message.split(|byte| *byte == b'\n').skip_while(|line| line.trim_ascii().is_empty())
    {
        if line.trim_ascii().is_empty() {
            break;
        }
        if !result.is_empty() {
            result.push(b' ');
        }
        result.extend_from_slice(line.trim_ascii());
    }
    result
}

pub(crate) fn reflog_subject(message: &[u8]) -> Vec<u8> {
    let end = match message.iter().position(|byte| *byte == b'\n') {
        Some(index) => index,
        None => message.len(),
    };
    message[..end].trim_ascii().to_vec()
}

pub(crate) fn conflict_comment(paths: &[Vec<u8>], comment: &str) -> Vec<u8> {
    let mut result = format!("\n{comment} Conflicts:\n").into_bytes();
    for path in paths {
        result.extend_from_slice(comment.as_bytes());
        result.push(b'\t');
        result.extend_from_slice(path);
        result.push(b'\n');
    }
    result
}
