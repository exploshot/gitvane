const DIRECTORY_NAMES: [&str; 2] = [".git", "git~1"];
const DECLARATION_NAMES: [&str; 2] = [".gitmodules", "gitmod~1"];
const NTFS_SEPARATORS: [char; 2] = ['/', '\\'];
const NTFS_STREAM: char = ':';
const NTFS_TRAILING: [char; 2] = [' ', '.'];
const HFS_IGNORED: [std::ops::RangeInclusive<char>; 4] = [
    '\u{200c}'..='\u{200f}',
    '\u{202a}'..='\u{202e}',
    '\u{206a}'..='\u{206f}',
    '\u{feff}'..='\u{feff}',
];

pub fn is_git_directory_name(component: &str) -> bool {
    is_spelling_of(component, &DIRECTORY_NAMES)
}

pub fn is_git_name(component: &str) -> bool {
    is_git_directory_name(component) || is_spelling_of(component, &DECLARATION_NAMES)
}

fn is_spelling_of(component: &str, names: &[&str]) -> bool {
    let visible: String = component
        .chars()
        .filter(|character| !HFS_IGNORED.iter().any(|ignored| ignored.contains(character)))
        .collect();
    visible.split(NTFS_SEPARATORS).any(|part| {
        let file = match part.split_once(NTFS_STREAM) {
            Some((file, _)) => file,
            None => part,
        };
        let file = file.trim_end_matches(NTFS_TRAILING);
        names.iter().any(|name| file.eq_ignore_ascii_case(name))
    })
}
